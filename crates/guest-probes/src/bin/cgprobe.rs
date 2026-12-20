// SPDX-License-Identifier: GPL-2.0-only
//! cgprobe: asks WindowServer through CoreGraphics what displays and on-screen windows exist, and captures
//! `/var/tmp/cgprobe-<round>.png` via `CGDisplayCreateImage`. Replaces tools/macos/cgprobe.c.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("cgprobe: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    use beringia_guest_probes::mac::*;
    use std::ffi::c_void;
    use std::io::Write;
    use std::ptr;

    #[link(name = "ImageIO", kind = "framework")]
    extern "C" {
        fn CGImageDestinationCreateWithURL(url: Ref, uti: Ref, count: usize, opts: Ref) -> Ref;
        fn CGImageDestinationAddImage(dst: Ref, img: Ref, props: Ref);
        fn CGImageDestinationFinalize(dst: Ref) -> bool;
    }

    let args: Vec<String> = std::env::args().collect();
    let (mut rounds, mut interval, mut delay) = (3i32, 20i32, 0i32);
    let mut i = 1;
    while i + 1 < args.len() {
        match args[i].as_str() {
            "--rounds" => rounds = args[i + 1].parse().unwrap_or(rounds),
            "--interval" => interval = args[i + 1].parse().unwrap_or(interval),
            "--delay" => delay = args[i + 1].parse().unwrap_or(delay),
            _ => {}
        }
        i += 2;
    }
    if delay > 0 {
        unsafe { libc::sleep(delay as u32) };
    }

    unsafe {
        let get_str = |d: Ref, key: Ref| -> String {
            let v = CFDictionaryGetValue(d, key);
            if !v.is_null() && CFGetTypeID(v) == CFStringGetTypeID() {
                cf_str_to_string(v).unwrap_or_default()
            } else {
                String::new()
            }
        };
        let get_num = |d: Ref, key: Ref| -> f64 {
            let v = CFDictionaryGetValue(d, key);
            let mut n = -1.0f64;
            if !v.is_null() && CFGetTypeID(v) == CFNumberGetTypeID() {
                CFNumberGetValue(v, KCF_NUMBER_DOUBLE_TYPE, &mut n as *mut _ as *mut c_void);
            }
            n
        };

        for r in 0..rounds {
            println!("cgprobe: ---- round {r}");

            // displays
            let mut ids = [0u32; 8];
            let mut n = 0u32;
            let e = CGGetActiveDisplayList(8, ids.as_mut_ptr(), &mut n);
            let mut on = [0u32; 8];
            let mut m = 0u32;
            CGGetOnlineDisplayList(8, on.as_mut_ptr(), &mut m);
            print!("cgprobe: active displays: err {e} count {n} (online list:");
            for &oid in &on[..m as usize] {
                print!(" 0x{oid:x}");
            }
            println!(")");
            for &id in &ids[..n as usize] {
                let b = CGDisplayBounds(id);
                let mode = CGDisplayCopyDisplayMode(id);
                let (mw, mh) = if !mode.is_null() {
                    (CGDisplayModeGetWidth(mode), CGDisplayModeGetHeight(mode))
                } else {
                    (0, 0)
                };
                println!(
                    "cgprobe:   display 0x{id:x} main {} online {} active {} asleep {} builtin {} bounds {:.0}x{:.0}@{:.0},{:.0} mode {mw}x{mh} vendor 0x{:x} model 0x{:x}",
                    CGDisplayIsMain(id),
                    CGDisplayIsOnline(id),
                    CGDisplayIsActive(id),
                    CGDisplayIsAsleep(id),
                    CGDisplayIsBuiltin(id),
                    b.size.width,
                    b.size.height,
                    b.origin.x,
                    b.origin.y,
                    CGDisplayVendorNumber(id),
                    CGDisplayModelNumber(id)
                );
                if !mode.is_null() {
                    CGDisplayModeRelease(mode);
                }
            }

            // windows
            let list = CGWindowListCopyWindowInfo(1, 0); // kCGWindowListOptionOnScreenOnly
            let wn = if list.is_null() { -1 } else { CFArrayGetCount(list) };
            println!("cgprobe: on-screen windows: {wn}");
            for wi in 0..wn.min(40) {
                let w = CFArrayGetValueAtIndex(list, wi);
                let owner = get_str(w, kCGWindowOwnerName);
                let name = get_str(w, kCGWindowName);
                let mut rect = CGRect::default();
                let bounds = CFDictionaryGetValue(w, kCGWindowBounds);
                if !bounds.is_null() {
                    CGRectMakeWithDictionaryRepresentation(bounds, &mut rect);
                }
                println!(
                    "cgprobe:   win {:.0} owner '{owner}' name '{name}' layer {:.0} alpha {:.2} bounds {:.0}x{:.0}@{:.0},{:.0}",
                    get_num(w, kCGWindowNumber),
                    get_num(w, kCGWindowLayer),
                    get_num(w, kCGWindowAlpha),
                    rect.size.width,
                    rect.size.height,
                    rect.origin.x,
                    rect.origin.y
                );
            }
            if !list.is_null() {
                CFRelease(list);
            }

            // capture via dlsym("CGDisplayCreateImage")
            let sym = libc::dlsym(libc::RTLD_DEFAULT, c"CGDisplayCreateImage".as_ptr());
            let img: Ref = if !sym.is_null() {
                let f: extern "C" fn(u32) -> Ref = std::mem::transmute(sym);
                f(CGMainDisplayID())
            } else {
                ptr::null()
            };
            if img.is_null() {
                println!("cgprobe: CGDisplayCreateImage: NULL");
            } else {
                let w = CGImageGetWidth(img);
                let h = CGImageGetHeight(img);
                let path = format!("/var/tmp/cgprobe-{r}.png");
                let url =
                    CFURLCreateFromFileSystemRepresentation(ptr::null(), path.as_ptr(), path.len() as isize, false);
                let png_uti = CFStringCreateWithCString(ptr::null(), c"public.png".as_ptr(), KCF_STRING_ENCODING_UTF8);
                let dst = if !url.is_null() {
                    CGImageDestinationCreateWithURL(url, png_uti, 1, ptr::null())
                } else {
                    ptr::null()
                };
                let mut ok = false;
                if !dst.is_null() {
                    CGImageDestinationAddImage(dst, img, ptr::null());
                    ok = CGImageDestinationFinalize(dst);
                    CFRelease(dst);
                }
                if !png_uti.is_null() {
                    CFRelease(png_uti);
                }
                if !url.is_null() {
                    CFRelease(url);
                }
                println!(
                    "cgprobe: CGDisplayCreateImage: {w}x{h} -> {path} {}",
                    if ok { "written" } else { "NOT written" }
                );
                CGImageRelease(img);
            }
            let _ = std::io::stdout().flush();
            if r + 1 < rounds && interval > 0 {
                libc::sleep(interval as u32);
            }
        }
    }
}
