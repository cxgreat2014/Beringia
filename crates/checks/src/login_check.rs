// SPDX-License-Identifier: GPL-2.0-only
//! Was a run's login the login of a system that had been logged in to before? From the run's decoded unified log
//! (`beringia check login-check [--max-dock SECONDS] RUN_DIR | UNIFIEDLOG.jsonl.gz`; was tools/debug/login_check.py,
//! with the same arguments, output and exit status).
//!
//! A run boots a snapshot of the warm golden image (beringia image warm), so its login must not be a first login. A
//! first login is what made the screen black for about 27 s (docs/research/2026-12-08-first-login-black-screen.md):
//! loginwindow waits for UserAccountUpdater, which runs for a new user, and starts Dock only after it. The checks, on
//! the last boot of the log that reached a login (a boot: at least 1000 lines with its boot_uuid):
//!
//!   one-boot    the log holds one boot: a run's log is its own, the golden image's was cleared
//!   not-new     no UserAccountUpdater line says "was newUser: true"
//!   dock        launchd spawned Dock within --max-dock seconds (default 10) of loginwindow's first
//!               "SASetSessionState: enter" (0.8-3.8 s on the warm image, 28-31 s on a first login)
//!
//! A RUN_DIR's log is RUN_DIR/macos-logs/unifiedlog.jsonl.gz. A timestamp is read as Python's
//! datetime.fromisoformat(ts[:26] without "Z") read it: without an offset, as local time. It prints one line per check;
//! exit 0 when all pass, 1 when one fails, 2 when the log cannot be read or holds no login (the run did not get that
//! far); 1 too, with `login-check: <message>`, where the Python stopped with a traceback (a file cut short, a
//! timestamp it could not read).
use std::io::Write;

use serde_json::Value;

use crate::gz::{GzLines, Kind};
use crate::logcheck::{get, type_name};
use crate::py::{self, Cli, Opt};

const CLI: Cli = Cli {
    usage: "usage: beringia check login-check [-h] [--max-dock MAX_DOCK] path\n",
    help: "usage: beringia check login-check [-h] [--max-dock MAX_DOCK] path

Was a run's login the login of a system that had been logged in to before? From the run's decoded unified log.

    beringia check login-check [--max-dock SECONDS] RUN_DIR | UNIFIEDLOG.jsonl.gz

A run boots a snapshot of the warm golden image (beringia image warm), so its login must not be a first login.
A first login is what made the screen black for about 27 s (docs/research/2026-12-08-first-login-black-screen.md):
loginwindow waits for UserAccountUpdater, which runs for a new user, and starts Dock only after it. Checks, on the one
boot the log must hold:

  one-boot    the log holds one boot (boot_uuid): a run's log is its own, the golden image's was cleared
  not-new     no UserAccountUpdater line says \"was newUser: true\"
  dock        launchd spawned Dock within --max-dock seconds (default 10) of loginwindow's first
              \"SASetSessionState: enter\" (0.8-3.8 s on the warm image, 28-31 s on a first login)

Prints one line per check and the two times; exit 0 when all pass, 1 when one fails, 2 when the log cannot be read or
holds no login (the run did not get that far).

positional arguments:
  path

options:
  -h, --help           show this help message and exit
  --max-dock MAX_DOCK
",
    prog: "beringia check login-check",
    options: &[Opt {
        long: "--max-dock",
        takes_value: true,
    }],
    positional: "path",
    many: false,
    required: &[],
    floats: &["--max-dock"],
    ints: &[],
};

/// One boot's lines.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Boot {
    pub n: u64,
    pub session: Option<f64>,
    pub dock: Option<f64>,
    pub new_user: bool,
}

/// How reading the log ended without the boots.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadError {
    /// An OSError: the file cannot be opened, is not gzip, fails its checksum.
    Os(String),
    /// Any other exception: the Python's traceback.
    Other(String),
}

