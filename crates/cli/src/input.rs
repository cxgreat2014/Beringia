// SPDX-License-Identifier: GPL-2.0-only
//! `beringia input`: the hosted macOS's synthetic keyboard, absolute pointer and wheel driven from Linux (was
//! tools/input/inject.py). It writes struct beringia_input_event records (native/include/beringia/abi.h, beringia-abi)
//! to /dev/beringia-input, the ring the hosted kernel drains through BERINGIA_CALL_INPUT_READ; instance N >= 1 has
//! /dev/beringia-inputN (docs/adr/0009-two-instances.md). The records and the key names are crates/input's
//! (beringia-input), which beringia-viewer shares. Options come before the command, and only there, as the script read
//! them.
use std::io::Write;
use std::time::Duration;

use beringia_input::{
    beringia_input_event, bytes, device_path, instance_id, key_event, pointer_event, scroll_event, usage_for_char,
    usage_for_name, BERINGIA_INPUT_KEEP, LSHIFT, NOTCH,
};
use beringia_perf::py;

use crate::run::sys::Sys;

pub const HELP: &str = "
beringia input: drive Beringia's synthetic keyboard, absolute pointer and wheel from Linux.

Writes fixed-size struct beringia_input_event records to /dev/beringia-input
(the ring the hosted kernel drains through BERINGIA_CALL_INPUT_READ).  The
layout is struct beringia_input_event in native/include/beringia/abi.h:

    u32 type, u32 code, s32 x, s32 y, u32 buttons, u32 down, u64 timestamp

A scroll record (type 3) carries wheel deltas in x (right > 0) and y (away from
the user, up > 0), 120 per notch.

Usage:
    beringia input key a                 tap 'a' (press + release)
    beringia input key a down            hold 'a'
    beringia input key a up              release 'a'
    beringia input key lshift down       hold the left shift modifier
    beringia input text \"Hello 1\"        type a string (US layout)
    beringia input move 0.5 0.6          move to 50% / 60% of the screen
    beringia input move 640 400          move to raw coordinates 0..32767
    beringia input click                 left click
    beringia input click right down      hold the right button
    beringia input click right up        release it
    beringia input scroll down 5         turn the wheel 5 notches towards you (the page moves down
                                         with macOS's \"natural\" scrolling off, as image patch gui-user sets it)
    beringia input scroll up 0.5         half a notch away from you (fractions add up in the kext)
    beringia input scroll left 2         tilt the wheel left (also: right)
    beringia input raw 1 0x04 0 0 0 1    raw record: type code x y buttons down
    beringia input state                 the host's counters (/sys/class/beringia/beringia<N>-input/stats)

Options:
    -d DEV / --device DEV   default $BERINGIA_INPUT_DEV, else the instance's device
    -i N / --instance N     instance N's device (docs/adr/0019-dynamic-multi-instance.md): /dev/beringia/<N>/input
                            (N in 0..63); default $BERINGIA_INSTANCE, else 0
    -n / --dry-run          print the 32-byte records instead of writing
    --delay MS              down/up gap for taps and text (default 25 ms)

Only the Linux side parses names; the ring and the kext see HID usages.
";

fn stats_path(instance: u32) -> String {
    format!("/sys/class/beringia/beringia{instance}-input/stats")
}

fn button(name: &str) -> Option<u32> {
    match name {
        "left" => Some(1),
        "right" => Some(2),
        "middle" => Some(4),
        _ => None,
    }
}

/// A wheel direction's (x, y) sign.
fn direction(name: &str) -> Option<(i32, i32)> {
    match name {
        "up" => Some((0, 1)),
        "down" => Some((0, -1)),
        "left" => Some((-1, 0)),
        "right" => Some((1, 0)),
        _ => None,
    }
}

/// Where the records go: the device, or a list (dry run, tests).
pub trait Sink {
    fn emit(&mut self, record: [u8; 32]) -> Result<(), String>;
}

impl Sink for Vec<[u8; 32]> {
    fn emit(&mut self, record: [u8; 32]) -> Result<(), String> {
        self.push(record);
        Ok(())
    }
}

/// The input device, opened for each record. Write-only and never created: a missing node (a run before the modules
/// load, or a tree whose module failed to register it) must not become a regular file that takes every later write
/// instead of the guest and shadows the misc device on the next load, so that the run looks deaf.
pub struct Device<'a> {
    pub sys: &'a Sys,
    /// The device as named (messages); opened through `sys`.
    pub name: String,
}

