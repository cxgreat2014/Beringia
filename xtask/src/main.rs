// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask <task>`: the repository's build and developer tasks (docs/adr/0015-rust-first-layout.md).
//!
//! - `build [ARGS]...`: `cargo build --locked ARGS` with the build root's target directory,
//!   `$BERINGIA_BUILD/target` (all targets share it; cargo keeps each triple apart). The build root is the
//!   configuration's (beringia-core: the environment, local.env, the user's configuration), as every script's.
//!   Then `$ROOT/target/beringia` links to the `beringia` it built, which scripts/lib/env.sh asks for the
//!   configuration (`beringia env --shell`), and `$ROOT/target/beringia-viewer` to the software display path's window
//!   (crates/viewer) beside it.
//! - `install`: `/usr/local/bin/beringia` and `/usr/local/bin/beringia-viewer`, links to those links, so that sudo
//!   finds them.
//! - `bindings [--check]`: what is generated across the C/Rust line (xtask::bindings).
//! - `icons [--check]`: crates/icon's ICO and PNGs, rendered from its SVGs (xtask::icons).
//! - `docs`: the Markdown files' links and anchors, and no machine's paths in the current documents (xtask::docs).
//! - `docs evidence [--runs DIR]... [--repo DIR] [--protect-list] FILE...`: the run ids, commits, paths and plans
//!   the files cite, each checked (beringia_runs::evidence).
//! - `docs route-c [--repo DIR] [--gpud-dir DIR] [--windows-dir DIR] [--skip-probes]`: Route C V1's acceptance note
//!   and READMEs against the repository: the paths they name, every real gate still PENDING (xtask::route_c_docs).
//! - `route-c-e2e --out DIR [--skip-build] | --list | --real | --soak SECONDS | --self-test`: Route C V1's end-to-end
//!   runner, the stage suites that need no macOS guest, and the real gates' checklists (xtask::route_c_e2e).
//! - `runs archive --runs DIR --dest DIR [--apply] [ID]...`: old runs moved to the archive by the retention rule,
//!   never a cited or protected one (beringia_runs::archive; ADR 0012 D6).
//! - `tree-inventory --canonical REPO TREE...`: the content of git trees that no ref of the canonical repository
//!   reaches, before a tree is archived or deleted (xtask::tree_inventory).
//! - `clean --work DIR [--runs DIR] [OPTIONS]`: the one-time cleanup of the work directory's old experiment
//!   directories and runs, printed or (`--apply`) done (xtask::clean).
//! - `artifacts [build|check|manifest|provenance] ...`: the artifact registry: the names, a build with provenance,
//!   the freshness check, one manifest, `cargo xtask route-c-e2e`'s provenance lines (beringia_artifacts::cli).
//! - `gpud`: beringia-gpud, its loopback client's library and the C programs that test it, into BERINGIA_GPUD_OUT
//!   (xtask::gpud).
//! - `windows`: beringia-windows.exe, poke.exe and beringia-relay into $BERINGIA_BUILD/windows (xtask::windows).
//! - `test-windows`: crates/windows' tests, run on Windows through WSL's interop (xtask::windows).
//! - `macos [NAME...]`: the Rust programs that run in macOS (displays-agent, chand, fs-mount, audio-hal, capture and
//!   probe tools) for x86_64-apple-darwin into $BERINGIA_BUILD (xtask::macos).
//! - `metal [fetch|m2v|llvm|vkloader|lavapipe|bundle|all]`: cross-build `XnuCpuMetal.bundle` and its dependencies
//!   into $BERINGIA_WORK/gpu/dist (xtask::metal).
//! - `ioaf2-aux [--out DIR]`: regenerate BeringiaFramebuffer's IOAF2 auxiliary header and stub table from the KDK
//!   (xtask::ioaf2_aux; replaced `tools/build/gen_ioaf2_aux.py`).
//! - `release --version VER [--kernel KVER] [--out DIR]`: the runtime package and beringia-ui.exe with SHA256SUMS, as root
//! - `release --check PACKAGE`: a runtime package checked as the release pipeline checks it, as root
//!   (xtask::release, docs/release.md).
use beringia_core::Env;
use std::env;
use std::path::PathBuf;
use std::process::{exit, Command};

const USAGE: &str = "\
usage: cargo xtask <task> [args...]

