// SPDX-License-Identifier: GPL-2.0-only
//! fbpaint: opens each IOFramebuffer, maps kIOFBVRAMMemory (110) and paints rotating colour bars.
//! Replaces tools/macos/fbpaint.c.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("fbpaint: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    use beringia_guest_probes::mac::*;
    use std::ffi::{c_char, c_void, CStr};
    use std::io::Write;
    use std::ptr;

    const KIOFB_SERVER_CONNECT_TYPE: u32 = 0;
    const KIOFB_SHARED_CONNECT_TYPE: u32 = 1;
    const KIOFB_VRAM_MEMORY: u32 = 110;

    let args: Vec<String> = std::env::args().collect();
    let (mut seconds, mut delay) = (60i32, 0i32);
    let mut i = 1;
    while i + 1 < args.len() {
        match args[i].as_str() {
            "--seconds" => seconds = args[i + 1].parse().unwrap_or(seconds),
            "--delay" => delay = args[i + 1].parse().unwrap_or(delay),
            _ => {}
        }
        i += 2;
    }
    if delay > 0 {
        unsafe { libc::sleep(delay as u32) };
    }

    unsafe {
        let mut it = 0u32;
        let kr = IOServiceGetMatchingServices(
            kIOMainPortDefault,
            IOServiceMatching(c"IOFramebuffer".as_ptr()),
            &mut it,
        );
        println!("fbpaint: match IOFramebuffer: 0x{:x}", kr as u32);
        if kr != 0 {
            std::process::exit(1);
        }
        let mut painted = false;
        loop {
            let s = IOIteratorNext(it);
            if s == 0 {
                break;
            }
            let mut cls = [0u8; 128];
            IOObjectGetClass(s, cls.as_mut_ptr() as *mut c_char);
            let cls_str = CStr::from_ptr(cls.as_ptr() as *const c_char)
                .to_string_lossy()
                .into_owned();
            let mut id = 0u64;
            IORegistryEntryGetRegistryEntryID(s, &mut id);
            let k = CFStringCreateWithCString(ptr::null(), c"IOFBBytesPerRow".as_ptr(), KCF_STRING_ENCODING_UTF8);
            let v = IORegistryEntryCreateCFProperty(s, k, ptr::null(), 0);
            let mut stride = 0u32;
            if !v.is_null() && CFGetTypeID(v) == CFNumberGetTypeID() {
                CFNumberGetValue(v, KCF_NUMBER_SINT32_TYPE, &mut stride as *mut _ as *mut c_void);
            }
            if !v.is_null() {
                CFRelease(v);
            }
            CFRelease(k);
            println!("fbpaint: framebuffer {cls_str} id 0x{id:x} IOFBBytesPerRow {stride}");
            for &ct in &[KIOFB_SHARED_CONNECT_TYPE, KIOFB_SERVER_CONNECT_TYPE] {
                let mut c = 0u32;
                let kr = IOServiceOpen(s, mach_task_self_, ct, &mut c);
                println!("fbpaint:   open type {ct}: 0x{:x}", kr as u32);
                if kr != 0 {
                    continue;
                }
                let (mut addr, mut size) = (0u64, 0u64);
                let kr = IOConnectMapMemory64(
                    c,
                    KIOFB_VRAM_MEMORY,
                    mach_task_self_,
                    &mut addr,
                    &mut size,
                    KIO_MAP_ANYWHERE,
                );
                println!(
                    "fbpaint:   map kIOFBVRAMMemory: 0x{:x} addr 0x{addr:x} size 0x{size:x}",
                    kr as u32
                );
                if kr == KERN_SUCCESS && size > 0 {
                    let stride_px = if stride != 0 { stride / 4 } else { 1280 };
                    let fb = addr as *mut u32;
                    let probe = stride_px as usize * 50 + 50;
                    let before = if (probe + 1) * 4 <= size as usize {
                        ptr::read_volatile(fb.add(probe))
                    } else {
                        0
                    };
                    println!("fbpaint:   pixel (50,50) before: {before:08x}");
                    let colours = [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff, 0x00ff_ffff];
                    for round in 0..seconds.max(0) as u32 {
                        for bar in 0..4u32 {
                            let col = colours[((bar + round) % 4) as usize];
                            for y in (40 + bar * 40)..(40 + bar * 40 + 36) {
                                for x in 40..440u32 {
                                    let idx = y as usize * stride_px as usize + x as usize;
                                    if (idx + 1) * 4 <= size as usize {
                                        ptr::write_volatile(fb.add(idx), col);
                                    }
                                }
                            }
                        }
                        libc::sleep(1);
                    }
                    let after = if (probe + 1) * 4 <= size as usize {
                        ptr::read_volatile(fb.add(probe))
                    } else {
                        0
                    };
                    println!("fbpaint:   painted {seconds} rounds; pixel (50,50) now {after:08x}");
                    painted = true;
                    IOConnectUnmapMemory64(c, KIOFB_VRAM_MEMORY, mach_task_self_, addr);
                }
                IOServiceClose(c);
                if painted {
                    break;
                }
            }
            IOObjectRelease(s);
            if painted {
                break;
            }
        }
        IOObjectRelease(it);
        println!("fbpaint: done ({})", if painted { "painted" } else { "nothing mapped" });
        let _ = std::io::stdout().flush();
        std::process::exit(if painted { 0 } else { 2 });
    }
}
