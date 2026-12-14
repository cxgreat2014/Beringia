// SPDX-License-Identifier: GPL-2.0-only
//! beringiad.exe's work: the watchdog of armed runs (v4; v3 was scripts/run/wsl-watchdog.ps1, same files and lines).
//!
//! Why: a hosted-XNU experiment can wedge the whole WSL2 VM (a CPU stuck in the foreign world with interrupts off
//! eventually takes the rest of Linux down). When that happens the evidence has to be kept and the VM restarted, even
//! when nobody is watching.
//!
//! How:
//!   * It acts only while a run is armed. `beringia boot` writes <state>\run\armed (key=value lines: run_id, instance,
//!     run_dir, distro, expires = unix seconds, stop_script) right before it loads the modules; instance N >= 1 of two
//!     that share the machine (docs/adr/0009-two-instances.md) writes <state>\runN\armed. Every marker is a run of its
//!     own. `beringia stop --run` removes it; an armed run also expires on its own (BERINGIA_WATCH_MINUTES), and then
//!     the watchdog runs its stop_script (an orderly unload, with BERINGIA_INSTANCE set to the run's instance) before
//!     disarming, because once the probes stop WSL idles the VM out and would kill a still-running XNU. While nothing
//!     is armed the watchdog never runs wsl.exe, so it neither keeps the VM alive nor starts it again after a crash
//!     (restarting WSL is `beringia.exe wsl restart`'s job); it only reads the console log's length every poll, which
//!     is where the next run's part of it begins.
//!   * While a run is armed, every poll it copies the run's part of the host-side kernel console log (.wslconfig:
//!     wsl2.debugConsoleLogFile) into its run directory as console.log, checks that the WSL VM is alive (its vmmemWSL
//!     process, the same id as when the run was armed) and that the distribution answers (wsl -d <distro> -e true; not
//!     `wsl --list --running`: WSL stops an idle distribution after a few seconds while the VM, and the hosted XNU in
//!     its kernel, keep running).
//!   * Outcomes: the VM's process gone or replaced -> incident "vm-exited" (usually a guest panic; panic=-1 resets the
//!     VM); no answer for `strikes` polls -> incident "hang": evidence saved, then wsl --shutdown --force. Both are the
//!     VM's, so they are incidents of every armed run: each run directory gets its part of the console log, the
//!     watchdog log's tail and a summary, then each run is disarmed (armed -> armed.<reason>), so the watchdog never
//!     acts twice on the same run; a hung VM is shut down once.
//!
//! Console copies: the console log is one file that WSL opens at every VM start with OPEN_ALWAYS and FILE_APPEND_DATA
//! and never truncates or rewrites; only `wsl restart` rotates it, between a shutdown and a start. So it holds every
//! boot since its last rotation, and a run directory gets only the run's part: from the log's length at the last poll
//! that read it before the run was first seen, so before `beringia boot` armed it (a poll that cannot open the log
//! keeps the length it had). Each armed run has its own offsets, saved next to its marker (runN\watchdog.state): a
//! restarted watchdog goes on where it was, and a run whose VM changed meanwhile is an incident. In the run directory:
//!   console.log         the run's part, appended per poll and never rewritten, up to the cap, then a note line;
//!   console-<time>.log  an incident's copy: the run's part, its last cap bytes if larger; for a hang that went on
//!                       printing past that, half the cap from a quarter cap before the last answered poll, a note
//!                       line, and the last half;
//!   console-tail.log    a run that passed the cap and ended in order: the last cap bytes that console.log lacks;
//!   console-before.log  a run armed before the watchdog started, with no saved offsets: the log's last cap bytes when
//!                       the watchdog took it over (console.log begins there, with a note line).
//! The log is known by its last 4 KB copied: when they are gone or differ, the log is a new file (rotated, and WSL
//! made a new one at the next start), and the copy goes on from the new log's byte 0 after a note line.
//!
//! Logging: state changes and incidents only. runq-service reads the lines "strike N/M", "INCIDENT hang",
//! "running wsl --shutdown", ": shutdown exit|timed out" and "answering again": they keep their words.
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::host::{hex, Host, Logger};
use crate::time;

pub struct Options {
    pub state_dir: PathBuf,
    pub console_log: Option<PathBuf>,
    pub distro: String,
    pub probe_timeout: u64,
    pub strike_limit: u32,
    pub heartbeat_minutes: u64,
    pub probe_command: String,
    pub console_cap: i64,
    pub dry_run: bool,
}