Daily development:
  build [CARGO_ARGS...]             build beringia & beringia-viewer into $BERINGIA_BUILD/target
  install                           link beringia & beringia-viewer into /usr/local/bin
  check [--offline]                 run all local CI checks (fmt, clippy, test, bindings, docs, spdx, shellcheck)
  bindings [--check]                regenerate or verify C <-> Rust FFI bindings
  icons [--check]                   render or verify crates/icon ICO/PNG assets
  docs                              verify Markdown links, anchors, and absence of machine paths

Cross-builds & subsystem builds:
  gpud                              build beringia-gpud, loopback client, and C test harnesses
  windows                           cross-build Windows binaries and beringia-relay
  test-windows                      run crates/windows tests on Windows via WSL interop
  macos [NAME...]                   cross-build macOS guest binaries and BeringiaAudio.driver
  metal [STEP...]                   cross-build XnuCpuMetal.bundle and its dependencies
  ioaf2-aux [--out DIR]             regenerate BeringiaFramebuffer IOAF2 aux tables from KDK

Artifacts, gates & maintenance:
  artifacts [subcommand...]         list, build, check manifests, or print gate provenance
  release --version VER [...]       build or verify a runtime release package
  docs evidence [OPTIONS] FILE...   verify run IDs, commits, and paths cited in docs
  docs route-c [OPTIONS]            verify Route C acceptance docs against the tree
  route-c-e2e [OPTIONS]             run local Route C stage suites or print real-gate checklists
  deploy-local [OPTIONS]            build, atomically sync all runtime binaries, and write/verify build-manifest.json
  e2e [OPTIONS]                     run real-hardware Tier A (core) or Tier B (full) E2E suite & write receipt
  power-e2e [OPTIONS]               run real-hardware Cold Boot -> Shutdown -> Reboot -> Shutdown E2E gate
  runs archive --runs DIR --dest D  archive old run directories per retention rules
  tree-inventory --canonical R T... inventory unreferenced git trees before archiving
  clean --work DIR [OPTIONS]        plan or archive old work directories";

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("build") => exit(build(&args[1..])),
        Some("install") if args.len() == 1 => exit(install()),
        Some("check") => exit(xtask::check::run(&root(), &args[1..])),
        Some("bindings") if args.len() == 1 => exit(xtask::bindings::run(&root(), false)),
        Some("bindings") if args.len() == 2 && args[1] == "--check" => exit(xtask::bindings::run(&root(), true)),
        Some("icons") if args.len() == 1 => exit(xtask::icons::run(false)),
        Some("icons") if args.len() == 2 && args[1] == "--check" => exit(xtask::icons::run(true)),
        Some("docs") if args.len() == 1 => exit(xtask::docs::run(&root())),
        Some("docs") if args[1] == "evidence" => exit(evidence(&args[2..])),
        Some("docs") if args[1] == "route-c" => exit(xtask::route_c_docs::main(
            &args[2..],
            &root(),
            &mut std::io::stdout().lock(),
            &mut std::io::stderr(),
        )),
        Some("route-c-e2e") => exit(xtask::route_c_e2e::main(
            &args[1..],
            &xtask::route_c_e2e::Ctx::new(&root()),
            true,
            &mut std::io::stdout().lock(),
            &mut std::io::stderr(),
        )),
        Some("runs") if args.len() > 1 && args[1] == "archive" => exit(archive(&args[2..])),
        Some("tree-inventory") => exit(xtask::tree_inventory::main(
            &args[1..],
            &mut std::io::stdout().lock(),
            &mut std::io::stderr(),
        )),
        Some("clean") => exit(xtask::clean::main(
            &args[1..],
            &mut std::io::stdout().lock(),
            &mut std::io::stderr(),
        )),
        Some("artifacts") => exit(artifacts(&args[1..])),
        Some("gpud") if args.len() == 1 => exit(xtask::gpud::build(&root())),
        Some("windows") if args.len() == 1 => exit(xtask::windows::build(&root())),
        Some("macos") => exit(xtask::macos::build(&root(), &args[1..])),
        Some("metal") => exit(xtask::metal::run(&root(), &args[1..])),
        Some("ioaf2-aux") => exit(xtask::ioaf2_aux::run(&root(), &args[1..])),
        Some("test-windows") if args.len() == 1 => exit(xtask::windows::test(&root())),
        Some("deploy-local") => exit(xtask::deploy::run(&root(), &args[1..])),
        Some("e2e") => exit(xtask::e2e::run(&root(), &args[1..])),
        Some("power-e2e") => exit(xtask::power_e2e::run(&root(), &args[1..])),
        Some("release") => exit(xtask::release::run(&root(), &args[1..])),
        Some("-h" | "--help") => println!("{USAGE}"),
        _ => {
            eprintln!("{USAGE}");
            exit(2);
        }
    }
}

