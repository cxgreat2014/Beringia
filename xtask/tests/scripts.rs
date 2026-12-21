// SPDX-License-Identifier: GPL-2.0-only
//! The repository's shell scripts, run with bash or sh on temporary trees with stand-ins for the programs they call,
//! and the checks over the entries' text. Moved from tests/tools/: test_wslconfig.py, test_wsl_logs.py,
//! test_open_app.py, test_display_acceptance_image_patch.py, test_image_patch_data_only.py,
//! test_entries_boot_the_golden_account.py, test_audio_install.py and test_chan_mux_place.py, one module each.
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use regex::Regex;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().unwrap()
}

fn read(rel: &str) -> String {
    fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A fresh directory of the test's own; removed when dropped.
struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("xtask-scripts-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = Command::new("chmod").arg("-R").arg("u+rwX").arg(&self.0).status();
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An executable script.
fn script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn path_with(bin: &Path) -> String {
    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())
}

/// The shell scripts under the repository's directory `rel`, in order, symlinked directories not followed.
fn shell_scripts(rel: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "sh") {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&repo().join(rel), &mut out);
    out.sort();
    out
}

/// scripts/host/wslconfig.sh places the reservation above 4 GiB inside the RAM the firmware's map shows.
mod wslconfig {
    use super::*;

    const LOW: &str = "[    0.000000] BIOS-e820: [mem 0x0000000000200000-0x00000000f7ffffff] usable\n";

    fn suggest(top: u64, args: &[&str]) -> Output {
        let t = Tmp::new(&format!("wslconfig-{top:x}-{}", args.join("-")));
        let e820 = t.0.join("map.e820");
        fs::write(
            &e820,
            format!("{LOW}[    0.000000] BIOS-e820: [mem 0x0000000100000000-0x{top:016x}] usable\n"),
        )
        .unwrap();
        Command::new("bash")
            .arg(repo().join("scripts/host/wslconfig.sh"))
            .args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("WSLCONFIG_E820", &e820)
            .output()
            .unwrap()
    }

    #[test]
    fn at_8_gib_with_16_gb_and_more() {
        for top in [0x4_07ff_ffff, 0x6_07ff_ffff] {
            // memory=16GB, memory=24GB
            let r = suggest(top, &[]);
            let out = text(&r.stdout);
            assert!(r.status.success(), "{out}{}", text(&r.stderr));
            assert!(out.contains(
                "kernelCommandLine=memmap=3G$0x20000000 memmap=5G$0x200000000 nopti ibt=off nmi_watchdog=0\n"
            ));
            assert!(out.contains("BERINGIA_CARVE=0x20000000:0xc0000000,0x200000000:0x140000000\n"));
        }
    }

    #[test]
    fn as_high_as_it_fits_with_less() {
        let r = suggest(0x3_07ff_ffff, &[]); // memory=12GB
        assert!(r.status.success(), "{}{}", text(&r.stdout), text(&r.stderr));
        assert!(text(&r.stdout).contains("memmap=5G$0x1c0000000 "));
        let r = suggest(0x3_07ff_ffff, &["3", "4"]);
        assert!(text(&r.stdout).contains("memmap=4G$0x200000000 "));
    }

    #[test]
    fn refused_when_it_does_not_fit() {
        let r = suggest(0x2_07ff_ffff, &[]); // memory=8GB
        assert!(!r.status.success());
        let out = text(&r.stdout);
        assert!(out.contains("do not fit above 4 GiB"), "{out}");
        assert!(!out.contains("kernelCommandLine"));
    }
}

/// scripts/host/wsl-logs.sh on a temporary root (--root): the files it writes, --check, and a second run.
mod wsl_logs {
    use super::*;

    /// Ubuntu 24.04's /etc/logrotate.d/rsyslog (rsyslog 8.2312.0-3ubuntu9).
    const UBUNTU_LOGROTATE: &str = "/var/log/syslog
/var/log/mail.log
/var/log/kern.log
/var/log/auth.log
/var/log/user.log
/var/log/cron.log
{
\trotate 4
\tweekly
\tmissingok
\tnotifempty
\tcompress
\tdelaycompress
\tsharedscripts
\tpostrotate
\t\t/usr/lib/rsyslog/rsyslog-rotate
\tendscript
}
";
    const MAXSIZE: &str = "\tmaxsize 50M\n";
    const JOURNALD: &str = "etc/systemd/journald.conf.d/beringia.conf";
    const RSYSLOG: &str = "etc/rsyslog.d/10-beringia-kmsg.conf";
    const LOGROTATE: &str = "etc/logrotate.d/rsyslog";
    const TIMER: &str = "etc/systemd/system/logrotate.timer.d/beringia.conf";
    const BACKUP: &str = "var/backups/beringia-wsl-logs/logrotate.d-rsyslog";

