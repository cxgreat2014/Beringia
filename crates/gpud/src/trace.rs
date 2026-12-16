// SPDX-License-Identifier: GPL-2.0-or-later
//! beringia-gpud's debugging aids, in each serving process: the bridge calls server.c makes are this module's gpud_*
//! functions (crates/gpud/c/server_glue.c renames them while it compiles server.c; c/trace.h, made from this file,
//! declares them), which note what they do, time what the frame budgets need, and make the call.
//!
//! - The budgets (crate::metrics): a texture upload (replace_region), a plain readback (get_bytes), a commit and the
//!   wait for a command buffer, each the bridge call's time.
//! - BERINGIA_GPUD_DUMP_LIBS=DIR: each library the guest hands over is written to DIR once, as LENGTH-HASH.metallib.
//! - BERINGIA_GPUD_TRACE=DIR: DIR/ringN-PID.trace, a line for each texture made, written or read back, each pipeline,
//!   render pass (its attachments, load and store actions, clear colours), pipeline set, texture bound, draw, compute
//!   dispatch, blit and commit, with the time in ms since the process began. Objects are numbered in the order they
//!   were made (t12, p3, e40, c7). BERINGIA_GPUD_TRACE_RINGS=0,17 traces those rings alone (default: every ring); at
//!   most BERINGIA_GPUD_TRACE_LINES lines a process (default 3000000).
//! - BERINGIA_GPUD_SNAP=SECONDS[,COUNT] with the trace: from SECONDS after the process began, the textures that each
//!   of the next COUNT command buffers (default 20) renders into, samples or copies are read back once it has completed
//!   and written to DIR/snapN-PID/cC-tT-WxH-fF-ROLE.raw: the texels of level 0, slice 0, rows packed, in the
//!   texture's pixel format F (Metal's number). `beringia debug snap2png` (crate::snap) makes PNGs of them.
//!
//! The files hold the guest's content (Apple's libraries, the desktop's pixels): they stay on this machine.
use crate::m2v::*;
use crate::metrics;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind {
    Tex = 1,
    Fn,
    Rpso,
    Cpso,
    Cb,
    Renc,
    Cenc,
    Benc,
}

#[derive(Default, Clone)]
struct Obj {
    n: u64, // its number in the trace
    // a texture
    w: u64,
    h: u64,
    d: u64,
    fmt: u64,
    ty: u64,
    samples: u64,
    usage: u64,
    opts: u64,
    owner: usize, // an encoder's command buffer, a command buffer's queue
    name: String, // a function's name
}

struct State {
    on: i8, // -1: not decided yet
    out: Option<BufWriter<File>>,
    lines: u64,
    max_lines: u64,
    t0: Instant,
    flushed: f64, // when the trace was last written out: a serving process ends with _exit
    device: usize,
    dir: String,
    ring: i32,
    objs: HashMap<(usize, Kind), Vec<Obj>>, // the newest object at an address is the last
    next_n: [u64; 16],
    snap_at: f64,
    snap_left: i64,
    snap_cbs: u64,
    snap_bytes: u64,
    uses: HashMap<usize, Vec<(usize, char)>>, // what a command buffer uses: 'r' rendered into, 's' sampled, 'b' blitted
}

