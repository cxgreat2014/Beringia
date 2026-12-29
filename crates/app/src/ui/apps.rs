// SPDX-License-Identifier: GPL-2.0-only
//! 应用 (macOS App Subsystem page, v0.5.0): discover installed `.app` bundles with native macOS icons, live search
//! filtering, direct launch into Hybrid/Coherence windows, Windows Start Menu shortcut sync (`Beringia Apps`), and
//! zero-copy `.dmg` / `.pkg` installation straight from Windows drives.

use std::collections::HashMap;
use std::io::Cursor;

use egui::{Color32, CornerRadius, Margin, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2};

use super::form::{self, Row};
use super::kit::{self, rich, Weight};
use crate::app::App;
use crate::apps_sync::{icon_cache_dir, icon_filename, icon_png_filename};
use crate::backend::GuestApp;
use crate::i18n::t;
use crate::model::machine::Power;
use crate::model::Action;
use crate::theme::Palette;

/// Filter installed macOS apps by case-insensitive substring match against display name, bundle ID, or `.app` path.
pub fn filter_apps<'a>(apps: &'a [GuestApp], query: &str) -> Vec<&'a GuestApp> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return apps.iter().collect();
    }
    apps.iter()
        .filter(|a| {
            a.name.to_lowercase().contains(&q)
                || a.bundle_id.to_lowercase().contains(&q)
                || a.path.to_lowercase().contains(&q)
        })
        .collect()
}

/// Decode a PNG (or a Windows `.ico` containing an embedded PNG entry) into `(width, height, rgba_bytes)`.
pub fn decode_icon_rgba(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    let png_slice = if bytes.starts_with(PNG_SIG) {
        bytes
    } else if bytes.len() >= 22 && &bytes[0..4] == b"\x00\x00\x01\x00" {
        // Windows ICO header: find the largest embedded PNG entry (preferred <= 256px)
        let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
        let mut best: Option<(u32, &[u8])> = None;
        for i in 0..count {
            let off = 6 + i * 16;
            if off + 16 > bytes.len() {
                break;
            }
            let sz = u32::from_le_bytes(bytes[off + 8..off + 12].try_into().ok()?) as usize;
            let data_off = u32::from_le_bytes(bytes[off + 12..off + 16].try_into().ok()?) as usize;
            let Some(chunk) = bytes.get(data_off..data_off.saturating_add(sz)) else {
                continue;
            };
            if let Some((w, _)) = beringia_icon::icns::png_dims(chunk) {
                if best.is_none_or(|(bw, _)| w > bw) {
                    best = Some((w, chunk));
                }
            }
        }
        best?.1
    } else {
        return None;
    };

    let mut decoder = png::Decoder::new(Cursor::new(png_slice));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let raw = &buf[..info.buffer_size()];
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(w * h * 4);
            for px in raw.as_chunks::<3>().0 {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(w * h * 4);
            for px in raw.as_chunks::<2>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(w * h * 4);
            for &v in raw {
                out.extend_from_slice(&[v, v, v, 255]);
            }
            out
        }
        png::ColorType::Indexed => return None,
    };
    if rgba.len() != w * h * 4 {
        return None;
    }
    // Reject completely blank/transparent dummy icons (such as Books.app's legacy 256x256 all-zero .icns).
    let min_vis = (w * h).clamp(1, 16);
    let visible = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[3] > 8)
        .take(min_vis)
        .count();
    (visible >= min_vis).then_some((w, h, rgba))
}

fn ensure_app_icon<'a>(
    ctx: &egui::Context,
    cache: &'a mut HashMap<String, Option<TextureHandle>>,
    bundle_id: &str,
) -> Option<&'a TextureHandle> {
    if !cache.contains_key(bundle_id) {
        let loaded = icon_cache_dir().and_then(|dir| {
            let png_path = dir.join(icon_png_filename(bundle_id));
            let bytes = std::fs::read(&png_path)
                .ok()
                .or_else(|| std::fs::read(dir.join(icon_filename(bundle_id))).ok())?;
            let (w, h, rgba) = decode_icon_rgba(&bytes)?;
            let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            Some(ctx.load_texture(format!("app-icon:{bundle_id}"), img, TextureOptions::LINEAR))
        });
        cache.insert(bundle_id.to_string(), loaded);
    }
    cache.get(bundle_id).and_then(|o| o.as_ref())
}

/// Deterministic macOS-inspired rounded-square accent color for apps whose icon is still loading.
fn fallback_tint(key: &str) -> Color32 {
    const PALETTE: [Color32; 7] = [
        Color32::from_rgb(0x00, 0x7A, 0xFF), // Blue
        Color32::from_rgb(0x58, 0x56, 0xD6), // Indigo
        Color32::from_rgb(0x34, 0xC7, 0x59), // Green
        Color32::from_rgb(0xFF, 0x95, 0x00), // Orange
        Color32::from_rgb(0xFF, 0x2D, 0x55), // Pink
        Color32::from_rgb(0xAF, 0x52, 0xDE), // Purple
        Color32::from_rgb(0x30, 0xB0, 0xC7), // Teal
    ];
    let hash = key
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    PALETTE[hash % PALETTE.len()]
}