    /// A root with Ubuntu's logrotate file, and stand-ins for the services' programs that leave a trace: none may
    /// run under --root.
    struct Root {
        tmp: Tmp,
        root: PathBuf,
        bin: PathBuf,
        trace: PathBuf,
    }

    impl Root {
        fn new(name: &str) -> Root {
            let tmp = Tmp::new(&format!("wsl-logs-{name}"));
            let root = tmp.0.join("root");
            fs::create_dir_all(root.join("etc/logrotate.d")).unwrap();
            fs::write(root.join(LOGROTATE), UBUNTU_LOGROTATE).unwrap();
            let bin = tmp.0.join("bin");
            fs::create_dir_all(&bin).unwrap();
            let trace = tmp.0.join("trace");
            for tool in ["systemctl", "rsyslogd", "logrotate", "journalctl"] {
                script(
                    &bin.join(tool),
                    &format!("#!/bin/sh\necho \"{tool} $*\" >> \"{}\"\n", trace.display()),
                );
            }
            Root { tmp, root, bin, trace }
        }

        fn run(&self, args: &[&str]) -> Output {
            Command::new("bash")
                .arg(repo().join("scripts/host/wsl-logs.sh"))
                .arg("--root")
                .arg(&self.root)
                .args(args)
                .env_clear()
                .env("PATH", path_with(&self.bin))
                .output()
                .unwrap()
        }

        fn read(&self, rel: &str) -> String {
            fs::read_to_string(self.root.join(rel)).unwrap()
        }

        fn write(&self, rel: &str, s: &str) {
            fs::write(self.root.join(rel), s).unwrap();
        }

