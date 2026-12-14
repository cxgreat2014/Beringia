// SPDX-License-Identifier: GPL-2.0-only
//! `beringia experiment [options]`: one experiment, start to finish, as root: boot a fresh snapshot of the golden image
//! (optionally patched), take screenshots, dump the threads of chosen processes with their user stacks, stop, harvest
//! macOS's own logs, and write summary.json / summary.txt into the run directory. With BERINGIA_INSTANCE the run is
//! that instance's, and another instance can run an experiment at the same time. Moved from scripts/run/experiment.sh
//! (migration step 5), with its options:
//!
//! - `--note TEXT`: what the experiment tests (meta.txt, summary)
//! - `--shots T1,T2,...`: seconds after the modules are loaded at which to take a screenshot (default 60,120,180)
//! - `--dump P1,P2,...`: after the last screenshot, dump the threads of these processes (process-name substrings)
//! - `--image-patch CMD`: before booting, run the shell command line CMD with the run's copy mounted read-write and its
//!   mount point appended as the last argument, from the repository root (for a container its Data volume, and
//!   BERINGIA_SYSTEM_ROOT the golden image's System volume, read-only: tools/disk/container-mount.sh)
//! - `--grep REGEX`: unified-log messages (or processes) matching REGEX into the summary; repeatable
//! - `--settle SECS`: wait this long after the last screenshot before stopping (default 30)
//! - `--do SECS:COMMAND`: at SECS seconds (the clock of --shots), run the shell command line COMMAND from the repository
//!   root; repeatable; output in actions.log
//! - `--keep-running`: leave XNU running at the end (no stop, no harvest)
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use beringia_core::Env;

use super::common::{build_modules, log, num, prep_mark, var};
use super::lock::Flock;
use super::sys::Sys;
use super::{console_check, disk, machine};

/// The options, as experiment.sh took them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub note: String,
    pub shots: Vec<u64>,
    pub dumps: Vec<String>,
    pub patch: String,
    pub greps: Vec<String>,
    pub settle: u64,
    pub actions: Vec<(u64, String)>,
    pub keep: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            note: String::new(),
            shots: vec![60, 120, 180],
            dumps: Vec::new(),
            patch: String::new(),
            greps: Vec::new(),
            settle: 30,
            actions: Vec::new(),
            keep: false,
        }
    }
}

/// experiment.sh's options, from its arguments.
pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut i = 0;
    let val = |i: usize, name: &str| args.get(i + 1).cloned().ok_or_else(|| format!("{name} wants a value"));
    while i < args.len() {
        match args[i].as_str() {
            "--note" => o.note = val(i, "--note")?,
            "--shots" => {
                let v = val(i, "--shots")?;
                o.shots = v
                    .split(',')
                    .filter(|t| !t.is_empty())
                    .map(|t| {
                        t.trim()
                            .parse()
                            .map_err(|_| format!("--shots: {t} is not a number of seconds"))
                    })
                    .collect::<Result<_, _>>()?;
            }
            "--dump" => {
                o.dumps = val(i, "--dump")?
                    .split(',')
                    .filter(|p| !p.is_empty())
                    .map(str::to_string)
                    .collect()
            }
            "--image-patch" => o.patch = val(i, "--image-patch")?,
            "--grep" => o.greps.push(val(i, "--grep")?),
            "--settle" => {
                o.settle = val(i, "--settle")?
                    .parse()
                    .map_err(|_| "--settle wants seconds".to_string())?
            }
            "--do" => {
                let v = val(i, "--do")?;
                let (t, c) = v
                    .split_once(':')
                    .filter(|(t, _)| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
                    .ok_or_else(|| "--do wants SECS:COMMAND".to_string())?;
                o.actions.push((t.parse().unwrap_or(0), c.to_string()));
            }
            "--keep-running" => {
                o.keep = true;
                i += 1;
                continue;
            }
            other => return Err(format!("unknown option {other} (beringia experiment --help)")),
        }
        i += 2;
    }
    Ok(o)
}

