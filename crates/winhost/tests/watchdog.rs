// SPDX-License-Identifier: GPL-2.0-only
//! The watchdog's console copies on a stand-in console log (was tests/run/watchdog-console.ps1): a stand-in VM and
//! wsl.exe, a console log kept open for appending as WSL keeps it, the polls driven one by one. A run's console.log is
//! the log from the last poll before it was armed, appended per poll and never rewritten, and stops at the cap with a
//! note; two armed runs keep their own offsets; an incident copy is the run's part, its last cap bytes if larger, and
//! keeps where a hang began; a log that is rotated (renamed away and a new one made, even one already longer than what
//! was copied) is followed from its byte 0; a log that cannot be opened for a while or shrinks during a copy, and a
//! write that fails half-way, lose and repeat nothing; a restarted watchdog goes on from the saved offsets, and a run
//! armed before it started gets console-before.log; a capped run that ends in order gets console-tail.log; a run armed
//! on a log already full of other runs gets none of their bytes in any copy, and no copy passes the cap.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use beringia_winhost::host::{Host, WslOut};
use beringia_winhost::watchdog::{Options, Watch, Watchdog};

const CAP: i64 = 1 << 20;

struct FailAfter {
    inner: File,
    left: usize,
}

impl Write for FailAfter {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if b.len() > self.left {
            self.inner.write_all(&b[..self.left])?;
            self.left = 0;
            return Err(io::Error::other("There is not enough space on the disk."));
        }
        self.inner.write_all(b)?;
        self.left -= b.len();
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

struct Fake {
    t: Duration,
    vm: String,
    probe_fails: bool,
    blocked: bool,
    shrink_to: Option<u64>,
    fail_after: Option<usize>,
    calls: Vec<String>,
    /// What `beringia stop --run` does to a marker it finds: (the marker, where it moves it).
    stop_moves: Option<(PathBuf, PathBuf)>,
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
        self.calls.push(args.join(" "));
        if let Some((marker, to)) = &self.stop_moves {
            if args.iter().any(|a| a == "/bin/false") && marker.exists() {
                fs::rename(marker, to).unwrap();
            }
        }
        if self.probe_fails {
            return WslOut {
                timed_out: true,
                code: -1,
                out: String::new(),
            };
        }
        WslOut::ok()
    }
    fn open_console(&mut self, path: &Path) -> io::Result<File> {
        if self.blocked {
            return Err(io::Error::other(
                "The process cannot access the file because it is being used by another process",
            ));
        }
        File::open(path)
    }
    fn open_copy(&mut self, dst: &Path, append: bool) -> io::Result<Box<dyn Write>> {
        if let Some(n) = self.shrink_to.take() {
            OpenOptions::new().write(true).open(&self.log)?.set_len(n)?;
        }
        let f = OpenOptions::new()
            .write(true)
            .create(true)
            .append(append)
            .truncate(!append)
            .open(dst)?;
        Ok(match self.fail_after.take() {
            Some(left) => Box::new(FailAfter { inner: f, left }),
            None => Box::new(f),
        })
    }
}

struct T {
    tmp: PathBuf,
    log: PathBuf,
    wdlog: PathBuf,
    writer: Option<File>,
    rotations: u32,
    wd: Watchdog,
    fake: Fake,
}