/// An armed run's marker.
#[derive(Clone, Debug)]
pub struct Arm {
    pub kv: BTreeMap<String, String>,
    pub arm_file: PathBuf,
}

impl Arm {
    fn get(&self, k: &str) -> &str {
        self.kv.get(k).map(String::as_str).unwrap_or("")
    }

    pub fn run_id(&self) -> &str {
        self.get("run_id")
    }

    pub fn instance(&self) -> &str {
        self.get("instance")
    }

    pub fn distro(&self) -> &str {
        self.get("distro")
    }

    /// "ID" or "ID (instance N)".
    pub fn name(&self) -> String {
        if self.instance().is_empty() {
            self.run_id().to_string()
        } else {
            format!("{} (instance {})", self.run_id(), self.instance())
        }
    }
}

/// A watched run: where its part of the console log begins and how far it is copied.
#[derive(Clone, Debug)]
pub struct Watch {
    pub arm: Arm,
    pub run_id: String,
    pub name: String,
    pub last_beat: Duration,
    pub start: i64,
    pub start_known: bool,
    /// the log's offset up to which console.log has it; -1: not placed yet
    pub copied: i64,
    /// console.log's length
    pub mirrored: i64,
    pub capped: bool,
    /// the VM's process id(s) when the run was first seen
    pub vm_id: String,
    pub fp_from: i64,
    pub fp_to: i64,
    pub fp_hash: String,
    saved: String,
}

/// Across polls: failed probes in a row, the log's length when the last poll that got an answer began (a hang's copy
/// keeps what follows it), and the log's length at the last poll that could read it (Some(-1): no log; None: none read
/// yet).
#[derive(Clone, Debug, Default)]
pub struct PollState {
    pub strikes: u32,
    pub strike_from: i64,
    pub console_length: Option<i64>,
}

pub struct Watchdog {
    pub opts: Options,
    pub log: Logger,
    pub watched: BTreeMap<PathBuf, Watch>,
    pub poll: PollState,
}

fn file_len(p: &Path) -> i64 {
    fs::metadata(p).map(|m| m.len() as i64).unwrap_or(0)
}

fn split(cmd: &str) -> Vec<String> {
    cmd.split_whitespace().map(str::to_string).collect()
}

impl Watchdog {
    pub fn new(opts: Options, log_file: PathBuf) -> Watchdog {
        Watchdog {
            opts,
            log: Logger { file: log_file },
            watched: BTreeMap::new(),
            poll: PollState {
                strike_from: -1,
                ..Default::default()
            },
        }
    }

    fn say(&self, msg: &str) {
        self.log.line(msg)
    }

    fn cap(&self) -> i64 {
        self.opts.console_cap
    }

    fn cap_mb(&self) -> i64 {
        self.opts.console_cap >> 20
    }

    fn console_name(&self) -> String {
        self.opts
            .console_log
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    }

    /// The console log, opened for reading; None if it is missing or cannot be opened now.
    fn open_console(&self, h: &mut dyn Host) -> Option<fs::File> {
        let p = self.opts.console_log.as_ref()?;
        if !p.is_file() {
            return None;
        }
        h.open_console(p).ok()
    }

    /// The console log's length now: -1 if it is missing, -2 if it is there but cannot be read now (a sharing
    /// violation, a scanner); a caller then keeps what it knew and tries again at the next poll.
    pub fn console_length(&self, h: &mut dyn Host) -> i64 {
        match self.open_console(h) {
            Some(f) => f.metadata().map(|m| m.len() as i64).unwrap_or(-2),
            None if self.opts.console_log.as_ref().is_some_and(|p| p.is_file()) => -2,
            None => -1,
        }
    }

