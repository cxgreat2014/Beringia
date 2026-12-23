// SPDX-License-Identifier: GPL-2.0-only
//! Colors and sizes of the design canvas (r0/scratchpad/sdd/2026-12-14-gui-v1/canvas: Main, MainDark and the rest).
//! Light or dark follows Windows (AppsUseLightTheme, through egui's system theme) unless Settings pins one.
use egui::Color32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub light: bool,
}

/// Every color a screen paints; nothing else picks a color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub accent: Color32,
    pub accent_pressed: Color32,
    /// links and the selected sidebar row's text
    pub link: Color32,
    pub green: Color32,
    /// text on a green tint ("正在运行")
    pub green_text: Color32,
    pub orange: Color32,
    pub red: Color32,
    pub purple: Color32,
    pub text: Color32,
    pub text2: Color32,
    pub text3: Color32,
    pub separator: Color32,
    pub card: Color32,
    pub sidebar: Color32,
    pub window: Color32,
    /// buttons and segmented controls' track
    pub fill: Color32,
    pub segment_selected: Color32,
    pub chart_bg: Color32,
    pub chart_grid: Color32,
    pub idle: Color32,
    pub log_bg: Color32,
    pub log_text: Color32,
    pub link_on_log: Color32,
    pub traffic: [Color32; 3],
    /// cards' `0 2px 16px` shadow
    pub card_shadow: Color32,
    /// the live dot and "正常关机" on the dark log (#30d158 in both)
    pub green_live: Color32,
    /// "可以启动"
    pub green_ok: Color32,
    /// the memory line
    pub green_line: Color32,
    /// the off chip's text
    pub chip_off_text: Color32,
    /// round buttons that can't act
    pub disabled_icon: Color32,
    /// the per-core bars' track
    pub core_track: Color32,
    /// names in the memory list
    pub text_list: Color32,
    /// the memory list's row rules
    pub row_line: Color32,
    /// the charts' hairline
    pub chart_edge: Color32,
    pub log_title: Color32,
    /// the last run's summary on the log
    pub log_dim: Color32,
    /// the log card's hairline (dark only)
    pub log_edge: Option<Color32>,
    /// the window's ring and the sidebar's inner hairline
    pub window_ring: Color32,
    pub sidebar_ring: Color32,
    /// the selected sidebar row's tint
    pub nav_selected: Color32,
    /// the sidebar's badge
    pub badge: Color32,
    /// the sidebar's lower box (macOS, developer mode)
    pub sidebar_box: Color32,
    /// popup buttons, steppers, the slider's knob ground
    pub control_bg: Color32,
    /// controls' hairline ring
    pub control_ring: Color32,
    /// tracks: slider, switch off, the disk bar
    pub track: Color32,
    /// accent-tinted buttons and chips: ground and text
    pub tint_bg: Color32,
    pub tint_text: Color32,
    /// the "restart to apply" chip: ground and text
    pub warn_bg: Color32,
    pub warn_text: Color32,
    /// errors in text
    pub red_text: Color32,
    /// the neutral capsule (在资源管理器中显示): ground and ring
    pub button_bg: Color32,
    pub button_ring: Color32,
    /// insets inside cards (the reinstall steps, the queue's running job)
    pub inset: Color32,
    pub inset2: Color32,
    /// sheets and the tray panel
    pub sheet: Color32,
    pub panel: Color32,
    /// the storage card's drive icon: its tile and its ink
    pub drive_icon_bg: Color32,
    pub drive_icon: Color32,
    /// the canvas's ground behind the glass: a base and three soft color fields (centre in the window's fraction,
    /// radius as a fraction of its diagonal, color)
    pub ground: Color32,
    pub fields: [(f32, f32, f32, Color32); 3],
    /// the tray's power tiles and figure tiles
    pub tile: Color32,
    pub indigo: Color32,
}

/// The share of what is behind it that Windows' Acrylic (the window's system backdrop) lets through; its tint is
/// the rest. Lowered to 0.34 (from 0.50) so the window's own fill stays lighter and lets more of the frosted desktop
/// show through clearly over Windows Acrylic.
pub const ACRYLIC_PASSES: f32 = 0.34;

