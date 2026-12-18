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
    screen_with(script, light, page, dev, beringia_app::i18n::Lang::Zh, 1.0)
}

/// A screen in a language and at a display scale (G6's acceptance: zh and en, 100 % and 150 %).
fn screen_with(
    script: &str,
    light: bool,
    page: Page,
    dev: bool,
    lang: beringia_app::i18n::Lang,
    ppp: f32,
) -> Harness<'static, App> {
    let mut a = app(script, light);
    a.state.page = page;
    a.state.dev_mode = dev;
    a.state.lang = lang;
    harness_of(a, ppp)
}

/// The window over an app as it is.
fn harness_of(a: App, ppp: f32) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size(egui::vec2(1168.0, 728.0))
        .with_pixels_per_point(ppp)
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

/// English and 150 %: every page once, light.
#[test]
#[ignore]
fn shots_en_and_150() {
    use beringia_app::i18n::Lang;
    let pages = [
        ("demo_running.json", Page::Overview, "Main"),
        ("demo_off.json", Page::Overview, "OverviewOff"),
        ("demo_running.json", Page::Settings, "Settings"),
        ("demo_running.json", Page::Storage, "Storage"),
        ("demo_running.json", Page::Updates, "Updates"),
        ("demo_running.json", Page::Queue, "DevQueue"),
        ("demo_running.json", Page::Prefs, "Prefs"),
    ];
    for (script, page, name) in pages {
        let mut h = screen_with(script, true, page, true, Lang::En, 1.0);
        save(&mut h, &format!("{name}En"), true);
        let mut h = screen_with(script, true, page, true, Lang::Zh, 1.5);
        save(&mut h, &format!("{name}150"), true);
    }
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

/// The first-run install's page: its form (with the memory question), an install under way, one that failed, one
/// that finished; 简体中文 light and dark, English light.
#[test]
#[ignore]
fn shots_install() {
    use beringia_app::i18n::Lang;
    let states = [
        ("first_run_no_memory.json", "InstallForm", false),
        ("first_run_running.json", "InstallRunning", true),
        ("first_run_failed.json", "InstallFailed", true),
        ("first_run_done.json", "InstallDone", true),
    ];
    for (lang, light, suffix) in [(Lang::Zh, true, ""), (Lang::Zh, false, ""), (Lang::En, true, "En")] {
        for (script, name, pending) in states {
            let mut a = app(script, light);
            a.state.lang = lang;
            a.state.install_form.dir = "D:\\Beringia".into();
            a.state.install_form.free = Some(("D:\\Beringia".into(), 281 << 30));
            a.state.install_form.key = "0123456789abcdef".repeat(3);
            a.state.install_form.show_key = true;
            a.state.install_form.wslconfig = Some("[wsl2]\nmemory=8GB\nprocessors=12\n".into());
            a.state.install_pending = pending;
            let mut h = harness_of(a, 1.0);
            save(&mut h, &format!("{name}{suffix}"), light);
        }
    }
}
