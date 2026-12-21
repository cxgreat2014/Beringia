// SPDX-License-Identifier: GPL-2.0-only
//! scripts/lib/env.sh as the scripts source it, with this crate's `beringia` behind it (`beringia env --shell`), and
//! the callers of what it gives. Moved from tests/tools/: test_boot_kernel.py, test_build_modules.py,
//! test_unifiedlog_default.py, test_runs_dir.py, test_hosted_cpus.py, test_halt_report.py, test_one_golden.py and
//! test_daemon_wiring.py, one module each.
//!
//! The Python found the program as $ROOT/target/beringia (cargo xtask build's link) and read the machine's HOME:
//! without that link, env.sh stopped with "no beringia program" and six of the files failed. Here the program is
//! named (BERINGIA_CLI, or the link in a copy of scripts/lib) and HOME, local.env and the configuration are the test's.
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn read(rel: &str) -> String {
    fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A fresh directory of the test's own.
fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-envsh-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// `bash -c '. REPO/scripts/lib/env.sh && SCRIPT'` with none of the machine's settings: no local.env, no
/// configuration, HOME a directory that does not exist; the program this crate built; then `vars`.
fn sourced(script: &str, vars: &[(&str, &str)]) -> Output {
    let mut c = Command::new("bash");
    c.arg("-c")
        .arg(format!(". \"$0/scripts/lib/env.sh\" && {script}"))
        .arg(repo())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", "/nonexistent")
        .env("BERINGIA_LOCAL_ENV", "")
        .env("BERINGIA_CONFIG", "/nonexistent")
        .env("BERINGIA_CLI", env!("CARGO_BIN_EXE_beringia"));
    for (k, v) in vars {
        c.env(k, v);
    }
    c.output().unwrap()
}

/// What `sourced` printed; it must succeed.
fn sourced_ok(script: &str, vars: &[(&str, &str)]) -> String {
    let o = sourced(script, vars);
    assert!(o.status.success(), "{script}: {}", text(&o.stderr));
    text(&o.stdout)
}

/// A copy of scripts/lib in `root`, without local.env, and the program where `cargo xtask build` links it
/// ($ROOT/target/beringia): env.sh in an empty environment finds it there.
fn copy_scripts_lib(root: &Path) {
    let lib = root.join("scripts/lib");
    fs::create_dir_all(&lib).unwrap();
    for e in fs::read_dir(repo().join("scripts/lib")).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), lib.join(e.file_name())).unwrap();
    }
    fs::create_dir_all(root.join("target")).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_beringia"), root.join("target/beringia")).unwrap();
}

/// `env -i HOME=... BERINGIA_ROOT=root VARS bash -c '. env.sh; SCRIPT'` on a copy of scripts/lib.
fn in_copy(root: &Path, script: &str, vars: &[(&str, &str)]) -> String {
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let mut c = Command::new("/bin/bash");
    c.arg("-c")
        .arg(format!(". \"$BERINGIA_ROOT/scripts/lib/env.sh\"; {script}"))
        .env_clear()
        .env("HOME", &home)
        .env("BERINGIA_ROOT", root);
    for (k, v) in vars {
        c.env(k, v);
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "bash rc={:?}: {}", o.status.code(), text(&o.stderr));
    text(&o.stdout)
}

/// One function of env.sh, as `sed -n '/^NAME()/,/^}/p'` takes it out.
fn function(name: &str) -> String {
    let all = read("scripts/lib/env.sh");
    let start = all.find(&format!("\n{name}() ")).expect(name) + 1;
    let end = all[start..].find("\n}\n").expect("the function's end") + start + 3;
    all[start..end].to_string()
}

/// Every `*.sh` under the repository's directory `dir`, symlinked directories not followed.
fn shell_scripts(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let ft = e.file_type().unwrap();
        if ft.is_dir() {
            shell_scripts(&p, out);
        } else if p.extension().is_some_and(|x| x == "sh") {
            out.push(p);
        }
    }
}

/// `git grep ARGS` in the repository: the matching lines (status 1, no match, is an empty answer).
fn git_grep(args: &[&str]) -> String {
    let o = Command::new("git")
        .args(["-c", "safe.directory=*", "-C"])
        .arg(repo())
        .arg("grep")
        .args(args)
        .output()
        .unwrap();
    assert!(
        matches!(o.status.code(), Some(0 | 1)),
        "git grep failed: {}",
        text(&o.stderr)
    );
    text(&o.stdout)
}

