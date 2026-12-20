// SPDX-License-Identifier: GPL-2.0-only
//! The ScreenCaptureKit work `capture-probe` and `beringia-capture` share (replaces tools/macos/sck-window.{m,h}):
//! window filtering & sorting, dirty-rectangle union (tested on Linux), SCContentFilter/SCStreamConfiguration setup,
//! and CMSampleBuffer attachment helpers on macOS.
#![allow(non_upper_case_globals)]

pub const SC_FRAME_STATUS_COMPLETE: i32 = 0;
pub const SC_FRAME_STATUS_IDLE: i32 = 1;
pub const SC_FRAME_STATUS_BLANK: i32 = 2;
pub const SC_FRAME_STATUS_SUSPENDED: i32 = 3;
pub const SC_FRAME_STATUS_STARTED: i32 = 4;
pub const SC_FRAME_STATUS_STOPPED: i32 = 5;

pub const SC_STREAM_OUTPUT_TYPE_SCREEN: isize = 0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirtyRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default)]
pub struct SelectOptions {
    pub window_id: u32,
    pub owner: Option<String>,
    pub title: Option<String>,
    pub all: bool,
    pub cap: usize,
}

pub fn status_name(status: i32) -> &'static str {
    match status {
        SC_FRAME_STATUS_COMPLETE => "complete",
        SC_FRAME_STATUS_IDLE => "idle",
        SC_FRAME_STATUS_BLANK => "blank",
        SC_FRAME_STATUS_SUSPENDED => "suspended",
        SC_FRAME_STATUS_STARTED => "started",
        SC_FRAME_STATUS_STOPPED => "stopped",
        _ => "other",
    }
}

/// Union of dirty rectangles clamped to `width x height`, or the whole surface when none is valid.
pub fn union_dirty_rects(rects: &[(f64, f64, f64, f64)], width: u32, height: u32) -> DirtyRect {
    let whole = DirtyRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let mut x0 = f64::MAX;
    let mut y0 = f64::MAX;
    let mut x1 = -f64::MAX;
    let mut y1 = -f64::MAX;
    let mut any = false;
    for &(rx, ry, rw, rh) in rects {
        if rw <= 0.0 || rh <= 0.0 {
            continue;
        }
        any = true;
        x0 = x0.min(rx);
        y0 = y0.min(ry);
        x1 = x1.max(rx + rw);
        y1 = y1.max(ry + rh);
    }
    if !any {
        return whole;
    }
    x0 = x0.max(0.0);
    y0 = y0.max(0.0);
    x1 = x1.min(width as f64);
    y1 = y1.min(height as f64);
    if x1 <= x0 || y1 <= y0 {
        return whole;
    }
    let ix0 = x0 as u32;
    let iy0 = y0 as u32;
    let mut ix1 = x1 as u32;
    let mut iy1 = y1 as u32;
    if x1 > ix1 as f64 {
        ix1 += 1;
    }
    if y1 > iy1 as f64 {
        iy1 += 1;
    }
    ix1 = ix1.min(width);
    iy1 = iy1.min(height);
    if ix1 <= ix0 || iy1 <= iy0 {
        return whole;
    }
    DirtyRect {
        x: ix0,
        y: iy0,
        width: ix1 - ix0,
        height: iy1 - iy0,
    }
}

