// SPDX-License-Identifier: GPL-2.0-only
//! The agent on macOS: CoreGraphics (displays, the window list, mouse events), the accessibility API (window actions)
//! and the private CGVirtualDisplay (CoreGraphics of 25A353, ghidra-dump CoreGraphics/index.txt:
//! CGVirtualDisplayDescriptor setName/setMaxPixelsWide/setMaxPixelsHigh/setSizeInMillimeters/setVendorID/
//! setProductID/setSerialNum/setQueue, CGVirtualDisplay initWithDescriptor:/applySettings:/displayID,
//! CGVirtualDisplaySettings setModes:/setHiDPI:, CGVirtualDisplayMode initWithWidth:height:refreshRate:; the same
//! interface tools/macos/vdisplay.m declares, run 20261213-054453 and the research runs 20261214-232734/-233716).
//! Everything runs on the main thread, whose run loop also serves the virtual display's dispatch queue.
#![allow(non_upper_case_globals, non_snake_case)]
use crate::agent::{Action, Agent, Platform};
use crate::logic::{pick_ax_window, MouseEv, RawWin};
use crate::server;
use beringia_displays::layout::Arrangement;
use objc2::encode::{Encode, Encoding};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{class, msg_send};
use std::ffi::{c_char, c_void, CStr, CString};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

type Ref = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

unsafe impl Encode for CGPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

unsafe impl Encode for CGSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

unsafe impl Encode for CGRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CFRange {
    location: isize,
    length: isize,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopDefaultMode: Ref;
    static kCFBooleanTrue: Ref;
    fn CFRelease(o: Ref);
    fn CFArrayGetCount(a: Ref) -> isize;
    fn CFArrayGetValueAtIndex(a: Ref, i: isize) -> Ref;
    fn CFDictionaryGetValue(d: Ref, k: Ref) -> Ref;
    fn CFNumberGetValue(n: Ref, t: isize, out: *mut c_void) -> bool;
    fn CFStringCreateWithCString(alloc: Ref, s: *const c_char, enc: u32) -> Ref;
    fn CFStringGetLength(s: Ref) -> isize;
    fn CFStringGetCStringPtr(s: Ref, enc: u32) -> *const c_char;
    fn CFStringGetBytes(
        s: Ref,
        range: CFRange,
        enc: u32,
        loss_byte: u8,
        external: bool,
        buf: *mut u8,
        max_len: isize,
        used_len: *mut isize,
    ) -> isize;
    fn CFRunLoopRunInMode(mode: Ref, seconds: f64, return_after_source: bool) -> i32;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGWindowNumber: Ref;
    static kCGWindowOwnerPID: Ref;
    static kCGWindowLayer: Ref;
    static kCGWindowBounds: Ref;
    static kCGWindowAlpha: Ref;
    static kCGWindowName: Ref;
    static kCGWindowOwnerName: Ref;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(id: u32) -> CGRect;
    fn CGDisplayCopyAllDisplayModes(id: u32, options: Ref) -> Ref;
    fn CGDisplayModeGetWidth(mode: Ref) -> usize;
    fn CGDisplayModeGetHeight(mode: Ref) -> usize;
    fn CGDisplayModeGetPixelWidth(mode: Ref) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: Ref) -> usize;
    fn CGBeginDisplayConfiguration(cfg: *mut *mut c_void) -> i32;
    fn CGConfigureDisplayOrigin(cfg: *mut c_void, id: u32, x: i32, y: i32) -> i32;
    fn CGConfigureDisplayWithDisplayMode(cfg: *mut c_void, id: u32, mode: Ref, options: Ref) -> i32;
    fn CGCompleteDisplayConfiguration(cfg: *mut c_void, option: u32) -> i32;
    fn CGCancelDisplayConfiguration(cfg: *mut c_void) -> i32;
    fn CGWindowListCopyWindowInfo(option: u32, relative: u32) -> Ref;
    fn CGRectMakeWithDictionaryRepresentation(d: Ref, r: *mut CGRect) -> bool;
    fn CGEventCreateMouseEvent(source: Ref, t: u32, p: CGPoint, button: u32) -> Ref;
    fn CGEventCreateKeyboardEvent(source: Ref, virtual_key: u16, key_down: bool) -> Ref;
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventPost(tap: u32, e: Ref);
    fn CGEventCreateScrollWheelEvent(source: Ref, units: u32, count: u32, wheel1: i32, ...) -> Ref;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> Ref;
    fn AXUIElementCopyAttributeValue(e: Ref, attr: Ref, out: *mut Ref) -> i32;
    fn AXUIElementSetAttributeValue(e: Ref, attr: Ref, v: Ref) -> i32;
    fn AXUIElementPerformAction(e: Ref, action: Ref) -> i32;
    fn AXValueCreate(t: u32, p: *const c_void) -> Ref;
    fn AXValueGetValue(v: Ref, t: u32, p: *mut c_void) -> bool;
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    static kTISPropertyInputSourceIsASCIICapable: Ref;
    fn TISCopyCurrentKeyboardInputSource() -> Ref;
    fn TISCopyCurrentASCIICapableKeyboardInputSource() -> Ref;
    fn TISGetInputSourceProperty(source: Ref, key: Ref) -> Ref;
    fn TISSelectInputSource(source: Ref) -> i32;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceMatching(name: *const c_char) -> Ref;
    fn IOServiceGetMatchingService(main_port: u32, matching: Ref) -> u32;
    fn IOServiceOpen(service: u32, owning_task: u32, client_type: u32, connect: *mut u32) -> i32;
    fn IOServiceClose(connect: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOConnectCallScalarMethod(
        connect: u32,
        selector: u32,
        input: *const u64,
        input_cnt: u32,
        output: *mut u64,
        output_cnt: *mut u32,
    ) -> i32;
}

extern "C" {
    static mach_task_self_: u32;
}

extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
}

const UTF8: u32 = 0x0800_0100;
const CF_SINT64: isize = 4;
const CF_FLOAT64: isize = 6;
const AX_POINT: u32 = 1;
const AX_SIZE: u32 = 2;
const ON_SCREEN_ONLY: u32 = 1;
const EXCLUDE_DESKTOP: u32 = 1 << 4;
const CONFIGURE_FOR_SESSION: u32 = 1;
const HID_TAP: u32 = 0;

/// A CFString that is released when dropped.
struct CfStr(Ref);

impl CfStr {
    fn new(s: &str) -> CfStr {
        let c = CString::new(s).unwrap_or_default();
        CfStr(unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8) })
    }
}

impl Drop for CfStr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

/// A +1 CF object released when dropped.
struct Owned(Ref);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

/// Maximum UTF-8 byte length converted from a `CFString` (24 MiB: comfortably covers 4 MiB clipboard text and
/// base64-encoded 12 MiB PNG images without allowing unbounded allocations).
const MAX_CFSTRING_UTF8: isize = 24 * 1024 * 1024;

unsafe fn string(s: Ref) -> String {
    if s.is_null() {
        return String::new();
    }
    let len = CFStringGetLength(s);
    if len <= 0 || len > MAX_CFSTRING_UTF8 {
        return String::new();
    }
    let fast = CFStringGetCStringPtr(s, UTF8);
    if !fast.is_null() {
        return CStr::from_ptr(fast).to_string_lossy().into_owned();
    }
    let range = CFRange {
        location: 0,
        length: len,
    };
    let mut used: isize = 0;
    let n = CFStringGetBytes(s, range, UTF8, 0, false, std::ptr::null_mut(), 0, &mut used);
    if n == 0 || used <= 0 || used > MAX_CFSTRING_UTF8 {
        return String::new();
    }
    let mut buf = vec![0u8; used as usize];
    let mut actual: isize = 0;
    CFStringGetBytes(s, range, UTF8, 0, false, buf.as_mut_ptr(), used, &mut actual);
    buf.truncate(actual.clamp(0, used) as usize);
    String::from_utf8_lossy(&buf).into_owned()
}

unsafe fn int(n: Ref) -> i64 {
    let mut v: i64 = 0;
    if !n.is_null() {
        CFNumberGetValue(n, CF_SINT64, &mut v as *mut i64 as *mut c_void);
    }
    v
}

unsafe fn float(n: Ref) -> f64 {
    let mut v: f64 = 0.0;
    if !n.is_null() {
        CFNumberGetValue(n, CF_FLOAT64, &mut v as *mut f64 as *mut c_void);
    }
    v
}

