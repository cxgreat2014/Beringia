// SPDX-License-Identifier: GPL-2.0-only
//! One beringia-fsd per test against a scratch folder (moved from tests/fs/fstest.py's Env and setup): ROOT/rw is
//! drive T, ROOT/ro drive R (read-only), ROOT/outside.txt and ROOT/outside/ are what the escape checks try to reach.
//! The daemon is BERINGIA_TEST_FSD when set (the C daemon), else this crate's. ROOT is made under
//! BERINGIA_FS_TEST_ROOT (default: the temporary directory); BERINGIA_FS_TEST_DEVICE=HOST,GUEST serves through
//! native/linux/host/fs.c (tests/fs/kmod) instead of a Unix socket. Sizes: BERINGIA_FS_TEST_BIG_MIB (64),
//! BERINGIA_FS_TEST_FILES (2000), BERINGIA_FS_TEST_RACE_SECS (10).
#![allow(dead_code)]
pub mod client;

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

pub use client::*;

pub fn fsd() -> PathBuf {
    std::env::var_os("BERINGIA_TEST_FSD")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_beringia-fsd")))
}

pub fn knob(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn new_dir(base: &std::path::Path, prefix: &str) -> PathBuf {
    for n in 0.. {
        let p = base.join(format!("{prefix}-{}-{n}", std::process::id()));
        if fs::create_dir(&p).is_ok() {
            return p;
        }
    }
    unreachable!()
}

pub struct Env {
    pub root: PathBuf,
    pub rw: PathBuf,
    pub ro: PathBuf,
    pub daemon: Child,
    sockdir: Option<PathBuf>,
    device: Option<(String, String)>,
}

impl Env {
    pub fn start() -> Env {
        let base = std::env::var_os("BERINGIA_FS_TEST_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let root = new_dir(&base, "fstest");
        let (rw, ro) = (root.join("rw"), root.join("ro"));
        fs::create_dir_all(&rw).unwrap();
        fs::create_dir_all(ro.join("sub")).unwrap();
        fs::write(ro.join("readme.txt"), "read only\n").unwrap();
        fs::write(root.join("outside.txt"), "outside the share\n").unwrap();
        fs::create_dir_all(root.join("outside")).unwrap();
        fs::write(root.join("outside/secret.txt"), "not to be reached\n").unwrap();
        let device = std::env::var("BERINGIA_FS_TEST_DEVICE")
            .ok()
            .and_then(|v| v.split_once(',').map(|(h, g)| (h.to_string(), g.to_string())));
        let log = fs::File::create(root.join("fsd.log")).unwrap();
        let mut cmd = Command::new(fsd());
        cmd.arg("-v")
            .arg("-d")
            .arg(format!("T={}", rw.display()))
            .arg("-d")
            .arg(format!("R={}:ro", ro.display()))
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        let sockdir = if let Some((host, _)) = &device {
            cmd.arg(host);
            None
        } else {
            let d = new_dir(&std::env::temp_dir(), "bfs");
            cmd.arg("-l").arg(d.join("sock"));
            Some(d)
        };
        let daemon = cmd.spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while let Some(d) = &sockdir {
            if d.join("sock").exists() || Instant::now() > end {
                break;
            }
            sleep(Duration::from_millis(50));
        }
        sleep(Duration::from_millis(200));
        Env {
            root,
            rw,
            ro,
            daemon,
            sockdir,
            device,
        }
    }

    pub fn connect(&self) -> Client {
        if let Some((_, guest)) = &self.device {
            // one opener at a time: a guest end just closed is released once its reader's read returns
            for _ in 0..100 {
                match fs::OpenOptions::new().read(true).write(true).open(guest) {
                    Ok(f) => return Client::device(f),
                    Err(e) if e.raw_os_error() == Some(libc::EBUSY) => sleep(Duration::from_millis(100)),
                    Err(e) => panic!("{guest}: {e}"),
                }
            }
            panic!("{guest}: the guest device stays busy");
        }
        let sock = self.sockdir.as_ref().unwrap().join("sock");
        let s = std::os::unix::net::UnixStream::connect(&sock)
            .unwrap_or_else(|e| panic!("{}: {e} (the daemon: {})", sock.display(), self.log()));
        Client::socket(s)
    }

    /// A client with the protocol started and both drives attached: (client, T's root, R's root).
    pub fn attached(&self) -> (Client, u64, u64) {
        let c = self.connect();
        c.init();
        let (t, r) = (c.attach("T").root, c.attach("R").root);
        (c, t, r)
    }

    pub fn log(&self) -> String {
        fs::read_to_string(self.root.join("fsd.log")).unwrap_or_default()
    }

    pub fn alive(&mut self) -> bool {
        self.daemon.try_wait().unwrap().is_none()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // SAFETY: a signal to our own child
        unsafe { libc::kill(self.daemon.id() as i32, libc::SIGTERM) };
        let end = Instant::now() + Duration::from_secs(5);
        while self.daemon.try_wait().ok().flatten().is_none() && Instant::now() < end {
            sleep(Duration::from_millis(20));
        }
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        if let Some(d) = &self.sockdir {
            let _ = fs::remove_dir_all(d);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A small deterministic generator for the tests' data and choices.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}