#[cfg(target_os = "macos")]
#[allow(clippy::missing_safety_doc)]
pub mod mac {
    use super::*;
    use block2::RcBlock;
    use objc2::encode::{Encode, Encoding};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, NSObject};
    use objc2::{class, msg_send};
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::ptr;
    use std::sync::{Arc, Mutex, OnceLock};

    pub type Ref = *const c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct CGPoint {
        pub x: f64,
        pub y: f64,
    }
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct CGSize {
        pub width: f64,
        pub height: f64,
    }
    unsafe impl Encode for CGSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct CGRect {
        pub origin: CGPoint,
        pub size: CGSize,
    }
    unsafe impl Encode for CGRect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct CMTime {
        pub value: i64,
        pub timescale: i32,
        pub flags: u32,
        pub epoch: i64,
    }
    unsafe impl Encode for CMTime {
        const ENCODING: Encoding =
            Encoding::Struct("CMTime", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MachTimebaseInfo {
        numer: u32,
        denom: u32,
    }

    pub const NSEC_PER_SEC: i64 = 1_000_000_000;
    pub const DISPATCH_TIME_NOW: u64 = 0;
    pub const KCV_PIXEL_FORMAT_32BGRA: u32 = u32::from_be_bytes(*b"BGRA");
    pub const KIOSURFACE_LOCK_READ_ONLY: u32 = 1;
    pub const KCG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1;

    const KCF_NUMBER_INT_TYPE: isize = 9;
    const KCF_NUMBER_SINT64_TYPE: isize = 4;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        pub static kCFRunLoopDefaultMode: Ref;
        pub fn CFAbsoluteTimeGetCurrent() -> f64;
        pub fn CFRelease(cf: Ref);
        pub fn CFGetTypeID(cf: Ref) -> usize;
        pub fn CFArrayGetTypeID() -> usize;
        pub fn CFNumberGetTypeID() -> usize;
        pub fn CFArrayGetCount(arr: Ref) -> isize;
        pub fn CFArrayGetValueAtIndex(arr: Ref, idx: isize) -> Ref;
        pub fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
        pub fn CFNumberGetValue(num: Ref, kind: isize, out: *mut c_void) -> bool;
        pub fn CFRunLoopRunInMode(mode: Ref, seconds: f64, return_after_source: bool) -> i32;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        pub static kCGColorSpaceSRGB: Ref;
        pub fn CGMainDisplayID() -> u32;
        pub fn CGDisplayCopyDisplayMode(display: u32) -> Ref;
        pub fn CGDisplayModeGetWidth(mode: Ref) -> usize;
        pub fn CGDisplayModeGetHeight(mode: Ref) -> usize;
        pub fn CGDisplayModeGetRefreshRate(mode: Ref) -> f64;
        pub fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> Ref;
        pub fn CGPreflightScreenCaptureAccess() -> bool;
        pub fn CGRequestScreenCaptureAccess() -> bool;
    }

    #[link(name = "CoreMedia", kind = "framework")]
    extern "C" {
        pub fn CMTimeMake(value: i64, timescale: i32) -> CMTime;
        pub fn CMSampleBufferGetSampleAttachmentsArray(sbuf: Ref, create: bool) -> Ref;
        pub fn CMSampleBufferGetImageBuffer(sbuf: Ref) -> Ref;
    }

    #[link(name = "CoreVideo", kind = "framework")]
    extern "C" {
        pub fn CVPixelBufferGetIOSurface(pixel_buffer: Ref) -> Ref;
    }

    #[link(name = "IOSurface", kind = "framework")]
    extern "C" {
        pub fn IOSurfaceGetID(buffer: Ref) -> u32;
        pub fn IOSurfaceGetSeed(buffer: Ref) -> u32;
        pub fn IOSurfaceGetWidth(buffer: Ref) -> usize;
        pub fn IOSurfaceGetHeight(buffer: Ref) -> usize;
        pub fn IOSurfaceGetBytesPerRow(buffer: Ref) -> usize;
        pub fn IOSurfaceGetPixelFormat(buffer: Ref) -> u32;
        pub fn IOSurfaceGetBaseAddress(buffer: Ref) -> *const u8;
        pub fn IOSurfaceLock(buffer: Ref, options: u32, seed: *mut u32) -> i32;
        pub fn IOSurfaceUnlock(buffer: Ref, options: u32, seed: *mut u32) -> i32;
    }

    #[link(name = "ScreenCaptureKit", kind = "framework")]
    extern "C" {
        pub static SCStreamFrameInfoStatus: Ref;
        pub static SCStreamFrameInfoDirtyRects: Ref;
        pub static SCStreamFrameInfoDisplayTime: Ref;
    }

    #[link(name = "Foundation", kind = "framework")]
    extern "C" {}

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    extern "C" {
        pub fn dispatch_semaphore_create(value: isize) -> *mut c_void;
        pub fn dispatch_semaphore_signal(sema: *mut c_void) -> isize;
        pub fn dispatch_semaphore_wait(sema: *mut c_void, timeout: u64) -> isize;
        pub fn dispatch_time(when: u64, delta: i64) -> u64;
        pub fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
        pub fn dispatch_release(obj: *mut c_void);
        pub fn _NSGetExecutablePath(buf: *mut c_char, bufsize: *mut u32) -> i32;
        fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;
        pub fn objc_retain(obj: *mut AnyObject) -> *mut AnyObject;
        pub fn objc_release(obj: *mut AnyObject);
    }

    pub fn now_sec() -> f64 {
        unsafe { CFAbsoluteTimeGetCurrent() }
    }

    pub fn exe_path() -> String {
        let mut buf = vec![0u8; 4096];
        let mut len = buf.len() as u32;
        let rc = unsafe { _NSGetExecutablePath(buf.as_mut_ptr() as *mut c_char, &mut len) };
        if rc != 0 {
            return "?".into();
        }
        unsafe {
            CStr::from_ptr(buf.as_ptr() as *const c_char)
                .to_string_lossy()
                .into_owned()
        }
    }

    pub unsafe fn nsstring_to_string(obj: *mut AnyObject) -> Option<String> {
        if obj.is_null() {
            return None;
        }
        let p: *const c_char = msg_send![obj, UTF8String];
        if p.is_null() {
            return None;
        }
        Some(CStr::from_ptr(p).to_string_lossy().into_owned())
    }

    pub unsafe fn format_nserror(err: *mut AnyObject) -> (String, String, isize) {
        if err.is_null() {
            return ("?".into(), "?".into(), 0);
        }
        let desc: *mut AnyObject = msg_send![err, localizedDescription];
        let dom: *mut AnyObject = msg_send![err, domain];
        let code: isize = msg_send![err, code];
        (
            nsstring_to_string(desc).unwrap_or_else(|| "?".into()),
            nsstring_to_string(dom).unwrap_or_else(|| "?".into()),
            code,
        )
    }

    /// Wrapper holding a retained Objective-C object (+1) across threads/functions.
    pub struct RetainedPtr(pub *mut AnyObject);
    unsafe impl Send for RetainedPtr {}
    unsafe impl Sync for RetainedPtr {}

    impl RetainedPtr {
        pub unsafe fn retain(p: *mut AnyObject) -> Self {
            if !p.is_null() {
                objc_retain(p);
            }
            Self(p)
        }
        pub fn is_null(&self) -> bool {
            self.0.is_null()
        }
        pub fn as_ptr(&self) -> *mut AnyObject {
            self.0
        }
    }

    impl Clone for RetainedPtr {
        fn clone(&self) -> Self {
            unsafe { Self::retain(self.0) }
        }
    }

    impl Drop for RetainedPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { objc_release(self.0) };
                self.0 = ptr::null_mut();
            }
        }
    }

    pub struct ScWindowInfo {
        pub obj: RetainedPtr,
        pub window_id: u32,
        pub pid: i32,
        pub layer: isize,
        pub on_screen: bool,
        pub frame: CGRect,
        pub owner: String,
        pub bundle: String,
        pub title: String,
    }

    pub unsafe fn read_window_info(win: *mut AnyObject) -> ScWindowInfo {
        let window_id: u32 = msg_send![win, windowID];
        let layer: isize = msg_send![win, windowLayer];
        let on_screen: Bool = msg_send![win, isOnScreen];
        let frame: CGRect = msg_send![win, frame];
        let app: *mut AnyObject = msg_send![win, owningApplication];
        let (pid, owner, bundle) = if !app.is_null() {
            let pid: i32 = msg_send![app, processID];
            let an: *mut AnyObject = msg_send![app, applicationName];
            let bi: *mut AnyObject = msg_send![app, bundleIdentifier];
            (
                pid,
                nsstring_to_string(an).unwrap_or_else(|| "?".into()),
                nsstring_to_string(bi).unwrap_or_else(|| "?".into()),
            )
        } else {
            (-1, "?".into(), "?".into())
        };
        let title_obj: *mut AnyObject = msg_send![win, title];
        let title = nsstring_to_string(title_obj).unwrap_or_default();
        ScWindowInfo {
            obj: RetainedPtr::retain(win),
            window_id,
            pid,
            layer,
            on_screen: on_screen.as_bool(),
            frame,
            owner,
            bundle,
            title,
        }
    }

    pub fn get_shareable_content(timeout_sec: i64) -> Result<RetainedPtr, String> {
        let sema = unsafe { dispatch_semaphore_create(0) };
        let result: Arc<Mutex<Option<Result<RetainedPtr, String>>>> = Arc::new(Mutex::new(None));
        let res_cb = result.clone();
        let sema_addr = sema as usize;
        let block = RcBlock::new(move |content: *mut AnyObject, err: *mut AnyObject| {
            let out = if !content.is_null() {
                Ok(unsafe { RetainedPtr::retain(content) })
            } else {
                let (d, dom, code) = unsafe { format_nserror(err) };
                Err(format!("{d} ({dom} {code})"))
            };
            *res_cb.lock().unwrap() = Some(out);
            unsafe {
                dispatch_semaphore_signal(sema_addr as *mut c_void);
            }
        });
        unsafe {
            let cls = class!(SCShareableContent);
            let _: () = msg_send![cls, getShareableContentWithCompletionHandler: &*block];
            let rc = dispatch_semaphore_wait(sema, dispatch_time(DISPATCH_TIME_NOW, timeout_sec * NSEC_PER_SEC));
            dispatch_release(sema);
            if rc != 0 {
                return Err("timed out".into());
            }
        }
        let out = result
            .lock()
            .unwrap()
            .take()
            .unwrap_or_else(|| Err("no callback".into()));
        out
    }

    pub unsafe fn content_windows(content: *mut AnyObject) -> Vec<ScWindowInfo> {
        let arr: *mut AnyObject = msg_send![content, windows];
        if arr.is_null() {
            return Vec::new();
        }
        let n: usize = msg_send![arr, count];
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let w: *mut AnyObject = msg_send![arr, objectAtIndex: i];
            if !w.is_null() {
                out.push(read_window_info(w));
            }
        }
        out
    }

    pub unsafe fn select_windows(content: *mut AnyObject, opts: &SelectOptions, tag: &str) -> Vec<ScWindowInfo> {
        let wins = content_windows(content);
        let displays: *mut AnyObject = msg_send![content, displays];
        let apps: *mut AnyObject = msg_send![content, applications];
        let ndisp: usize = if displays.is_null() {
            0
        } else {
            msg_send![displays, count]
        };
        let napps: usize = if apps.is_null() { 0 } else { msg_send![apps, count] };
        println!(
            "{tag}: shareable windows={} displays={ndisp} applications={napps}",
            wins.len()
        );
        let self_pid = libc::getpid();
        let mut selected = Vec::new();
        for (i, w) in wins.into_iter().enumerate() {
            println!(
                "{tag}:   [{i}] id={} pid={} layer={} onscreen={} {:.0}x{:.0}@{:.0},{:.0} owner='{}' bundle='{}' title='{}'",
                w.window_id,
                w.pid,
                w.layer,
                i32::from(w.on_screen),
                w.frame.size.width,
                w.frame.size.height,
                w.frame.origin.x,
                w.frame.origin.y,
                w.owner,
                w.bundle,
                w.title
            );
            if opts.window_id != 0 && w.window_id != opts.window_id {
                continue;
            }
            if let Some(ref own) = opts.owner {
                if w.owner == "?" || !w.owner.contains(own.as_str()) {
                    continue;
                }
            }
            if let Some(ref tit) = opts.title {
                if !w.title.contains(tit.as_str()) {
                    continue;
                }
            }
            if w.pid == self_pid {
                continue;
            }
            if !w.on_screen || w.layer != 0 {
                continue;
            }
            if w.frame.size.width * w.frame.size.height <= 0.0 {
                continue;
            }
            selected.push(w);
        }
        selected.sort_by(|a, b| {
            let aa = a.frame.size.width * a.frame.size.height;
            let ab = b.frame.size.width * b.frame.size.height;
            ab.partial_cmp(&aa).unwrap_or(std::cmp::Ordering::Equal)
        });
        let cap = if opts.all { opts.cap.max(1) } else { 1 };
        selected.truncate(cap);
        selected
    }

    pub unsafe fn stream_configuration(fps: i32, width: usize, height: usize) -> RetainedPtr {
        let alloc: *mut AnyObject = msg_send![class!(SCStreamConfiguration), alloc];
        let cfg: *mut AnyObject = msg_send![alloc, init];
        let _: () = msg_send![cfg, setWidth: width];
        let _: () = msg_send![cfg, setHeight: height];
        let interval = CMTimeMake(1, fps);
        let _: () = msg_send![cfg, setMinimumFrameInterval: interval];
        let _: () = msg_send![cfg, setPixelFormat: KCV_PIXEL_FORMAT_32BGRA];
        let _: () = msg_send![cfg, setQueueDepth: 2isize];
        let _: () = msg_send![cfg, setShowsCursor: Bool::NO];
        let _: () = msg_send![cfg, setCapturesAudio: Bool::NO];
        let _: () = msg_send![cfg, setScalesToFit: Bool::YES];
        let _: () = msg_send![cfg, setPreservesAspectRatio: Bool::YES];
        let _: () = msg_send![cfg, setColorSpaceName: kCGColorSpaceSRGB];
        RetainedPtr(cfg) // alloc+init is +1
    }

    pub struct StreamSetup {
        pub filter: RetainedPtr,
        pub config: RetainedPtr,
        pub width: usize,
        pub height: usize,
        pub scale: f32,
        pub content_rect: CGRect,
    }

    pub unsafe fn stream_setup(
        win: &ScWindowInfo,
        fps: i32,
        width_override: usize,
        height_override: usize,
    ) -> Option<StreamSetup> {
        // Initialize WindowServer connection (SLSMainConnection) before desktop-independent SCContentFilter.
        let cgs_init = CGWindowListCopyWindowInfo(KCG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY, 0);
        if !cgs_init.is_null() {
            CFRelease(cgs_init);
        }
        let alloc: *mut AnyObject = msg_send![class!(SCContentFilter), alloc];
        let filter: *mut AnyObject = msg_send![alloc, initWithDesktopIndependentWindow: win.obj.as_ptr()];
        if filter.is_null() {
            return None;
        }
        let filter = RetainedPtr(filter);
        let mut scale: f32 = msg_send![filter.as_ptr(), pointPixelScale];
        if scale.is_nan() || scale < 1.0 {
            scale = 1.0;
        }
        let content_rect: CGRect = msg_send![filter.as_ptr(), contentRect];
        let mut w = if width_override != 0 {
            width_override
        } else {
            (win.frame.size.width * scale as f64).round().max(0.0) as usize
        };
        let mut h = if height_override != 0 {
            height_override
        } else {
            (win.frame.size.height * scale as f64).round().max(0.0) as usize
        };
        if w == 0 {
            w = 640;
        }
        if h == 0 {
            h = 360;
        }
        let config = stream_configuration(fps, w, h);
        Some(StreamSetup {
            filter,
            config,
            width: w,
            height: h,
            scale,
            content_rect,
        })
    }

    pub unsafe fn sample_status(info: Ref) -> i32 {
        if info.is_null() {
            return -1;
        }
        let val = CFDictionaryGetValue(info, SCStreamFrameInfoStatus);
        if !val.is_null() && CFGetTypeID(val) == CFNumberGetTypeID() {
            let mut status: i32 = -1;
            if CFNumberGetValue(val, KCF_NUMBER_INT_TYPE, &mut status as *mut i32 as *mut c_void) {
                return status;
            }
        }
        -1
    }

    pub unsafe fn sample_dirty_rect_count(info: Ref) -> i64 {
        if info.is_null() {
            return -1;
        }
        let val = CFDictionaryGetValue(info, SCStreamFrameInfoDirtyRects);
        if val.is_null() || CFGetTypeID(val) != CFArrayGetTypeID() {
            return -1;
        }
        CFArrayGetCount(val) as i64
    }

    pub unsafe fn sample_dirty_rect(info: Ref, width: u32, height: u32) -> DirtyRect {
        if info.is_null() {
            return DirtyRect {
                x: 0,
                y: 0,
                width,
                height,
            };
        }
        let val = CFDictionaryGetValue(info, SCStreamFrameInfoDirtyRects);
        if val.is_null() || CFGetTypeID(val) != CFArrayGetTypeID() {
            return DirtyRect {
                x: 0,
                y: 0,
                width,
                height,
            };
        }
        let n = CFArrayGetCount(val);
        let nsvalue_cls = class!(NSValue);
        let mut rects = Vec::with_capacity(n.max(0) as usize);
        for i in 0..n {
            let elem = CFArrayGetValueAtIndex(val, i) as *mut AnyObject;
            if elem.is_null() {
                continue;
            }
            let is_val: Bool = msg_send![elem, isKindOfClass: nsvalue_cls];
            if !is_val.as_bool() {
                continue;
            }
            let r: CGRect = msg_send![elem, rectValue];
            rects.push((r.origin.x, r.origin.y, r.size.width, r.size.height));
        }
        union_dirty_rects(&rects, width, height)
    }

    pub unsafe fn sample_display_time(info: Ref) -> u64 {
        if info.is_null() {
            return 0;
        }
        let val = CFDictionaryGetValue(info, SCStreamFrameInfoDisplayTime);
        if val.is_null() || CFGetTypeID(val) != CFNumberGetTypeID() {
            return 0;
        }
        let mut ticks: i64 = 0;
        if !CFNumberGetValue(val, KCF_NUMBER_SINT64_TYPE, &mut ticks as *mut i64 as *mut c_void) || ticks <= 0 {
            return 0;
        }
        static TB: OnceLock<(u64, u64)> = OnceLock::new();
        let &(numer, denom) = TB.get_or_init(|| {
            let mut tb = MachTimebaseInfo { numer: 1, denom: 1 };
            mach_timebase_info(&mut tb);
            (tb.numer as u64, tb.denom.max(1) as u64)
        });
        let t = ticks as u64;
        let whole = t / denom;
        let rem = t % denom;
        whole * numer + rem * numer / denom
    }

    pub unsafe fn frontmost_pid() -> i32 {
        let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if ws.is_null() {
            return -1;
        }
        let app: *mut AnyObject = msg_send![ws, frontmostApplication];
        if app.is_null() {
            return -1;
        }
        msg_send![app, processIdentifier]
    }

    pub fn run_loop_slice(secs: f64) {
        unsafe {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, secs, false);
        }
    }

    pub fn create_serial_queue(label: &str) -> *mut c_void {
        let c = CString::new(label).unwrap_or_default();
        unsafe { dispatch_queue_create(c.as_ptr(), ptr::null()) }
    }

    /// Keep `NSObject` / `Retained` imported cleanly for callers.
    pub fn _keep_types(_: Option<Retained<NSObject>>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_rect_union_and_clamping() {
        assert_eq!(
            union_dirty_rects(&[], 640, 480),
            DirtyRect {
                x: 0,
                y: 0,
                width: 640,
                height: 480
            }
        );
        assert_eq!(
            union_dirty_rects(&[(10.2, 20.8, 30.1, 40.3), (35.0, 15.0, 20.0, 10.0)], 640, 480),
            DirtyRect {
                x: 10,
                y: 15,
                width: 45,
                height: 47
            }
        );
        assert_eq!(
            union_dirty_rects(&[(-5.0, -5.0, 700.0, 500.0)], 640, 480),
            DirtyRect {
                x: 0,
                y: 0,
                width: 640,
                height: 480
            }
        );
        assert_eq!(status_name(SC_FRAME_STATUS_COMPLETE), "complete");
        assert_eq!(status_name(SC_FRAME_STATUS_STOPPED), "stopped");
        assert_eq!(status_name(99), "other");
    }
}
