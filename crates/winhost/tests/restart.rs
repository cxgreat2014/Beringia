// SPDX-License-Identifier: GPL-2.0-only
//! The WSL restart and its console log rotation (beringia_winhost::restart), with a stand-in wsl.exe, VM and clock (was
//! tests/run/wsl-restart.ps1): a restart renames the log to wsl-console-<time>.log and the start makes a new one; only
//! then, and only when the restart worked, the rotated files before the newest go to the archive: written through,
//! checked by size and by a SHA-256 read past the cache before the source goes, and kept when that read differs, the
//! archive's drive is missing, a hold file is there, --no-archive is given or the time limit passes; archive-logs
//! archives without a restart. A log that cannot be renamed (WSL holds it), or a run still armed, is not rotated but
//! the restart goes on; --if-down restarts nothing while the VM runs and skips the shutdown when it is down; a VM that
//! a plain shutdown leaves up gets --shutdown --force; a start that makes no new log, a VM that stays up and a start
//! that fails are errors.
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use beringia_winhost::host::{copy_through, sha256_on_disk, Host, Logger, WslOut};
use beringia_winhost::restart::Restart;
use sha2::{Digest, Sha256};

struct Fake {
    t: Duration,
    vm: String,
    stuck: bool,
    force_works: bool,
    start_makes_log: bool,
    start_fails: bool,
    held: bool,
    held_for: u32,
    holders: Vec<String>,
    corrupt_copy: bool,
    slow_copy: Duration,
    bad_disk_hash: bool,
    calls: Vec<String>,
    events: Vec<String>,
    log: PathBuf,
}

impl Host for Fake {
    fn now(&self) -> Duration {
        self.t
    }
    fn sleep(&mut self, d: Duration) {
        self.t += d;
    }
    fn vm_ids(&mut self) -> String {
        self.vm.clone()
    }
    fn wsl(&mut self, args: &[String], _timeout: Duration) -> WslOut {
        let a = args.join(" ");
        self.calls.push(a.clone());
        self.events.push(format!("wsl {a}"));
        if a.contains("--shutdown") {
            if !self.stuck || (self.force_works && a.contains("--force")) {
                self.vm.clear();
            }
            return WslOut::ok();
        }
        if a == "-d Fake -- true" {
            if self.start_fails {
                return WslOut {
                    timed_out: false,
                    code: 1,
                    out: "no".into(),
                };
            }
            self.vm = "200".into();
            if self.start_makes_log {
                append(&self.log, b"boot of a new VM\n");
            }
            return WslOut::ok();
        }
        WslOut {
            timed_out: false,
            code: 9,
            out: format!("unexpected: {a}"),
        }
    }
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        if from == self.log && self.held_for > 0 {
            self.held_for -= 1;
            return Err(io::Error::other("used by another process"));
        }
        if self.held && from == self.log {
            return Err(io::Error::other(
                "The process cannot access the file because it is being used by another process",
            ));
        }
        fs::rename(from, to)
    }
    /// The stand-in holders while the stand-in holds the log; otherwise the Restart Manager's (a real handle, on
    /// Windows).
    fn holders(&mut self, path: &Path) -> Vec<String> {
        if self.held || self.held_for > 0 {
            self.holders.clone()
        } else {
            beringia_winhost::sys::holders(path)
        }
    }
    fn copy_through(&mut self, from: &Path, to: &Path, deadline: Duration) -> Result<(), String> {
        let t = self.t;
        copy_through(from, to, &mut || t > deadline)?;
        if self.corrupt_copy {
            let mut b = fs::read(to).unwrap();
            b[100] = b'X';
            fs::write(to, b).unwrap();
        }
        self.t += self.slow_copy;
        Ok(())
    }
    fn sha256_on_disk(&mut self, path: &Path, deadline: Duration) -> Result<String, String> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        self.events.push(format!("on-disk read {name} (VM '{}')", self.vm));
        if self.bad_disk_hash {
            return Ok("0".repeat(64));
        }
        let t = self.t;
        sha256_on_disk(path, &mut || t > deadline)
    }
}

fn append(p: &Path, b: &[u8]) {
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .unwrap()
        .write_all(b)
        .unwrap();
}