fn pump(d: Duration) {
    let start = std::time::Instant::now();
    // Drain AppKit / SkyLight window-server events (including kCGSEventDisplayReconfiguration barriers)
    // alongside CFRunLoop sources so WindowServer never stalls waiting 10 s for this NSApplication client
    // to acknowledge a display topology change.
    objc2::rc::autoreleasepool(|_| unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        if !app.is_null() {
            let until: *mut AnyObject = msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: d.as_secs_f64()];
            loop {
                let ev: *mut AnyObject = msg_send![
                    app,
                    nextEventMatchingMask: u64::MAX,
                    untilDate: until,
                    inMode: kCFRunLoopDefaultMode as *mut AnyObject,
                    dequeue: true
                ];
                if ev.is_null() {
                    break;
                }
                let _: () = msg_send![app, sendEvent: ev];
                if start.elapsed() >= d {
                    break;
                }
            }
            let _: () = msg_send![app, updateWindows];
        } else {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, d.as_secs_f64(), false);
        }
    });
    if let Some(rem) = d.checked_sub(start.elapsed()) {
        if !rem.is_zero() {
            std::thread::sleep(rem);
        }
    }
}

pub struct Mac {
    d1: u32,
    d1_size: Option<(u32, u32)>,
    last_resize: Option<std::time::Instant>,
    vd: *mut AnyObject,
    vd_queue: *mut c_void,
    max: (u32, u32),
    /// Saved original `com.apple.dock autohide` value when Coherence mode auto-enables Dock auto-hide.
    dock_saved: Option<bool>,
    /// Last observed `NSPasteboard.generalPasteboard.changeCount` (used to detect external copies without echoing).
    pb_change_count: isize,
    /// When `true` (`input.ime_mode = "windows"`), keep macOS locked to an ASCII layout (`ABC`/`U.S.`) so only the
    /// Windows host IME composes; when `false` (`input.ime_mode = "macos"`), never touch macOS's input source.
    ime_lock_ascii: bool,
}

impl Mac {
    fn virtual_display(&mut self, w: u32, h: u32) -> Result<(), String> {
        unsafe {
            if self.vd.is_null() || w > self.max.0 || h > self.max.1 {
                if !self.vd.is_null() {
                    objc2::ffi::objc_release(self.vd.cast());
                    self.vd = std::ptr::null_mut();
                }
                let cls = AnyClass::get(c"CGVirtualDisplayDescriptor").ok_or("no CGVirtualDisplayDescriptor")?;
                let d: *mut AnyObject = msg_send![cls, alloc];
                let d: *mut AnyObject = msg_send![d, init];
                let name = CfStr::new("Beringia Windows screen");
                let _: () = msg_send![d, setName: name.0 as *mut AnyObject];
                let _: () = msg_send![d, setMaxPixelsWide: w];
                let _: () = msg_send![d, setMaxPixelsHigh: h];
                // 96 dpi, as Windows' 100 %
                let mm = CGSize {
                    width: w as f64 * 0.2646,
                    height: h as f64 * 0.2646,
                };
                let _: () = msg_send![d, setSizeInMillimeters: mm];
                let _: () = msg_send![d, setVendorID: 0x4252u32];
                let _: () = msg_send![d, setProductID: 1u32];
                let _: () = msg_send![d, setSerialNum: 1u32];
                if self.vd_queue.is_null() {
                    self.vd_queue = dispatch_queue_create(c"org.beringia.vd".as_ptr(), std::ptr::null());
                }
                let q = self.vd_queue as *mut AnyObject;
                let _: () = msg_send![d, setQueue: q];
                let cls = AnyClass::get(c"CGVirtualDisplay").ok_or("no CGVirtualDisplay")?;
                let vd: *mut AnyObject = msg_send![cls, alloc];
                let vd: *mut AnyObject = msg_send![vd, initWithDescriptor: d];
                objc2::ffi::objc_release(d.cast());
                if vd.is_null() {
                    return Err("CGVirtualDisplay initWithDescriptor: nil (at most four virtual displays)".into());
                }
                self.vd = vd;
                self.max = (w, h);
            }
            let cls = AnyClass::get(c"CGVirtualDisplayMode").ok_or("no CGVirtualDisplayMode")?;
            let mode: *mut AnyObject = msg_send![cls, alloc];
            let mode: *mut AnyObject = msg_send![mode, initWithWidth: w, height: h, refreshRate: 60.0f64];
            let modes: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: mode];
            objc2::ffi::objc_release(mode.cast());
            let cls = AnyClass::get(c"CGVirtualDisplaySettings").ok_or("no CGVirtualDisplaySettings")?;
            let s: *mut AnyObject = msg_send![cls, alloc];
            let s: *mut AnyObject = msg_send![s, init];
            let _: () = msg_send![s, setHiDPI: 0u32];
            let _: () = msg_send![s, setModes: modes];
            let ok: bool = msg_send![self.vd, applySettings: s];
            objc2::ffi::objc_release(s.cast());
            if ok {
                Ok(())
            } else {
                Err(format!("applySettings {w}x{h} refused"))
            }
        }
    }

    fn vd_id(&self) -> u32 {
        if self.vd.is_null() {
            0
        } else {
            unsafe { msg_send![self.vd, displayID] }
        }
    }

    /// The application's AX window that is the CG window: by its window number, else by its frame.
    fn ax_window(&mut self, wid: u32) -> Result<(Owned, Owned), String> {
        let w = self
            .windows()
            .into_iter()
            .find(|w| w.wid == wid)
            .ok_or(format!("no window {wid} on screen"))?;
        unsafe {
            let app = Owned(AXUIElementCreateApplication(w.pid));
            let mut list: Ref = std::ptr::null();
            let attr = CfStr::new("AXWindows");
            let e = AXUIElementCopyAttributeValue(app.0, attr.0, &mut list);
            if e != 0 || list.is_null() {
                return Err(format!("pid {}: AXWindows AXError {e}", w.pid));
            }
            let list = Owned(list);
            let (pos, size) = (CfStr::new("AXPosition"), CfStr::new("AXSize"));
            let mut frames = Vec::new();
            let mut ids = Vec::new();
            let get_window = ax_get_window();
            let n = CFArrayGetCount(list.0);
            for i in 0..n {
                let el = CFArrayGetValueAtIndex(list.0, i);
                ids.push(get_window.and_then(|f| {
                    let mut id = 0u32;
                    (f(el, &mut id) == 0).then_some(id)
                }));
                let (mut p, mut s) = (CGPoint::default(), CGSize::default());
                let (mut pv, mut sv): (Ref, Ref) = (std::ptr::null(), std::ptr::null());
                if AXUIElementCopyAttributeValue(el, pos.0, &mut pv) == 0 && !pv.is_null() {
                    AXValueGetValue(pv, AX_POINT, &mut p as *mut CGPoint as *mut c_void);
                    CFRelease(pv);
                }
                if AXUIElementCopyAttributeValue(el, size.0, &mut sv) == 0 && !sv.is_null() {
                    AXValueGetValue(sv, AX_SIZE, &mut s as *mut CGSize as *mut c_void);
                    CFRelease(sv);
                }
                frames.push((p.x, p.y, s.width, s.height));
            }
            let i = pick_ax_window(wid, (w.x, w.y, w.w, w.h), &ids, &frames).ok_or(format!(
                "window {wid} ({},{} {}x{}): no AX window with its number or frame (AX: {ids:?} {frames:?})",
                w.x, w.y, w.w, w.h
            ))?;
            let el = CFArrayGetValueAtIndex(list.0, i as isize);
            objc2_cf_retain(el);
            Ok((app, Owned(el)))
        }
    }
}

/// HIServices' _AXUIElementGetWindow, the CG window number of an AX window: private, but the one exact link between
/// the AX windows and WindowServer's list (the window managers use it). Looked up at run time: without it the frame
/// decides.
fn ax_get_window() -> Option<unsafe extern "C" fn(Ref, *mut u32) -> i32> {
    // SAFETY: dlsym with RTLD_DEFAULT and a NUL-terminated name; the symbol, when there, has this signature
    // (AXError _AXUIElementGetWindow(AXUIElementRef, CGWindowID *))
    unsafe {
        let p = libc::dlsym(libc::RTLD_DEFAULT, c"_AXUIElementGetWindow".as_ptr());
        (!p.is_null()).then(|| std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Ref, *mut u32) -> i32>(p))
    }
}

