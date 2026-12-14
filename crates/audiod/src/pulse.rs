// SPDX-License-Identifier: GPL-2.0-only
//! PulseAudio through libpulse-simple, loaded when it is first used (dlopen), so that neither the build nor a machine
//! that never uses PulseAudio needs it. Six functions; the two structures as pulse/sample.h and pulse/def.h have them
//! (pa_sample_spec: sample.h:252-260, PA_SAMPLE_FLOAT32LE = 5 at sample.h:134-150; pa_buffer_attr: def.h:390-453;
//! PA_STREAM_PLAYBACK = 1 at def.h:159-160; the functions: simple.h:118-153). No library is the same as no server:
//! an error, and the caller tries again later. The library's name can be given in BERINGIA_LIBPULSE_SIMPLE (where it
//! is not on the loader's path; the tests use it to stand for a machine without it).
use std::ffi::{c_char, c_int, c_void, CStr, CString};

const PA_SAMPLE_FLOAT32LE: c_int = 5;
const PA_STREAM_PLAYBACK: c_int = 1;

#[repr(C)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct BufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

type NewFn = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_int,
    *const c_char,
    *const c_char,
    *const SampleSpec,
    *const c_void,
    *const BufferAttr,
    *mut c_int,
) -> *mut c_void;
type WriteFn = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
type DrainFn = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;
type FreeFn = unsafe extern "C" fn(*mut c_void);
type LatencyFn = unsafe extern "C" fn(*mut c_void, *mut c_int) -> u64;
type StrerrorFn = unsafe extern "C" fn(c_int) -> *const c_char;

struct Lib {
    new: NewFn,
    write: WriteFn,
    drain: DrainFn,
    free: FreeFn,
    latency: LatencyFn,
    strerror: StrerrorFn,
}

fn dlerror() -> String {
    // SAFETY: dlerror returns NULL or a NUL-terminated string valid until the next dl call
    let e = unsafe { libc::dlerror() };
    if e.is_null() {
        "unknown error".into()
    } else {
        // SAFETY: as above
        unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned()
    }
}

fn load() -> Result<&'static Lib, String> {
    static LIB: std::sync::OnceLock<Result<Lib, String>> = std::sync::OnceLock::new();
    LIB.get_or_init(|| {
        let name = std::env::var("BERINGIA_LIBPULSE_SIMPLE").unwrap_or_else(|_| "libpulse-simple.so.0".into());
        let cname = CString::new(name.clone()).map_err(|_| format!("{name}: not a library name"))?;
        // SAFETY: dlopen of a library by name; it stays loaded for the process's life
        let h = unsafe { libc::dlopen(cname.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if h.is_null() {
            return Err(dlerror());
        }
        let sym = |s: &str| -> Result<*mut c_void, String> {
            let c = CString::new(s).unwrap();
            // SAFETY: dlsym on a handle dlopen gave; the library's dependencies (libpulse) are searched too
            let p = unsafe { libc::dlsym(h, c.as_ptr()) };
            if p.is_null() {
                Err(format!("{name}: no {s}"))
            } else {
                Ok(p)
            }
        };
        // SAFETY: each symbol is the function pulse/simple.h and pulse/error.h declare, with the types above
        unsafe {
            Ok(Lib {
                new: std::mem::transmute::<*mut c_void, NewFn>(sym("pa_simple_new")?),
                write: std::mem::transmute::<*mut c_void, WriteFn>(sym("pa_simple_write")?),
                drain: std::mem::transmute::<*mut c_void, DrainFn>(sym("pa_simple_drain")?),
                free: std::mem::transmute::<*mut c_void, FreeFn>(sym("pa_simple_free")?),
                latency: std::mem::transmute::<*mut c_void, LatencyFn>(sym("pa_simple_get_latency")?),
                strerror: std::mem::transmute::<*mut c_void, StrerrorFn>(sym("pa_strerror")?),
            })
        }
    })
    .as_ref()
    .map_err(|e| e.clone())
}

fn text(lib: &Lib, err: c_int) -> String {
    // SAFETY: pa_strerror returns a static string (or NULL)
    let p = unsafe { (lib.strerror)(err) };
    if p.is_null() {
        format!("error {err}")
    } else {
        // SAFETY: as above
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// A playback stream on the default server (PULSE_SERVER, as libpulse finds it).
pub struct Pulse {
    lib: &'static Lib,
    s: *mut c_void,
}

impl Pulse {
    /// A stream asking for `latency_ms` of buffer; Err with PulseAudio's (or the loader's) words.
    pub fn open(rate: u32, channels: u8, tlength: u32) -> Result<Pulse, String> {
        let lib = load()?;
        let spec = SampleSpec {
            format: PA_SAMPLE_FLOAT32LE,
            rate,
            channels,
        };
        let attr = BufferAttr {
            maxlength: u32::MAX,
            tlength,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: u32::MAX,
        };
        let mut err: c_int = 0;
        // SAFETY: pa_simple_new with valid strings and structures that outlive the call
        let s = unsafe {
            (lib.new)(
                std::ptr::null(),
                c"Beringia".as_ptr(),
                PA_STREAM_PLAYBACK,
                std::ptr::null(),
                c"macOS".as_ptr(),
                &spec,
                std::ptr::null(),
                &attr,
                &mut err,
            )
        };
        if s.is_null() {
            return Err(text(lib, err));
        }
        Ok(Pulse { lib, s })
    }

    /// All of `b` (PulseAudio waits for room); Err when the connection broke.
    pub fn write(&mut self, b: &[u8]) -> Result<(), String> {
        let mut err: c_int = 0;
        // SAFETY: a live stream and a valid buffer
        if unsafe { (self.lib.write)(self.s, b.as_ptr().cast(), b.len(), &mut err) } < 0 {
            return Err(text(self.lib, err));
        }
        Ok(())
    }

    /// The stream's latency (its buffer and the sink's), in ms; None if not known.
    pub fn latency_ms(&self) -> Option<u64> {
        let mut err: c_int = 0;
        // SAFETY: a live stream
        let us = unsafe { (self.lib.latency)(self.s, &mut err) };
        (us != u64::MAX).then_some(us / 1000)
    }

    pub fn drain(&mut self) {
        let mut err: c_int = 0;
        // SAFETY: a live stream
        unsafe { (self.lib.drain)(self.s, &mut err) };
    }
}

impl Drop for Pulse {
    fn drop(&mut self) {
        // SAFETY: the stream pa_simple_new gave, freed once
        unsafe { (self.lib.free)(self.s) };
    }
}
