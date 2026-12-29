// SPDX-License-Identifier: GPL-2.0-only
//! The gate preflight: refuse to boot a real gate on stale artifacts (was tests/gates/preflight.py).
//!
//! It checks the gate's artifacts (beringia_artifacts::check), then the boot variant (display-acceptance must carry the
//! four GPU tokens and boot the account mode's golden image (system.own.img or system.warm.img): a local.env that names another
//! one does not pass), then the host: another instance's modules loaded or a previous run's beringia-gpud still alive
//! refuse the boot, and a load1 above [`MAX_LOAD1`] warns (fatal when BERINGIA_GATE_STRICT_HOST=1) because the run's
//! fps would not be trustworthy. On success it writes RUN/preflight.json and RUN/preflight.env, which the experiment
//! appends to meta.txt after the boot has written it. The run directory is created only on success; an unknown gate,
//! a stale artifact or a busy host leaves nothing behind.
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use beringia_artifacts::{manifest, py, Paths};
use serde_json::{json, Value};

/// The boot tokens each gate needs and whether it must boot the account mode's golden image (false: any).
const GATE_CONFIG: [(&str, &[&str], bool); 5] = [
    ("capture-probe", &[], false),
    (
        "display-acceptance",
        &[
            "beringia_pci=1",
            "beringia_accel=1",
            "beringia_metal=2",
            "beringia_present=2",
        ],
        true,
    ),
    ("capture-agent", &[], false),
    ("capture-presenter", &[], false),
    ("capture-soak", &[], false),
];

pub const MAX_LOAD1: f64 = 4.0;
// the desktop's window (beringia-windows.exe) is a Windows program that the entries start before the boot, on purpose
const HOST_PROCESS_NAMES: [&str; 1] = ["beringia-gpud"];

/// This host's load1, active Beringia instances (`/sys/class/beringia/inst*`), loaded module names, and (pid, name) processes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Host {
    pub load1: f64,
    pub instances: Vec<String>,
    pub modules: Vec<String>,
    pub processes: Vec<(u32, String)>,
}

impl Host {
    /// From /proc and /sys; without them the load is 0.0 and the lists are empty, so the check degrades to nothing.
    pub fn read() -> Host {
        Host::read_from_roots(Path::new("/proc"), Path::new("/sys"))
    }

    /// [`Host::read`] from another `/proc` root (no sysfs instances).
    #[cfg(test)]
    pub fn read_from(proc: &Path) -> Host {
        Host::read_from_roots(proc, Path::new("/nonexistent-sys"))
    }

    /// [`Host::read`] from custom `/proc` and `/sys` roots. A zombie (state Z) is not a running process: it holds
    /// nothing, and only waits for a parent that has not collected it.
    pub fn read_from_roots(proc: &Path, sys: &Path) -> Host {
        let load1 = fs::read_to_string(proc.join("loadavg"))
            .ok()
            .and_then(|t| t.split_whitespace().next().and_then(|v| v.parse().ok()))
            .unwrap_or(0.0);
        let mut instances: Vec<String> = fs::read_dir(sys.join("class/beringia"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_str()?.to_string();
                let rest = n.strip_prefix("inst")?;
                (!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())).then_some(n)
            })
            .collect();
        instances.sort();
        let modules = fs::read_to_string(proc.join("modules"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_whitespace().next().map(String::from))
            .collect();
        let mut processes: Vec<(u32, String)> = fs::read_dir(proc)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let pid = e.file_name().to_str()?.parse().ok()?;
                // the process may have exited since the listing
                let name = fs::read_to_string(e.path().join("comm")).ok()?;
                let stat = fs::read_to_string(e.path().join("stat")).unwrap_or_default();
                if process_state(&stat) == Some('Z') {
                    return None;
                }
                Some((pid, name.trim().to_string()))
            })
            .collect();
        processes.sort();
        Host {
            load1,
            instances,
            modules,
            processes,
        }
    }

    fn json(&self) -> Value {
        json!({
            "load1": self.load1,
            "instances": self.instances,
            "modules": self.modules,
            "processes": self.processes.iter().map(|(p, n)| json!([p, n])).collect::<Vec<_>>(),
        })
    }
}