unsafe fn objc2_cf_retain(o: Ref) {
    extern "C" {
        fn CFRetain(o: Ref) -> Ref;
    }
    CFRetain(o);
}

impl Platform for Mac {
    fn display1(&mut self) -> (u32, u32) {
        if let Some(sz) = self.d1_size {
            return sz;
        }
        let b = unsafe { CGDisplayBounds(self.d1) };
        (b.size.width as u32, b.size.height as u32)
    }

    fn arrange(&mut self, a: &Arrangement) -> Result<(u32, i32, i32), String> {
        let same_vd = !self.vd.is_null() && self.max == (a.d2_w, a.d2_h);
        if !same_vd {
            self.virtual_display(a.d2_w, a.d2_h)?;
            pump(Duration::from_millis(300)); // the new display's mode settles (1x1 right after applySettings)
        }
        let id = self.vd_id();
        let cur_d1 = unsafe { CGDisplayBounds(self.d1) };
        let cur_d2 = unsafe { CGDisplayBounds(id) };
        let already_arranged = same_vd
            && (cur_d1.origin.x.round() as i32, cur_d1.origin.y.round() as i32) == (a.d1_x, a.d1_y)
            && (cur_d2.origin.x.round() as i32, cur_d2.origin.y.round() as i32) == (a.d2_x, a.d2_y)
            && (cur_d2.size.width as u32, cur_d2.size.height as u32) == (a.d2_w, a.d2_h);
        if !already_arranged {
            // Never call `CGCompleteDisplayConfiguration` synchronously on the main thread: this process owns the
            // `CGVirtualDisplay` whose Mach/CFRunLoop callbacks live on the main thread, so blocking the main thread
            // during reconfiguration deadlocks WindowServer until its 10 s client timeout! Run the CG transaction on a
            // worker thread while actively pumping our main CFRunLoop so WindowServer completes in ~30 ms.
            let d1_id = self.d1;
            let origins = [(d1_id, a.d1_x, a.d1_y), (id, a.d2_x, a.d2_y)];
            let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
            std::thread::spawn(move || {
                let res = unsafe {
                    let mut cfg: *mut c_void = std::ptr::null_mut();
                    let e = CGBeginDisplayConfiguration(&mut cfg);
                    if e != 0 {
                        Err(format!("CGBeginDisplayConfiguration {e}"))
                    } else {
                        let mut err = Ok(());
                        for (d, x, y) in origins {
                            let e = CGConfigureDisplayOrigin(cfg, d, x, y);
                            if e != 0 {
                                CGCancelDisplayConfiguration(cfg);
                                err = Err(format!("CGConfigureDisplayOrigin 0x{d:x} {x},{y}: {e}"));
                                break;
                            }
                        }
                        if err.is_ok() {
                            let e = CGCompleteDisplayConfiguration(cfg, CONFIGURE_FOR_SESSION);
                            if e != 0 {
                                err = Err(format!("CGCompleteDisplayConfiguration {e}"));
                            }
                        }
                        err
                    }
                };
                let _ = tx.send(res);
            });
            let t0 = std::time::Instant::now();
            loop {
                match rx.try_recv() {
                    Ok(res) => {
                        res?;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        pump(Duration::from_millis(10));
                        if t0.elapsed() > Duration::from_secs(12) {
                            return Err("CGCompleteDisplayConfiguration timed out after 12s".into());
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        return Err("CGCompleteDisplayConfiguration worker exited unexpectedly".into());
                    }
                }
            }
            pump(Duration::from_millis(if same_vd { 60 } else { 200 }));
        }
        let b = unsafe { CGDisplayBounds(id) };
        // the size is ours; the origin WindowServer's (the agent judges it)
        if (b.size.width as u32, b.size.height as u32) != (a.d2_w, a.d2_h) {
            return Err(format!(
                "display 2 is {}x{} at {},{}, not {}x{} at {},{}",
                b.size.width, b.size.height, b.origin.x, b.origin.y, a.d2_w, a.d2_h, a.d2_x, a.d2_y
            ));
        }
        let tmp = format!("{}.tmp", crate::DISPLAY_FILE);
        std::fs::write(&tmp, format!("{} {} {id}\n", a.d2_w, a.d2_h))
            .and_then(|_| std::fs::rename(&tmp, crate::DISPLAY_FILE))
            .map_err(|e| format!("{}: {e}", crate::DISPLAY_FILE))?;
        Ok((id, b.origin.x.round() as i32, b.origin.y.round() as i32))
    }

    fn windows(&mut self) -> Vec<RawWin> {
        let mut v = Vec::new();
        unsafe {
            let a = Owned(CGWindowListCopyWindowInfo(ON_SCREEN_ONLY | EXCLUDE_DESKTOP, 0));
            if a.0.is_null() {
                return v;
            }
            for i in 0..CFArrayGetCount(a.0) {
                let d = CFArrayGetValueAtIndex(a.0, i);
                let mut r = CGRect::default();
                CGRectMakeWithDictionaryRepresentation(CFDictionaryGetValue(d, kCGWindowBounds), &mut r);
                v.push(RawWin {
                    wid: int(CFDictionaryGetValue(d, kCGWindowNumber)) as u32,
                    pid: int(CFDictionaryGetValue(d, kCGWindowOwnerPID)) as i32,
                    layer: int(CFDictionaryGetValue(d, kCGWindowLayer)) as i32,
                    x: r.origin.x,
                    y: r.origin.y,
                    w: r.size.width,
                    h: r.size.height,
                    alpha: float(CFDictionaryGetValue(d, kCGWindowAlpha)),
                    owner: string(CFDictionaryGetValue(d, kCGWindowOwnerName)),
                    title: string(CFDictionaryGetValue(d, kCGWindowName)),
                });
            }
        }
        v
    }

    fn act(&mut self, wid: u32, a: Action) -> Result<(), String> {
        let (app, win) = self.ax_window(wid)?;
        let e = unsafe {
            match a {
                Action::Raise => {
                    let f = CfStr::new("AXFrontmost");
                    AXUIElementSetAttributeValue(app.0, f.0, kCFBooleanTrue);
                    let r = CfStr::new("AXRaise");
                    AXUIElementPerformAction(win.0, r.0)
                }
                Action::Move(x, y) => {
                    let p = CGPoint { x, y };
                    let v = Owned(AXValueCreate(AX_POINT, &p as *const CGPoint as *const c_void));
                    let k = CfStr::new("AXPosition");
                    AXUIElementSetAttributeValue(win.0, k.0, v.0)
                }
                Action::Close => {
                    let k = CfStr::new("AXCloseButton");
                    let mut b: Ref = std::ptr::null();
                    let e = AXUIElementCopyAttributeValue(win.0, k.0, &mut b);
                    if e != 0 || b.is_null() {
                        e
                    } else {
                        let b = Owned(b);
                        let p = CfStr::new("AXPress");
                        AXUIElementPerformAction(b.0, p.0)
                    }
                }
                Action::Minimize => {
                    let k = CfStr::new("AXMinimized");
                    AXUIElementSetAttributeValue(win.0, k.0, kCFBooleanTrue)
                }
            }
        };
        if e == 0 {
            Ok(())
        } else {
            Err(format!("AXError {e}"))
        }
    }

    fn scroll(&mut self, dx: i32, dy: i32) {
        self.wheel(dx, dy);
    }

    fn wait(&mut self, d: Duration) {
        pump(d);
    }

    fn ticks(&mut self) -> u64 {
        // SAFETY: RDTSC reads a register; every x86_64 processor has it
        unsafe { core::arch::x86_64::_rdtsc() }
    }

    /// The counter's rate as the kernel has it (sysctl machdep.tsc.frequency).
    fn tick_hz(&mut self) -> u64 {
        let mut hz: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        // SAFETY: a NUL-terminated name, and a u64 with its size for the value
        let r = unsafe {
            libc::sysctlbyname(
                c"machdep.tsc.frequency".as_ptr(),
                &mut hz as *mut u64 as *mut c_void,
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if r == 0 && len == std::mem::size_of::<u64>() {
            hz
        } else {
            0
        }
    }

    fn post(&mut self, ev: MouseEv, x: f64, y: f64) {
        let (t, button) = match ev {
            MouseEv::LeftDown => (1, 0),
            MouseEv::LeftUp => (2, 0),
            MouseEv::RightDown => (3, 1),
            MouseEv::RightUp => (4, 1),
            MouseEv::Moved => (5, 0),
            MouseEv::LeftDragged => (6, 0),
            MouseEv::RightDragged => (7, 1),
        };
        unsafe {
            let e = Owned(CGEventCreateMouseEvent(std::ptr::null(), t, CGPoint { x, y }, button));
            if !e.0.is_null() {
                CGEventPost(HID_TAP, e.0);
            }
        }
    }

    fn release_display(&mut self) {
        if !self.vd.is_null() {
            unsafe {
                objc2::ffi::objc_release(self.vd.cast());
            }
            self.vd = std::ptr::null_mut();
            self.max = (0, 0);
            let _ = std::fs::remove_file(crate::DISPLAY_FILE);
        }
    }

    fn set_dock_autohide(&mut self, enable: bool) {
        use std::process::Command;
        // Never block the main CFRunLoop thread on synchronous `defaults` / `killall Dock` subprocesses:
        // this process owns CGVirtualDisplay, and blocking its run loop right after a display topology change
        // stalls WindowServer for seconds.
        let spawn_apply = |on: bool| {
            std::thread::spawn(move || {
                let val = if on { "true" } else { "false" };
                let _ = Command::new("/usr/bin/defaults")
                    .args(["write", "com.apple.dock", "autohide", "-bool", val])
                    .status();
                if on {
                    let _ = Command::new("/usr/bin/defaults")
                        .args(["write", "com.apple.dock", "autohide-delay", "-float", "0.05"])
                        .status();
                    let _ = Command::new("/usr/bin/defaults")
                        .args(["write", "com.apple.dock", "autohide-time-modifier", "-float", "0.25"])
                        .status();
                }
                let _ = Command::new("/usr/bin/killall").arg("Dock").status();
            });
        };
        if enable {
            if self.dock_saved.is_none() {
                let was = objc2::rc::autoreleasepool(|_| unsafe {
                    let home = std::env::var("HOME").unwrap_or_default();
                    let p_cf = CfStr::new(&format!("{home}/Library/Preferences/com.apple.dock.plist"));
                    let dict: *mut AnyObject =
                        msg_send![class!(NSDictionary), dictionaryWithContentsOfFile: p_cf.0];
                    if dict.is_null() {
                        return false;
                    }
                    let k = CfStr::new("autohide");
                    let v: *mut AnyObject = msg_send![dict, objectForKey: k.0];
                    if v.is_null() {
                        return false;
                    }
                    let is_num: bool = msg_send![v, isKindOfClass: class!(NSNumber)];
                    if is_num {
                        msg_send![v, boolValue]
                    } else {
                        false
                    }
                });
                self.dock_saved = Some(was);
                if !was {
                    spawn_apply(true);
                }
            }
        } else if let Some(was) = self.dock_saved.take() {
            if !was {
                spawn_apply(false);
            }
        }
    }

    fn dock_bar(&mut self, d1: (i32, i32, u32, u32)) -> Option<RawWin> {
        let (dx, dy, dw, dh) = (d1.0 as f64, d1.1 as f64, d1.2 as f64, d1.3 as f64);
        // Find Dock's full-screen layer-20 CGWindow on display 1 to get its locale-independent PID and stable wid.
        let raws = self.windows();
        let dock_win = raws.iter().find(|r| {
            r.layer == 20 && r.alpha > 0.0 && r.x < dx + dw && r.x + r.w > dx && r.y < dy + dh && r.y + r.h > dy
        })?;
        unsafe {
            let app = Owned(AXUIElementCreateApplication(dock_win.pid));
            let mut children: Ref = std::ptr::null();
            let k_children = CfStr::new("AXChildren");
            if AXUIElementCopyAttributeValue(app.0, k_children.0, &mut children) != 0 || children.is_null() {
                return None;
            }
            let children = Owned(children);
            let k_role = CfStr::new("AXRole");
            let k_pos = CfStr::new("AXPosition");
            let k_size = CfStr::new("AXSize");
            let n = CFArrayGetCount(children.0);
            for i in 0..n {
                let el = CFArrayGetValueAtIndex(children.0, i);
                let mut role_ref: Ref = std::ptr::null();
                if AXUIElementCopyAttributeValue(el, k_role.0, &mut role_ref) != 0 || role_ref.is_null() {
                    continue;
                }
                let role_owned = Owned(role_ref);
                if string(role_owned.0) != "AXList" {
                    continue;
                }
                let (mut p, mut s) = (CGPoint::default(), CGSize::default());
                let (mut pv, mut sv): (Ref, Ref) = (std::ptr::null(), std::ptr::null());
                let ok_p = AXUIElementCopyAttributeValue(el, k_pos.0, &mut pv) == 0 && !pv.is_null();
                if ok_p {
                    AXValueGetValue(pv, AX_POINT, &mut p as *mut CGPoint as *mut c_void);
                    CFRelease(pv);
                }
                let ok_s = AXUIElementCopyAttributeValue(el, k_size.0, &mut sv) == 0 && !sv.is_null();
                if ok_s {
                    AXValueGetValue(sv, AX_SIZE, &mut s as *mut CGSize as *mut c_void);
                    CFRelease(sv);
                }
                if !ok_p || !ok_s || s.width < 12.0 || s.height < 12.0 {
                    continue;
                }
                // Include a small margin around the icon list so the macOS Tahoe Dock glass pill bezel isn't clipped.
                let pad = 8.0;
                let x0 = (p.x - pad).max(dx);
                let y0 = (p.y - pad).max(dy);
                let x1 = (p.x + s.width + pad).min(dx + dw);
                let y1 = (p.y + s.height + pad).min(dy + dh);
                if x1 - x0 < 12.0 || y1 - y0 < 12.0 {
                    return None;
                }
                return Some(RawWin {
                    wid: dock_win.wid,
                    pid: dock_win.pid,
                    layer: 20,
                    x: x0,
                    y: y0,
                    w: x1 - x0,
                    h: y1 - y0,
                    alpha: 1.0,
                    owner: dock_win.owner.clone(),
                    title: "Dock".into(),
                });
            }
        }
        None
    }

    fn set_display1_mode(&mut self, w: u32, h: u32) -> Result<(u32, u32), String> {
        let w = w & !7;
        let h = h & !1;
        // Guard against back-to-back hotplug connect-change interrupts colliding with WindowServer's deferred
        // CGXRestoreDisplayConfiguration timer (which can otherwise assert in MPRebuildDevice).
        if let Some(prev) = self.last_resize {
            while prev.elapsed() < Duration::from_millis(400) {
                pump(Duration::from_millis(20));
            }
        }

        // Step 1: Register the dynamic custom mode in BeringiaFramebuffer.kext ('BRNG' IOUserClient).
        // The kext marks the custom mode as kDisplayModeDefaultFlag and raises a 20 ms connect-change interrupt,
        // which causes WindowServer to call BeringiaFramebuffer::setDisplayMode(w, h) in ~30-80 ms.
        register_custom_mode_in_kext(w, h)?;

        // Step 2: Pump our CFRunLoop while polling the kext's live active mode (`kBeringiaModeGetInfo`), which is
        // only updated when WindowServer commits `setDisplayMode()`. Never block this thread in `std::thread::sleep`
        // or `Command::output()` without pumping CFRunLoop — this process owns the CGVirtualDisplay, so blocking its
        // run loop during a display reconfiguration deadlocks WindowServer until its 10 s client timeout!
        for _ in 0..25 {
            pump(Duration::from_millis(20));
            if get_active_mode_from_kext().ok() == Some((w, h)) {
                // Give WindowServer's connect-change pass ~150 ms (pumping CFRunLoop) to finish enabling the
                // framebuffer cleanly before arrange() adjusts Display 2's origin.
                for _ in 0..10 {
                    pump(Duration::from_millis(15));
                }
                self.d1 = unsafe { CGMainDisplayID() };
                self.d1_size = Some((w, h));
                self.last_resize = Some(std::time::Instant::now());
                return Ok((w, h));
            }
        }

        // Step 3: Fallback — if WindowServer did not auto-switch (e.g. returning to boot mode), spawn short-lived
        // `--apply-mode W H` and keep pumping our CFRunLoop via `try_wait()` so SkyLight never stalls.
        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let mut last_err = String::new();
        for _attempt in 0..10 {
            let mut child = std::process::Command::new(&exe)
                .args(["--apply-mode", &w.to_string(), &h.to_string()])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .map_err(|e| format!("spawn --apply-mode: {e}"))?;
            let start = std::time::Instant::now();
            let status = loop {
                pump(Duration::from_millis(15));
                if let Some(st) = child.try_wait().map_err(|e| format!("wait --apply-mode: {e}"))? {
                    break st;
                }
                if start.elapsed() > Duration::from_secs(4) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("--apply-mode {w}x{h} timed out"));
                }
            };
            let out = child
                .wait_with_output()
                .map_err(|e| format!("output --apply-mode: {e}"))?;
            if status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let mut parts = stdout.split_whitespace();
                let nw = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(w);
                let nh = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(h);
                self.d1 = unsafe { CGMainDisplayID() };
                self.d1_size = Some((nw, nh));
                self.last_resize = Some(std::time::Instant::now());
                return Ok((nw, nh));
            }
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            last_err = if err.is_empty() {
                format!("--apply-mode {w}x{h} exited with {status}")
            } else {
                err
            };
            if !last_err.contains("did not appear in CoreGraphics mode list") {
                return Err(last_err);
            }
            for _ in 0..5 {
                pump(Duration::from_millis(20));
            }
        }
        Err(last_err)
    }

