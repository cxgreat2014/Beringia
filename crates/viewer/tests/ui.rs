// SPDX-License-Identifier: GPL-2.0-only
//! The window's content in egui_kittest (no display): the frame drawn at its zoom, centred at the top, the pointer
//! hidden over it; and the window's events (the key codes and pointer positions winit gives) writing their records to
//! a fake input device file, mapped through where the frame was drawn.
use std::fs::File;
use std::path::PathBuf;

use beringia_viewer::input::Input;
use beringia_viewer::window::{Session, View, Zoom, FRAME_LABEL};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use winit::event::MouseScrollDelta;
use winit::keyboard::KeyCode;

/// A fresh file standing in for /dev/beringia-input.
fn device(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("beringia-viewer-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    File::create(&p).unwrap();
    p
}

/// The device file's records: (type, code, x, y, buttons, down).
fn records(p: &PathBuf) -> Vec<(u32, u32, i32, i32, u32, u32)> {
    std::fs::read(p)
        .unwrap()
        .chunks(32)
        .map(|r| {
            let u = |i: usize| u32::from_le_bytes(r[i..i + 4].try_into().unwrap());
            (u(0), u(4), u(8) as i32, u(12) as i32, u(16), u(20))
        })
        .collect()
}

fn window(w: usize, h: usize, zoom: Zoom, dev: &PathBuf, ppp: f32) -> Harness<'static, Session> {
    let out = std::fs::OpenOptions::new().write(true).open(dev).unwrap();
    let session = Session::new(View::new(w, h, zoom, true), Input::new(w, h, Some(Box::new(out))), true);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(300.0, 200.0))
        .with_pixels_per_point(ppp)
        .build_ui_state(|ui, s: &mut Session| s.view.ui(ui), session);
    let rgb: Vec<u8> = (0..w * h * 3).map(|i| i as u8).collect();
    let ctx = harness.ctx.clone();
    harness.state_mut().view.show(&ctx, &rgb);
    harness.run();
    harness
}

#[test]
fn the_frame_is_drawn_at_its_zoom_centred_at_the_top() {
    let dev = device("draw");
    let harness = window(64, 48, Zoom { up: 2, down: 1 }, &dev, 1.0);
    let r = harness.get_by_label(FRAME_LABEL).rect();
    // the test's panel: 8 points in from each side, 284 wide
    assert_eq!((r.width(), r.height()), (128.0, 96.0));
    assert_eq!((r.left(), r.top()), (8.0 + (284.0 - 128.0) / 2.0, 8.0));
    assert_eq!(harness.state().view.origin, (86, 8));

    let harness = window(65, 48, Zoom { up: 1, down: 2 }, &dev, 2.0);
    let r = harness.get_by_label(FRAME_LABEL).rect();
    // every 2nd pixel: 33x24 pixels, at 2 pixels a point; the panel 568 pixels wide from pixel 16
    assert_eq!((r.width(), r.height()), (16.5, 12.0));
    assert_eq!(harness.state().view.origin, (16 + (568 - 33) / 2, 16));
}

#[test]
fn the_pointer_is_hidden_over_the_frame() {
    let dev = device("cursor");
    let mut harness = window(64, 48, Zoom { up: 1, down: 1 }, &dev, 1.0);
    harness.get_by_label(FRAME_LABEL).hover();
    harness.run();
    assert_eq!(harness.output().platform_output.cursor_icon, egui::CursorIcon::None);
    harness.hover_at(egui::pos2(2.0, 150.0));
    harness.run();
    assert_eq!(harness.output().platform_output.cursor_icon, egui::CursorIcon::Default);
}

#[test]
fn a_key_press_writes_its_records_to_the_device() {
    let dev = device("keys");
    let mut harness = window(64, 48, Zoom { up: 1, down: 1 }, &dev, 1.0);
    let s = harness.state_mut();
    s.key(KeyCode::SuperLeft, true);
    s.key(KeyCode::KeyQ, true);
    s.key(KeyCode::KeyQ, true); // auto-repeat
    s.key(KeyCode::KeyQ, false);
    s.key(KeyCode::SuperLeft, false);
    s.key(KeyCode::NumLock, true); // no key of input.rs's
    s.key(KeyCode::ShiftRight, true);
    s.focus_lost();
    assert_eq!(
        records(&dev),
        [
            (1, 0xe3, 0, 0, 0, 1),
            (1, 0x14, 0, 0, 0, 1),
            (1, 0x14, 0, 0, 0, 0),
            (1, 0xe3, 0, 0, 0, 0),
            (1, 0xe5, 0, 0, 0, 1),
            (1, 0xe5, 0, 0, 0, 0),
        ]
    );
}

#[test]
fn the_pointer_goes_through_where_the_frame_was_drawn() {
    let dev = device("pointer");
    let mut harness = window(64, 48, Zoom { up: 2, down: 1 }, &dev, 1.0);
    let (ox, oy) = harness.state().view.origin;
    let (ox, oy) = (ox as f64, oy as f64);
    let s = harness.state_mut();
    s.cursor(ox - 1.0, oy); // beside the frame: nothing
    s.cursor(ox + 2.0, oy + 4.5); // frame pixel (1, 2)
    s.cursor(ox + 2.0, oy + 4.5); // the same place again (winit on entering, on the focus): nothing
    s.button(1, true);
    s.cursor(ox + 500.0, oy - 50.0); // held: clamped
    s.button(1, false);
    s.cursor(ox, oy); // frame pixel (0, 0)
    s.scroll(MouseScrollDelta::LineDelta(0.0, 1.0));
    s.scroll(MouseScrollDelta::LineDelta(-0.5, 0.0));
    s.scroll(MouseScrollDelta::LineDelta(-0.5, 0.0));
    s.cursor(ox - 1.0, oy);
    s.button(3, true); // pressed beside the frame: not the frame's
    s.cursor(ox + 1.0, oy + 1.0);
    s.button(3, false);
    let keep = u32::MAX;
    let (x1, y2) = (32767 / 63, 2 * 32767 / 47);
    assert_eq!(
        records(&dev),
        [
            (2, 0, x1, y2, keep, 0),
            (2, 0, x1, y2, keep, 0),
            (2, 0, -1, -1, 1, 0),
            (2, 0, 32767, 0, keep, 0),
            (2, 0, -1, -1, 0, 0),
            (2, 0, 0, 0, keep, 0),
            (2, 0, 0, 0, keep, 0),
            (3, 0, 0, 120, 0, 0),
            (2, 0, 0, 0, keep, 0),
            (3, 0, 120, 0, 0, 0),
        ]
    );
}

#[test]
fn view_only_sends_nothing() {
    let dev = device("view-only");
    let w = std::fs::OpenOptions::new().write(true).open(&dev).unwrap();
    let mut s = Session::new(
        View::new(8, 8, Zoom { up: 1, down: 1 }, false),
        Input::new(8, 8, Some(Box::new(w))),
        false,
    );
    s.key(KeyCode::KeyA, true);
    s.cursor(1.0, 1.0);
    s.button(1, true);
    assert!(records(&dev).is_empty());
}