/// beringia_kernel: what a boot loads where no local.env names it (a new machine) — the kernel collection when
/// beringia setup linked one; a bare kernel has no corecrypto, nothing installs the kernel's PRNG and XNU panics in
/// random_cpu_init (osfmk/prng/prng_random.c:364; register_and_init_prng, :333, is corecrypto's call).
mod boot_kernel {
    use super::*;

    fn kernel(build: &Path, preset: Option<&str>) -> (i32, String) {
        let mut c = Command::new("bash");
        c.arg("-c")
            .arg(format!("{}\nberingia_kernel", function("beringia_kernel")))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("BERINGIA_BUILD", build);
        if let Some(k) = preset {
            c.env("BERINGIA_KERNEL", k);
        }
        let o = c.output().unwrap();
        (o.status.code().unwrap(), text(&o.stdout).trim().to_string())
    }

    #[test]
    fn the_kernel_collection_when_there_is_one() {
        let b = tmp("kc");
        fs::create_dir_all(b.join("kc")).unwrap();
        fs::write(b.join("kc/prelinkedkernel"), "kc").unwrap();
        assert_eq!(kernel(&b, None), (0, format!("{}/kc/prelinkedkernel", b.display())));
    }

    #[test]
    fn the_bare_kernel_before_any_collection() {
        let b = tmp("bare");
        assert_eq!(
            kernel(&b, None),
            (
                0,
                format!(
                    "{}/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped",
                    b.display()
                )
            )
        );
    }

    #[test]
    fn a_named_kernel_wins() {
        let b = tmp("named");
        fs::create_dir_all(b.join("kc")).unwrap();
        fs::write(b.join("kc/prelinkedkernel"), "kc").unwrap();
        assert_eq!(kernel(&b, Some("/x/kernel")), (0, "/x/kernel".to_string()));
    }
}

/// beringia_build_modules: the host and loader modules built (make rebuilds what changed) as the tree's owner, by
/// everything that boots — beringia boot, beringia experiment (crates/cli/src/run/common.rs build_modules) and the
/// warm-up (beringia image warm), which had only looked for them and refused on a machine whose runtime update had
/// just replaced the tree (job g5c3-newmachine-4: "no native/linux/host/beringia_host.ko: build the modules first").
mod build_modules {
    use super::*;

    /// The function run with a stand-in `make` that logs its arguments and fails for arguments with `fail_in`.
    fn build(root: &Path, fail_in: Option<&str>) -> (Output, String) {
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let log = root.join("make.log");
        let make = bin.join("make");
        fs::write(
            &make,
            format!(
                "#!/bin/sh\necho \"$*\" >> {}\ncase \"$*\" in *{}*) exit 2;; esac\n",
                log.display(),
                fail_in.unwrap_or("@@")
            ),
        )
        .unwrap();
        fs::set_permissions(&make, fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let o = Command::new("bash")
            .arg("-c")
            .arg(format!(
                "die() {{ echo \"error: $*\" >&2; exit 1; }}\n{}\nberingia_build_modules",
                function("beringia_build_modules")
            ))
            .env_clear()
            .env("PATH", path)
            .env("BERINGIA_ROOT", root)
            .env("LINUX_KDIR", "/k")
            .output()
            .unwrap();
        (o, fs::read_to_string(&log).unwrap_or_default())
    }

    #[test]
    fn both_modules_are_built_against_the_kernel_tree() {
        let d = tmp("modules");
        let (o, log) = build(&d, None);
        assert!(o.status.success(), "{}", text(&o.stderr));
        assert!(
            log.contains(&format!("-C {}/native/linux/host KDIR=/k", d.display())),
            "{log}"
        );
        assert!(
            log.contains(&format!("-C {}/native/linux/loader KDIR=/k", d.display())),
            "{log}"
        );
    }

    #[test]
    fn a_failed_build_stops_the_caller() {
        let d = tmp("modules-fail");
        let (o, _) = build(&d, Some("loader"));
        assert!(!o.status.success());
        assert!(text(&o.stderr).contains("native/linux/loader"), "{}", text(&o.stderr));
    }

    /// Text: that each booting command calls the build is wiring no unit can run here (they boot).
    #[test]
    fn every_booting_script_builds_them() {
        for rel in [
            "crates/cli/src/run/boot.rs",
            "crates/cli/src/run/experiment.rs",
            "crates/cli/src/install/warm.rs",
        ] {
            let s = read(rel);
            assert!(s.contains("build_modules("), "{rel}");
            assert!(!s.contains("build the modules first"), "{rel}");
        }
    }
}

/// The unified log's decoder where a user's machine has it: BERINGIA_UNIFIEDLOG defaults to the program
/// tools/debug/build-unifiedlog.sh builds and a release ships (work/deps/macos-UnifiedLogs); without it beringia debug
/// harvest wrote no unifiedlog.jsonl.gz and beringia image warm could not judge a warm-up boot (job
/// g5c3-newmachine-8).
mod unifiedlog_default {
    use super::*;

