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

/// Over Acrylic (which lets half of the desktop through) the window's fill lets as much through as the canvas's
/// rgba(246,247,250,.72) and rgba(30,30,34,.78) do over a blurred desktop: 28 % and 22 %.
#[test]
fn the_window_over_acrylic_lets_the_canvass_share_through() {
    use beringia_app::theme::{over_acrylic, Theme};
    let light = over_acrylic(Theme { light: true }.palette().window).to_srgba_unmultiplied();
    let dark = over_acrylic(Theme { light: false }.palette().window).to_srgba_unmultiplied();
    // its color stays the canvas's, but for the rounding of a premultiplied Color32
    for (got, want) in light[..3].iter().zip([246u8, 247, 250]) {
        assert!((*got as i32 - want as i32).abs() <= 2, "{light:?}");
    }
    assert!((light[3] as i32 - 112).abs() <= 1, "{light:?}");
    assert!((dark[3] as i32 - 143).abs() <= 1, "{dark:?}");
}
