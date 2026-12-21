// SPDX-License-Identifier: GPL-2.0-or-later
//! Apple unified logging (`os_log_error` / `os_log_info`), environment flags, and `XCM PERF` / NoCopy reporting.
use std::ffi::{c_char, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use crate::mtl_types::CLOCK_MONOTONIC_RAW;
use crate::perf::{
    record_sample, PerfKind, BUF_MODIFIED, BUF_MODIFIED_BYTES, BUF_NEW, BUF_NEW_BYTES, NOCOPY_ALIASED,
    NOCOPY_COMMIT_SYNC_BYTES, NOCOPY_COMMIT_SYNC_COPIES, NOCOPY_FALLBACK_NO_DEALLOC, NOCOPY_FALLBACK_READ_ONLY,
    NOCOPY_FALLBACK_REMAP_ERR, NOCOPY_FALLBACK_UNALIGNED, NOCOPY_LAST_LOG_NS, NOCOPY_MAX_ALIASED_LEN,
    NOCOPY_MAX_NO_DEALLOC_LEN,
};

const OS_LOG_TYPE_INFO: u8 = 0x01;
const OS_LOG_TYPE_ERROR: u8 = 0x10;

// Apple os_log requires format strings to live in `__TEXT,__oslogstring,cstring_literals`.
#[used]
#[link_section = "__TEXT,__oslogstring,cstring_literals"]
static OS_LOG_FMT_PUBLIC_STR: [u8; 11] = *b"%{public}s\0";

extern "C" {
    static __dso_handle: u8;
    static _os_log_default: u8;
    fn os_log_type_enabled(oslog: *const u8, ty: u8) -> bool;
    fn _os_log_impl(dso: *const u8, log: *const u8, ty: u8, format: *const c_char, buf: *const u8, size: u32);
    fn _os_log_error_impl(dso: *const u8, log: *const u8, ty: u8, format: *const c_char, buf: *const u8, size: u32);
    fn clock_gettime_nsec_np(clock_id: u32) -> u64;
}

#[inline]
pub fn now_monotonic_raw_ns() -> u64 {
    unsafe { clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) }
}

fn emit_os_log(level: u8, msg: &str) {
    unsafe {
        if !os_log_type_enabled(&_os_log_default, level) {
            return;
        }
        let Ok(cstr) = CString::new(msg.replace('\0', " ")) else {
            return;
        };
        // Verified via clang-21 -target x86_64-apple-macos26.0:
        // header = 0x08220102 (summary=0x02 non-scalar, count=1, arg0=0x22 public cstr, size=8)
        let mut buf = [0u8; 12];
        buf[0..4].copy_from_slice(&0x0822_0102u32.to_le_bytes());
        buf[4..12].copy_from_slice(&(cstr.as_ptr() as usize as u64).to_le_bytes());
        if level == OS_LOG_TYPE_ERROR {
            _os_log_error_impl(
                &__dso_handle,
                &_os_log_default,
                level,
                OS_LOG_FMT_PUBLIC_STR.as_ptr() as *const c_char,
                buf.as_ptr(),
                buf.len() as u32,
            );
        } else {
            _os_log_impl(
                &__dso_handle,
                &_os_log_default,
                level,
                OS_LOG_FMT_PUBLIC_STR.as_ptr() as *const c_char,
                buf.as_ptr(),
                buf.len() as u32,
            );
        }
    }
}

pub fn os_log_error(msg: &str) {
    emit_os_log(OS_LOG_TYPE_ERROR, msg);
}

pub fn os_log_info(msg: &str) {
    emit_os_log(OS_LOG_TYPE_INFO, msg);
}

pub fn trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("XNU_CPU_METAL_TRACE").is_some())
}

pub fn perf_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if cfg!(feature = "perf-default") {
            true
        } else {
            std::env::var_os("XNU_CPU_METAL_PERF").is_some()
        }
    })
}

pub fn flush_trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if cfg!(feature = "flush-trace-default") {
            true
        } else {
            std::env::var_os("XNU_CPU_METAL_FLUSH_TRACE").is_some()
        }
    })
}

pub fn window_label_trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| unsafe { libc::access(c"/var/tmp/xcm-window-labels".as_ptr(), libc::F_OK) == 0 })
}

pub fn force_nocopy_fallback() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("XNU_CPU_METAL_FORCE_NOCOPY_FALLBACK") {
        Ok(v) => !v.is_empty() && !v.starts_with('0'),
        Err(_) => false,
    })
}

#[inline]
pub fn perf_start() -> u64 {
    if perf_on() {
        now_monotonic_raw_ns()
    } else {
        0
    }
}

#[inline]
pub fn perf_elapsed(start: u64) -> u64 {
    if start != 0 {
        now_monotonic_raw_ns().saturating_sub(start)
    } else {
        0
    }
}