const SNAP_MAX: u64 = 3 << 30;
const USES_MAX: usize = 256;

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| {
    Mutex::new(State {
        on: -1,
        out: None,
        lines: 0,
        max_lines: 3_000_000,
        t0: Instant::now(),
        flushed: 0.0,
        device: 0,
        dir: String::new(),
        ring: -1,
        objs: HashMap::new(),
        next_n: [0; 16],
        snap_at: -1.0,
        snap_left: 0,
        snap_cbs: 0,
        snap_bytes: 0,
        uses: HashMap::new(),
    })
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime into t
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

fn pid() -> u32 {
    std::process::id()
}

/// printf's %.3g: three significant digits, the exponent form when the exponent is under -4 or at least 3, trailing
/// zeros dropped.
pub fn fmt_g3(v: f64) -> String {
    if v.is_nan() {
        return if v.is_sign_negative() { "-nan" } else { "nan" }.into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf" } else { "inf" }.into();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let e = format!("{v:.2e}"); // d.dde±x, rounded to three digits as %g rounds them
    let (mant, exp) = e.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let strip = |s: String| -> String {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    };
    if !(-4..3).contains(&exp) {
        format!(
            "{}e{}{:02}",
            strip(mant.to_string()),
            if exp < 0 { '-' } else { '+' },
            exp.abs()
        )
    } else {
        strip(format!("{:.*}", (2 - exp) as usize, v))
    }
}

impl State {
    fn ms(&self) -> f64 {
        self.t0.elapsed().as_secs_f64() * 1e3
    }

    fn emit(&mut self, line: std::fmt::Arguments) {
        if self.on != 1 || self.lines >= self.max_lines {
            return;
        }
        let ms = self.ms();
        let Some(out) = self.out.as_mut() else { return };
        self.lines += 1;
        if self.lines == self.max_lines {
            let _ = writeln!(out, "{ms:.1} trace ends: {} lines", self.lines);
            let _ = out.flush();
            return;
        }
        let _ = writeln!(out, "{ms:.1} {line}");
        if ms - self.flushed > 500.0 {
            let _ = out.flush();
            self.flushed = ms;
        }
    }

    fn add(&mut self, p: *const c_void, kind: Kind) -> Option<&mut Obj> {
        if p.is_null() || self.on != 1 {
            return None;
        }
        self.next_n[kind as usize] += 1;
        let v = self.objs.entry((p as usize, kind)).or_default();
        v.push(Obj {
            n: self.next_n[kind as usize],
            ..Default::default()
        });
        v.last_mut()
    }

    fn find(&self, p: *const c_void, kind: Kind) -> Option<&Obj> {
        self.objs.get(&(p as usize, kind)).and_then(|v| v.last())
    }

    fn num(&self, p: *const c_void, kind: Kind) -> u64 {
        self.find(p, kind).map(|o| o.n).unwrap_or(0)
    }

    fn drop_obj(&mut self, p: *const c_void, kind: Kind) {
        if let Some(v) = self.objs.get_mut(&(p as usize, kind)) {
            v.pop();
            if v.is_empty() {
                self.objs.remove(&(p as usize, kind));
            }
        }
    }

    /// An encoder's command buffer.
    fn cb_of(&self, e: *const c_void) -> usize {
        [Kind::Renc, Kind::Cenc, Kind::Benc]
            .iter()
            .find_map(|&k| self.find(e, k))
            .map(|o| o.owner)
            .unwrap_or(0)
    }

    fn note_use(&mut self, cb: usize, t: *const c_void, role: char) {
        if t.is_null() || cb == 0 || self.snap_at < 0.0 || self.snap_left <= 0 || self.ms() < self.snap_at {
            return;
        }
        let u = self.uses.entry(cb).or_default();
        if let Some(x) = u.iter_mut().find(|x| x.0 == t as usize) {
            if role == 'r' {
                x.1 = 'r';
            }
            return;
        }
        if u.len() < USES_MAX {
            u.push((t as usize, role));
        }
    }

    fn begin(&mut self, ring: i32) {
        self.t0 = Instant::now();
        self.ring = ring;
        self.on = 0;
        let Some(dir) = std::env::var("BERINGIA_GPUD_TRACE").ok().filter(|d| !d.is_empty()) else {
            return;
        };
        if let Ok(rings) = std::env::var("BERINGIA_GPUD_TRACE_RINGS") {
            if !rings.is_empty() && !ring_listed(&rings, ring) {
                return;
            }
        }
        if let Ok(l) = std::env::var("BERINGIA_GPUD_TRACE_LINES") {
            self.max_lines = l.trim().parse().unwrap_or(0);
        }
        let path = format!("{dir}/ring{ring}-{}.trace", pid());
        match File::create(&path) {
            Ok(f) => {
                let mut out = BufWriter::with_capacity(1 << 20, f);
                let _ = writeln!(out, "0.0 begin ring {ring} pid {}", pid());
                self.out = Some(out);
                self.dir = dir;
                self.on = 1;
            }
            Err(e) => eprintln!("[{}] trace {path}: {e}", pid()),
        }
    }

    fn snap_decide(&mut self) {
        let Some(s) = std::env::var("BERINGIA_GPUD_SNAP").ok().filter(|s| !s.is_empty()) else {
            return;
        };
        if self.on != 1 {
            return;
        }
        let (at, count) = s.split_once(',').map(|(a, c)| (a, Some(c))).unwrap_or((&s, None));
        self.snap_at = at.trim().parse::<f64>().unwrap_or(0.0) * 1000.0;
        self.snap_left = count.map(|c| c.trim().parse().unwrap_or(0)).unwrap_or(20);
    }

    /// Texture `t` (used by command buffer number `cbn` as `role`) read back through a buffer and written raw.
    fn snap_texture(&mut self, q: *mut Xm2vQueue, cbn: u64, t: usize, role: char) {
        let Some(o) = self.find(t as *const c_void, Kind::Tex).cloned() else {
            return;
        };
        let tb = texel_bytes(o.fmt) as u64;
        if tb == 0 || o.samples > 1 || (o.opts >> 4 & 15) == 3 || o.ty == 5 || o.ty == 6 {
            return; // a format without rows of texels, multisampled, memoryless, a cube
        }
        let (bpr, len) = (o.w * tb, o.w * tb * o.h);
        if len == 0 || len > 256 << 20 || self.snap_bytes + len > SNAP_MAX {
            return;
        }
        let dev = self.device as *mut Xm2vDevice;
        // SAFETY: the bridge's calls on this process's device and queue, each result checked before the next
        let ok = unsafe {
            let b = xm2v_buffer_new(dev, len, 0, std::ptr::null());
            let cb = if b.is_null() {
                std::ptr::null_mut()
            } else {
                xm2v_command_buffer_new(q)
            };
            let e = if cb.is_null() {
                std::ptr::null_mut()
            } else {
                xm2v_blit_encoder_new(cb)
            };
            let ok = !e.is_null()
                && xm2v_blit_encoder_copy_texture_to_buffer(
                    e,
                    t as *mut Xm2vTexture,
                    0,
                    0,
                    0,
                    0,
                    0,
                    o.w,
                    o.h,
                    1,
                    b,
                    0,
                    bpr,
                    len,
                )
                && xm2v_blit_encoder_end(e)
                && xm2v_command_buffer_commit(cb)
                && xm2v_command_buffer_wait_until_completed(cb, 10_000)
                && xm2v_command_buffer_status(cb) == 4;
            if ok {
                let path = format!(
                    "{}/snap{}-{}/c{cbn}-t{}-{}x{}-f{}-{role}.raw",
                    self.dir,
                    self.ring,
                    pid(),
                    o.n,
                    o.w,
                    o.h,
                    o.fmt
                );
                let p = xm2v_buffer_contents(b) as *const u8;
                if !p.is_null() {
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o644)
                        .open(&path)
                    {
                        if f.write_all(std::slice::from_raw_parts(p, len as usize)).is_ok() {
                            self.snap_bytes += len;
                        }
                    }
                }
            }
            let why = if ok { "ok".to_string() } else { last_error() };
            self.emit(format_args!("snap c{cbn} t{} {why}", o.n));
            if !cb.is_null() {
                xm2v_command_buffer_release(cb);
            }
            if !b.is_null() {
                xm2v_buffer_release(b);
            }
            ok
        };
        let _ = ok;
    }
}

/// BERINGIA_GPUD_TRACE_RINGS: a list of decimal numbers, each followed by one separator of any kind (read as
/// strtol(3) reads them, stopping at the first that is not a number): is `ring` one of them.
fn ring_listed(list: &str, ring: i32) -> bool {
    let b = list.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let mut j = i;
        while j < b.len() && (b[j] as char).is_ascii_whitespace() {
            j += 1;
        }
        let neg = j < b.len() && b[j] == b'-';
        if j < b.len() && (b[j] == b'-' || b[j] == b'+') {
            j += 1;
        }
        let digits = j;
        let mut v: i64 = 0;
        while j < b.len() && b[j].is_ascii_digit() {
            v = v.saturating_mul(10).saturating_add((b[j] - b'0') as i64);
            j += 1;
        }
        if j == digits {
            return false; // strtol read nothing at `start`
        }
        let _ = start;
        if (if neg { -v } else { v }) == ring as i64 {
            return true;
        }
        i = if j < b.len() { j + 1 } else { j };
    }
    false
}

