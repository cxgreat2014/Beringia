// SPDX-License-Identifier: GPL-2.0-or-later
//! The images PRESENTs show, as lossless PNGs, inside a window of the guest's clock and at a bounded rate, so a run can
//! show what the guest drew at a given moment of its boot (BERINGIA_GPUD_PRESENT_DUMP, crates/gpud/README.md). Each
//! frame recorded is a line in DIR/frames.tsv ([`beringia_shots`], clock guest_ms); one whose pixels and size are the
//! last recorded frame's is that line alone, "=prev", and no file.
//!
//! The clock is the PRESENT's guest_ns (display.h). BeringiaDisplayPipe stamps it with
//! absolutetime_to_nanoseconds(mach_absolute_time()) (native/macos/kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:732,
//! :743). On x86_64 XNU mach_absolute_time() is rtc_nanotime_read() (osfmk/i386/rtclock.c:485-488), nanoseconds of the
//! TSC from the base that rtc_set_timescale sets to zero (rtc_nanotime_init(0), rtclock.c:352) when rtclock_early_init
//! runs (rtclock.c:277-281), very early in i386_init (osfmk/i386/i386_init.c:916); absolutetime_to_nanoseconds is the
//! identity there (rtclock.c:524-529). So "g" in a file name is the guest's monotonic milliseconds since XNU's early
//! boot (the clock of the FRAME lines' guest_ns). kern.boottime is not that zero (paths in /home/solar/w/xnu-recover):
//! the sysctl returns clock_boottime (bsd/kern/kern_time.c:279-287, osfmk/kern/clock.c:1490-1501), which
//! clock_initialize_calendar sets to the UTC time it read (clock.c:1052, :1105), not to that time less the uptime it
//! read with it (clock.c:1053), and which calendar changes move (clock.c:787, :797). A timeline built from
//! kern.boottime is later than these names by that uptime, plus any calendar change.
//!
//! Recording is synchronous: each frame is hashed (SHA-256 of 4 MB at 1280x800) and a new one deflated, some tens of
//! milliseconds of that PRESENT's answer, at most once every EVERY_MS. Unset, the supervisor holds none.
use beringia_shots::{Recorded, Shots};
use std::path::PathBuf;

const DIR_MAX: usize = 4096; // BERINGIA_GPUD_PRESENT_DUMP's length at most
const LOG_ERRORS: u64 = 8; // I/O errors logged; the rest only counted

pub struct PresentDump {
    from_ms: u64,
    to_ms: u64,    // [from_ms, to_ms) of guest time
    every_ms: u64, // the least guest time between two frames recorded
    max: u64,      // files at most
    written: u64,
    repeated: u64,
    last_ms: Option<u64>, // the guest time of the last frame tried
    not_bgra8: u64,
    errors: u64,
    shots: Shots,
    dir: PathBuf,
}

/// N from the environment, `def` when unset or empty; None when it is not a decimal number.
fn env_u64(name: &str, def: u64) -> Option<u64> {
    match std::env::var(name) {
        Err(_) => Some(def),
        Ok(s) if s.is_empty() => Some(def),
        Ok(s) => s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse().ok()).flatten(),
    }
}

/// FROM_MS-TO_MS with FROM < TO; [0, 120000) when unset or empty.
fn env_window() -> Option<(u64, u64)> {
    let s = std::env::var("BERINGIA_GPUD_PRESENT_DUMP_WINDOW").unwrap_or_default();
    if s.is_empty() {
        return Some((0, 120_000));
    }
    let (a, b) = s.split_once('-')?;
    let dec = |x: &str| {
        (!x.is_empty() && x.bytes().all(|c| c.is_ascii_digit()))
            .then(|| x.parse::<u64>().ok())
            .flatten()
    };
    let (a, b) = (dec(a)?, dec(b)?);
    (a < b).then_some((a, b))
}