struct Case {
    dir: PathBuf,
    logs: PathBuf,
    state: PathBuf,
    aroot: PathBuf,
    adir: PathBuf,
    log: PathBuf,
    fake: Fake,
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn hash(b: &[u8]) -> Vec<u8> {
    Sha256::digest(b).to_vec()
}

impl Case {
    fn new(name: &str) -> Case {
        let dir = std::env::temp_dir().join(format!("beringia-restart-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (logs, state, aroot) = (dir.join("logs"), dir.join("state"), dir.join("archive-root"));
        for d in [&logs, &state, &aroot] {
            fs::create_dir_all(d).unwrap();
        }
        let log = logs.join("wsl-console.log");
        Case {
            adir: aroot.join("console-logs"),
            fake: Fake {
                t: Duration::ZERO,
                vm: "100".into(),
                stuck: false,
                force_works: false,
                start_makes_log: true,
                start_fails: false,
                held: false,
                held_for: 0,
                holders: Vec::new(),
                corrupt_copy: false,
                slow_copy: Duration::ZERO,
                bad_disk_hash: false,
                calls: vec![],
                events: vec![],
                log: log.clone(),
            },
            dir,
            logs,
            state,
            aroot,
            log,
        }
    }

    fn restart(&self) -> Restart {
        let mut r = Restart::new(self.state.clone(), self.log.clone(), "Fake".into());
        r.archive_dir = self.adir.clone();
        r.log = Logger {
            file: self.state.join("wsl-restart.log"),
        };
        r.vm_exit_timeout = 2;
        r.watchdog_timeout = 2;
        r.new_log_timeout = 2;
        r.rename_wait = 2;
        r
    }

    fn run(&mut self, r: &Restart) -> i32 {
        r.restart(&mut self.fake)
    }

    fn new_log(&self, bytes: usize, tag: &str) -> Vec<u8> {
        let mut s = String::new();
        let mut i = 0;
        while s.len() < bytes {
            s.push_str(&format!("{tag} console line {i:07}\n"));
            i += 1;
        }
        fs::write(&self.log, &s).unwrap();
        s.into_bytes()
    }

    fn new_rotated(&self, name: &str, bytes: usize) -> Vec<u8> {
        let b = self.new_log(bytes, name);
        fs::rename(&self.log, self.logs.join(name)).unwrap();
        b
    }

    fn rotated(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(&self.logs)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let n = p.file_name().unwrap().to_string_lossy();
                n.starts_with("wsl-console-") && n.ends_with(".log")
            })
            .collect();
        v.sort();
        v
    }