/// The canvas's translucent `c`, which lies over the desktop only blurred, for a window over Acrylic, whose tint
/// already hides part of the desktop: the alpha that lets the desktop shine through cleanly.
pub fn over_acrylic(c: Color32) -> Color32 {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let through = ((1.0 - a as f32 / 255.0) / ACRYLIC_PASSES).min(1.0);
    Color32::from_rgba_unmultiplied(r, g, b, ((1.0 - through) * 255.0).round() as u8)
}

/// Effective fraction of the desktop behind the window that shines through Windows Acrylic + window fill + a UI layer
/// (sidebar or card). Used by `tests/theme.rs` to lock minimum frosted-glass translucency against regressions.
pub fn effective_glass_passthrough(window_alpha: u8, layer_alpha: u8) -> f32 {
    ACRYLIC_PASSES * (1.0 - window_alpha as f32 / 255.0) * (1.0 - layer_alpha as f32 / 255.0)
}

/// Adjust a palette when Windows Acrylic backdrop is active: keeps cards, the sidebar, and dark-mode window backing
/// visibly translucent (macOS frosted-glass depth) instead of stacking heavy fills on top of Acrylic's own tint.
pub fn with_acrylic(mut p: Palette, light: bool) -> Palette {
    if light {
        p.sidebar = white(30);
        p.card = white(56);
        p.sidebar_box = white(40);
    } else {
        // Dark mode: lower base window alpha so `over_acrylic(p.window)` stays airy (~11%) over dark Acrylic.
        p.window = Color32::from_rgba_unmultiplied(30, 30, 34, 178);
        p.sidebar = white(6);
        p.card = white(8);
        p.sidebar_box = white(7);
    }
    p
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// white or black at `percent` opacity, as the canvas's rgba() values
fn white(percent: u32) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, ((percent * 255 + 50) / 100) as u8)
}
fn black(percent: u32) -> Color32 {
    Color32::from_rgba_unmultiplied(0, 0, 0, ((percent * 255 + 50) / 100) as u8)
}

