// SPDX-License-Identifier: GPL-2.0-only
//! What the restart and the watchdog ask of the machine: the clock, wsl.exe, the WSL VM's process, and the file
//! operations a test has to make fail. `RealHost` is the machine; the tests have their own.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::sys;

/// What wsl.exe did: timed out (killed), else its exit status and its output.
#[derive(Clone, Debug, Default)]
pub struct WslOut {
    pub timed_out: bool,
    pub code: i32,
    pub out: String,
}

impl WslOut {
    pub fn ok() -> WslOut {
        WslOut::default()
    }

    /// "timed out" or "exit N", as the logs say it.
    pub fn said(&self) -> String {
        if self.timed_out {
            "timed out".into()
        } else {
            format!("exit {}", self.code)
        }
    }
}

pub trait Host {
    /// Time since a start of the host's choosing: the waits and deadlines.
    fn now(&self) -> Duration;
    fn sleep(&mut self, d: Duration);
    /// The WSL VM's process ids ("4,30"), "" when it is down.
    fn vm_ids(&mut self) -> String;
    /// wsl.exe with these arguments, killed after `timeout`.
    fn wsl(&mut self, args: &[String], timeout: Duration) -> WslOut;

    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    /// Copies a file to a new one written through to the disk; an error when `deadline` passes.
    fn copy_through(&mut self, from: &Path, to: &Path, deadline: Duration) -> Result<(), String> {
        let me: &Self = self;
        copy_through(from, to, &mut || me.now() > deadline)
    }

    /// The SHA-256 of a file as the disk has it, read past the cache; an error when `deadline` passes.
    fn sha256_on_disk(&mut self, path: &Path, deadline: Duration) -> Result<String, String> {
        let me: &Self = self;
        sha256_on_disk(path, &mut || me.now() > deadline)
    }

    /// The processes that hold `path` open ("NAME (pid N)"; the Restart Manager's list on Windows).
    fn holders(&mut self, path: &Path) -> Vec<String> {
        sys::holders(path)
    }

    /// The console log, for reading while WSL appends to it.
    fn open_console(&mut self, path: &Path) -> io::Result<File> {
        sys::open_shared_read(path)
    }

    /// A console copy, created anew or appended to.
    fn open_copy(&mut self, dst: &Path, append: bool) -> io::Result<Box<dyn Write>> {
        let f = OpenOptions::new()
            .write(true)
            .create(true)
            .append(append)
            .truncate(!append)
            .open(dst)?;
        Ok(Box::new(f))
    }
}

/// The SHA-256 of a whole file through the cache, upper-case hex (as the logs have it).
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
    }
    Ok(hex(&sha.finalize()))
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// Copies `from` to the new file `to`, written through and flushed to the disk before it closes, so that a write the
/// disk fails is an error here. `past()` true: the time limit is reached.
pub fn copy_through(from: &Path, to: &Path, past: &mut dyn FnMut() -> bool) -> Result<(), String> {
    let mut input = File::open(from).map_err(|e| format!("{}: {e}", from.display()))?;
    let mut out = sys::create_write_through(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut buf = vec![0u8; 4 << 20];
    loop {
        let n = input.read(&mut buf).map_err(|e| format!("{}: {e}", from.display()))?;
        if n == 0 {
            break;
        }
        if past() {
            return Err(format!("time limit while copying {}", from.display()));
        }
        out.write_all(&buf[..n]).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    out.sync_all().map_err(|e| format!("{}: {e}", to.display()))
}

/// Chunks of a multiple of any sector size, into page-aligned memory (FILE_FLAG_NO_BUFFERING's rules).
const DISK_CHUNK: usize = 4 << 20;

/// The SHA-256 of a file read past the cache (sys::open_unbuffered), upper-case hex.
pub fn sha256_on_disk(path: &Path, past: &mut dyn FnMut() -> bool) -> Result<String, String> {
    let mut f = sys::open_unbuffered(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let layout = std::alloc::Layout::from_size_align(DISK_CHUNK, 4096).expect("layout");
    struct Buf(*mut u8, std::alloc::Layout);
    impl Drop for Buf {
        fn drop(&mut self) {
            unsafe { std::alloc::dealloc(self.0, self.1) }
        }
    }
    let p = unsafe { std::alloc::alloc(layout) };
    if p.is_null() {
        return Err("out of memory".into());
    }
    let buf = Buf(p, layout);
    let chunk = unsafe { std::slice::from_raw_parts_mut(buf.0, DISK_CHUNK) };
    let mut sha = Sha256::new();
    loop {
        if past() {
            return Err(format!("time limit while reading {}", path.display()));
        }
        let n = f.read(chunk).map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        sha.update(&chunk[..n]);
    }
    Ok(hex(&sha.finalize()))
}

/// Runs a program with a hard time limit, no window, WSL_UTF8=1 (wsl.exe then writes UTF-8, not UTF-16).
pub fn run_with_timeout(exe: &Path, args: &[String], timeout: Duration) -> WslOut {
    let mut c = Command::new(exe);
    c.args(args)
        .env("WSL_UTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: beringiad has no console to lend
    }
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => {
            return WslOut {
                timed_out: false,
                code: -1,
                out: format!("{}: {e}", exe.display()),
            }
        }
    };
    let (tx, rx) = mpsc::channel();
    for mut pipe in [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut s = Vec::new();
            let _ = pipe.read_to_end(&mut s);
            let _ = tx.send(s);
        });
    }
    drop(tx);
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => break None,
        }
    };
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return WslOut {
            timed_out: true,
            code: -1,
            out: String::new(),
        };
    };
    let mut out = Vec::new();
    // what a process it started may keep open is not waited for long
    while let Ok(part) = rx.recv_timeout(Duration::from_secs(2)) {
        out.extend(part);
    }
    WslOut {
        timed_out: false,
        code: status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&out).trim().to_string(),
    }
}

