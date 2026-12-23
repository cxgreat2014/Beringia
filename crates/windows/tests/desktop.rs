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

#[test]
fn live_switch_borderless_to_coherence_shows_windows() {
    // Regression E2E for v0.3.0 / 6.4: live-switching Hybrid (borderless) -> Coherence (windows) via the
    // Control Panel's BeringiaMode message must send a new Layout(Windows) to the displays agent, hide the
    // macOS desktop window, and materialize the migrated macOS windows as visible Windows HWNDs; switching
    // back to Hybrid must restore the desktop window.
    use beringia_displays::layout::{arrange, Inputs, Mode};
    use beringia_displays::proto::{format as fmt_msg, Msg, Reader, Win};
    use beringia_wire::VAIL2_DISPLAY2;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use windows::core::w;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, RegisterWindowMessageW};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let agent_port = listener.local_addr().unwrap().port();
    let modes: Arc<Mutex<Vec<Mode>>> = Arc::new(Mutex::new(Vec::new()));
    let d2_size: Arc<Mutex<Option<(u32, u32)>>> = Arc::new(Mutex::new(None));
    let modes_t = modes.clone();
    let d2_t = d2_size.clone();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_nodelay(true);
        let reader_stream = stream.try_clone().unwrap();
        let mut r = Reader::new();
        let mut seq = 0u64;
        for line in BufReader::new(reader_stream).lines().map_while(Result::ok) {
            if let Ok(Some(Msg::Layout {
                win_virtual,
                desktop,
                dpi,
                mode,
            })) = r.push(&line)
            {
                modes_t.lock().unwrap().push(mode);
                let inputs = Inputs {
                    win_virtual,
                    desktop,
                    dpi,
                    d1_w: 640,
                    d1_h: 360,
                    mode,
                };
                if let Some(a) = arrange(&inputs) {
                    *d2_t.lock().unwrap() = Some((a.d2_w, a.d2_h));
                    let _ = stream.write_all(
                        fmt_msg(&Msg::Display {
                            w: a.d2_w,
                            h: a.d2_h,
                            x: a.d2_x,
                            y: a.d2_y,
                            id: 0x3f0041,
                        })
                        .as_bytes(),
                    );
                    seq += 1;
                    let list = if mode == Mode::Windows {
                        vec![Win {
                            wid: 37,
                            pid: 100,
                            layer: 0,
                            x: 100,
                            y: 100,
                            w: 400,
                            h: 300,
                            order: 0,
                            title: "Finder".into(),
                        }]
                    } else {
                        vec![]
                    };
                    let _ = stream.write_all(fmt_msg(&Msg::Windows { seq, time: 0, list }).as_bytes());
                    if mode == Mode::Windows {
                        let _ = stream.write_all(fmt_msg(&Msg::Windows1 { seq, list: Vec::new() }).as_bytes());
                    }
                    let _ = stream.flush();
                }
            }
        }
    });

    let p = Producer::new("live_switch", 128 << 20);
    let e = Endpoint::new();
    let app = App::start(
        &p,
        e.port,
        &[
            "--mode",
            "borderless",
            "--agent-tcp",
            &format!("127.0.0.1:{agent_port}"),
        ],
    );
    p.publish(0, 0x1000, &surface(0, 1, 640, 360, (0, 0)), 1);
    wait("the desktop's first ACK", 10, || e.acks(0).contains(&(1, 1)));
    wait("initial Borderless layout sent to displays agent", 10, || {
        modes.lock().unwrap().contains(&Mode::Borderless)
    });
    let (d2_w, d2_h) = d2_size.lock().unwrap().unwrap();
    let d2_off = 0x1000 + 2 * (640 * 360 * 4) + 0x10000;
    let d2_surf = surface(VAIL2_DISPLAY2, 1, d2_w, d2_h, (0, 0));
    p.publish(1, d2_off, &d2_surf, 1);

    let desktop_hwnd = desktop_window(app.pid()).unwrap().hwnd;
    assert!(desktop_window(app.pid()).unwrap().visible);
    assert!(
        common::surface_windows(app.pid()).is_empty(),
        "no detached windows in initial borderless state"
    );

    // Hot-switch Hybrid (Borderless) -> Coherence (Windows)
    let mode_msg = unsafe { RegisterWindowMessageW(w!("BeringiaMode")) };
    unsafe {
        PostMessageW(Some(desktop_hwnd), mode_msg, WPARAM(2), LPARAM(0)).unwrap();
    }
    wait("Windows layout sent after live switch", 10, || {
        modes.lock().unwrap().contains(&Mode::Windows)
    });
    p.publish(1, d2_off, &d2_surf, 2);
    wait("desktop window hidden in Coherence mode", 5, || {
        desktop_window(app.pid()).is_some_and(|w| !w.visible)
    });
    wait("migrated Finder window visible in Coherence mode", 10, || {
        common::surface_windows(app.pid())
            .iter()
            .any(|w| w.title == "Finder" && w.visible)
    });

    // Hot-switch back Coherence (Windows) -> Hybrid (Borderless)
    unsafe {
        PostMessageW(Some(desktop_hwnd), mode_msg, WPARAM(1), LPARAM(0)).unwrap();
    }
    wait("desktop window visible again in Hybrid mode", 5, || {
        desktop_window(app.pid()).is_some_and(|w| w.visible)
    });
    p.publish(1, d2_off, &d2_surf, 3);
    wait("Coherence piece closed after switch back to Borderless", 5, || {
        common::surface_windows(app.pid()).is_empty()
    });
    drop(app);
}