    #[test]
    fn a_users_machine_finds_the_shipped_decoder() {
        assert_eq!(
            sourced_ok("printf %s \"$BERINGIA_UNIFIEDLOG\"", &[("BERINGIA_WORK", "/w")]),
            "/w/deps/macos-UnifiedLogs/unifiedlog_iterator"
        );
    }

    #[test]
    fn a_named_one_wins() {
        assert_eq!(
            sourced_ok(
                "printf %s \"$BERINGIA_UNIFIEDLOG\"",
                &[("BERINGIA_WORK", "/w"), ("BERINGIA_UNIFIEDLOG", "/x/u")]
            ),
            "/x/u"
        );
    }

    /// The builder's text (it names the pin and builds --locked; it clones from the network, so it is not run);
    /// the pin is what env.sh gives the builder, a full commit id.
    #[test]
    fn the_builder_pins_its_source() {
        let s = read("tools/debug/build-unifiedlog.sh");
        assert!(s.contains("UNIFIEDLOGS_COMMIT"));
        assert!(s.contains("--locked"));
        let pin = sourced_ok("printf %s \"$UNIFIEDLOGS_COMMIT\"", &[("BERINGIA_WORK", "/w")]);
        assert!(
            pin.len() == 40 && pin.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{pin}"
        );
    }
}

/// Where a run's evidence goes on a machine without local.env (a user's): BERINGIA_RUNS_DIR, else the Windows-side
/// WIN_DIR/runs of a development machine, else BERINGIA_WORK/runs — never nowhere. beringia boot, desktop and
/// beringia image warm take it from there; only the watchdog's marker needs BERINGIA_WIN_DIR.
mod runs_dir {
    use super::*;

    fn runs_dir(vars: &[(&str, &str)]) -> String {
        sourced_ok("printf %s \"$BERINGIA_RUNS_DIR\"", vars)
    }

    #[test]
    fn a_users_machine_keeps_runs_in_its_work_directory() {
        assert_eq!(
            runs_dir(&[("BERINGIA_WORK", "/home/u/beringia-work")]),
            "/home/u/beringia-work/runs"
        );
    }

    #[test]
    fn a_development_machine_as_before() {
        assert_eq!(
            runs_dir(&[("BERINGIA_WORK", "/w"), ("BERINGIA_WIN_DIR", "/mnt/c/x")]),
            "/mnt/c/x/runs"
        );
        assert_eq!(
            runs_dir(&[
                ("BERINGIA_WORK", "/w"),
                ("BERINGIA_WIN_DIR", "/mnt/c/x"),
                ("BERINGIA_RUNS_DIR", "/r")
            ]),
            "/r"
        );
    }

    /// Text: the warm-up's source must not fall back to the Windows directory of its own (shell defaults that once
    /// lived in its script).
    #[test]
    fn no_script_needs_the_windows_directory_for_its_runs() {
        let s = read("crates/cli/src/install/warm.rs");
        assert!(!s.contains("BERINGIA_WIN_DIR:?"));
        assert!(!s.contains("${BERINGIA_RUNS_DIR:-$BERINGIA_WIN_DIR/runs}"));
    }

    /// Text: boot.rs's run directory is always there now; the watchdog's marker (BERINGIA_WIN_RUN) only with
    /// BERINGIA_WIN_DIR: a user's first warm-up boot died at `mkdir -p ""` (job g5c3-newmachine-6). A boot is needed
    /// to run it.
    #[test]
    fn the_watchdog_is_armed_only_where_there_is_one() {
        let s = read("crates/cli/src/run/boot.rs");
        let i = s.find("arm = format!(\"{win_run}/armed\")").unwrap();
        let if_at = s[..i].rfind("if ").unwrap();
        let line_start = s[..if_at].rfind('\n').unwrap();
        assert!(s[line_start..i].contains("if !win_run.is_empty() {"));
    }
}

/// How many hosted CPUs a run has: one default (eight, or half of the machine's where that is fewer), shared out
/// between the instances when two run at once.
mod hosted_cpus {
    use super::*;

