// SPDX-License-Identifier: GPL-2.0-only
//! The screens against the design canvas, measured: every text the window draws (its galleys, from one frame's
//! shapes) with its box, size, family and color, at the canvas's window size (1168 × 728: the artboard's 1240 × 800
//! less its 36-point desktop margin). `FID_DIR=<dir> cargo test --test fidelity -- --ignored --nocapture` writes
//! <dir>/<Screen>[Dark].json (FID_PPP=1.5: at 150 %); the canvas's side is r0's fid/ref2/boxes (Edge, the same font files).
use std::path::PathBuf;

use beringia_app::app::{App, Page};
use beringia_app::backend::fake::FakeBackend;
use egui::epaint::Shape;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

pub const WINDOW: egui::Vec2 = egui::vec2(1168.0, 728.0);

fn app(script: &str, light: bool) -> App {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scripts")
        .join(script);
    let mut a = App::new(Box::new(FakeBackend::from_script(&path).unwrap()));
    a.state.theme_pin = Some(light);
    a
}

/// The display's scale (FID_PPP, default 1): the layout is in points, the same at 125 % and 150 %.
fn ppp() -> f32 {
    std::env::var("FID_PPP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0)
}

fn screen(script: &str, light: bool, page: Page, dev: bool) -> Harness<'static, App> {
    let mut a = app(script, light);
    a.state.page = page;
    a.state.dev_mode = dev;
    let mut h = Harness::builder()
        .with_size(WINDOW)
        .with_pixels_per_point(ppp())
        .build_ui_state(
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

/// The tray's panel at its own size (400 × 540, the canvas's Tray artboard less its margin).
fn tray(script: &str, light: bool) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size(egui::Vec2::from(beringia_app::tray::panel::SIZE))
        .with_pixels_per_point(ppp())
        .build_ui_state(
            // the whole window, as main.rs's CentralPanel with Frame::NONE (the harness's own has a margin of 8)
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
    h
}

fn texts(shape: &Shape, out: &mut Vec<String>) {
    match shape {
        Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
        Shape::Text(t) => {
            let text = t.galley.job.text.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.is_empty() {
                return;
            }
            let r = t.galley.rect.translate(t.pos.to_vec2());
            let f = t.galley.job.sections.first().map(|s| &s.format);
            let size = f.map_or(0.0, |f| f.font_id.size);
            let family = f.map_or(String::new(), |f| format!("{}", f.font_id.family));
            let c = f.map_or(t.fallback_color, |f| f.color);
            let tracking = f.map_or(0.0, |f| f.extra_letter_spacing);
            out.push(format!(
                "{{\"text\":{},\"x\":{:.2},\"y\":{:.2},\"w\":{:.2},\"h\":{:.2},\"size\":{},\"family\":{},\"color\":\"rgba({},{},{},{:.2})\",\"tracking\":{}}}",
                serde_json::to_string(&text).unwrap(),
                r.min.x, r.min.y, r.width(), r.height(), size,
                serde_json::to_string(&family).unwrap(),
                c.r(), c.g(), c.b(), c.a() as f32 / 255.0, tracking
            ));
        }
        _ => {}
    }
}

fn dump(h: &Harness<'_, App>, name: &str, light: bool) {
    let Ok(dir) = std::env::var("FID_DIR") else { return };
    let mut out = Vec::new();
    for s in &h.output().shapes {
        texts(&s.shape, &mut out);
    }
    std::fs::create_dir_all(&dir).unwrap();
    let file = PathBuf::from(dir).join(format!("{name}{}.json", if light { "" } else { "Dark" }));
    std::fs::write(&file, format!("[{}]", out.join(",\n"))).unwrap();
    println!("{}: {} texts", file.display(), out.len());
}

#[test]
#[ignore]
fn fidelity_dump() {
    for light in [true, false] {
        dump(
            &screen("demo_running.json", light, Page::Overview, false),
            "Main",
            light,
        );
        dump(
            &screen("demo_off.json", light, Page::Overview, false),
            "OverviewOff",
            light,
        );
        dump(
            &screen("demo_running.json", light, Page::Settings, false),
            "Settings",
            light,
        );
        let mut h = screen("demo_running.json", light, Page::Storage, false);
        dump(&h, "Storage", light);
        h.get_by_label("新建系统盘").click();
        for _ in 0..4 {
            h.run();
        }
        dump(&h, "NewDisk", light);
        dump(
            &screen("demo_running.json", light, Page::Updates, false),
            "Updates",
            light,
        );
        dump(
            &screen("demo_running.json", light, Page::Queue, true),
            "DevQueue",
            light,
        );
        dump(&tray("demo_running.json", light), "Tray", light);
        dump(&tray("demo_off.json", light), "TrayOff", light);
    }
}
