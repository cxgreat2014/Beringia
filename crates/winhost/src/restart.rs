// SPDX-License-Identifier: GPL-2.0-only
//! `beringia.exe wsl restart`: the one way to restart WSL on purpose; it rotates the VM's console log.
//!
//! Why: .wslconfig's wsl2.debugConsoleLogFile names one file. WSL opens it at every VM start with OPEN_ALWAYS and
//! FILE_APPEND_DATA and never truncates it, so it grows across boots (2026-11-26 to 2026-12-07: 120 Linux boots,
//! 2.9 GB). While the VM runs WSL holds it without FILE_SHARE_DELETE: it can be renamed only while the VM is down, so it
//! is rotated here, between the shutdown and the start (microsoft/WSL src/windows/service/exe/WslCoreVm.cpp,
//! WslCoreVm::Initialize; checked on this machine: a DELETE open of the live log is a sharing violation).
//!
//! In order:
//!   1. wsl --shutdown; --shutdown --force if that does not return within shutdown_timeout or the VM is still up half
//!      of vm_exit_timeout later (force: --force at once, for a wedged VM, where plain --shutdown can block forever).
//!      if_down (runq-service, once WSL went down by itself or by the watchdog): nothing at all while the VM runs, and
//!      no shutdown when it is down;
//!   2. waits for the VM's process (vmmemWSL) to exit, up to vm_exit_timeout (still there: exit 1, no start);
//!   3. waits up to watchdog_timeout for the watchdog to disarm the runs that were armed (beringiad copies a run's part
//!      of the log when its VM goes; the log must still be there for that);
//!   4. renames the log, if it is there and not empty, to wsl-console-<yyyyMMdd-HHmmss>.log in its directory. If it
//!      cannot (in use, or a run is still armed) it does not rotate, warns, and goes on: the restart must not fail for it.
//!      Another program may hold it a while after WSL closed it (a scanner): the log names it (the Restart Manager's
//!      list) and the rename is tried again each second up to rename_wait;
//!   5. starts the VM: wsl -d <distro> -- true (fails: exit 2);
//!   6. checks that WSL made a new log (or, without a rotation, that the old one grew): exit 3 if not, with the state;
//!   7. only then, with WSL up, and only after a restart that worked: keeps only the newest rotated log next to the log;
//!      the older ones go to archive_dir (E:\beringia-archive\console-logs). A copy is written through, flushed to the
//!      disk, checked by its size and by a SHA-256 read past the cache (FILE_FLAG_NO_BUFFERING, so the bytes are the
//!      disk's, not the cache's), and only then is the source deleted. It stays where it is, with a warning, when
//!      archive_dir's parent is missing (E: not plugged in), a copy differs, or archive_seconds (600) pass; not at all
//!      with no_archive or while the hold file exists (<state_dir>\console-archive.hold: its first line is the reason,
//!      logged). `wsl archive-logs`: this step alone, no restart (runq-service starts it apart, so that its restart
//!      never waits on E:).
//!
//! Every step is logged to log_file (default <state_dir>\wsl-restart.log) and standard output.
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::host::{sha256_file, Host, Logger};
use crate::sys::NamedMutex;

pub struct Restart {
    pub distro: String,
    pub console_log: PathBuf,
    pub archive_dir: PathBuf,
    pub state_dir: PathBuf,
    pub log: Logger,
    pub hold_file: PathBuf,
    pub reason: String,
    pub force: bool,
    pub if_down: bool,
    pub no_archive: bool,
    pub archive_seconds: u64,
    pub shutdown_timeout: u64,
    pub vm_exit_timeout: u64,
    pub watchdog_timeout: u64,
    pub start_timeout: u64,
    pub new_log_timeout: u64,
    /// How long a log another program holds is waited for (a scanner reading what WSL just closed), in seconds.
    pub rename_wait: u64,
}

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// A file's length, -1 when it is not there.
pub fn length(p: &Path) -> i64 {
    match fs::metadata(p) {
        Ok(m) if m.is_file() => m.len() as i64,
        _ => -1,
    }
}

