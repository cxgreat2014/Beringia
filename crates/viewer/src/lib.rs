// SPDX-License-Identifier: GPL-2.0-only
//! beringia-viewer: a live window onto the hosted macOS, with its keyboard and pointer (WSLg or any X11/Wayland
//! display); was tools/input/viewer.py.
//!
//! It shows /dev/beringia-fb (the framebuffer macOS draws into) and writes this window's pointer moves, buttons, wheel
//! and keys to /dev/beringia-input as struct beringia_input_event records (crates/input, the records `beringia input`
//! writes). It is the live view of the software display path (beringia experiment, beringia demo chrome: no gpud);
//! beringia-windows.exe shows gpud's. Run as root, because both devices are root-only:
//!
//! ```text
//! sudo -E beringia-viewer [--fps 15] [--scale 1.0] [--view-only] [--instance N]
//! sudo beringia-viewer --bench 20        no window: time 20 frame grabs and conversions, then exit
//! ```
//!
//! Keys are sent as US-layout HID usages by key position: the key's keysym on a US layout (keys.rs), read as
//! `beringia input`'s key names (input.rs); the Super/Windows key is Command, Alt is Option. Instance N >= 1
//! (docs/adr/0009-two-instances.md) has /dev/beringia-fbN and /dev/beringia-inputN. The options, messages and exit
//! statuses are the script's; where it stopped with a traceback this prints `beringia-viewer: <message>` and exits 1.
//! The machine's paths (/dev, /sys) are under $BERINGIA_TEST_SYSROOT when that is set (tests), as for `beringia`.
use std::io::Write;
use std::path::{Path, PathBuf};

use beringia_perf::py::{self, Cli, Opt};

pub mod frames;
pub mod input;
pub mod keys;
pub mod window;

pub const PROG: &str = "beringia-viewer";

pub const CLI: Cli = Cli {
    usage: "usage: beringia-viewer [-h] [--fps FPS] [--scale SCALE] [--view-only]
                       [--bench N] [--instance N]
",
    help: "usage: beringia-viewer [-h] [--fps FPS] [--scale SCALE] [--view-only]
                       [--bench N] [--instance N]

beringia-viewer: a live window onto the hosted macOS, with its keyboard and
pointer (WSLg or any X11/Wayland display).

options:
  -h, --help     show this help message and exit
  --fps FPS
  --scale SCALE  2 = double size, 0.5 = half size
  --view-only    do not send input
  --bench N      time N frame conversions without a window
  --instance N   instance N's display and input (default $BERINGIA_INSTANCE,
                 else 0)
",
    prog: PROG,
    options: &[
        Opt {
            long: "--fps",
            takes_value: true,
        },
        Opt {
            long: "--scale",
            takes_value: true,
        },
        Opt {
            long: "--view-only",
            takes_value: false,
        },
        Opt {
            long: "--bench",
            takes_value: true,
        },
        Opt {
            long: "--instance",
            takes_value: true,
        },
    ],
    positional: "",
    many: false,
    required: &[],
    floats: &["--fps", "--scale"],
    ints: &["--bench"],
};

/// Why the program stopped: `Bare` for the script's own messages (SystemExit), `Named` for what stopped it with a
/// traceback, which this gives with the program's name. Both exit 1.
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    Bare(String),
    Named(String),
}

impl Stop {
    pub fn print(&self, err: &mut dyn Write) -> i32 {
        let _ = match self {
            Stop::Bare(m) => writeln!(err, "{m}"),
            Stop::Named(m) => writeln!(err, "{PROG}: {m}"),
        };
        1
    }
}

/// The last panic's message, which the program's panic hook keeps (main.rs): a panic, winit's among them, ends the
/// program with a message rather than a backtrace.
pub static PANIC: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The last panic's message, taken.
pub fn panicked() -> String {
    PANIC
        .lock()
        .ok()
        .and_then(|mut p| p.take())
        .unwrap_or_else(|| "panicked".into())
}

