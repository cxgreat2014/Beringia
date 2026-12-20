// SPDX-License-Identifier: GPL-2.0-only
//! gpuring: exercises AGXDeviceUserClient on the IOAccelerator with BeringiaRingDevice without Metal.
//! Replaces tools/macos/gpuring.c.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("gpuring: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    use beringia_abi::{
        beringia_gpu_ring_hdr, BERINGIA_GPU_CLOSED, BERINGIA_GPU_OPEN_STATE, BERINGIA_GPU_RING_MAGIC,
        BERINGIA_GPU_RING_VERSION,
    };
    use beringia_guest_probes::mac::*;
    use std::io::Write;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    const CONNECT_TYPE: u32 = 0x4247_524e; // 'BGRN'
    const MEMORY_RING: u32 = 0;
    const METHOD_OPEN: u32 = 0;
    const METHOD_KICK: u32 = 1;
    const METHOD_WAIT: u32 = 2;
    const METHOD_COUNT: u32 = 4;
    const WAIT_RX: u64 = 0;

    fn mono_ms(t0: &libc::timespec) -> f64 {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
        (t.tv_sec - t0.tv_sec) as f64 * 1e3 + (t.tv_nsec - t0.tv_nsec) as f64 / 1e6
    }

    fn ring_device() -> u32 {
        unsafe {
            let m = IOServiceMatching(c"IOAccelerator".as_ptr());
            if m.is_null() {
                return 0;
            }
            let k = CFStringCreateWithCString(ptr::null(), c"BeringiaRingDevice".as_ptr(), KCF_STRING_ENCODING_UTF8);
            CFDictionarySetValue(m, k, kCFBooleanTrue);
            CFRelease(k);
            IOServiceGetMatchingService(kIOMainPortDefault, m)
        }
    }

    fn forge_child() -> i32 {
        unsafe {
            let sv = ring_device();
            let mut conn = 0u32;
            let inp = 0u64;
            let mut out = [0u64; 4];
            let mut nout = 4u32;
            let (mut addr, mut size) = (0u64, 0u64);
            let mut kr = if sv != 0 {
                IOServiceOpen(sv, mach_task_self_, CONNECT_TYPE, &mut conn)
            } else {
                KERN_FAILURE
            };
            if kr == KERN_SUCCESS {
                kr = IOConnectCallScalarMethod(conn, METHOD_OPEN, &inp, 1, out.as_mut_ptr(), &mut nout);
            }
            if kr == KERN_SUCCESS {
                kr = IOConnectMapMemory64(
                    conn,
                    MEMORY_RING,
                    mach_task_self_,
                    &mut addr,
                    &mut size,
                    KIO_MAP_ANYWHERE,
                );
            }
            if kr != KERN_SUCCESS {
                println!("gpuring: forge: no ring ({:#x})", kr as u32);
                return 2;
            }
            println!(
                "gpuring: forge: ring {} open; closing it while a thread writes CLOSED into its header",
                out[0]
            );
            let _ = std::io::stdout().flush();
            let forging = Arc::new(AtomicBool::new(true));
            let f2 = forging.clone();
            let hdr_addr = addr as usize;
            let t = std::thread::spawn(move || {
                let h = hdr_addr as *mut beringia_gpu_ring_hdr;
                while f2.load(Ordering::Relaxed) {
                    ptr::write_volatile(ptr::addr_of_mut!((*h).state), BERINGIA_GPU_CLOSED);
                }
            });
            libc::usleep(2000);
            kr = IOServiceClose(conn);
            libc::usleep(300_000);
            forging.store(false, Ordering::Relaxed);
            let _ = t.join();
            println!("gpuring: forge: closed ({:#x}), forged for 300 ms after it", kr as u32);
            0
        }
    }

    let expect = std::env::args().nth(1).unwrap_or_default();
    if expect == "--forge-close" {
        let _ = std::io::stdout().flush();
        unsafe {
            let pid = libc::fork();
            if pid == 0 {
                libc::_exit(forge_child());
            }
            let mut status = 0;
            if pid < 0 || libc::waitpid(pid, &mut status, 0) != pid {
                println!("gpuring: FAIL forge: no child\ngpuring: FAIL");
                std::process::exit(1);
            }
            if libc::WIFSIGNALED(status) {
                println!(
                    "gpuring: forge: the child died of signal {} (its mapping went away while it wrote)",
                    libc::WTERMSIG(status)
                );
            } else {
                println!("gpuring: forge: the child exited {}", libc::WEXITSTATUS(status));
            }
            let failed = libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 2;
            println!(
                "gpuring: {} (the verdict is in the kernel log)",
                if failed { "FAIL" } else { "DONE" }
            );
            std::process::exit(i32::from(failed));
        }
    }

    let mut failures = 0i32;
    let mut check = |ok: bool, what: &str, kr: i32| {
        println!("gpuring: {} {what} ({:#x})", if ok { "ok" } else { "FAIL" }, kr as u32);
        if !ok {
            failures += 1;
        }
    };

    let sv = ring_device();
    if sv == 0 {
        println!(
            "gpuring: FAIL no IOAccelerator with BeringiaRingDevice (boot argument beringia_metal)\ngpuring: FAIL"
        );
        std::process::exit(1);
    }

    unsafe {
        let mut other = 0u32;
        let kr = IOServiceOpen(sv, mach_task_self_, 0, &mut other);
        check(kr != KERN_SUCCESS, "connect type 0 gets no client", kr);
        if kr == KERN_SUCCESS {
            IOServiceClose(other);
        }
        let mut conn = 0u32;
        let kr = IOServiceOpen(sv, mach_task_self_, CONNECT_TYPE, &mut conn);
        IOObjectRelease(sv);
        if expect == "--expect-denied" {
            check(kr != KERN_SUCCESS, "AGXDeviceUserClient is denied", kr);
            if kr == KERN_SUCCESS {
                IOServiceClose(conn);
            }
            println!("gpuring: {}", if failures != 0 { "FAIL" } else { "PASS" });
            std::process::exit(i32::from(failures != 0));
        }
        check(kr == KERN_SUCCESS, "AGXDeviceUserClient opens", kr);
        if kr != KERN_SUCCESS {
            println!("gpuring: FAIL");
            std::process::exit(1);
        }

        let kr = IOConnectCallScalarMethod(conn, METHOD_KICK, ptr::null(), 0, ptr::null_mut(), ptr::null_mut());
        check(kr == KIO_RETURN_NOT_OPEN, "KICK before OPEN is refused", kr);
        let mut inp = [WAIT_RX, 0, 0];
        let kr = IOConnectCallScalarMethod(conn, METHOD_WAIT, inp.as_ptr(), 3, ptr::null_mut(), ptr::null_mut());
        check(kr == KIO_RETURN_NOT_OPEN, "WAIT before OPEN is refused", kr);
        let (mut addr, mut size) = (0u64, 0u64);
        let kr = IOConnectMapMemory64(
            conn,
            MEMORY_RING,
            mach_task_self_,
            &mut addr,
            &mut size,
            KIO_MAP_ANYWHERE,
        );
        check(kr != KERN_SUCCESS, "no mapping before OPEN", kr);
        let kr = IOConnectCallScalarMethod(conn, METHOD_COUNT, ptr::null(), 0, ptr::null_mut(), ptr::null_mut());
        check(kr == KIO_RETURN_UNSUPPORTED, "an unknown selector is refused", kr);
        let mut out = [0u64; 4];
        let mut nout = 4u32;
        inp[0] = 12345;
        let kr = IOConnectCallScalarMethod(conn, METHOD_OPEN, inp.as_ptr(), 1, out.as_mut_ptr(), &mut nout);
        check(
            kr == KIO_RETURN_BAD_ARGUMENT,
            "OPEN with a data size that is not a power of two is refused",
            kr,
        );

        inp[0] = 0;
        nout = 4;
        let mut t0 = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t0);
        let kr = IOConnectCallScalarMethod(conn, METHOD_OPEN, inp.as_ptr(), 1, out.as_mut_ptr(), &mut nout);
        println!("gpuring: OPEN took {:.2} ms", mono_ms(&t0));
        if kr == KIO_RETURN_UNSUPPORTED {
            check(
                expect != "--expect-open",
                "OPEN: no remote device on this host (kIOReturnUnsupported)",
                kr,
            );
        } else if kr != KERN_SUCCESS {
            check(false, "OPEN failed otherwise", kr);
        } else {
            check(expect != "--expect-unsupported", "OPEN opened a ring", kr);
            println!(
                "gpuring: ring id {}, data_size {}, size {}, flags {:#x}",
                out[0], out[1], out[2], out[3]
            );
            let kr = IOConnectMapMemory64(
                conn,
                MEMORY_RING,
                mach_task_self_,
                &mut addr,
                &mut size,
                KIO_MAP_ANYWHERE,
            );
            check(kr == KERN_SUCCESS && size >= out[2], "the ring maps", kr);
            if kr == KERN_SUCCESS {
                let h = addr as *const beringia_gpu_ring_hdr;
                let magic = ptr::read_volatile(ptr::addr_of!((*h).magic));
                let ver = ptr::read_volatile(ptr::addr_of!((*h).version));
                let dsz = ptr::read_volatile(ptr::addr_of!((*h).data_size));
                let st = ptr::read_volatile(ptr::addr_of!((*h).state));
                check(
                    magic == BERINGIA_GPU_RING_MAGIC
                        && ver == BERINGIA_GPU_RING_VERSION
                        && dsz as u64 == out[1]
                        && st == BERINGIA_GPU_OPEN_STATE,
                    "the header is filled in",
                    0,
                );
                inp[0] = WAIT_RX;
                inp[1] = ptr::read_volatile(ptr::addr_of!((*h).rx_head));
                inp[2] = 20000;
                libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t0);
                let kr =
                    IOConnectCallScalarMethod(conn, METHOD_WAIT, inp.as_ptr(), 3, ptr::null_mut(), ptr::null_mut());
                println!("gpuring: WAIT for an answer nobody sends took {:.1} ms", mono_ms(&t0));
                let gs = ptr::read_volatile(ptr::addr_of!((*h).guest_sleeping));
                check(
                    kr == KIO_RETURN_TIMEOUT && gs == 0,
                    "WAIT times out and clears guest_sleeping",
                    kr,
                );
            }
            let kr = IOConnectCallScalarMethod(conn, METHOD_KICK, ptr::null(), 0, ptr::null_mut(), ptr::null_mut());
            check(kr == KERN_SUCCESS, "KICK", kr);
            nout = 4;
            let kr = IOConnectCallScalarMethod(conn, METHOD_OPEN, inp.as_ptr(), 1, out.as_mut_ptr(), &mut nout);
            check(
                kr == KIO_RETURN_EXCLUSIVE_ACCESS,
                "a second OPEN on the connection is refused",
                kr,
            );
        }
        let kr = IOServiceClose(conn);
        check(kr == KERN_SUCCESS, "the connection closes", kr);
        println!("gpuring: {}", if failures != 0 { "FAIL" } else { "PASS" });
        std::process::exit(i32::from(failures != 0));
    }
}