/// What happens when: a screenshot (None) or an action's command line, in time order; an action and a shot at the same
/// second: the action first.
pub fn timeline(o: &Options) -> Vec<(u64, Option<String>)> {
    let mut t: Vec<(u64, u8, Option<String>)> = o.shots.iter().map(|&s| (s, 1, None)).collect();
    t.extend(o.actions.iter().map(|(s, c)| (*s, 0, Some(c.clone()))));
    t.sort_by_key(|e| (e.0, e.1));
    t.into_iter().map(|(s, _, w)| (s, w)).collect()
}

/// This program, as a child: boot and stop run with their output set aside, as experiment.sh ran the scripts.
fn myself() -> Command {
    Command::new(std::env::current_exe().unwrap_or_else(|_| "beringia".into()))
}

fn apfs_loaded(env: &Env, sys: &Sys) -> bool {
    let has = || {
        sys.read("/proc/modules")
            .unwrap_or_default()
            .lines()
            .any(|l| l.starts_with("apfs "))
    };
    if has() {
        return true;
    }
    // another instance's experiment may be loading it at the same moment
    let ko = var(env, "BERINGIA_APFS_KO");
    let ok = if ko.is_empty() {
        sys.quiet("modprobe", ["apfs"])
    } else {
        sys.quiet("insmod", [ko])
    };
    ok || has()
}

fn drop_caches(sys: &Sys) {
    sys.quiet("sync", [] as [&str; 0]);
    let _ = sys.write("/proc/sys/vm/drop_caches", "1\n");
}

