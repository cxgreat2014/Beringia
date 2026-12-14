// SPDX-License-Identifier: GPL-2.0-only
//! The canvas's type, bundled (assets/fonts, SIL OFL 1.1, the licenses beside them; how they were made: README.md):
//! Inter for Latin in the five weights the canvas uses (400 500 600 700 800) and, for `tabular-nums`, the same with
//! its tabular figures made the default; Noto Sans SC for Chinese in the same weights (400 whole, the others only
//! the characters of the window's own text, falling back to 400); JetBrains Mono for logs. Static instances because
//! egui draws a variable font at its default instance only.
//!
//! Line heights as Chromium lays out the canvas (`line-height: normal`): a line takes the ascent and descent of every
//! face on it, each rounded to a whole pixel, so a line with Chinese on it is as tall as Noto Sans SC makes it (1.448
//! em) and one without as Inter makes it (1.21 em). egui takes a row's height and baseline from the family's first
//! face only (epaint 0.38 text_layout.rs, galley_from_rows), so text with Chinese in it is set in a family whose
//! first face is Inter with Noto Sans SC's vertical metrics (`with_metrics_of`): the same glyphs, Chromium's line.
use std::sync::{Arc, OnceLock};

use egui::{FontData, FontDefinitions, FontFamily};

/// The canvas's font weights.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
    Bold,
    ExtraBold,
}

pub const WEIGHTS: [Weight; 5] = [
    Weight::Regular,
    Weight::Medium,
    Weight::Semibold,
    Weight::Bold,
    Weight::ExtraBold,
];

impl Weight {
    pub fn css(self) -> u16 {
        match self {
            Weight::Regular => 400,
            Weight::Medium => 500,
            Weight::Semibold => 600,
            Weight::Bold => 700,
            Weight::ExtraBold => 800,
        }
    }

    /// Inter, Inter with tabular figures, Noto Sans SC
    fn files(self) -> (&'static [u8], &'static [u8], &'static [u8]) {
        macro_rules! f {
            ($n:literal) => {
                include_bytes!(concat!("../assets/fonts/", $n))
            };
        }
        match self {
            Weight::Regular => (
                f!("Inter-Regular.ttf"),
                f!("InterTnum-Regular.ttf"),
                f!("NotoSansSC-Regular.ttf"),
            ),
            // no tabular figures at 500 on the canvas
            Weight::Medium => (
                f!("Inter-Medium.ttf"),
                f!("Inter-Medium.ttf"),
                f!("NotoSansSC-Medium.ttf"),
            ),
            Weight::Semibold => (
                f!("Inter-SemiBold.ttf"),
                f!("InterTnum-SemiBold.ttf"),
                f!("NotoSansSC-SemiBold.ttf"),
            ),
            Weight::Bold => (
                f!("Inter-Bold.ttf"),
                f!("InterTnum-Bold.ttf"),
                f!("NotoSansSC-Bold.ttf"),
            ),
            Weight::ExtraBold => (
                f!("Inter-ExtraBold.ttf"),
                f!("InterTnum-ExtraBold.ttf"),
                f!("NotoSansSC-ExtraBold.ttf"),
            ),
        }
    }
}

const MONO: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

/// Whether `text` has a character Inter does not draw (Chinese, its punctuation, full-width forms): Noto Sans SC
/// draws it, and its line is Noto's.
pub fn needs_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..)
    })
}

fn name(w: Weight, cjk: bool, tnum: bool) -> String {
    format!(
        "{}{}{}",
        w.css(),
        if tnum { "-tnum" } else { "" },
        if cjk { "-cjk" } else { "" }
    )
}

/// The family for text of weight `w`, with Chinese in it or not, with tabular figures or not.
pub fn family(w: Weight, cjk: bool, tnum: bool) -> FontFamily {
    if w == Weight::Regular && !cjk && !tnum {
        FontFamily::Proportional
    } else {
        FontFamily::Name(name(w, cjk, tnum).into())
    }
}

/// A table's offset in a TrueType/OpenType font.
fn table(f: &[u8], tag: &[u8; 4]) -> Option<usize> {
    let n = u16::from_be_bytes([f[4], f[5]]) as usize;
    (0..n)
        .map(|i| 12 + 16 * i)
        .find(|&r| &f[r..r + 4] == tag)
        .map(|r| u32::from_be_bytes([f[r + 8], f[r + 9], f[r + 10], f[r + 11]]) as usize)
}

fn i16_at(f: &[u8], at: usize) -> i16 {
    i16::from_be_bytes([f[at], f[at + 1]])
}