fn last_error() -> String {
    // SAFETY: the bridge's last error, a C string or null
    unsafe {
        let p = xm2v_last_error();
        if p.is_null() {
            "?".into()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

/// The bytes of a texel of Metal pixel format `f`, for the formats a snapshot reads (one texel a block); 0 for others.
fn texel_bytes(f: u64) -> u32 {
    match f {
        1 | 10..=14 => 1,
        20 | 22..=25 | 30..=34 | 40..=43 => 2,
        53..=55 | 60 | 62..=65 | 70..=74 | 80 | 81 | 90..=94 | 554 | 555 => 4,
        103..=105 | 110 | 112..=115 | 552 | 553 => 8,
        123..=125 => 16,
        _ => 0,
    }
}

fn failed(ok: bool) -> &'static str {
    if ok {
        ""
    } else {
        " FAILED"
    }
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        "?".into()
    } else {
        // SAFETY: a C string server.c passes
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// Before a serving process serves ring `ring` (-1: a TCP connection): opens its trace where BERINGIA_GPUD_TRACE asks.
pub fn begin(ring: i32) {
    state().begin(ring);
}

/// The trace written out (a serving process ends with _exit).
pub fn flush() {
    if let Some(out) = state().out.as_mut() {
        let _ = out.flush();
    }
}

/// The serving process's device is open (gpud_device_open, crate::hooks): a TCP connection's trace begins here.
pub fn device_opened(d: *mut Xm2vDevice, icd: *const c_char) {
    let mut s = state();
    if s.on < 0 {
        s.begin(-1);
    }
    s.device = d as usize;
    s.snap_decide();
    let icd = if icd.is_null() { "-".into() } else { cstr(icd) };
    s.emit(format_args!(
        "device {} icd {icd}",
        if d.is_null() { "failed" } else { "open" }
    ));
}

/// BERINGIA_GPUD_DUMP_LIBS's name for a library: FNV-1a 64 of its bytes, the same for the same bytes.
pub fn library_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_library_new_with_data(
    dev: *mut Xm2vDevice,
    bytes: *const c_void,
    len: usize,
) -> *mut Xm2vLibrary {
    let data = if bytes.is_null() {
        &[][..]
    } else {
        std::slice::from_raw_parts(bytes as *const u8, len)
    };
    let h = library_hash(data);
    if let Ok(d) = std::env::var("BERINGIA_GPUD_DUMP_LIBS") {
        if !data.is_empty() {
            let path = format!("{d}/{len}-{h:016x}.metallib");
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o644)
                .open(&path)
            {
                let _ = f.write_all(data);
            }
            eprintln!("[{}] library {len}-{h:016x}", pid());
        }
    }
    state().emit(format_args!("library {len}-{h:016x}"));
    xm2v_library_new_with_data(dev, bytes, len)
}

fn named(f: *mut Xm2vFunction, name: *const c_char, how: &str) -> *mut Xm2vFunction {
    let name = cstr(name);
    let mut s = state();
    let n = s.add(f as *const c_void, Kind::Fn).map(|o| {
        o.name = name.chars().take(95).collect();
        o.n
    });
    s.emit(format_args!("fn f{} {how} {name}", n.unwrap_or(0)));
    f
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_library_new_function(lib: *mut Xm2vLibrary, name: *const c_char) -> *mut Xm2vFunction {
    named(xm2v_library_new_function(lib, name), name, "plain")
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_library_new_extern_function(
    lib: *mut Xm2vLibrary,
    name: *const c_char,
) -> *mut Xm2vFunction {
    named(xm2v_library_new_extern_function(lib, name), name, "extern")
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_library_new_function_specialized(
    lib: *mut Xm2vLibrary,
    name: *const c_char,
    c: *const Xm2vConstant,
    n: u32,
) -> *mut Xm2vFunction {
    named(
        xm2v_library_new_function_specialized(lib, name, c, n),
        name,
        "specialized",
    )
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_library_new_function_specialized_zero_rest(
    lib: *mut Xm2vLibrary,
    name: *const c_char,
    c: *const Xm2vConstant,
    n: u32,
) -> *mut Xm2vFunction {
    named(
        xm2v_library_new_function_specialized_zero_rest(lib, name, c, n),
        name,
        "specialized",
    )
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_library_new_function_with_descriptor(
    lib: *mut Xm2vLibrary,
    name: *const c_char,
    special: *const c_char,
    c: *const Xm2vConstant,
    n: u32,
    options: u64,
) -> *mut Xm2vFunction {
    named(
        xm2v_library_new_function_with_descriptor(lib, name, special, c, n, options),
        name,
        "descriptor",
    )
}

fn fname(s: &State, f: *const c_void) -> String {
    s.find(f, Kind::Fn)
        .map(|o| o.name.clone())
        .unwrap_or_else(|| "-".into())
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_render_pipeline_new(
    dev: *mut Xm2vDevice,
    d: *const Xm2vRenderPipelineDesc,
) -> *mut Xm2vRenderPipeline {
    let p = xm2v_render_pipeline_new(dev, d);
    let mut s = state();
    let n = s.add(p as *const c_void, Kind::Rpso).map(|o| o.n).unwrap_or(0);
    if let Some(d) = d.as_ref() {
        let mut cols = String::new();
        for (i, a) in d
            .color_attachments
            .iter()
            .enumerate()
            .take(d.color_attachment_count.min(8) as usize)
        {
            if cols.len() >= 512 - 64 {
                break;
            }
            if a.pixel_format == 0 {
                continue;
            }
            let _ = write!(cols, " c{i}=f{}", a.pixel_format);
            if a.blending_enabled {
                let _ = write!(
                    cols,
                    ",blend({},{},{}/{},{},{})",
                    a.src_rgb_blend,
                    a.dst_rgb_blend,
                    a.rgb_blend_op,
                    a.src_alpha_blend,
                    a.dst_alpha_blend,
                    a.alpha_blend_op
                );
            }
            if a.write_mask != 15 {
                let _ = write!(cols, ",mask{}", a.write_mask);
            }
        }
        cols.truncate(511);
        let (vs, fs) = (
            fname(&s, d.vertex_function as *const c_void),
            fname(&s, d.fragment_function as *const c_void),
        );
        s.emit(format_args!(
            "rpso p{n} {} vs={vs} fs={fs}{cols} depth=f{} stencil=f{} samples={}",
            if p.is_null() { "FAILED" } else { "ok" },
            d.depth_attachment_pixel_format,
            d.stencil_attachment_pixel_format,
            d.sample_count
        ));
    }
    p
}

fn cpso(p: *mut Xm2vComputePipeline, f: *mut Xm2vFunction) -> *mut Xm2vComputePipeline {
    let mut s = state();
    let n = s.add(p as *const c_void, Kind::Cpso).map(|o| o.n).unwrap_or(0);
    let name = fname(&s, f as *const c_void);
    s.emit(format_args!(
        "cpso q{n} {} fn={name}",
        if p.is_null() { "FAILED" } else { "ok" }
    ));
    p
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_compute_pipeline_new(
    dev: *mut Xm2vDevice,
    f: *mut Xm2vFunction,
) -> *mut Xm2vComputePipeline {
    cpso(xm2v_compute_pipeline_new(dev, f), f)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_compute_pipeline_new_with_linked(
    dev: *mut Xm2vDevice,
    f: *mut Xm2vFunction,
    l: *const *mut Xm2vFunction,
    nl: u32,
    pr: *const *mut Xm2vFunction,
    np: u32,
) -> *mut Xm2vComputePipeline {
    cpso(xm2v_compute_pipeline_new_with_linked(dev, f, l, nl, pr, np), f)
}

fn tex_made(t: *mut Xm2vTexture, d: Option<&Xm2vTextureDesc>, how: &str) -> *mut Xm2vTexture {
    let mut s = state();
    let n = match (s.add(t as *const c_void, Kind::Tex), d) {
        (Some(o), Some(d)) => {
            (o.w, o.h, o.d, o.fmt, o.ty, o.samples, o.usage, o.opts) = (
                d.width,
                d.height,
                d.depth,
                d.pixel_format,
                d.texture_type,
                d.sample_count,
                d.usage,
                d.resource_options,
            );
            o.n
        }
        (Some(o), None) => o.n,
        _ => 0,
    };
    if let Some(d) = d {
        s.emit(format_args!(
            "tex t{n} {how} {}x{}x{} f{} type{} mips{} samples{} usage{} opts{}{}",
            d.width,
            d.height,
            d.depth,
            d.pixel_format,
            d.texture_type,
            d.mipmap_level_count,
            d.sample_count,
            d.usage,
            d.resource_options,
            if t.is_null() { " FAILED" } else { "" }
        ));
    }
    t
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_texture_new(dev: *mut Xm2vDevice, d: *const Xm2vTextureDesc) -> *mut Xm2vTexture {
    tex_made(xm2v_texture_new(dev, d), d.as_ref(), "new")
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_buffer_new_texture(
    b: *mut Xm2vBuffer,
    d: *const Xm2vTextureDesc,
    off: u64,
    bpr: u64,
) -> *mut Xm2vTexture {
    tex_made(xm2v_buffer_new_texture(b, d, off, bpr), d.as_ref(), "buffer")
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_buffer_new_linear_texture(
    b: *mut Xm2vBuffer,
    d: *const Xm2vTextureDesc,
    off: u64,
    bpr: u64,
    bpi: u64,
) -> *mut Xm2vTexture {
    tex_made(
        xm2v_buffer_new_linear_texture(b, d, off, bpr, bpi),
        d.as_ref(),
        "linear",
    )
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_texture_new_view(
    tex: *mut Xm2vTexture,
    pf: u64,
    ty: u64,
    l0: u64,
    ln: u64,
    s0: u64,
    sn: u64,
) -> *mut Xm2vTexture {
    let v = xm2v_texture_new_view(tex, pf, ty, l0, ln, s0, sn);
    let d = {
        let mut s = state();
        let of = s.find(tex as *const c_void, Kind::Tex).cloned();
        let parent = of.as_ref().map(|o| o.n).unwrap_or(0);
        s.emit(format_args!("view of t{parent} levels {l0}+{ln} slices {s0}+{sn}"));
        let o = of.unwrap_or(Obj {
            d: 1,
            samples: 1,
            ..Default::default()
        });
        Xm2vTextureDesc {
            texture_type: ty,
            pixel_format: pf,
            width: o.w,
            height: o.h,
            depth: o.d,
            mipmap_level_count: ln,
            sample_count: o.samples,
            array_length: sn,
            resource_options: o.opts,
            usage: o.usage,
        }
    };
    tex_made(v, Some(&d), "view")
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_texture_release(t: *mut Xm2vTexture) {
    {
        let mut s = state();
        let n = s.num(t as *const c_void, Kind::Tex);
        s.emit(format_args!("rel t{n}"));
        s.drop_obj(t as *const c_void, Kind::Tex);
    }
    xm2v_texture_release(t);
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn gpud_texture_replace_region(
    t: *const Xm2vTexture,
    x: u64,
    y: u64,
    z: u64,
    w: u64,
    h: u64,
    d: u64,
    mip: u64,
    slice: u64,
    bytes: *const c_void,
    bpr: u64,
    bpi: u64,
) -> bool {
    let t0 = now_ns();
    let ok = xm2v_texture_replace_region(t, x, y, z, w, h, d, mip, slice, bytes, bpr, bpi);
    metrics::UPLOAD.record(now_ns() - t0);
    let mut s = state();
    let n = s.num(t as *const c_void, Kind::Tex);
    s.emit(format_args!(
        "replace t{n} {x},{y} {w}x{h} mip{mip} slice{slice}{}",
        failed(ok)
    ));
    ok
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn gpud_texture_get_bytes(
    t: *const Xm2vTexture,
    out: *mut c_void,
    bpr: u64,
    bpi: u64,
    x: u64,
    y: u64,
    z: u64,
    w: u64,
    h: u64,
    d: u64,
    mip: u64,
    slice: u64,
) -> bool {
    let t0 = now_ns();
    let ok = xm2v_texture_get_bytes(t, out, bpr, bpi, x, y, z, w, h, d, mip, slice);
    metrics::READBACK.record(now_ns() - t0);
    let mut s = state();
    let n = s.num(t as *const c_void, Kind::Tex);
    s.emit(format_args!("getbytes t{n} {x},{y} {w}x{h}{}", failed(ok)));
    ok
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_command_buffer_new(q: *mut Xm2vQueue) -> *mut Xm2vCommandBuffer {
    let cb = xm2v_command_buffer_new(q);
    if let Some(o) = state().add(cb as *const c_void, Kind::Cb) {
        o.owner = q as usize;
    }
    cb
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_command_buffer_release(cb: *mut Xm2vCommandBuffer) {
    {
        let mut s = state();
        s.drop_obj(cb as *const c_void, Kind::Cb);
        s.uses.remove(&(cb as usize));
    }
    xm2v_command_buffer_release(cb);
}

/// server.c's wait for a command buffer that is not done yet: the bridge call, timed for the wait_completed budget.
/// No trace line: the commit has one.
///
/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_command_buffer_wait_until_completed(cb: *mut Xm2vCommandBuffer, timeout_ms: u64) -> bool {
    let t0 = now_ns();
    let ok = xm2v_command_buffer_wait_until_completed(cb, timeout_ms);
    metrics::WAIT_COMPLETED.record(now_ns() - t0);
    ok
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_command_buffer_commit(cb: *mut Xm2vCommandBuffer) -> bool {
    let t0 = now_ns();
    let ok = xm2v_command_buffer_commit(cb);
    metrics::COMMIT.record(now_ns() - t0);
    let mut s = state();
    let o = s.find(cb as *const c_void, Kind::Cb).cloned();
    let n = o.as_ref().map(|o| o.n).unwrap_or(0);
    let used = s.uses.get(&(cb as usize)).cloned();
    s.emit(format_args!("commit c{n}{}", failed(ok)));
    if let (Some(u), true, Some(o)) = (&used, ok, &o) {
        if s.snap_left > 0 {
            s.snap_left -= 1;
            s.snap_cbs += 1;
            if s.snap_cbs == 1 {
                let _ = std::fs::create_dir(format!("{}/snap{}-{}", s.dir, s.ring, pid()));
            }
            s.emit(format_args!("snapshot c{n}: {} textures", u.len()));
            if xm2v_command_buffer_wait_until_completed(cb, 10_000) {
                for &(t, role) in u {
                    s.snap_texture(o.owner as *mut Xm2vQueue, n, t, role);
                }
            }
            if let Some(out) = s.out.as_mut() {
                let _ = out.flush();
            }
        }
    }
    if used.is_some() {
        s.uses.remove(&(cb as usize));
    }
    ok
}

fn enc_made(s: &mut State, e: *const c_void, kind: Kind, cb: *const c_void) {
    if let Some(o) = s.add(e, kind) {
        o.owner = cb as usize;
    }
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_render_encoder_new(
    cb: *mut Xm2vCommandBuffer,
    d: *const Xm2vRenderPassDesc,
) -> *mut Xm2vRenderEncoder {
    let e = xm2v_render_encoder_new(cb, d);
    let mut s = state();
    enc_made(&mut s, e as *const c_void, Kind::Renc, cb as *const c_void);
    let mut at = String::new();
    if let Some(d) = d.as_ref() {
        for (i, a) in d
            .color_attachments
            .iter()
            .enumerate()
            .take(d.color_attachment_count.min(8) as usize)
        {
            if at.len() >= 1024 - 128 {
                break;
            }
            if a.texture.is_null() {
                continue;
            }
            let tn = s.num(a.texture as *const c_void, Kind::Tex);
            let _ = write!(at, " c{i}=t{tn}(l{},s{}", a.load_action, a.store_action);
            if a.load_action == 2 {
                let _ = write!(
                    at,
                    ",{}/{}/{}/{}",
                    fmt_g3(a.clear_r),
                    fmt_g3(a.clear_g),
                    fmt_g3(a.clear_b),
                    fmt_g3(a.clear_a)
                );
            }
            at.push(')');
            s.note_use(cb as usize, a.texture as *const c_void, 'r');
        }
        if !d.depth_texture.is_null() {
            let tn = s.num(d.depth_texture as *const c_void, Kind::Tex);
            let _ = write!(at, " depth=t{tn}(l{},s{})", d.depth_load_action, d.depth_store_action);
        }
        if !d.stencil_texture.is_null() {
            let tn = s.num(d.stencil_texture as *const c_void, Kind::Tex);
            let _ = write!(
                at,
                " stencil=t{tn}(l{},s{})",
                d.stencil_load_action, d.stencil_store_action
            );
        }
        at.truncate(1023);
    }
    let (cn, en) = (
        s.num(cb as *const c_void, Kind::Cb),
        s.num(e as *const c_void, Kind::Renc),
    );
    s.emit(format_args!(
        "pass c{cn} e{en}{at}{}",
        if e.is_null() { " FAILED" } else { "" }
    ));
    e
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_render_encoder_set_pipeline(
    e: *mut Xm2vRenderEncoder,
    p: *mut Xm2vRenderPipeline,
) -> bool {
    {
        let mut s = state();
        let (en, pn) = (
            s.num(e as *const c_void, Kind::Renc),
            s.num(p as *const c_void, Kind::Rpso),
        );
        s.emit(format_args!("pipe e{en} p{pn}"));
    }
    xm2v_render_encoder_set_pipeline(e, p)
}

fn bound(e: *const c_void, ekind: Kind, what: &str, t: *const c_void, i: u32, ok: bool) -> bool {
    let mut s = state();
    let (en, tn) = (s.num(e, ekind), s.num(t, Kind::Tex));
    s.emit(format_args!("{what} e{en} {i} t{tn}{}", failed(ok)));
    let cb = s.cb_of(e);
    s.note_use(cb, t, 's');
    ok
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_render_encoder_set_vertex_texture(
    e: *mut Xm2vRenderEncoder,
    t: *mut Xm2vTexture,
    i: u32,
) -> bool {
    bound(
        e as *const c_void,
        Kind::Renc,
        "vtex",
        t as *const c_void,
        i,
        xm2v_render_encoder_set_vertex_texture(e, t, i),
    )
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_render_encoder_set_fragment_texture(
    e: *mut Xm2vRenderEncoder,
    t: *mut Xm2vTexture,
    i: u32,
) -> bool {
    bound(
        e as *const c_void,
        Kind::Renc,
        "ftex",
        t as *const c_void,
        i,
        xm2v_render_encoder_set_fragment_texture(e, t, i),
    )
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_render_encoder_use_texture(
    e: *mut Xm2vRenderEncoder,
    t: *mut Xm2vTexture,
    usage: u64,
    stages: u64,
) -> bool {
    let what = if usage & 2 != 0 { "usew" } else { "use" };
    bound(
        e as *const c_void,
        Kind::Renc,
        what,
        t as *const c_void,
        stages as u32,
        xm2v_render_encoder_use_texture(e, t, usage, stages),
    )
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_render_encoder_set_scissor(
    e: *mut Xm2vRenderEncoder,
    x: u64,
    y: u64,
    w: u64,
    h: u64,
) -> bool {
    {
        let mut s = state();
        let en = s.num(e as *const c_void, Kind::Renc);
        s.emit(format_args!("scissor e{en} {x},{y} {w}x{h}"));
    }
    xm2v_render_encoder_set_scissor(e, x, y, w, h)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_render_encoder_set_viewport(
    e: *mut Xm2vRenderEncoder,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    zn: f64,
    zf: f64,
) -> bool {
    {
        let mut s = state();
        let en = s.num(e as *const c_void, Kind::Renc);
        s.emit(format_args!("viewport e{en} {x:.0},{y:.0} {w:.0}x{h:.0}"));
    }
    xm2v_render_encoder_set_viewport(e, x, y, w, h, zn, zf)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_render_encoder_draw_primitives(
    e: *mut Xm2vRenderEncoder,
    prim: u64,
    start: u64,
    count: u64,
    inst: u64,
    base: u64,
) -> bool {
    let ok = xm2v_render_encoder_draw_primitives(e, prim, start, count, inst, base);
    let mut s = state();
    let en = s.num(e as *const c_void, Kind::Renc);
    s.emit(format_args!("draw e{en} prim{prim} n{count} i{inst}{}", failed(ok)));
    ok
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn gpud_render_encoder_draw_indexed_primitives(
    e: *mut Xm2vRenderEncoder,
    prim: u64,
    count: u64,
    ty: u64,
    ib: *mut Xm2vBuffer,
    off: u64,
    inst: u64,
    bv: i64,
    bi: u64,
) -> bool {
    let ok = xm2v_render_encoder_draw_indexed_primitives(e, prim, count, ty, ib, off, inst, bv, bi);
    let mut s = state();
    let en = s.num(e as *const c_void, Kind::Renc);
    s.emit(format_args!("drawi e{en} prim{prim} n{count} i{inst}{}", failed(ok)));
    ok
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_render_encoder_end(e: *mut Xm2vRenderEncoder) -> bool {
    let ok = xm2v_render_encoder_end(e);
    let mut s = state();
    let en = s.num(e as *const c_void, Kind::Renc);
    s.emit(format_args!("end e{en}{}", failed(ok)));
    s.drop_obj(e as *const c_void, Kind::Renc);
    ok
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_compute_encoder_new(cb: *mut Xm2vCommandBuffer) -> *mut Xm2vComputeEncoder {
    let e = xm2v_compute_encoder_new(cb);
    let mut s = state();
    enc_made(&mut s, e as *const c_void, Kind::Cenc, cb as *const c_void);
    let (cn, kn) = (
        s.num(cb as *const c_void, Kind::Cb),
        s.num(e as *const c_void, Kind::Cenc),
    );
    s.emit(format_args!("compute c{cn} k{kn}"));
    e
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_compute_encoder_set_pipeline(
    e: *mut Xm2vComputeEncoder,
    p: *mut Xm2vComputePipeline,
) -> bool {
    {
        let mut s = state();
        let (kn, qn) = (
            s.num(e as *const c_void, Kind::Cenc),
            s.num(p as *const c_void, Kind::Cpso),
        );
        s.emit(format_args!("kpipe k{kn} q{qn}"));
    }
    xm2v_compute_encoder_set_pipeline(e, p)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_compute_encoder_set_texture(
    e: *mut Xm2vComputeEncoder,
    t: *mut Xm2vTexture,
    i: u32,
) -> bool {
    bound(
        e as *const c_void,
        Kind::Cenc,
        "ktex",
        t as *const c_void,
        i,
        xm2v_compute_encoder_set_texture(e, t, i),
    )
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_compute_encoder_use_texture(
    e: *mut Xm2vComputeEncoder,
    t: *mut Xm2vTexture,
    usage: u64,
) -> bool {
    let what = if usage & 2 != 0 { "kusew" } else { "kuse" };
    bound(
        e as *const c_void,
        Kind::Cenc,
        what,
        t as *const c_void,
        0,
        xm2v_compute_encoder_use_texture(e, t, usage),
    )
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_compute_encoder_dispatch_threadgroups(
    e: *mut Xm2vComputeEncoder,
    gx: u64,
    gy: u64,
    gz: u64,
    tx: u64,
    ty: u64,
    tz: u64,
) -> bool {
    {
        let mut s = state();
        let kn = s.num(e as *const c_void, Kind::Cenc);
        s.emit(format_args!("dispatch k{kn} groups {gx}x{gy}x{gz} of {tx}x{ty}x{tz}"));
    }
    xm2v_compute_encoder_dispatch_threadgroups(e, gx, gy, gz, tx, ty, tz)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_compute_encoder_dispatch_threads(
    e: *mut Xm2vComputeEncoder,
    gx: u64,
    gy: u64,
    gz: u64,
    tx: u64,
    ty: u64,
    tz: u64,
) -> bool {
    {
        let mut s = state();
        let kn = s.num(e as *const c_void, Kind::Cenc);
        s.emit(format_args!("dispatch k{kn} threads {gx}x{gy}x{gz} of {tx}x{ty}x{tz}"));
    }
    xm2v_compute_encoder_dispatch_threads(e, gx, gy, gz, tx, ty, tz)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_compute_encoder_end(e: *mut Xm2vComputeEncoder) -> bool {
    {
        let mut s = state();
        let kn = s.num(e as *const c_void, Kind::Cenc);
        s.emit(format_args!("kend k{kn}"));
        s.drop_obj(e as *const c_void, Kind::Cenc);
    }
    xm2v_compute_encoder_end(e)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_blit_encoder_new(cb: *mut Xm2vCommandBuffer) -> *mut Xm2vBlitEncoder {
    let e = xm2v_blit_encoder_new(cb);
    let mut s = state();
    enc_made(&mut s, e as *const c_void, Kind::Benc, cb as *const c_void);
    let (cn, bn) = (
        s.num(cb as *const c_void, Kind::Cb),
        s.num(e as *const c_void, Kind::Benc),
    );
    s.emit(format_args!("blit c{cn} b{bn}"));
    e
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn gpud_blit_encoder_copy_buffer_to_texture(
    e: *mut Xm2vBlitEncoder,
    src: *mut Xm2vBuffer,
    so: u64,
    bpr: u64,
    bpi: u64,
    w: u64,
    h: u64,
    d: u64,
    dst: *mut Xm2vTexture,
    ds: u64,
    dl: u64,
    dx: u64,
    dy: u64,
    dz: u64,
) -> bool {
    {
        let mut s = state();
        let (bn, tn) = (
            s.num(e as *const c_void, Kind::Benc),
            s.num(dst as *const c_void, Kind::Tex),
        );
        s.emit(format_args!("b2t b{bn} -> t{tn} {dx},{dy} {w}x{h} level{dl}"));
        let cb = s.cb_of(e as *const c_void);
        s.note_use(cb, dst as *const c_void, 'b');
    }
    xm2v_blit_encoder_copy_buffer_to_texture(e, src, so, bpr, bpi, w, h, d, dst, ds, dl, dx, dy, dz)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn gpud_blit_encoder_copy_texture_to_buffer(
    e: *mut Xm2vBlitEncoder,
    src: *mut Xm2vTexture,
    ss: u64,
    sl: u64,
    sx: u64,
    sy: u64,
    sz: u64,
    w: u64,
    h: u64,
    d: u64,
    dst: *mut Xm2vBuffer,
    doff: u64,
    bpr: u64,
    bpi: u64,
) -> bool {
    {
        let mut s = state();
        let (bn, tn) = (
            s.num(e as *const c_void, Kind::Benc),
            s.num(src as *const c_void, Kind::Tex),
        );
        s.emit(format_args!("t2b b{bn} t{tn} {sx},{sy} {w}x{h} level{sl}"));
        let cb = s.cb_of(e as *const c_void);
        s.note_use(cb, src as *const c_void, 'b');
    }
    xm2v_blit_encoder_copy_texture_to_buffer(e, src, ss, sl, sx, sy, sz, w, h, d, dst, doff, bpr, bpi)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn gpud_blit_encoder_copy_texture_to_texture(
    e: *mut Xm2vBlitEncoder,
    src: *mut Xm2vTexture,
    ss: u64,
    sl: u64,
    sx: u64,
    sy: u64,
    sz: u64,
    w: u64,
    h: u64,
    d: u64,
    dst: *mut Xm2vTexture,
    ds: u64,
    dl: u64,
    dx: u64,
    dy: u64,
    dz: u64,
) -> bool {
    {
        let mut s = state();
        let (bn, sn, dn) = (
            s.num(e as *const c_void, Kind::Benc),
            s.num(src as *const c_void, Kind::Tex),
            s.num(dst as *const c_void, Kind::Tex),
        );
        s.emit(format_args!("t2t b{bn} t{sn} {sx},{sy} -> t{dn} {dx},{dy} {w}x{h}"));
        let cb = s.cb_of(e as *const c_void);
        s.note_use(cb, src as *const c_void, 'b');
        s.note_use(cb, dst as *const c_void, 'b');
    }
    xm2v_blit_encoder_copy_texture_to_texture(e, src, ss, sl, sx, sy, sz, w, h, d, dst, ds, dl, dx, dy, dz)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_blit_encoder_generate_mipmaps(e: *mut Xm2vBlitEncoder, t: *mut Xm2vTexture) -> bool {
    {
        let mut s = state();
        let (bn, tn) = (
            s.num(e as *const c_void, Kind::Benc),
            s.num(t as *const c_void, Kind::Tex),
        );
        s.emit(format_args!("mipmaps b{bn} t{tn}"));
    }
    xm2v_blit_encoder_generate_mipmaps(e, t)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_blit_encoder_end(e: *mut Xm2vBlitEncoder) -> bool {
    {
        let mut s = state();
        let bn = s.num(e as *const c_void, Kind::Benc);
        s.emit(format_args!("bend b{bn}"));
        s.drop_obj(e as *const c_void, Kind::Benc);
    }
    xm2v_blit_encoder_end(e)
}

/// # Safety
/// The arguments are server.c's, for the bridge call of the same name (xnu_m2v.h).
#[no_mangle]
pub unsafe extern "C" fn gpud_argument_encoder_set_texture(
    enc: *const Xm2vArgumentEncoder,
    t: *mut Xm2vTexture,
    i: u32,
) -> bool {
    {
        let mut s = state();
        let tn = s.num(t as *const c_void, Kind::Tex);
        s.emit(format_args!("argtex {i} t{tn}"));
    }
    xm2v_argument_encoder_set_texture(enc, t, i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_g3_is_printfs() {
        // printf("%.3g") of each, glibc
        let cases = [
            (0.0, "0"),
            (1.0, "1"),
            (0.5, "0.5"),
            (0.25, "0.25"),
            (0.123456, "0.123"),
            (-0.25, "-0.25"),
            (100.0, "100"),
            (999.5, "1e+03"),
            (1234.5, "1.23e+03"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (0.2, "0.2"),
            (0.7333, "0.733"),
        ];
        for (v, want) in cases {
            assert_eq!(fmt_g3(v), want, "%.3g of {v}");
        }
    }

    #[test]
    fn a_ring_list_is_read_as_strtol_reads_it() {
        assert!(ring_listed("0,17", 17) && ring_listed("0,17", 0) && !ring_listed("0,17", 1));
        assert!(ring_listed("3 5", 5), "any one separator");
        assert!(
            !ring_listed("3,x,5", 5),
            "reading stops at the first that is not a number"
        );
        assert!(ring_listed("-1", -1));
    }

    #[test]
    fn texel_bytes_follow_metals_formats() {
        assert_eq!(
            (
                texel_bytes(10),
                texel_bytes(70),
                texel_bytes(80),
                texel_bytes(115),
                texel_bytes(125)
            ),
            (1, 4, 4, 8, 16)
        );
        assert_eq!(texel_bytes(500), 0, "a compressed format has no rows of texels");
    }

    #[test]
    fn a_library_is_named_by_its_bytes() {
        assert_eq!(library_hash(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(library_hash(b"a"), 0xaf63_dc4c_8601_ec8c, "FNV-1a 64 of \"a\"");
    }
}