    /// "NCPUS RUN_NCPUS RUN_LINUX_CPU" as env.sh gives them.
    fn cpus(vars: &[(&str, &str)]) -> String {
        sourced_ok(
            "echo \"$BERINGIA_NCPUS $BERINGIA_RUN_NCPUS $BERINGIA_RUN_LINUX_CPU\"",
            vars,
        )
        .trim()
        .to_string()
    }

    #[test]
    fn eight_or_half_of_the_machines_cpus() {
        // the rules count the configured CPUs, as `nproc --all` does
        let all: u32 = text(&Command::new("nproc").arg("--all").output().unwrap().stdout)
            .trim()
            .parse()
            .unwrap();
        let want = (all / 2).clamp(1, 8);
        assert_eq!(cpus(&[]), format!("{want} {want} auto"));
    }

    /// Text over the shell scripts: none may default the count itself.
    #[test]
    fn no_script_has_a_default_of_its_own() {
        let mut scripts = Vec::new();
        for d in ["scripts", "tests", "tools", "gpu"] {
            shell_scripts(&repo().join(d), &mut scripts);
        }
        let re = regex::Regex::new(r"BERINGIA_NCPUS:[-=]").unwrap();
        let mut bad = Vec::new();
        for p in scripts.iter().filter(|p| p.file_name().unwrap() != "env.sh") {
            let s = String::from_utf8_lossy(&fs::read(p).unwrap()).into_owned();
            for (n, line) in s.lines().enumerate() {
                if re.is_match(line) {
                    bad.push(format!("{}:{}", p.strip_prefix(repo()).unwrap().display(), n + 1));
                }
            }
        }
        assert_eq!(bad, Vec::<String>::new());
    }

    #[test]
    fn a_single_run_has_all_of_them() {
        assert_eq!(cpus(&[("BERINGIA_NCPUS", "8")]), "8 8 auto");
        assert_eq!(cpus(&[("BERINGIA_NCPUS", "6"), ("BERINGIA_LINUX_CPU", "3")]), "6 6 3");
    }

    #[test]
    fn each_instance_has_an_equal_part_one_after_the_other() {
        assert_eq!(cpus(&[("BERINGIA_NCPUS", "8"), ("BERINGIA_INSTANCE", "0")]), "8 4 auto");
        assert_eq!(cpus(&[("BERINGIA_NCPUS", "8"), ("BERINGIA_INSTANCE", "1")]), "8 4 auto");
        assert_eq!(cpus(&[("BERINGIA_NCPUS", "6"), ("BERINGIA_INSTANCE", "1")]), "6 3 auto");
        assert_eq!(cpus(&[("BERINGIA_NCPUS", "1"), ("BERINGIA_INSTANCE", "1")]), "1 1 auto");
    }

    #[test]
    fn an_instance_can_be_told_otherwise() {
        assert_eq!(
            cpus(&[
                ("BERINGIA_NCPUS", "8"),
                ("BERINGIA_INSTANCE", "1"),
                ("BERINGIA_NCPUS_1", "2")
            ]),
            "8 2 auto"
        );
        assert_eq!(
            cpus(&[
                ("BERINGIA_NCPUS", "8"),
                ("BERINGIA_INSTANCE", "1"),
                ("BERINGIA_LINUX_CPU_1", "12")
            ]),
            "8 4 12"
        );
    }

    /// Text: boot.rs takes the run's count from the rules or CLI overrides (a boot is needed to run it).
    #[test]
    fn boot_uses_the_runs_count_and_the_instances_parts() {
        let boot = read("crates/cli/src/run/boot.rs");
        assert!(
            boot.contains("let count: u32 = ov.cpus.unwrap_or_else(|| num(env, \"BERINGIA_RUN_NCPUS\", 1)).max(1);")
        );
        assert!(!boot.contains("1 + 4 * i"));
    }
}

/// A run whose XNU panicked is not a clean halt: beringia_panicked (scripts/lib/env.sh) finds this instance's
/// "XNU PANIC" line after this run's begin marker, and stop and every clean-halt check ask it. A panic leaves the
/// loader's state "halted" as XNU's own halt does, so "halted" alone once passed run 20261207-124923, which panicked
/// at boot (tests/e2e/chrome-desktop.sh read stop's "shut down and halted (launchd's path)"). That stop reports the
/// panic first is crates/cli/src/run/stop.rs's test.
mod halt_report {
    use super::*;