    fn poll_clipboard(&mut self) -> Option<beringia_displays::proto::Msg> {
        use beringia_displays::proto::Msg;
        objc2::rc::autoreleasepool(|_| unsafe {
            let pb: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb.is_null() {
                return None;
            }
            let count: isize = msg_send![pb, changeCount];
            if count == self.pb_change_count {
                return None;
            }
            self.pb_change_count = count;

            // 1. File URLs (zero-copy BeringiaFS paths when under /Volumes/<Drive>/...)
            let file_type = CfStr::new("public.file-url");
            let items: *mut AnyObject = msg_send![pb, pasteboardItems];
            if !items.is_null() {
                let n: usize = msg_send![items, count];
                let mut paths = Vec::new();
                for i in 0..n {
                    let item: *mut AnyObject = msg_send![items, objectAtIndex: i];
                    let url_str: *mut AnyObject = msg_send![item, stringForType: file_type.0];
                    if !url_str.is_null() {
                        let url: *mut AnyObject = msg_send![class!(NSURL), URLWithString: url_str];
                        if !url.is_null() {
                            let path_ns: *mut AnyObject = msg_send![url, path];
                            if !path_ns.is_null() {
                                let p = string(path_ns.cast());
                                if !p.is_empty() {
                                    paths.push(p);
                                }
                            }
                        }
                    }
                }
                if !paths.is_empty() {
                    return Some(Msg::ClipFiles(paths));
                }
            }

            // 2. PNG image (or TIFF converted to PNG; capped at 12 MiB raw to keep line protocol responsive)
            let png_type = CfStr::new("public.png");
            let mut png_data: *mut AnyObject = msg_send![pb, dataForType: png_type.0];
            if png_data.is_null() {
                let tiff_type = CfStr::new("public.tiff");
                let tiff_data: *mut AnyObject = msg_send![pb, dataForType: tiff_type.0];
                if !tiff_data.is_null() {
                    let tlen: usize = msg_send![tiff_data, length];
                    if tlen > 0 && tlen <= 32 * 1024 * 1024 {
                        let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), imageRepWithData: tiff_data];
                        if !rep.is_null() {
                            let empty: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
                            // NSBitmapImageFileTypePNG = 4
                            png_data = msg_send![rep, representationUsingType: 4usize, properties: empty];
                        }
                    }
                }
            }
            if !png_data.is_null() {
                let len: usize = msg_send![png_data, length];
                if len > 0 && len <= 12 * 1024 * 1024 {
                    let b64_ns: *mut AnyObject = msg_send![png_data, base64EncodedStringWithOptions: 0usize];
                    if !b64_ns.is_null() {
                        let b64 = string(b64_ns.cast());
                        if !b64.is_empty() {
                            return Some(Msg::ClipImage(b64));
                        }
                    }
                }
            }

            // 3. UTF-8 plain text (capped at 4 MiB)
            let str_type = CfStr::new("public.utf8-plain-text");
            let text_ns: *mut AnyObject = msg_send![pb, stringForType: str_type.0];
            if !text_ns.is_null() {
                let text = string(text_ns.cast());
                if !text.is_empty() && text.len() <= 4 * 1024 * 1024 {
                    return Some(Msg::ClipText(text));
                }
            }
            None
        })
    }

    fn set_clipboard(&mut self, msg: &beringia_displays::proto::Msg) -> Result<(), String> {
        use beringia_displays::proto::Msg;
        objc2::rc::autoreleasepool(|_| unsafe {
            let pb: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb.is_null() {
                return Err("NSPasteboard.generalPasteboard is nil".into());
            }
            match msg {
                Msg::ClipText(text) => {
                    let _: isize = msg_send![pb, clearContents];
                    let val = CfStr::new(text);
                    let kind = CfStr::new("public.utf8-plain-text");
                    let _: bool = msg_send![pb, setString: val.0, forType: kind.0];
                }
                Msg::ClipImage(b64) => {
                    let b64_cf = CfStr::new(b64);
                    let data: *mut AnyObject = msg_send![class!(NSData), alloc];
                    let data: *mut AnyObject = msg_send![data, initWithBase64EncodedString: b64_cf.0, options: 0usize];
                    if data.is_null() {
                        return Err("invalid base64 PNG clipboard image".into());
                    }
                    let _: isize = msg_send![pb, clearContents];
                    let kind = CfStr::new("public.png");
                    let _: bool = msg_send![pb, setData: data, forType: kind.0];
                    objc2::ffi::objc_release(data.cast());
                }
                Msg::ClipFiles(paths) => {
                    let arr: *mut AnyObject = msg_send![class!(NSMutableArray), arrayWithCapacity: paths.len()];
                    for p in paths {
                        let p_cf = CfStr::new(p);
                        let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: p_cf.0];
                        if !url.is_null() {
                            let _: () = msg_send![arr, addObject: url];
                        }
                    }
                    let _: isize = msg_send![pb, clearContents];
                    let _: bool = msg_send![pb, writeObjects: arr];
                }
                _ => return Ok(()),
            }
            // Record our own write so poll_clipboard does not echo it back to Windows.
            self.pb_change_count = msg_send![pb, changeCount];
            Ok(())
        })
    }

    fn inject_text(&mut self, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        // When Windows IME actively injects text, ensure macOS is on an ASCII-capable input source (e.g. ABC/U.S.)
        // so an accidentally-active macOS CJK IME cannot collide when the user switches Windows IME back to English.
        ensure_ascii_input_source();
        // Zero-TCC CJK/Emoji IME injection: save current pasteboard text, stage UTF-8 text, post Cmd+V, wait for the
        // focused macOS app to consume NSPasteboard, then restore the previous pasteboard without echoing to Windows.
        objc2::rc::autoreleasepool(|_| unsafe {
            let pb: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb.is_null() {
                return Err("NSPasteboard unavailable".into());
            }
            let kind = CfStr::new("public.utf8-plain-text");
            let prev_ns: *mut AnyObject = msg_send![pb, stringForType: kind.0];
            let prev = if prev_ns.is_null() {
                None
            } else {
                Some(string(prev_ns.cast()))
            };
            let _: isize = msg_send![pb, clearContents];
            let val = CfStr::new(text);
            let _: bool = msg_send![pb, setString: val.0, forType: kind.0];
            self.pb_change_count = msg_send![pb, changeCount];

            // Virtual key 9 = 'v' on US ANSI layout; kCGEventFlagMaskCommand = 1 << 20
            const KEY_V: u16 = 9;
            const CMD_MASK: u64 = 1 << 20;
            let down = Owned(CGEventCreateKeyboardEvent(std::ptr::null(), KEY_V, true));
            let up = Owned(CGEventCreateKeyboardEvent(std::ptr::null(), KEY_V, false));
            if !down.0.is_null() && !up.0.is_null() {
                CGEventSetFlags(down.0, CMD_MASK);
                CGEventSetFlags(up.0, CMD_MASK);
                CGEventPost(HID_TAP, down.0);
                CGEventPost(HID_TAP, up.0);
            }
            std::thread::sleep(Duration::from_millis(80));
            if let Some(prev_text) = prev {
                let _: isize = msg_send![pb, clearContents];
                let prev_cf = CfStr::new(&prev_text);
                let _: bool = msg_send![pb, setString: prev_cf.0, forType: kind.0];
                self.pb_change_count = msg_send![pb, changeCount];
            }
            Ok(())
        })
    }

    fn drop_files(&mut self, x: f64, y: f64, paths: &[String]) -> Result<(), String> {
        use std::process::Command;
        if paths.is_empty() {
            return Ok(());
        }
        // Hit-test the frontmost layer-0 window at global point (x, y).
        let target = self
            .windows()
            .into_iter()
            .find(|w| w.layer == 0 && w.alpha > 0.0 && x >= w.x && x < w.x + w.w && y >= w.y && y < w.y + w.h);
        let owner = target.as_ref().map(|w| w.owner.as_str()).unwrap_or("Finder");

        if owner.eq_ignore_ascii_case("Finder") || target.is_none() {
            // Query front Finder window's POSIX folder path (falling back to ~/Desktop).
            let dest = Command::new("/usr/bin/osascript")
                .args([
                    "-e",
                    "tell application \"Finder\" to POSIX path of (target of front window as alias)",
                ])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty() && std::path::Path::new(s).is_dir())
                .unwrap_or_else(|| {
                    std::env::var("HOME")
                        .map(|h| format!("{h}/Desktop"))
                        .unwrap_or_else(|_| "/tmp".into())
                });
            for src in paths {
                let _ = Command::new("/bin/cp").args(["-R", src, &dest]).status();
            }
            return Ok(());
        }

        // Non-Finder app under drop point: open the BeringiaFS paths directly in that app.
        let mut cmd = Command::new("/usr/bin/open");
        cmd.args(["-a", owner]);
        for p in paths {
            cmd.arg(p);
        }
        let st = cmd.status().map_err(|e| format!("open -a {owner}: {e}"))?;
        if !st.success() {
            return Err(format!("open -a {owner} exited {st}"));
        }
        Ok(())
    }

    fn set_ime_lock_ascii(&mut self, lock: bool) {
        self.ime_lock_ascii = lock;
        if lock {
            ensure_ascii_input_source();
        }
    }

    fn enforce_ime_lock(&mut self) {
        if self.ime_lock_ascii {
            ensure_ascii_input_source();
        }
    }

    fn app_icon(&mut self, pid: i32) -> Option<String> {
        running_app_icon_png_b64(pid, 64)
    }
}

