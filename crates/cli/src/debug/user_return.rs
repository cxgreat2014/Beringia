// SPDX-License-Identifier: GPL-2.0-only
//! `beringia debug user-return-check CPU SECONDS` (was tests/host/user_return_check.py): a process on one Linux CPU
//! that keeps returning to user mode there.
//!
//! While a hosted CPU's thread is in Linux for a host call, its Linux CPU still holds the foreign kernel's syscall MSRs
//! and TSC_AUX (native/linux/host/arch/x86_64/world.c, "The lazy MSRs"); Linux's must be back before anything returns
//! to user mode on that CPU. This process sleeps, wakes and makes a system call every 2 ms, pinned to CPU, and reads
//! its CPU number the way the vDSO does (sched_getcpu: rdpid, that is TSC_AUX). A wrong number is a TSC_AUX that was
//! not put back. `beringia selftest` starts one per CPU of the self-test (BERINGIA_SELFTEST_USER=1). Exit 1 when a
//! number was wrong or the process never woke.
use std::io::Write;
use std::time::{Duration, Instant};

use beringia_perf::py::{self, Int};

/// `beringia debug user-return-check CPU SECONDS` (arguments after these two are not looked at, as the script's).
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let fail = |err: &mut dyn Write, m: String| {
        let _ = writeln!(err, "user-return-check: {m}");
        1
    };
    let [cpu, seconds, ..] = args else {
        return fail(err, "usage: beringia debug user-return-check CPU SECONDS".into());
    };
    let cpu = match py::parse_int(cpu, false) {
        Int::Ok(c) => c,
        _ => {
            return fail(
                err,
                format!("invalid literal for int() with base 10: {}", py::repr_str(cpu)),
            )
        }
    };
    let Some(seconds) = py::parse_float(seconds) else {
        return fail(
            err,
            format!("could not convert string to float: {}", py::repr_str(seconds)),
        );
    };
    if !(0..libc::CPU_SETSIZE as i128).contains(&cpu) {
        return fail(err, "[Errno 22] Invalid argument".into());
    }
    let cpu = cpu as usize;
    // SAFETY: a zeroed cpu_set_t is an empty set; CPU_SET and sched_setaffinity take it as the C macros do.
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_SET(cpu, &mut set);
        if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
            let e = std::io::Error::last_os_error();
            let text = e.to_string();
            let code = e.raw_os_error().unwrap_or(0);
            let text = text.strip_suffix(&format!(" (os error {code})")).unwrap_or(&text);
            return fail(err, format!("[Errno {code}] {text}"));
        }
    }
    let start = Instant::now();
    let (mut n, mut wrong, mut first) = (0u64, 0u64, None);
    while start.elapsed().as_secs_f64() < seconds {
        std::thread::sleep(Duration::from_millis(2));
        // SAFETY: getppid and sched_getcpu take nothing and cannot fail in a way that matters here.
        let got = unsafe {
            libc::getppid();
            libc::sched_getcpu()
        };
        n += 1;
        if got as i64 != cpu as i64 {
            wrong += 1;
            first.get_or_insert(got);
        }
    }
    let _ = writeln!(
        out,
        "user check: cpu {cpu}: {n} wakeups, {wrong} wrong CPU numbers{}",
        first.map_or(String::new(), |f| format!(" (the first: {f})"))
    );
    i32::from(wrong > 0 || n == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_check_on_this_cpu() {
        // SAFETY: sched_getcpu takes nothing.
        let cpu = unsafe { libc::sched_getcpu() };
        let mut out = Vec::new();
        let args = [cpu.to_string(), "0.05".to_string()];
        assert_eq!(main(&args, &mut out, &mut Vec::new()), 0);
        let out = String::from_utf8(out).unwrap();
        assert!(out.starts_with(&format!("user check: cpu {cpu}: ")), "{out}");
        assert!(out.ends_with(" wakeups, 0 wrong CPU numbers\n"), "{out}");
    }

    #[test]
    fn no_time_is_no_wakeup_and_bad_arguments_stop() {
        let mut out = Vec::new();
        assert_eq!(main(&["0".into(), "0".into()], &mut out, &mut Vec::new()), 1);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "user check: cpu 0: 0 wakeups, 0 wrong CPU numbers\n"
        );
        let mut err = Vec::new();
        assert_eq!(main(&["x".into(), "1".into()], &mut Vec::new(), &mut err), 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "user-return-check: invalid literal for int() with base 10: 'x'\n"
        );
        let mut err = Vec::new();
        assert_eq!(main(&["1".into()], &mut Vec::new(), &mut err), 1);
        assert!(String::from_utf8(err).unwrap().contains("usage"));
        assert_eq!(main(&["99999".into(), "1".into()], &mut Vec::new(), &mut Vec::new()), 1);
    }
}