        /// relative path -> (bytes, mtime in ns) of every file under the root.
        fn snapshot(&self) -> BTreeMap<String, (Vec<u8>, i128)> {
            fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, (Vec<u8>, i128)>) {
                for e in fs::read_dir(dir).unwrap().flatten() {
                    let p = e.path();
                    if e.file_type().unwrap().is_dir() {
                        walk(base, &p, out);
                    } else {
                        let m = fs::metadata(&p).unwrap();
                        let ns = m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128;
                        let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
                        out.insert(rel, (fs::read(&p).unwrap(), ns));
                    }
                }
            }
            let mut out = BTreeMap::new();
            walk(&self.root, &self.root, &mut out);
            out
        }
    }

    fn both(o: &Output) -> String {
        text(&o.stdout) + &text(&o.stderr)
    }

    #[test]
    fn check_reports_and_changes_nothing() {
        let r = Root::new("check");
        let before = r.snapshot();
        let o = r.run(&["--check"]);
        assert_eq!(o.status.code(), Some(1), "{}", both(&o));
        let out = text(&o.stdout);
        for rel in [JOURNALD, RSYSLOG, LOGROTATE, TIMER] {
            assert!(out.contains(&format!("differs  /{rel}")), "{out}");
        }
        assert!(out.contains("+\tmaxsize 50M"), "the diff for the existing file: {out}");
        assert_eq!(r.snapshot(), before);
        assert!(!r.trace.exists());
    }

    #[test]
    fn install_writes_the_files() {
        let r = Root::new("install");
        let o = r.run(&[]);
        assert!(o.status.success(), "{}", both(&o));
        let journald = r.read(JOURNALD);
        assert!(journald.contains("[Journal]\n"));
        for line in [
            "SystemMaxUse=6G",
            "SystemMaxFileSize=128M",
            "SystemMaxFiles=500",
            "RuntimeMaxUse=64M",
        ] {
            assert!(journald.contains(&format!("\n{line}\n")), "{line}");
        }
        assert!(r.read(RSYSLOG).ends_with("\nif $inputname == \"imklog\" then stop\n"));
        assert!(r.read(TIMER).contains("[Timer]\nOnCalendar=\nOnCalendar=hourly\n"));
        // the package's file: one line added after "weekly", the rest as it was
        assert_eq!(
            r.read(LOGROTATE),
            UBUNTU_LOGROTATE.replace("\tweekly\n", &format!("\tweekly\n{MAXSIZE}"))
        );
        assert_eq!(r.read(BACKUP), UBUNTU_LOGROTATE);
        for rel in [JOURNALD, RSYSLOG, LOGROTATE, TIMER] {
            assert_eq!(fs::metadata(r.root.join(rel)).unwrap().mode() & 0o777, 0o644, "{rel}");
        }
        let mut names: Vec<String> = fs::read_dir(r.root.join("etc"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["logrotate.d", "rsyslog.d", "systemd"], "no temporary file left");
        assert!(!r.trace.exists(), "a service was touched under --root");
    }

    #[test]
    fn second_run_changes_nothing() {
        let r = Root::new("second");
        assert!(r.run(&[]).status.success());
        let after_first = r.snapshot();
        let o = r.run(&[]);
        assert!(o.status.success(), "{}", both(&o));
        assert!(!text(&o.stdout).contains("wrote"));
        assert_eq!(r.snapshot(), after_first, "same bytes, not even rewritten");
        let o = r.run(&["--check"]);
        assert!(o.status.success(), "{}", both(&o));
        assert_eq!(text(&o.stdout).matches("ok       /").count(), 4);
    }

    #[test]
    fn existing_maxsize_is_replaced_once_and_backup_kept() {
        let r = Root::new("maxsize");
        let older = UBUNTU_LOGROTATE.replace("\tweekly\n", "\tweekly\n\tmaxsize 1G\n\tmaxsize 2G\n");
        r.write(LOGROTATE, &older);
        assert!(r.run(&[]).status.success());
        assert_eq!(
            r.read(LOGROTATE),
            UBUNTU_LOGROTATE.replace("\tweekly\n", &format!("\tweekly\n{MAXSIZE}"))
        );
        assert_eq!(r.read(BACKUP), older);
        // a later change does not overwrite the first saved original
        r.write(LOGROTATE, &older.replace("1G", "3G"));
        assert!(r.run(&[]).status.success());
        assert_eq!(r.read(BACKUP), older);
    }

    #[test]
    fn stanza_without_period_gets_maxsize_after_brace() {
        let r = Root::new("noperiod");
        r.write(LOGROTATE, "/var/log/syslog\n{\n\trotate 4\n}\n");
        assert!(r.run(&[]).status.success());
        assert_eq!(
            r.read(LOGROTATE),
            format!("/var/log/syslog\n{{\n{MAXSIZE}\trotate 4\n}}\n")
        );
    }

    #[test]
    fn without_rsyslog_logrotate_file() {
        let r = Root::new("nofile");
        fs::remove_file(r.root.join(LOGROTATE)).unwrap();
        let o = r.run(&[]);
        assert!(o.status.success(), "{}", both(&o));
        assert!(text(&o.stdout).contains("missing  /etc/logrotate.d/rsyslog"));
        assert!(!r.root.join(LOGROTATE).exists());
        assert!(r.root.join(JOURNALD).exists());
    }

    /// The real logrotate reads the file (where it is installed, as the Python's skip had it: the result is
    /// logrotate's own reading).
    #[test]
    fn logrotate_accepts_the_file() {
        let found = std::env::var("PATH")
            .unwrap()
            .split(':')
            .map(|d| Path::new(d).join("logrotate"))
            .find(|p| p.is_file());
        let Some(logrotate) = found else {
            eprintln!("skipped: no logrotate");
            return;
        };
        let r = Root::new("logrotate");
        assert!(r.run(&[]).status.success());
        let o = Command::new(logrotate)
            .arg("-d")
            .arg("-s")
            .arg(r.tmp.0.join("logrotate.state"))
            .arg(r.root.join(LOGROTATE))
            .output()
            .unwrap();
        let err = text(&o.stderr);
        assert!(!err.contains("unknown option"), "{err}");
        assert!(
            !err.contains(&format!("error: {}", r.root.join(LOGROTATE).display())),
            "{err}"
        );
        // 50M, as logrotate read it
        assert!(err.contains("log files >= 52428800 are rotated earlier"), "{err}");
    }

    #[test]
    fn unknown_argument() {
        let r = Root::new("unknown");
        let o = r.run(&["--bogus"]);
        assert_eq!(o.status.code(), Some(1));
        assert!(text(&o.stderr).contains("unknown argument"));
    }
}

/// tools/macos/open-app.sh opens an application by its bundle path, and the entries give it one.
///
/// An application an image patch copies into /Applications is not in LaunchServices' database: on the warm golden
/// image that database was built before the copy, and `open -a NAME` answers "Unable to find application named
/// 'Google Chrome'" (run 20261209-080428). A path needs no database. Here the script runs with a stand-in for
/// /usr/bin/open.
mod open_app {
    use super::*;

