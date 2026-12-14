// SPDX-License-Identifier: GPL-2.0-only
//! The window surfaces (src/surfaces.rs) in beringia-windows.exe, against a stand-in for beringia-relay: the second and
//! third phases of vail2_present_test.py, which tested the C++ presenter this replaced (removed in step 3), each with a
//! test, and a relay that comes after the program. Run by cargo xtask test-windows.
#![cfg(windows)]
mod common;

use common::{free_port, surface, surface_windows, wait, window_for, App, Endpoint, Producer, Rec};
use std::time::Duration;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, PostMessageW, WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SYSKEYDOWN, WS_CAPTION,
    WS_EX_TOPMOST, WS_POPUP,
};

const MB: u64 = 1 << 20;

fn post(hwnd: windows::Win32::Foundation::HWND, msg: u32, wp: usize, lp: isize) {
    unsafe { PostMessageW(Some(hwnd), msg, WPARAM(wp), LPARAM(lp)).unwrap() };
}

#[test]
fn one_borderless_topmost_window_per_surface() {
    let p = Producer::new("windows", 4 * MB);
    let e = Endpoint::new();
    let a = surface(101, 11, 64, 32, (11, -7));
    let b = surface(202, 22, 48, 24, (300, 42));
    p.publish(0, 0x1000, &a, 1);
    p.publish(1, 0x10000, &b, 1);
    p.publish(2, 0x20000, &surface(0, 1, 32, 16, (0, 0)), 1); // the desktop: its own window, not a surface's
    let app = App::start(&p, e.port, &[]);
    wait("two surface windows", 10, || surface_windows(app.pid()).len() == 2);
    for (s, w, h) in [(101, 64, 32), (202, 48, 24)] {
        let win = window_for(app.pid(), s).unwrap();
        assert!(
            win.style & WS_POPUP.0 != 0 && win.style & WS_CAPTION.0 == 0,
            "borderless: {win:?}"
        );
        assert!(win.exstyle & WS_EX_TOPMOST.0 != 0, "topmost: {win:?}");
        assert_eq!(win.client, (w, h));
        assert!(win.visible);
    }
    assert!(window_for(app.pid(), 0).is_none(), "surface 0 is the desktop window's");
    assert!(common::desktop_window(app.pid()).is_some());
}

#[test]
fn each_frame_presented_once_and_acked_after_present() {
    let p = Producer::new("once", 4 * MB);
    let e = Endpoint::new();
    let a = surface(101, 11, 64, 32, (0, 0));
    let app = App::start(&p, e.port, &[]);
    wait("connected", 10, || *e.conns.lock().unwrap() == 1);
    for f in 1..=20u64 {
        p.publish(0, 0x1000, &a, f);
        wait(&format!("ACK {f}"), 5, || e.acks(101).contains(&(f, 11)));
    }
    std::thread::sleep(Duration::from_millis(300));
    let acks = e.acks(101);
    assert_eq!(
        acks,
        (1..=20).map(|f| (f, 11)).collect::<Vec<_>>(),
        "each frame once, in order"
    );
    drop(app);
}

#[test]
fn epoch_change_rebuilds_the_window() {
    let p = Producer::new("epoch", 4 * MB);
    let e = Endpoint::new();
    let app = App::start(&p, e.port, &[]);
    p.publish(0, 0x1000, &surface(101, 11, 64, 32, (0, 0)), 1);
    wait("ACK 1", 10, || e.acks(101).contains(&(1, 11)));
    let h1 = window_for(app.pid(), 101).unwrap().hwnd;
    p.publish(0, 0x1000, &surface(101, 12, 80, 40, (0, 0)), 2);
    wait("ACK of the new epoch", 5, || e.acks(101).contains(&(2, 12)));
    let w2 = window_for(app.pid(), 101).unwrap();
    assert_ne!(w2.hwnd, h1, "a new window");
    assert!(!unsafe { IsWindow(Some(h1)) }.as_bool(), "the old one destroyed");
    assert_eq!(w2.client, (80, 40));
}

#[test]
fn surface_leaving_destroys_its_window() {
    let p = Producer::new("leave", 4 * MB);
    let e = Endpoint::new();
    let app = App::start(&p, e.port, &[]);
    p.publish(0, 0x1000, &surface(101, 1, 64, 32, (0, 0)), 1);
    p.publish(1, 0x10000, &surface(202, 1, 64, 32, (0, 0)), 1);
    wait("two windows", 10, || surface_windows(app.pid()).len() == 2);
    let h = window_for(app.pid(), 202).unwrap().hwnd;
    p.withdraw(1);
    wait("one window", 5, || surface_windows(app.pid()).len() == 1);
    assert!(!unsafe { IsWindow(Some(h)) }.as_bool());
    assert!(window_for(app.pid(), 101).is_some());
}