/// (units per em, ascender, descender, line gap) from a font's head and hhea tables
fn vertical(f: &[u8]) -> (f32, f32, f32, f32) {
    let head = table(f, b"head").expect("head");
    let hhea = table(f, b"hhea").expect("hhea");
    (
        u16::from_be_bytes([f[head + 18], f[head + 19]]) as f32,
        i16_at(f, hhea + 4) as f32,
        i16_at(f, hhea + 6) as f32,
        i16_at(f, hhea + 8) as f32,
    )
}

/// `latin` with the vertical metrics of `cjk`, in `latin`'s units: hhea's ascender, descender and line gap, OS/2's
/// typographic ones (Inter sets USE_TYPO_METRICS) and its Windows ones.
pub fn with_metrics_of(latin: &[u8], cjk: &[u8]) -> Vec<u8> {
    let (cu, ca, cd, cg) = vertical(cjk);
    let (lu, ..) = vertical(latin);
    let scale = |v: f32| (v * lu / cu).round() as i16;
    let (a, d, g) = (scale(ca), scale(cd), scale(cg));
    let mut f = latin.to_vec();
    let mut put = |at: usize, v: i16| f[at..at + 2].copy_from_slice(&v.to_be_bytes());
    let hhea = table(latin, b"hhea").expect("hhea");
    put(hhea + 4, a);
    put(hhea + 6, d);
    put(hhea + 8, g);
    if let Some(os2) = table(latin, b"OS/2") {
        put(os2 + 68, a);
        put(os2 + 70, d);
        put(os2 + 72, g);
        put(os2 + 74, a);
        put(os2 + 76, -d);
    }
    f
}

/// Ascent and descent as fractions of the em: (Inter, Noto Sans SC)
fn ems() -> &'static ((f32, f32), (f32, f32)) {
    static E: OnceLock<((f32, f32), (f32, f32))> = OnceLock::new();
    E.get_or_init(|| {
        let (inter, _, noto) = Weight::Regular.files();
        let em = |f: &[u8]| {
            let (u, a, d, _) = vertical(f);
            (a / u, -d / u)
        };
        (em(inter), em(noto))
    })
}

/// The height of a line of text of `size` points as Chromium makes it (`line-height: normal`, at one pixel a point):
/// the larger ascent and descent of the faces on it, each rounded to a whole pixel.
pub fn line_height(size: f32, cjk: bool) -> f32 {
    let ((ia, id), (na, nd)) = *ems();
    let (a, d) = if cjk { (ia.max(na), id.max(nd)) } else { (ia, id) };
    (a * size).round() + (d * size).round()
}

/// Where the baseline of such a line is, from its top (Chromium's rounded ascent): for rows aligned on their baselines.
pub fn ascent(size: f32, cjk: bool) -> f32 {
    let ((ia, _), (na, _)) = *ems();
    (if cjk { ia.max(na) } else { ia } * size).round()
}

pub fn definitions() -> FontDefinitions {
    let mut d = FontDefinitions::empty();
    let mut add = |name: String, bytes: Vec<u8>| {
        d.font_data.insert(name, Arc::new(FontData::from_owned(bytes)));
    };
    let noto_regular = Weight::Regular.files().2;
    for w in WEIGHTS {
        let (inter, tnum, noto) = w.files();
        let n = w.css();
        add(format!("inter-{n}"), inter.to_vec());
        add(format!("inter-{n}-tall"), with_metrics_of(inter, noto_regular));
        add(format!("inter-tnum-{n}"), tnum.to_vec());
        add(format!("inter-tnum-{n}-tall"), with_metrics_of(tnum, noto_regular));
        add(format!("noto-{n}"), noto.to_vec());
    }
    add("mono".into(), MONO.to_vec());
    for w in WEIGHTS {
        let n = w.css();
        for tnum in [false, true] {
            for cjk in [false, true] {
                let first = format!(
                    "inter-{}{n}{}",
                    if tnum { "tnum-" } else { "" },
                    if cjk { "-tall" } else { "" }
                );
                // a weight's Noto has only the window's own characters: the rest in 400
                let mut faces = vec![first, format!("noto-{n}")];
                if w != Weight::Regular {
                    faces.push("noto-400".into());
                }
                d.families.insert(family(w, cjk, tnum), faces.clone());
                if w == Weight::Regular && !cjk && !tnum {
                    d.families.insert(FontFamily::Name(name(w, cjk, tnum).into()), faces);
                }
            }
        }
    }
    d.families
        .insert(FontFamily::Monospace, vec!["mono".into(), "noto-400".into()]);
    d
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(definitions());
}
