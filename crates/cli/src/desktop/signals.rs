// SPDX-License-Identifier: GPL-2.0-only
//! SIGINT and SIGTERM as a flag: an entry that must end what it started looks at it between its steps (as bash's
//! `trap 'exit 130' INT TERM` ran after the command in the foreground ended).
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

static CAUGHT: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    CAUGHT.store(true, Ordering::SeqCst);
}

/// Install the handlers; the flag they set.
pub fn catch() -> Arc<AtomicBool> {
    // SAFETY: a handler that only stores to an atomic
    unsafe {
        for s in [libc::SIGINT, libc::SIGTERM] {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as *const () as usize;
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
    // SAFETY: SIG_IGN for the two, as `trap '' INT TERM` did in the entry's cleanup
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
    }
}
