// SPDX-License-Identifier: GPL-2.0-only
//! The machine as a run's commands see it: files under one root (`/`, or a test's directory, BERINGIA_TEST_SYSROOT)
//! and the system's programs (insmod, rmmod, dmsetup, losetup, sysctl, dmesg, ...), found on PATH, so that a test can
//! put its own in front. Paths in module parameters and messages are the machine's (`/lib/firmware/...`); only the
//! files this program opens itself are under the root.
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Sys {
    root: PathBuf,
    root_user: bool,
}

impl Sys {
    /// The machine: `/`, or BERINGIA_TEST_SYSROOT (tests, which then act as root).
    pub fn from_env() -> Sys {
        match std::env::var_os("BERINGIA_TEST_SYSROOT").filter(|r| !r.is_empty()) {
            Some(r) => Sys::at(r),
            // SAFETY: geteuid has no preconditions.
            None => Sys {
                root: PathBuf::from("/"),
                root_user: unsafe { libc::geteuid() } == 0,
            },
        }
    }

    /// A test's machine: the machine's places under `root`, acting as root.
    pub fn at(root: impl Into<PathBuf>) -> Sys {
        Sys {
            root: root.into(),
            root_user: true,
        }
    }

    /// Whether this runs as root (the run's commands need it).
    pub fn is_root(&self) -> bool {
        self.root_user
    }

    /// Whether this machine is a test sysroot (`BERINGIA_TEST_SYSROOT`).
    pub fn is_test(&self) -> bool {
        self.root != Path::new("/")
    }

    /// A path as this program opens it: the machine's own places (/proc, /sys, /dev, /run, /lib/firmware,
    /// /mnt/wsl) under the root; any other path (the user's: runs, images, the Windows side) as it is.
    pub fn path(&self, p: impl AsRef<Path>) -> PathBuf {
        let p = p.as_ref();
        let machine = ["/proc", "/sys", "/dev", "/run", "/lib/firmware", "/mnt/wsl"]
            .iter()
            .any(|m| p.starts_with(m));
        match p.strip_prefix("/") {
            Ok(rel) if machine && self.root != Path::new("/") => self.root.join(rel),
            _ => p.to_path_buf(),
        }
    }

    pub fn read(&self, p: impl AsRef<Path>) -> io::Result<String> {
        fs::read_to_string(self.path(p))
    }

    /// A one-line file's value (sysfs), trimmed; None when it cannot be read.
    pub fn value(&self, p: impl AsRef<Path>) -> Option<String> {
        self.read(p).ok().map(|s| s.trim().to_string())
    }

    pub fn write(&self, p: impl AsRef<Path>, s: &str) -> io::Result<()> {
        fs::write(self.path(p), s)
    }

    pub fn exists(&self, p: impl AsRef<Path>) -> bool {
        self.path(p).exists()
    }

    /// A private mount namespace for this process from here on (unshare -m --propagation private): what it mounts
    /// does not leak into other namespaces, where WSL's services keep copies that hold the device busy. Nothing for a
    /// test's machine.
    pub fn private_mounts(&self) -> Result<(), String> {
        if self.root != Path::new("/") {
            return Ok(());
        }
        // SAFETY: unshare and mount with constant, NUL-terminated arguments; this process has one thread here.
        unsafe {
            if libc::unshare(libc::CLONE_NEWNS) != 0 {
                return Err(format!("unshare: {}", io::Error::last_os_error()));
            }
            if libc::mount(
                c"none".as_ptr(),
                c"/".as_ptr(),
                std::ptr::null(),
                libc::MS_REC | libc::MS_PRIVATE,
                std::ptr::null(),
            ) != 0
            {
                return Err(format!("mount --make-rprivate /: {}", io::Error::last_os_error()));
            }
        }
        Ok(())
    }

    /// One of the system's programs, as a command to run.
    pub fn tool(&self, name: &str) -> Command {
        Command::new(name)
    }

    /// Runs a program and says whether it succeeded; its output and errors are dropped.
    pub fn quiet<I, S>(&self, name: &str, args: I) -> bool
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.tool(name)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// A program's standard output, trimmed, when it succeeded.
    pub fn text<I, S>(&self, name: &str, args: I) -> Option<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let o = self
            .tool(name)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }
}