fn fallback_glyph(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "A".into())
}

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let running = matches!(app.model.machine.power, Power::Running { .. });
    if !running {
        app.state.apps_auto_fetched = false;
    } else if app.model.apps.is_empty() && !app.state.apps_auto_fetched {
        app.state.apps_auto_fetched = true;
        app.act(Action::RefreshApps);
    }

    // When a background icon export finishes, reload all cached icon textures so newly fixed PNGs replace stale blanks.
    if app.app_icons_gen != app.model.app_icons_gen {
        app.app_icons_gen = app.model.app_icons_gen;
        app.app_icons.clear();
    }

    let mut want_refresh = false;
    let mut want_sync = false;
    #[allow(unused_mut)]
    let mut want_install: Option<String> = None;

    form::head(ui, p, s.apps_sub, s.nav_apps, |ui, head| {
        let (sync_r, sync_rect) = form::head_button(
            ui,
            p,
            head.right(),
            head.center().y,
            s.apps_sync_start,
            true,
            running && !app.model.apps.is_empty(),
        );
        if sync_r.clicked() {
            want_sync = true;
        }
        let (inst_r, inst_rect) = form::head_button(
            ui,
            p,
            sync_rect.left() - 10.0,
            head.center().y,
            s.apps_install_pkg,
            false,
            running,
        );
        if inst_r.clicked() {
            #[cfg(windows)]
            if let Some(file) = pick_installer_file() {
                want_install = Some(file);
            }
        }
        let (ref_r, _) = form::head_button(
            ui,
            p,
            inst_rect.left() - 10.0,
            head.center().y,
            s.apps_refresh,
            false,
            running,
        );
        if ref_r.clicked() {
            want_refresh = true;
        }
    });

    if let Some((ok, msg)) = &app.model.apps_status {
        let color = if *ok { p.green_ok } else { p.red_text };
        ui.add(egui::Label::new(rich(msg, 12.0, Weight::Regular, color)).wrap());
    }

    if !running {
        form::list(ui, p, |l| {
            l.row(s.apps_start_first, Some(s.apps_start_first_hint), |_| {});
        });
        return;
    }

    let apps = app.model.apps.clone();
    let mut launch_target: Option<String> = None;

    if apps.is_empty() {
        form::list(ui, p, |l| {
            l.row(s.apps_empty, Some(s.apps_empty_hint), |r: &mut Row| {
                if r.tinted(s.apps_refresh, true) {
                    want_refresh = true;
                }
            });
        });
    } else {
        // Apple-style frosted search bar with live match count and clear button
        let filtered_count = filter_apps(&apps, &app.state.apps_query).len();
        egui::Frame::NONE
            .fill(p.card)
            .stroke(Stroke::new(0.5, p.separator))
            .corner_radius(CornerRadius::same(11))
            .inner_margin(Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                    let painter = ui.painter();
                    let stroke = Stroke::new(1.5, p.text2);
                    let lens_center = icon_rect.min + Vec2::new(5.5, 5.5);
                    painter.circle_stroke(lens_center, 4.2, stroke);
                    painter.line_segment(
                        [lens_center + Vec2::new(3.0, 3.0), icon_rect.max - Vec2::new(1.2, 1.2)],
                        stroke,
                    );
                    let has_query = !app.state.apps_query.is_empty();
                    let right_reserve = if has_query { 96.0 } else { 52.0 };
                    let edit_w = (ui.available_width() - right_reserve).max(120.0);
                    let edit_font = kit::font(13.0, Weight::Regular, &app.state.apps_query);
                    ui.add_sized(
                        Vec2::new(edit_w, 22.0),
                        egui::TextEdit::singleline(&mut app.state.apps_query)
                            .frame(egui::Frame::NONE)
                            .font(edit_font)
                            .text_color(p.text)
                            .hint_text(rich(s.apps_search_placeholder, 13.0, Weight::Regular, p.text3)),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if has_query {
                            let clear = ui.add(
                                egui::Button::new(rich("×", 14.0, Weight::Semibold, p.text2))
                                    .fill(p.fill)
                                    .corner_radius(CornerRadius::same(9))
                                    .min_size(Vec2::splat(20.0))
                                    .sense(Sense::click()),
                            );
                            if clear.clicked() {
                                app.state.apps_query.clear();
                            }
                        }
                        let counter = if has_query {
                            format!("{filtered_count} / {}", apps.len())
                        } else {
                            format!("{}", apps.len())
                        };
                        ui.label(rich(&counter, 11.5, Weight::Regular, p.text2));
                    });
                });
            });

        let filtered = filter_apps(&apps, &app.state.apps_query);
        let mut clear_search = false;
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 12.0);
        if filtered.is_empty() {
            form::list(ui, p, |l| {
                l.row(s.apps_search_empty, Some(s.apps_search_empty_hint), |r: &mut Row| {
                    if r.tinted(s.apps_clear_search, true) {
                        clear_search = true;
                    }
                });
            });
        } else {
            let ctx = ui.ctx().clone();
            let icons_cache = &mut app.app_icons;
            form::list(ui, p, |l| {
                for a in &filtered {
                    let sub = if a.version.is_empty() {
                        a.bundle_id.clone()
                    } else {
                        format!("{} · v{}", a.bundle_id, a.version)
                    };
                    let target = if a.bundle_id.is_empty() {
                        a.path.clone()
                    } else {
                        a.bundle_id.clone()
                    };
                    let tex = ensure_app_icon(&ctx, icons_cache, &a.bundle_id);
                    let glyph = fallback_glyph(&a.name);
                    let tint = fallback_tint(&a.bundle_id);
                    l.row_icon(tex, &glyph, tint, &a.name, Some(&sub), |r: &mut Row| {
                        if r.tinted(s.apps_launch, true) {
                            launch_target = Some(target.clone());
                        }
                    });
                }
            });
        }
        if clear_search {
            app.state.apps_query.clear();
        }
    }

    if want_refresh {
        app.app_icons.clear();
        app.act(Action::RefreshApps);
    }
    if want_sync {
        app.act(Action::SyncStartMenuApps);
    }
    if let Some(path) = want_install {
        app.act(Action::InstallGuestApp(path));
    }
    if let Some(target) = launch_target {
        app.act(Action::LaunchGuestApp(target));
    }
}