#[test]
fn cap_evicts_hidden_then_rejects() {
    let p = Producer::new("cap", 4 * MB);
    let e = Endpoint::new();
    let app = App::start(&p, e.port, &["--window-cap", "2", "--seconds", "6"]);
    p.publish(0, 0x1000, &surface(101, 1, 64, 32, (0, 0)), 1);
    p.publish(1, 0x10000, &surface(202, 1, 64, 32, (0, 0)), 1);
    wait("two windows", 10, || surface_windows(app.pid()).len() == 2);
    let b = window_for(app.pid(), 202).unwrap().hwnd;
    post(b, WM_CLOSE, 0, 0);
    wait("202 hidden", 5, || !window_for(app.pid(), 202).unwrap().visible);
    p.publish(2, 0x20000, &surface(303, 1, 64, 32, (0, 0)), 1);
    wait("303 has a window", 5, || window_for(app.pid(), 303).is_some());
    assert!(!unsafe { IsWindow(Some(b)) }.as_bool(), "the closed window was evicted");
    p.publish(3, 0x30000, &surface(404, 1, 64, 32, (0, 0)), 1);
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        window_for(app.pid(), 404).is_none(),
        "past the cap with nothing to evict"
    );
    assert!(
        window_for(app.pid(), 202).is_none(),
        "the closed surface does not come back"
    );
    let s = app.finish();
    assert_eq!(
        (s["evicted"].as_str(), s["rejected"].as_str(), s["closed"].as_str()),
        ("1", "1", "1")
    );
}

#[test]
fn alt_f11_hides_and_shows() {
    let p = Producer::new("altf11", 4 * MB);
    let e = Endpoint::new();
    let app = App::start(&p, e.port, &[]);
    p.publish(0, 0x1000, &surface(101, 1, 64, 32, (0, 0)), 1);
    p.publish(1, 0x10000, &surface(202, 1, 64, 32, (0, 0)), 1);
    wait("two windows", 10, || {
        surface_windows(app.pid()).iter().filter(|w| w.visible).count() == 2
    });
    let a = window_for(app.pid(), 101).unwrap().hwnd;
    let alt = 1 << 29; // the context code: Alt is down
    post(a, WM_SYSKEYDOWN, 0x7a, alt | (0x57 << 16) | 1);
    wait("hidden", 5, || surface_windows(app.pid()).iter().all(|w| !w.visible));
    p.publish(0, 0x1000, &surface(101, 1, 64, 32, (0, 0)), 2);
    wait("ACKs go on while hidden", 5, || e.acks(101).contains(&(2, 1)));
    post(a, WM_SYSKEYDOWN, 0x7a, alt | (0x57 << 16) | 1);
    wait("shown", 5, || surface_windows(app.pid()).iter().all(|w| w.visible));
    assert!(e.inputs().is_empty(), "Alt+F11 never reaches macOS");
}

#[test]
fn input_is_mapped_onto_the_hid_axes() {
    let p = Producer::new("input", 4 * MB);
    let e = Endpoint::new();
    let app = App::start(&p, e.port, &[]);
    p.publish(0, 0x1000, &surface(101, 1, 64, 32, (11, -7)), 1);
    wait("ACK", 10, || e.acks(101).contains(&(1, 1)));
    let h = window_for(app.pid(), 101).unwrap().hwnd;
    post(h, WM_MOUSEMOVE, 0, (5 << 16) | 10); // client (10, 5): guest (21, -2) of a 1920x1080 display
    post(h, WM_KEYDOWN, 0x41, (0x1e << 16) | 1); // the key where A is
    post(h, WM_KEYUP, 0x41, (0x1e << 16) | 1 | (3 << 30));
    post(h, WM_MOUSEWHEEL, (120 << 16) as usize, (5 << 16) | 10);
    wait("four input records", 5, || e.inputs().len() == 4);
    let i = e.inputs();
    assert_eq!(
        i[0],
        Rec::Input {
            surface: 101,
            kind: 2,
            code: 0,
            x: 358,
            y: 0,
            buttons: 0,
            down: 0
        }
    );
    assert_eq!(
        i[1],
        Rec::Input {
            surface: 101,
            kind: 1,
            code: 0x04,
            x: 0,
            y: 0,
            buttons: 0,
            down: 1
        }
    );
    assert_eq!(
        i[2],
        Rec::Input {
            surface: 101,
            kind: 1,
            code: 0x04,
            x: 0,
            y: 0,
            buttons: 0,
            down: 0
        }
    );
    assert_eq!(
        i[3],
        Rec::Input {
            surface: 101,
            kind: 3,
            code: 0,
            x: 0,
            y: 120,
            buttons: 0,
            down: 0
        }
    );
}

#[test]
fn control_connects_after_the_relay_starts_late() {
    let p = Producer::new("late", 4 * MB);
    let port = free_port();
    let app = App::start(&p, port, &[]);
    p.publish(0, 0x1000, &surface(101, 1, 64, 32, (0, 0)), 1);
    wait("a window without a relay", 10, || window_for(app.pid(), 101).is_some());
    std::thread::sleep(Duration::from_secs(2));
    let e = Endpoint::on(port);
    wait("connected", 5, || *e.conns.lock().unwrap() == 1);
    p.publish(0, 0x1000, &surface(101, 1, 64, 32, (0, 0)), 2);
    wait("ACK after the late connection", 5, || e.acks(101).contains(&(2, 1)));
}