/// Check whether an encoded PNG contains at least 16 visibly non-transparent pixels (`alpha > 8`).
/// Rejects dummy all-transparent `.icns` placeholders shipped by macOS Tahoe apps like `Books.app`.
pub fn png_has_visible_pixels(png: &[u8]) -> bool {
    if png.len() < 32 {
        return false;
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        let data: *mut AnyObject = msg_send![
            class!(NSData),
            dataWithBytes: png.as_ptr() as *const c_void,
            length: png.len()
        ];
        if data.is_null() {
            return false;
        }
        let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), imageRepWithData: data];
        if rep.is_null() {
            return false;
        }
        let has_alpha: bool = msg_send![rep, hasAlpha];
        if !has_alpha {
            return true;
        }
        let w: isize = msg_send![rep, pixelsWide];
        let h: isize = msg_send![rep, pixelsHigh];
        let spp: isize = msg_send![rep, samplesPerPixel];
        let bps: isize = msg_send![rep, bitsPerSample];
        let bpr: isize = msg_send![rep, bytesPerRow];
        let ptr: *const u8 = msg_send![rep, bitmapData];
        if w <= 0 || h <= 0 || spp < 4 || bps != 8 || bpr <= 0 || ptr.is_null() {
            return png.len() >= 2000;
        }
        let step_x = (w / 32).max(1) as usize;
        let step_y = (h / 32).max(1) as usize;
        let mut visible = 0usize;
        let mut y = 0usize;
        while y < h as usize {
            let row = ptr.add(y * bpr as usize);
            let mut x = 0usize;
            while x < w as usize {
                let a = *row.add(x * spp as usize + (spp as usize - 1));
                if a > 8 {
                    visible += 1;
                    if visible >= 16 {
                        return true;
                    }
                }
                x += step_x;
            }
            y += step_y;
        }
        false
    })
}