/// Native Windows file picker for `.dmg` / `.pkg` macOS installers.
#[cfg(windows)]
fn pick_installer_file() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let ps = "Add-Type -AssemblyName System.Windows.Forms;\
              $d = New-Object System.Windows.Forms.OpenFileDialog;\
              $d.Title = 'Select macOS Installer (.dmg / .pkg)';\
              $d.Filter = 'macOS Installers (*.dmg;*.pkg)|*.dmg;*.pkg|All files (*.*)|*.*';\
              if ($d.ShowDialog() -eq 'OK') { [Console]::Out.Write($d.FileName) }";
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-STA", "-WindowStyle", "Hidden", "-Command", ps])
        .creation_flags(NO_WINDOW)
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str, bid: &str, path: &str) -> GuestApp {
        GuestApp {
            name: name.into(),
            bundle_id: bid.into(),
            version: "1.0".into(),
            path: path.into(),
            icon_path: String::new(),
        }
    }

    #[test]
    fn filter_apps_matches_name_bundle_id_and_path_case_insensitively() {
        let apps = vec![
            sample("Safari", "com.apple.Safari", "/Applications/Safari.app"),
            sample(
                "Terminal",
                "com.apple.Terminal",
                "/System/Applications/Utilities/Terminal.app",
            ),
            sample("备忘录", "com.apple.Notes", "/System/Applications/Notes.app"),
        ];
        assert_eq!(filter_apps(&apps, "").len(), 3);
        assert_eq!(filter_apps(&apps, "   ").len(), 3);
        assert_eq!(
            filter_apps(&apps, "saf")
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Safari"]
        );
        assert_eq!(
            filter_apps(&apps, "com.apple.NOTES")
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            vec!["备忘录"]
        );
        assert_eq!(
            filter_apps(&apps, "备忘")
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            vec!["备忘录"]
        );
        assert_eq!(
            filter_apps(&apps, "utilities")
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Terminal"]
        );
        assert!(filter_apps(&apps, "nonexistent-xyz").is_empty());
    }

    #[test]
    fn decode_icon_rgba_supports_raw_png_and_ico_wrapped_png() {
        // Encode a 2x2 RGBA PNG in memory using the `png` crate
        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, 2, 2);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            let px = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128];
            w.write_image_data(&px).unwrap();
        }
        let (w, h, rgba) = decode_icon_rgba(&png_bytes).unwrap();
        assert_eq!((w, h, rgba.len()), (2, 2, 16));
        assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);

        // Wrap that same PNG inside a Windows .ico container and confirm fallback decoding works too
        let ico = beringia_icon::icns::pack_ico_from_pngs(&[(2, 2, &png_bytes)]).unwrap();
        let (iw, ih, irgba) = decode_icon_rgba(&ico).unwrap();
        assert_eq!((iw, ih, irgba), (2, 2, rgba));
        assert!(decode_icon_rgba(b"garbage").is_none());
    }
}
