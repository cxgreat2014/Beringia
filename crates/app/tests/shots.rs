// SPDX-License-Identifier: GPL-2.0-only
//! Pictures of every screen of the design canvas, rendered as the window draws them (wgpu), for side-by-side review
//! against the canvas's own renders. Windows only (a GPU adapter, WARP at worst); not part of the suite:
//! `SHOT_DIR=<dir> cargo test --test shots -- --ignored` writes <dir>/<Screen>[Dark].png at 1240 × 800.
#![cfg(windows)]
use std::path::PathBuf;

use beringia_app::app::{App, Page};
use beringia_app::backend::fake::FakeBackend;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

fn app(script: &str, light: bool) -> App {
    // SCRIPT_DIR: the scripts beside the copied test program (the build's own path is a WSL one)
    let dir = std::env::var("SCRIPT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/scripts"));
    let path = dir.join(script);
    let mut a = App::new(Box::new(FakeBackend::from_script(&path).unwrap()));
    a.state.theme_pin = Some(light);
    a
}

fn save(h: &mut Harness<'_, App>, name: &str, light: bool) {
    let dir = PathBuf::from(std::env::var("SHOT_DIR").expect("SHOT_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}{}.png", if light { "" } else { "Dark" }));
    h.render().expect("render").save(&file).unwrap();
}

fn screen(script: &str, light: bool, page: Page, dev: bool) -> Harness<'static, App> {
    let mut a = app(script, light);
    a.state.page = page;
    a.state.dev_mode = dev;
    let mut h = Harness::builder()
        .with_size(egui::vec2(1168.0, 728.0))
        .wgpu()
        .build_ui_state(
            // as main.rs: the whole viewport (the harness's panel has a margin, its clip with it)
            |ui, a: &mut App| {
                let r = ui.ctx().content_rect();
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                child.set_clip_rect(r);
                a.frame(&mut child);
            },
            a,
        );
    for _ in 0..8 {
        h.run();
    }
    h
}

#[test]
#[ignore]
fn shots() {
    for light in [true, false] {
        let mut h = screen("demo_running.json", light, Page::Overview, false);
        save(&mut h, "Main", light);
        let mut h = screen("demo_off.json", light, Page::Overview, false);
        save(&mut h, "OverviewOff", light);
        let mut h = screen("demo_running.json", light, Page::Settings, false);
        save(&mut h, "Settings", light);
        let mut h = screen("demo_running.json", light, Page::Storage, false);
        save(&mut h, "Storage", light);
        h.get_by_label("新建系统盘").click();
        for _ in 0..4 {
            h.run();
        }
        save(&mut h, "NewDisk", light);
        let mut h = screen("demo_running.json", light, Page::Updates, false);
        save(&mut h, "Updates", light);
        let mut h = screen("demo_running.json", light, Page::Queue, true);
        save(&mut h, "DevQueue", light);
        for (script, name) in [("demo_running.json", "Tray"), ("demo_off.json", "TrayOff")] {
            let mut h = Harness::builder()
                .with_size(egui::Vec2::from(beringia_app::tray::panel::SIZE))
                .wgpu()
                .build_ui_state(
                    |ui, a: &mut App| {
                        let r = ui.ctx().content_rect();
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                        child.set_clip_rect(r);
                        a.panel_frame(&mut child);
                    },
                    app(script, light),
                );
            for _ in 0..8 {
                h.run();
            }
            save(&mut h, name, light);
        }
    }
}