/// The state field of a /proc/PID/stat line: the one after the name, which is in parentheses and may itself hold
/// spaces and parentheses.
pub fn process_state(stat: &str) -> Option<char> {
    stat[stat.rfind(')')? + 1..].split_whitespace().next()?.chars().next()
}

/// The reasons a gate must not boot on this host, as (errors, warnings). Under ADR 0019 the resident `beringia_host`
/// and `beringia_xnu` modules may stay loaded idle, so we check for active instances (`/sys/class/beringia/inst*`)
/// and stray `beringia-gpud` processes rather than loaded resident modules.
pub fn host_problems(host: &Host, strict: bool) -> (Vec<String>, Vec<String>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    for inst in &host.instances {
        errors.push(format!("host: {inst} is active"));
    }
    for (pid, name) in &host.processes {
        if HOST_PROCESS_NAMES.contains(&name.as_str()) {
            errors.push(format!("host: {name} is running (pid {pid})"));
        }
    }
    if host.load1 > MAX_LOAD1 {
        let message = format!(
            "host: load1 {:.1} above {MAX_LOAD1:.1}; the fps measurement may be invalid",
            host.load1
        );
        if strict {
            errors.push(message);
        } else {
            warnings.push(message);
        }
    }
    (errors, warnings)
}

/// What one preflight is given.
pub struct Request<'a> {
    pub gate: &'a str,
    pub paths: &'a Paths,
    pub run_dir: &'a Path,
    pub boot_args: &'a str,
    pub golden: &'a str,
    /// The account mode (BERINGIA_ACCOUNT_MODE): its image is the one a gate that names a golden image must boot
    pub account: beringia_core::rules::Account,
    pub host: Host,
    /// BERINGIA_GATE_STRICT_HOST=1: a high load refuses the boot
    pub strict: bool,
    /// True when `BERINGIA_DISK_MODE=device` boots an already-initialized Windows `.vhdx` system disk
    /// (`disk.uuid` configured), so deleting the redundant 25+ GiB golden image (`system.own.img`) does not block booting.
    pub system_disk_present: bool,
}