/// `docs evidence`, in the caller's directory (cargo run keeps it).
fn evidence(args: &[String]) -> i32 {
    let cwd = env::current_dir().unwrap_or_else(|_| root());
    beringia_runs::evidence::main(args, &cwd, &mut std::io::stdout().lock(), &mut std::io::stderr())
}

/// `runs archive`, in the caller's directory.
fn archive(args: &[String]) -> i32 {
    match beringia_runs::archive::Ctx::from_process() {
        Ok(ctx) => beringia_runs::archive::main(args, &ctx, &mut std::io::stdout().lock(), &mut std::io::stderr()),
        Err(e) => {
            eprintln!("xtask: {e}");
            2
        }
    }
}

/// `artifacts`: the registry over this tree, with the configuration's directories.
fn artifacts(args: &[String]) -> i32 {
    let root = root();
    let paths = || xtask::artifact_paths(&root);
    let ctx = beringia_artifacts::cli::Ctx {
        root: root.clone(),
        paths: &paths,
    };
    beringia_artifacts::cli::main(args, &ctx, &mut std::io::stdout().lock(), &mut std::io::stderr())
}

/// The repository's root: xtask's own directory's parent. `cargo xtask` (cargo run) gives the manifest's directory to
/// this run; the compiled-in one is only the fallback, since worktrees that share a target directory share this binary.
fn root() -> PathBuf {
    let here = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    here.parent().map(PathBuf::from).unwrap_or(here)
}

fn build(rest: &[String]) -> i32 {
    let build = match Env::load(&root()).and_then(|e| e.build()) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("xtask: {e}");
            return 2;
        }
    };
    let target = build.join("target");
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .arg("build")
        .arg("--locked")
        .args(rest)
        .env("CARGO_TARGET_DIR", &target)
        .current_dir(root())
        .status();
    let code = match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("xtask: cargo: {e}");
            return 1;
        }
    };
    if code == 0 {
        if let Err(e) = link_programs(&target, rest) {
            eprintln!("xtask: {e}");
            return 1;
        }
    }
    code
}

/// The programs linked into `$ROOT/target` (and from there into /usr/local/bin): the command, and the software display
/// path's window, which sudo runs by name too.
const LINKED: [&str; 2] = ["beringia", "beringia-viewer"];

/// `$ROOT/target/PROGRAM` -> the PROGRAM this build made (release with `--release` or `-r`, else debug), for each it
/// made: env.sh finds the command there before the build root is known (local.env says where that is).
fn link_programs(target: &std::path::Path, args: &[String]) -> Result<(), String> {
    let profile = if args.iter().any(|a| a == "--release" || a == "-r") {
        "release"
    } else {
        "debug"
    };
    for name in LINKED {
        let built = target.join(profile).join(name);
        if !built.is_file() {
            continue;
        }
        let dir = root().join("target");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let link = dir.join(name);
        let tmp = dir.join(format!(".{name}.link"));
        let _ = std::fs::remove_file(&tmp);
        std::os::unix::fs::symlink(&built, &tmp)
            .and_then(|()| std::fs::rename(&tmp, &link))
            .map_err(|e| format!("{}: {e}", link.display()))?;
    }
    Ok(())
}

/// `/usr/local/bin/PROGRAM` -> `$ROOT/target/PROGRAM` (through sudo when not root), for the command and, when it was
/// built, the viewer.
fn install() -> i32 {
    let link = root().join("target/beringia");
    if !link.exists() {
        eprintln!("xtask: no {}: cargo xtask build --release first", link.display());
        return 1;
    }
    for name in LINKED {
        let link = root().join("target").join(name);
        if !link.exists() {
            continue;
        }
        let dest = format!("/usr/local/bin/{name}");
        let mut c = Command::new("ln");
        c.args(["-sfn"]).arg(&link).arg(&dest);
        // SAFETY: geteuid has no preconditions.
        let status = if unsafe { libc::geteuid() } == 0 {
            c.status()
        } else {
            Command::new("sudo")
                .arg("ln")
                .arg("-sfn")
                .arg(&link)
                .arg(&dest)
                .status()
        };
        match status {
            Ok(s) if s.success() => println!("{dest} -> {}", link.display()),
            Ok(s) => return s.code().unwrap_or(1),
            Err(e) => {
                eprintln!("xtask: ln: {e}");
                return 1;
            }
        }
    }
    0
}