    /// Copies the log's bytes [from, to) into dst: a new file, or appended. How many bytes reached dst, fewer if the
    /// log is shorter now or a write failed (a full disk), so that a caller never copies a byte twice; -1 if the log
    /// or dst cannot be opened.
    fn copy_range(&self, h: &mut dyn Host, dst: &Path, from: i64, to: i64, append: bool) -> i64 {
        let Some(mut input) = self.open_console(h) else {
            return -1;
        };
        let before = if append { file_len(dst) } else { 0 };
        let Ok(mut out) = h.open_copy(dst, append) else {
            return -1;
        };
        if input.seek(SeekFrom::Start(from.max(0) as u64)).is_ok() {
            let mut buf = vec![0u8; 1 << 20];
            let mut done: i64 = 0;
            while done < to - from {
                let want = ((to - from - done) as usize).min(buf.len());
                let n = match input.read(&mut buf[..want]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                if out.write_all(&buf[..n]).is_err() {
                    break;
                }
                done += n as i64;
            }
            let _ = out.flush();
        }
        drop(out);
        // what reached the file, also after a failed write
        match fs::metadata(dst) {
            Ok(m) => (m.len() as i64 - before).max(0),
            Err(_) => -1,
        }
    }

    /// Appends a note line of the watchdog's to a console copy, on a line of its own.
    fn note(&self, dst: &Path, text: &str) {
        let Ok(mut f) = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dst)
        else {
            return;
        };
        let mut lead = "";
        if let Ok(m) = f.metadata() {
            if m.len() > 0 && f.seek(SeekFrom::End(-1)).is_ok() {
                let mut b = [0u8; 1];
                if f.read_exact(&mut b).is_ok() && b[0] != b'\n' {
                    lead = "\n";
                }
            }
        }
        let _ = f.seek(SeekFrom::End(0));
        let _ = f.write_all(format!("{lead}beringia-watchdog: {text}\n").as_bytes());
    }

    /// Copies the log's bytes [from, to) into dst (a new file), at most the cap: its last cap bytes if longer, or,
    /// when `keep` (a byte the copy must have; `why` says what it is) is before those, half the cap from a quarter of
    /// the cap before `keep`, a note line, and the last half of the cap. The byte ranges copied, None if it could not.
    fn save_copy(&self, h: &mut dyn Host, dst: &Path, from: i64, to: i64, keep: i64, why: &str) -> Option<String> {
        let cap = self.cap();
        if to - from <= cap {
            return (self.copy_range(h, dst, from, to, false) >= 0).then(|| format!("{from}-{to}"));
        }
        if keep < from || keep >= to - cap {
            return (self.copy_range(h, dst, to - cap, to, false) >= 0).then(|| format!("{}-{to}", to - cap));
        }
        let half = cap / 2;
        let h0 = from.max(keep - cap / 4);
        let t0 = to - half;
        if self.copy_range(h, dst, h0, h0 + half, false) < 0 {
            return None;
        }
        self.note(
            dst,
            &format!(
                "bytes {}-{t0} of {} are left out here (this copy's cap is {} MB); {why} at byte {keep}",
                h0 + half,
                self.console_name(),
                self.cap_mb()
            ),
        );
        if self.copy_range(h, dst, t0, to, true) < 0 {
            return None;
        }
        Some(format!("{h0}-{},{t0}-{to}", h0 + half))
    }

    /// The SHA-256 of the log's bytes [from, to): Some("") if the log is shorter than `to` (so not the same log),
    /// None if it cannot be read now.
    fn console_hash(&self, h: &mut dyn Host, from: i64, to: i64) -> Option<String> {
        let mut f = self.open_console(h)?;
        let len = f.metadata().ok()?.len() as i64;
        if len < to {
            return Some(String::new());
        }
        let mut b = vec![0u8; (to - from) as usize];
        f.seek(SeekFrom::Start(from as u64)).ok()?;
        if f.read_exact(&mut b).is_err() {
            return Some(String::new());
        }
        Some(hex(&Sha256::digest(&b)))
    }

    pub fn arm_files(&self) -> Vec<PathBuf> {
        crate::restart::arm_files(&self.opts.state_dir)
    }

    pub fn read_arm(&self, arm_file: &Path) -> Option<Arm> {
        let text = fs::read(arm_file).ok()?;
        let text = String::from_utf8_lossy(&text);
        let mut kv = BTreeMap::new();
        for line in text.lines() {
            if let Some(i) = line.find('=') {
                if i > 0 {
                    kv.insert(
                        line[..i].trim().trim_start_matches('\u{feff}').to_string(),
                        line[i + 1..].trim().to_string(),
                    );
                }
            }
        }
        if kv.get("run_id").is_none_or(|v| v.is_empty()) {
            kv.insert("run_id".into(), "unknown".into());
        }
        if kv.get("distro").is_none_or(|v| v.is_empty()) {
            kv.insert("distro".into(), self.opts.distro.clone());
        }
        if kv.get("instance").is_none_or(|v| v.is_empty()) {
            let dir = arm_file
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let n = dir.strip_prefix("run").filter(|d| !d.is_empty()).unwrap_or("");
            kv.insert("instance".into(), n.to_string());
        }
        Some(Arm {
            kv,
            arm_file: arm_file.to_path_buf(),
        })
    }