fn digits(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn days_in(y: i64, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `datetime.fromisoformat(s)` of the forms it takes (YYYY-MM-DD or YYYYMMDD; then a separator and HH[:MM[:SS[.f]]]
/// or HH[MM[SS[.f]]]; then an offset +HH[:MM[:SS]]): (year, month, day, hour, minute, second, microsecond, offset in
/// seconds or None).
#[allow(clippy::type_complexity)]
pub fn fromisoformat(s: &str) -> Result<(i64, u32, u32, u32, u32, u32, u32, Option<i64>), String> {
    let invalid = || format!("Invalid isoformat string: {}", py::repr_str(s));
    if !s.is_ascii() && s.chars().count() < 7 {
        return Err(invalid());
    }
    let chars: Vec<char> = s.chars().collect();
    let take = |a: usize, b: usize| -> Option<String> { chars.get(a..b).map(|c| c.iter().collect()) };
    let (date, rest) = if chars.get(4) == Some(&'-') {
        let d = take(0, 10).ok_or_else(invalid)?;
        if chars.get(7) != Some(&'-') {
            return Err(invalid());
        }
        ((digits(&d[0..4]), digits(&d[5..7]), digits(&d[8..10])), 10)
    } else {
        let d = take(0, 8).ok_or_else(invalid)?;
        ((digits(&d[0..4]), digits(&d[4..6]), digits(&d[6..8])), 8)
    };
    let (Some(y), Some(mo), Some(d)) = date else {
        return Err(invalid());
    };
    if !(1..=12).contains(&mo) {
        return Err("month must be in 1..12".into());
    }
    if y == 0 {
        return Err("year 0 is out of range".into());
    }
    if d < 1 || d > days_in(y as i64, mo) {
        return Err("day is out of range for month".into());
    }
    if chars.len() == rest {
        return Ok((y as i64, mo, d, 0, 0, 0, 0, None));
    }
    let time: String = chars[rest + 1..].iter().collect();
    if time.is_empty() {
        return Err(invalid());
    }
    let (clock, tz) = match time.find(['+', '-']) {
        Some(i) => (&time[..i], Some(&time[i..])),
        None => (&time[..], None),
    };
    let (hms, frac) = match clock.find(['.', ',']) {
        Some(i) => (&clock[..i], Some(&clock[i + 1..])),
        None => (clock, None),
    };
    let parts: Vec<&str> = if hms.contains(':') {
        hms.split(':').collect()
    } else {
        (0..hms.len())
            .step_by(2)
            .map(|i| &hms[i..(i + 2).min(hms.len())])
            .collect()
    };
    if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| p.len() != 2) {
        return Err(invalid());
    }
    let mut hmsv = [0u32; 3];
    for (i, p) in parts.iter().enumerate() {
        hmsv[i] = digits(p).ok_or_else(invalid)?;
    }
    let us = match frac {
        None => 0,
        Some(f) if parts.len() == 3 && !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => {
            let f6: String = f.chars().chain(std::iter::repeat('0')).take(6).collect();
            f6.parse().unwrap()
        }
        Some(_) => return Err(invalid()),
    };
    if hmsv[0] > 23 {
        return Err("hour must be in 0..23".into());
    }
    if hmsv[1] > 59 {
        return Err("minute must be in 0..59".into());
    }
    if hmsv[2] > 59 {
        return Err("second must be in 0..59".into());
    }
    let offset = match tz {
        None => None,
        Some(z) => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let body = &z[1..];
            let f: Vec<&str> = if body.contains(':') {
                body.split(':').collect()
            } else {
                (0..body.len())
                    .step_by(2)
                    .map(|i| &body[i..(i + 2).min(body.len())])
                    .collect()
            };
            if f.is_empty() || f.len() > 3 || f.iter().any(|p| p.len() != 2) {
                return Err(invalid());
            }
            let mut secs = 0i64;
            for (i, p) in f.iter().enumerate() {
                secs += digits(p).ok_or_else(invalid)? as i64 * [3600, 60, 1][i];
            }
            if secs >= 86400 {
                return Err(invalid());
            }
            Some(sign * secs)
        }
    };
    Ok((y as i64, mo, d, hmsv[0], hmsv[1], hmsv[2], us, offset))
}

/// Days from 1970-01-01 to a date (proleptic Gregorian).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// A timestamp's Unix time as login_check.py's stamp() made it: the first 26 characters without "Z", through
/// datetime.fromisoformat and .timestamp() (local time when there is no offset).
pub fn stamp(ts: &Value) -> Result<f64, String> {
    let s = match ts {
        Value::String(s) => s,
        Value::Array(_) => return Err("'list' object has no attribute 'replace'".into()),
        Value::Object(_) => return Err("slice(None, 26, None)".into()),
        v => return Err(format!("'{}' object is not subscriptable", type_name(v))),
    };
    let s: String = s.chars().take(26).collect::<String>().replace('Z', "");
    let (y, mo, d, h, mi, sec, us, offset) = fromisoformat(&s)?;
    match offset {
        Some(off) => {
            let secs = days_from_civil(y, mo, d) * 86400 + (h * 3600 + mi * 60 + sec) as i64 - off;
            // timedelta.total_seconds(): the microseconds over 10**6
            Ok((secs as i128 * 1_000_000 + us as i128) as f64 / 1e6)
        }
        None => {
            // SAFETY: mktime reads and normalises the tm it is given; a zeroed tm is a valid one.
            let mut tm: libc::tm = unsafe { std::mem::zeroed() };
            tm.tm_year = (y - 1900) as i32;
            tm.tm_mon = mo as i32 - 1;
            tm.tm_mday = d as i32;
            tm.tm_hour = h as i32;
            tm.tm_min = mi as i32;
            tm.tm_sec = sec as i32;
            tm.tm_isdst = -1;
            let t = unsafe { libc::mktime(&mut tm) };
            Ok(t as f64 + us as f64 / 1e6)
        }
    }
}

/// A boot_uuid as a dict key: equal numbers are one key whatever their type, as in Python.
fn key(v: &Value) -> Result<String, String> {
    Ok(match v {
        Value::String(s) => format!("s{s}"),
        Value::Bool(b) => format!("n{}", *b as u8 as f64),
        Value::Number(n) => format!("n{}", n.as_f64().unwrap_or(f64::NAN)),
        Value::Null => "None".into(),
        v => return Err(format!("unhashable type: '{}'", type_name(v))),
    })
}

/// `needle in value` for a message that is not a string.
fn contains(value: &Value, needle: &str) -> Result<bool, String> {
    match value {
        Value::String(s) => Ok(s.contains(needle)),
        Value::Array(a) => Ok(a.iter().any(|v| v.as_str() == Some(needle))),
        Value::Object(o) => Ok(o.contains_key(needle)),
        v => Err(format!("argument of type '{}' is not iterable", type_name(v))),
    }
}

/// The boots of a decoded unified log, by boot_uuid in the order they first appear.
pub fn read(path: &str) -> Result<Vec<Boot>, ReadError> {
    let err = |e: crate::gz::Error| match e.kind {
        Kind::Os => ReadError::Os(e.message),
        Kind::Other => ReadError::Other(e.message),
    };
    let mut lines = GzLines::open(path).map_err(err)?;
    let mut keys: Vec<String> = Vec::new();
    let mut boots: Vec<Boot> = Vec::new();
    while let Some(line) = lines.next_line().map_err(err)? {
        let Ok(e) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let (ts, uuid) = (
            get(&e, "timestamp").map_err(ReadError::Other)?,
            get(&e, "boot_uuid").map_err(ReadError::Other)?,
        );
        let (Some(ts), Some(uuid)) = (ts, uuid) else {
            continue;
        };
        if !crate::logcheck::truthy(ts) || !crate::logcheck::truthy(uuid) {
            continue;
        }
        let k = key(uuid).map_err(ReadError::Other)?;
        let i = match keys.iter().position(|x| *x == k) {
            Some(i) => i,
            None => {
                keys.push(k);
                boots.push(Boot::default());
                boots.len() - 1
            }
        };
        let b = &mut boots[i];
        b.n += 1;
        let proc = match get(&e, "process").map_err(ReadError::Other)? {
            Some(v) if crate::logcheck::truthy(v) => match v {
                Value::String(s) => s.rsplit('/').next().unwrap_or("").to_string(),
                v => {
                    return Err(ReadError::Other(format!(
                        "'{}' object has no attribute 'rsplit'",
                        type_name(v)
                    )))
                }
            },
            _ => String::new(),
        };
        let empty = Value::String(String::new());
        let msg = match get(&e, "message").map_err(ReadError::Other)? {
            Some(v) if crate::logcheck::truthy(v) => v,
            _ => &empty,
        };
        let has = |needle: &str| contains(msg, needle).map_err(ReadError::Other);
        if proc == "loginwindow" && b.session.is_none() && has("SASetSessionState: enter")? {
            b.session = Some(stamp(ts).map_err(ReadError::Other)?);
        } else if proc == "launchd" && b.dock.is_none() && has("Successfully spawned Dock[")? {
            b.dock = Some(stamp(ts).map_err(ReadError::Other)?);
        } else if proc == "UserAccountUpdater" && has("was newUser: true")? {
            b.new_user = true;
        }
    }
    Ok(boots)
}

/// The checks: (name, ok, text), or None when no boot of the log reached a login.
pub fn judge(boots: &[Boot], max_dock: f64) -> Option<Vec<(&'static str, bool, String)>> {
    // a boot, not a stray line of another one
    let real: Vec<&Boot> = boots.iter().filter(|b| b.n >= 1000).collect();
    let b = real.iter().rfind(|b| b.session.is_some())?;
    let mut out = vec![
        (
            "one-boot",
            real.len() == 1,
            format!("{} boot(s) in the log", real.len()),
        ),
        (
            "not-new",
            !b.new_user,
            if b.new_user {
                "UserAccountUpdater says \"was newUser: true\"".into()
            } else {
                "no first-login line of UserAccountUpdater".into()
            },
        ),
    ];
    match b.dock {
        None => out.push(("dock", false, "launchd never spawned Dock".into())),
        Some(dock) => {
            let d = dock - b.session.unwrap();
            out.push((
                "dock",
                0.0 <= d && d <= max_dock,
                format!(
                    "Dock {} s after the session began (limit {} s)",
                    py::fixed(d, 2),
                    py::g(max_dock)
                ),
            ));
        }
    }
    Some(out)
}

/// `beringia check login-check [--max-dock SECONDS] RUN_DIR | UNIFIEDLOG.jsonl.gz`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(args, out, err) {
        Ok(a) => a,
        Err(status) => return status,
    };
    let max_dock = args.get("--max-dock").map_or(10.0, |v| py::parse_float(v).unwrap());
    let mut path = args.positional[0].clone();
    if std::path::Path::new(&path).is_dir() {
        path = std::path::Path::new(&path)
            .join("macos-logs")
            .join("unifiedlog.jsonl.gz")
            .to_string_lossy()
            .into_owned();
    }
    let boots = match read(&path) {
        Ok(b) => b,
        Err(ReadError::Os(e)) => {
            let _ = writeln!(err, "login_check: {e}");
            return 2;
        }
        Err(ReadError::Other(e)) => {
            let _ = writeln!(err, "login-check: {e}");
            return 1;
        }
    };
    let Some(res) = judge(&boots, max_dock) else {
        let _ = writeln!(err, "login_check: no login in {path} ({} boot(s))", boots.len());
        return 2;
    };
    let mut bad = false;
    for (name, ok, text) in res {
        let _ = writeln!(out, "{name:<9} {}: {text}", if ok { "ok" } else { "FAIL" });
        bad |= !ok;
    }
    i32::from(bad)
}