pub fn perf_log_buffers() {
    static LOOKED: AtomicBool = AtomicBool::new(false);
    static mut HASHED: *const libc::c_ulong = std::ptr::null();
    static mut HASHED_SHARED: *const libc::c_ulong = std::ptr::null();
    static mut HASHED_MANAGED: *const libc::c_ulong = std::ptr::null();
    static mut SENT: *const libc::c_ulong = std::ptr::null();
    if !LOOKED.swap(true, Ordering::AcqRel) {
        unsafe {
            HASHED = libc::dlsym(libc::RTLD_DEFAULT, c"xm2v_remote_hashed".as_ptr()) as *const libc::c_ulong;
            HASHED_SHARED =
                libc::dlsym(libc::RTLD_DEFAULT, c"xm2v_remote_hashed_shared".as_ptr()) as *const libc::c_ulong;
            HASHED_MANAGED =
                libc::dlsym(libc::RTLD_DEFAULT, c"xm2v_remote_hashed_managed".as_ptr()) as *const libc::c_ulong;
            SENT = libc::dlsym(libc::RTLD_DEFAULT, c"xm2v_remote_buffer_bytes".as_ptr()) as *const libc::c_ulong;
        }
    }
    let mb = |b: u64| b >> 20;
    let (h, hs, hm, s) = unsafe {
        (
            if !HASHED.is_null() { *HASHED } else { 0 },
            if !HASHED_SHARED.is_null() { *HASHED_SHARED } else { 0 },
            if !HASHED_MANAGED.is_null() { *HASHED_MANAGED } else { 0 },
            if !SENT.is_null() { *SENT } else { 0 },
        )
    };
    os_log_error(&format!(
        "XCM PERF buffers shared={}/{}MB managed={}/{}MB private={}/{}MB did_modify={}/{}MB hashed={}MB(shared={}MB,managed={}MB) sent={}MB",
        BUF_NEW[0].load(Ordering::Relaxed),
        mb(BUF_NEW_BYTES[0].load(Ordering::Relaxed)),
        BUF_NEW[1].load(Ordering::Relaxed),
        mb(BUF_NEW_BYTES[1].load(Ordering::Relaxed)),
        BUF_NEW[2].load(Ordering::Relaxed),
        mb(BUF_NEW_BYTES[2].load(Ordering::Relaxed)),
        BUF_MODIFIED.load(Ordering::Relaxed),
        mb(BUF_MODIFIED_BYTES.load(Ordering::Relaxed)),
        mb(h),
        mb(hs),
        mb(hm),
        mb(s),
    ));
}

pub fn perf_record(kind: PerfKind, ns: u64) {
    if ns == 0 {
        return;
    }
    if let Some(lines) = record_sample(kind, ns, now_monotonic_raw_ns()) {
        for line in lines {
            os_log_error(&line);
        }
        perf_log_buffers();
    }
}

extern "C" fn xcm_perf_hop(kind: libc::c_int, ns: u64) {
    let k = match kind {
        0 => PerfKind::HopSend,
        1 => PerfKind::HopAnswer,
        2 => PerfKind::HopBody,
        3 => PerfKind::HopWake,
        _ => return,
    };
    perf_record(k, ns);
}

pub fn perf_hook_hops() {
    if !perf_on() {
        return;
    }
    unsafe {
        let slot = libc::dlsym(libc::RTLD_DEFAULT, c"xm2v_remote_hop".as_ptr());
        if !slot.is_null() {
            *(slot as *mut Option<extern "C" fn(libc::c_int, u64)>) = Some(xcm_perf_hop);
        }
    }
}

pub fn maybe_log_nocopy_stats() {
    let now = now_monotonic_raw_ns();
    let prev = NOCOPY_LAST_LOG_NS.load(Ordering::Relaxed);
    if prev != 0 && now.saturating_sub(prev) < 15_000_000_000 {
        return;
    }
    if NOCOPY_LAST_LOG_NS
        .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    os_log_info(&format!(
        "XnuCpuMetal: NoCopy stats aliased={}(max={}) noDealloc={}(max={}) ro={} unal={} remapErr={} commitSyncCopies={} commitSyncBytes={}",
        NOCOPY_ALIASED.load(Ordering::Relaxed),
        NOCOPY_MAX_ALIASED_LEN.load(Ordering::Relaxed),
        NOCOPY_FALLBACK_NO_DEALLOC.load(Ordering::Relaxed),
        NOCOPY_MAX_NO_DEALLOC_LEN.load(Ordering::Relaxed),
        NOCOPY_FALLBACK_READ_ONLY.load(Ordering::Relaxed),
        NOCOPY_FALLBACK_UNALIGNED.load(Ordering::Relaxed),
        NOCOPY_FALLBACK_REMAP_ERR.load(Ordering::Relaxed),
        NOCOPY_COMMIT_SYNC_COPIES.load(Ordering::Relaxed),
        NOCOPY_COMMIT_SYNC_BYTES.load(Ordering::Relaxed),
    ));
}

pub fn last_m2v_error() -> String {
    unsafe {
        let p = crate::m2v::xm2v_last_error();
        if p.is_null() {
            "?".to_string()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

pub fn progname() -> String {
    extern "C" {
        fn getprogname() -> *const c_char;
    }
    unsafe {
        let p = getprogname();
        if p.is_null() {
            "?".to_string()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}