impl Drop for T {
    fn drop(&mut self) {
        self.writer = None;
        let _ = fs::remove_dir_all(&self.tmp);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

impl T {
    fn new() -> T {
        T::with("", true)
    }

    fn with(name: &str, dry_run: bool) -> T {
        let tmp = std::env::temp_dir().join(format!("beringia-watchdog-test-{}{name}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let log = tmp.join("wsl-console.log");
        let wdlog = tmp.join("watchdog.log");
        let writer = OpenOptions::new().create(true).append(true).open(&log).unwrap();
        let wd = Watchdog::new(
            Options {
                state_dir: tmp.clone(),
                console_log: Some(log.clone()),
                distro: "Fake".into(),
                probe_timeout: 20,
                strike_limit: 3,
                heartbeat_minutes: 10,
                probe_command: "true".into(),
                console_cap: CAP,
                dry_run,
            },
            wdlog.clone(),
        );
        T {
            fake: Fake {
                t: Duration::ZERO,
                vm: "100".into(),
                probe_fails: false,
                blocked: false,
                shrink_to: None,
                fail_after: None,
                calls: vec![],
                stop_moves: None,
                log: log.clone(),
            },
            tmp,
            log,
            wdlog,
            writer: Some(writer),
            rotations: 0,
            wd,
        }
    }

    fn poll(&mut self) {
        self.wd.poll(&mut self.fake);
    }

    fn grow(&mut self, tag: &str, bytes: usize) {
        let mut s = String::new();
        let mut i = 0;
        while s.len() < bytes {
            s.push_str(&format!(
                "{tag} line {i:07} ................................................\n"
            ));
            i += 1;
        }
        let w = self.writer.as_mut().unwrap();
        w.write_all(s.as_bytes()).unwrap();
        w.flush().unwrap();
    }

    /// A rotation as `wsl restart` and WSL do it: the log renamed away while the VM is down, a new one at the start.
    fn rotate(&mut self) {
        self.writer = None;
        self.rotations += 1;
        fs::rename(
            &self.log,
            self.tmp.join(format!("wsl-console-rotated-{}.log", self.rotations)),
        )
        .unwrap();
        self.writer = Some(
            OpenOptions::new()
                .create_new(true)
                .append(true)
                .open(&self.log)
                .unwrap(),
        );
    }

    fn len(&self) -> i64 {
        fs::metadata(&self.log).unwrap().len() as i64
    }

    fn read_log(&self, from: i64, to: i64) -> Vec<u8> {
        let b = fs::read(&self.log).unwrap();
        b[from as usize..(to as usize).min(b.len())].to_vec()
    }

    fn arm(&self, slot: &str, id: &str, instance: &str, expires_in: i64) -> PathBuf {
        let rd = self.tmp.join("runs").join(id);
        fs::create_dir_all(&rd).unwrap();
        fs::create_dir_all(self.tmp.join(slot)).unwrap();
        let exp = beringia_winhost::time::unix_now() + expires_in;
        fs::write(
            self.tmp.join(slot).join("armed"),
            format!(
                "run_id={id}\ninstance={instance}\nrun_dir={}\ndistro=Fake\nexpires={exp}\nstop_script=/bin/false\n",
                rd.display()
            ),
        )
        .unwrap();
        rd
    }

    fn unarm(&self, slot: &str) {
        fs::remove_file(self.tmp.join(slot).join("armed")).unwrap();
    }

    fn state_file(&self, slot: &str) -> PathBuf {
        self.tmp.join(slot).join("watchdog.state")
    }

    fn watch_of(&self, id: &str) -> Watch {
        self.wd.watched.values().find(|w| w.run_id == id).cloned().expect(id)
    }

    fn wdlog(&self) -> String {
        fs::read_to_string(&self.wdlog).unwrap_or_default()
    }
}

fn mirror(rd: &Path) -> Vec<u8> {
    fs::read(rd.join("console.log")).unwrap_or_default()
}

/// The run directory's one incident: its console copy and its summary's lines.
fn incident(rd: &Path) -> Option<(Vec<u8>, Vec<String>)> {
    let names: Vec<String> = fs::read_dir(rd)
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let c: Vec<&String> = names
        .iter()
        .filter(|n| {
            n.strip_prefix("console-")
                .and_then(|m| m.strip_suffix(".log"))
                .is_some_and(|m| {
                    m.len() == 15
                        && m.as_bytes()[8] == b'-'
                        && m.bytes().enumerate().all(|(i, c)| i == 8 || c.is_ascii_digit())
                })
        })
        .collect();
    let i: Vec<&String> = names
        .iter()
        .filter(|n| n.starts_with("incident-") && n.ends_with(".txt"))
        .collect();
    if c.len() != 1 || i.len() != 1 {
        return None;
    }
    let summary = fs::read_to_string(rd.join(i[0]))
        .ok()?
        .lines()
        .map(str::to_string)
        .collect();
    Some((fs::read(rd.join(c[0])).ok()?, summary))
}

fn part(b: &[u8], from: i64, count: i64) -> Vec<u8> {
    b[from as usize..(from + count) as usize].to_vec()
}

/// The bytes after the note line that begins `tail`.
fn after_note(tail: &[u8]) -> Vec<u8> {
    let nl = tail.iter().position(|&c| c == b'\n').unwrap();
    tail[nl + 1..].to_vec()
}

/// An expired run, not a dry run: the watchdog disarms it as expired, then runs its stop command, which (as
/// `beringia stop --run` does) moves a marker it still finds to armed.stopped: run 20261214-194329 ended that way and
/// its directory did not say that the watchdog had ended it.
#[test]
fn an_expired_run_is_disarmed_as_expired_before_its_stop_command_runs() {
    let mut t = T::with("-expired", false);
    t.grow("before", 2000);
    t.poll();
    let rd = t.arm("run", "X", "0", -5);
    t.fake.stop_moves = Some((t.tmp.join("run").join("armed"), rd.join("armed.stopped")));
    t.grow("X", 3000);
    t.poll();
    assert!(
        t.fake.calls.iter().any(|c| c.contains("/bin/false")),
        "{:?}",
        t.fake.calls
    );
    assert!(rd.join("armed.expired").exists(), "the run says the watchdog ended it");
    assert!(!rd.join("armed.stopped").exists());
    assert!(!t.tmp.join("run").join("armed").exists());
    let log = fs::read_to_string(&t.wdlog).unwrap();
    assert!(
        log.contains("armed period expired; ran env BERINGIA_INSTANCE=0 /bin/false"),
        "{log}"
    );
}

#[test]
fn the_watchdogs_console_copies() {
    let mut t = T::new();
    let log = t.log.display().to_string();

    // 1. Nothing armed: the watchdog only notes the log's length.
    t.grow("pre", 300_000);
    t.poll();
    let p0 = t.len();
    assert_eq!(t.wd.poll.console_length, Some(p0), "idle poll: the length is noted");

    // 2. Run A is armed after that poll: its console.log is the log from that poll's length on.
    t.grow("gap", 5000);
    let a = t.arm("run", "A", "0", 3600);
    t.grow("A", 100_000);
    t.poll();
    let m = mirror(&a);
    assert_eq!(
        m,
        t.read_log(p0, t.len()),
        "A: console.log = the log from the previous poll on"
    );
    assert!(!text(&m).contains("pre line") && text(&m).starts_with("gap line"));

    // 3. Appended, not rewritten: a byte changed in console.log stays.
    let mut b = fs::read(a.join("console.log")).unwrap();
    let orig = b[0];
    b[0] = 90;
    fs::write(a.join("console.log"), &b).unwrap();
    let before = m.len();
    t.grow("A2", 50_000);
    t.poll();
    let m = mirror(&a);
    let want = t.read_log(p0, t.len());
    assert!(
        m[0] == 90 && m.len() == want.len() && m[1..] == want[1..] && m.len() > before,
        "A: only the new bytes"
    );
    let mut b = m.clone();
    b[0] = orig;
    fs::write(a.join("console.log"), &b).unwrap();

    // 4. Run B (instance 1) is armed while A goes: its own start.
    let p3 = t.len();
    let bd = t.arm("run1", "B", "1", 3600);
    t.grow("B", 80_000);
    t.poll();
    assert_eq!(mirror(&bd), t.read_log(p3, t.len()), "B: the log from its own start");
    assert_eq!(mirror(&a), t.read_log(p0, t.len()), "A: still the log from its start");
    let mut starts: Vec<i64> = t.wd.watched.values().map(|w| w.start).collect();
    starts.sort();
    assert_eq!(starts, vec![p0, p3]);

    // 5. The cap: console.log stops at 1 MB with one note line.
    t.grow("big", 1_100_000);
    t.poll();
    for (dir, start, name) in [(&a, p0, "A"), (&bd, p3, "B")] {
        let m = mirror(dir);
        let note = text(&m[CAP as usize..]);
        assert_eq!(
            part(&m, 0, CAP),
            t.read_log(start, start + CAP),
            "{name}: the first 1 MB of its part"
        );
        assert!(
            note.trim_start_matches('\n')
                .starts_with("beringia-watchdog: console.log stops here, at its cap of 1 MB"),
            "{name}: {note}"
        );
        assert!((m.len() as i64) < CAP + 1024);
    }
    let size_a = mirror(&a).len();
    t.grow("more", 10_000);
    t.poll();
    assert_eq!(mirror(&a).len(), size_a, "A: nothing more after the cap");
    assert_eq!(t.wdlog().matches("reached its cap").count(), 2, "the cap, once per run");

    // 6. VM exited: each run gets the last 1 MB of its part.
    t.grow("crash", 20_000);
    t.grow("PANIC", 100);
    t.fake.vm = "101".into();
    t.poll();
    let end = t.len();
    for (dir, name) in [(&a, "A"), (&bd, "B")] {
        let (c, s) = incident(dir).unwrap_or_else(|| panic!("{name}: an incident"));
        assert_eq!(c, t.read_log(end - CAP, end), "{name}: the last 1 MB");
        assert!(text(&c).contains("PANIC line"));
        assert!(s.contains(&"console_log_saved=True".to_string()), "{s:?}");
        assert!(dir.join("armed.vm-exited").exists());
    }
    assert!(t.wd.watched.is_empty(), "no run watched after the incident");

    // 7. A run whose part is below the cap, then a hang (dry run): the copy is the whole part.
    t.poll();
    let p8 = t.len();
    t.grow("gap2", 1000);
    let c = t.arm("run", "C", "0", 3600);
    t.grow("C", 30_000);
    t.poll();
    t.fake.probe_fails = true;
    t.grow("C2", 1000);
    t.poll();
    t.poll();
    t.poll();
    t.fake.probe_fails = false;
    let end = t.len();
    let (ic, s) = incident(&c).expect("C: a hang incident");
    assert_eq!(ic, t.read_log(p8, end), "C: its whole part");
    assert!(s.contains(&format!("console_log_bytes={p8}-{end} of {log}")), "{s:?}");
    assert!(c.join("armed.hang").exists());
    assert_eq!(mirror(&c), t.read_log(p8, end));
    let l = t.wdlog();
    assert!(l.contains("strike 3/3") && l.contains("INCIDENT hang; DRY RUN"), "{l}");
    assert!(!t.fake.calls.iter().any(|c| c.contains("shutdown")));

    // 8. The log is rotated: the copy goes on from the new log's byte 0, after a note.
    t.poll();
    let p13 = t.len();
    let d = t.arm("run", "D", "0", 3600);
    t.grow("D", 20_000);
    t.poll();
    let old = t.read_log(p13, t.len());
    t.rotate();
    t.grow("new", 8000);
    t.poll();
    let m = mirror(&d);
    let tail = &m[old.len()..];
    assert_eq!(m[..old.len()], old[..]);
    assert!(text(tail).starts_with("beringia-watchdog: ") && text(tail).contains("is a new file"));
    assert_eq!(after_note(tail), t.read_log(0, t.len()), "D: the new log from byte 0");
    assert!(t.wdlog().contains("the console log is a new file"));
    t.grow("new2", 500);
    t.fake.vm = "102".into();
    t.poll();
    let (ic, _) = incident(&d).expect("D: an incident");
    assert_eq!(
        ic,
        t.read_log(0, t.len()),
        "D: the incident copy is the new log from byte 0"
    );

    // 9. A run armed before the watchdog started: a note, then the log from then on; an incident: the last 1 MB.
    t.grow("pre3", 1_200_000);
    let e = t.arm("run", "E", "0", 3600);
    t.wd.restart_state();
    t.poll();
    let p17 = t.len();
    let m = mirror(&e);
    assert!(text(&m).starts_with("beringia-watchdog: the watchdog started while this run was armed") && m.len() < 1024);
    assert_eq!(
        fs::read(e.join("console-before.log")).unwrap(),
        t.read_log(p17 - CAP, p17)
    );
    let note_len = m.len();
    t.grow("E", 7000);
    t.poll();
    assert_eq!(
        mirror(&e)[note_len..],
        t.read_log(p17, t.len())[..],
        "E: then the log from that poll on"
    );
    t.fake.vm = "103".into();
    t.poll();
    let end = t.len();
    let (ic, _) = incident(&e).expect("E: an incident");
    assert_eq!(ic, t.read_log(end - CAP, end));

    // 10. An expired run (dry run): copied, then disarmed.
    t.poll();
    let p20 = t.len();
    let g = t.arm("run", "G", "0", -5);
    t.grow("G", 3000);
    t.poll();
    assert_eq!(mirror(&g), t.read_log(p20, t.len()));
    assert!(g.join("armed.expired").exists() && t.wd.watched.is_empty() && !t.state_file("run").exists());

    // 11. The log cannot be opened on an idle poll: the last length read stays, and is the next run's start.
    t.poll();
    let good = t.len();
    t.grow("S1Agap", 2000);
    t.fake.blocked = true;
    t.poll();
    t.fake.blocked = false;
    assert_eq!(t.wd.poll.console_length, Some(good));
    let r = t.arm("run", "S1A", "0", 3600);
    t.grow("S1ARUN", 20_000);
    t.poll();
    assert_eq!(t.watch_of("S1A").start, good);
    assert_eq!(mirror(&r), t.read_log(good, t.len()));
    t.unarm("run");
    t.poll();
    assert!(
        !t.state_file("run").exists(),
        "an orderly end forgets the saved offsets"
    );

    // 12. The log cannot be opened on the poll that first sees a run: its start is still the last length read.
    t.poll();
    let good = t.len();
    let r = t.arm("run", "S1B", "0", 3600);
    t.grow("S1BRUN", 20_000);
    t.fake.blocked = true;
    t.poll();
    t.fake.blocked = false;
    assert_eq!(t.watch_of("S1B").start, good);
    t.poll();
    assert_eq!(mirror(&r), t.read_log(good, t.len()));
    t.unarm("run");
    t.poll();

    // 13. Rotated, and the new log already longer than what was copied: known by its last 4 KB, not its size.
    t.rotate();
    t.grow("pre2", 2000);
    t.poll();
    let p = t.len();
    let r = t.arm("run", "S2", "0", 3600);
    t.grow("S2OLD", 3000);
    t.poll();
    let old = t.read_log(p, t.len());
    t.rotate();
    t.grow("S2NEWHEAD", 6000);
    t.grow("S2NEWTAIL", 3000);
    assert!(t.len() > t.watch_of("S2").copied);
    t.poll();
    let m = mirror(&r);
    let tail = &m[old.len()..];
    assert_eq!(m[..old.len()], old[..]);
    assert!(text(tail).starts_with("beringia-watchdog: ") && text(tail).contains("is a new file"));
    assert_eq!(after_note(tail), t.read_log(0, t.len()));
    t.fake.vm = "104".into();
    t.poll();
    let (ic, s) = incident(&r).expect("S2: an incident");
    assert_eq!(ic, t.read_log(0, t.len()));
    assert!(s.contains(&format!("console_log_part=0-{} of {log}", t.len())), "{s:?}");

    // 14. The watchdog restarts after the VM was reset during a run: the saved offsets and VM make it an incident
    // with the crash's lines.
    t.poll();
    let p = t.len();
    let r = t.arm("run", "S4", "0", 3600);
    t.grow("S4RUN", 20_000);
    t.poll();
    let st = fs::read_to_string(t.state_file("run")).unwrap_or_default();
    let st: Vec<&str> = st.lines().collect();
    assert!(
        st.contains(&"run_id=S4") && st.contains(&format!("start={p}").as_str()) && st.contains(&"vm_id=104"),
        "{st:?}"
    );
    t.grow("S4CRASHTAIL", 3000);
    t.fake.vm = "105".into();
    t.grow("S4NEWVM", 2000);
    t.wd.restart_state();
    t.poll();
    let (ic, _) = incident(&r).expect("S4: an incident");
    assert_eq!(ic, t.read_log(p, t.len()));
    assert!(text(&ic).contains("S4CRASHTAIL line 0000000"));
    assert!(r.join("armed.vm-exited").exists() && t.wd.watched.is_empty() && !t.state_file("run").exists());
    assert!(t.wdlog().contains("run S4 (instance 0): watched again"));

    // 15. The log shrinks while a copy goes: what was copied counts, nothing twice, nothing lost.
    t.poll();
    let p = t.len();
    let r = t.arm("run", "SH", "0", 3600);
    t.grow("SH1", 30_000);
    t.poll();
    let l1 = t.len();
    t.grow("SH2", 30_000);
    t.fake.shrink_to = Some((l1 + 10_000) as u64);
    t.poll();
    assert_eq!(t.watch_of("SH").copied, l1 + 10_000);
    assert_eq!(mirror(&r), t.read_log(p, l1 + 10_000));
    t.grow("SH3", 5000);
    t.poll();
    assert_eq!(mirror(&r), t.read_log(p, t.len()), "the next poll goes on from there");
    let before = mirror(&r).len();
    t.grow("SH4", 30_000);
    t.fake.shrink_to = Some(0);
    t.poll();
    assert_eq!(mirror(&r).len(), before, "shrunk to nothing: nothing copied");
    t.grow("SHNEW", 4000);
    t.poll();
    let m = mirror(&r);
    let tail = &m[before..];
    assert!(text(tail).contains("is a new file"));
    assert_eq!(after_note(tail), t.read_log(0, t.len()));
    t.unarm("run");
    t.poll();

    // 16. A write fails half-way (a full disk): the bytes that reached console.log count, none is copied twice.
    t.poll();
    let p = t.len();
    let r = t.arm("run", "PW", "0", 3600);
    t.grow("PW1", 20_000);
    t.poll();
    let before = mirror(&r).len();
    let copied = t.watch_of("PW").copied;
    t.grow("PW2", 300_000);
    t.fake.fail_after = Some(100_000);
    t.poll();
    assert_eq!(mirror(&r).len(), before + 100_000);
    assert_eq!(t.watch_of("PW").copied, copied + 100_000);
    t.poll();
    assert_eq!(mirror(&r), t.read_log(p, t.len()), "the next poll copies the rest once");
    t.unarm("run");
    t.poll();

    // 17. A hang that goes on printing past the cap: the copy keeps where it began, and its end.
    t.poll();
    let p = t.len();
    let r = t.arm("run", "HS", "0", 3600);
    t.grow("HSRUN", 1_100_000);
    let onset = t.len();
    t.poll();
    t.grow("HSONSET", 2000);
    t.fake.probe_fails = true;
    t.grow("HSSPAM1", 500_000);
    t.poll();
    t.grow("HSSPAM2", 500_000);
    t.poll();
    t.grow("HSSPAM3", 500_000);
    t.poll();
    t.fake.probe_fails = false;
    let end = t.len();
    let (c, s) = incident(&r).expect("HS: an incident");
    let half = CAP / 2;
    let h0 = p.max(onset - CAP / 4);
    assert!((c.len() as i64) < CAP + 1024);
    assert_eq!(part(&c, 0, half), t.read_log(h0, h0 + half));
    assert_eq!(part(&c, c.len() as i64 - half, half), t.read_log(end - half, end));
    assert!(text(&c).contains("HSONSET line 0000000") && text(&c).contains("are left out here"));
    assert!(
        s.contains(&format!(
            "console_log_bytes={h0}-{},{}-{end} of {log}",
            h0 + half,
            end - half
        )),
        "{s:?}"
    );

    // 18. A run past the cap that ends in order: console-tail.log has the end console.log lacks.
    t.poll();
    let r = t.arm("run", "OE", "0", 3600);
    t.grow("OERUN", 1_100_000);
    t.poll();
    let copied = t.watch_of("OE").copied;
    t.grow("OEEND", 3000);
    t.poll();
    t.unarm("run");
    t.poll();
    let end = t.len();
    let tl = fs::read(r.join("console-tail.log")).expect("console-tail.log");
    assert_eq!(tl, t.read_log(copied.max(end - CAP), end));
    assert!(text(&tl).contains("OEEND line 0000000") && !t.state_file("run").exists());

    // 19. The invariant: a run armed on a log that already holds a lot (other runs, their begin markers) gets none
    // of it in any copy, and no copy passes the cap.
    t.poll();
    t.grow("beringia: run 20261126-100000 begins; OLDRUN", 1_500_000);
    t.grow("beringia: run 20261201-100000 begins; OLDRUN", 1_500_000);
    t.poll();
    let p = t.len();
    let r = t.arm("run", "INV", "0", 3600);
    t.grow("INVRUN", 1_300_000);
    t.poll();
    t.grow("INVEND", 3000);
    t.poll();
    t.unarm("run");
    t.poll();
    let m = mirror(&r);
    let tl = fs::read(r.join("console-tail.log")).unwrap();
    assert!(!text(&m).contains("OLDRUN") && (m.len() as i64) <= CAP + 1024);
    assert_eq!(part(&m, 0, CAP), t.read_log(p, p + CAP));
    assert!(!text(&tl).contains("OLDRUN") && (tl.len() as i64) <= CAP && text(&tl).contains("INVEND line 0000000"));
    t.poll();
    t.grow("beringia: run 20261202-100000 begins; OLDRUN", 1_500_000);
    t.poll();
    let p = t.len();
    let r = t.arm("run", "INV2", "0", 3600);
    t.grow("INV2RUN", 300_000);
    t.poll();
    t.grow("INV2PANIC", 100);
    t.fake.vm = "106".into();
    t.poll();
    let (ic, _) = incident(&r).expect("INV2: an incident");
    assert!(!text(&ic).contains("OLDRUN") && (ic.len() as i64) <= CAP);
    assert_eq!(ic, t.read_log(p, t.len()));
    assert!(!text(&mirror(&r)).contains("OLDRUN"));

    let l = t.wdlog();
    assert!(
        !l.lines().any(|x| x.get(21..).is_some_and(|m| m.starts_with("error:"))),
        "no error in the log"
    );
    assert!(
        t.fake.calls.iter().all(|c| c == "-d Fake -e true"),
        "no wsl.exe call but the probes: {:?}",
        t.fake.calls
    );
}

/// The program under test: cargo's, or (copied to a Windows disk by `cargo xtask test-windows`) the one beside this
/// test.
fn daemon() -> PathBuf {
    let built = PathBuf::from(env!("CARGO_BIN_EXE_beringiad"));
    if built.is_file() {
        return built;
    }
    std::env::current_exe().unwrap().parent().unwrap().join("beringiad.exe")
}

#[test]
fn beringiad_starts_polls_once_and_ends() {
    let dir = std::env::temp_dir().join(format!("beringiad-once-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let wd = dir.join("watchdog.log");
    let st = Command::new(daemon())
        .args([
            "--state-dir",
            &dir.display().to_string(),
            "--console-log",
            &dir.join("none.log").display().to_string(),
        ])
        .args(["--log-file", &wd.display().to_string(), "--dry-run", "--once"])
        .status()
        .unwrap();
    assert!(st.success());
    let l = fs::read_to_string(&wd).unwrap();
    assert!(
        l.contains("watchdog v4 (beringiad") && l.contains("started") && !l.contains("error:"),
        "{l}"
    );
    assert!(l.contains("does not exist (yet)"), "{l}");
    fs::remove_dir_all(&dir).unwrap();
}

/// A handle that denies reading the log to others (a scanner, a backup) makes it unreadable for a while: -2, and the
/// last length read stays (the real open, not a stand-in's).
#[cfg(windows)]
#[test]
fn on_windows_a_log_another_holds_from_readers_is_unreadable_for_now() {
    use beringia_winhost::host::RealHost;
    use std::os::windows::fs::OpenOptionsExt;
    let dir = std::env::temp_dir().join(format!("beringia-watchdog-block-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let log = dir.join("wsl-console.log");
    fs::write(&log, "x".repeat(5000)).unwrap();
    let wd = Watchdog::new(
        Options {
            state_dir: dir.clone(),
            console_log: Some(log.clone()),
            distro: "Fake".into(),
            probe_timeout: 1,
            strike_limit: 3,
            heartbeat_minutes: 10,
            probe_command: "true".into(),
            console_cap: CAP,
            dry_run: true,
        },
        dir.join("watchdog.log"),
    );
    let mut host = RealHost::new("wsl.exe".into(), vec![]);
    assert_eq!(wd.console_length(&mut host), 5000);
    let blocker = OpenOptions::new().read(true).share_mode(2).open(&log).unwrap();
    assert_eq!(wd.console_length(&mut host), -2);
    drop(blocker);
    assert_eq!(wd.console_length(&mut host), 5000);
    fs::remove_dir_all(&dir).unwrap();
}

/// Multi-instance watchdog coverage (v0.6.0 / ADR 0019): `arm_files` discovers instances 0..63 dynamically.
#[test]
fn watchdog_discovers_all_64_multi_instance_arm_markers() {
    let dir = std::env::temp_dir().join(format!("beringia-watchdog-multi64-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for name in ["run", "run1", "run7", "run63"] {
        let p = dir.join(name);
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("armed"), format!("run_id=test-{name}\ninstance={name}\n")).unwrap();
    }
    // Non-numeric directories must be ignored
    fs::create_dir_all(dir.join("run-extra")).unwrap();
    fs::write(dir.join("run-extra/armed"), "ignored\n").unwrap();

    let found = beringia_winhost::restart::arm_files(&dir);
    assert_eq!(found.len(), 4);
    assert!(found
        .iter()
        .any(|p| p.ends_with("run/armed") || p.ends_with(r"run\armed")));
    assert!(found
        .iter()
        .any(|p| p.ends_with("run63/armed") || p.ends_with(r"run63\armed")));
    let _ = fs::remove_dir_all(&dir);
}