    // Kernel log lines as the loader and boot write them (native/linux/loader/hostcalls.c console_line, beringia
    // boot's marker).
    const BEGIN: &str = "[  900.000001] {p} run 20261207-000000 begins";
    const BOOTED: &str = "[  931.748536] {p} xnu0: apfs_vfsop_mount: BeringiaSystem mounted";
    const PANIC_MSG: &str =
        "[  932.157188] {p} xnu1: panic(cpu 1 caller 0xffffff8000000000):  initproc failed to start";
    const PANIC: &str = "[  932.170806] {p} XNU PANIC on cpu 1: panic";
    const HALT: &str = "[  990.000000] {p} xnu: halt (0): the run ended itself";

    fn log_as(prefix: &str, crlf: bool, lines: &[&str]) -> String {
        let end = if crlf { "\r\n" } else { "\n" };
        lines.iter().map(|l| l.replace("{p}", prefix) + end).collect()
    }

    fn log(lines: &[&str]) -> String {
        log_as("beringia0:", false, lines)
    }

    /// beringia_panicked on a log file with `text`, from a copy of scripts/lib without the machine's local.env.
    fn panicked_in(text: &str, instance: Option<&str>) -> bool {
        let root = tmp(&format!("panicked-{}", case_name()));
        copy_scripts_lib(&root);
        let f = root.join("kernel.log");
        fs::write(&f, text).unwrap();
        let mut vars = Vec::new();
        if let Some(i) = instance {
            vars.push(("BERINGIA_INSTANCE", i));
        }
        let out = in_copy(&root, &format!("beringia_panicked \"{}\"; echo $?", f.display()), &vars);
        let _ = fs::remove_dir_all(&root);
        out.trim() == "0"
    }

    /// A directory name of the case's own (the cases run in parallel).
    fn case_name() -> String {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst).to_string()
    }

    fn panicked(text: &str) -> bool {
        panicked_in(text, None)
    }

    #[test]
    fn a_panic_in_this_run() {
        assert!(panicked(&log(&[BEGIN, BOOTED, PANIC_MSG, PANIC])));
    }

    #[test]
    fn a_clean_run() {
        assert!(!panicked(&log(&[BEGIN, BOOTED, HALT])));
    }

    #[test]
    fn xnus_own_panic_text_is_not_the_loaders_line() {
        // XNU's console says panic( before the loader's line; only the loader's line means the run ended in a panic
        assert!(!panicked(&log(&[BEGIN, PANIC_MSG, HALT])));
    }

    #[test]
    fn a_console_copy_with_cr_line_ends() {
        assert!(panicked(&log_as("beringia0:", true, &[BEGIN, PANIC_MSG, PANIC])));
        assert!(!panicked(&log_as("beringia0:", true, &[BEGIN, PANIC, BEGIN, HALT])));
    }

    #[test]
    fn an_earlier_run_of_this_instance_does_not_count() {
        // the kernel log is kept when another instance runs: the last begin marker starts this run
        assert!(!panicked(&log(&[BEGIN, PANIC, BEGIN, BOOTED, HALT])));
        assert!(panicked(&log(&[BEGIN, HALT, BEGIN, PANIC])));
    }

    #[test]
    fn no_marker_counts_the_whole_log() {
        assert!(panicked(&log(&[BOOTED, PANIC])));
    }

    #[test]
    fn the_other_instance_panic_is_its_own() {
        let other = log_as("beringia1:", false, &[BEGIN, PANIC_MSG, PANIC]);
        let mine = log(&[BEGIN, BOOTED, HALT]);
        assert!(!panicked(&(mine.clone() + &other)));
        assert!(panicked_in(&(mine + &other), Some("1")));
        let theirs = log_as("beringia1:", false, &[BEGIN, BOOTED, HALT]) + &log(&[BEGIN, PANIC]);
        assert!(!panicked_in(&theirs, Some("1")));
    }

    #[test]
    fn no_log() {
        assert!(!panicked(""));
    }

    /// Text over the scripts: every clean-halt check (a shell script's "res clean-halt PASS") asks beringia_panicked.
    #[test]
    fn every_clean_halt_check_asks() {
        let found = git_grep(&["-l", "-E", "res clean-halt PASS", "--", "tests", "gpu", "scripts"]);
        let files: Vec<&str> = found.split_whitespace().collect();
        assert!(!files.is_empty(), "no clean-halt check found");
        for f in files {
            assert!(
                read(f).contains("beringia_panicked"),
                "{f}: its clean-halt check does not look for a panic"
            );
        }
    }
}

/// One golden image: scripts/lib/env.sh defines BERINGIA_GOLDEN, no entry point chooses its own, and none repairs
/// the operating system on its run's copy (the image carries what macOS needs).
mod one_golden {
    use super::*;

