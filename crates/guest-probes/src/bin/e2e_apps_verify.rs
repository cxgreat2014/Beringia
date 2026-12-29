// SPDX-License-Identifier: GPL-2.0-only
//! Real macOS full-ecosystem app launch, interaction, and cross-display drag verifier (`e2e-apps-verify`).
//! Takes a JSON file exported by `beringia apps list --json`, launches each non-launcher app through
//! `beringia-agent --launch`, verifies layer-0 windows, tests AX raise/move and Display-2 cross-screen drag for
//! flagship apps, cleanly terminates each app, and emits a JSON summary report.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("e2e-apps-verify: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
mod macos {
    use beringia_guest_probes::mac::{
        CFArrayGetCount, CFArrayGetValueAtIndex, CFDictionaryGetValue, CFNumberGetValue, CFRelease,
        CFStringCreateWithCString, CGPoint, CGRect, CGSize, Ref, KCF_NUMBER_DOUBLE_TYPE, KCF_NUMBER_SINT32_TYPE,
        KCF_STRING_ENCODING_UTF8,
    };
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use std::ffi::{c_char, c_void, CString};
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    const ON_SCREEN_ONLY: u32 = 1 << 0;
    const EXCLUDE_DESKTOP: u32 = 1 << 4;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        static kCGWindowNumber: Ref;
        static kCGWindowOwnerPID: Ref;
        static kCGWindowLayer: Ref;
        static kCGWindowBounds: Ref;
        static kCGWindowAlpha: Ref;
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGWindowListCopyWindowInfo(option: u32, relative: u32) -> Ref;
        fn CGRectMakeWithDictionaryRepresentation(dict: Ref, rect: *mut CGRect) -> bool;
    }

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    #[derive(Clone, Copy, Default)]
    struct WinInfo {
        wid: u32,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    fn num_i32(r: Ref) -> i32 {
        let mut v: i32 = 0;
        if !r.is_null() {
            unsafe {
                CFNumberGetValue(r, KCF_NUMBER_SINT32_TYPE, &mut v as *mut i32 as *mut c_void);
            }
        }
        v
    }

    fn num_f64(r: Ref) -> f64 {
        let mut v: f64 = 0.0;
        if !r.is_null() {
            unsafe {
                CFNumberGetValue(r, KCF_NUMBER_DOUBLE_TYPE, &mut v as *mut f64 as *mut c_void);
            }
        }
        v
    }

    fn find_app_window(pid: i32) -> Option<WinInfo> {
        unsafe {
            let arr = CGWindowListCopyWindowInfo(ON_SCREEN_ONLY | EXCLUDE_DESKTOP, 0);
            if arr.is_null() {
                return None;
            }
            let n = CFArrayGetCount(arr);
            let mut found = None;
            for i in 0..n {
                let d = CFArrayGetValueAtIndex(arr, i);
                if d.is_null() {
                    continue;
                }
                let opid = num_i32(CFDictionaryGetValue(d, kCGWindowOwnerPID));
                let layer = num_i32(CFDictionaryGetValue(d, kCGWindowLayer));
                let alpha = num_f64(CFDictionaryGetValue(d, kCGWindowAlpha));
                if opid != pid || layer != 0 || alpha <= 0.01 {
                    continue;
                }
                let mut r = CGRect {
                    origin: CGPoint::default(),
                    size: CGSize::default(),
                };
                if !CGRectMakeWithDictionaryRepresentation(CFDictionaryGetValue(d, kCGWindowBounds), &mut r) {
                    continue;
                }
                if r.size.width >= 80.0 && r.size.height >= 60.0 {
                    found = Some(WinInfo {
                        wid: num_i32(CFDictionaryGetValue(d, kCGWindowNumber)) as u32,
                        x: r.origin.x,
                        y: r.origin.y,
                        w: r.size.width,
                        h: r.size.height,
                    });
                    break;
                }
            }
            CFRelease(arr);
            found
        }
    }

    fn running_pid(bundle_id: &str) -> Option<i32> {
        let cs = CString::new(bundle_id).ok()?;
        unsafe {
            let cf =
                CFStringCreateWithCString(std::ptr::null(), cs.as_ptr() as *const c_char, KCF_STRING_ENCODING_UTF8);
            if cf.is_null() {
                return None;
            }
            let arr: *mut AnyObject =
                msg_send![class!(NSRunningApplication), runningApplicationsWithBundleIdentifier: cf as *mut AnyObject];
            CFRelease(cf);
            if arr.is_null() {
                return None;
            }
            let cnt: usize = msg_send![arr, count];
            if cnt == 0 {
                return None;
            }
            let app: *mut AnyObject = msg_send![arr, objectAtIndex: 0usize];
            if app.is_null() {
                return None;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            (pid > 0).then_some(pid)
        }
    }

    fn quit_bundle(bundle_id: &str) {
        let Ok(cs) = CString::new(bundle_id) else { return };
        unsafe {
            let cf =
                CFStringCreateWithCString(std::ptr::null(), cs.as_ptr() as *const c_char, KCF_STRING_ENCODING_UTF8);
            if cf.is_null() {
                return;
            }
            let arr: *mut AnyObject =
                msg_send![class!(NSRunningApplication), runningApplicationsWithBundleIdentifier: cf as *mut AnyObject];
            if !arr.is_null() {
                let cnt: usize = msg_send![arr, count];
                for i in 0..cnt {
                    let app: *mut AnyObject = msg_send![arr, objectAtIndex: i];
                    if !app.is_null() {
                        let _: bool = msg_send![app, terminate];
                    }
                }
            }
            // Give apps (especially Terminal.app tearing down its login zsh PTY) up to 1.2s to exit cleanly
            // before resorting to forceTerminate (SIGKILL).
            for _ in 0..12 {
                std::thread::sleep(Duration::from_millis(100));
                let cur: *mut AnyObject = msg_send![
                    class!(NSRunningApplication),
                    runningApplicationsWithBundleIdentifier: cf as *mut AnyObject
                ];
                if cur.is_null() {
                    break;
                }
                let cnt: usize = msg_send![cur, count];
                if cnt == 0 {
                    break;
                }
            }
            let arr2: *mut AnyObject =
                msg_send![class!(NSRunningApplication), runningApplicationsWithBundleIdentifier: cf as *mut AnyObject];
            if !arr2.is_null() {
                let cnt: usize = msg_send![arr2, count];
                for i in 0..cnt {
                    let app: *mut AnyObject = msg_send![arr2, objectAtIndex: i];
                    if !app.is_null() {
                        let _: bool = msg_send![app, forceTerminate];
                    }
                }
            }
            CFRelease(cf);
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    fn send_agent(cmd: &str) -> bool {
        let Ok(mut s) = UnixStream::connect("/var/tmp/beringia-displays.sock") else {
            return false;
        };
        let ok = s.write_all(cmd.as_bytes()).is_ok();
        std::thread::sleep(Duration::from_millis(80));
        ok
    }

    const SKIP_BIDS: &[&str] = &[
        "com.apple.MigrateAssistant",
        "com.apple.bootcampassistant",
        "com.apple.exposelauncher",
        "com.apple.screenshot.launcher",
        "com.apple.backup.launcher",
        "com.apple.siri.launcher",
        "com.apple.apps.launcher",
        // Apple Intelligence / Apple Silicon-only app refused by macOS on x86_64
        "com.apple.GenerativePlaygroundApp",
        // Apple News is geo-restricted in unsupported locales (e.g. CN) and exits immediately on launch
        "com.apple.news",
        // Photo Booth throws NSRangeException on empty AVCaptureDevice list when no virtual webcam is attached
        "com.apple.PhotoBooth",
    ];

    const FLAGSHIP_BIDS: &[&str] = &[
        "com.apple.AddressBook",
        "com.apple.calculator",
        "com.apple.TextEdit",
        "com.apple.Notes",
        "com.apple.Terminal",
        "com.apple.Safari",
        "com.apple.systempreferences",
        "com.apple.Preview",
        "com.apple.iCal",
        "com.apple.ActivityMonitor",
        "com.apple.clock",
        "com.apple.Dictionary",
        "com.apple.Photos",
        "com.apple.Maps",
    ];

    pub fn run() -> i32 {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) == Some("--detach") {
            let Some(bid) = args.get(1) else {
                eprintln!("usage: e2e-apps-verify --detach <bundle_id> [d2_offset_x] [y]");
                return 2;
            };
            let d2_off: f64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(760.0);
            let target_y: f64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(90.0);
            let d1 = unsafe { CGDisplayBounds(CGMainDisplayID()) };
            let agent_bin = "/Library/Application Support/Beringia/BeringiaAgent.app/Contents/MacOS/beringia-agent";
            let _ = Command::new(agent_bin)
                .args(["--launch", bid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let mut found = None;
            let mut pid = 0;
            for _ in 0..32 {
                std::thread::sleep(Duration::from_millis(200));
                if let Some(p) = running_pid(bid) {
                    pid = p;
                    if let Some(w) = find_app_window(p) {
                        found = Some(w);
                        break;
                    }
                }
            }
            let Some(w) = found else {
                eprintln!("e2e-apps-verify --detach: window for {bid} did not appear");
                return 1;
            };
            let target_x = d1.size.width + d2_off;
            std::thread::sleep(Duration::from_millis(300));
            for _ in 0..5 {
                send_agent(&format!(
                    "raise {}\nmove {} {:.0} {:.0}\n",
                    w.wid, w.wid, target_x, target_y
                ));
                std::thread::sleep(Duration::from_millis(250));
                if let Some(cur) = find_app_window(pid) {
                    if cur.x >= d1.size.width + 40.0 {
                        println!(
                            "{{\"wid\":{},\"x\":{:.0},\"y\":{:.0},\"w\":{:.0},\"h\":{:.0},\"d1_w\":{:.0}}}",
                            cur.wid, cur.x, cur.y, cur.w, cur.h, d1.size.width
                        );
                        return 0;
                    }
                }
            }
            let cur = find_app_window(pid).unwrap_or(w);
            eprintln!(
                "e2e-apps-verify --detach: {bid} stayed at x={:.0} (d1_w={:.0})",
                cur.x, d1.size.width
            );
            return 1;
        }
        if args.first().map(String::as_str) == Some("--quit") {
            if let Some(bid) = args.get(1) {
                quit_bundle(bid);
                return 0;
            }
            return 2;
        }
        let Some(json_path) = args.first() else {
            eprintln!("usage: e2e-apps-verify <apps.json> [--flagship-only]");
            return 2;
        };
        let flagship_only = args.iter().any(|a| a == "--flagship-only");
        let text = match std::fs::read_to_string(json_path) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("read {json_path}: {e}");
                return 1;
            }
        };
        let apps: Vec<serde_json::Value> = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("parse {json_path}: {e}");
                return 1;
            }
        };
        let d1 = unsafe { CGDisplayBounds(CGMainDisplayID()) };
        let agent_bin = "/Library/Application Support/Beringia/BeringiaAgent.app/Contents/MacOS/beringia-agent";

        let (mut pass_win, mut pass_bg, mut pass_drag, mut pass_d2, mut flagship_alive, mut skipped) =
            (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
        let mut failures: Vec<String> = Vec::new();

        for entry in &apps {
            let name = entry.get("name").and_then(|v| v.as_str()).unwrap_or("?");
            let bid = entry.get("bundle_id").and_then(|v| v.as_str()).unwrap_or("");
            if bid.is_empty() || SKIP_BIDS.contains(&bid) {
                skipped += 1;
                continue;
            }
            let is_flag = FLAGSHIP_BIDS.contains(&bid);
            if flagship_only && !is_flag {
                continue;
            }

            let launched = Command::new(agent_bin)
                .args(["--launch", bid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !launched {
                failures.push(format!("{name} ({bid}): --launch failed"));
                continue;
            }

            let mut pid = None;
            let mut win = None;
            for _ in 0..16 {
                std::thread::sleep(Duration::from_millis(250));
                if let Some(p) = running_pid(bid) {
                    pid = Some(p);
                    if let Some(w) = find_app_window(p) {
                        win = Some(w);
                        break;
                    }
                }
            }

            let Some(p) = pid else {
                failures.push(format!("{name} ({bid}): process exited or did not start"));
                continue;
            };

            if let Some(w) = win {
                pass_win += 1;
                // Wait briefly for AX window tree to settle on newly-opened windows.
                std::thread::sleep(Duration::from_millis(250));
                let tx = if w.x + 120.0 + w.w <= d1.size.width - 20.0 {
                    w.x + 120.0
                } else {
                    (w.x - 120.0).max(40.0)
                };
                let ty = if w.y + 60.0 + w.h <= d1.size.height - 40.0 {
                    w.y + 60.0
                } else {
                    (w.y - 60.0).max(40.0)
                };
                send_agent(&format!("raise {}\nmove {} {:.0} {:.0}\n", w.wid, w.wid, tx, ty));
                std::thread::sleep(Duration::from_millis(180));
                let after = find_app_window(p).unwrap_or(w);
                if (after.x - w.x).abs() >= 15.0 || (after.y - w.y).abs() >= 15.0 {
                    pass_drag += 1;
                }
                if is_flag {
                    let cx = after.x + after.w * 0.5;
                    let cy = after.y + (after.h * 0.5).min(160.0);
                    send_agent(&format!("pointer {cx:.0} {cy:.0} 1\npointer {cx:.0} {cy:.0} 0\n"));
                    std::thread::sleep(Duration::from_millis(150));
                    let d2x = d1.size.width + 120.0;
                    send_agent(&format!("move {} {d2x:.0} 120\n", w.wid));
                    std::thread::sleep(Duration::from_millis(250));
                    if find_app_window(p).is_some_and(|on_d2| on_d2.x >= d1.size.width - 10.0) {
                        pass_d2 += 1;
                    }
                    send_agent(&format!("move {} {:.0} {:.0}\n", w.wid, w.x, w.y));
                    std::thread::sleep(Duration::from_millis(150));
                    if running_pid(bid).is_some() {
                        flagship_alive += 1;
                    } else {
                        failures.push(format!("{name} ({bid}): died during click/d2-drag"));
                    }
                }
            } else {
                pass_bg += 1;
                if is_flag && running_pid(bid).is_some() {
                    flagship_alive += 1;
                }
            }

            quit_bundle(bid);
        }

        let summary = serde_json::json!({
            "total": apps.len(),
            "pass_win": pass_win,
            "pass_bg": pass_bg,
            "pass_drag": pass_drag,
            "flagship_d2": pass_d2,
            "flagship_alive": flagship_alive,
            "skipped": skipped,
            "failures": failures,
        });
        println!("{summary}");
        if failures.is_empty() {
            0
        } else {
            1
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(macos::run());
}