    /// The script's status, stdout and the arguments the stand-in `open` was given.
    fn run_script(name: &str, args: &[&str]) -> (Output, Vec<String>) {
        let t = Tmp::new(&format!("open-app-{name}"));
        let fake = t.0.join("open");
        script(
            &fake,
            &format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf \"%s\\n\" \"$a\"; done > \"{}/argv\"\n",
                t.0.display()
            ),
        );
        let text_of = read("tools/macos/open-app.sh").replace("/usr/bin/open", fake.to_str().unwrap());
        assert!(text_of.contains(fake.to_str().unwrap()));
        let copy = t.0.join("open-app.sh");
        fs::write(&copy, text_of).unwrap();
        let o = Command::new("sh")
            .arg(&copy)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("BERINGIA_OPEN_ROUNDS", "0")
            .output()
            .unwrap();
        let argv = fs::read_to_string(t.0.join("argv")).unwrap();
        let mut argv: Vec<String> = argv.split('\n').map(String::from).collect();
        argv.pop();
        (o, argv)
    }

    #[test]
    fn a_bundle_path_is_opened_as_a_path() {
        let (o, argv) = run_script(
            "path",
            &[
                "/Applications/Google Chrome.app",
                "--no-first-run",
                "https://example.org",
            ],
        );
        assert!(o.status.success(), "{}", text(&o.stderr));
        assert_eq!(argv[..3], ["-n", "-a", "/Applications/Google Chrome.app"]);
        // its output files are named after the application, as the readers of /var/tmp/open-app.Google_Chrome.err
        // expect
        assert!(
            argv.iter().any(|a| a == "/var/tmp/open-app.Google_Chrome.out"),
            "{argv:?}"
        );
        assert!(
            argv.iter().any(|a| a == "/var/tmp/open-app.Google_Chrome.err"),
            "{argv:?}"
        );
        assert_eq!(
            argv[argv.len() - 3..],
            ["--args", "--no-first-run", "https://example.org"]
        );
        assert!(text(&o.stdout).contains("== done"));
    }

    #[test]
    fn a_name_still_works_for_an_application_of_the_system() {
        let (_, argv) = run_script("name", &["Safari"]);
        assert_eq!(argv[..3], ["-n", "-a", "Safari"]);
        assert!(argv.iter().any(|a| a == "/var/tmp/open-app.Safari.out"), "{argv:?}");
    }

    /// Text: the entries' command lines run in macOS, at a boot.
    #[test]
    fn the_entries_give_a_bundle_path_for_what_they_copy_in() {
        let path = Regex::new(r"/Applications/Google Chrome\.app").unwrap();
        let name = Regex::new(r#"q "Google Chrome"\)"#).unwrap();
        for rel in ["crates/cli/src/run/demo.rs", "gpu/dxg/scripts/ws-metal-trial.sh"] {
            let text = read(rel);
            let i = text.find("tools/macos/open-app.sh").unwrap();
            let after: String = text[i..].chars().take(400).collect();
            assert!(path.is_match(&after), "{rel}");
            assert!(!name.is_match(&after), "{rel}");
        }
    }
}

/// A stand-in for beringia (and python3) that logs each call's arguments to ACCEPT_TEST_LOG and fails the one whose
/// arguments contain ACCEPT_TEST_FAIL.
const FAKE_LOGGING: &str = r#"#!/bin/sh
echo "$*" >> "$ACCEPT_TEST_LOG"
if [ -n "${ACCEPT_TEST_FAIL:-}" ]; then
	case "$*" in *"$ACCEPT_TEST_FAIL"*) exit 1 ;; esac
fi
exit 0
"#;

/// The lines of `rel` from the first that matches `start` to the first after it that matches `end` (`end`
/// included or not).
fn section(rel: &str, start: &str, end: &str, with_end: bool) -> String {
    let text = read(rel);
    let lines: Vec<&str> = text.lines().collect();
    let (start, end) = (Regex::new(start).unwrap(), Regex::new(end).unwrap());
    let i = lines
        .iter()
        .position(|l| start.is_match(l))
        .expect("the section's start");
    let j = i
        + 1
        + lines[i + 1..]
            .iter()
            .position(|l| end.is_match(l))
            .expect("the section's end");
    lines[i..if with_end { j + 1 } else { j }].join("\n")
}

/// Run `code` (an entry's lines that build $patch) with `vars`; the command it built.
fn build_patch(code: &str, vars: &[(&str, String)]) -> String {
    let mut c = Command::new("bash");
    c.arg("-c")
        .arg(format!("set -u\n{code}\nprintf %s \"$patch\""))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap());
    for (k, v) in vars {
        c.env(k, v);
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "building the command failed: {}", text(&o.stderr));
    text(&o.stdout)
}

/// The display acceptance entry's image patch fails when any of its steps fails, and runs no step after it.
///
/// beringia experiment stops a run whose --image-patch command fails ("the image patch failed"); a step whose failure
/// the command line hides (behind an || or before a last command that succeeds) boots a half-patched copy. This takes
/// the lines of tests/acceptance/display-acceptance.sh that build the command (from its "image patch" section to the
/// boot), runs them with the entry's switches, and runs the command as beringia experiment does, with a stand-in
/// beringia that logs each step and fails the one named.
mod display_acceptance_image_patch {
    use super::*;

    /// One directory for all of a test's runs, so that a step's arguments are the same in each.
    struct Patch {
        tmp: Tmp,
    }

    impl Patch {
        fn new(name: &str) -> Patch {
            let tmp = Tmp::new(&format!("acceptance-{name}"));
            fs::create_dir_all(tmp.0.join("bin")).unwrap();
            for n in ["python3", "beringia"] {
                script(&tmp.0.join("bin").join(n), FAKE_LOGGING);
            }
            Patch { tmp }
        }