    /// An entry point that chooses its own golden image: a golden variable of its own (the plan's two names, or any
    /// BERINGIA_<ENTRY>_GOLDEN), a golden default under $BERINGIA_ASSETS, one of the single-volume images by name, or
    /// any non-empty assignment to BERINGIA_GOLDEN itself, wherever it is on the line (NAME=, export NAME=, env NAME=, a ; or
    /// && before it, ${NAME=}, ${NAME:=}), whatever image it names, unless a # comes first: a header that documents
    /// the variable (BERINGIA_GOLDEN=PATH) assigns nothing. Clearing it to empty (`BERINGIA_GOLDEN=""`) for a diskless
    /// kernel-only boot chooses no image, and reading the variable (`${BERINGIA_GOLDEN:-}`, `"$BERINGIA_GOLDEN"`) does
    /// not match either: the default must follow directly. In Python, a dict entry
    /// ("BERINGIA_GOLDEN": ...) and an item assignment (env["BERINGIA_GOLDEN"] = ...) choose one too; a lookup
    /// (env["BERINGIA_GOLDEN"], .get("BERINGIA_GOLDEN")) or a comparison (== ...) does not. (grep -E's syntax.)
    const OWN_GOLDEN: &str = concat!(
        r"(CHROME|REMOTE)_GOLDEN|BERINGIA_[A-Z0-9]+_GOLDEN|GOLDEN[:=-]+[$]BERINGIA_ASSETS",
        r"|system[.](cryptex|golden)[.]img",
        r#"|^([^#]*[^A-Za-z0-9_$#])?BERINGIA_GOLDEN:?=([^"'[:space:]]|"[^"]|'[^'])"#,
        "|[\"']BERINGIA_GOLDEN[\"'][[:space:]]*:",
        "|[[][\"']BERINGIA_GOLDEN[\"']][[:space:]]*=([^=]|$)"
    );
    /// The code the entry points and tests are made of. tools/ is not in it: tools/disk builds the golden image from
    /// the single-volume one (its input, named in usage text and comments), which is not choosing a golden.
    const SCOPE: [&str; 6] = [
        "scripts/*.sh",
        "scripts/*.py",
        "gpu/*.sh",
        "gpu/*.py",
        "tests/*.sh",
        "tests/*.py",
    ];
    const DEFINED_IN: &str = "scripts/lib/env.sh";
    /// A run that repairs the operating system: XNU's Preboot hide (the boot argument of a removed hosted patch) or a
    /// per-run step that makes the framework links or copies Safari's App cryptex in. The image builder (beringia
    /// image build) writes all of it as Apple's update has it. Comments count: they would describe a repair that no
    /// longer happens.
    const OS_REPAIR: &str = r"beringia_hide_preboot|framework-links[.]py|app-cryptex[.]sh|safari-app[.]sh";
    /// ... and XNU's side of the hide (beringia_preboot_hidden() and cryptexd's exemption from it, hosted 0039 and
    /// 0049 until the series was re-exported without them) must not come back into the patch series, e.g. through
    /// beringia xnu export from a source tree that still has those commits.
    const XNU_HIDE: &str = r"beringia_hide_preboot|preboot_hidden";

