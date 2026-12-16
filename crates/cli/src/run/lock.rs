// SPDX-License-Identifier: GPL-2.0-only
//! The locks a run takes: the instance's run.lock (boot and stop, one at a time), the machine's boot.lock (from the
//! check of the other instances to the insmods), host-settings.lock, and across distributions a directory on the
//! Windows side (`mkdir`, atomic there), whose owner file records the boot of the VM it was taken in.
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// An flock(2) on a file, held until dropped (or [`Flock::release`]).
pub struct Flock {
    file: Option<File>,
}

impl Flock {
    /// Waits up to `secs` for the lock (the shell's `flock -w`); None when it stays taken.
    pub fn take(path: &Path, secs: u64) -> std::io::Result<Option<Flock>> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).write(true).truncate(false).open(path)?;
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            // SAFETY: a valid descriptor of ours.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Some(Flock { file: Some(file) }));
            }
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::EWOULDBLOCK) {
                return Err(e);
            }
            if Instant::now() >= end {
                return Ok(None);
            }
            sleep(Duration::from_millis(100));
        }
    }

    /// Whether nobody holds the lock on `path` now (the shell's `flock -n PATH true`).
    pub fn free(path: &Path) -> bool {
        match File::open(path) {
            Ok(f) => {
                // SAFETY: a valid descriptor of ours.
                let free = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
                unlock(&f);
                free
            }
            Err(_) => true,
        }
    }

    pub fn release(&mut self) {
        if let Some(f) = self.file.take() {
            unlock(&f);
        }
    }
}

impl Drop for Flock {
    fn drop(&mut self) {
        self.release();
    }
}

/// Unlocks now rather than at close: a child forked by another thread holds the descriptor until it execs (O_CLOEXEC),
/// and with it the lock, so closing ours alone may leave the lock held for a moment.
fn unlock(f: &File) {
    // SAFETY: a valid descriptor of ours.
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_UN) };
}

/// How long a run waits for another boot or stop (BERINGIA_LOCK_WAIT, 600 s).
pub fn wait_secs() -> u64 {
    std::env::var("BERINGIA_LOCK_WAIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(600)
}

/// The lock across distributions: a directory on the Windows side, which survives a reset of the VM.
pub struct WinLock {
    dir: Option<PathBuf>,
}

/// What became of taking the Windows-side lock.
pub enum Taken {
    Fresh(WinLock),
    /// a lock recorded under another boot of the VM, when no module can still be loaded: taken over
    Stale(WinLock, String),
    /// another run holds it (what its owner file says)
    Held(String),
}

impl WinLock {
    /// Takes `dir`, writing its owner file (a temporary one renamed, so a reader sees all of it or none).
    pub fn take(dir: &Path, boot_id: &str, owner_lines: &str) -> std::io::Result<Taken> {
        let owner = dir.join("owner");
        let mut took_over = None;
        if fs::create_dir(dir).is_err() {
            let held = fs::read_to_string(&owner).unwrap_or_default();
            // stale only when its owner recorded another boot of the VM: no owner file, or one without a boot_id,
            // may be one another boot is writing right now
            let recorded = held.lines().find_map(|l| l.strip_prefix("boot_id="));
            match recorded {
                Some(id) if id != boot_id => {
                    fs::remove_dir_all(dir)?;
                    fs::create_dir(dir)?;
                    took_over = Some(held.lines().collect::<Vec<_>>().join(" "));
                }
                _ => return Ok(Taken::Held(held.lines().collect::<Vec<_>>().join(" "))),
            }
        }
        let tmp = dir.join("owner.tmp");
        fs::write(&tmp, owner_lines)?;
        fs::rename(&tmp, &owner)?;
        let l = WinLock {
            dir: Some(dir.to_path_buf()),
        };
        Ok(match took_over {
            Some(h) => Taken::Stale(l, h),
            None => Taken::Fresh(l),
        })
    }

    /// Gives it up (removes the directory).
    pub fn release(&mut self) {
        if let Some(d) = self.dir.take() {
            let _ = fs::remove_dir_all(d);
        }
    }

    /// Keeps it past this process: the run holds it until stop.
    pub fn keep(&mut self) {
        self.dir = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_windows_lock_is_taken_over_and_a_live_one_is_not() {
        let d = std::env::temp_dir().join(format!("beringia-winlock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let lock = d.join("run.lock");
        fs::create_dir_all(&d).unwrap();
        let Taken::Fresh(mut l) = WinLock::take(&lock, "B1", "distro=A\nboot_id=B1\n").unwrap() else {
            panic!()
        };
        assert!(matches!(WinLock::take(&lock, "B1", "x").unwrap(), Taken::Held(h) if h == "distro=A boot_id=B1"));
        let Taken::Stale(mut l2, from) = WinLock::take(&lock, "B2", "distro=C\nboot_id=B2\n").unwrap() else {
            panic!()
        };
        assert_eq!(from, "distro=A boot_id=B1");
        assert_eq!(
            fs::read_to_string(lock.join("owner")).unwrap(),
            "distro=C\nboot_id=B2\n"
        );
        l.keep();
        l2.release();
        assert!(!lock.exists());
        fs::create_dir(&lock).unwrap(); // being written: no owner file yet
        assert!(matches!(WinLock::take(&lock, "B3", "x").unwrap(), Taken::Held(_)));
    }

    #[test]
    fn flock_waits_and_gives_up() {
        let p = std::env::temp_dir().join(format!("beringia-flock-{}", std::process::id()));
        let mut a = Flock::take(&p, 0).unwrap().unwrap();
        assert!(!Flock::free(&p));
        assert!(Flock::take(&p, 0).unwrap().is_none());
        a.release();
        assert!(Flock::free(&p));
        assert!(Flock::take(&p, 0).unwrap().is_some());
    }
}
