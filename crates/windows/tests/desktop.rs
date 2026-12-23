// SPDX-License-Identifier: GPL-2.0-only
//! The desktop window (src/desktop.rs) in beringia-windows.exe, against a stand-in for beringia-relay: minimized it
//! shows and ACKs nothing, and restored it shows the newest frame. Run by cargo xtask test-windows.
#![cfg(windows)]
mod common;

use common::{desktop_window, surface, wait, App, Endpoint, Producer, Rec};
use std::time::Duration;
use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_MINIMIZE, SW_RESTORE};

#[test]
fn restore_shows_the_newest_frame() {
    let p = Producer::new("restore", 16 << 20);
    let e = Endpoint::new();
    let app = App::start(&p, e.port, &[]);
    let d = surface(0, 1, 320, 200, (0, 0));
    p.publish(0, 0x1000, &d, 1);
    wait("the desktop's first ACK", 10, || e.acks(0).contains(&(1, 1)));
    let h = desktop_window(app.pid()).unwrap().hwnd;
    unsafe {
        let _ = ShowWindow(h, SW_MINIMIZE);
    }
    std::thread::sleep(Duration::from_millis(300));
    let before = e.acks(0).len();
    for f in 101..=130 {
        p.publish(0, 0x1000, &d, f);
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(e.acks(0).len(), before, "nothing shown or ACKed while minimized");
    unsafe {
        let _ = ShowWindow(h, SW_RESTORE);
    }
    wait("an ACK after the restore", 5, || e.acks(0).len() > before);
    assert_eq!(
        e.acks(0)[before],
        (130, 1),
        "the newest frame, the 30th of those published meanwhile"
    );
    assert!(desktop_window(app.pid()).unwrap().title.starts_with("Beringia test"));
}

#[test]
fn closing_the_desktop_window_ends_the_program() {
    let p = Producer::new("close", 16 << 20);
    let e = Endpoint::new();
    let mut app = App::start(&p, e.port, &[]);
    wait("the desktop window", 10, || desktop_window(app.pid()).is_some());
    let h = desktop_window(app.pid()).unwrap().hwnd;
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(h),
            windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
            Default::default(),
            Default::default(),
        )
        .unwrap()
    };
    let status = app.child.wait().unwrap();
    assert_eq!(status.code(), Some(0));
}

#[test]
fn poke_moves_the_pointer_through_the_letterbox() {
    let p = Producer::new("poke", 16 << 20);
    let e = Endpoint::new();
    let app = App::start(&p, e.port, &["--view-only"]); // poke reaches a window that takes nothing from the user
    p.publish(0, 0x1000, &surface(0, 1, 640, 360, (0, 0)), 1);
    wait("the desktop's first ACK", 10, || e.acks(0).contains(&(1, 1)));
    let poke = std::env::current_exe().unwrap().with_file_name("poke.exe");
    let st = std::process::Command::new(&poke)
        .args(["move", "320", "180"])
        .status()
        .unwrap();
    assert!(st.success());
    wait("the pointer record", 5, || !e.inputs().is_empty());
    // a real mouse message is not taken from the user of a view-only window
    let h = desktop_window(app.pid()).unwrap().hwnd;
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(h),
            windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE,
            Default::default(),
            windows::Win32::Foundation::LPARAM(10 << 16 | 10),
        )
        .unwrap()
    };
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(e.inputs().len(), 1, "only poke's");
    match e.inputs()[0] {
        // guest (320, 180) of 640x360: the middle of the HID axes, within a pixel of the window's rounding
        Rec::Input {
            surface: 0,
            kind: 2,
            x,
            y,
            buttons: 0,
            ..
        } => {
            assert!((x - 16384).abs() <= 64 && (y - 16384).abs() <= 100, "({x}, {y})");
        }
        r => panic!("{r:?}"),
    }
    drop(app);
}

#[test]
fn the_frame_dump_writes_frames_tsv() {
    let p = Producer::new("dump", 16 << 20);
    let e = Endpoint::new();
    let dir = std::env::temp_dir().join(format!("beringia-dump-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let d = dir.to_string_lossy().into_owned();
    let app = App::start_env(
        &p,
        e.port,
        &["--seconds", "2"],
        &[("BERINGIA_WINDOWS_DUMP", &d), ("BERINGIA_WINDOWS_DUMP_MS", "200")],
    );
    p.publish(0, 0x1000, &surface(0, 1, 64, 32, (0, 0)), 1);
    app.finish();
    let tsv = std::fs::read_to_string(dir.join("frames.tsv")).unwrap();
    let lines: Vec<&str> = tsv.lines().collect();
    assert_eq!(lines[0], "epoch_ms\tfile\tsha256\twidth\theight");
    assert!(lines.len() >= 4, "a picture every 200 ms: {tsv}");
    let first: Vec<&str> = lines[1].split('\t').collect();
    assert!(first[1].starts_with("cap-") && dir.join(first[1]).is_file());
    assert_eq!((first[3], first[4]), ("64", "32"));
    assert!(
        lines[2..].iter().all(|l| l.split('\t').nth(1) == Some("=prev")),
        "the same picture: =prev"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn borderless_without_agent_still_sends_hid_pointer_input() {
    // Regression guard: when display.mode is borderless and beringia-displays-agent is not running yet (e.g. macOS
    // Login Screen or Setup Assistant), mouse events on the desktop window must still reach the kernel HID mouse.
    let p = Producer::new("borderless_hid", 16 << 20);
    let e = Endpoint::new();
    let app = App::start(&p, e.port, &["--mode", "borderless", "--agent-tcp", "127.0.0.1:1"]);
    p.publish(0, 0x1000, &surface(0, 1, 640, 360, (0, 0)), 1);
    wait("the desktop's first ACK", 10, || e.acks(0).contains(&(1, 1)));
    let h = desktop_window(app.pid()).unwrap().hwnd;
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(h),
            windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE,
            Default::default(),
            windows::Win32::Foundation::LPARAM(120 << 16 | 160),
        )
        .unwrap();
    }
    wait("HID pointer event without displays agent", 5, || !e.inputs().is_empty());
    assert!(
        matches!(
            e.inputs()[0],
            Rec::Input {
                surface: 0,
                kind: 2,
                ..
            }
        ),
        "expected HID pointer move on surface 0, got {:?}",
        e.inputs()[0]
    );
    drop(app);
}

#[test]
fn close_window_flag_closes_target_instance() {
    // ADR 0020: `beringia-ui.exe --close-window <inst>` must cleanly close only the matching --window instance.
    let p = Producer::new("close_flag", 16 << 20);
    let e = Endpoint::new();
    let mut app = App::start(&p, e.port, &["--instance", "7"]);
    wait("the desktop window", 10, || desktop_window(app.pid()).is_some());
    let ui = std::env::current_exe().unwrap().with_file_name("beringia-ui.exe");
    let st = std::process::Command::new(&ui)
        .args(["--close-window", "7"])
        .status()
        .unwrap();
    assert!(st.success());
    let status = app.child.wait().unwrap();
    assert_eq!(status.code(), Some(0));
}