    /// The default follows the account mode: a new install's image is the one its user sets up; said ready, or with
    /// a warmed image there already, the warmed one.
    #[test]
    fn env_default_is_the_account_modes_golden() {
        let root = tmp("golden-default");
        copy_scripts_lib(&root);
        let script = "echo \"$BERINGIA_GOLDEN\"; echo \"$BERINGIA_ASSETS\"; bash -c 'echo \"$BERINGIA_GOLDEN $BERINGIA_ACCOUNT_MODE\"'";
        let run = |vars: &[(&str, &str)]| -> [String; 3] {
            let out = in_copy(&root, script, vars);
            let lines: Vec<String> = out.lines().map(String::from).collect();
            lines.try_into().unwrap_or_else(|_| panic!("{out}"))
        };
        let [golden, assets, child] = run(&[]);
        assert_eq!(golden, format!("{assets}/system.own.img"));
        // exported: the processes an entry point starts (beringia experiment, boot) boot the image it logged
        assert_eq!(child, format!("{golden} own"));
        let [golden, assets, child] = run(&[("BERINGIA_ACCOUNT_MODE", "ready")]);
        assert_eq!(golden, format!("{assets}/system.warm.img"));
        assert_eq!(child, format!("{golden} ready"));
        // an install from before the choice: its warmed image and provenance are there, nothing is configured
        let dir = root.join("assets-warm");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("system.warm.img"), "").unwrap();
        fs::write(dir.join("system.warm.img.provenance"), "").unwrap();
        let [golden, _, child] = run(&[("BERINGIA_ASSETS", dir.to_str().unwrap())]);
        assert_eq!(golden, format!("{}/system.warm.img", dir.display()));
        assert_eq!(child, format!("{golden} ready"));
        let [golden, _, _] = run(&[
            ("BERINGIA_ASSETS", dir.to_str().unwrap()),
            ("BERINGIA_ACCOUNT_MODE", "own"),
        ]);
        assert_eq!(golden, format!("{}/system.own.img", dir.display()));
    }

    #[test]
    fn local_env_and_the_caller_override_the_default() {
        let other = "/elsewhere/other.img";
        let root = tmp("golden-local");
        copy_scripts_lib(&root);
        fs::write(root.join("local.env"), format!(": \"${{BERINGIA_GOLDEN:={other}}}\"\n")).unwrap();
        assert_eq!(in_copy(&root, "echo \"$BERINGIA_GOLDEN\"", &[]), format!("{other}\n"));
        let root = tmp("golden-caller");
        copy_scripts_lib(&root);
        assert_eq!(
            in_copy(&root, "echo \"$BERINGIA_GOLDEN\"", &[("BERINGIA_GOLDEN", other)]),
            format!("{other}\n")
        );
        // set and empty: no golden image (boot then boots no copy; experiment refuses), not the default
        assert_eq!(
            in_copy(&root, "echo \"[$BERINGIA_GOLDEN]\"", &[("BERINGIA_GOLDEN", "")]),
            "[]\n"
        );
    }

    #[test]
    fn the_pattern_tells_a_choice_from_a_read() {
        let chooses = [
            "export BERINGIA_GOLDEN=/x/other.img",
            "\tBERINGIA_GOLDEN=\"$img\" boot.sh",
            ": \"${BERINGIA_GOLDEN:=/x/other.img}\"",
            ": \"${BERINGIA_GOLDEN=$BERINGIA_WORK/other.img}\"",
            "golden=${BERINGIA_JOINT_GOLDEN:-x}",
            "cp \"$BERINGIA_ASSETS/system.cryptex.img\" .",
            "env BERINGIA_RUN_ID=x BERINGIA_GOLDEN=/x/other.img \"$BERINGIA_CLI\" boot",
            "cd \"$root\" && BERINGIA_GOLDEN=/x/other.img \"$BERINGIA_CLI\" experiment",
            "x=1;BERINGIA_GOLDEN=/x",
            "env = {\"PATH\": p, \"BERINGIA_GOLDEN\": str(img)}",
            "os.environ['BERINGIA_GOLDEN'] = img",
            "env[\"BERINGIA_GOLDEN\"]=img",
        ];
        let reads = [
            "log \"golden: $BERINGIA_GOLDEN\"",
            ": \"${BERINGIA_GOLDEN:?no golden}\"",
            "g=${BERINGIA_GOLDEN:-}",
            "env BERINGIA_DISK=\"$copy\" \"$BERINGIA_CLI\" boot",
            "echo \"golden=$BERINGIA_GOLDEN\"",
            "[ \"$BERINGIA_GOLDEN\" = \"$g\" ]",
            "#   BERINGIA_GOLDEN=PATH           with no BERINGIA_DISK: boot a fresh copy of this image",
            "g = os.environ[\"BERINGIA_GOLDEN\"]",
            "g = env.get(\"BERINGIA_GOLDEN\", \"\")",
            "if env[\"BERINGIA_GOLDEN\"] == img:",
            "\texport BERINGIA_GOLDEN=\"\"",
            "BERINGIA_GOLDEN='' boot",
        ];
        let cases = chooses
            .iter()
            .map(|l| (l, true))
            .chain(reads.iter().map(|l| (l, false)));
        for (line, want) in cases {
            use std::io::Write;
            let mut grep = Command::new("grep")
                .args(["-q", "-E", OWN_GOLDEN])
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            grep.stdin
                .take()
                .unwrap()
                .write_all(format!("{line}\n").as_bytes())
                .unwrap();
            let matched = grep.wait().unwrap().success();
            assert_eq!(matched, want, "{line:?}: matched={matched}");
        }
    }

    /// Text over the entries: what it protects is that no line of them chooses an image.
    #[test]
    fn no_entry_picks_its_own_golden() {
        let exclude = format!(":(exclude){DEFINED_IN}");
        let mut args = vec!["-n", "-I", "-E", OWN_GOLDEN, "--"];
        args.extend(SCOPE);
        args.push(&exclude);
        let found = git_grep(&args);
        assert!(
            found.is_empty(),
            "these lines choose a golden image of their own; read BERINGIA_GOLDEN ({DEFINED_IN}) instead:\n{found}"
        );
    }

    #[test]
    fn no_entry_repairs_the_os() {
        let mut args = vec!["-n", "-I", "-E", OS_REPAIR, "--"];
        args.extend(SCOPE);
        let found = git_grep(&args);
        assert!(
            found.is_empty(),
            "these lines repair the operating system on a run's copy (or say so); the image carries it (beringia \
             image build):\n{found}"
        );
    }

    #[test]
    fn the_preboot_hide_stays_out_of_xnu() {
        let found = git_grep(&["-n", "-I", "-E", XNU_HIDE, "--", "patches/xnu/series", "patches/xnu"]);
        assert!(
            found.is_empty(),
            "XNU's Preboot hide (the old hosted 0039/0049) is back in the patch series; the golden image has a real \
             Preboot volume:\n{found}"
        );
    }
}