impl PresentDump {
    /// The dump BERINGIA_GPUD_PRESENT_DUMP asks for, or None (unset, or a setting that cannot be used: said why).
    pub fn from_env() -> Option<PresentDump> {
        let dir = std::env::var("BERINGIA_GPUD_PRESENT_DUMP")
            .ok()
            .filter(|d| !d.is_empty())?;
        let Some((from, to)) = env_window() else {
            eprintln!(
                "present-dump: off: BERINGIA_GPUD_PRESENT_DUMP_WINDOW={}, want FROM_MS-TO_MS with FROM < TO",
                std::env::var("BERINGIA_GPUD_PRESENT_DUMP_WINDOW").unwrap_or_default()
            );
            return None;
        };
        let (Some(every), Some(max)) = (
            env_u64("BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS", 250),
            env_u64("BERINGIA_GPUD_PRESENT_DUMP_MAX", 240),
        ) else {
            eprintln!("present-dump: off: BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS and _MAX want a decimal number");
            return None;
        };
        if dir.len() > DIR_MAX {
            eprintln!("present-dump: off: directory name of {} bytes", dir.len());
            return None;
        }
        if let Err(e) = std::fs::create_dir(&dir) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                eprintln!("present-dump: off: {dir}: {e}");
                return None;
            }
        }
        let shots = match Shots::open(dir.as_ref(), "guest_ms") {
            Ok(s) => s,
            Err(e) => {
                eprintln!("present-dump: off: {dir}/{}: {e}", beringia_shots::TSV);
                return None;
            }
        };
        eprintln!(
            "present-dump: on: {dir}, guest ms [{from}, {to}) (mach_absolute_time since boot), every {every} ms, at most {max}"
        );
        Some(PresentDump {
            from_ms: from,
            to_ms: to,
            every_ms: every,
            max,
            written: 0,
            repeated: 0,
            last_ms: None,
            not_bgra8: 0,
            errors: 0,
            shots,
            dir: dir.into(),
        })
    }

    /// The image a PRESENT found (its guest_ns, surface id and seed name the file), recorded when it is inside the
    /// window, not too soon after the last one tried, and under the cap: 1 a file, 2 a repeat's line alone, 0 nothing
    /// (outside the window, too soon, the cap reached, not 32-bpp), -1 an error (logged).
    #[allow(clippy::too_many_arguments)]
    pub fn maybe(
        &mut self,
        guest_ns: u64,
        sid: u32,
        seed: u32,
        pixels: &[u8],
        width: u32,
        height: u32,
        bpr: u32,
    ) -> i32 {
        let g = guest_ns / 1_000_000;
        if g < self.from_ms || g >= self.to_ms {
            return 0;
        }
        // rows of fewer than width * 4 bytes are not 32-bpp; a PNG holds at most 2^31 - 1 a side
        if width == 0 || height == 0 || (bpr as u64) < width as u64 * 4 || width > 0x7fff_ffff || height > 0x7fff_ffff {
            if self.not_bgra8 == 0 {
                eprintln!(
                    "present-dump: skipped sid={sid} {width}x{height} bytes_per_row={bpr}: not 32-bpp BGRA (counted, logged once)"
                );
            }
            self.not_bgra8 += 1;
            return 0;
        }
        if self.written >= self.max {
            return 0;
        }
        if let Some(last) = self.last_ms {
            if g < last || g - last < self.every_ms {
                return 0;
            }
        }
        // a failed frame takes its slot as well, so a full disk costs a try every EVERY_MS, not every frame
        self.last_ms = Some(g);
        let name = format!("present-g{g:08}-sid{sid}-seed{seed:08x}-{width}x{height}.png");
        match self.shots.frame(g, &name, pixels, width, height, bpr) {
            Err(e) => {
                if self.errors < LOG_ERRORS {
                    let why = if e.kind() == std::io::ErrorKind::AlreadyExists {
                        "exists, not written over (DIR holds an earlier boot's dump: give each boot its own)"
                            .to_string()
                    } else {
                        e.to_string()
                    };
                    eprintln!("present-dump: {}/{name}: {why}", self.dir.display());
                }
                self.errors += 1;
                -1
            }
            Ok(Recorded::Repeat) => {
                self.repeated += 1;
                eprintln!(
                    "present-dump: g={g} sid={sid} seed={} file={}",
                    crate::display::c_hex(seed as u64),
                    beringia_shots::PREV
                );
                2
            }
            Ok(Recorded::File) => {
                self.written += 1;
                eprintln!(
                    "present-dump: g={g} sid={sid} seed={} file={}/{name}",
                    crate::display::c_hex(seed as u64),
                    self.dir.display()
                );
                if self.written == self.max {
                    eprintln!(
                        "present-dump: {} written (and {} repeated frames' lines), the most BERINGIA_GPUD_PRESENT_DUMP_MAX allows: no more",
                        self.written, self.repeated
                    );
                }
                1
            }
        }
    }
}