        /// Build the command with these switches and run it on a fresh mount point: (status, steps, mount point).
        fn run(&self, fail: Option<&str>, boot_seconds: u32, read_whole: u32) -> (i32, Vec<String>, PathBuf) {
            let d = &self.tmp.0;
            let (bin, mnt, log) = (d.join("bin"), d.join("mnt"), d.join("steps.log"));
            let _ = fs::remove_dir_all(&mnt);
            let _ = fs::remove_file(&log);
            fs::create_dir_all(mnt.join("private/var/tmp")).unwrap();
            // left by the golden image, say
            fs::write(mnt.join("private/var/tmp/xm2v-read-whole"), "").unwrap();
            fs::write(&log, "").unwrap();
            let code = section(
                "tests/acceptance/display-acceptance.sh",
                r"^# ---- image patch",
                r#"^say "booting"#,
                false,
            );
            let command = build_patch(
                &code,
                &[
                    ("BERINGIA_BUILD", d.join("build").display().to_string()),
                    ("repo", repo().display().to_string()),
                    ("bundle_dir", d.join("bundle").display().to_string()),
                    ("boot_seconds", boot_seconds.to_string()),
                    ("read_whole", read_whole.to_string()),
                ],
            );
            // as beringia experiment runs it: the mount point appended, from the repository root
            let mut c = Command::new("bash");
            c.arg("-c")
                .arg(format!("{command} \"$MNT\""))
                .current_dir(repo())
                .env_clear()
                .env("PATH", path_with(&bin))
                .env("ACCEPT_TEST_LOG", &log)
                .env("MNT", &mnt)
                .env("BERINGIA_CLI", bin.join("beringia"));
            if let Some(f) = fail {
                c.env("ACCEPT_TEST_FAIL", f);
            }
            let o = c.output().unwrap();
            let steps = fs::read_to_string(&log).unwrap().lines().map(String::from).collect();
            (o.status.code().unwrap(), steps, mnt)
        }
    }

    #[test]
    fn all_steps_run() {
        let p = Patch::new("all");
        let (rc, steps, mnt) = p.run(None, 0, 0);
        assert_eq!(rc, 0);
        // the bundle, the window list tool, four probes (redwindow 1/2/3 + capture-probe), two TCC grants, sshd
        assert_eq!(steps.len(), 9, "{steps:?}");
        // the account, the hosted settings and the display preferences are the golden image's (beringia image warm):
        // no default step writes them into a run's disk
        for tool in ["image patch gui-user", "image patch hosted-settings"] {
            assert!(!steps.iter().any(|s| s.contains(tool)), "{tool} {steps:?}");
        }
        assert!(
            !steps.iter().any(|s| s.contains("org.beringia.windowlist")),
            "{steps:?}"
        );
        assert!(
            steps.last().unwrap().starts_with("image patch remote-login"),
            "{steps:?}"
        );
        assert!(!mnt.join("private/var/tmp/xm2v-read-whole").exists());
    }

    #[test]
    fn switches() {
        let p = Patch::new("switches");
        let (rc, steps, mnt) = p.run(None, 30, 1);
        assert_eq!(rc, 0);
        assert!(steps.iter().any(|s| s.contains("org.beringia.windowlist")), "{steps:?}");
        assert!(mnt.join("private/var/tmp/xm2v-read-whole").exists());
    }

    #[test]
    fn a_failing_step_fails_the_patch() {
        let p = Patch::new("failing");
        let (_, every, _) = p.run(None, 30, 0);
        assert!(!every.is_empty());
        for (i, step) in every.iter().enumerate() {
            let (rc, steps, _) = p.run(Some(step), 30, 0);
            assert_ne!(rc, 0, "the patch succeeded although step {} failed: {step}", i + 1);
            assert_eq!(steps, every[..=i], "steps ran after the one that failed: {step}");
        }
    }
}

/// The display acceptance entry's and the T12 trial's image patches write the Data volume only.
///
/// On the golden container a run's image patch gets one volume of the run's copy, read-write: its Data volume
/// (beringia experiment, beringia image mount -o readwrite). What the operating system needs is built into the image
/// (beringia image build); a step that writes the System volume fails there before the boot (job
/// 20261207-122129-wedge-3bf-win-b4-195199: sandbox-allow-jit.py found no System/Library/Sandbox/Profiles under the
/// mount). This builds each entry's command as the entry does, with every switch that adds a step, and checks it:
/// every image patch it names is one that writes the Data volume only (DATA_TOOLS), and, run as beringia experiment
/// runs it with a stand-in beringia that logs each step, no copy goes to /System and nothing appears under the mount's
/// System.
mod image_patch_data_only {
    use super::*;

