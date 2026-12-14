// SPDX-License-Identifier: GPL-2.0-or-later
//! link2-feed: a stand-in for gpud's display ring, for the Windows window's throughput without booting macOS
//! (crates/windows/tests/README.md): viewer link v2's server (the daemon's own Link2Server) publishing the desktop's
//! surface 0 at a set rate, every frame different (a band that moves and the frame's number in its first row), and
//! counting what the relay ACKs.
//!
//!   link2-feed [--instance N] [--fps 60] [--seconds 60] [--size 1920x1080]
use beringia_gpud::display::link2::{socket_path, Link2Server};
use std::time::{Duration, Instant};

fn arg(args: &[String], k: &str, default: &str) -> String {
    args.iter()
        .position(|a| a == k)
        .and_then(|i| args.get(i + 1).cloned())
        .unwrap_or_else(|| default.to_string())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let instance: u32 = arg(&args, "--instance", "0").parse().unwrap_or(0);
    let fps: f64 = arg(&args, "--fps", "60").parse().unwrap_or(60.0);
    let seconds: f64 = arg(&args, "--seconds", "60").parse().unwrap_or(60.0);
    let size = arg(&args, "--size", "1920x1080");
    let (w, h) = size
        .split_once('x')
        .and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?)))
        .unwrap_or((1920, 1080));
    // SAFETY: getuid
    let uid = unsafe { libc::getuid() };
    let Some(path) = socket_path(instance, uid) else {
        eprintln!("link2-feed: no socket path");
        std::process::exit(1);
    };
    let mut s = match Link2Server::create(&path, uid) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("link2-feed: {e}");
            std::process::exit(1);
        }
    };
    println!("link2-feed: READY {path} {w}x{h} {fps} fps {seconds} s");
    let stride = w as usize * 4;
    let mut px = vec![0u8; stride * h as usize];
    for (i, b) in px.iter_mut().enumerate() {
        *b = (i / 4 % 251) as u8;
    }
    let mut acks = 0u64;
    let period = Duration::from_secs_f64(1.0 / fps);
    // wait for the relay before the clock starts
    let t_wait = Instant::now();
    while s.stats().clients == 0 && t_wait.elapsed() < Duration::from_secs(60) {
        s.poll(50, &mut |_, _, _| {});
    }
    let t0 = Instant::now();
    let mut next = t0;
    let mut n = 0u64;
    let mut band = 0usize;
    let (mut last_report, mut last_pub, mut last_acks) = (t0, 0u64, 0u64);
    while t0.elapsed().as_secs_f64() < seconds {
        // a moving band of 16 rows and the frame's number in the first pixels
        let rows = h as usize;
        for y in [band, (band + 16) % rows] {
            let v = if y == band { 0xff } else { 0x00 };
            px[y * stride..(y + 1) * stride].fill(v);
        }
        band = (band + 1) % rows;
        px[..8].copy_from_slice(&n.to_le_bytes());
        n += 1;
        let _ = s.publish_desktop(&px, w, h, w * 4);
        next += period;
        loop {
            let now = Instant::now();
            if now >= next {
                break;
            }
            let ms = (next - now).as_millis().clamp(0, 50) as i32;
            s.poll(ms, &mut |_, _, _| acks += 1);
        }
        if last_report.elapsed() >= Duration::from_secs(1) {
            let st = s.stats();
            let dt = last_report.elapsed().as_secs_f64();
            println!(
                "link2-feed: {:.1} published/s, {:.1} acks/s, desktop_dropped {}",
                (st.publishes - last_pub) as f64 / dt,
                (acks - last_acks) as f64 / dt,
                st.desktop_dropped
            );
            (last_report, last_pub, last_acks) = (Instant::now(), st.publishes, acks);
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    let st = s.stats();
    println!(
        "link2-feed: DONE offered={n} published={} desktop_dropped={} acks={acks} ignored_acks={} seconds={secs:.1} \
         offered_fps={:.1} published_fps={:.1} ack_fps={:.1}",
        st.publishes,
        st.desktop_dropped,
        st.ignored_acks,
        n as f64 / secs,
        st.publishes as f64 / secs,
        acks as f64 / secs
    );
}
