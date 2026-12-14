// SPDX-License-Identifier: GPL-2.0-only
//! Local time for the logs' lines and the files' names, without a time library: the civil calendar from days
//! (Howard Hinnant's algorithm) and the zone's offset from the operating system.
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tm {
    pub year: i64,
    pub mon: u32,
    pub day: u32,
    pub hour: u32,
    pub min: u32,
    pub sec: u32,
}

/// Days since 1970-01-01 of a civil date.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The civil date and time of seconds since 1970-01-01 (in whatever zone they were counted).
pub fn civil(secs: i64) -> Tm {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let mon = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(mon <= 2);
    Tm {
        year,
        mon,
        day,
        hour: (rem / 3600) as u32,
        min: (rem / 60 % 60) as u32,
        sec: (rem % 60) as u32,
    }
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Local time at `unix` seconds.
pub fn local(unix: i64) -> Tm {
    #[cfg(windows)]
    let off = crate::sys::utc_offset_seconds();
    #[cfg(unix)]
    let off = crate::sys::utc_offset_at(unix);
    civil(unix + off)
}

/// "yyyy-MM-dd HH:mm:ss", local: the logs' lines (runq-service reads the first 19 characters).
pub fn stamp() -> String {
    let t = local(unix_now());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.year, t.mon, t.day, t.hour, t.min, t.sec
    )
}

/// "yyyyMMdd-HHmmss", local: rotated logs and incident files.
pub fn file_stamp() -> String {
    let t = local(unix_now());
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.year, t.mon, t.day, t.hour, t.min, t.sec
    )
}

/// "yyyy-MM-ddTHH:mm:ss", local, of `unix` seconds.
pub fn iso(unix: i64) -> String {
    let t = local(unix);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        t.year, t.mon, t.day, t.hour, t.min, t.sec
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calendar_round_trips() {
        assert_eq!(
            civil(0),
            Tm {
                year: 1970,
                mon: 1,
                day: 1,
                hour: 0,
                min: 0,
                sec: 0
            }
        );
        // 2026-12-14 17:36:20 UTC
        let s = days_from_civil(2026, 12, 14) * 86400 + 17 * 3600 + 36 * 60 + 20;
        assert_eq!(s, 1_797_269_780);
        assert_eq!(
            civil(s),
            Tm {
                year: 2026,
                mon: 12,
                day: 14,
                hour: 17,
                min: 36,
                sec: 20
            }
        );
        assert_eq!(civil(days_from_civil(2024, 2, 29) * 86400).day, 29);
        assert_eq!(
            civil(days_from_civil(2000, 3, 1) * 86400 - 1),
            Tm {
                year: 2000,
                mon: 2,
                day: 29,
                hour: 23,
                min: 59,
                sec: 59
            }
        );
    }

    #[test]
    fn stamps_have_their_shapes() {
        let s = stamp();
        assert_eq!(s.len(), 19);
        assert_eq!(&s[4..5], "-");
        assert_eq!(&s[10..11], " ");
        let f = file_stamp();
        assert_eq!(f.len(), 15);
        assert!(f[..8].bytes().all(|b| b.is_ascii_digit()) && &f[8..9] == "-");
    }
}