/// Render an `NSImage` into a square `size x size` RGBA PNG byte buffer (returning `None` if blank).
unsafe fn render_nsimage_to_png(img: *mut AnyObject, size: u32) -> Option<Vec<u8>> {
    if img.is_null() {
        return None;
    }
    let sz = size.clamp(16, 256) as isize;
    let cs = CfStr::new("NSCalibratedRGBColorSpace");
    let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), alloc];
    let rep: *mut AnyObject = msg_send![
        rep,
        initWithBitmapDataPlanes: std::ptr::null_mut::<*mut u8>(),
        pixelsWide: sz,
        pixelsHigh: sz,
        bitsPerSample: 8isize,
        samplesPerPixel: 4isize,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: cs.0,
        bytesPerRow: 0isize,
        bitsPerPixel: 0isize
    ];
    if rep.is_null() {
        return None;
    }
    let target_size = CGSize {
        width: sz as f64,
        height: sz as f64,
    };
    let _: () = msg_send![rep, setSize: target_size];
    let ctx: *mut AnyObject = msg_send![class!(NSGraphicsContext), graphicsContextWithBitmapImageRep: rep];
    if ctx.is_null() {
        objc2::ffi::objc_release(rep.cast());
        return None;
    }
    let _: () = msg_send![class!(NSGraphicsContext), saveGraphicsState];
    let _: () = msg_send![class!(NSGraphicsContext), setCurrentContext: ctx];
    // NSImageInterpolationHigh = 3
    let _: () = msg_send![ctx, setImageInterpolation: 3usize];
    let dst = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: target_size,
    };
    let src = CGRect::default();
    // NSCompositingOperationCopy = 1
    let _: () = msg_send![img, drawInRect: dst, fromRect: src, operation: 1usize, fraction: 1.0f64];
    let _: () = msg_send![ctx, flushGraphics];
    let _: () = msg_send![class!(NSGraphicsContext), restoreGraphicsState];

    let empty: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
    // NSBitmapImageFileTypePNG = 4
    let png_data: *mut AnyObject = msg_send![rep, representationUsingType: 4usize, properties: empty];
    objc2::ffi::objc_release(rep.cast());
    if png_data.is_null() {
        return None;
    }
    let len: usize = msg_send![png_data, length];
    if len == 0 || len > 4 * 1024 * 1024 {
        return None;
    }
    let bytes_ptr: *const u8 = msg_send![png_data, bytes];
    if bytes_ptr.is_null() {
        return None;
    }
    let out = std::slice::from_raw_parts(bytes_ptr, len).to_vec();
    png_has_visible_pixels(&out).then_some(out)
}

/// Extract a rendered app icon from `<app_path>/Contents/Resources/Assets.car` via macOS `CoreUI.framework`'s
/// `CUICatalog` (`CUINamedImage`), working both in root CLI exec and inside the Aqua GUI session. Essential for
/// macOS Tahoe apps like `Books.app` whose legacy `.icns` is an all-transparent dummy placeholder.
pub fn extract_assets_car_icon_png(app_path: &str, icon_name: &str, size: u32) -> Option<Vec<u8>> {
    let car_path = format!("{app_path}/Contents/Resources/Assets.car");
    if !std::path::Path::new(&car_path).is_file() {
        return None;
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        let fw_path = CfStr::new("/System/Library/PrivateFrameworks/CoreUI.framework");
        let bundle: *mut AnyObject = msg_send![class!(NSBundle), bundleWithPath: fw_path.0];
        if !bundle.is_null() {
            let _: bool = msg_send![bundle, load];
        }
        let Some(cui_cls) = objc2::runtime::AnyClass::get(c"CUICatalog") else {
            return None;
        };
        let Some(named_img_cls) = objc2::runtime::AnyClass::get(c"CUINamedImage") else {
            return None;
        };
        let car_cf = CfStr::new(&car_path);
        let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: car_cf.0];
        if url.is_null() {
            return None;
        }
        let mut err: *mut AnyObject = std::ptr::null_mut();
        let cat_alloc: *mut AnyObject = msg_send![cui_cls, alloc];
        let cat: *mut AnyObject = msg_send![cat_alloc, initWithURL: url, error: &mut err];
        if cat.is_null() {
            return None;
        }
        let mut names = Vec::new();
        if !icon_name.is_empty() {
            names.push(icon_name);
        }
        if icon_name != "AppIcon" {
            names.push("AppIcon");
        }
        let mut chosen_cg: *mut c_void = std::ptr::null_mut();
        let mut chosen_w: f64 = 0.0;
        for name in names {
            let nm = CfStr::new(name);
            let imgs: *mut AnyObject = msg_send![cat, imagesWithName: nm.0];
            if imgs.is_null() {
                continue;
            }
            let cnt: usize = msg_send![imgs, count];
            for i in 0..cnt {
                let obj: *mut AnyObject = msg_send![imgs, objectAtIndex: i];
                if obj.is_null() {
                    continue;
                }
                let is_named: bool = msg_send![obj, isKindOfClass: named_img_cls];
                if !is_named {
                    continue;
                }
                let cg: *mut c_void = msg_send![obj, image];
                if cg.is_null() {
                    continue;
                }
                let sz: CGSize = msg_send![obj, size];
                if chosen_cg.is_null() || sz.width > chosen_w {
                    chosen_cg = cg;
                    chosen_w = sz.width;
                }
            }
            if !chosen_cg.is_null() {
                break;
            }
        }
        let res = if !chosen_cg.is_null() {
            let sz_f = size.clamp(16, 256) as f64;
            let ns_alloc: *mut AnyObject = msg_send![class!(NSImage), alloc];
            let ns_img: *mut AnyObject =
                msg_send![ns_alloc, initWithCGImage: chosen_cg, size: CGSize { width: sz_f, height: sz_f }];
            let png = render_nsimage_to_png(ns_img, size);
            if !ns_img.is_null() {
                objc2::ffi::objc_release(ns_img.cast());
            }
            png
        } else {
            None
        };
        objc2::ffi::objc_release(cat.cast());
        res
    })
}

