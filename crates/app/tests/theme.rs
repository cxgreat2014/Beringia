// SPDX-License-Identifier: GPL-2.0-only
//! The palette is the design canvas's (r0/scratchpad/sdd/2026-12-14-gui-v1/canvas, plan.md Global Constraints).
use beringia_app::theme::Theme;
use egui::Color32;

fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

#[test]
fn palette_light_matches_spec() {
    let p = Theme { light: true }.palette();
    assert_eq!(p.accent, rgb(0x0071E3));
    assert_eq!(p.accent_pressed, rgb(0x0058B0));
    assert_eq!(p.green, rgb(0x34C759));
    assert_eq!(p.green_text, rgb(0x1F7A35));
    assert_eq!(p.orange, rgb(0xFF9F0A));
    assert_eq!(p.red, rgb(0xFF3B30));
    assert_eq!(p.purple, rgb(0xAF52DE));
    assert_eq!(p.text, rgb(0x1D1D1F));
    assert_eq!(p.text2, rgb(0x6E6E73));
    assert_eq!(p.card, Color32::from_rgba_unmultiplied(255, 255, 255, 219)); // white 86 %
    assert_eq!(p.sidebar, Color32::from_rgba_unmultiplied(255, 255, 255, 148)); // 58 %
    assert_eq!(p.log_bg, rgb(0x1D1D1F));
    assert_eq!(p.link_on_log, rgb(0x64A8FF));
}

#[test]
fn palette_dark_matches_spec() {
    let p = Theme { light: false }.palette();
    assert_eq!(p.accent, rgb(0x0A84FF));
    assert_eq!(p.link, rgb(0x409CFF));
    assert_eq!(p.green, rgb(0x30D158));
    assert_eq!(p.red, rgb(0xFF453A));
    assert_eq!(p.text, rgb(0xF5F5F7));
    assert_eq!(p.text2, rgb(0x98989D));
    assert_eq!(p.card, Color32::from_rgba_unmultiplied(255, 255, 255, 18)); // white 7 %
    assert_eq!(p.segment_selected, rgb(0x636366));
}

#[test]
fn radii_and_sizes_match_spec() {
    use beringia_app::theme::{metrics, Metrics};
    let m: Metrics = metrics();
    assert_eq!(
        (m.window_radius, m.sidebar_radius, m.card_radius, m.list_radius),
        (26.0, 18.0, 22.0, 16.0)
    );
    assert_eq!(m.sidebar_width, 244.0);
    assert_eq!((m.default_size, m.min_size), ([1168.0, 728.0], [960.0, 640.0]));
}

/// Over Acrylic (ACRYLIC_PASSES = 0.34), the window's fill is lowered so the frosted desktop shows through clearly.
#[test]
fn the_window_over_acrylic_lets_the_canvass_share_through() {
    use beringia_app::theme::{over_acrylic, Theme};
    let light = over_acrylic(Theme { light: true }.palette().window).to_srgba_unmultiplied();
    let dark = over_acrylic(Theme { light: false }.palette().window).to_srgba_unmultiplied();
    // its color stays the canvas's, but for the rounding of a premultiplied Color32
    for (got, want) in light[..3].iter().zip([246u8, 247, 250]) {
        assert!((*got as i32 - want as i32).abs() <= 4, "{light:?}");
    }
    assert!((light[3] as i32 - 46).abs() <= 2, "{light:?}");
    assert!((dark[3] as i32 - 90).abs() <= 2, "{dark:?}");
}