impl Sink for Device<'_> {
    fn emit(&mut self, record: [u8; 32]) -> Result<(), String> {
        use std::os::unix::fs::FileTypeExt;
        let name = &self.name;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .open(self.sys.path(name))
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => {
                    format!("no input device {name}; /dev/beringia/<N>/input exists while instance N is active")
                }
                std::io::ErrorKind::PermissionDenied => format!("permission denied; run with access to {name}"),
                _ => py::os_error(&e, name),
            })?;
        let st = f.metadata().map_err(|e| errno(&e))?;
        if !st.file_type().is_char_device() {
            return Err(format!(
                "{name} is not a character device (is beringia_host loaded? remove the file)"
            ));
        }
        let n = f.write(&record).map_err(|e| errno(&e))?;
        if n != record.len() {
            return Err(format!("{name}: short write ({n} of {})", record.len()));
        }
        Ok(())
    }
}

/// An OS error without a file, as Python words it: `[Errno 22] Invalid argument`.
fn errno(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(code) => {
            let text = e.to_string();
            let text = text
                .strip_suffix(&format!(" (os error {code})"))
                .unwrap_or(&text)
                .to_string();
            format!("[Errno {code}] {text}")
        }
        None => e.to_string(),
    }
}

/// `delay` milliseconds as the gap between records; None past what Python's time.sleep took (int64 nanoseconds).
pub fn pause(ms: i128) -> Option<Duration> {
    let secs = ms as f64 / 1000.0;
    (secs * 1e9 < i64::MAX as f64).then(|| Duration::from_secs_f64(secs))
}

/// The records of one command, with the down/up gap of taps and text (None: one too long to wait, an error when a
/// command waits).
pub struct Injector<'a> {
    pub sink: &'a mut dyn Sink,
    pub delay: Option<Duration>,
}

impl Injector<'_> {
    fn sleep(&self) -> Result<(), String> {
        let d = self.delay.ok_or("timestamp out of range for platform time_t")?;
        std::thread::sleep(d);
        Ok(())
    }

    fn emit(&mut self, e: beringia_input_event) -> Result<(), String> {
        self.sink.emit(bytes(&e))
    }

    fn tap_key(&mut self, usage: u32) -> Result<(), String> {
        self.emit(key_event(usage, true))?;
        self.sleep()?;
        self.emit(key_event(usage, false))
    }

    pub fn key(&mut self, name: &str, action: &str) -> Result<(), String> {
        let usage = usage_for_name(name).map_err(|k| format!("no key named {}", py::repr_str(&k)))?;
        match action {
            "down" => self.emit(key_event(usage, true)),
            "up" => self.emit(key_event(usage, false)),
            _ => self.tap_key(usage),
        }
    }

    /// Each character's key on a US keyboard, the left shift held around the runs that need it.
    pub fn text(&mut self, s: &str) -> Result<(), String> {
        let mut shift = false;
        for c in s.chars() {
            let (usage, need) =
                usage_for_char(c).ok_or_else(|| format!("no key named {}", py::repr_str(&c.to_string())))?;
            if need != shift {
                self.emit(key_event(LSHIFT, need))?;
                shift = need;
            }
            self.tap_key(usage)?;
        }
        if shift {
            self.emit(key_event(LSHIFT, false))?;
        }
        Ok(())
    }

    /// Fractions of the screen when both are within 0..1, else the pointer's own 0..32767 (clamped).
    pub fn move_to(&mut self, a: &str, b: &str) -> Result<(), String> {
        let (fx, fy) = (float(a)?, float(b)?);
        let (x, y) = if (0.0..=1.0).contains(&fx) && (0.0..=1.0).contains(&fy) {
            (round(fx * 32767.0)?, round(fy * 32767.0)?)
        } else {
            (round(fx)?.clamp(0.0, 32767.0), round(fy)?.clamp(0.0, 32767.0))
        };
        self.emit(pointer_event(x as i32, y as i32, BERINGIA_INPUT_KEEP))
    }

    pub fn click(&mut self, mask: u32, action: &str) -> Result<(), String> {
        match action {
            "down" => self.emit(pointer_event(-1, -1, mask)),
            "up" => self.emit(pointer_event(-1, -1, 0)),
            _ => {
                self.emit(pointer_event(-1, -1, mask))?;
                self.sleep()?;
                self.emit(pointer_event(-1, -1, 0))
            }
        }
    }

    /// One record per notch (the rest of a fraction last), `delay` apart, as a wheel turns: macOS accelerates a fast
    /// turn.
    pub fn scroll(&mut self, (sx, sy): (i32, i32), notches: f64) -> Result<(), String> {
        let units = round(notches * NOTCH as f64)?;
        if units <= 0.0 {
            return Err("scroll needs a positive number of notches".into());
        }
        // a whole number below 2^53 counts exactly; a larger one never ends, as it never did
        let mut units = units.min(u64::MAX as f64) as u64;
        while units > 0 {
            let step = units.min(NOTCH as u64) as i32;
            self.emit(scroll_event(sx * step, sy * step))?;
            units -= step as u64;
            if units > 0 {
                self.sleep()?;
            }
        }
        Ok(())
    }
}

