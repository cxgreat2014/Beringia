// SPDX-License-Identifier: GPL-2.0-or-later
//! vail-feed: B5's control source (tools/winview/README.md). It publishes real changing frames over the viewer link
//! (the daemon's end, beringia-gpud's own: src/display/link.rs), 1920x1080 at FPS, so that the WSLg viewer or
//! vail-relay creates a VAIL pool without a guest. Built by tools/winview/build-vail.sh.
//!
//!     vail-feed [SOCKET] [SECONDS=120] [FPS=60]
use beringia_gpud::display::link::LinkServer;
use beringia_wire::BGR_LINK_FMT_XRGB8888;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "/tmp/beringia-vail-feed.sock".into());
    let num = |i: usize, def: i64| args.get(i).map(|s| s.trim().parse::<i64>().unwrap_or(0)).unwrap_or(def);
    let (seconds, fps) = (num(2, 120), num(3, 60));
    if !(1..=3600).contains(&seconds) || !(1..=240).contains(&fps) {
        eprintln!("usage: vail-feed [SOCKET] [SECONDS=120] [FPS=60]");
        std::process::exit(2);
    }
    let (width, height) = (1920u32, 1080u32);
    let stride = width * 4;
    // SAFETY: SIGPIPE ignored, as a daemon's link does
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    let _ = std::fs::remove_file(&path);
    // SAFETY: getuid
    let mut server = match LinkServer::create(&path, unsafe { libc::getuid() }) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("vail-feed: {e}");
            std::process::exit(1);
        }
    };
    let mut pixels = vec![0u8; (stride * height) as usize];
    let started = Instant::now();
    let mut next = Duration::ZERO;
    let mut frames: u64 = 0;
    println!("vail-feed: READY {path} {width}x{height} {fps} fps {seconds} s");
    while started.elapsed() < Duration::from_secs(seconds as u64) {
        let mut pf = server.pollfds();
        // SAFETY: poll over pf
        unsafe { libc::poll(pf.as_mut_ptr(), pf.len() as libc::nfds_t, 1) };
        server.polled(&pf);
        if started.elapsed() >= next {
            pixels.fill((frames + 1) as u8);
            if server.publish(&pixels, width, height, stride, BGR_LINK_FMT_XRGB8888, frames, 0, 0) < 0 {
                break;
            }
            frames += 1;
            next = Duration::from_nanos(frames * 1_000_000_000 / fps as u64);
        }
    }
    let secs = started.elapsed().as_secs_f64();
    println!(
        "vail-feed: {frames} frames in {secs:.3} s = {:.2} fps",
        frames as f64 / secs
    );
    drop(server); // BYE to the viewers, the socket unlinked
    std::process::exit(if frames > 0 { 0 } else { 1 });
}