    fn archived(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(&self.adir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        v.sort();
        v
    }

    fn rlog(&self) -> String {
        fs::read_to_string(self.state.join("wsl-restart.log")).unwrap_or_default()
    }
}

fn name_of(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

fn rotated_name_shape(n: &str) -> bool {
    let Some(mid) = n.strip_prefix("wsl-console-").and_then(|m| m.strip_suffix(".log")) else {
        return false;
    };
    mid.len() == 15 && mid.as_bytes()[8] == b'-' && mid.bytes().enumerate().all(|(i, c)| i == 8 || c.is_ascii_digit())
}

#[test]
fn a_restart_renames_the_log_and_the_start_makes_a_new_one() {
    let mut c = Case::new("rotation");
    let old = c.new_log(50_000, "old");
    let r = c.restart();
    assert_eq!(c.run(&r), 0);
    assert_eq!(c.fake.calls, vec!["--shutdown", "-d Fake -- true"]);
    let rot = c.rotated();
    assert_eq!(rot.len(), 1);
    assert!(rotated_name_shape(&name_of(&rot[0])), "{}", name_of(&rot[0]));
    assert_eq!(hash(&fs::read(&rot[0]).unwrap()), hash(&old));
    assert_eq!(fs::read_to_string(&c.log).unwrap(), "boot of a new VM\n");
    let l = c.rlog();
    assert!(
        l.contains(&format!("({} bytes) to wsl-console-", old.len())) && l.contains("new console log"),
        "{l}"
    );
}

#[test]
fn older_rotated_logs_go_to_the_archive_checked_after_wsl_is_up() {
    let mut c = Case::new("archive");
    let a1 = c.new_rotated("wsl-console-20260101-000000.log", 30_000);
    let a2 = c.new_rotated("wsl-console-20260102-000000.log", 40_000);
    let old = c.new_log(20_000, "old");
    let r = c.restart();
    assert_eq!(c.run(&r), 0);
    let rot = c.rotated();
    assert_eq!(rot.len(), 1, "only the newest rotated file stays");
    assert_eq!(hash(&fs::read(&rot[0]).unwrap()), hash(&old));
    let ar = c.archived();
    assert_eq!(
        ar.iter().map(|p| name_of(p)).collect::<Vec<_>>(),
        vec!["wsl-console-20260101-000000.log", "wsl-console-20260102-000000.log"]
    );
    assert_eq!(hash(&fs::read(&ar[0]).unwrap()), hash(&a1));
    assert_eq!(hash(&fs::read(&ar[1]).unwrap()), hash(&a2));
    let l = c.rlog();
    assert!(
        l.contains("archived wsl-console-20260101-000000.log") && l.contains("SHA-256") && l.contains("on disk"),
        "{l}"
    );
    let start = c.fake.events.iter().position(|e| e == "wsl -d Fake -- true").unwrap();
    let disk: Vec<usize> = c
        .fake
        .events
        .iter()
        .enumerate()
        .filter(|(_, e)| e.starts_with("on-disk read"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(disk.len(), 2);
    assert!(
        disk[0] > start && c.fake.events[disk[0]].contains("VM '200'"),
        "the VM never waits on E:"
    );
}

#[test]
fn a_copy_that_differs_leaves_the_source_and_nothing_half_copied() {
    let mut c = Case::new("badcopy");
    let a1 = c.new_rotated("wsl-console-20260101-000000.log", 30_000);
    c.new_log(20_000, "old");
    c.fake.corrupt_copy = true;
    let r = c.restart();
    assert_eq!(c.run(&r), 0);
    let rot = c.rotated();
    assert_eq!(rot.len(), 2);
    assert_eq!(hash(&fs::read(&rot[0]).unwrap()), hash(&a1));
    assert!(c.archived().is_empty());
    assert!(
        c.rlog()
            .contains("warning: the copy of wsl-console-20260101-000000.log"),
        "{}",
        c.rlog()
    );
}

#[test]
fn the_check_that_lets_the_source_go_is_the_read_past_the_cache() {
    let mut c = Case::new("ondisk");
    c.new_rotated("wsl-console-20260101-000000.log", 30_000);
    c.new_log(20_000, "old");
    c.fake.bad_disk_hash = true;
    let r = c.restart();
    assert_eq!(c.run(&r), 0);
    assert_eq!(c.rotated().len(), 2);
    assert!(c.archived().is_empty());
    let l = c.rlog();
    assert!(
        l.contains("warning:") && l.contains("wsl-console-20260101-000000.log") && l.contains("on disk"),
        "{l}"
    );
}

#[test]
fn no_archive_drive_keeps_the_files_and_makes_nothing() {
    let mut c = Case::new("nodrive");
    fs::remove_dir_all(&c.aroot).unwrap();
    c.new_rotated("wsl-console-20260101-000000.log", 30_000);
    c.new_log(20_000, "old");
    let r = c.restart();
    assert_eq!(c.run(&r), 0);
    assert_eq!(c.rotated().len(), 2);
    assert!(!c.aroot.exists());
    let l = c.rlog();
    assert!(
        l.contains("warning: the archive's parent") && l.contains("does not exist"),
        "{l}"
    );
}

#[test]
fn a_hold_file_no_archive_and_the_time_limit_keep_everything_on_c() {
    let mut c = Case::new("hold");
    c.new_rotated("wsl-console-20260101-000000.log", 30_000);
    c.new_log(20_000, "old");
    fs::write(c.state.join("console-archive.hold"), "E: on hold: chkdsk\r\n").unwrap();
    let r = c.restart();
    assert_eq!(c.run(&r), 0);
    assert_eq!(c.rotated().len(), 2);
    assert!(c.archived().is_empty());
    assert!(c.fake.calls.iter().any(|a| a == "-d Fake -- true"));
    assert!(
        c.rlog().contains("archiving held (") && c.rlog().contains(": E: on hold: chkdsk)"),
        "{}",
        c.rlog()
    );

    let mut c = Case::new("noarchive");
    c.new_rotated("wsl-console-20260101-000000.log", 30_000);
    c.new_log(20_000, "old");
    let mut r = c.restart();
    r.no_archive = true;
    assert_eq!(c.run(&r), 0);
    assert_eq!(c.rotated().len(), 2);
    assert!(c.archived().is_empty());
    assert!(c.rlog().contains("not archiving older rotated logs (--no-archive)"));

    let mut c = Case::new("timelimit");
    c.new_rotated("wsl-console-20260101-000000.log", 30_000);
    c.new_rotated("wsl-console-20260102-000000.log", 30_000);
    c.new_log(20_000, "old");
    c.fake.slow_copy = Duration::from_secs(3);
    let mut r = c.restart();
    r.archive_seconds = 2;
    assert_eq!(c.run(&r), 0);
    assert_eq!(c.rotated().len(), 3);
    assert!(c.archived().is_empty(), "{:?}", c.archived());
    assert!(
        c.rlog().contains("warning: archiving") && c.rlog().contains("time limit"),
        "{}",
        c.rlog()
    );
}

#[test]
fn archive_logs_alone_runs_no_wsl_exe() {
    let mut c = Case::new("archiveonly");
    let a1 = c.new_rotated("wsl-console-20260101-000000.log", 30_000);
    c.new_rotated("wsl-console-20260102-000000.log", 30_000);
    let r = c.restart();
    assert_eq!(r.archive_only(&mut c.fake), 0);
    assert!(c.fake.calls.is_empty());
    assert_eq!(c.rotated().len(), 1);
    let ar = c.archived();
    assert_eq!(ar.len(), 1);
    assert_eq!(hash(&fs::read(&ar[0]).unwrap()), hash(&a1));
}

#[test]
fn a_log_wsl_still_holds_is_not_rotated_and_the_restart_goes_on() {
    let mut c = Case::new("inuse");
    let old = c.new_log(20_000, "old");
    c.fake.held = true;
    c.fake.holders = vec!["wslservice.exe (pid 9)".into()];
    let r = c.restart();
    assert_eq!(c.run(&r), 0);
    assert!(c.rotated().is_empty());
    assert!(c.rlog().contains("(held by wslservice.exe (pid 9))"), "{}", c.rlog());
    assert!(c.fake.calls.iter().any(|a| a == "-d Fake -- true"));
    let now = fs::read(&c.log).unwrap();
    assert!(
        now.len() > old.len() && now[..old.len()] == old[..],
        "kept its bytes and WSL appended"
    );
    assert!(c.rlog().contains("warning: could not rename"), "{}", c.rlog());
}

/// A log another program holds for a while (a scanner reading the log WSL just closed: wsl-restart.log 2026-12-12
/// 14:31:50 and 2026-12-14 19:17:48) is renamed once it lets go, within rename_wait, and the log says who held it.
#[test]
fn a_log_held_for_a_while_is_renamed_once_it_is_let_go_and_the_holder_is_named() {
    let mut c = Case::new("heldawhile");
    c.new_log(20_000, "old");
    c.fake.held_for = 5;
    c.fake.holders = vec!["MsMpEng.exe (pid 4)".into()];
    let mut r = c.restart();
    r.rename_wait = 60;
    assert_eq!(c.run(&r), 0);
    assert_eq!(c.rotated().len(), 1, "{}", c.rlog());
    assert!(
        c.rlog().contains("is held by MsMpEng.exe (pid 4); waiting up to 60s"),
        "{}",
        c.rlog()
    );
    assert_eq!(
        c.rlog().matches("is held by").count(),
        1,
        "said once while the holder is the same"
    );
    assert!(!c.rlog().contains("could not rename"), "{}", c.rlog());
}

#[test]
fn a_run_still_armed_is_not_rotated_under() {
    let mut c = Case::new("armed");
    c.new_log(20_000, "old");
    fs::create_dir_all(c.state.join("run1")).unwrap();
    fs::write(c.state.join("run1").join("armed"), "run_id=X\n").unwrap();
    let r = c.restart();
    assert_eq!(c.run(&r), 0);
    assert!(c.rotated().is_empty());
    let l = c.rlog();
    assert!(l.contains("warning: not rotating") && l.contains("armed"), "{l}");
}

#[test]
fn a_start_that_makes_no_new_log_is_an_error_and_archives_nothing() {
    let mut c = Case::new("nonewlog");
    c.new_rotated("wsl-console-20260101-000000.log", 30_000);
    c.new_log(20_000, "old");
    c.fake.start_makes_log = false;
    let r = c.restart();
    assert_eq!(c.run(&r), 3);
    assert!(c.archived().is_empty());
    let l = c.rlog();
    assert!(
        l.contains("error: WSL did not create") && l.contains("the old log is wsl-console-"),
        "{l}"
    );
}

#[test]
fn a_vm_a_plain_shutdown_leaves_up_gets_force_and_a_stuck_one_is_an_error() {
    let mut c = Case::new("stuck1");
    c.new_log(20_000, "old");
    c.fake.stuck = true;
    c.fake.force_works = true;
    let r = c.restart();
    assert_eq!(c.run(&r), 0);
    assert_eq!(&c.fake.calls[..2], &["--shutdown", "--shutdown --force"]);
    assert_eq!(c.rotated().len(), 1);

    let mut c = Case::new("stuck2");
    c.new_log(20_000, "old");
    c.fake.stuck = true;
    let r = c.restart();
    assert_eq!(c.run(&r), 1);
    assert!(c.rotated().is_empty());
    assert!(c.fake.calls.iter().any(|a| a == "--shutdown --force"));
    assert!(!c.fake.calls.iter().any(|a| a == "-d Fake -- true"));
}

#[test]
fn a_failed_start_is_exit_2_and_archives_nothing() {
    let mut c = Case::new("startfails");
    c.new_rotated("wsl-console-20260101-000000.log", 30_000);
    c.new_log(20_000, "old");
    c.fake.start_fails = true;
    let r = c.restart();
    assert_eq!(c.run(&r), 2);
    assert!(c.archived().is_empty());
}

#[test]
fn no_log_before_nothing_rotated_and_the_new_log_checked() {
    let mut c = Case::new("nolog");
    let r = c.restart();
    assert_eq!(c.run(&r), 0);
    assert!(c.rotated().is_empty());
    assert!(c.log.exists());
}

#[test]
fn force_shuts_down_with_force_at_once() {
    let mut c = Case::new("force");
    c.new_log(20_000, "old");
    let mut r = c.restart();
    r.force = true;
    assert_eq!(c.run(&r), 0);
    assert_eq!(c.fake.calls[0], "--shutdown --force");
    assert_eq!(c.rotated().len(), 1);
    assert!(c.fake.calls.iter().any(|a| a == "-d Fake -- true"));
}

#[test]
fn if_down_does_nothing_while_the_vm_runs_and_no_shutdown_when_it_is_down() {
    let mut c = Case::new("ifdown1");
    c.new_log(20_000, "old");
    let mut r = c.restart();
    r.if_down = true;
    assert_eq!(c.run(&r), 0);
    assert!(c.fake.calls.is_empty());
    assert!(c.rotated().is_empty());
    assert!(c.rlog().contains("--if-down, so no restart"), "{}", c.rlog());

    let mut c = Case::new("ifdown2");
    let old = c.new_log(20_000, "old");
    c.fake.vm.clear();
    let mut r = c.restart();
    r.if_down = true;
    assert_eq!(c.run(&r), 0);
    assert!(!c.fake.calls.iter().any(|a| a.contains("shutdown")));
    let rot = c.rotated();
    assert_eq!(rot.len(), 1);
    assert_eq!(hash(&fs::read(&rot[0]).unwrap()), hash(&old));
}

#[test]
fn without_a_console_log_wsl_is_restarted_and_nothing_rotated() {
    let mut c = Case::new("nolognamed");
    let mut r = c.restart();
    r.console_log = PathBuf::new();
    assert_eq!(c.run(&r), 0);
    assert_eq!(c.fake.calls, vec!["--shutdown", "-d Fake -- true"]);
    assert!(c.rlog().contains("no console log to rotate"), "{}", c.rlog());
}

/// WSL holds its console log without FILE_SHARE_DELETE while the VM runs: then it cannot be renamed, and the restart
/// goes on without the rotation (the real rename, not a stand-in's).
#[cfg(windows)]
#[test]
fn on_windows_a_log_held_without_share_delete_is_not_renamed() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut c = Case::new("winheld");
    c.new_log(20_000, "old");
    let holder = fs::OpenOptions::new()
        .read(true)
        .share_mode(1 | 2)
        .open(&c.log)
        .unwrap();
    let r = c.restart();
    let rc = c.run(&r);
    drop(holder);
    assert_eq!(rc, 0);
    assert!(c.rotated().is_empty());
    assert!(c.rlog().contains("warning: could not rename"), "{}", c.rlog());
    // the Restart Manager names this process as the holder
    assert!(
        c.rlog().contains(&format!("(pid {})", std::process::id())),
        "{}",
        c.rlog()
    );
}