/// A machine path (/dev, /sys) as this program opens it: under $BERINGIA_TEST_SYSROOT when that is set.
pub fn machine(p: &str) -> PathBuf {
    match std::env::var_os("BERINGIA_TEST_SYSROOT").filter(|r| !r.is_empty()) {
        Some(root) if p.starts_with("/dev/") || p.starts_with("/sys/") => Path::new(&root).join(&p[1..]),
        _ => PathBuf::from(p),
    }
}

/// An OS error without a file, as Python words it: `[Errno 5] Input/output error`.
pub fn errno(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(code) => {
            let text = std::io::Error::from_raw_os_error(code).to_string();
            let text = text.strip_suffix(&format!(" (os error {code})")).unwrap_or(&text);
            format!("[Errno {code}] {text}")
        }
        None => e.to_string(),
    }
}

/// An instance's devices, as messages name them.
#[derive(Debug, Clone, PartialEq)]
pub struct Devices {
    pub fb: String,
    pub geometry: String,
    pub input: String,
}

impl Devices {
    /// Instance `n`'s devices; None: $BERINGIA_INSTANCE's, with $BERINGIA_INPUT_DEV's input when that is set (an
    /// instance given by number takes its own input device, as the script's --instance did).
    pub fn of(n: Option<&str>) -> Result<Devices, String> {
        let env = std::env::var("BERINGIA_INSTANCE").unwrap_or_default();
        let id = beringia_input::instance_id(n.unwrap_or(&env))?;
        let input = match (n, std::env::var("BERINGIA_INPUT_DEV")) {
            (None, Ok(dev)) if !dev.is_empty() => dev,
            _ => beringia_input::device_path(id, "input"),
        };
        Ok(Devices {
            fb: beringia_input::device_path(id, "fb"),
            geometry: format!("/sys/class/beringia/beringia{id}-fb/geometry"),
            input,
        })
    }
}

/// The command line's values.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub fps: f64,
    pub scale: f64,
    pub view_only: bool,
    /// N of --bench; past 127 bits the largest of its sign (as many grabs as never end, or none).
    pub bench: Option<i128>,
    pub instance: Option<String>,
}

impl Options {
    fn of(a: &py::Args) -> Options {
        let float = |k: &str, default: f64| a.get(k).and_then(py::parse_float).unwrap_or(default);
        Options {
            fps: float("--fps", 15.0),
            scale: float("--scale", 1.0),
            view_only: a.get("--view-only").is_some(),
            bench: a.get("--bench").map(|v| match py::parse_int(v, false) {
                py::Int::Ok(n) => n,
                _ if v.trim_start().starts_with('-') => i128::MIN,
                _ => i128::MAX,
            }),
            instance: a.get("--instance").map(str::to_string),
        }
    }
}

/// `beringia-viewer ARGS`: the exit status.
pub fn main(argv: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    // the script worked out its devices when it was loaded: a bad $BERINGIA_INSTANCE stopped it before its options
    if let Err(m) = Devices::of(None) {
        return Stop::Bare(m).print(err);
    }
    let opts = match CLI.parse(argv, out, err) {
        Ok(a) => Options::of(&a),
        Err(code) => return code,
    };
    let devices = match Devices::of(opts.instance.as_deref()) {
        Ok(d) => d,
        Err(m) => return Stop::Bare(m).print(err),
    };
    // NaN passes, as it did
    if opts.scale <= 0.0 || opts.fps <= 0.0 {
        let _ = writeln!(err, "{}{PROG}: error: --scale and --fps must be positive", CLI.usage);
        return 2;
    }
    let done = match opts.bench {
        Some(n) if n != 0 => frames::bench(&devices, n, out),
        _ => window::run(&devices, &opts),
    };
    match done {
        Ok(()) => 0,
        Err(stop) => stop.print(err),
    }
}
