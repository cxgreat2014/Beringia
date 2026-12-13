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
                log_bg: rgb(0x0E1016),
                log_text: rgb(0xD1D1D6),
                link_on_log: rgb(0x64A8FF),
                traffic,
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
        sidebar_width: 224.0,
        default_size: [1240.0, 800.0],
        min_size: [960.0, 640.0],
    }
}