/// How a run starts the Linux daemons that macOS's devices need (moved from tests/tools/test_audiod.py when the
/// daemons became crates/audiod and crates/fsd, migration step 4): the paths come from scripts/lib/env.sh, the sound
/// goes to the desktop's window, and the format is the ABI's. Apart from the first, text checks: they protect the
/// wiring between the run's code, the scripts and the daemons, which only a boot exercises.
mod daemon_wiring {
    use super::*;

    #[test]
    fn env_names_the_rust_daemons() {
        let out = sourced_ok("export -p", &[("BERINGIA_BUILD", "/b")]);
        assert!(
            out.contains("declare -x BERINGIA_AUDIOD=\"/b/target/release/beringia-audiod\""),
            "{out}"
        );
        assert!(
            out.contains("declare -x BERINGIA_FSD=\"/b/target/release/beringia-fsd\""),
            "{out}"
        );
    }

    #[test]
    fn the_callers_use_the_variables() {
        assert!(read("tools/fs/beringia-fs.sh").contains("fsd=$BERINGIA_FSD\n"));
        assert!(read("tests/fs/run.sh").contains("fsd=$BERINGIA_FSD\n"));
        assert!(read("tests/e2e/chrome-desktop.sh").contains("\"$BERINGIA_AUDIOD\" --device"));
        for rel in [
            "crates/cli/src/desktop/display.rs",
            "tools/fs/beringia-fs.sh",
            "tests/fs/run.sh",
            "tests/e2e/chrome-desktop.sh",
        ] {
            let text = read(rel);
            for old in ["tools/audio/beringia-audiod", "beringia-fsd-linux", "fstest.py"] {
                assert!(!text.contains(old), "{rel}: {old}");
            }
        }
    }

    #[test]
    fn the_display_side_starts_and_ends_the_player() {
        let text = read("crates/cli/src/desktop/display.rs");
        assert!(text.contains("audiod: PathBuf::from(var(env, \"BERINGIA_AUDIOD\"))"));
        assert!(text.contains("var(env, \"BERINGIA_AUDIO_DEV\")"));
    }

    #[test]
    fn the_sound_goes_to_the_desktops_window() {
        // beringia-windows.exe plays it (crates/windows/src/sound): audiod listens on the instance's AF_VSOCK port
        let text = read("crates/cli/src/desktop/display.rs");
        assert!(text.contains("\"--listen-vsock\""));
        assert!(text.contains("&(47851 + inst).to_string()"));
        assert!(
            !text.contains("PulseServer"),
            "no WSLg PulseAudio: it crackles, and the window is always there"
        );
        assert!(read("crates/windows/src/app.rs").contains("port: 47851 + n"));
    }

    #[test]
    fn the_format_comes_from_the_abi() {
        assert!(read("native/include/beringia/abi.h").contains("struct beringia_audio_hello"));
        // the daemon's code, not its unit tests (which check the hello's bytes against the numbers)
        let src: String = ["socket.rs", "main.rs"]
            .iter()
            .map(|f| {
                let t = read(&format!("crates/audiod/src/{f}"));
                t.split("#[cfg(test)]").next().unwrap().to_string()
            })
            .collect();
        assert!(src.contains("beringia_audio_hello"));
        assert!(!regex::Regex::new(r"\b48000\b").unwrap().is_match(&src));
        assert!(read("crates/windows/src/sound/wire.rs").contains("beringia_abi::beringia_audio_hello"));
    }
}
