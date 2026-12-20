// SPDX-License-Identifier: GPL-2.0-only
//! redwindow: borderless 640x400 red-with-green-inner test window with optional Core Animation square and timed
//! resize/hide/show/close events. Replaces tools/macos/redwindow.m.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("redwindow: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
mod macos {
    use beringia_guest_probes::mac::*;
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, NSObject};
    use objc2::{class, define_class, msg_send, AnyThread};
    use std::ffi::c_void;
    use std::io::Write;
    use std::ptr;

    const NS_SCREEN_SAVER_WINDOW_LEVEL: isize = 1000;
    const NS_WINDOW_STYLE_BORDERLESS: usize = 0;
    const NS_BACKING_STORE_BUFFERED: usize = 2;
    const NS_APP_ACTIVATION_POLICY_ACCESSORY: isize = 1;
    const KCG_WINDOW_LIST_INCLUDING_WINDOW: u32 = 1 << 3;
    const DISPATCH_TIME_NOW: u64 = 0;
    const NSEC_PER_SEC: i64 = 1_000_000_000;

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {
        fn NSRectFill(rect: CGRect);
    }

    #[link(name = "QuartzCore", kind = "framework")]
    extern "C" {
        static kCAMediaTimingFunctionLinear: Ref;
    }

    #[link(name = "Foundation", kind = "framework")]
    extern "C" {}

    extern "C" {
        static _dispatch_main_q: u8;
        fn dispatch_time(when: u64, delta: i64) -> u64;
        fn dispatch_after(when: u64, queue: *const c_void, block: *const c_void);
    }

    define_class!(
        #[unsafe(super(NSObject))]
        struct DummyBase;
    );

    // Subclass NSView dynamically at runtime isn't even needed if we use NSView via define_class! with super(NSView)?
    // Actually objc2::define_class! requires a typed Rust super class; since we don't import objc2-app-kit here,
    // we can draw the red/green background directly via CALayer sublayers on a plain NSView (or register a tiny
    // NSView subclass via objc_allocateClassPair, matching redwindow.m's exact drawRect:!).
    extern "C" {
        fn objc_allocateClassPair(
            superclass: *const objc2::runtime::AnyClass,
            name: *const std::ffi::c_char,
            extra: usize,
        ) -> *mut objc2::runtime::AnyClass;
        fn class_addMethod(
            cls: *mut objc2::runtime::AnyClass,
            sel: objc2::runtime::Sel,
            imp: *const c_void,
            types: *const std::ffi::c_char,
        ) -> bool;
        fn objc_registerClassPair(cls: *mut objc2::runtime::AnyClass);
    }

    unsafe extern "C" fn brg_draw_rect(this: *mut AnyObject, _cmd: objc2::runtime::Sel, _dirty: CGRect) {
        let bounds: CGRect = msg_send![this, bounds];
        let red: *mut AnyObject =
            msg_send![class!(NSColor), colorWithSRGBRed: 1.0f64, green: 0.0f64, blue: 0.0f64, alpha: 1.0f64];
        let _: () = msg_send![red, setFill];
        NSRectFill(bounds);
        let green: *mut AnyObject =
            msg_send![class!(NSColor), colorWithSRGBRed: 0.0f64, green: 1.0f64, blue: 0.0f64, alpha: 1.0f64];
        let _: () = msg_send![green, setFill];
        let inner = CGRect {
            origin: CGPoint {
                x: bounds.origin.x + 80.0,
                y: bounds.origin.y + 80.0,
            },
            size: CGSize {
                width: bounds.size.width - 160.0,
                height: bounds.size.height - 160.0,
            },
        };
        NSRectFill(inner);
    }

    unsafe fn make_brg_view(frame: CGRect) -> *mut AnyObject {
        let cls = objc_allocateClassPair(class!(NSView), c"BRGView".as_ptr(), 0);
        class_addMethod(
            cls,
            objc2::sel!(drawRect:),
            brg_draw_rect as *const c_void,
            c"v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16".as_ptr(),
        );
        objc_registerClassPair(cls);
        let alloc: *mut AnyObject = msg_send![&*cls, alloc];
        msg_send![alloc, initWithFrame: frame]
    }

    fn after_sec<F: Fn() + 'static>(secs: i32, f: F) {
        let block = RcBlock::new(f);
        let raw = RcBlock::into_raw(block); // lives until process exits
        unsafe {
            dispatch_after(
                dispatch_time(DISPATCH_TIME_NOW, secs as i64 * NSEC_PER_SEC),
                &_dispatch_main_q as *const u8 as *const c_void,
                raw as *const c_void,
            );
        }
    }

    pub fn run() -> i32 {
        let args: Vec<String> = std::env::args().collect();
        let (mut seconds, mut delay) = (120i32, 0i32);
        let (mut at_resize, mut at_hide, mut at_show, mut at_close, mut animate_fps) = (-1, -1, -1, -1, 0);
        let mut level: isize = NS_SCREEN_SAVER_WINDOW_LEVEL;
        let mut i = 1;
        while i + 1 < args.len() {
            match args[i].as_str() {
                "--seconds" => seconds = args[i + 1].parse().unwrap_or(seconds),
                "--delay" => delay = args[i + 1].parse().unwrap_or(delay),
                "--level" => {
                    let s = args[i + 1].as_str();
                    level = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                        isize::from_str_radix(hex, 16).unwrap_or(level)
                    } else {
                        s.parse().unwrap_or(level)
                    };
                }
                "--resize" => at_resize = args[i + 1].parse().unwrap_or(at_resize),
                "--hide" => at_hide = args[i + 1].parse().unwrap_or(at_hide),
                "--show" => at_show = args[i + 1].parse().unwrap_or(at_show),
                "--close" => at_close = args[i + 1].parse().unwrap_or(at_close),
                "--animate" => animate_fps = args[i + 1].parse().unwrap_or(animate_fps),
                _ => {}
            }
            i += 2;
        }
        if animate_fps > 240 {
            animate_fps = 240;
        }
        if delay > 0 {
            unsafe { libc::sleep(delay as u32) };
        }

        let _ = DummyBase::alloc;
        let _keep: Option<Retained<NSObject>> = None;

        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let _: Bool = msg_send![app, setActivationPolicy: NS_APP_ACTIVATION_POLICY_ACCESSORY];
            let screen: *mut AnyObject = msg_send![class!(NSScreen), mainScreen];
            let frame: CGRect = if !screen.is_null() {
                msg_send![screen, frame]
            } else {
                CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize {
                        width: 1280.0,
                        height: 800.0,
                    },
                }
            };
            let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
            let nscreens: usize = if screens.is_null() {
                0
            } else {
                msg_send![screens, count]
            };
            println!(
                "redwindow: main screen {:.0}x{:.0}, {nscreens} screens",
                frame.size.width, frame.size.height
            );
            let r = CGRect {
                origin: CGPoint {
                    x: frame.origin.x + frame.size.width * 0.5 - 320.0,
                    y: frame.origin.y + frame.size.height * 0.5 - 200.0,
                },
                size: CGSize {
                    width: 640.0,
                    height: 400.0,
                },
            };
            let w_alloc: *mut AnyObject = msg_send![class!(NSWindow), alloc];
            let w: *mut AnyObject = msg_send![
                w_alloc,
                initWithContentRect: r,
                styleMask: NS_WINDOW_STYLE_BORDERLESS,
                backing: NS_BACKING_STORE_BUFFERED,
                defer: Bool::NO
            ];
            let _: () = msg_send![w, setLevel: level];
            let _: () = msg_send![w, setOpaque: Bool::YES];
            let view = make_brg_view(CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 640.0,
                    height: 400.0,
                },
            });
            let _: () = msg_send![w, setContentView: view];
            let _: () = msg_send![w, orderFrontRegardless];
            let _: () = msg_send![w, display];
            let wnum: isize = msg_send![w, windowNumber];
            let visible: Bool = msg_send![w, isVisible];
            let active_space: Bool = msg_send![w, isOnActiveSpace];
            println!(
                "redwindow: window {wnum} ordered front at {:.0},{:.0} (visible {}, onActiveSpace {})",
                r.origin.x,
                r.origin.y,
                i32::from(visible.as_bool()),
                i32::from(active_space.as_bool())
            );

            if animate_fps > 0 {
                let _: () = msg_send![view, setWantsLayer: Bool::YES];
                let square: *mut AnyObject = msg_send![class!(CALayer), layer];
                let white: *mut AnyObject = msg_send![class!(NSColor), whiteColor];
                let cg_white: Ref = msg_send![white, CGColor];
                let _: () = msg_send![square, setBackgroundColor: cg_white];
                let _: () = msg_send![square, setFrame: CGRect {
                    origin: CGPoint { x: 0.0, y: 40.0 },
                    size: CGSize { width: 64.0, height: 64.0 },
                }];
                let vlayer: *mut AnyObject = msg_send![view, layer];
                let _: () = msg_send![vlayer, addSublayer: square];

                let kp = CFStringCreateWithCString(ptr::null(), c"position.x".as_ptr(), KCF_STRING_ENCODING_UTF8);
                let anim: *mut AnyObject = msg_send![class!(CABasicAnimation), animationWithKeyPath: kp];
                CFRelease(kp);
                let from: *mut AnyObject = msg_send![class!(NSNumber), numberWithDouble: 32.0f64];
                let to: *mut AnyObject = msg_send![class!(NSNumber), numberWithDouble: 592.0f64];
                let dur = 560.0 / (8.0 * animate_fps as f64);
                let _: () = msg_send![anim, setFromValue: from];
                let _: () = msg_send![anim, setToValue: to];
                let _: () = msg_send![anim, setDuration: dur];
                let _: () = msg_send![anim, setRepeatCount: f32::INFINITY];
                let tf: *mut AnyObject =
                    msg_send![class!(CAMediaTimingFunction), functionWithName: kCAMediaTimingFunctionLinear];
                let _: () = msg_send![anim, setTimingFunction: tf];
                let akey = CFStringCreateWithCString(ptr::null(), c"move".as_ptr(), KCF_STRING_ENCODING_UTF8);
                let _: () = msg_send![square, addAnimation: anim, forKey: akey];
                CFRelease(akey);
                println!("redwindow: animating a layer ({dur:.2} s per sweep)");
            }
            let _ = std::io::stdout().flush();

            let w_addr = w as usize;
            if at_resize >= 0 {
                after_sec(at_resize, move || {
                    let wp = w_addr as *mut AnyObject;
                    let f: CGRect = msg_send![wp, frame];
                    let nr = CGRect {
                        origin: CGPoint {
                            x: f.origin.x + f.size.width * 0.5 - 400.0,
                            y: f.origin.y + f.size.height * 0.5 - 250.0,
                        },
                        size: CGSize {
                            width: 800.0,
                            height: 500.0,
                        },
                    };
                    let _: () = msg_send![wp, setFrame: nr, display: Bool::YES];
                    println!("redwindow: resized to 800x500 at {at_resize}s");
                    let _ = std::io::stdout().flush();
                });
            }
            if at_hide >= 0 {
                after_sec(at_hide, move || {
                    let wp = w_addr as *mut AnyObject;
                    let nil: *mut AnyObject = ptr::null_mut();
                    let _: () = msg_send![wp, orderOut: nil];
                    println!("redwindow: hidden (ordered out) at {at_hide}s");
                    let _ = std::io::stdout().flush();
                });
            }
            if at_show >= 0 {
                after_sec(at_show, move || {
                    let wp = w_addr as *mut AnyObject;
                    let _: () = msg_send![wp, orderFrontRegardless];
                    println!("redwindow: shown (ordered front) at {at_show}s");
                    let _ = std::io::stdout().flush();
                });
            }
            if at_close >= 0 {
                after_sec(at_close, move || {
                    let wp = w_addr as *mut AnyObject;
                    let _: () = msg_send![wp, close];
                    println!("redwindow: closed at {at_close}s");
                    let _ = std::io::stdout().flush();
                });
            }
            after_sec(seconds, move || {
                let wp = w_addr as *mut AnyObject;
                let num: isize = msg_send![wp, windowNumber];
                let info = CGWindowListCopyWindowInfo(KCG_WINDOW_LIST_INCLUDING_WINDOW, num as u32);
                let cnt = if info.is_null() { -1 } else { CFArrayGetCount(info) };
                println!(
                    "redwindow: CG knows {cnt} entr{} for it; done",
                    if cnt == 1 { "y" } else { "ies" }
                );
                let _ = std::io::stdout().flush();
                if !info.is_null() {
                    CFRelease(info);
                }
                std::process::exit(0);
            });
            let _: () = msg_send![app, run];
        }
        0
    }
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(macos::run());
}