/// The machine.
pub struct RealHost {
    start: Instant,
    /// wsl.exe (a test gives a stand-in)
    pub wsl_exe: PathBuf,
    /// The VM's process names, the first that runs counts (vmmemWSL; plain vmmem only on old builds).
    pub vm_names: Vec<String>,
}

impl RealHost {
    pub fn new(wsl_exe: PathBuf, vm_names: Vec<String>) -> RealHost {
        RealHost {
            start: Instant::now(),
            wsl_exe,
            vm_names,
        }
    }
}

impl Host for RealHost {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d)
    }

    fn vm_ids(&mut self) -> String {
        let names: Vec<&str> = self.vm_names.iter().map(String::as_str).collect();
        sys::process_ids(&names)
    }

    fn wsl(&mut self, args: &[String], timeout: Duration) -> WslOut {
        run_with_timeout(&self.wsl_exe, args, timeout)
    }
}

/// Lines appended to a log file, each "yyyy-MM-dd HH:mm:ss  text", and echoed to standard output.
pub struct Logger {
    pub file: PathBuf,
}

#[cfg(windows)]
const NL: &str = "\r\n";
#[cfg(not(windows))]
const NL: &str = "\n";

impl Logger {
    pub fn line(&self, msg: &str) {
        let line = format!("{}  {msg}", crate::time::stamp());
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.file) {
            let _ = write!(f, "{line}{NL}");
        }
        // captured in tests; with no console (beringiad) std drops the bytes (an invalid handle is not an error)
        println!("{line}");
    }

    /// The log's text ("" when there is none).
    pub fn text(&self) -> String {
        std::fs::read(&self.file)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_of(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    #[test]
    fn the_disk_read_hashes_every_length_right() {
        let dir = std::env::temp_dir().join(format!("winhost-sha-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in [0usize, 1, 511, 4095, 4096, 4097, (4 << 20) + 3, (9 << 20) - 1] {
            let b: Vec<u8> = (0..n).map(|i| (i * 7 + n) as u8).collect();
            let p = dir.join(format!("size-{n}.bin"));
            std::fs::write(&p, &b).unwrap();
            assert_eq!(sha256_on_disk(&p, &mut || false).unwrap(), hex_of(&b), "size {n}");
            assert_eq!(sha256_file(&p).unwrap(), hex_of(&b), "size {n}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copy_is_refused_onto_a_file_that_exists_and_stops_at_its_time_limit() {
        let dir = std::env::temp_dir().join(format!("winhost-copy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, vec![5u8; 100_000]).unwrap();
        copy_through(&a, &b, &mut || false).unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), std::fs::read(&a).unwrap());
        assert!(copy_through(&a, &b, &mut || false).is_err());
        std::fs::remove_file(&b).unwrap();
        let e = copy_through(&a, &b, &mut || true).unwrap_err();
        assert!(e.contains("time limit"), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_program_past_its_time_is_killed_and_said_so() {
        #[cfg(unix)]
        {
            let r = run_with_timeout(
                Path::new("sh"),
                &["-c".into(), "echo hi; exit 3".into()],
                Duration::from_secs(5),
            );
            assert!(!r.timed_out);
            assert_eq!((r.code, r.out.as_str(), r.said().as_str()), (3, "hi", "exit 3"));
            let r = run_with_timeout(Path::new("sleep"), &["5".into()], Duration::from_millis(200));
            assert!(r.timed_out);
            assert_eq!(r.said(), "timed out");
        }
        let r = run_with_timeout(Path::new("no-such-program-beringia"), &[], Duration::from_secs(1));
        assert_eq!(r.code, -1);
    }
}
