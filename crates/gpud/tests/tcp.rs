// SPDX-License-Identifier: GPL-2.0-or-later
//! beringia-gpud's TCP mode (xnulinux's xm2v-server, exactly): xnulinux's t2 and bgr10 clients through it on dzn.
//! Needs the clients gpu/remote/scripts/build.sh makes (BERINGIA_GPUD_TEST_OUT, its output directory), dzn
//! ($BERINGIA_WORK/gpu/dzn) and t2.metallib; without BERINGIA_GPUD_TEST_OUT it says so and does nothing.
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn work() -> PathBuf {
    PathBuf::from(std::env::var("BERINGIA_WORK").expect("BERINGIA_WORK"))
}

#[test]
fn tcp_mode_runs_t2_and_bgr10() {
    let Ok(out) = std::env::var("BERINGIA_GPUD_TEST_OUT") else {
        eprintln!("SKIP: BERINGIA_GPUD_TEST_OUT is not set (gpu/remote/scripts/build.sh's output directory)");
        return;
    };
    let out = PathBuf::from(out);
    let dzn = work().join("gpu/dzn");
    let metallib = dzn.join("xnulinux/gpu/xnu-m2v-remote/t2.metallib");
    let loader = "/usr/lib/x86_64-linux-gnu/libvulkan.so.1";
    let port = std::env::var("XM2V_PORT").unwrap_or_else(|_| "17013".into());
    let addr = format!("127.0.0.1:{port}");
    let mut gpud = Command::new(env!("CARGO_BIN_EXE_beringia-gpud"))
        .args([
            &addr,
            loader,
            dzn.join("dzn_icd.json").to_str().unwrap(),
            dzn.join("cache/m2v").to_str().unwrap(),
        ])
        .stderr(Stdio::piped())
        .spawn()
        .expect("beringia-gpud");
    // it says "xm2v-server: ADDRESS port PORT, ICD" when it listens
    let mut err = gpud.stderr.take().unwrap();
    let mut seen = String::new();
    let t0 = Instant::now();
    let mut buf = [0u8; 256];
    while !seen.contains(&format!("port {port}")) && t0.elapsed() < Duration::from_secs(10) {
        let n = err.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    assert!(seen.contains(&format!("port {port}")), "gpud did not listen: {seen}");
    let mut failed = Vec::new();
    for t in ["t2-ring", "bgr10-ring"] {
        let st = Command::new(out.join(t))
            .args(["-", "-", metallib.to_str().unwrap()])
            .env("XM2V_REMOTE", &addr)
            .status()
            .expect(t);
        if !st.success() {
            failed.push(format!("{t}: {st}"));
        }
    }
    let _ = Command::new("pkill").args(["-P", &gpud.id().to_string()]).status();
    let _ = gpud.kill();
    let _ = gpud.wait();
    assert!(failed.is_empty(), "{failed:?}");
}
