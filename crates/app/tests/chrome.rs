// SPDX-License-Identifier: GPL-2.0-only
use beringia_app::chrome::{title_area, WindowCmd};
use beringia_app::i18n::Lang;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

#[test]
fn traffic_lights_emit_window_cmds() {
    for (label, want) in [
        ("关闭", WindowCmd::Close),
        ("最小化", WindowCmd::Minimise),
        ("缩放", WindowCmd::Zoom),
    ] {
        let mut harness = Harness::new_ui_state(
            |ui, cmds: &mut Vec<WindowCmd>| {
                if let Some(c) = title_area(ui, Lang::Zh) {
                    cmds.push(c);
                }
            },
            Vec::new(),
        );
        harness.get_by_label(label).click();
        harness.run();
        assert_eq!(harness.state(), &vec![want], "{label}");
    }
}

#[test]
fn english_labels_too() {
    let mut harness = Harness::new_ui_state(
        |ui, cmds: &mut Vec<WindowCmd>| {
            if let Some(c) = title_area(ui, Lang::En) {
                cmds.push(c);
            }
        },
        Vec::new(),
    );
    harness.get_by_label("Close").click();
    harness.run();
    assert_eq!(harness.state(), &vec![WindowCmd::Close]);
}