/// `float(text)`.
fn float(s: &str) -> Result<f64, String> {
    py::parse_float(s).ok_or_else(|| format!("could not convert string to float: {}", py::repr_str(s)))
}

/// `round(x)` to an integer: halves to the even one; NaN and the infinities are Python's errors.
fn round(x: f64) -> Result<f64, String> {
    if x.is_nan() {
        return Err("cannot convert float NaN to integer".into());
    }
    if x.is_infinite() {
        return Err("cannot convert float infinity to integer".into());
    }
    Ok(x.round_ties_even() + 0.0)
}

/// Instance `n`'s device (default BERINGIA_INSTANCE's).
pub fn input_device(n: Option<&str>) -> Result<String, String> {
    let env = std::env::var("BERINGIA_INSTANCE").unwrap_or_default();
    let id = instance_id(n.unwrap_or(&env))?;
    Ok(device_path(id, "input"))
}

struct Opts {
    dry_run: bool,
    /// Milliseconds; None for an integer too large to keep.
    delay: Option<i128>,
    device: String,
    instance: u32,
}

enum Parsed {
    Run(Opts, Vec<String>),
    Help,
}

/// The options before the command. `instance` is the one `beringia -i N` took before them; an `-i` among them
/// replaces it. An explicit device wins, in whatever order; then the instance; then BERINGIA_INPUT_DEV, then
/// BERINGIA_INSTANCE's device.
fn parse_args(args: &[String], instance: Option<u32>) -> Result<Parsed, Stop> {
    let mut opts = Opts {
        dry_run: false,
        delay: Some(25),
        device: String::new(),
        instance: 0,
    };
    let mut device: Option<String> = None;
    let mut instance: Option<String> = instance.map(|n| n.to_string());
    let mut i = 0;
    let value = |i: &mut usize, opt: &str| {
        *i += 1;
        args.get(*i).cloned().ok_or_else(|| format!("{opt} needs a value"))
    };
    while i < args.len() && args[i].starts_with('-') {
        let a = args[i].as_str();
        match a {
            "-d" | "--device" => device = Some(value(&mut i, a)?),
            "-i" | "--instance" => instance = Some(value(&mut i, a)?),
            "-n" | "--dry-run" => opts.dry_run = true,
            "--delay" => {
                let v = value(&mut i, a)?;
                opts.delay = match py::parse_int(&v, false) {
                    py::Int::Ok(n) => Some(n),
                    py::Int::TooBig => None,
                    py::Int::Invalid => {
                        return Err(format!("invalid literal for int() with base 10: {}", py::repr_str(&v)).into())
                    }
                };
            }
            "-h" | "--help" => return Ok(Parsed::Help),
            _ => return Err(format!("unknown option {a}").into()),
        }
        i += 1;
    }
    let env_inst = std::env::var("BERINGIA_INSTANCE").unwrap_or_default();
    opts.instance = match instance.as_deref() {
        Some(n) => instance_id(n).map_err(Stop::Bare)?,
        None => instance_id(&env_inst).unwrap_or(0),
    };
    opts.device = match (device, instance) {
        (Some(d), _) => d,
        (None, Some(n)) => input_device(Some(&n)).map_err(Stop::Bare)?,
        (None, None) => match std::env::var("BERINGIA_INPUT_DEV") {
            Ok(d) if !d.is_empty() => d,
            _ => input_device(None).map_err(Stop::Bare)?,
        },
    };
    Ok(Parsed::Run(opts, args[i..].to_vec()))
}

/// An error and its words: `Bare` for the instance number's, which the script gave without the program's name.
enum Stop {
    Named(String),
    Bare(String),
}

impl From<String> for Stop {
    fn from(m: String) -> Stop {
        Stop::Named(m)
    }
}