    pub fn run_dir(&self, arm: &Arm) -> PathBuf {
        let d = arm.get("run_dir");
        if !d.is_empty() && Path::new(d).is_dir() {
            return PathBuf::from(d);
        }
        let safe: String = arm
            .run_id()
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '_' || c == '.' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let d = self.opts.state_dir.join("incidents").join(safe);
        let _ = fs::create_dir_all(&d);
        d
    }

    fn disarm(&self, arm: &Arm, reason: &str) {
        // only this run's marker: `beringia boot` may have armed a new run in the meantime
        match self.read_arm(&arm.arm_file) {
            Some(now) if now.run_id() == arm.run_id() => {}
            _ => return,
        }
        let dest = self.run_dir(arm).join(format!("armed.{reason}"));
        let _ = fs::remove_file(&dest);
        if fs::rename(&arm.arm_file, &dest).is_err() {
            let _ = fs::remove_file(&arm.arm_file);
        }
    }

    fn state_path(arm: &Arm) -> PathBuf {
        arm.arm_file
            .parent()
            .map(|p| p.join("watchdog.state"))
            .unwrap_or_default()
    }

    /// The saved offsets of this very run.
    fn read_state(&self, arm: &Arm) -> Option<BTreeMap<String, String>> {
        let text = fs::read_to_string(Self::state_path(arm)).ok()?;
        let mut kv = BTreeMap::new();
        for line in text.lines() {
            if let Some(i) = line.find('=') {
                if i > 0 {
                    kv.insert(line[..i].to_string(), line[i + 1..].to_string());
                }
            }
        }
        if kv.get("run_id").map(String::as_str) != Some(arm.run_id()) {
            return None;
        }
        for k in ["start", "copied", "fp_from", "fp_to"] {
            kv.get(k)?.parse::<i64>().ok()?;
        }
        Some(kv)
    }

    fn save_watch(w: &mut Watch) {
        let text = [
            format!("run_id={}", w.run_id),
            format!("start={}", w.start),
            format!("start_known={}", u8::from(w.start_known)),
            format!("copied={}", w.copied),
            format!("capped={}", u8::from(w.capped)),
            format!("vm_id={}", w.vm_id),
            format!("fp_from={}", w.fp_from),
            format!("fp_to={}", w.fp_to),
            format!("fp_hash={}", w.fp_hash),
        ]
        .join("\r\n")
            + "\r\n";
        if text == w.saved {
            return;
        }
        let p = Self::state_path(&w.arm);
        let tmp = PathBuf::from(format!("{}.tmp", p.display()));
        if fs::write(&tmp, &text).is_ok() && fs::rename(&tmp, &p).is_ok() {
            w.saved = text;
        }
    }

    /// Stops watching a run: forgets it and its saved offsets.
    fn forget(&mut self, key: &Path) {
        if let Some(w) = self.watched.remove(key) {
            if self.read_state(&w.arm).is_some() {
                let _ = fs::remove_file(Self::state_path(&w.arm));
            }
        }
    }

    /// Notes which log the run's offsets are in: the SHA-256 of the last 4 KB up to `copied`.
    fn set_fingerprint(&self, h: &mut dyn Host, w: &mut Watch) {
        if w.copied <= 0 {
            w.fp_from = 0;
            w.fp_to = 0;
            w.fp_hash.clear();
            return;
        }
        let from = (w.copied - 4096).max(0);
        if let Some(sum) = self.console_hash(h, from, w.copied).filter(|s| !s.is_empty()) {
            w.fp_from = from;
            w.fp_to = w.copied;
            w.fp_hash = sum;
        }
    }

    /// Whether the console log is still the one the run's offsets are in: Some(false) if it is a new file (rotated:
    /// shorter, or those 4 KB differ); None if it cannot be read now.
    fn same_console(&self, h: &mut dyn Host, w: &Watch) -> Option<bool> {
        if w.fp_to <= 0 {
            return Some(true);
        }
        self.console_hash(h, w.fp_from, w.fp_to).map(|s| s == w.fp_hash)
    }