pub fn experiment(env: &Env, sys: &Sys, o: &Options) -> Result<(), String> {
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    if var(env, "BERINGIA_GOLDEN").is_empty() {
        return Err("BERINGIA_GOLDEN is empty: no golden image to copy (scripts/lib/env.sh)".into());
    }
    let bi: u32 = num(env, "bi", 0);
    let instance = if var(env, "BERINGIA_INSTANCE").is_empty() {
        String::new()
    } else {
        format!(" BERINGIA_INSTANCE={bi}")
    };
    // One experiment per instance at a time, from the disk copy on: boot's lock covers only the module load, so two
    // experiments started close together both made (and patched) a 30 GB copy before the second was refused.
    let state = var(env, "BERINGIA_STATE");
    let _ = fs::create_dir_all(sys.path(state));
    let _lock = Flock::take(&sys.path(format!("{state}/experiment.lock")), 0)
        .map_err(|e| format!("{state}/experiment.lock: {e}"))?
        .ok_or_else(|| format!("another experiment is running ({state}/experiment.lock)"))?;
    if machine::active(sys, bi) {
        return Err(format!(
            "a run of instance {bi} is still active: end it with{instance} beringia stop --run"
        ));
    }
    // boot runs with BERINGIA_NO_BUILD=1 below, so the modules are built here, before the disk copy
    build_modules(env, sys)?;
    let root = env.root().to_path_buf();
    for m in [
        format!("native/linux/host/{}.ko", var(env, "BERINGIA_HOST_MOD")),
        format!("native/linux/loader/{}.ko", var(env, "BERINGIA_XNU_MOD")),
    ] {
        if !root.join(&m).is_file() {
            return Err(format!("no {m} after the build"));
        }
    }
    let cache = match var(env, "BERINGIA_DYLD_CACHE") {
        "" => format!(
            "{}/final-root/System/Library/dyld/dyld_shared_cache_x86_64h",
            var(env, "BERINGIA_ASSETS")
        ),
        c => c.to_string(),
    };
    let sfx = var(env, "BERINGIA_SFX");
    let run_id = format!(
        "{}{}",
        sys.text("date", ["+%Y%m%d-%H%M%S"]).unwrap_or_default(),
        if sfx.is_empty() {
            String::new()
        } else {
            format!("-i{sfx}")
        }
    );
    let run_dir = format!("{}/{run_id}", var(env, "BERINGIA_RUNS_DIR"));
    log(&format!(
        "experiment {run_id}{}",
        if o.note.is_empty() {
            String::new()
        } else {
            format!(": {}", o.note)
        }
    ));
    let gate = var(env, "BERINGIA_GATE");
    if !gate.is_empty() {
        let ok = sys
            .tool("python3")
            .arg("-I")
            .arg(root.join("tests/gates/preflight.py"))
            .args(["--gate", gate, "--repo"])
            .arg(&root)
            .args([
                "--work",
                var(env, "BERINGIA_WORK"),
                "--build",
                var(env, "BERINGIA_BUILD"),
                "--run-dir",
                &run_dir,
            ])
            .args([
                "--boot-args",
                var(env, "BERINGIA_BOOT_ARGS"),
                "--golden",
                var(env, "BERINGIA_GOLDEN"),
            ])
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return Err(format!("the {gate} preflight failed"));
        }
        prep_mark("preflight");
    }
    let copy = disk::copy(env, sys, &run_id)?;
    prep_mark("disk (snapshot of the golden image)");
    if !o.patch.is_empty() {
        apfs_loaded(env, sys);
        log(&format!("patching the run's disk: {}", o.patch));
        // A snapshot is a block device of its own, a copy a file, mounted as tools/disk/container-mount.sh does it; for
        // a container that is its Data volume alone, and the System volume is read from the golden image (another
        // device: linux-apfs-rw must not write a container that has another mount).
        let script = r#"set -e; m=$(mktemp -d) g=$(mktemp -d) cm=$3/tools/disk/container-mount.sh
		trap "set +e; for d in \"$m\" \"$g\"; do if mountpoint -q \"\$d\"; then \"$cm\" -u \"\$d\"; fi; done
			rmdir \"$m\" \"$g\"" EXIT
		"$cm" -o readwrite "$1" "$m"
		if [ ! -e "$m/usr/share/firmlinks" ]; then "$cm" -o ro "$4" "$g"; export BERINGIA_SYSTEM_ROOT=$g; fi
		grep -q " $m apfs rw" /proc/mounts || { echo "error: the copy did not mount read-write" >&2; exit 1; }
		cd "$3"; MNT=$m bash -c "$2 \"\$MNT\"""#;
        let ok = sys
            .tool("unshare")
            .args([
                "-m",
                "--propagation",
                "private",
                "bash",
                "-c",
                script,
                "_",
                &copy,
                &o.patch,
            ])
            .arg(&root)
            .arg(var(env, "BERINGIA_GOLDEN"))
            // the image's changes are `"$BERINGIA_CLI" image patch ...`: this program, wherever it was started from
            .env("BERINGIA_CLI", std::env::current_exe().map_err(|e| e.to_string())?)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return Err("the image patch failed".into());
        }
        prep_mark("image patch (mount, write, unmount)");
    }
    // Copying the image fills Linux's page cache, which WSL's VM keeps from Windows until it is freed; on a 32 GB host
    // that has run Windows out of memory (2026-11-29). Drop the clean cache before booting and after the run.
    drop_caches(sys);
    prep_mark("sync and drop caches");

    // The host-side console log is one file WSL appends to at every VM start and never truncates: remember where this
    // run starts, so the extraction below reads only this run's part.
    let console_path = match (var(env, "BERINGIA_CONSOLE_LOG"), var(env, "BERINGIA_WIN_DIR")) {
        (c, _) if !c.is_empty() => c.to_string(),
        (_, w) if !w.is_empty() => format!("{w}/logs/wsl-console.log"),
        _ => String::new(),
    };
    let console_start = fs::metadata(&console_path).map(|m| m.len()).unwrap_or(0);

    let booted = myself()
        .args(["boot", "1"])
        .env("BERINGIA_RUN_ID", &run_id)
        .env("BERINGIA_DISK", &copy)
        .env("BERINGIA_NOTE", &o.note)
        .env("BERINGIA_NO_BUILD", "1")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !booted {
        return Err("the boot failed".into());
    }
    let t0 = Instant::now();
    if !std::path::Path::new(&run_dir).is_dir() {
        return Err(format!("the boot made no run directory {run_dir}"));
    }
    let meta = format!("{run_dir}/meta.txt");
    let append = |path: &str, text: &str| {
        if let Ok(mut f) = fs::OpenOptions::new().append(true).create(true).open(path) {
            let _ = f.write_all(text.as_bytes());
        }
    };
    if !o.patch.is_empty() {
        append(&meta, &format!("image_patch={}\n", o.patch));
    }
    if !gate.is_empty() {
        append(
            &meta,
            &fs::read_to_string(format!("{run_dir}/preflight.env")).unwrap_or_default(),
        );
    }
    log(&format!("running; run directory {run_dir}"));

    let prefix = var(env, "BERINGIA_LOG_PREFIX").to_string();
    let panicked = || machine::panicked(&prefix, &sys.text("dmesg", [] as [&str; 0]).unwrap_or_default());
    'timeline: for (t, what) in timeline(o) {
        while t0.elapsed().as_secs() < t {
            if panicked() {
                break 'timeline;
            }
            sleep(Duration::from_secs(1));
        }
        match what {
            None => {
                let ok = sys
                    .tool("python3")
                    .arg("-I")
                    .arg(root.join("tools/debug/fbshot.py"))
                    .args(["--series", &run_dir, &format!("fb-{t}s.png")])
                    .stdout(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                if !ok {
                    log(&format!("screenshot at {t}s failed"));
                }
            }
            Some(cmd) => {
                // a failing action must not end the experiment with XNU still running, nor read the timeline
                let out = sys
                    .tool("bash")
                    .args(["-c", &cmd])
                    .current_dir(&root)
                    .stdin(Stdio::null())
                    .output();
                let (rc, text) = match out {
                    Ok(o) => (
                        o.status.code().unwrap_or(1),
                        format!(
                            "{}{}",
                            String::from_utf8_lossy(&o.stdout),
                            String::from_utf8_lossy(&o.stderr)
                        ),
                    ),
                    Err(e) => (127, format!("{e}\n")),
                };
                append(
                    &format!("{run_dir}/actions.log"),
                    &format!("== {t}s: {cmd}\n{text}== exit {rc}\n"),
                );
                if rc != 0 {
                    log(&format!("action at {t}s exited {rc} (actions.log)"));
                }
            }
        }
    }
    if panicked() {
        log("XNU panicked");
    }

    if !o.dumps.is_empty() && !panicked() {
        let _ = fs::write(
            format!("{run_dir}/dmesg-before-dumps.txt"),
            sys.text("dmesg", [] as [&str; 0]).unwrap_or_default() + "\n",
        );
        let xnu = var(env, "BERINGIA_XNU_MOD");
        for p in &o.dumps {
            // from a marker on, and only this instance's lines: the kernel log is not cleared while another runs
            let mark = format!("{prefix} dump {p} of run {run_id}");
            let _ = sys.write("/dev/kmsg", &format!("{mark}\n"));
            let _ = sys.write(format!("/sys/module/{xnu}/parameters/dump"), &format!("{p}\n"));
            sleep(Duration::from_secs(3));
            let log_text = sys.text("dmesg", [] as [&str; 0]).unwrap_or_default();
            let dump: String = log_text
                .lines()
                .skip_while(|l| !l.contains(&mark))
                .filter(|l| l.contains(&prefix) && l.contains("BERINGIA dump"))
                .map(|l| format!("{}\n", l.split("BERINGIA dump: ").nth(1).unwrap_or("")))
                .collect();
            let dump_file = format!("{run_dir}/dump-{p}.txt");
            let _ = fs::write(&dump_file, dump);
            if std::path::Path::new(&cache).is_file() {
                let ok = fs::File::open(&dump_file)
                    .and_then(|input| {
                        let out = fs::File::create(format!("{run_dir}/dump-{p}-sym.txt"))?;
                        sys.tool("python3")
                            .arg("-I")
                            .arg(root.join("tools/debug/dyldsym.py"))
                            .arg(&cache)
                            .stdin(input)
                            .stdout(out)
                            .status()
                    })
                    .is_ok_and(|s| s.success());
                if !ok {
                    log(&format!("symbolizing the dump of {p} failed"));
                }
            }
        }
    }

    if o.keep {
        log(&format!(
            "left running (--keep-running): end it with{instance} beringia stop --run, then tools/debug/harvest.sh"
        ));
        return Ok(());
    }
    if !panicked() {
        sleep(Duration::from_secs(o.settle));
    }
    myself()
        .args(["stop", "--run"])
        .stdout(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    // the host-side console log holds every VM start since it was last rotated: keep this run's part, read from the
    // live file (the watchdog's copy lags by a poll and stops at 64 MB); without it, that copy from its start
    let (console, start) = if std::path::Path::new(&console_path).is_file() {
        (console_path.clone(), console_start)
    } else {
        (format!("{run_dir}/console.log"), 0)
    };
    if std::path::Path::new(&console).is_file() {
        let marker = format!("{prefix} run {run_id} begins");
        let part = fs::read(&console)
            .map(|b| {
                let b = &b[(start as usize).min(b.len())..];
                let text = String::from_utf8_lossy(b);
                let mut on = false;
                let mut out = String::new();
                for l in text.split_inclusive('\n') {
                    on = on || l.contains(&marker);
                    if on {
                        out.push_str(l);
                    }
                }
                out
            })
            .map_err(|e| log(&format!("warning: reading {console} failed: {e}")))
            .unwrap_or_default();
        let _ = fs::write(format!("{run_dir}/console-run.log"), &part);
        if part.is_empty() {
            log(&format!(
                "warning: no 'run {run_id} begins' marker in {console}; console-run.log is empty"
            ));
        }
    }
    if !apfs_loaded(env, sys) {
        log("no apfs module: the harvest will fail");
    }
    let harvested = sys
        .tool(&root.join("tools/debug/harvest.sh").display().to_string())
        .args([&copy, &format!("{run_dir}/macos-logs")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !harvested {
        log("harvest failed");
    }
    // the run's console copies hold only its own bytes: a line in meta.txt either way, and a warning when they do not
    let (check, rc) = console_check::run(std::path::Path::new(&run_dir), &run_id, &prefix);
    if rc != 0 {
        log(&format!(
            "warning: {} (beringia console-check)",
            check.trim_start_matches("console_check=")
        ));
    }
    append(&meta, &format!("{check}\n"));
    let mut summary = sys.tool("python3");
    summary
        .arg("-I")
        .arg(root.join("tools/debug/run-summary.py"))
        .arg(&run_dir);
    for g in &o.greps {
        summary.args(["--grep", g]);
    }
    let _ = summary.status();
    drop_caches(sys);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn options_parse_as_experiment_sh_did() {
        let o = parse(&args(&[
            "--note",
            "a test",
            "--shots",
            "5,10",
            "--dump",
            "WindowServer,Dock",
            "--image-patch",
            "python3 x.py",
            "--grep",
            "a|b",
            "--grep",
            "c",
            "--settle",
            "7",
            "--do",
            "3:tools/net/beringia-net.sh up",
            "--do",
            "90:echo a:b",
            "--keep-running",
        ]))
        .unwrap();
        assert_eq!(o.note, "a test");
        assert_eq!(o.shots, vec![5, 10]);
        assert_eq!(o.dumps, vec!["WindowServer", "Dock"]);
        assert_eq!(o.patch, "python3 x.py");
        assert_eq!(o.greps, vec!["a|b", "c"]);
        assert_eq!(o.settle, 7);
        assert_eq!(
            o.actions,
            vec![(3, "tools/net/beringia-net.sh up".into()), (90, "echo a:b".into())]
        );
        assert!(o.keep);
        assert_eq!(parse(&[]).unwrap(), Options::default());
        assert_eq!(parse(&args(&["--do", "x:y"])).unwrap_err(), "--do wants SECS:COMMAND");
        assert!(parse(&args(&["--bogus"]))
            .unwrap_err()
            .starts_with("unknown option --bogus"));
    }

    #[test]
    fn actions_and_shots_run_in_one_timeline() {
        let o = parse(&args(&[
            "--shots", "120,3", "--do", "3:a", "--do", "60:b", "--do", "3:c",
        ]))
        .unwrap();
        assert_eq!(
            timeline(&o),
            vec![
                (3, Some("a".to_string())),
                (3, Some("c".to_string())),
                (3, None),
                (60, Some("b".to_string())),
                (120, None)
            ]
        );
    }
}