/// Render the macOS icon of an `.app` bundle via `NSWorkspace.iconForFile:` (returning `None` if blank).
pub fn app_icon_png_b64(app_path: &str, size: u32) -> Option<String> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if ws.is_null() {
            return None;
        }
        let path_cf = CfStr::new(app_path);
        let img: *mut AnyObject = msg_send![ws, iconForFile: path_cf.0];
        let png = render_nsimage_to_png(img, size)?;
        png_to_b64(&png)
    })
}

/// Render a crisp 64x64 RGBA PNG (base64) for the running macOS app owning `pid` (trying `Assets.car` / `.icns`
/// bundle resources and `NSRunningApplication.icon` so every detached macOS window gets its own Windows taskbar icon).
pub fn running_app_icon_png_b64(pid: i32, size: u32) -> Option<String> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let app: *mut AnyObject =
            msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
        if app.is_null() {
            return None;
        }
        // 1. Try NSRunningApplication.icon directly inside the live Aqua GUI session (fast, covers Tahoe Liquid Glass
        //    icons, Assets.car apps like Books, and third-party Electron/Chrome/VS Code apps uniformly).
        let img: *mut AnyObject = msg_send![app, icon];
        if let Some(png) = render_nsimage_to_png(img, size) {
            return png_to_b64(&png);
        }
        // 2. Fallback to Assets.car via bundleURL.path if NSRunningApplication.icon was empty.
        let url: *mut AnyObject = msg_send![app, bundleURL];
        if !url.is_null() {
            let p_ns: *mut AnyObject = msg_send![url, path];
            if !p_ns.is_null() {
                let bundle_path = string(p_ns.cast());
                if let Some(png) = extract_assets_car_icon_png(&bundle_path, "AppIcon", size) {
                    return png_to_b64(&png);
                }
            }
        }
        None
    })
}

unsafe fn png_to_b64(png: &[u8]) -> Option<String> {
    let data: *mut AnyObject = msg_send![
        class!(NSData),
        dataWithBytes: png.as_ptr() as *const c_void,
        length: png.len()
    ];
    if data.is_null() {
        return None;
    }
    let b64_ns: *mut AnyObject = msg_send![data, base64EncodedStringWithOptions: 0usize];
    if b64_ns.is_null() {
        return None;
    }
    let b64 = string(b64_ns.cast());
    (!b64.is_empty()).then_some(b64)
}

/// Read the active macOS console user's preferred `AppleLanguages` (e.g. `["zh-Hans-CN", "en-US"]`) in-process via
/// Foundation `NSDictionary` (zero subprocesses, works when invoked as root via `beringia exec`).
pub fn console_user_languages() -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let mut plist_paths: Vec<String> = Vec::new();
    if let Ok(meta) = std::fs::metadata("/dev/console") {
        let uid = meta.uid();
        if uid >= 500 {
            unsafe {
                let pw = libc::getpwuid(uid);
                if !pw.is_null() && !(*pw).pw_dir.is_null() {
                    if let Ok(home) = std::ffi::CStr::from_ptr((*pw).pw_dir).to_str() {
                        plist_paths.push(format!("{home}/Library/Preferences/.GlobalPreferences.plist"));
                    }
                }
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let cand = format!("{home}/Library/Preferences/.GlobalPreferences.plist");
        if !plist_paths.contains(&cand) {
            plist_paths.push(cand);
        }
    }
    plist_paths.push("/Library/Preferences/.GlobalPreferences.plist".into());

    objc2::rc::autoreleasepool(|_| unsafe {
        let key = CfStr::new("AppleLanguages");
        for path in plist_paths {
            let p_cf = CfStr::new(&path);
            let dict: *mut AnyObject = msg_send![class!(NSDictionary), dictionaryWithContentsOfFile: p_cf.0];
            if dict.is_null() {
                continue;
            }
            let arr: *mut AnyObject = msg_send![dict, objectForKey: key.0];
            if arr.is_null() {
                continue;
            }
            let is_arr: bool = msg_send![arr, isKindOfClass: class!(NSArray)];
            if !is_arr {
                continue;
            }
            let cnt: usize = msg_send![arr, count];
            let mut langs = Vec::new();
            for i in 0..cnt {
                let item: *mut AnyObject = msg_send![arr, objectAtIndex: i];
                if !item.is_null() {
                    let is_str: bool = msg_send![item, isKindOfClass: class!(NSString)];
                    if is_str {
                        let s = string(item.cast());
                        if !s.is_empty() {
                            langs.push(s);
                        }
                    }
                }
            }
            if !langs.is_empty() {
                return langs;
            }
        }
        Vec::new()
    })
}

/// Resolve the localized macOS display name of an `.app` bundle for the given ordered locale candidate keys
/// (e.g. `["zh_CN", "zh-Hans", "zh"]`) by reading `Contents/Resources/InfoPlist.loctable` and
/// `Contents/Resources/<lang>.lproj/InfoPlist.strings` in-process via Foundation `NSDictionary`.
pub fn localized_app_name(bundle_path: &str, locale_candidates: &[String]) -> Option<String> {
    if locale_candidates.is_empty() {
        return None;
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        let k_disp = CfStr::new("CFBundleDisplayName");
        let k_name = CfStr::new("CFBundleName");
        let read_name = |dict: *mut AnyObject| -> Option<String> {
            if dict.is_null() {
                return None;
            }
            let is_dict: bool = msg_send![dict, isKindOfClass: class!(NSDictionary)];
            if !is_dict {
                return None;
            }
            for k in [k_disp.0, k_name.0] {
                let v: *mut AnyObject = msg_send![dict, objectForKey: k];
                if !v.is_null() {
                    let is_str: bool = msg_send![v, isKindOfClass: class!(NSString)];
                    if is_str {
                        let s = string(v.cast());
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            return Some(trimmed.to_string());
                        }
                    }
                }
            }
            None
        };

        // 1. Modern macOS compiled InfoPlist.loctable (Books, Calculator, Notes, System Settings, Safari, etc.)
        let loctable = format!("{bundle_path}/Contents/Resources/InfoPlist.loctable");
        if std::path::Path::new(&loctable).is_file() {
            let p_cf = CfStr::new(&loctable);
            let root: *mut AnyObject = msg_send![class!(NSDictionary), dictionaryWithContentsOfFile: p_cf.0];
            if !root.is_null() {
                for loc in locale_candidates {
                    let l_cf = CfStr::new(loc);
                    let sub: *mut AnyObject = msg_send![root, objectForKey: l_cf.0];
                    if let Some(name) = read_name(sub) {
                        return Some(name);
                    }
                }
            }
        }

        // 2. Classic <lang>.lproj/InfoPlist.strings (third-party & older macOS apps)
        for loc in locale_candidates {
            let strings_path = format!("{bundle_path}/Contents/Resources/{loc}.lproj/InfoPlist.strings");
            if !std::path::Path::new(&strings_path).is_file() {
                continue;
            }
            let p_cf = CfStr::new(&strings_path);
            let dict: *mut AnyObject = msg_send![class!(NSDictionary), dictionaryWithContentsOfFile: p_cf.0];
            if let Some(name) = read_name(dict) {
                return Some(name);
            }
        }
        None
    })
}