/// Guardrail: locks Acrylic translucency budgets for light & dark themes (window fill, sidebar, cards, and
/// end-to-end effective desktop passthrough) so future UI refreshes cannot silently make the panel opaque.
#[test]
fn acrylic_palette_locks_translucency_budget() {
    use beringia_app::theme::{effective_glass_passthrough, over_acrylic, with_acrylic, Theme, ACRYLIC_PASSES};

    const { assert!(ACRYLIC_PASSES <= 0.36) };

    let light = with_acrylic(Theme { light: true }.palette(), true);
    let light_win_a = over_acrylic(light.window).a();
    let light_side_a = light.sidebar.a();
    let light_card_a = light.card.a();
    let light_box_a = light.sidebar_box.a();

    assert!(
        light_win_a <= 50,
        "light Acrylic window alpha too opaque: {light_win_a}"
    );
    assert!(
        light_side_a <= 80,
        "light Acrylic sidebar alpha too opaque: {light_side_a}"
    );
    assert!(
        light_card_a <= 148,
        "light Acrylic card alpha too opaque: {light_card_a}"
    );
    assert!(
        light_box_a <= 108,
        "light Acrylic sidebar_box alpha too opaque: {light_box_a}"
    );

    let pt_margin = effective_glass_passthrough(light_win_a, 0);
    let pt_sidebar = effective_glass_passthrough(light_win_a, light_side_a);
    let pt_card = effective_glass_passthrough(light_win_a, light_card_a);
    assert!(
        pt_margin >= 0.26,
        "light window margin passthrough too low: {pt_margin:.3}"
    );
    assert!(pt_sidebar >= 0.18, "light sidebar passthrough too low: {pt_sidebar:.3}");
    assert!(pt_card >= 0.11, "light card passthrough too low: {pt_card:.3}");

    let dark = with_acrylic(Theme { light: false }.palette(), false);
    let dark_win_a = over_acrylic(dark.window).a();
    let dark_side_a = dark.sidebar.a();
    let dark_card_a = dark.card.a();
    assert!(dark_win_a <= 50, "dark Acrylic window alpha too opaque: {dark_win_a}");
    assert!(
        dark_side_a <= 24,
        "dark Acrylic sidebar alpha too opaque: {dark_side_a}"
    );
    assert!(dark_card_a <= 28, "dark Acrylic card alpha too opaque: {dark_card_a}");
    let pt_dark_margin = effective_glass_passthrough(dark_win_a, 0);
    assert!(
        pt_dark_margin >= 0.26,
        "dark window margin passthrough too low: {pt_dark_margin:.3}"
    );
}

/// Guardrail: when `state.backdrop == true` (Windows Acrylic active), `App::frame()` must NEVER paint an opaque
/// fallback `beringia-ground` texture and must paint the full-window background rect with low alpha (<= 50).
#[test]
fn backdrop_frame_never_paints_opaque_ground_or_heavy_window_fill() {
    use beringia_app::app::App;
    use beringia_app::backend::fake::FakeBackend;

    for light in [true, false] {
        let mut app = App::new(Box::new(FakeBackend::default()));
        app.state.backdrop = true;
        app.state.theme_pin = Some(light);
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1168.0, 728.0),
            )),
            ..Default::default()
        };
        // Frame 1 installs fonts; frame 2 paints the actual UI.
        let mut out1 = ctx.run_ui(raw.clone(), |ui| {
            let _ = app.frame(ui);
        });
        out1.textures_delta.clear();
        let mut out = ctx.run_ui(raw, |ui| {
            let _ = app.frame(ui);
        });
        out.textures_delta.clear();

        // Inspect the full-window rect_filled shape emitted by App::frame()
        let mut saw_window_fill = false;
        let mut saw_flush_sidebar = false;
        for clipped in &out.shapes {
            if let egui::Shape::Rect(r) = &clipped.shape {
                if r.rect.left() == 0.0
                    && r.rect.top() == 0.0
                    && (r.rect.width() - 244.0).abs() <= 1.0
                    && r.rect.height() >= 727.0
                {
                    saw_flush_sidebar = true;
                }
                if r.rect.width() >= 1160.0 && r.rect.height() >= 720.0 && r.fill != Color32::TRANSPARENT {
                    saw_window_fill = true;
                    let a = r.fill.a();
                    assert!(
                        a <= 50,
                        "light={light}: full-window backdrop fill alpha regressed to {a} (expected <= 50)"
                    );
                }
            }
            if let egui::Shape::Mesh(m) = &clipped.shape {
                // If an opaque fallback ground image were drawn across the whole window, it would be a full-window textured mesh.
                let bounds = m.calc_bounds();
                assert!(
                    !(bounds.width() >= 1160.0 && bounds.height() >= 720.0),
                    "light={light}: opaque fallback ground texture was drawn while backdrop == true"
                );
            }
        }
        assert!(
            saw_window_fill,
            "light={light}: expected translucent full-window fill rect"
        );
        assert!(
            saw_flush_sidebar,
            "light={light}: sidebar must sit flush at (0,0) with zero outer window moat"
        );
    }
}

/// Guardrail: `crates/app/src/main.rs` must keep the OpenGL Glow renderer, transparent viewport, zero clear_color,
/// and Win32 DWM Acrylic (`DWMSBT_TRANSIENTWINDOW` + `DwmExtendFrameIntoClientArea`) contract intact.
#[test]
fn main_rs_preserves_glow_transparent_acrylic_contract() {
    let main_rs = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/main.rs")).unwrap();
    for needle in [
        "renderer: eframe::Renderer::Glow",
        ".with_transparent(true)",
        "DWMSBT_TRANSIENTWINDOW",
        "DwmExtendFrameIntoClientArea",
        "DWMWCP_ROUND",
        "DWMWA_WINDOW_CORNER_PREFERENCE",
        "[0.0, 0.0, 0.0, 0.0]",
    ] {
        assert!(
            main_rs.contains(needle),
            "crates/app/src/main.rs lost required glass transparency contract: `{needle}`"
        );
    }
}