    /// Where the run's part begins in the log as it is now (`len`): its start, or 0 if the log is a new file or the
    /// start is not known (a copy is then the log's last cap bytes).
    fn part_start(&self, h: &mut dyn Host, w: Option<&Watch>, len: i64) -> i64 {
        let Some(w) = w else { return 0 };
        if !w.start_known || w.start > len {
            return 0;
        }
        if self.same_console(h, w) == Some(false) {
            return 0;
        }
        w.start
    }

    /// A run first seen in this poll. start: where its part of the console log begins, -1 if not known (armed before
    /// the watchdog started). Saved offsets of the same run (the watchdog restarted) bring back its offsets and VM.
    fn new_watch(&self, h: &mut dyn Host, arm: &Arm, start: i64) -> Watch {
        let mut w = Watch {
            arm: arm.clone(),
            run_id: arm.run_id().to_string(),
            name: arm.name(),
            last_beat: h.now(),
            start: start.max(0),
            start_known: start >= 0,
            copied: start,
            mirrored: 0,
            capped: false,
            vm_id: String::new(),
            fp_from: 0,
            fp_to: 0,
            fp_hash: String::new(),
            saved: String::new(),
        };
        if let Some(s) = self.read_state(arm) {
            let n = |k: &str| s.get(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
            w.start = n("start");
            w.start_known = s.get("start_known").map(String::as_str) == Some("1");
            w.copied = n("copied");
            w.capped = s.get("capped").map(String::as_str) == Some("1");
            w.vm_id = s.get("vm_id").cloned().unwrap_or_default();
            w.fp_from = n("fp_from");
            w.fp_to = n("fp_to");
            w.fp_hash = s.get("fp_hash").cloned().unwrap_or_default();
            self.say(&format!(
                "run {}: watched again from its saved offsets (its part from byte {}, {} copied, VM {})",
                w.name, w.start, w.copied, w.vm_id
            ));
        } else {
            self.set_fingerprint(h, &mut w);
        }
        w.mirrored = file_len(&self.run_dir(arm).join("console.log"));
        Self::save_watch(&mut w);
        w
    }

    /// Appends to the run's console.log what the console log gained since the last poll, up to the cap.
    fn update_mirror(&mut self, h: &mut dyn Host, key: &Path) {
        let Some(mut w) = self.watched.get(key).cloned() else {
            return;
        };
        if w.capped {
            return;
        }
        let len = self.console_length(h);
        if len < 0 {
            return; // missing, or cannot be read now: the next poll
        }
        let dir = self.run_dir(&w.arm);
        let mirror = dir.join("console.log");
        let log = self.console_name();
        let cap_mb = self.cap_mb();
        if w.copied < 0 {
            // armed before the watchdog started, and no saved offsets: its part before now is not known. console.log
            // goes on from here; console-before.log keeps, once, the log's last cap bytes before it.
            w.copied = len;
            self.set_fingerprint(h, &mut w);
            self.note(
                &mirror,
                &format!(
                    "the watchdog started while this run was armed: its part of {log} before byte {len} is not in \
                     this copy (console-before.log has the {cap_mb} MB before it)"
                ),
            );
            let before = dir.join("console-before.log");
            if !before.exists() {
                self.copy_range(h, &before, (len - self.cap()).max(0), len, false);
            }
            self.say(&format!(
                "run {}: armed before the watchdog started; console.log from byte {len} on, console-before.log has \
                 the {cap_mb} MB before",
                w.name
            ));
        } else {
            match self.same_console(h, &w) {
                None => return,
                Some(true) => {}
                Some(false) => {
                    self.note(
                        &mirror,
                        &format!(
                            "{log} is a new file (it has {len} bytes and is not the log the first {} bytes were \
                             copied from; it was rotated): this copy goes on from its byte 0",
                            w.copied
                        ),
                    );
                    self.say(&format!(
                        "run {}: the console log is a new file ({len} bytes, not the log {} bytes were copied from); \
                         copying it from byte 0",
                        w.name, w.copied
                    ));
                    w.start = 0;
                    w.start_known = true;
                    w.copied = 0;
                    self.set_fingerprint(h, &mut w);
                }
            }
        }
        w.mirrored = file_len(&mirror);
        let to = len.min(w.copied + (self.cap() - w.mirrored).max(0));
        if to > w.copied {
            let n = self.copy_range(h, &mirror, w.copied, to, true);
            if n > 0 {
                w.copied += n;
                self.set_fingerprint(h, &mut w);
            }
            w.mirrored = file_len(&mirror);
        }
        if w.mirrored >= self.cap() && len > w.copied {
            self.note(
                &mirror,
                &format!(
                    "console.log stops here, at its cap of {cap_mb} MB: the rest of this run's console is in {log} \
                     from byte {}; an incident copy (console-<time>.log) or, at an orderly end, console-tail.log has \
                     its last {cap_mb} MB",
                    w.copied
                ),
            );
            self.say(&format!(
                "run {}: console.log reached its cap of {cap_mb} MB; no more is copied into it",
                w.name
            ));
            w.capped = true;
        }
        Self::save_watch(&mut w);
        self.watched.insert(key.to_path_buf(), w);
    }

    /// The console log's length, waiting a little while it cannot be read (the log is the evidence).
    fn length_patiently(&self, h: &mut dyn Host) -> i64 {
        let mut len = self.console_length(h);
        for _ in 0..10 {
            if len != -2 {
                break;
            }
            h.sleep(Duration::from_millis(500));
            len = self.console_length(h);
        }
        len
    }

    /// A run that passed the cap and ended in order: its last cap bytes that console.log does not have, once, as
    /// console-tail.log.
    fn save_tail(&self, h: &mut dyn Host, w: &Watch) {
        if !w.capped {
            return;
        }
        let len = self.length_patiently(h);
        if len < 0 {
            return;
        }
        let mut from = w.copied;
        if self.same_console(h, w) == Some(false) {
            from = 0;
        }
        let from = from.max(len - self.cap());
        let dst = self.run_dir(&w.arm).join("console-tail.log");
        if self.copy_range(h, &dst, from, len, false) >= 0 {
            self.say(&format!(
                "run {}: console-tail.log has bytes {from}-{len} of the console log (console.log stopped at its cap)",
                w.name
            ));
        }
    }

    /// An incident's evidence in the run directory: the run's part of the console log (keep: a byte the copy must
    /// have, where a hang began), the watchdog log's tail and a summary.
    fn save_incident(&self, h: &mut dyn Host, arm: &Arm, reason: &str, detail: &str, keep: i64) -> PathBuf {
        let ts = time::file_stamp();
        let dir = self.run_dir(arm);
        let w = self.watched.get(&arm.arm_file).cloned();
        let len = self.length_patiently(h);
        let from = self.part_start(h, w.as_ref(), len);
        let copied = if len >= 0 {
            self.save_copy(
                h,
                &dir.join(format!("console-{ts}.log")),
                from,
                len,
                keep,
                "the last answered poll began",
            )
        } else {
            None
        };
        let tf = |b: bool| if b { "True" } else { "False" };
        let log = self.console_name();
        let summary = [
            format!("reason={reason}"),
            format!("time={}", time::iso(time::unix_now())),
            format!("run_id={}", arm.run_id()),
            format!("instance={}", arm.instance()),
            format!("distro={}", arm.distro()),
            format!("detail={detail}"),
            format!("console_log_saved={}", tf(copied.is_some())),
            format!("console_log_part={from}-{len} of {log}"),
            format!("console_log_bytes={} of {log}", copied.clone().unwrap_or_default()),
            format!("dry_run={}", tf(self.opts.dry_run)),
        ];
        let _ = fs::write(dir.join(format!("incident-{ts}.txt")), summary.join("\r\n") + "\r\n");
        let text = self.log.text();
        if !text.is_empty() {
            let lines: Vec<&str> = text.lines().collect();
            let tail = &lines[lines.len().saturating_sub(80)..];
            let _ = fs::write(dir.join(format!("watchdog-{ts}.log")), tail.join("\r\n") + "\r\n");
        }
        dir
    }

    /// One poll: the markers, the console copies, the VM and the probes.
    pub fn poll(&mut self, h: &mut dyn Host) {
        // The console log's length is read before the markers: a run first seen in this poll was armed after the last
        // poll that read them, so after the last length read. A read that fails keeps the last length read.
        let console_now = self.console_length(h);
        let console_before = self.poll.console_length;
        if console_now != -2 {
            self.poll.console_length = Some(console_now);
        }
        let arms: Vec<Arm> = self.arm_files().iter().filter_map(|f| self.read_arm(f)).collect();
        // runs whose marker is gone or belongs to a new run now: an orderly end
        let keys: Vec<PathBuf> = self.watched.keys().cloned().collect();
        for key in keys {
            let w = self.watched[&key].clone();
            let same = arms
                .iter()
                .find(|a| a.arm_file == key)
                .is_some_and(|a| a.run_id() == w.run_id);
            if !same {
                self.update_mirror(h, &key);
                let w = self.watched[&key].clone();
                self.save_tail(h, &w);
                self.say(&format!("run {}: disarmed (marker removed)", w.name));
                self.forget(&key);
            }
        }
        if arms.is_empty() {
            self.poll.strikes = 0;
            self.poll.strike_from = -1;
        }
        let now = time::unix_now();
        let mut live: Vec<Arm> = Vec::new();
        for arm in &arms {
            let name = arm.name();
            if !self.watched.contains_key(&arm.arm_file) {
                let mut start = -1; // not known: no length read before
                if let Some(before) = console_before {
                    start = before.max(0); // -1: there was no log, so all of it is new
                                           // gone, or shorter now: a new file (rotated)
                    if console_now == -1 || (console_now >= 0 && start > console_now) {
                        start = 0;
                    }
                }
                let w = self.new_watch(h, arm, start);
                self.watched.insert(arm.arm_file.clone(), w);
                let exp = match arm.get("expires").parse::<i64>() {
                    Ok(e) => time::iso(e).replace('T', " "),
                    Err(_) => "never".into(),
                };
                self.say(&format!(
                    "run {name}: armed (distro {}, dir {}, expires {exp})",
                    arm.distro(),
                    arm.get("run_dir")
                ));
            }
            let expired = arm.get("expires").parse::<i64>().is_ok_and(|e| e < now);
            if expired {
                self.update_mirror(h, &arm.arm_file);
                // Stop the run instead of just walking away: without the probes WSL idles the VM out within a minute
                // or so, which would kill a still-running XNU with its disk image mounted read-write. Disarmed as
                // expired first: the stop command (beringia stop --run) moves a marker it still finds to armed.stopped,
                // and the run's directory would not say that the watchdog ended it (run 20261214-194329); without
                // the marker it takes the run's directory from run/last (crates/cli/src/run/stop.rs).
                self.disarm(arm, "expired");
                let stop = arm.get("stop_script");
                if !stop.is_empty() && !h.vm_ids().is_empty() {
                    if self.opts.dry_run {
                        self.say(&format!(
                            "run {name}: armed period expired; DRY RUN, not running {stop}"
                        ));
                    } else {
                        let mut cmd = stop.to_string();
                        if !arm.instance().is_empty() {
                            cmd = format!("env BERINGIA_INSTANCE={} {cmd}", arm.instance());
                        }
                        let mut a = vec![
                            "-d".to_string(),
                            arm.distro().to_string(),
                            "-u".into(),
                            "root".into(),
                            "-e".into(),
                        ];
                        a.extend(split(&cmd));
                        let st = h.wsl(&a, Duration::from_secs(180));
                        self.say(&format!("run {name}: armed period expired; ran {cmd} ({})", st.said()));
                    }
                }
                self.update_mirror(h, &arm.arm_file);
                if let Some(w) = self.watched.get(&arm.arm_file).cloned() {
                    self.save_tail(h, &w);
                }
                self.say(&format!("run {name}: disarmed (expired)"));
                self.forget(&arm.arm_file);
            } else {
                self.update_mirror(h, &arm.arm_file);
                live.push(arm.clone());
            }
        }
        if live.is_empty() {
            return;
        }
        // The VM, not the distribution: vmmemWSL is the VM's memory process; a new id means a new VM. A run's VM is
        // the one it was first seen on, kept in its saved offsets across a restart of the watchdog; the VM and its
        // answers are every armed run's: an incident is an incident of each run on it.
        let mut fail: Option<String> = None;
        let vm_now = h.vm_ids();
        let mut gone: Vec<Arm> = Vec::new();
        for arm in &live {
            if let Some(w) = self.watched.get_mut(&arm.arm_file) {
                if w.vm_id.is_empty() && !vm_now.is_empty() {
                    w.vm_id = vm_now.clone();
                    Self::save_watch(w);
                }
                if vm_now.is_empty() || vm_now != w.vm_id {
                    gone.push(arm.clone());
                }
            }
        }
        if !gone.is_empty() {
            for arm in &gone {
                let old = self
                    .watched
                    .get(&arm.arm_file)
                    .map(|w| w.vm_id.clone())
                    .unwrap_or_default();
                let why = if vm_now.is_empty() {
                    "WSL VM process gone (guest panic/reset, or shut down by hand)".to_string()
                } else {
                    format!("WSL VM restarted (process {old} -> {vm_now})")
                };
                let dir = self.save_incident(h, arm, "vm-exited", &why, -1);
                self.disarm(arm, "vm-exited");
                self.say(&format!(
                    "run {}: INCIDENT vm-exited ({why}); evidence in {}",
                    arm.name(),
                    dir.display()
                ));
                self.forget(&arm.arm_file);
            }
            return; // runs already on the new VM are probed from the next poll on
        }
        // starts the distribution again if WSL stopped it for being idle; that is harmless (the VM is up)
        let mut distros: Vec<String> = live.iter().map(|a| a.distro().to_string()).collect();
        distros.sort();
        distros.dedup();
        for d in distros {
            let mut a = vec!["-d".to_string(), d.clone(), "-e".into()];
            a.extend(split(&self.opts.probe_command));
            let pr = h.wsl(&a, Duration::from_secs(self.opts.probe_timeout));
            if pr.timed_out {
                fail = Some(format!("probe of {d} timed out after {}s", self.opts.probe_timeout));
                break;
            } else if pr.code != 0 {
                fail = Some(format!("probe of {d} exited {}", pr.code));
                break;
            }
        }
        let names: Vec<String> = live.iter().map(Arm::name).collect();
        let names = names.join(", ");
        if let Some(fail) = fail {
            self.poll.strikes += 1;
            // the hang began after the last answered probe, so after the length read when that poll began
            if self.poll.strikes == 1 {
                self.poll.strike_from = console_before.unwrap_or(-1);
            }
            self.say(&format!(
                "runs {names}: no answer ({fail}), strike {}/{}",
                self.poll.strikes, self.opts.strike_limit
            ));
            if self.poll.strikes >= self.opts.strike_limit {
                let from = self.poll.strike_from;
                let dirs: Vec<String> = live
                    .iter()
                    .map(|a| self.save_incident(h, a, "hang", &fail, from).display().to_string())
                    .collect();
                if self.opts.dry_run {
                    self.say(&format!(
                        "runs {names}: INCIDENT hang; DRY RUN, not shutting down; evidence in {}",
                        dirs.join(", ")
                    ));
                } else {
                    self.say(&format!(
                        "runs {names}: INCIDENT hang; evidence in {}; running wsl --shutdown --force",
                        dirs.join(", ")
                    ));
                    let sd = h.wsl(&["--shutdown".to_string(), "--force".into()], Duration::from_secs(120));
                    self.say(&format!("runs {names}: shutdown {}", sd.said()));
                }
                for arm in &live {
                    self.disarm(arm, "hang");
                    self.forget(&arm.arm_file);
                }
                self.poll.strikes = 0;
                self.poll.strike_from = -1;
            }
        } else {
            if self.poll.strikes > 0 {
                self.say(&format!(
                    "runs {names}: answering again after {} strike(s)",
                    self.poll.strikes
                ));
            }
            self.poll.strikes = 0;
            self.poll.strike_from = -1;
            let beat = Duration::from_secs(self.opts.heartbeat_minutes * 60);
            let now = h.now();
            let mut beats = Vec::new();
            for arm in &live {
                if let Some(w) = self.watched.get_mut(&arm.arm_file) {
                    if now.saturating_sub(w.last_beat) >= beat {
                        w.last_beat = now;
                        beats.push(w.name.clone());
                    }
                }
            }
            for n in beats {
                self.say(&format!("run {n}: still armed, WSL answering"));
            }
        }
    }

    /// Forgets what it watches, as a restarted watchdog would (its saved offsets stay).
    pub fn restart_state(&mut self) {
        self.watched.clear();
        self.poll = PollState {
            strike_from: -1,
            ..Default::default()
        };
    }
}