    /// The tools that write only paths the Data volume holds (the firmlinks' targets: Library, Users, private,
    /// usr/local, Applications): copy-into (DEST under the mount, crates/image/src/patch.rs copy_into; a DEST under
    /// /System is refused below), probe-daemon (usr/local/libexec/beringia, Library/LaunchAgents|LaunchDaemons,
    /// private/var/tmp; crates/image/src/jobs.rs), hosted-settings (private/etc/sysctl.conf, Library/Preferences,
    /// Library/LaunchDaemons|LaunchAgents, launchd's overrides; crates/image/src/settings.rs), gui-user
    /// (private/var/db/dslocal, private/etc, Library/Preferences, Users; reads the System volume's user template from
    /// BERINGIA_SYSTEM_ROOT; crates/image/src/account.rs), tcc-grant (Library/Application Support/com.apple.TCC,
    /// Users/beringia/Library/...; crates/image/src/patch.rs) and remote-login (launchd's overrides, private/etc/ssh,
    /// private/var/db/dslocal, the account's home; crates/image/src/settings.rs).
    const DATA_TOOLS: [&str; 6] = [
        "copy-into",
        "probe-daemon",
        "hosted-settings",
        "gui-user",
        "tcc-grant",
        "remote-login",
    ];
    /// The image tools that wrote the System volume from these image patches (WindowServer's sandbox profile and
    /// launchd job, the dyld shared cache), removed with them: none can run on a run's copy of the container. The
    /// names stay here so that none comes back into an entry. The framework links come with the image
    /// (crates/cli/tests/envsh.rs, one_golden, guards against their repair on a run).
    const SYSTEM_TOOLS: &str = r"sandbox-allow-jit[.]py|windowserver-env[.]py|core-display-online-patch[.]py";
    /// A stand-in that logs its arguments, tab-separated, one call a line.
    const FAKE_TABS: &str = "#!/bin/sh\nprintf '%s\\t' \"$@\" >> \"$PATCH_TEST_LOG\"\necho >> \"$PATCH_TEST_LOG\"\n";

    struct Data {
        tmp: Tmp,
    }

    impl Data {
        fn new(name: &str) -> Data {
            let tmp = Tmp::new(&format!("data-only-{name}"));
            fs::create_dir_all(tmp.0.join("bin")).unwrap();
            for n in ["python3", "beringia"] {
                script(&tmp.0.join("bin").join(n), FAKE_TABS);
            }
            Data { tmp }
        }

        /// display-acceptance.sh's image patch with every switch that adds a step (the short boot's window list, the
        /// read-whole file, and a built sound card).
        fn acceptance_command(&self) -> String {
            let d = &self.tmp.0;
            fs::create_dir_all(d.join("build/tools/audio/BeringiaAudio.driver")).unwrap();
            let code = section(
                "tests/acceptance/display-acceptance.sh",
                r"^# ---- image patch",
                r#"; patch"$"#,
                true,
            );
            build_patch(
                &code,
                &[
                    ("BERINGIA_BUILD", d.join("build").display().to_string()),
                    ("repo", repo().display().to_string()),
                    ("bundle_dir", d.join("bundle").display().to_string()),
                    ("boot_seconds", "30".into()),
                    ("read_whole", "1".into()),
                ],
            )
        }

        /// ws-metal-trial.sh's image patch with every switch that adds a step (the read-whole probe, the proxy probe).
        fn trial_command(&self) -> String {
            let d = &self.tmp.0;
            let code = section(
                "gpu/dxg/scripts/ws-metal-trial.sh",
                r"^q\(\) \{",
                r#"^patch\+=" && true""#,
                true,
            );
            build_patch(
                &code,
                &[
                    ("rc", d.join("remote-client").display().to_string()),
                    ("app", d.join("apps/Google Chrome.app").display().to_string()),
                    ("flags", "--no-first-run --disable-gpu".into()),
                    ("proxy", "socks5://192.168.77.1:1080".into()),
                    ("probeproxy", String::new()),
                    ("BERINGIA_TRIAL_READ_WHOLE", "1".into()),
                    ("BERINGIA_COREDISPLAY_ONLINE_PATCH", "1".into()),
                ],
            )
        }

        /// Run the command as beringia experiment does (the mount point appended, from the repository root) on a
        /// mount point that stands in for a Data volume: each step's arguments.
        fn run(&self, command: &str) -> Vec<Vec<String>> {
            let d = &self.tmp.0;
            let (mnt, log) = (d.join("mnt"), d.join("steps.log"));
            fs::create_dir_all(mnt.join("private/var/tmp")).unwrap();
            fs::write(&log, "").unwrap();
            let o = Command::new("bash")
                .arg("-c")
                .arg(format!("{command} \"$MNT\""))
                .current_dir(repo())
                .env_clear()
                .env("PATH", path_with(&d.join("bin")))
                .env("PATCH_TEST_LOG", &log)
                .env("MNT", &mnt)
                .env("BERINGIA_CLI", d.join("bin/beringia"))
                .output()
                .unwrap();
            assert!(o.status.success(), "{}", text(&o.stderr));
            assert!(!mnt.join("System").exists(), "a step wrote under the mount's System");
            fs::read_to_string(&log)
                .unwrap()
                .lines()
                .map(|l| l.trim_end_matches('\t').split('\t').map(String::from).collect())
                .collect()
        }