/// Check the gate; on success write the run's preflight.json and preflight.env. The refusals go to `err`, each line
/// `preflight: ...`.
pub fn preflight(q: &Request, err: &mut dyn Write) -> Result<(), String> {
    let Some((_, tokens, mode_golden)) = GATE_CONFIG.iter().find(|(g, _, _)| *g == q.gate) else {
        let mut known: Vec<&str> = GATE_CONFIG.iter().map(|(g, _, _)| *g).collect();
        known.sort();
        let _ = writeln!(err, "preflight: unknown gate: {} (known: {})", q.gate, known.join(", "));
        return Err(format!("unknown gate: {}", q.gate));
    };
    let registry = beringia_artifacts::builtin();
    let artifacts = beringia_artifacts::order(&beringia_artifacts::gate(q.gate)?, &registry)?;
    let mut errors: Vec<String> = beringia_artifacts::check(&artifacts, q.paths, &registry)?
        .into_iter()
        .map(|(name, error)| format!("STALE {name}: {error}"))
        .collect();

    let given: Vec<&str> = q.boot_args.split_whitespace().collect();
    for token in *tokens {
        if !given.contains(token) {
            errors.push(format!("boot args missing: {token}"));
        }
    }
    let golden = (!q.golden.is_empty()).then(|| Path::new(q.golden));
    if let Some(expected) = mode_golden.then(|| q.account.image()) {
        match golden {
            None => errors.push(format!("golden missing: {expected}")),
            Some(g) => {
                let name = g
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if name != expected {
                    errors.push(format!("golden is {name}, expected {expected}"));
                }
            }
        }
    }
    if !q.system_disk_present {
        if let Some(g) = golden.filter(|g| !g.is_file()) {
            errors.push(format!("golden not found: {}", g.display()));
        }
    }
    let (host_errors, host_warnings) = host_problems(&q.host, q.strict);
    errors.extend(host_errors);
    if !errors.is_empty() {
        for e in &errors {
            let _ = writeln!(err, "preflight: {e}");
        }
        return Err(format!("{} refused", q.gate));
    }
    for w in &host_warnings {
        let _ = writeln!(err, "preflight: {w}");
    }

    fs::create_dir_all(q.run_dir).map_err(|e| format!("{}: {e}", q.run_dir.display()))?;
    let git = manifest::git_info(&q.paths.repo)?;
    let mut hashes = Vec::new();
    for name in &artifacts {
        let a = registry.get(name).expect("ordered names are the registry's");
        let m = Path::new(&manifest::manifest_dir(a, q.paths)?).join("manifest.json");
        // a release may link none
        let digest = if m.is_file() {
            manifest::sha256_file(&m).map_err(|e| format!("{}: {e}", m.display()))?
        } else {
            String::new()
        };
        hashes.push((name.clone(), digest));
    }
    // computed once per image (kept beside it): reading the 40 GiB image was 29 s of every boot
    let golden_sha = match golden {
        Some(g) if g.is_file() => crate::install::warm::digest(g)?,
        _ => String::new(),
    };
    let golden_text = golden.map(|g| g.display().to_string()).unwrap_or_default();
    let data = json!({
        "gate": q.gate,
        "commit": git.commit,
        "git": git.json(),
        "artifacts": hashes.iter().cloned().collect::<BTreeMap<_, _>>(),
        "golden": golden_text,
        "golden_sha256": golden_sha,
        "boot_args": q.boot_args,
        "host": q.host.json(),
        "created_at": manifest::utc_now(),
    });
    let write = |name: &str, text: String| {
        let p = q.run_dir.join(name);
        fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
    };
    write("preflight.json", py::dumps_indent1(&data) + "\n")?;
    let artifacts_line: Vec<String> = hashes.iter().map(|(n, d)| format!("{n}:{d}")).collect();
    let lines = [
        format!("gate={}", q.gate),
        format!("commit={}", git.commit),
        format!("git_dirty={}", u8::from(git.dirty)),
        format!("artifacts={}", artifacts_line.join(",")),
        format!("golden={golden_text}"),
        format!("golden_sha256={golden_sha}"),
        format!("boot_args={}", q.boot_args),
        format!("host_load1={:.2}", q.host.load1),
    ];
    write("preflight.env", lines.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use beringia_core::rules::Account;
    use std::path::PathBuf;
    use std::process::Command;

    struct Tree {
        base: PathBuf,
        paths: Paths,
        run: PathBuf,
    }

    fn git(repo: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("git")
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    /// A repository with the registry's sources (a file for each, a placeholder in each directory), committed.
    fn tree(name: &str) -> Tree {
        let base = std::env::temp_dir().join(format!("beringia-preflight-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (repo, work, build) = (base.join("repo"), base.join("work"), base.join("build"));
        for d in [&repo, &work, &build] {
            fs::create_dir_all(d).unwrap();
        }
        for a in beringia_artifacts::builtin().0 {
            for s in &a.sources {
                let p = repo.join(s);
                if py::suffix(s).is_empty() {
                    fs::create_dir_all(&p).unwrap();
                    fs::write(p.join("placeholder"), "placeholder\n").unwrap();
                } else {
                    fs::create_dir_all(p.parent().unwrap()).unwrap();
                    fs::write(&p, "placeholder\n").unwrap();
                }
            }
        }
        git(&repo, &["init", "-q"]);
        git(
            &repo,
            &["-c", "user.email=t@example.com", "-c", "user.name=t", "add", "-A"],
        );
        git(
            &repo,
            &[
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=t",
                "commit",
                "-qm",
                "one",
            ],
        );
        let paths = Paths::new(&repo, &work, &build, None);
        Tree {
            run: base.join("run"),
            base,
            paths,
        }
    }

    impl Tree {
        fn built(&self, names: &[&str]) {
            let r = beringia_artifacts::builtin();
            for name in names {
                let a = r.get(name).unwrap();
                let dir = manifest::manifest_dir(a, &self.paths).unwrap();
                for o in &a.outputs {
                    let p = Path::new(&dir).join(if o == "." { "payload" } else { o });
                    fs::create_dir_all(p.parent().unwrap()).unwrap();
                    fs::write(&p, "output\n").unwrap();
                }
                manifest::write(a, &self.paths, &r).unwrap();
            }
        }

        fn run(&self, gate: &str, boot_args: &str, golden: &str, host: Host, strict: bool) -> (bool, String) {
            self.run_as(Account::Ready, gate, boot_args, golden, host, strict)
        }

        fn run_as(
            &self,
            account: Account,
            gate: &str,
            boot_args: &str,
            golden: &str,
            host: Host,
            strict: bool,
        ) -> (bool, String) {
            let mut err = Vec::new();
            let q = Request {
                gate,
                paths: &self.paths,
                run_dir: &self.run,
                boot_args,
                golden,
                account,
                host,
                strict,
                system_disk_present: false,
            };
            let ok = preflight(&q, &mut err).is_ok();
            (ok, String::from_utf8(err).unwrap())
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.run.join(name)).unwrap()
        }

        fn golden(&self, name: &str) -> String {
            let p = self.base.join(name);
            fs::write(&p, "image\n").unwrap();
            p.display().to_string()
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    const DISPLAY_ARGS: &str = "-v beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2";
    const PROBE: [&str; 3] = ["macos", "m2v-bridge", "gpud"];

    #[test]
    fn display_acceptance_requires_boot_tokens() {
        let t = tree("tokens");
        let (ok, err) = t.run(
            "display-acceptance",
            "-v debug=0x8 beringia_pci=1",
            "",
            Host::default(),
            false,
        );
        assert!(!ok);
        assert!(err.contains("preflight: boot args missing: beringia_metal=2"), "{err}");
        assert!(err.contains("preflight: golden missing: system.warm.img"), "{err}");
        assert!(!t.run.exists());
    }

    #[test]
    fn display_acceptance_boots_the_warm_golden() {
        let t = tree("warm");
        t.built(&[
            "macos",
            "m2v-bridge",
            "gpud",
            "cpu-bundle",
            "remote-client",
            "windows",
            "audio-hal",
            "chand",
            "displays-agent",
            "guest-agent",
        ]);
        let golden = t.golden("system.warm.img");
        let (ok, err) = t.run("display-acceptance", DISPLAY_ARGS, &golden, Host::default(), false);
        assert!(ok, "{err}");
        let env = t.read("preflight.env");
        // sha256 of "image\n"
        assert!(
            env.contains("golden_sha256=254eddf15d9534e3b20c55469077aa2f24f167aa4b897a36381d3e251e4829c2\n"),
            "{env}"
        );
        // the gate's artifacts in dependency order, each with its manifest's hash
        let names: Vec<&str> = env
            .lines()
            .find_map(|l| l.strip_prefix("artifacts="))
            .unwrap()
            .split(',')
            .map(|e| e.split_once(':').unwrap().0)
            .collect();
        assert_eq!(
            names,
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
    }

    #[test]
    fn the_preflight_accepts_the_modes_image_and_refuses_the_other() {
        let t = tree("mode");
        t.built(&[
            "macos",
            "m2v-bridge",
            "gpud",
            "cpu-bundle",
            "remote-client",
            "windows",
            "audio-hal",
            "chand",
            "displays-agent",
            "guest-agent",
        ]);
        let (own, warm) = (t.golden("system.own.img"), t.golden("system.warm.img"));
        let run = |a, g: &str| t.run_as(a, "display-acceptance", DISPLAY_ARGS, g, Host::default(), false);
        let (ok, err) = run(Account::Own, &warm);
        assert!(
            !ok && err.contains("golden is system.warm.img, expected system.own.img"),
            "{err}"
        );
        let (ok, err) = run(Account::Ready, &own);
        assert!(
            !ok && err.contains("golden is system.own.img, expected system.warm.img"),
            "{err}"
        );
        let (ok, err) = run(Account::Own, &own);
        assert!(ok, "{err}");
    }

    #[test]
    fn display_acceptance_refuses_another_golden() {
        let t = tree("other");
        t.built(&["macos", "m2v-bridge", "gpud", "cpu-bundle", "remote-client", "windows"]);
        let golden = t.golden("other.img");
        let (ok, err) = t.run("display-acceptance", DISPLAY_ARGS, &golden, Host::default(), false);
        assert!(!ok);
        assert!(err.contains("golden is other.img, expected system.warm.img"), "{err}");
        assert!(!t.run.exists());
    }

    #[test]
    fn a_release_tree_boots_on_its_own_artifacts() {
        // a user's machine (/opt/beringia: RELEASE, no git): its artifacts are the release's, linked from prebuilt/,
        // which a development tree's freshness rules call "inside the repository" (job g5c3-newmachine-9)
        let t = tree("release");
        let opt = t.base.join("opt");
        fs::create_dir_all(&opt).unwrap();
        fs::write(opt.join("RELEASE"), "version=0.1.0\ncommit=abc123\nkernel=k\n").unwrap();
        let golden = t.golden("system.warm.img");
        let paths = Paths::new(&opt, &t.paths.work, &t.paths.build, None);
        let mut err = Vec::new();
        let q = Request {
            gate: "display-acceptance",
            paths: &paths,
            run_dir: &t.run,
            boot_args: DISPLAY_ARGS,
            golden: &golden,
            account: Account::Ready,
            host: Host::default(),
            strict: false,
            system_disk_present: false,
        };
        assert!(preflight(&q, &mut err).is_ok(), "{}", String::from_utf8_lossy(&err));
        assert!(t.read("preflight.env").contains("commit=abc123\ngit_dirty=0\n"));

        // Existing self-contained system/macos.img passes preflight even after golden image is removed.
        fs::remove_file(&golden).unwrap();
        let mut err2 = Vec::new();
        let q2 = Request {
            system_disk_present: true,
            ..q
        };
        assert!(preflight(&q2, &mut err2).is_ok(), "{}", String::from_utf8_lossy(&err2));
    }

    #[test]
    fn preflight_env_records_manifest_hash() {
        let t = tree("hash");
        t.built(&PROBE);
        let (ok, err) = t.run("capture-probe", "", "", Host::default(), false);
        assert!(ok, "{err}");
        let env = t.read("preflight.env");
        for must in [
            "gate=capture-probe\n",
            "artifacts=macos:",
            ",gpud:",
            "golden=\n",
            "golden_sha256=\n",
            "commit=",
        ] {
            assert!(env.contains(must), "{must} in {env}");
        }
        let data: Value = serde_json::from_str(&t.read("preflight.json")).unwrap();
        let mut names: Vec<&String> = data["artifacts"].as_object().unwrap().keys().collect();
        names.sort();
        assert_eq!(names, ["gpud", "m2v-bridge", "macos"]);
        assert_eq!(data["gate"], "capture-probe");
        assert_eq!(
            data["host"],
            json!({"load1": 0.0, "instances": [], "modules": [], "processes": []})
        );
    }

    #[test]
    fn stale_artifacts_refuse() {
        let t = tree("stale");
        let (ok, err) = t.run("capture-probe", "", "", Host::default(), false);
        assert!(!ok);
        assert!(
            err.contains("preflight: STALE macos: manifest: no manifest at "),
            "{err}"
        );
        assert!(
            err.contains("preflight: STALE gpud: dependency stale: m2v-bridge"),
            "{err}"
        );
        assert!(!t.run.exists());
    }

    #[test]
    fn unknown_gate_writes_nothing() {
        let t = tree("unknown");
        let (ok, err) = t.run("__bogus__", "", "", Host::default(), false);
        assert!(!ok);
        assert_eq!(
            err,
            "preflight: unknown gate: __bogus__ (known: capture-agent, capture-presenter, capture-probe, \
             capture-soak, display-acceptance)\n"
        );
        assert!(!t.run.exists());
    }

    #[test]
    fn stray_gpud_and_active_instance_refuse() {
        let t = tree("stray");
        t.built(&PROBE);
        let host = Host {
            load1: 0.5,
            instances: vec!["inst0".into()],
            modules: vec!["beringia_host".into(), "beringia_xnu".into(), "ext4".into()],
            processes: vec![(1, "init".into()), (123, "beringia-gpud".into())],
        };
        let (ok, err) = t.run("capture-probe", "", "", host, false);
        assert!(!ok);
        assert!(err.contains("host: inst0 is active"), "{err}");
        assert!(!err.contains("ext4"), "{err}");
        assert!(err.contains("host: beringia-gpud is running (pid 123)"), "{err}");
        assert!(!t.run.exists());
    }

    #[test]
    fn high_load_warns_and_records_load1() {
        let t = tree("load");
        t.built(&PROBE);
        let host = Host {
            load1: 7.5,
            ..Host::default()
        };
        let (ok, err) = t.run("capture-probe", "", "", host, false);
        assert!(ok, "{err}");
        assert_eq!(
            err,
            "preflight: host: load1 7.5 above 4.0; the fps measurement may be invalid\n"
        );
        assert!(t.read("preflight.env").ends_with("host_load1=7.50\n"));
        let data: Value = serde_json::from_str(&t.read("preflight.json")).unwrap();
        assert_eq!(data["host"]["load1"], 7.5);
    }

    #[test]
    fn strict_host_makes_high_load_fatal() {
        let t = tree("strict");
        t.built(&PROBE);
        let host = Host {
            load1: 7.5,
            ..Host::default()
        };
        let (ok, err) = t.run("capture-probe", "", "", host, true);
        assert!(!ok);
        assert!(err.contains("host: load1 7.5 above 4.0"), "{err}");
        assert!(!t.run.exists());
    }

    #[test]
    fn host_reads_this_machine() {
        let h = Host::read();
        assert!(h.processes.iter().any(|(p, _)| *p == std::process::id()));
        assert!(h.processes.windows(2).all(|w| w[0] <= w[1]));
    }
    #[test]
    fn the_state_is_after_the_last_parenthesis() {
        assert_eq!(process_state("340889 (beringia-gpud) Z 340270 1 1"), Some('Z'));
        assert_eq!(process_state("12 (a (b) c) S 1 1"), Some('S'));
        assert_eq!(process_state(""), None);
    }

    #[test]
    fn zombies_are_not_running() {
        let proc = std::env::temp_dir().join(format!("beringia-preflight-proc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&proc);
        fs::create_dir_all(proc.join("77")).unwrap();
        fs::write(proc.join("77/comm"), "beringia-gpud\n").unwrap();
        fs::write(proc.join("77/stat"), "77 (beringia-gpud) Z 1 77 77 0\n").unwrap();
        let host = Host::read_from(&proc);
        assert!(host_problems(&host, false).0.is_empty(), "{host:?}");
        fs::write(proc.join("77/stat"), "77 (beringia-gpud) S 1 77 77 0\n").unwrap();
        let host = Host::read_from(&proc);
        assert_eq!(
            host_problems(&host, false).0,
            ["host: beringia-gpud is running (pid 77)"]
        );
        let _ = fs::remove_dir_all(&proc);
    }
}
