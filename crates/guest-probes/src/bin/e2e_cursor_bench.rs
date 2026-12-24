// SPDX-License-Identifier: GPL-2.0-only
//! Real macOS cursor position, dynamic resize burst latency, and clipboard probe (`e2e-cursor-bench`).

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("e2e-cursor-bench: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
mod macos {
    use beringia_guest_probes::mac::{CFRelease, CGPoint, CGRect, Ref};
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGEventCreate(source: Ref) -> Ref;
        fn CGEventGetLocation(event: Ref) -> CGPoint;
    }

    fn current_cursor() -> (f64, f64) {
        unsafe {
            let ev = CGEventCreate(std::ptr::null());
            if ev.is_null() {
                return (-1.0, -1.0);
            }
            let p = CGEventGetLocation(ev);
            CFRelease(ev);
            (p.x, p.y)
        }
    }

    fn main_bounds() -> CGRect {
        unsafe { CGDisplayBounds(CGMainDisplayID()) }
    }

    fn wait_cursor(tx: f64, ty: f64, timeout: Duration) -> Option<u128> {
        let t0 = Instant::now();
        while t0.elapsed() < timeout {
            let (x, y) = current_cursor();
            if (x - tx).abs() < 4.0 && (y - ty).abs() < 4.0 {
                return Some(t0.elapsed().as_millis());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    pub fn run() -> i32 {
        let args: Vec<String> = std::env::args().skip(1).collect();
        match args.first().map(String::as_str) {
            Some("--pos") | None => {
                let (x, y) = current_cursor();
                let b = main_bounds();
                println!(
                    "{{\"x\":{x:.2},\"y\":{y:.2},\"d1_x\":{:.0},\"d1_y\":{:.0},\"d1_w\":{:.0},\"d1_h\":{:.0}}}",
                    b.origin.x, b.origin.y, b.size.width, b.size.height
                );
                0
            }
            Some("--resize-burst") => {
                let w1: u32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1600);
                let h1: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(900);
                let w2: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(2048);
                let h2: u32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(1076);
                let mut sock = match UnixStream::connect("/var/tmp/beringia-displays.sock") {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("connect displays sock: {e}");
                        return 1;
                    }
                };

                let mut burst1 = format!("resize {w1} {h1}\n");
                for i in 1..=500 {
                    burst1.push_str(&format!("pointer {} {} 0\n", 200 + (i % 600), 200 + ((i / 2) % 300)));
                }
                burst1.push_str("pointer 777 444 0\n");
                let t0 = Instant::now();
                if sock.write_all(burst1.as_bytes()).is_err() {
                    return 1;
                }
                let dt1 = wait_cursor(777.0, 444.0, Duration::from_secs(5));
                let _ = t0;
                let b1 = main_bounds();
                std::thread::sleep(Duration::from_millis(600));

                let mut burst2 = format!("resize {w2} {h2}\n");
                for i in 1..=500 {
                    burst2.push_str(&format!("pointer {} {} 0\n", 300 + (i % 700), 250 + ((i / 2) % 350)));
                }
                burst2.push_str("pointer 900 500 0\n");
                if sock.write_all(burst2.as_bytes()).is_err() {
                    return 1;
                }
                let dt2 = wait_cursor(900.0, 500.0, Duration::from_secs(5));
                let b2 = main_bounds();

                let dt1_ms = dt1.map(|v| v as i64).unwrap_or(-1);
                let dt2_ms = dt2.map(|v| v as i64).unwrap_or(-1);
                println!(
                    "{{\"d1_after_1\":\"{:.0}x{:.0}\",\"dt1_ms\":{dt1_ms},\"d1_after_2\":\"{:.0}x{:.0}\",\"dt2_ms\":{dt2_ms}}}",
                    b1.size.width, b1.size.height, b2.size.width, b2.size.height
                );
                if dt1_ms >= 0 && dt1_ms <= 2500 && dt2_ms >= 0 && dt2_ms <= 2500 {
                    0
                } else {
                    1
                }
            }
            Some(other) => {
                eprintln!("unknown option: {other}");
                2
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(macos::run());
}