        fn check(&self, command: &str) -> Vec<Vec<String>> {
            let tools: Vec<String> = Regex::new(r"image patch ([a-z-]+)")
                .unwrap()
                .captures_iter(command)
                .map(|c| c[1].to_string())
                .collect();
            assert!(!tools.is_empty());
            let mut others: Vec<&String> = tools.iter().filter(|t| !DATA_TOOLS.contains(&t.as_str())).collect();
            others.sort();
            others.dedup();
            assert_eq!(
                others,
                Vec::<&String>::new(),
                "the image patch runs patches that are not known to write the Data volume only; a System-volume \
                 change belongs in the image builder (beringia image build)"
            );
            let steps = self.run(command);
            assert_eq!(steps.len(), tools.len(), "{steps:?}");
            for argv in &steps {
                assert_eq!(argv[..2], ["image", "patch"], "{argv:?}");
                if argv[2] == "copy-into" {
                    let dest = &argv[4];
                    assert!(
                        !(dest == "/System" || dest.starts_with("/System/")),
                        "image patch copy-into into {dest}: the System volume is not mounted"
                    );
                }
            }
            steps
        }
    }

    #[test]
    fn display_acceptance() {
        let d = Data::new("acceptance");
        let steps = d.check(&d.acceptance_command());
        assert_eq!(steps.last().unwrap()[2], "remote-login", "{steps:?}");
    }

    #[test]
    fn trial() {
        let d = Data::new("trial");
        let steps = d.check(&d.trial_command());
        // the account is the golden image's: the patch ends in a no-op that takes the mount point experiment appends
        assert!(
            !steps.iter().any(|a| a[2] == "gui-user" || a[2] == "hosted-settings"),
            "{steps:?}"
        );
    }

    /// Text over the entries: what it protects is that none names those tools.
    #[test]
    fn no_entry_names_a_system_volume_tool() {
        let mut c = Command::new("git");
        c.args(["-c", "safe.directory=*", "-C"])
            .arg(repo())
            .args(["grep", "-n", "-I", "-E", SYSTEM_TOOLS, "--"]);
        for d in ["scripts", "gpu", "tests"] {
            for e in ["sh", "py"] {
                c.arg(format!("{d}/*.{e}"));
            }
        }
        let o = c.output().unwrap();
        assert!(
            matches!(o.status.code(), Some(0 | 1)),
            "git grep failed: {}",
            text(&o.stderr)
        );
        let found = text(&o.stdout);
        assert!(
            found.is_empty(),
            "these lines run (or name) an image tool that writes the System volume; a run's image patch has the \
             Data volume only:\n{found}"
        );
    }
}

/// No entry makes the account or writes the hosted settings into a run's disk: the golden image has them.
///
/// The golden image is a warm one (beringia image warm): its account was made, and logged in to once, when the image
/// was built. An entry that runs beringia image patch gui-user or hosted-settings on a run's snapshot makes the
/// account anew on a system that has already logged it in, and before the golden image was warm that step made every
/// run a first login: about 27 s of black screen behind UserAccountUpdater
/// (docs/research/2026-12-08-first-login-black-screen.md). Checked statically, over every shell script that can
/// assemble an image patch: text is what it protects, the entries run at a boot.
mod entries_boot_the_golden_account {
    use super::*;

    const DIRS: [&str; 7] = [
        "scripts",
        "gpu/dxg/scripts",
        "tests/acceptance",
        "tests/gpu",
        "tests/e2e",
        "tests/stress",
        "tests/run",
    ];
    const NEVER: [&str; 2] = ["image patch gui-user", "image patch hosted-settings"];

    fn scripts() -> Vec<PathBuf> {
        DIRS.iter().flat_map(|d| shell_scripts(d)).collect()
    }

    /// The lines that are code: not a comment line, and without a comment after a tab.
    fn code_lines(path: &Path) -> Vec<(usize, String)> {
        let text = String::from_utf8_lossy(&fs::read(path).unwrap()).into_owned();
        let mut out = Vec::new();
        for (n, line) in text.split('\n').enumerate() {
            let code = if line.trim_start().starts_with('#') {
                ""
            } else {
                line.split("\t#").next().unwrap()
            };
            if !code.trim().is_empty() && !code.trim_start().starts_with('#') {
                out.push((n + 1, code.to_string()));
            }
        }
        out
    }