/// `beringia input ARGS` on `sys`'s machine: the exit status; the dry run's lines and `state` go to `out`.
pub fn main(sys: &Sys, args: &[String], instance: Option<u32>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match run(sys, args, instance, out) {
        Ok(code) => code,
        Err(Stop::Named(m)) => {
            let _ = writeln!(err, "beringia input: {m}");
            1
        }
        Err(Stop::Bare(m)) => {
            let _ = writeln!(err, "{m}");
            1
        }
    }
}

fn run(sys: &Sys, args: &[String], instance: Option<u32>, out: &mut dyn Write) -> Result<i32, Stop> {
    let (opts, args) = match parse_args(args, instance)? {
        Parsed::Run(o, a) => (o, a),
        Parsed::Help => {
            let _ = writeln!(out, "{HELP}");
            return Ok(0);
        }
    };
    let Some((cmd, rest)) = args.split_first() else {
        let _ = writeln!(out, "{HELP}");
        return Ok(2);
    };
    let cmd = cmd.to_lowercase();
    let delay = opts.delay.and_then(|ms| pause(ms.max(0)));
    let mut records: Vec<[u8; 32]> = Vec::new();
    let mut device = Device {
        sys,
        name: opts.device.clone(),
    };
    let sink: &mut dyn Sink = if opts.dry_run { &mut records } else { &mut device };
    let mut inj = Injector { sink, delay };
    match cmd.as_str() {
        "key" | "keydown" | "keyup" => {
            let Some(name) = rest.first() else {
                return Err("key needs a name".to_string().into());
            };
            let mut action = match cmd.as_str() {
                "keydown" => "down",
                "keyup" => "up",
                _ => "tap",
            };
            if cmd == "key" {
                if let Some(a) = rest.get(1).filter(|a| ["down", "up", "tap"].contains(&a.as_str())) {
                    action = a;
                }
            }
            inj.key(name, action)?;
        }
        "text" => {
            if rest.is_empty() {
                return Err("text needs a string".to_string().into());
            }
            inj.text(&rest.join(" "))?;
        }
        "move" => {
            let [a, b] = rest else {
                return Err("move needs X Y".to_string().into());
            };
            inj.move_to(a, b)?;
        }
        "click" => {
            let mut rest = rest;
            let mut mask = 1;
            if let Some(m) = rest.first().and_then(|b| button(&b.to_lowercase())) {
                mask = m;
                rest = &rest[1..];
            }
            let mut action = "tap";
            if let Some(a) = rest.first() {
                if !["down", "up", "tap"].contains(&a.as_str()) {
                    return Err("click action must be down/up".to_string().into());
                }
                action = a;
            }
            inj.click(mask, action)?;
        }
        "scroll" => {
            let dir = rest.first().and_then(|d| direction(&d.to_lowercase()));
            let (Some(dir), true) = (dir, rest.len() <= 2) else {
                return Err("scroll up|down|left|right [NOTCHES]".to_string().into());
            };
            let notches = match rest.get(1) {
                Some(n) => float(n)?,
                None => 1.0,
            };
            inj.scroll(dir, notches)?;
        }
        "raw" => {
            if rest.len() != 6 {
                return Err("raw TYPE CODE X Y BUTTONS DOWN".to_string().into());
            }
            let mut v = [0i128; 6];
            for (slot, s) in v.iter_mut().zip(rest) {
                *slot = match py::parse_int(s, true) {
                    py::Int::Ok(n) => n,
                    py::Int::TooBig => i128::MAX,
                    py::Int::Invalid => {
                        return Err(format!("invalid literal for int() with base 0: {}", py::repr_str(s)).into())
                    }
                };
            }
            let u = |n: i128| u32::try_from(n).map_err(|_| "'I' format requires 0 <= number <= 4294967295".to_string());
            let i = |n: i128| {
                i32::try_from(n).map_err(|_| "'i' format requires -2147483648 <= number <= 2147483647".to_string())
            };
            let e = beringia_input_event {
                type_: u(v[0])?,
                code: u(v[1])?,
                x: i(v[2])?,
                y: i(v[3])?,
                buttons: u(v[4])?,
                down: u(v[5])?,
                timestamp: 0,
            };
            inj.emit(e)?;
        }
        "state" => {
            let stats = stats_path(opts.instance);
            match std::fs::read(sys.path(&stats)) {
                Ok(b) => {
                    let text = String::from_utf8(b).map_err(|_| format!("{stats}: not UTF-8"))?;
                    let _ = out.write_all(text.replace("\r\n", "\n").replace('\r', "\n").as_bytes());
                }
                Err(e) => {
                    let _ = writeln!(
                        out,
                        "beringia input: host stats unavailable: {}",
                        py::os_error(&e, &stats)
                    );
                    return Ok(1);
                }
            }
        }
        _ => return Err(format!("unknown command {cmd}").into()),
    }
    for (i, r) in records.iter().enumerate() {
        let hex: Vec<String> = r.iter().map(|b| format!("{b:02x}")).collect();
        let _ = writeln!(out, "{i:2}: {}", hex.join(" "));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(t: u32, code: u32, x: i32, y: i32, buttons: u32, down: u32) -> [u8; 32] {
        bytes(&beringia_input_event {
            type_: t,
            code,
            x,
            y,
            buttons,
            down,
            timestamp: 0,
        })
    }

    fn records(f: impl FnOnce(&mut Injector) -> Result<(), String>) -> Result<Vec<[u8; 32]>, String> {
        let mut v: Vec<[u8; 32]> = Vec::new();
        let mut inj = Injector {
            sink: &mut v,
            delay: Some(Duration::ZERO),
        };
        f(&mut inj)?;
        Ok(v)
    }

    #[test]
    fn text_holds_shift_around_the_runs_that_need_it() {
        let k = |u, d| rec(1, u, 0, 0, 0, d);
        let v = records(|i| i.text("aB!c")).unwrap();
        assert_eq!(
            v,
            [
                k(0x04, 1),
                k(0x04, 0),
                k(0xe1, 1),
                k(0x05, 1),
                k(0x05, 0),
                k(0x1e, 1),
                k(0x1e, 0),
                k(0xe1, 0),
                k(0x06, 1),
                k(0x06, 0),
            ]
        );
        let v = records(|i| i.text("A")).unwrap();
        assert_eq!(v.last(), Some(&k(0xe1, 0)), "shift let go at the end");
        // what came before an unknown character is already out
        let mut v: Vec<[u8; 32]> = Vec::new();
        let mut inj = Injector {
            sink: &mut v,
            delay: Some(Duration::ZERO),
        };
        assert_eq!(inj.text("aé"), Err("no key named 'é'".into()));
        assert_eq!(v.len(), 2);
    }

    #[test]
    fn moves_are_fractions_or_raw_coordinates() {
        let p = |x, y| rec(2, 0, x, y, BERINGIA_INPUT_KEEP, 0);
        assert_eq!(records(|i| i.move_to("0.5", "1")).unwrap(), [p(16384, 32767)]);
        assert_eq!(records(|i| i.move_to("0", "0")).unwrap(), [p(0, 0)]);
        assert_eq!(
            records(|i| i.move_to("640", "0.5")).unwrap(),
            [p(640, 0)],
            "both raw then"
        );
        assert_eq!(
            records(|i| i.move_to("2.5", "3.5")).unwrap(),
            [p(2, 4)],
            "halves to even"
        );
        assert_eq!(records(|i| i.move_to("-5", "1e9")).unwrap(), [p(0, 32767)], "clamped");
        assert_eq!(
            records(|i| i.move_to("x", "1")),
            Err("could not convert string to float: 'x'".into())
        );
        assert_eq!(
            records(|i| i.move_to("nan", "1")),
            Err("cannot convert float NaN to integer".into())
        );
        assert_eq!(
            records(|i| i.move_to("2", "-inf")),
            Err("cannot convert float infinity to integer".into())
        );
    }

    #[test]
    fn scrolls_go_a_notch_a_record() {
        let s = |x, y| rec(3, 0, x, y, 0, 0);
        assert_eq!(
            records(|i| i.scroll((0, -1), 2.5)).unwrap(),
            [s(0, -120), s(0, -120), s(0, -60)]
        );
        assert_eq!(records(|i| i.scroll((1, 0), 0.5)).unwrap(), [s(60, 0)]);
        assert_eq!(
            records(|i| i.scroll((0, 1), 0.0)),
            Err("scroll needs a positive number of notches".into())
        );
        assert_eq!(
            records(|i| i.scroll((0, 1), 0.004)),
            Err("scroll needs a positive number of notches".into())
        );
    }

    #[test]
    fn clicks_press_and_release() {
        let b = |m| rec(2, 0, -1, -1, m, 0);
        assert_eq!(records(|i| i.click(2, "tap")).unwrap(), [b(2), b(0)]);
        assert_eq!(records(|i| i.click(4, "down")).unwrap(), [b(4)]);
        assert_eq!(records(|i| i.click(4, "up")).unwrap(), [b(0)]);
    }
}
