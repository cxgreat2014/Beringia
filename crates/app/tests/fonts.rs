// SPDX-License-Identifier: GPL-2.0-only
use beringia_app::fonts::{self, Weight, WEIGHTS};
use egui::{FontFamily, FontId};

fn ctx() -> egui::Context {
    let ctx = egui::Context::default();
    fonts::install(&ctx);
    let mut out = ctx.run_pass(Default::default(), |_| {});
    out.textures_delta.clear();
    ctx
}

#[test]
fn fonts_cover_cjk_and_latin() {
    let ctx = ctx();
    let mut families = vec![FontFamily::Monospace];
    for w in WEIGHTS {
        for cjk in [false, true] {
            for tnum in [false, true] {
                families.push(fonts::family(w, cjk, tnum));
            }
        }
    }
    for family in families {
        let id = FontId::new(13.0, family.clone());
        ctx.fonts_mut(|f| {
            for c in "概览 Overview 0123 系统日志 · % 鑫".chars() {
                assert!(f.has_glyph(&id, c), "{family:?} lacks {c:?}");
            }
        });
    }
}

/// The weights above 400 carry only the window's own characters (README.md: pyftsubset --text-file of the
/// translations): every Chinese character of them must be there, or that weight would fall back to 400 for it.
#[test]
fn every_weight_has_the_windows_own_characters() {
    let ctx = ctx();
    let text = concat!(include_str!("../src/i18n/zh.rs"), include_str!("../src/i18n/en.rs"));
    for w in WEIGHTS {
        // the weight's own Noto face, without the 400 behind it
        let mut d = fonts::definitions();
        d.families
            .insert(FontFamily::Name("only".into()), vec![format!("noto-{}", w.css())]);
        let c2 = egui::Context::default();
        c2.set_fonts(d);
        let mut out = c2.run_pass(Default::default(), |_| {});
        out.textures_delta.clear();
        let id = FontId::new(13.0, FontFamily::Name("only".into()));
        let missing: String = c2.fonts_mut(|f| {
            text.chars()
                .filter(|c| fonts::needs_cjk(&c.to_string()) && !f.has_glyph(&id, *c))
                .collect()
        });
        assert!(
            missing.is_empty(),
            "Noto Sans SC {} lacks {missing:?}: rebuild the subsets (README.md)",
            w.css()
        );
    }
    drop(ctx);
}

/// Lines as Chromium makes them (line-height: normal): Inter's 0.969 + 0.242 em without Chinese, Noto Sans SC's 1.16 +
/// 0.288 em with it, each part rounded to a pixel; egui's row is that tall, and its baseline Noto's for Chinese.
#[test]
fn lines_are_as_tall_as_chromiums() {
    assert_eq!(fonts::line_height(13.0, false), 16.0);
    assert_eq!(fonts::line_height(11.0, false), 14.0);
    assert_eq!(fonts::line_height(12.0, false), 15.0);
    assert_eq!(fonts::line_height(13.0, true), 19.0);
    assert_eq!(fonts::line_height(11.0, true), 16.0);
    let ctx = ctx();
    let tall = FontId::new(13.0, fonts::family(Weight::Regular, true, false));
    let plain = FontId::new(13.0, fonts::family(Weight::Regular, false, false));
    ctx.fonts_mut(|f| {
        assert!((f.row_height(&tall) - 18.82).abs() < 0.1, "{}", f.row_height(&tall));
        assert!((f.row_height(&plain) - 15.73).abs() < 0.1, "{}", f.row_height(&plain));
    });
}

#[test]
fn tall_inter_has_notos_vertical_metrics_and_inters_glyphs() {
    let inter = include_bytes!("../assets/fonts/Inter-Regular.ttf");
    let noto = include_bytes!("../assets/fonts/NotoSansSC-Regular.ttf");
    let tall = fonts::with_metrics_of(inter, noto);
    assert_eq!(tall.len(), inter.len());
    let be = |f: &[u8], at: usize| i16::from_be_bytes([f[at], f[at + 1]]);
    // 1160 and -288 of 1000 in Inter's 2048 units
    let changed: Vec<usize> = (0..inter.len()).filter(|&i| inter[i] != tall[i]).collect();
    assert!(!changed.is_empty() && changed.len() <= 16, "{changed:?}");
    let first = changed[0] & !1;
    assert_eq!(be(&tall, first), 2376);
    assert_eq!(be(&tall, first + 2), -590);
}
