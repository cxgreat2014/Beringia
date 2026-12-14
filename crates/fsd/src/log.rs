// SPDX-License-Identifier: GPL-2.0-only
//! The log line: "YYYY-mm-dd HH:MM:SS beringia-fsd: TEXT" on stderr, local time (scripts look for these lines).

pub fn log(text: &str) {
    // SAFETY: time and localtime_r into a structure we own
    let tm = unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    eprintln!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} beringia-fsd: {text}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    );
}

/// strerror's words for a positive errno.
pub fn strerror(e: i32) -> String {
    // SAFETY: strerror returns a NUL-terminated string
    unsafe { std::ffi::CStr::from_ptr(libc::strerror(e)) }
        .to_string_lossy()
        .into_owned()
}

pub fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}