    #[test]
    fn no_entry_makes_the_account_or_writes_the_hosted_settings() {
        let mut found = Vec::new();
        for p in scripts() {
            for (n, code) in code_lines(&p) {
                for tool in NEVER {
                    if code.contains(tool) {
                        found.push(format!("{}:{n}: {tool}", p.strip_prefix(repo()).unwrap().display()));
                    }
                }
            }
        }
        assert_eq!(
            found,
            Vec::<String>::new(),
            "the golden image has the account and the settings (beringia image warm)"
        );
    }

    #[test]
    fn the_build_writes_them() {
        let text = read("crates/cli/src/install/warm.rs");
        for call in ["settings::hosted_settings(", "account::gui_user("] {
            assert!(text.contains(call), "{call}");
        }
    }

    #[test]
    fn the_scan_sees_the_entries() {
        let names: Vec<String> = scripts()
            .iter()
            .map(|p| p.strip_prefix(repo()).unwrap().display().to_string())
            .collect();
        for must in [
            "tests/acceptance/display-acceptance.sh",
            "gpu/dxg/scripts/ws-metal-trial.sh",
            "gpu/dxg/scripts/remote-run.sh",
            "gpu/dxg/scripts/ring-run.sh",
            "tests/gpu/joint.sh",
            "tests/e2e/chrome-desktop.sh",
        ] {
            assert!(names.iter().any(|n| n == must), "{must}");
        }
    }
}

/// The sound card goes into the image wherever the desktop is booted, and the end-to-end test hears it
/// (docs/superpowers/plans/2026-12-12-sound.md, Task 5). Text: the entries' image patches and the end-to-end test's
/// commands run at a boot. That the kernel collection has the driver is crates/cli/src/install/kc.rs's test.
mod audio_install {
    use super::*;

    const HAL: &str = "/Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver";

    #[test]
    fn every_desktop_entry_installs_the_plugin() {
        for rel in [
            "crates/cli/src/desktop/desktop.rs",
            "crates/cli/src/run/demo.rs",
            "tests/acceptance/display-acceptance.sh",
        ] {
            let text = read(rel);
            assert!(text.contains("tools/audio/BeringiaAudio.driver"), "{rel}");
            assert!(text.contains(HAL), "{rel}");
        }
    }

    #[test]
    fn the_customer_entry_refuses_to_start_without_it() {
        assert!(read("crates/cli/src/desktop/desktop.rs")
            .contains("return Err(format!(\"no {sound} (as {owner}: cargo xtask macos audio-hal)\"));"));
    }

    #[test]
    fn the_end_to_end_test_plays_a_tone_and_checks_what_comes_out() {
        let text = read("tests/e2e/chrome-desktop.sh");
        assert!(text.contains("res sound-plays PASS"));
        assert!(text.contains("afplay /tmp/beringia-tone.wav"));
        assert!(text.contains("--null --tee"));
        assert!(text.contains("Default Output Device: Yes"));
    }
}

/// The console channel's multiplexer needs a private directory for its socket: /run/beringiaN/mux-UID, which only
/// root can make: beringia boot makes it for the tree's owner, to whom it gives the channel's device. Run
/// 20261212-041041: `runuser -u OWNER -- beringia exec` had no place for the socket, and the desktop entry's watcher
/// of the boot saw no phase of macOS though the desktop was up. Text: the two places must agree (the place the boot
/// makes and the state directory the rules name), and the scripts run as root at a boot.
mod chan_mux_place {
    use super::*;

    #[test]
    fn boot_makes_the_directory_the_command_falls_back_to() {
        assert!(read("crates/cli/src/run/boot.rs").contains("format!(\"{}/mux-{uid}\", var(env, \"BERINGIA_STATE\"))"));
        assert!(
            read("crates/core/src/rules.rs").contains("r.set(\"BERINGIA_STATE\", format!(\"/run/beringia/{bi}\"));")
        );
    }

    #[test]
    fn root_scripts_use_the_owners_multiplexer() {
        // one multiplexer per user holds the device: a root script that runs the command as root starts a second
        // one, which finds the device busy while the owner's (the control panel's) holds it (run 20261214-155412:
        // e2e's beringia-exec, beringia-fs and sound-plays failed so). The run's own scripts ask as the tree's owner.
        let call = Regex::new(r#""\$(BERINGIA_CLI|beringia)"\s.*\b(exec|--chan|--wait)\b"#).unwrap();
        for rel in ["tests/e2e/chrome-desktop.sh", "tools/perf/boot-record.sh"] {
            for (n, line) in read(rel).lines().enumerate() {
                let code = line.split('#').next().unwrap();
                if call.is_match(code) {
                    assert!(code.contains("runuser -u \"$owner\" --"), "{rel}:{}", n + 1);
                }
            }
        }
    }
}
