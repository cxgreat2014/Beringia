// SPDX-License-Identifier: GPL-2.0-only
//! The frame dump: with BERINGIA_WINDOWS_DUMP=DIR the desktop window's picture every BERINGIA_WINDOWS_DUMP_MS
//! (default 1000) as DIR/cap-<epoch_ms>.png and its line in DIR/frames.tsv (clock epoch_ms; beringia-shots, the
//! format tools/debug/shots.py reads), a picture that has not changed as a "=prev" line alone. It took over the WSLg
//! viewer's BERINGIA_VIEWER_DUMP.
use beringia_shots::Shots;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Dump {
    shots: Shots,
    every_ms: u64,
    next: u64,
    last: Option<(Vec<u8>, u32, u32, u32)>, // the picture shown last: pixels, width, height, stride
    pub written: u64,
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Dump {
    /// From the environment; None when it is not asked for (or its directory cannot be used: said once).
    pub fn from_env() -> Option<Dump> {
        let dir = std::env::var("BERINGIA_WINDOWS_DUMP").ok().filter(|d| !d.is_empty())?;
        let every_ms = std::env::var("BERINGIA_WINDOWS_DUMP_MS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|&v| v > 0)
            .unwrap_or(1000);
        let _ = std::fs::create_dir_all(&dir);
        match Shots::open(dir.as_ref(), "epoch_ms") {
            Ok(shots) => Some(Dump {
                shots,
                every_ms,
                next: 0,
                last: None,
                written: 0,
            }),
            Err(e) => {
                eprintln!("beringia-windows: dump {dir}: {e}");
                None
            }
        }
    }

    /// A frame the window showed: kept, and recorded when one is due.
    pub fn shown(&mut self, pixels: &[u8], w: u32, h: u32, stride: u32) {
        let keep = self.last.get_or_insert_with(|| (Vec::new(), 0, 0, 0));
        keep.0.clear();
        keep.0.extend_from_slice(&pixels[..stride as usize * h as usize]);
        (keep.1, keep.2, keep.3) = (w, h, stride);
        self.tick();
    }

    /// Records the picture when one is due, whether or not it changed.
    pub fn tick(&mut self) {
        let now = epoch_ms();
        if now < self.next {
            return;
        }
        let Some((px, w, h, stride)) = self.last.as_ref() else {
            return;
        };
        self.next = now + self.every_ms;
        match self.shots.frame(now, &format!("cap-{now}.png"), px, *w, *h, *stride) {
            Ok(_) => self.written += 1,
            Err(e) => eprintln!("beringia-windows: dump: {e}"),
        }
    }
}