/// Switch macOS to its current ASCII-capable keyboard layout (e.g. ABC/U.S.) if the active layout is non-ASCII
/// (e.g. macOS Pinyin), avoiding dual-IME conflict when the user is actively typing through the Windows host IME.
fn ensure_ascii_input_source() {
    unsafe {
        let cur = Owned(TISCopyCurrentKeyboardInputSource());
        if cur.0.is_null() {
            return;
        }
        let is_ascii = TISGetInputSourceProperty(cur.0, kTISPropertyInputSourceIsASCIICapable);
        if is_ascii == kCFBooleanTrue {
            return;
        }
        let ascii = Owned(TISCopyCurrentASCIICapableKeyboardInputSource());
        if !ascii.0.is_null() {
            let _ = TISSelectInputSource(ascii.0);
        }
    }
}

fn get_active_mode_from_kext() -> Result<(u32, u32), String> {
    const MODE_CLIENT_TYPE: u32 = 0x4252_4E47; // 'BRNG' (BeringiaFramebuffer.cpp)
    const SEL_GET_INFO: u32 = 1;
    unsafe {
        let matching = IOServiceMatching(c"BeringiaAppleParavirtFramebuffer".as_ptr());
        if matching.is_null() {
            return Err("IOServiceMatching(BeringiaAppleParavirtFramebuffer) failed".into());
        }
        let svc = IOServiceGetMatchingService(0, matching);
        if svc == 0 {
            return Err("BeringiaAppleParavirtFramebuffer service not found".into());
        }
        let mut conn: u32 = 0;
        let kr = IOServiceOpen(svc, mach_task_self_, MODE_CLIENT_TYPE, &mut conn);
        IOObjectRelease(svc);
        if kr != 0 {
            return Err(format!("IOServiceOpen('BRNG') failed: {kr:#x}"));
        }
        let mut output = [0u64; 3];
        let mut out_cnt = output.len() as u32;
        let kr2 = IOConnectCallScalarMethod(
            conn,
            SEL_GET_INFO,
            std::ptr::null(),
            0,
            output.as_mut_ptr(),
            &mut out_cnt,
        );
        IOServiceClose(conn);
        if kr2 != 0 || out_cnt < 2 {
            return Err(format!("BeringiaFramebuffer getInfo failed: {kr2:#x}"));
        }
        Ok((output[0] as u32, output[1] as u32))
    }
}

fn register_custom_mode_in_kext(w: u32, h: u32) -> Result<(), String> {
    const MODE_CLIENT_TYPE: u32 = 0x4252_4E47; // 'BRNG' (BeringiaFramebuffer.cpp)
    const SEL_SET_CUSTOM: u32 = 0;
    unsafe {
        let matching = IOServiceMatching(c"BeringiaAppleParavirtFramebuffer".as_ptr());
        if matching.is_null() {
            return Err("IOServiceMatching(BeringiaAppleParavirtFramebuffer) failed".into());
        }
        let svc = IOServiceGetMatchingService(0, matching);
        if svc == 0 {
            return Err("BeringiaAppleParavirtFramebuffer service not found".into());
        }
        let mut conn: u32 = 0;
        let kr = IOServiceOpen(svc, mach_task_self_, MODE_CLIENT_TYPE, &mut conn);
        IOObjectRelease(svc);
        if kr != 0 {
            return Err(format!("IOServiceOpen('BRNG') failed: {kr:#x}"));
        }
        let input = [w as u64, h as u64];
        let kr2 = IOConnectCallScalarMethod(
            conn,
            SEL_SET_CUSTOM,
            input.as_ptr(),
            2,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        IOServiceClose(conn);
        if kr2 != 0 {
            return Err(format!("BeringiaFramebuffer setCustomMode({w}x{h}) failed: {kr2:#x}"));
        }
    }
    Ok(())
}

/// Short-lived helper entry point (`--apply-mode W H`): polls CoreGraphics with a fresh SkyLight connection until the
/// kext's custom mode appears, commits it for the session, and returns the resulting Display 1 dimensions.
pub fn apply_display1_mode(w: u32, h: u32) -> Result<(u32, u32), String> {
    let find_mode = |d1: u32| -> Option<Owned> {
        unsafe {
            let modes = CGDisplayCopyAllDisplayModes(d1, std::ptr::null());
            if modes.is_null() {
                return None;
            }
            let modes = Owned(modes);
            let n = CFArrayGetCount(modes.0);
            for i in 0..n {
                let m = CFArrayGetValueAtIndex(modes.0, i);
                if m.is_null() {
                    continue;
                }
                let mw = CGDisplayModeGetWidth(m) as u32;
                let mh = CGDisplayModeGetHeight(m) as u32;
                let pw = CGDisplayModeGetPixelWidth(m) as u32;
                let ph = CGDisplayModeGetPixelHeight(m) as u32;
                if (mw == w && mh == h) || (pw == w && ph == h) {
                    extern "C" {
                        fn CFRetain(o: Ref) -> Ref;
                    }
                    return Some(Owned(CFRetain(m)));
                }
            }
            None
        }
    };

    let d1 = unsafe { CGMainDisplayID() };
    let cur = unsafe { CGDisplayBounds(d1) };
    let (cw, ch) = (cur.size.width.round() as u32, cur.size.height.round() as u32);
    if cw == w && ch == h {
        return Ok((cw, ch));
    }
    let Some(mode) = find_mode(d1) else {
        return Err(format!("mode {w}x{h} did not appear in CoreGraphics mode list"));
    };

    unsafe {
        let mut cfg: *mut c_void = std::ptr::null_mut();
        let e = CGBeginDisplayConfiguration(&mut cfg);
        if e != 0 {
            return Err(format!("CGBeginDisplayConfiguration: CGError {e}"));
        }
        let e = CGConfigureDisplayWithDisplayMode(cfg, d1, mode.0, std::ptr::null());
        if e != 0 {
            CGCancelDisplayConfiguration(cfg);
            return Err(format!("CGConfigureDisplayWithDisplayMode({w}x{h}): CGError {e}"));
        }
        let e = CGCompleteDisplayConfiguration(cfg, CONFIGURE_FOR_SESSION);
        if e != 0 {
            return Err(format!("CGCompleteDisplayConfiguration: CGError {e}"));
        }
    }
    std::thread::sleep(Duration::from_millis(50));
    let b = unsafe { CGDisplayBounds(d1) };
    Ok((b.size.width as u32, b.size.height as u32))
}

impl Mac {
    fn wheel(&mut self, dx: i32, dy: i32) {
        // kCGScrollEventUnitLine (1), two wheels: vertical first
        unsafe {
            let e = Owned(CGEventCreateScrollWheelEvent(std::ptr::null(), 1, 2, dy, dx));
            if !e.0.is_null() {
                CGEventPost(HID_TAP, e.0);
            }
        }
    }
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: i32) {
    STOP.store(true, Ordering::SeqCst);
}

pub fn run() -> ExitCode {
    unsafe {
        let _: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication]; // a window server connection
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
    }
    let d1 = unsafe { CGMainDisplayID() };
    println!(
        "beringia-displays-agent: pid {}, AX trusted {}, display 1 0x{d1:x}",
        std::process::id(),
        unsafe { AXIsProcessTrusted() }
    );
    let mut srv = match server::listen(std::path::Path::new(crate::SOCKET)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("beringia-displays-agent: {}: {e}", crate::SOCKET);
            return ExitCode::from(1);
        }
    };
    let pb_change_count: isize = unsafe {
        let pb: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
        if pb.is_null() {
            0
        } else {
            msg_send![pb, changeCount]
        }
    };
    let mut agent = Agent::new(Mac {
        d1,
        d1_size: None,
        last_resize: None,
        vd: std::ptr::null_mut(),
        vd_queue: std::ptr::null_mut(),
        max: (0, 0),
        dock_saved: None,
        pb_change_count,
        ime_lock_ascii: false,
    });
    server::run(&mut srv, &mut agent, &STOP, Duration::from_millis(100), pump, |l| {
        println!("beringia-displays-agent: {l}")
    });
    agent.on_idle();
    let _ = std::fs::remove_file(crate::SOCKET);
    let _ = std::fs::remove_file(crate::DISPLAY_FILE);
    println!("beringia-displays-agent: gone");
    ExitCode::SUCCESS
}
