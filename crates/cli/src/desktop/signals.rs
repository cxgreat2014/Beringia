// SPDX-License-Identifier: GPL-2.0-only
//! SIGINT, SIGTERM and SIGHUP as a flag: an entry that must end what it started looks at it between its steps (as
//! bash's `trap 'exit 130' INT TERM` ran after the command in the foreground ended). SIGHUP is the end of the session
//! that ran the entry (its terminal closed, its wsl.exe gone): uncaught it killed `beringia start` and the display side
//! with macOS left running, whose WindowServer then aborted for want of a renderer (docs/research/
//! 2026-12-18-windowserver-abort.md).
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

static CAUGHT: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    CAUGHT.store(true, Ordering::SeqCst);
}

/// The hangup: what the entry prints while it ends its run would fail on the terminal that is gone (println! panics
/// on that, and the run would be left as it is), so output that is not a file goes nowhere from here on.
extern "C" fn on_hangup(_: libc::c_int) {
    // SAFETY: open, fstat, dup2 and close are async-signal-safe; the stat buffer is this frame's
    unsafe {
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
        if null >= 0 {
            for fd in [1, 2] {
                let mut st: libc::stat = std::mem::zeroed();
                if libc::fstat(fd, &mut st) != 0 || st.st_mode & libc::S_IFMT != libc::S_IFREG {
                    libc::dup2(null, fd);
                }
            }
            if null > 2 {
                libc::close(null);
            }
        }
    }
    CAUGHT.store(true, Ordering::SeqCst);
}

/// Install the handlers; the flag they set.
pub fn catch() -> Arc<AtomicBool> {
    // SAFETY: a handler that only stores to an atomic
    unsafe {
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = if s == libc::SIGHUP {
                on_hangup as *const () as usize
            } else {
                on_signal as *const () as usize
            };
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(s, &sa, std::ptr::null_mut());
        }
    }
    let flag = Arc::new(AtomicBool::new(false));
    let f = flag.clone();
    std::thread::spawn(move || loop {
        if CAUGHT.load(Ordering::SeqCst) {
            f.store(true, Ordering::SeqCst);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    });
    flag
}

/// Whether one has come.
pub fn caught() -> bool {
    CAUGHT.load(Ordering::SeqCst)
}

/// Back to the default actions.
pub fn ignore_during_cleanup() {
    // SAFETY: SIG_IGN for the three, as `trap '' INT TERM` did in the entry's cleanup
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    /// The body of the test below, in a process of its own: its output is a pipe nobody reads, as a closed terminal's.
    #[test]
    #[ignore = "run by a_hangup_is_caught_and_what_is_printed_after_it_is_dropped"]
    fn hung_up() {
        if std::env::var_os("BERINGIA_TEST_HANGUP").is_none() {
            return;
        }
        // SAFETY: a pipe whose read end is closed, in the place of this process's standard output
        unsafe {
            let mut p = [0i32; 2];
            assert_eq!(libc::pipe(p.as_mut_ptr()), 0);
            libc::dup2(p[1], 1);
            libc::close(p[0]);
            libc::close(p[1]);
            super::catch();
            libc::raise(libc::SIGHUP);
        }
        assert!(super::caught());
        let mut out = std::io::stdout();
        assert!(writeln!(out, "ending the desktop run").is_ok() && out.flush().is_ok());
    }

    /// The session that ran `beringia start` ended (its terminal closed, its wsl.exe gone): start died of the SIGHUP
    /// with macOS left running and no renderer, and WindowServer aborted within a minute (runs 20261218-122843 and
    /// 20261218-123957).
    #[test]
    fn a_hangup_is_caught_and_what_is_printed_after_it_is_dropped() {
        let st = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "desktop::signals::tests::hung_up",
                "--ignored",
                "--test-threads=1",
            ])
            .env("BERINGIA_TEST_HANGUP", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(st.success(), "{st}");
    }
}