#[test]
fn hybrid_manual_resize_sends_dynamic_resize_without_snapping_back() {
    // Regression E2E for v0.3.0 / 6.1: manually resizing the macOS desktop window in Hybrid (`borderless`) mode
    // must NOT snap back to the boot guest size, and must send Msg::Resize { w, h } (8-px aligned) to the guest
    // displays agent after the 250 ms debounce.
    use beringia_displays::layout::{arrange, Inputs};
    use beringia_displays::proto::{format as fmt_msg, Msg, Reader};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let agent_port = listener.local_addr().unwrap().port();
    let resizes: Arc<Mutex<Vec<(u32, u32)>>> = Arc::new(Mutex::new(Vec::new()));
    let resizes_t = resizes.clone();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_nodelay(true);
        let reader_stream = stream.try_clone().unwrap();
        let mut r = Reader::new();
        for line in BufReader::new(reader_stream).lines().map_while(Result::ok) {
            match r.push(&line) {
                Ok(Some(Msg::Layout {
                    win_virtual,
                    desktop,
                    dpi,
                    mode,
                })) => {
                    let inputs = Inputs {
                        win_virtual,
                        desktop,
                        dpi,
                        d1_w: 640,
                        d1_h: 360,
                        mode,
                    };
                    if let Some(a) = arrange(&inputs) {
                        let _ = stream.write_all(
                            fmt_msg(&Msg::Display {
                                w: a.d2_w,
                                h: a.d2_h,
                                x: a.d2_x,
                                y: a.d2_y,
                                id: 0x3f0041,
                            })
                            .as_bytes(),
                        );
                        let _ = stream.flush();
                    }
                }
                Ok(Some(Msg::Resize { w, h })) => {
                    resizes_t.lock().unwrap().push((w, h));
                }
                _ => {}
            }
        }
    });

    let p = Producer::new("dyn_resize", 16 << 20);
    let e = Endpoint::new();
    let app = App::start(
        &p,
        e.port,
        &[
            "--mode",
            "borderless",
            "--agent-tcp",
            &format!("127.0.0.1:{agent_port}"),
        ],
    );
    p.publish(0, 0x1000, &surface(0, 1, 640, 360, (0, 0)), 1);
    wait("the desktop's first ACK", 10, || e.acks(0).contains(&(1, 1)));

    let h = desktop_window(app.pid()).unwrap().hwnd;
    // Resize the window significantly wider & taller than 640x360.
    unsafe {
        SetWindowPos(h, None, 0, 0, 1120, 740, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE).unwrap();
    }
    wait("dynamic Msg::Resize sent after debounce", 5, || {
        !resizes.lock().unwrap().is_empty()
    });
    let (rw, rh) = *resizes.lock().unwrap().last().unwrap();
    assert_eq!(rw % 8, 0, "dynamic width must be 8-px aligned: {rw}");
    assert!(rw >= 640 && rh >= 480, "expected valid dynamic size, got {rw}x{rh}");
    // Confirm the desktop window stayed at the user's resized dimensions (no snap-back).
    let w = desktop_window(app.pid()).unwrap();
    assert!(
        w.client.0 >= 1000 && w.client.1 >= 650,
        "window snapped back: {:?}",
        w.client
    );
    drop(app);
}

#[test]
fn live_config_wm_copydata_updates_settings_without_restarting_window() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

    let p = Producer::new("live_cfg", 8 << 20);
    let e = Endpoint::new();
    let mut app = App::start(&p, e.port, &["--instance", "7", "--mode", "desktop"]);
    p.publish(0, 0x1000, &surface(0, 1, 320, 200, (0, 0)), 1);
    wait("the desktop's first ACK", 10, || e.acks(0).contains(&(1, 1)));

    // Non-matching instance must not accept the live config update.
    assert!(!beringia_windows::live_config::send(8, "display.refresh", "144"));

    let updates = [
        ("input.win_as_cmd", "false"),
        ("input.natural_scroll", "false"),
        ("input.scroll_speed", "fast"),
        ("input.ime_passthrough", "false"),
        ("share.clipboard", "false"),
        ("share.clipboard_files", "false"),
        ("sound.output", "Realtek Test Output"),
        ("sound.input", "USB Test Mic"),
        ("sound.mic_on_demand", "false"),
        ("display.menubar", "hidden"),
        ("display.refresh", "144"),
    ];
    for (k, v) in updates {
        assert!(
            beringia_windows::live_config::send(7, k, v),
            "WM_COPYDATA live config {k}={v} was not accepted"
        );
    }

    let h = desktop_window(app.pid()).unwrap().hwnd;
    unsafe {
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    let status = app.child.wait().unwrap();
    assert_eq!(status.code(), Some(0), "window exited abnormally: {status:?}");
}

#[test]
fn section_stopped_closes_window_automatically() {
    // Regression E2E for GitHub Issue #1: when the relay stops the VAIL2 section (macOS shut down or
    // `beringia stop --run`) and no replacement relay takes over within the 3 s grace window, the desktop window
    // must exit automatically instead of staying frozen on the last frame.
    let p = Producer::new("issue1_stop", 8 << 20);
    let e = Endpoint::new();
    let mut app = App::start(&p, e.port, &["--instance", "11", "--mode", "desktop"]);
    p.publish(0, 0x1000, &surface(0, 1, 320, 200, (0, 0)), 1);
    wait("the desktop's first ACK", 10, || e.acks(0).contains(&(1, 1)));
    assert!(desktop_window(app.pid()).is_some());

    p.stop();
    wait("desktop window exits after relay stop", 10, || {
        app.child.try_wait().ok().flatten().is_some()
    });
    let status = app.child.wait().unwrap();
    assert_eq!(
        status.code(),
        Some(0),
        "expected clean exit after relay stop: {status:?}"
    );
}
