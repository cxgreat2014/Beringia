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
    fn CFStringGetCString(s: Ref, buf: *mut c_char, len: isize, enc: u32) -> bool;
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
    fn CGBeginDisplayConfiguration(cfg: *mut *mut c_void) -> i32;
    fn CGConfigureDisplayOrigin(cfg: *mut c_void, id: u32, x: i32, y: i32) -> i32;
    fn CGCompleteDisplayConfiguration(cfg: *mut c_void, option: u32) -> i32;
    fn CGCancelDisplayConfiguration(cfg: *mut c_void) -> i32;
    fn CGWindowListCopyWindowInfo(option: u32, relative: u32) -> Ref;
    fn CGRectMakeWithDictionaryRepresentation(d: Ref, r: *mut CGRect) -> bool;
    fn CGEventCreateMouseEvent(source: Ref, t: u32, p: CGPoint, button: u32) -> Ref;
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

extern "C" {
    static _dispatch_main_q: u8; // dispatch_get_main_queue()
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

unsafe fn string(s: Ref) -> String {
    if s.is_null() {
        return String::new();
    }
    let mut buf = [0 as c_char; 1024];
    if CFStringGetCString(s, buf.as_mut_ptr(), buf.len() as isize, UTF8) {
        CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
    } else {
        String::new()
    }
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
    unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, d.as_secs_f64(), false) };
}

pub struct Mac {
    d1: u32,
    vd: *mut AnyObject,
    max: (u32, u32),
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
                let q = &_dispatch_main_q as *const u8 as *mut AnyObject;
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
        let b = unsafe { CGDisplayBounds(self.d1) };
        (b.size.width as u32, b.size.height as u32)
    }

    fn arrange(&mut self, a: &Arrangement) -> Result<(u32, i32, i32), String> {
        self.virtual_display(a.d2_w, a.d2_h)?;
        pump(Duration::from_millis(300)); // the new display's mode settles (1x1 right after applySettings)
        let id = self.vd_id();
        unsafe {
            let mut cfg: *mut c_void = std::ptr::null_mut();
            let e = CGBeginDisplayConfiguration(&mut cfg);
            if e != 0 {
                return Err(format!("CGBeginDisplayConfiguration {e}"));
            }
            for (d, x, y) in [(self.d1, a.d1_x, a.d1_y), (id, a.d2_x, a.d2_y)] {
                let e = CGConfigureDisplayOrigin(cfg, d, x, y);
                if e != 0 {
                    CGCancelDisplayConfiguration(cfg);
                    return Err(format!("CGConfigureDisplayOrigin 0x{d:x} {x},{y}: {e}"));
                }
            }
            let e = CGCompleteDisplayConfiguration(cfg, CONFIGURE_FOR_SESSION);
            if e != 0 {
                return Err(format!("CGCompleteDisplayConfiguration {e}"));
            }
        }
        pump(Duration::from_millis(200));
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
    let mut agent = Agent::new(Mac {
        d1,
        vd: std::ptr::null_mut(),
        max: (0, 0),
    });
    server::run(&mut srv, &mut agent, &STOP, Duration::from_millis(100), pump, |l| {
        println!("beringia-displays-agent: {l}")
    });
    let _ = std::fs::remove_file(crate::SOCKET);
    let _ = std::fs::remove_file(crate::DISPLAY_FILE);
    println!("beringia-displays-agent: gone");
    ExitCode::SUCCESS
}
