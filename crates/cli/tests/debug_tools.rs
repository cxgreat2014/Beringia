// SPDX-License-Identifier: GPL-2.0-only
//! Each `beringia debug` tool that was a Python script answers by its name, its arguments read as the script read
//! them (each tool's own tests are with its module).
#![cfg(target_os = "linux")]
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-debug-tools-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn debug(args: &[&str], stdin: &[u8]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_beringia"))
        .arg("debug")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(stdin).unwrap();
    c.wait_with_output().unwrap()
}

fn out(o: &Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn the_text_tools() {
    let d = dir("text");
    let p = |n: &str| d.join(n).to_string_lossy().into_owned();
    fs::write(d.join("flush.log"), "XCM FLUSH cb=0x1 sid=0x2a bytes=4096\n").unwrap();
    assert_eq!(
        out(&debug(&["flush-trace", &p("flush.log")], b"")),
        (
            Some(0),
            "flushes: 1 over 4096 bytes; 1 surfaces; 1 command buffers\n  sid=0x2a flushes=1\n".into(),
            String::new()
        )
    );
    fs::write(d.join("probe.log"), "vail_probe: vail_supported=0 va_backed=1\n").unwrap();
    assert_eq!(
        out(&debug(&["vail-probe", "--log", &p("probe.log")], b"")),
        (
            Some(1),
            "VAIL_SUPPORTED=unknown\nVAIL_STATUS=no-raw\nVAIL_W3=none\n".into(),
            String::new()
        )
    );
    let bin = p("out.bin");
    assert_eq!(
        out(&debug(&["peek2bin", &bin], b"BERINGIA peek: 0x10 0102030405060708\n")),
        (Some(0), "0x10 8\n".into(), String::new())
    );
    // each word a little-endian 64-bit value, as the kernel printed it
    assert_eq!(fs::read(&bin).unwrap(), [8, 7, 6, 5, 4, 3, 2, 1]);
    let nm = d.join("nm");
    fs::write(&nm, "#!/bin/sh\necho 'ffffff8000200000 T _start'\n").unwrap();
    fs::set_permissions(&nm, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    assert_eq!(
        out(&debug(
            &["symbolize", "k", "--nm", &p("nm")],
            b"rip 0xffffff8020200010\n"
        )),
        (Some(0), "rip 0xffffff8020200010<_start+0x10>\n".into(), String::new())
    );
    assert_eq!(
        out(&debug(
            &["symbolize", "k", "--nm", &p("nm"), "--slide", "0"],
            b"rip 0xffffff8000200010\n"
        ))
        .1,
        "rip 0xffffff8000200010<_start+0x10>\n"
    );
    fs::write(
        d.join("steps.tsv"),
        "round\tstep\tstatus\tseconds\tsummary\n1\ta\tok\t2\t\n",
    )
    .unwrap();
    let (code, o, _) = out(&debug(&["stress-summary", "timing", &p("")], b""));
    assert_eq!(code, Some(0));
    assert!(o.starts_with("step timing (seconds)\n"), "{o}");
    assert_eq!(
        out(&debug(&["stress-summary"], b"")),
        (
            Some(1),
            String::new(),
            "usage: beringia debug stress-summary checks|timing OUT_DIR\n".into()
        )
    );
    let (code, o, _) = out(&debug(&["user-return-check", "0", "0.05"], b""));
    assert_eq!(code, Some(0));
    assert!(o.starts_with("user check: cpu 0: "), "{o}");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_screenshot_and_trace_tools() {
    let d = dir("shots");
    let p = |n: &str| d.join(n).to_string_lossy().into_owned();
    fs::create_dir_all(d.join("t")).unwrap();
    assert_eq!(
        out(&debug(&["shots-to-png", "bmp", &p("t"), "--manifest", ""], b"")),
        (
            Some(0),
            format!(
                "{}: files=0 bmp_bytes=0 distinct=0 png_bytes=0 png_estimate=0 deleted=0 failures=0\n",
                p("t")
            ),
            String::new()
        )
    );
    assert_eq!(
        out(&debug(
            &["shots-to-png", "raw", &p("t"), "--stop-after-io-errors", "2"],
            b""
        ))
        .1,
        format!(
            "{}: files=0 raw_bytes=0 png_bytes=0 rewritten=0 deleted=0 io_errors=0 failures=0\n",
            p("t")
        )
    );
    fs::write(d.join("m.tsv"), "only\tthree\tfields\n").unwrap();
    assert_eq!(
        out(&debug(
            &["shots-to-png", "verify-bmp-manifest", &p("t"), &p("m.tsv")],
            b""
        )),
        (
            Some(1),
            "FAIL bad manifest line: 'only\\tthree\\tfields'\n".into(),
            String::new()
        )
    );
    fs::write(d.join("t/c1-t2-1x1-f70-c.raw"), [1, 2, 3, 255]).unwrap();
    assert_eq!(
        out(&debug(&["snap2png", &p("t"), &p("o")], b"")),
        (Some(0), format!("1 PNGs in {}\n", p("o")), String::new())
    );
    fs::write(d.join("trace"), "5 commit cb\n").unwrap();
    let (code, o, _) = out(&debug(&["trace-summary", &p("trace"), "--passes"], b""));
    assert_eq!(code, Some(0));
    assert!(o.ends_with("\npasses:\n"), "{o}");
    let _ = fs::remove_dir_all(&d);
}