/// The watchdog's markers of armed runs: <state>\run\armed (instance 0) and <state>\runN\armed (instance N), by name.
pub fn arm_files(state_dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(state_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.strip_prefix("run")
                .is_some_and(|d| d.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|e| e.path().join("armed"))
        .filter(|p| p.is_file())
        .collect();
    v.sort();
    v
}

impl Restart {
    /// The defaults of this machine's layout: %USERPROFILE%\xnu-work as the state directory, its logs\wsl-console.log
    /// as the console log unless .wslconfig names another.
    pub fn new(state_dir: PathBuf, console_log: PathBuf, distro: String) -> Restart {
        Restart {
            log: Logger {
                file: state_dir.join("wsl-restart.log"),
            },
            hold_file: state_dir.join("console-archive.hold"),
            distro,
            console_log,
            archive_dir: PathBuf::from(r"E:\beringia-archive\console-logs"),
            state_dir,
            reason: String::new(),
            force: false,
            if_down: false,
            no_archive: false,
            archive_seconds: 600,
            shutdown_timeout: 90,
            vm_exit_timeout: 60,
            watchdog_timeout: 60,
            start_timeout: 180,
            new_log_timeout: 60,
            rename_wait: 60,
        }
    }

    fn say(&self, msg: &str) {
        self.log.line(msg)
    }

    fn because(&self) -> String {
        if self.reason.is_empty() {
            String::new()
        } else {
            format!(" ({})", self.reason)
        }
    }

    fn parts(&self) -> (PathBuf, String, String) {
        let dir = self.console_log.parent().map(Path::to_path_buf).unwrap_or_default();
        let base = self
            .console_log
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ext = self
            .console_log
            .extension()
            .map(|s| format!(".{}", s.to_string_lossy()))
            .unwrap_or_default();
        (dir, base, ext)
    }

    /// Renames the log to wsl-console-<time>.log; the new name, or None (with a warning) if it cannot.
    fn move_console_log(&self, h: &mut dyn Host) -> Option<String> {
        let len = length(&self.console_log);
        if len <= 0 {
            self.say(&format!(
                "no rotation: {} {}",
                self.console_log.display(),
                if len < 0 { "does not exist" } else { "is empty" }
            ));
            return None;
        }
        let armed = arm_files(&self.state_dir);
        if !armed.is_empty() {
            let names: Vec<String> = armed.iter().map(|p| p.display().to_string()).collect();
            self.say(&format!(
                "warning: not rotating {} this time: runs are still armed ({}), and the watchdog copies their part \
                 from it",
                self.console_log.display(),
                names.join(", ")
            ));
            return None;
        }
        let (dir, base, ext) = self.parts();
        let name = format!("{base}-{}{ext}", crate::time::file_stamp());
        let dest = dir.join(&name);
        let mut err: String;
        // another program may hold the log a while after WSL closed it (a scanner): who, said once for each holder,
        // and waited for until rename_wait
        let deadline = h.now() + secs(self.rename_wait);
        let mut told: Vec<String> = Vec::new();
        let mut first = true;
        loop {
            if !first {
                h.sleep(secs(1));
            }
            first = false;
            if dest.exists() {
                err = format!("{} exists already", dest.display());
            } else {
                match h.rename(&self.console_log, &dest) {
                    Ok(()) => {
                        self.say(&format!(
                            "renamed {} ({len} bytes) to {name}",
                            self.console_log.display()
                        ));
                        return Some(name);
                    }
                    Err(e) => err = e.to_string(),
                }
                let held = h.holders(&self.console_log);
                if !held.is_empty() && held != told {
                    self.say(&format!(
                        "{} is held by {}; waiting up to {}s",
                        self.console_log.display(),
                        held.join(", "),
                        self.rename_wait
                    ));
                    told = held;
                }
            }
            if h.now() >= deadline {
                break;
            }
        }
        let by = if told.is_empty() {
            String::new()
        } else {
            format!(" (held by {})", told.join(", "))
        };
        self.say(&format!(
            "warning: could not rename {} to {name} ({err}){by}; not rotating it this time, the restart goes on",
            self.console_log.display()
        ));
        None
    }

    /// Keeps only the newest rotated log next to the log; the older ones go to archive_dir (see the module's step 7).
    pub fn move_older_logs(&self, h: &mut dyn Host) {
        if self.console_log.as_os_str().is_empty() {
            return;
        }
        if self.no_archive {
            self.say("not archiving older rotated logs (--no-archive)");
            return;
        }
        if self.hold_file.exists() {
            let why = fs::read_to_string(&self.hold_file)
                .ok()
                .and_then(|t| t.lines().next().map(str::to_string))
                .unwrap_or_default();
            self.say(&format!(
                "archiving held ({}: {}): the older rotated logs stay",
                self.hold_file.display(),
                why.trim_start_matches('\u{feff}')
            ));
            return;
        }
        let (dir, base, ext) = self.parts();
        let mut rotated: Vec<(String, PathBuf, u64)> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let m = e.metadata().ok()?;
                let mid = n.strip_prefix(&format!("{base}-"))?.strip_suffix(&ext)?;
                let b = mid.as_bytes();
                let shape =
                    b.len() == 15 && b[8] == b'-' && b.iter().enumerate().all(|(i, c)| i == 8 || c.is_ascii_digit());
                (m.is_file() && shape).then(|| (n, e.path(), m.len()))
            })
            .collect();
        rotated.sort();
        if rotated.len() <= 1 {
            return;
        }
        let older = &rotated[..rotated.len() - 1];
        let Ok(mut mutex) = NamedMutex::new("BeringiaConsoleArchive") else {
            return;
        };
        if !mutex.try_lock() {
            self.say("another archiving of the console logs runs: leaving it to that one");
            return;
        }
        let root = self.archive_dir.parent().map(Path::to_path_buf).unwrap_or_default();
        if !root.is_dir() {
            let names: Vec<&str> = older.iter().map(|o| o.0.as_str()).collect();
            self.say(&format!(
                "warning: the archive's parent {} does not exist (is E: plugged in?): keeping {} in {}",
                root.display(),
                names.join(", "),
                dir.display()
            ));
            return;
        }
        if let Err(e) = fs::create_dir_all(&self.archive_dir) {
            self.say(&format!(
                "warning: cannot make {}: {e}; keeping the older logs in {}",
                self.archive_dir.display(),
                dir.display()
            ));
            return;
        }
        let deadline = h.now() + secs(self.archive_seconds);
        for (name, path, len) in older {
            let dst = self.archive_dir.join(name);
            let part = PathBuf::from(format!("{}.partial", dst.display()));
            let r = (|| -> Result<Option<String>, String> {
                if h.now() > deadline {
                    return Err(format!("time limit ({} s) reached before it", self.archive_seconds));
                }
                let sum = sha256_file(path).map_err(|e| e.to_string())?;
                if dst.exists() {
                    if length(&dst) != *len as i64 || h.sha256_on_disk(&dst, deadline)? != sum {
                        self.say(&format!(
                            "warning: {} exists and differs from {} on disk; keeping both",
                            dst.display(),
                            path.display()
                        ));
                        return Ok(None);
                    }
                } else {
                    if part.exists() {
                        fs::remove_file(&part).map_err(|e| e.to_string())?;
                    }
                    h.copy_through(path, &part, deadline)?;
                    let disk = h.sha256_on_disk(&part, deadline)?;
                    if length(&part) != *len as i64 || disk != sum {
                        let _ = fs::remove_file(&part);
                        self.say(&format!(
                            "warning: the copy of {name} in {} differs from it on disk (size or SHA-256 read past \
                             the cache); keeping it in {}",
                            self.archive_dir.display(),
                            dir.display()
                        ));
                        return Ok(None);
                    }
                    fs::rename(&part, &dst).map_err(|e| e.to_string())?;
                    if let Ok(f) = fs::OpenOptions::new().read(true).write(true).open(&dst) {
                        let _ = f.sync_all();
                    }
                    if length(&dst) != *len as i64 {
                        return Err(format!(
                            "{} has {} bytes after the rename, not {len}",
                            dst.display(),
                            length(&dst)
                        ));
                    }
                }
                fs::remove_file(path).map_err(|e| e.to_string())?;
                Ok(Some(sum))
            })();
            match r {
                Ok(Some(sum)) => self.say(&format!(
                    "archived {name} ({len} bytes, SHA-256 {sum}, the same on disk) to {}",
                    self.archive_dir.display()
                )),
                Ok(None) => {}
                Err(mut m) => {
                    let _ = fs::remove_file(&part);
                    if m.contains("time limit") && !m.contains(" s)") {
                        m = format!("{m} (time limit {} s)", self.archive_seconds);
                    }
                    self.say(&format!(
                        "warning: archiving {name} stopped ({m}); it stays in {}",
                        dir.display()
                    ));
                }
            }
        }
    }

    /// `wsl archive-logs`: step 7 alone.
    pub fn archive_only(&self, h: &mut dyn Host) -> i32 {
        self.say(&format!("archiving older rotated console logs{}", self.because()));
        self.move_older_logs(h);
        0
    }

    fn vm_said(v: &str) -> String {
        if v.is_empty() {
            "down".into()
        } else {
            format!("process {v}")
        }
    }

    /// The restart: 0 done (warnings logged), 1 the VM did not go down, 2 it did not start, 3 no new console log.
    pub fn restart(&self, h: &mut dyn Host) -> i32 {
        let mut mutex = NamedMutex::new("BeringiaWslRestart").ok();
        if let Some(m) = mutex.as_mut() {
            if !m.try_lock() {
                self.say("another WSL restart runs: waiting for it");
                m.lock();
            }
        }
        let rc = self.restart_locked(h);
        drop(mutex);
        if rc == 0 {
            // 7. the older rotated logs to the archive, with WSL up again
            self.move_older_logs(h);
        }
        rc
    }

    fn restart_locked(&self, h: &mut dyn Host) -> i32 {
        let vm = h.vm_ids();
        self.say(&format!(
            "restart of WSL{}: VM {}, console log {} ({} bytes)",
            self.because(),
            Self::vm_said(&vm),
            self.console_log.display(),
            length(&self.console_log)
        ));
        // 1. shutdown (with if_down: none, and nothing at all while the VM runs)
        if self.if_down {
            if !vm.is_empty() {
                self.say(&format!(
                    "the VM runs (process {vm}): --if-down, so no restart and no rotation"
                ));
                return 0;
            }
            self.say("the VM is down (--if-down): no shutdown");
        } else {
            let mut forced = self.force;
            let mut sd = if self.force {
                h.wsl(&args(&["--shutdown", "--force"]), secs(120))
            } else {
                h.wsl(&args(&["--shutdown"]), secs(self.shutdown_timeout))
            };
            if sd.timed_out && !forced {
                self.say(&format!(
                    "wsl --shutdown did not return within {}s: wsl --shutdown --force",
                    self.shutdown_timeout
                ));
                sd = h.wsl(&args(&["--shutdown", "--force"]), secs(120));
                forced = true;
            }
            self.say(&format!("wsl --shutdown: {}", sd.said()));
            // 2. the VM's process; a plain shutdown that left it up gets --force once
            let wait = if forced {
                secs(self.vm_exit_timeout)
            } else {
                secs((self.vm_exit_timeout / 2).max(1))
            };
            let deadline = h.now() + wait;
            while !h.vm_ids().is_empty() && h.now() < deadline {
                h.sleep(Duration::from_millis(500));
            }
            if !h.vm_ids().is_empty() && !forced {
                self.say("the VM is still up after wsl --shutdown: wsl --shutdown --force");
                let sd = h.wsl(&args(&["--shutdown", "--force"]), secs(120));
                self.say(&format!("wsl --shutdown --force: {}", sd.said()));
                let deadline = h.now() + secs(self.vm_exit_timeout);
                while !h.vm_ids().is_empty() && h.now() < deadline {
                    h.sleep(Duration::from_millis(500));
                }
            }
            let v = h.vm_ids();
            if !v.is_empty() {
                self.say(&format!(
                    "error: the VM's process ({v}) is still there after the shutdown; not rotating, not starting"
                ));
                return 1;
            }
        }
        if self.console_log.as_os_str().is_empty() {
            // no console log (.wslconfig names none): nothing to rotate, nothing to check
            let st = h.wsl(&args(&["-d", &self.distro, "--", "true"]), secs(self.start_timeout));
            if st.timed_out || st.code != 0 {
                self.say(&format!(
                    "error: starting WSL (wsl -d {} -- true) {}: {}",
                    self.distro,
                    st.said(),
                    st.out
                ));
                return 2;
            }
            self.say(&format!(
                "WSL started (VM process {}); no console log to rotate (.wslconfig has no wsl2.debugConsoleLogFile)",
                h.vm_ids()
            ));
            return 0;
        }
        // 3. the watchdog's copies of armed runs
        let deadline = h.now() + secs(self.watchdog_timeout);
        while !arm_files(&self.state_dir).is_empty() && h.now() < deadline {
            h.sleep(secs(1));
        }
        // 4. rotation
        let rotated = self.move_console_log(h);
        let before = if rotated.is_some() {
            0
        } else {
            length(&self.console_log).max(0)
        };
        // 5. start
        let st = h.wsl(&args(&["-d", &self.distro, "--", "true"]), secs(self.start_timeout));
        if st.timed_out || st.code != 0 {
            let what = if st.timed_out {
                format!("timed out after {}s", self.start_timeout)
            } else {
                format!("exited {}: {}", st.code, st.out)
            };
            self.say(&format!(
                "error: starting WSL (wsl -d {} -- true) {what}; console log {} ({} bytes){}",
                self.distro,
                self.console_log.display(),
                length(&self.console_log),
                rotated
                    .as_ref()
                    .map(|r| format!(", the old one is {r}"))
                    .unwrap_or_default()
            ));
            return 2;
        }
        self.say(&format!("WSL started (VM process {})", h.vm_ids()));
        // 6. the new log
        let deadline = h.now() + secs(self.new_log_timeout);
        let mut len = length(&self.console_log);
        while len <= before && h.now() < deadline {
            h.sleep(Duration::from_millis(500));
            len = length(&self.console_log);
        }
        if len <= before {
            let what = if len < 0 {
                "it does not exist".to_string()
            } else {
                format!("it has {len} bytes")
            };
            self.say(&format!(
                "error: WSL did not create {} or did not write to it within {}s after the start ({what}; {}; VM \
                 process '{}'). Check .wslconfig's wsl2.debugConsoleLogFile",
                self.console_log.display(),
                self.new_log_timeout,
                rotated
                    .as_ref()
                    .map(|r| format!("the old log is {r}"))
                    .unwrap_or_else(|| "it was not rotated".into()),
                h.vm_ids()
            ));
            return 3;
        }
        if rotated.is_some() {
            self.say(&format!(
                "new console log: {}, {len} bytes and growing",
                self.console_log.display()
            ));
        } else {
            self.say(&format!(
                "console log {} grew from {before} to {len} bytes (not rotated)",
                self.console_log.display()
            ));
        }
        0
    }
}
