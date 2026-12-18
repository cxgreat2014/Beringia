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

/// The first-run install as a sequence of pictures, for a film of it: the key typed into the form, the stages as
/// they went on the development PC (2026-12-18), the end. `<SHOT_DIR>/film-<zh|en>/NNN.png`, in order.
#[test]
#[ignore]
fn shots_film() {
    use beringia_app::i18n::Lang;
    const HOST: &str = r#"{"kind":"host","wsl":true,"distro":false,"kernel":"6.18.58.1-microsoft-standard-WSL2","reserved_gib":8,"memory_gb":64}"#;
    let line = |stage: &str, state: &str, progress: f32, message: &str| {
        format!(
            r#"{{"kind":"install","stage":"{stage}","state":"{state}","progress":{progress},"message":"{message}"}}"#
        )
    };
    for (lang, tag) in [(Lang::Zh, "zh"), (Lang::En, "en")] {
        let mut n = 0;
        let mut shot = |events: &[String], key: usize, pending: bool| {
            let json = format!(
                r#"{{"frames":[[{HOST},{{"kind":"wsl","up":false}}{}{}]]}}"#,
                if events.is_empty() { "" } else { "," },
                events.join(",")
            );
            let mut a = App::new(Box::new(FakeBackend::from_json(&json).unwrap()));
            a.state.theme_pin = Some(true);
            a.state.lang = lang;
            a.state.install_form.dir = "D:\\Beringia".into();
            a.state.install_form.free = Some(("D:\\Beringia".into(), 281 << 30));
            a.state.install_form.key = "k".repeat(key);
            a.state.install_pending = pending;
            let mut h = harness_of(a, 1.0);
            let dir = PathBuf::from(std::env::var("SHOT_DIR").expect("SHOT_DIR")).join(format!("film-{tag}"));
            std::fs::create_dir_all(&dir).unwrap();
            h.render()
                .expect("render")
                .save(dir.join(format!("{n:03}.png")))
                .unwrap();
            n += 1;
        };
        // the form: the key pasted
        for key in [0, 0, 64, 64] {
            shot(&[], key, false);
        }
        // the stages
        let mut done: Vec<String> = Vec::new();
        for stage in ["runtime.fetch", "runtime.import", "memory", "key"] {
            let mut now = done.clone();
            now.push(line(stage, "running", 0.0, ""));
            shot(&now, 0, true);
            done.push(line(stage, if stage == "memory" { "skipped" } else { "done" }, 1.0, ""));
        }
        for tenth in 0..=39 {
            let gb = 19.5 * tenth as f32 / 39.0;
            let mut now = done.clone();
            now.push(line("downloads", "running", gb / 19.5, &format!("{gb:.1} of 19.5 GB")));
            shot(&now, 0, true);
        }
        done.push(line("downloads", "done", 1.0, ""));
        let steps = [
            "runtime.link",
            "kdk.import",
            "key.check",
            "toolchain",
            "xnu.build",
            "kc.link",
            "update.unpack",
            "cryptexes",
            "image.build",
            "image.prepare",
        ];
        for (i, step) in steps.iter().enumerate() {
            let mut now = done.clone();
            now.push(line(
                "setup",
                "running",
                i as f32 / 10.0,
                &format!("{step}: starting {step}"),
            ));
            shot(&now, 0, true);
            shot(&now, 0, true);
        }
        done.push(line("setup", "done", 1.0, ""));
        // the end: the distribution is there
        let json = format!(
            r#"{{"frames":[[{},{{"kind":"wsl","up":true}},{{"kind":"status","state":"stopped","run_id":""}},{}]]}}"#,
            HOST.replace(r#""distro":false"#, r#""distro":true"#),
            done.join(",")
        );
        let mut a = App::new(Box::new(FakeBackend::from_json(&json).unwrap()));
        a.state.theme_pin = Some(true);
        a.state.lang = lang;
        a.state.install_form.dir = "D:\\Beringia".into();
        let mut h = harness_of(a, 1.0);
        let dir = PathBuf::from(std::env::var("SHOT_DIR").expect("SHOT_DIR")).join(format!("film-{tag}"));
        h.render().expect("render").save(dir.join("999.png")).unwrap();
    }
}
