// SPDX-License-Identifier: GPL-2.0-only
//! beringia-windowlist: read-only snapshot of the GUI session's display set and window list.
//! Replaces tools/macos/windowlist.c.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("windowlist: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    use beringia_guest_probes::mac::*;
    use std::ffi::c_void;
    use std::ptr;

    let verbose = std::env::args().nth(1).as_deref() == Some("--verbose");
    let now = unsafe { libc::time(ptr::null_mut()) };
    let pid = unsafe { libc::getpid() };
    println!("== windowlist {now} pid={pid}");

    unsafe {
        let mut actual = 0u32;
        CGGetActiveDisplayList(0, ptr::null_mut(), &mut actual);
        let mut ids = vec![0u32; actual.max(1) as usize];
        CGGetActiveDisplayList(actual, ids.as_mut_ptr(), &mut actual);
        println!("== displays ({actual} active)");
        for &id in &ids[..actual as usize] {
            let r = CGDisplayBounds(id);
            println!(
                "  display 0x{id:x} online={} asleep={} active={} builtin={} {:.0}x{:.0}@{:.0},{:.0}",
                CGDisplayIsOnline(id),
                CGDisplayIsAsleep(id),
                CGDisplayIsActive(id),
                CGDisplayIsBuiltin(id),
                r.size.width,
                r.size.height,
                r.origin.x,
                r.origin.y
            );
        }
        let main_id = CGMainDisplayID();
        println!("  main display 0x{main_id:x} online={}", CGDisplayIsOnline(main_id));

        let wins = CGWindowListCopyWindowInfo(0, 0);
        let n = if wins.is_null() { 0 } else { CFArrayGetCount(wins) };
        println!("== windows ({n})");
        for j in 0..n {
            let d = CFArrayGetValueAtIndex(wins, j);
            let get_long = |key: Ref| -> i64 {
                let v = if d.is_null() {
                    ptr::null()
                } else {
                    CFDictionaryGetValue(d, key)
                };
                if v.is_null() {
                    return 0;
                }
                let mut out: libc::c_long = 0;
                CFNumberGetValue(v, KCF_NUMBER_LONG_TYPE, &mut out as *mut _ as *mut c_void);
                out as i64
            };
            let id = get_long(kCGWindowNumber);
            let owner_pid = get_long(kCGWindowOwnerPID);
            let layer = get_long(kCGWindowLayer);
            let owner_ref = if d.is_null() {
                ptr::null()
            } else {
                CFDictionaryGetValue(d, kCGWindowOwnerName)
            };
            let name = cf_str_to_string(owner_ref).unwrap_or_else(|| "?".into());
            let mut r = CGRect::default();
            let b = if d.is_null() {
                ptr::null()
            } else {
                CFDictionaryGetValue(d, kCGWindowBounds)
            };
            if !b.is_null() {
                CGRectMakeWithDictionaryRepresentation(b, &mut r);
            }
            let mut alpha = 0.0f64;
            let a = if d.is_null() {
                ptr::null()
            } else {
                CFDictionaryGetValue(d, kCGWindowAlpha)
            };
            if !a.is_null() {
                CFNumberGetValue(a, KCF_NUMBER_DOUBLE_TYPE, &mut alpha as *mut _ as *mut c_void);
            }
            let on = if d.is_null() {
                ptr::null()
            } else {
                CFDictionaryGetValue(d, kCGWindowIsOnscreen)
            };
            let onscreen = i32::from(!on.is_null() && CFBooleanGetValue(on));
            println!(
                "  win {id} owner={owner_pid}({name}) layer={layer} alpha={alpha:.2} onscreen={onscreen} bounds={:.0}x{:.0}@{:.0},{:.0}",
                r.size.width, r.size.height, r.origin.x, r.origin.y
            );
            if verbose {
                CFShow(d);
            }
        }
        if !wins.is_null() {
            CFRelease(wins);
        }
    }
}