impl Theme {
    pub fn palette(&self) -> Palette {
        let traffic = [rgb(0xFF5F57), rgb(0xFEBC2E), rgb(0x28C840)];
        if self.light {
            Palette {
                accent: rgb(0x0071E3),
                accent_pressed: rgb(0x0058B0),
                link: rgb(0x0058B0),
                green: rgb(0x34C759),
                green_text: rgb(0x1F7A35),
                orange: rgb(0xFF9F0A),
                red: rgb(0xFF3B30),
                purple: rgb(0xAF52DE),
                text: rgb(0x1D1D1F),
                text2: rgb(0x6E6E73),
                text3: rgb(0x8E8E93),
                separator: black(10),
                card: white(86),
                sidebar: white(58),
                window: Color32::from_rgba_unmultiplied(246, 247, 250, 184),
                fill: black(6),
                segment_selected: rgb(0xFFFFFF),
                chart_bg: rgb(0xF7F7F9),
                chart_grid: black(7),
                idle: rgb(0xD1D1D6),
                log_bg: rgb(0x1D1D1F),
                log_text: rgb(0xD1D1D6),
                link_on_log: rgb(0x64A8FF),
                traffic,
                card_shadow: black(5),
                green_live: rgb(0x30D158),
                green_ok: rgb(0x1F8A3C),
                green_line: rgb(0x28A745),
                chip_off_text: rgb(0x424245),
                disabled_icon: rgb(0xC7C7CC),
                core_track: rgb(0xECECF0),
                text_list: rgb(0x424245),
                row_line: black(8),
                chart_edge: black(6),
                log_title: rgb(0xF5F5F7),
                log_dim: rgb(0x98989D),
                log_edge: None,
                window_ring: black(12),
                sidebar_ring: white(90),
                nav_selected: Color32::from_rgba_unmultiplied(0, 113, 227, 36),
                badge: black(8),
                sidebar_box: white(70),
                control_bg: rgb(0xFFFFFF),
                control_ring: black(15),
                track: rgb(0xE5E5EA),
                tint_bg: Color32::from_rgba_unmultiplied(0, 113, 227, 31),
                tint_text: rgb(0x0058B0),
                warn_bg: Color32::from_rgba_unmultiplied(255, 159, 10, 36),
                warn_text: rgb(0xA05A00),
                red_text: rgb(0xC62828),
                button_bg: white(85),
                button_ring: black(12),
                inset: rgb(0xF2F2F7),
                inset2: rgb(0xF5F5F7),
                sheet: Color32::from_rgba_unmultiplied(250, 250, 252, 247),
                panel: Color32::from_rgba_unmultiplied(242, 242, 246, 230),
                drive_icon_bg: rgb(0xD9D9DF),
                drive_icon: rgb(0x3A3A3C),
                ground: rgb(0xEEF1F6),
                fields: [
                    (0.15, 0.20, 0.45, rgb(0xA9CCFF)),
                    (0.88, 0.85, 0.50, rgb(0xFFD0B0)),
                    (0.70, 0.10, 0.40, rgb(0xDCCBFF)),
                ],
                tile: rgb(0xFFFFFF),
                indigo: rgb(0x5E5CE6),
            }
        } else {
            Palette {
                accent: rgb(0x0A84FF),
                accent_pressed: rgb(0x0A84FF),
                link: rgb(0x409CFF),
                green: rgb(0x30D158),
                green_text: rgb(0x30D158),
                orange: rgb(0xFF9F0A),
                red: rgb(0xFF453A),
                purple: rgb(0xAF52DE),
                text: rgb(0xF5F5F7),
                text2: rgb(0x98989D),
                text3: rgb(0x8E8E93),
                separator: white(10),
                card: white(7),
                sidebar: white(6),
                window: Color32::from_rgba_unmultiplied(30, 30, 34, 199),
                fill: white(10),
                segment_selected: rgb(0x636366),
                chart_bg: white(4),
                chart_grid: white(8),
                idle: rgb(0x3A3A3C),
                log_bg: black(38),
                log_text: rgb(0xD1D1D6),
                link_on_log: rgb(0x64A8FF),
                traffic,
                card_shadow: black(5),
                green_live: rgb(0x30D158),
                green_ok: rgb(0x30D158),
                green_line: rgb(0x28A745),
                chip_off_text: rgb(0x636366),
                disabled_icon: rgb(0x636366),
                core_track: white(8),
                text_list: rgb(0x636366),
                row_line: black(8),
                chart_edge: black(6),
                log_title: rgb(0xF5F5F7),
                log_dim: rgb(0x98989D),
                log_edge: Some(white(10)),
                window_ring: white(14),
                sidebar_ring: white(90),
                nav_selected: Color32::from_rgba_unmultiplied(10, 132, 255, 71),
                badge: white(14),
                sidebar_box: white(6),
                control_bg: white(10),
                control_ring: white(16),
                track: rgb(0x3A3A3C),
                tint_bg: Color32::from_rgba_unmultiplied(10, 132, 255, 61),
                tint_text: rgb(0x64A8FF),
                warn_bg: Color32::from_rgba_unmultiplied(255, 159, 10, 56),
                warn_text: rgb(0xFFB340),
                red_text: rgb(0xFF6961),
                button_bg: white(12),
                button_ring: white(14),
                inset: white(8),
                inset2: white(6),
                sheet: Color32::from_rgba_unmultiplied(44, 44, 48, 247),
                panel: Color32::from_rgba_unmultiplied(38, 38, 42, 235),
                drive_icon_bg: rgb(0x48484A),
                drive_icon: rgb(0xE5E5EA),
                ground: rgb(0x0E1016),
                fields: [
                    (0.15, 0.20, 0.45, rgb(0x1F3B73)),
                    (0.88, 0.85, 0.50, rgb(0x5A2D4A)),
                    (0.70, 0.10, 0.40, rgb(0x33285E)),
                ],
                tile: white(10),
                indigo: rgb(0x5E5CE6),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub window_radius: f32,
    pub sidebar_radius: f32,
    pub card_radius: f32,
    pub list_radius: f32,
    pub sidebar_width: f32,
    pub default_size: [f32; 2],
    pub min_size: [f32; 2],
}

pub fn metrics() -> Metrics {
    Metrics {
        window_radius: 26.0,
        sidebar_radius: 18.0,
        card_radius: 22.0,
        list_radius: 16.0,
        // the canvas's nav is width 224 plus its padding 10 on each side (no box-sizing: border-box): 244 wide
        sidebar_width: 244.0,
        default_size: [1168.0, 728.0],
        min_size: [960.0, 640.0],
    }
}
