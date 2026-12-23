// SPDX-License-Identifier: GPL-2.0-only
//! The tray's panel (canvas: Tray, TrayOff), the status pill (off by default, user 2026-12-14) and the single instance.
use std::path::PathBuf;
use std::time::Duration;

use beringia_app::app::{App, AppState};
use beringia_app::backend::fake::FakeBackend;
use beringia_app::instance::{claim, Claim};
use beringia_app::model::Action;
use beringia_app::tray::pill;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

fn panel(script: &str, light: bool) -> Harness<'static, App> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scripts")
        .join(script);
    let mut a = App::new(Box::new(FakeBackend::from_script(&path).unwrap()));
    a.state.theme_pin = Some(light);
    let mut h = Harness::builder()
        .with_size(egui::Vec2::from(beringia_app::tray::panel::SIZE))
        .build_ui_state(
            |ui, a: &mut App| {
                a.panel_frame(ui);
            },
            a,
        );
    h.run();
    h
}

fn has(h: &Harness<'_, App>, labels: &[&str]) {
    for l in labels {
        assert!(
            h.query_all_by_label_contains(l).next().is_some(),
            "no {l:?} in the panel"
        );
    }
}

#[test]
fn tray_panel_running() {
    for light in [true, false] {
        let h = panel("demo_running.json", light);
        has(
            &h,
            &[
                "我的 Mac",
                "正在运行",
                "打开 Beringia",
                "窗口模式",
                "半融合",
                "打开桌面",
                "睡眠",
                "重启",
                "关机",
                "处理器",
                "内存",
                "系统日志",
            ],
        );
    }
}

#[test]
fn tray_panel_off() {
    for light in [true, false] {
        let mut h = panel("demo_off.json", light);
        has(
            &h,
            &[
                "已关机",
                "打开 Beringia",
                "启动前检查",
                "可以启动",
                "系统日志 · 上次运行",
            ],
        );
        // the disc over the picture and the capsule under it
        assert_eq!(h.query_all_by_label("启动").count(), 2);
        h.query_all_by_label("启动").last().unwrap().click();
        h.run();
        assert_eq!(h.state().backend_actions(), vec![Action::Start]);
    }
}

#[test]
fn pill_off_by_default() {
    let mut s = AppState::default();
    assert!(!s.pill);
    assert!(!pill::visible(&s));
    s.pill = true;
    assert!(pill::visible(&s));
}

#[test]
fn single_instance() {
    let name = format!("beringia-test-{}", std::process::id());
    let first = claim(&name).unwrap();
    let Claim::First(waiter) = first else {
        panic!("the first claim is the first")
    };
    match claim(&name).unwrap() {
        Claim::Second => {}
        Claim::First(_) => panic!("a second claim while the first holds must be Second"),
    }
    assert!(
        waiter.wait(Duration::from_secs(3)),
        "the second launch signals the first"
    );
}
