// SPDX-License-Identifier: GPL-2.0-only
//! The registry, its manifests, the check and the build (were tests/tools/test_artifacts.py, test_manifest.py,
//! test_check_artifacts.py, test_check_artifacts_release.py and test_build_artifacts.py).
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use beringia_artifacts::{builtin, check, cli, gate, manifest, order, Artifact, Paths, Registry, GATES};

/// This repository: the registry's real sources and builders.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn art(name: &str, builder: &[&str], outputs: &[&str], sources: &[&str], dir: &Path, deps: &[&str]) -> Artifact {
    Artifact {
        name: name.into(),
        builder: s(builder),
        outputs: s(outputs),
        sources: s(sources),
        manifest_dir: dir.display().to_string(),
        deps: s(deps),
    }
}

/// A scratch tree: a git repository with src/a.txt and src2/b.txt committed, and work and build directories beside it.
struct Tree {
    base: PathBuf,
    repo: PathBuf,
    paths: Paths,
}

impl Tree {
    fn new(name: &str) -> Tree {
        let base = std::env::temp_dir().join(format!("beringia-artifacts-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let repo = base.join("repo");
        for d in ["repo/src", "repo/src2", "work", "build"] {
            fs::create_dir_all(base.join(d)).unwrap();
        }
        fs::write(repo.join("src/a.txt"), "one").unwrap();
        fs::write(repo.join("src2/b.txt"), "two").unwrap();
        let t = Tree {
            paths: Paths::new(&repo, &base.join("work"), &base.join("build"), None),
            base,
            repo,
        };
        t.git(&["init", "-q"]);
        t.git(&["add", "-A"]);
        t.git(&["commit", "-qm", "one"]);
        t
    }

    fn git(&self, args: &[&str]) {
        let ok = Command::new("git")
            .args(["-c", "user.email=t@example.com", "-c", "user.name=T", "-C"])
            .arg(&self.repo)
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    fn file(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.base.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p
    }

    /// `cargo xtask artifacts ARGS` over this tree (or `root`): (status, stdout, stderr).
    fn cli(&self, root: &Path, args: &[&str]) -> (i32, String, String) {
        let paths = || Ok(self.paths.clone());
        let ctx = cli::Ctx {
            root: root.to_path_buf(),
            paths: &paths,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let rc = cli::main(&s(args), &ctx, &mut out, &mut err);
        (rc, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    /// A registry file with one artifact `t` from src, built into `dir`.
    fn registry(&self, builder: &[&str], dir: &Path) -> String {
        let spec = serde_json::json!({"t": {"builder": builder, "outputs": ["x"], "sources": ["src"],
                                            "manifest_dir": dir.display().to_string(), "deps": []}});
        let p = self.base.join("registry.json");
        fs::write(&p, spec.to_string()).unwrap();
        p.display().to_string()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn errors(v: &[String], what: &str) -> bool {
    v.iter().any(|e| e.contains(what))
}

// ---- the registry

/// The compiled inputs each artifact reads from another part of the tree.
const CROSS_INPUTS: [(&str, &[&str]); 2] = [
    (
        "gpud",
        &[
            "crates/gpud",
            "crates/gpud-loopclient",
            "crates/guest-capture",
            "crates/shots",
            "native/include",
            "native/linux/host/include",
            "tests/gpu/kmod",
            "crates/m2v-bridge/include",
        ],
    ),
    ("m2v-bridge", &["crates/m2v-bridge", "patches/metal2vulkan"]),
];

#[test]
fn registry_and_order() {
    let r = builtin();
    let mut names = r.names();
    names.sort();
    assert_eq!(
        names,
        [
            "audio-hal",
            "chand",
            "cpu-bundle",
            "displays-agent",
            "fs-mount",
            "gpud",
            "guest-agent",
            "m2v-bridge",
            "macos",
            "remote-client",
            "windows"
        ]
    );
    assert_eq!(
        order(&s(&["remote-client"]), &r).unwrap(),
        ["cpu-bundle", "remote-client"]
    );
    assert_eq!(order(&s(&["gpud"]), &r).unwrap(), ["m2v-bridge", "gpud"]);
    let a = r.get("remote-client").unwrap();
    assert_eq!(a.manifest_dir, "{work}/gpu/dzn/remote-client");
    assert!(a.sources.contains(&"gpu/dxg/scripts/build-remote-client.sh".into()));
    assert_eq!(r.get("m2v-bridge").unwrap().manifest_dir, "{work}/gpu/dzn/m2v-bridge");
    assert_eq!(r.get("gpud").unwrap().deps, ["m2v-bridge"]);
    assert_eq!(order(&s(&["nope"]), &r).unwrap_err(), "unknown artifact: nope");
    assert!(gate("nope")
        .unwrap_err()
        .starts_with("unknown gate: nope (known: capture-agent, "));
}

#[test]
fn compiled_inputs_are_sources() {
    let r = builtin();
    for (name, roots) in CROSS_INPUTS {
        for root in roots {
            assert!(
                r.get(name).unwrap().sources.contains(&root.to_string()),
                "{name} misses the compiled input {root}"
            );
        }
    }
}

#[test]
fn the_display_gates_need_the_windows_side() {
    for g in [
        "display-acceptance",
        "capture-agent",
        "capture-presenter",
        "capture-soak",
    ] {
        assert!(gate(g).unwrap().contains(&"windows".into()), "{g}");
    }
    assert_eq!(builtin().get("windows").unwrap().builder, ["cargo", "xtask", "windows"]);
    assert_eq!(GATES.len(), 6);
}

/// What the desktop and the tests copy into a run's disk only when it is there is in their gates, so a tree that
/// builds its gate's artifacts gets sound and the console channel instead of a run without them.
#[test]
fn the_gates_build_what_the_disk_patches_copy_when_present() {
    for g in ["display-acceptance", "e2e"] {
        let names = gate(g).unwrap();
        for a in ["audio-hal", "chand"] {
            assert!(names.contains(&a.into()), "{g} lacks {a}");
        }
    }
    assert!(gate("e2e").unwrap().contains(&"fs-mount".into()));
    assert!(builtin().get("macos").unwrap().outputs.contains(&"cgprobe".into()));
}

/// Staleness follows the sources alone, so every file a builder sources is one of its artifact's sources.
#[test]
fn every_file_a_builder_sources_is_a_source() {
    let repo = repo_root();
    let covered = |rel: &str, sources: &[String]| {
        sources
            .iter()
            .any(|s| rel == s || rel.starts_with(&format!("{}/", s.trim_end_matches('/'))))
    };
    for a in builtin().0 {
        let mut scripts: Vec<String> = a.builder.iter().filter(|t| t.ends_with(".sh")).cloned().collect();
        let mut seen = Vec::new();
        while let Some(script) = scripts.pop() {
            if seen.contains(&script) {
                continue;
            }
            seen.push(script.clone());
            let text = fs::read_to_string(repo.join(&script)).unwrap();
            for line in text.lines() {
                // `. "$(dirname "$0")/REL"` or `source "$(dirname "$0")/REL"`
                let rest = line.trim_start();
                let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix("source ")) else {
                    continue;
                };
                let Some(rel) = rest.trim_start().strip_prefix("\"$(dirname \"$0\")/") else {
                    continue;
                };
                let rel = &rel[..rel.find('"').unwrap()];
                let target = repo.join(&script).parent().unwrap().join(rel).canonicalize().unwrap();
                let target = target.strip_prefix(&repo).unwrap().to_string_lossy().into_owned();
                assert!(
                    covered(&target, &a.sources),
                    "{}: {script} sources {target}, not a source",
                    a.name
                );
                scripts.push(target);
            }
        }
    }
}

/// One directory for beringia-gpud: the display-acceptance gate must certify the binary the display side and the
/// trial run, wherever BERINGIA_GPUD_OUT puts it.
#[test]
fn the_gate_certifies_the_gpud_the_display_side_runs() {
    let gpud = builtin().get("gpud").unwrap().manifest_dir.clone();
    let p = Paths::new(Path::new("/r"), Path::new("/w"), Path::new("/w/build"), None);
    assert_eq!(p.resolve(&gpud, None).unwrap(), "/w/build/gpud");
    let p = Paths::new(
        Path::new("/r"),
        Path::new("/w"),
        Path::new("/w/build"),
        Some("/elsewhere/gpud"),
    );
    assert_eq!(p.resolve(&gpud, None).unwrap(), "/elsewhere/gpud");
    let repo = repo_root();
    let display = fs::read_to_string(repo.join("crates/cli/src/desktop/display.rs")).unwrap();
    assert!(display.contains(r#"gpud: Path::new(var(env, "BERINGIA_GPUD_OUT")).join("beringia-gpud")"#));
    let trial = fs::read_to_string(repo.join("gpu/dxg/scripts/ws-metal-trial.sh")).unwrap();
    assert!(trial
        .lines()
        .any(|l| l == "gpud=${BERINGIA_GPUD:-$BERINGIA_GPUD_OUT/beringia-gpud}"));
}

// ---- the manifest

#[test]
fn write_then_detect_source_change_and_new_file() {
    let t = Tree::new("source");
    t.file("repo/out/x", "x");
    let a = art("t", &["true"], &["x"], &["src"], &t.repo.join("out"), &[]);
    let r = Registry(vec![a.clone()]);
    manifest::write(&a, &t.paths, &r).unwrap();
    assert_eq!(manifest::check(&a, &t.paths, &r).unwrap(), Vec::<String>::new());
    t.file("repo/src/a.txt", "changed");
    assert_eq!(
        manifest::check(&a, &t.paths, &r).unwrap(),
        ["source changed: src/a.txt"]
    );
    t.file("repo/src/new.txt", "new");
    assert!(errors(
        &manifest::check(&a, &t.paths, &r).unwrap(),
        "new source: src/new.txt"
    ));
}

#[test]
fn the_manifest_is_what_python_wrote() {
    let t = Tree::new("format");
    t.file("repo/out/x", "x");
    let a = art("t", &["true"], &["x"], &["src"], &t.repo.join("out"), &[]);
    let path = manifest::write(&a, &t.paths, &Registry(vec![a.clone()])).unwrap();
    let text = fs::read_to_string(path).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let commit = v["git"]["commit"].as_str().unwrap();
    let built_at = v["built_at"].as_str().unwrap();
    assert_eq!(built_at.len(), 25, "{built_at}");
    assert!(built_at.ends_with("+00:00"));
    assert_eq!(
        text,
        format!(
            "{{\n \"artifact\": \"t\",\n \"builder\": [\n  \"true\"\n ],\n \"built_at\": \"{built_at}\",\n \
             \"deps\": {{}},\n \"git\": {{\n  \"branch\": \"{branch}\",\n  \"commit\": \"{commit}\",\n  \
             \"dirty\": false\n }},\n \"outputs\": [\n  {{\n   \"path\": \"x\",\n   \"sha256\": \
             \"2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881\",\n   \"size\": 1\n  }}\n ],\n \
             \"schema\": 1,\n \"sources\": [\n  {{\n   \"path\": \"src/a.txt\",\n   \"sha256\": \
             \"7692c3ad3540bb803c020b3aee66cd8887123234ea0c6e7143c0add73ff431ed\",\n   \"size\": 3\n  }}\n ]\n}}\n",
            branch = v["git"]["branch"].as_str().unwrap(),
        )
    );
}

#[test]
fn partial_output_fails() {
    let t = Tree::new("partial");
    let x = t.file("repo/out/x", "x");
    let a = art("t", &["true"], &["x"], &["src"], &t.repo.join("out"), &[]);
    let r = Registry(vec![a.clone()]);
    manifest::write(&a, &t.paths, &r).unwrap();
    fs::remove_file(x).unwrap();
    assert!(errors(&manifest::check(&a, &t.paths, &r).unwrap(), "missing output: x"));
    assert!(manifest::write(&a, &t.paths, &r)
        .unwrap_err()
        .starts_with("missing output: "));
}

/// A documentation commit, or a git pull of one: the artifact is what it was.
#[test]
fn a_commit_that_changes_no_source_leaves_it_current() {
    let t = Tree::new("commit");
    t.file("repo/out/x", "x");
    let a = art("t", &["true"], &["x"], &["src"], &t.repo.join("out"), &[]);
    let r = Registry(vec![a.clone()]);
    manifest::write(&a, &t.paths, &r).unwrap();
    t.git(&["commit", "-q", "--allow-empty", "-m", "next"]);
    t.file("repo/README", "dirty, untracked");
    assert_eq!(manifest::check(&a, &t.paths, &r).unwrap(), Vec::<String>::new());
}

#[test]
fn dependency_rebuild_makes_dependent_stale() {
    let t = Tree::new("dep");
    t.file("repo/out/dep/x", "x");
    t.file("repo/out/top/y", "y");
    let dep = art("dep", &["true"], &["x"], &["src"], &t.repo.join("out/dep"), &[]);
    let top = art("top", &["true"], &["y"], &["src2"], &t.repo.join("out/top"), &["dep"]);
    let r = Registry(vec![dep.clone(), top.clone()]);
    assert!(manifest::write(&top, &t.paths, &r)
        .unwrap_err()
        .starts_with("dependency has no manifest: dep ("));
    manifest::write(&dep, &t.paths, &r).unwrap();
    manifest::write(&top, &t.paths, &r).unwrap();
    assert_eq!(manifest::check(&top, &t.paths, &r).unwrap(), Vec::<String>::new());
    t.file("repo/out/dep/x", "v2");
    manifest::write(&dep, &t.paths, &r).unwrap();
    assert_eq!(
        manifest::check(&top, &t.paths, &r).unwrap(),
        ["dependency changed: dep"]
    );
    let alone = Artifact { deps: vec![], ..top };
    assert_eq!(
        manifest::check(&alone, &t.paths, &r).unwrap(),
        ["dependency changed: dep (no longer a dependency)"]
    );
}

#[test]
fn output_outside_manifest_dir() {
    let t = Tree::new("outside");
    let elsewhere = t.file("repo/elsewhere", "x");
    let a = art(
        "t",
        &["true"],
        &[&elsewhere.display().to_string()],
        &["src"],
        &t.repo.join("out"),
        &[],
    );
    let e = manifest::write(&a, &t.paths, &Registry(vec![a.clone()])).unwrap_err();
    assert_eq!(
        e,
        format!("output outside the manifest directory: {}", elsewhere.display())
    );
}

#[test]
fn git_reads_pass_safe_directory() {
    let c = manifest::git_command(Path::new("/some/repo"), &["rev-parse", "HEAD"]);
    let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(
        args,
        [
            "-c",
            "safe.directory=/some/repo",
            "-C",
            "/some/repo",
            "rev-parse",
            "HEAD"
        ]
    );
}

#[test]
fn a_registry_change_is_stale() {
    let t = Tree::new("registry");
    t.file("repo/out/x", "x");
    t.file("repo/out/y", "y");
    let a = art("t", &["true"], &["x"], &["src"], &t.repo.join("out"), &[]);
    manifest::write(&a, &t.paths, &Registry(vec![a.clone()])).unwrap();
    let check = |b: Artifact| manifest::check(&b, &t.paths, &Registry(vec![b.clone()])).unwrap();
    let builder = Artifact {
        builder: s(&["false"]),
        ..a.clone()
    };
    assert_eq!(
        check(builder),
        ["builder changed: the registry's builder differs from the recorded one"]
    );
    let outputs = Artifact {
        outputs: s(&["x", "y"]),
        ..a.clone()
    };
    assert_eq!(check(outputs), ["new output: y"]);
    let name = Artifact {
        name: "other".into(),
        ..a.clone()
    };
    assert_eq!(check(name), ["manifest: artifact is t, expected other"]);
}

// ---- the check

#[test]
fn the_display_gate_needs_the_bundle_and_gpud() {
    let t = Tree::new("gate");
    let stale = check(&gate("display-acceptance").unwrap(), &t.paths, &builtin()).unwrap();
    for name in ["remote-client", "gpud", "cpu-bundle", "windows"] {
        assert!(stale.iter().any(|(a, _)| a == name), "{name}: {stale:?}");
    }
    assert!(stale.contains(&("gpud".into(), "dependency stale: m2v-bridge".into())));
    let mut sorted = stale.clone();
    sorted.sort();
    assert_eq!(stale, sorted);
}

#[test]
fn an_output_inside_the_repository_is_an_error() {
    let t = Tree::new("inside");
    let a = art("bad", &["true"], &["out"], &["src"], &t.repo.join("out"), &[]);
    let out = t.repo.join("out/out").display().to_string();
    let stale = check(&s(&["bad"]), &t.paths, &Registry(vec![a])).unwrap();
    assert_eq!(stale, [("bad".into(), format!("output inside the repository: {out}"))]);
}

#[test]
fn the_check_command() {
    let t = Tree::new("check-cli");
    let reg = t.registry(&["true"], &t.base.join("out"));
    let (rc, out, err) = t.cli(&t.repo, &["check", "--gate", "__bogus__"]);
    assert_eq!((rc, out.as_str()), (2, ""));
    assert!(err.starts_with("check: unknown gate: __bogus__ (known: "), "{err}");
    let (rc, out, err) = t.cli(&t.repo, &["check", "--all", "--registry", &reg]);
    assert_eq!((rc, out.as_str()), (2, ""));
    let none = t.base.join("out/manifest.json");
    assert_eq!(
        err,
        format!(
            "STALE t: manifest: no manifest at {}\nfix: cargo xtask artifacts build t\n",
            none.display()
        )
    );
    let (rc, out, _) = t.cli(&t.repo, &["check", "--need", "t,", "--json", "--registry", &reg]);
    assert_eq!(rc, 2);
    assert_eq!(
        out,
        format!(
            "{{\"ok\": false, \"errors\": [{{\"artifact\": \"t\", \"error\": \"manifest: no manifest at {}\", \
             \"fix\": \"cargo xtask artifacts build t\"}}]}}\n",
            none.display()
        )
    );
    t.file("out/x", "x");
    assert_eq!(
        t.cli(&t.repo, &["manifest", "write", "t", "--registry", &reg]).1,
        format!("{}\n", none.display())
    );
    assert_eq!(
        t.cli(&t.repo, &["manifest", "check", "t", "--registry", &reg]),
        (0, "OK t\n".into(), String::new())
    );
    assert_eq!(
        t.cli(&t.repo, &["check", "--all", "--registry", &reg]),
        (0, "OK 1 artifacts\n".into(), String::new())
    );
    let (rc, _, err) = t.cli(&t.repo, &["check"]);
    assert_eq!(rc, 2);
    assert!(err.contains("--gate <NAME>"), "{err}");
}

/// A user's machine (/opt/beringia: RELEASE, no git): its prebuilt artifacts are the release's own commit's.
#[test]
fn a_release_tree_passes_the_gate_without_git() {
    let t = Tree::new("release");
    let opt = t.base.join("opt");
    fs::create_dir_all(&opt).unwrap();
    assert!(!manifest::release_tree(&opt));
    fs::write(opt.join("RELEASE"), "version=0.1.0\ncommit=abc123\nkernel=k\n").unwrap();
    assert!(manifest::release_tree(&opt));
    fs::create_dir(opt.join(".git")).unwrap();
    assert!(!manifest::release_tree(&opt));
    fs::remove_dir(opt.join(".git")).unwrap();
    let (rc, out, err) = t.cli(&opt, &["check", "--gate", "display-acceptance"]);
    assert_eq!(
        (rc, out.as_str(), err.as_str()),
        (
            0,
            "artifacts: a release's runtime (commit abc123): its prebuilt artifacts are that commit's\n",
            ""
        )
    );
    let paths = Paths::new(&opt, &t.paths.work, &t.paths.build, None);
    assert_eq!(
        check(&gate("display-acceptance").unwrap(), &paths, &builtin()).unwrap(),
        []
    );
    assert_eq!(manifest::git_info(&opt).unwrap().commit, "abc123");
}

// ---- the build

#[test]
fn a_failed_builder_leaves_no_manifest() {
    let t = Tree::new("build-fail");
    let out = t.base.join("out");
    t.file("out/manifest.json", "{\"schema\": 1}\n");
    let reg = t.registry(
        &["bash", "-c", &format!("echo half > {}/x; exit 1", out.display())],
        &out,
    );
    let (rc, stdout, err) = t.cli(&t.repo, &["build", "--names", "t", "--registry", &reg]);
    assert_eq!(rc, 2);
    assert!(stdout.starts_with("==> build t\n    bash -c "), "{stdout}");
    assert_eq!(err, "build: t failed (exit 1); no manifest written\n");
    assert!(!out.join("manifest.json").exists());
}

#[test]
fn a_build_writes_the_manifest() {
    let t = Tree::new("build-ok");
    let out = t.base.join("out");
    // the builder runs in the tree
    let reg = t.registry(
        &[
            "bash",
            "-c",
            &format!("test -f src/a.txt && echo x > {}/x", out.display()),
        ],
        &out,
    );
    fs::create_dir_all(&out).unwrap();
    let (rc, stdout, err) = t.cli(
        &t.base,
        &[
            "build",
            "t",
            "--registry",
            &reg,
            "--repo",
            &t.repo.display().to_string(),
        ],
    );
    assert_eq!(rc, 0, "{err}");
    assert!(
        stdout.ends_with(&format!("    manifest: {}\n", out.join("manifest.json").display())),
        "{stdout}"
    );
    let r = beringia_artifacts::registry::load(Some(&reg)).unwrap();
    assert_eq!(
        manifest::check(r.get("t").unwrap(), &t.paths, &r).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn a_missing_output_fails_and_writes_no_manifest() {
    let t = Tree::new("build-missing");
    let out = t.base.join("out");
    let reg = t.registry(&["true"], &out);
    let (rc, _, err) = t.cli(&t.repo, &["build", "--names", "t", "--registry", &reg]);
    assert_eq!(rc, 2);
    assert_eq!(err, format!("build: t: missing output: {}\n", out.join("x").display()));
    assert!(!out.join("manifest.json").exists());
}

#[test]
fn a_dry_run_prints_the_gate_order_and_touches_nothing() {
    let t = Tree::new("build-dry");
    let (rc, out, err) = t.cli(&repo_root(), &["build", "--gate", "display-acceptance", "--dry-run"]);
    assert_eq!(rc, 0, "{err}");
    let built: Vec<&str> = out.lines().filter_map(|l| l.strip_prefix("==> build ")).collect();
    assert_eq!(
        built,
        [
            "macos",
            "cpu-bundle",
            "remote-client",
            "m2v-bridge",
            "gpud",
            "windows",
            "audio-hal",
            "chand",
            "displays-agent",
            "guest-agent",
        ]
    );
    assert!(out.contains("\n    cargo xtask gpud\n"), "{out}");
    assert_eq!(fs::read_dir(&t.paths.work).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&t.paths.build).unwrap().count(), 0);
    let (rc, _, err) = t.cli(&repo_root(), &["build", "--gate", "__bogus__", "--dry-run"]);
    assert_eq!(rc, 2);
    assert!(err.starts_with("build: unknown gate: __bogus__"), "{err}");
}

#[test]
fn the_listing() {
    let t = Tree::new("list");
    let root = repo_root();
    assert_eq!(
        t.cli(&root, &["--gate", "capture-probe", "--json"]),
        (0, "[\"macos\", \"m2v-bridge\", \"gpud\"]\n".into(), String::new())
    );
    assert_eq!(
        t.cli(&root, &["--order", "gpud", "macos"]).1,
        "m2v-bridge\ngpud\nmacos\n"
    );
    assert_eq!(
        t.cli(&root, &[]).1,
        "cpu-bundle\nremote-client\nm2v-bridge\ngpud\nmacos\naudio-hal\nchand\nfs-mount\ndisplays-agent\nguest-agent\nwindows\n"
    );
    assert_eq!(
        t.cli(&root, &["--order", "nope"]),
        (2, String::new(), "artifacts: unknown artifact: nope\n".into())
    );
}

/// What a source directory counts: every file at any depth but compiled Python and anything under a .git, and a link
/// to a file; a linked directory is not entered. A directory output's files are all but manifest.json.
#[test]
fn the_source_set_and_the_outputs() {
    let t = Tree::new("sets");
    t.file("repo/src/__pycache__/m.cpython-312.pyc", "pyc");
    t.file("repo/src/y.pyc", "pyc");
    t.file("repo/src/.pyc", "a name, not a suffix");
    t.file("repo/src/sub/.git/HEAD", "ref");
    t.file("repo/src/sub/deep/c.txt", "c");
    std::os::unix::fs::symlink(t.repo.join("src2/b.txt"), t.repo.join("src/link-to-file")).unwrap();
    std::os::unix::fs::symlink(t.repo.join("src2"), t.repo.join("src/link-to-dir")).unwrap();
    let a = art("t", &["true"], &["."], &["src", "no/such"], &t.base.join("out"), &[]);
    let set = manifest::source_set(&t.repo, &a).unwrap();
    let names: Vec<&str> = set.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "no/such",
            "src/.pyc",
            "src/a.txt",
            "src/link-to-file",
            "src/sub/deep/c.txt"
        ]
    );
    assert_eq!(set["no/such"], None);
    let r = Registry(vec![a.clone()]);
    t.file("out/x", "x");
    assert_eq!(
        manifest::write(&a, &t.paths, &r).unwrap_err(),
        "source missing: no/such"
    );
    let a = Artifact {
        sources: s(&["src"]),
        ..a
    };
    let r = Registry(vec![a.clone()]);
    t.file("out/sub/manifest.json", "{}");
    t.file("out/sub/y", "y");
    let path = manifest::write(&a, &t.paths, &r).unwrap();
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let outputs: Vec<&str> = v["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["path"].as_str().unwrap())
        .collect();
    assert_eq!(outputs, ["sub/y", "x"]);
    t.file("out/sub/z", "z");
    assert_eq!(manifest::check(&a, &t.paths, &r).unwrap(), ["new output: sub/z"]);
}

/// The schema compares as Python compared it: `true` and `1.0` equal 1.
#[test]
fn the_schema() {
    let t = Tree::new("schema");
    t.file("repo/out/x", "x");
    let a = art("t", &["true"], &["x"], &["src"], &t.repo.join("out"), &[]);
    let r = Registry(vec![a.clone()]);
    let path = manifest::write(&a, &t.paths, &r).unwrap();
    let good = fs::read_to_string(&path).unwrap();
    for (schema, want) in [
        ("true", vec![]),
        ("1.0", vec![]),
        ("false", vec!["manifest: schema False is not 1".to_string()]),
        ("2", vec!["manifest: schema 2 is not 1".to_string()]),
        ("\"1\"", vec!["manifest: schema 1 is not 1".to_string()]),
        ("null", vec!["manifest: schema None is not 1".to_string()]),
    ] {
        fs::write(&path, good.replace("\"schema\": 1", &format!("\"schema\": {schema}"))).unwrap();
        assert_eq!(manifest::check(&a, &t.paths, &r).unwrap(), want, "{schema}");
    }
    fs::write(&path, "{not json").unwrap();
    assert!(manifest::check(&a, &t.paths, &r).unwrap()[0].starts_with("manifest: unreadable ("));
}
