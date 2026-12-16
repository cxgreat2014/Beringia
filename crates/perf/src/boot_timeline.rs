// SPDX-License-Identifier: GPL-2.0-only
//! `beringia perf boot-timeline`: when each phase of a run's boot happened, on one clock, from the artifacts the run
//! already has (was tools/perf/boot-timeline.py, with the same arguments, output and exit status).
//!
//! ```text
//! beringia perf boot-timeline RUN_DIR [--ulog FILE] [--timesync DIR] [--frames DIR[:LABEL] ...] [--bridge FILE]
//!                                     [--gpud-log FILE] [--window N] [--json | --marks]
//! beringia perf boot-timeline --table RESULT.json ...      a Markdown table of several runs' --json results
//! ```
//!
//! The clock is g: the guest's mach_absolute_time in seconds, which XNU's rtclock_early_init sets to 0 a few
//! milliseconds after the loader enters vstart (osfmk/i386/i386_init.c: rtclock_early_init; osfmk/i386/rtclock.c:
//! rtc_nanotime_init(0)). Each source is put on it:
//!
//! - the console (RUN/console.log, or console-run.log of older runs): Linux printk time t; g = t - t0, with t0 the
//!   least t - N/1e9 over launchd's "[System Event] [N]" lines (N is mach_absolute_time in ns when launchd logged the
//!   line; a console line arrives later, never earlier). Without such lines t0 is the printk time of "xnu: entering
//!   vstart".
//! - a trace.txt alone (no host time): a line lies between the anchors around it: vstart (0), the System Event lines,
//!   and the loader's statistics blocks (block k is printed at k x stats_secs).
//! - the unified log (RUN/macos-logs/unifiedlog.jsonl.gz, from beringia debug harvest): its timestamps are the guest's
//!   calendar as the decoder rebuilds it from the timesync records, and timed steps that calendar during the boot. The
//!   offsets come from the timesync records (RUN/macos-logs/logarchive/timesync), else from timed's own
//!   "cmd,apply,src,settimeofday,...,mach,M,adjust,A,...,after_m,M2" lines, else from launchd lines found in both the
//!   console and the unified log (a step is then not corrected). A calendar time just after a backward step fits two
//!   values of g: both are kept (lo, hi).
//! - screenshots (--frames, a frames.tsv series or an older directory of BMPs): guest_ms (beringia-gpud's present
//!   dump) is g directly; epoch_ms (the viewer, the Windows capture) goes through --bridge, a TSV with
//!   host_realtime_ms and guest_ms columns.
//! - the loader's statistics ("xnu: cpu N: S s, idle X% ...", beringia_xnu.ko stats_secs): each hosted CPU's busy
//!   share (100 - idle) and world switches a second, per interval.
//!
//! Phases (the same definition for every run; a phase no source shows is missing, "缺", never 0):
//!
//! ```text
//! 内核启动  console "xnu: entering vstart"             BSD root  console "BSD root:"
//! launchd   console "load_init_program: attempting to load /sbin/launchd" (else its first unified log line)
//! WindowServer, loginwindow  their first unified log line ("Login Window Application Started"); else the first
//!           console line naming them (later: a kext's or the kernel's message)
//! 自动登录完成  loginwindow's "login state: CreateAndSwitch" (authenticated, keychain and keybag unlocked, the user's
//!           session created)
//! Dock, Finder  their first unified log line
//! 首个非黑帧  the first frame after the longest stretch of black frames (mean of R, G, B below 8, as
//!           beringia check boot-ui-check's BLANK_MEAN), the earliest over the series given
//! 桌面可用  loginwindow's "login state: LoginComplete", its last login state
//! ```
//!
//! Also: launchd's "Got first unlock" (the user's keybag unlocked at login, a few tenths of a second before
//! loginwindow's KeybagUnlocked) from launchd's own calendar time in its console line, paired with its "[System
//! Event]" twins: it needs no unified log and no host time, so a trace.txt alone has it, but timed's later step of the
//! calendar is not corrected (against the unified log's g of the same line: -2.20 to +0.49 s over ten runs). Every
//! loginwindow login state; the largest gaps between consecutive milestones with the hosted CPUs' busy share and the
//! unified log's writers in each; each process's log lines in the first N seconds; the crash reports
//! (macos-logs/DiagnosticReports/*.ips).
//!
//! Where the Python tool stopped with a traceback (an unreadable file, a malformed statistics or launchd line, a
//! broken frames.tsv, a --table file that is not one of its results), this prints "boot-timeline: <what>" to stderr
//! and exits 1, with nothing on stdout. A usage error exits 2 with clap's message.
use std::io::{BufReader, Write};

use clap::{CommandFactory, FromArgMatches, Parser};

pub mod console;
pub mod frames;
pub mod py;
pub mod render;
pub mod ulog;

use py::V;

/// What a step returns: Err is the message of a failure that stops the tool (exit 1).
pub type R<T> = Result<T, String>;

/// The phases, in order: (key, label).
pub const PHASES: [(&str, &str); 10] = [
    ("kernel", "内核启动"),
    ("bsd_root", "BSD root"),
    ("launchd", "launchd"),
    ("windowserver", "WindowServer"),
    ("loginwindow", "loginwindow"),
    ("autologin", "自动登录完成"),
    ("dock", "Dock"),
    ("finder", "Finder"),
    ("first_nonblack", "首个非黑帧"),
    ("desktop", "桌面可用"),
];
pub const MISSING: &str = "缺";
/// beringia check boot-ui-check's BLANK_MEAN (crates/checks/src/boot_ui_check.rs).
const BLACK_MEAN: f64 = 8.0;
/// Two readings of a calendar time closer than this are one.
const AMBIGUOUS: f64 = 0.005;
/// Events the chain of milestones leaves out.
const CHAIN_SKIP: [&str; 7] = [
    "autologin",
    "desktop",
    "first_nonblack",
    "black_start",
    "frame_first",
    "first_present",
    "first_unlock",
];

/// A pattern as the .py wrote it, read as Python's re reads a str pattern: `\d` is taken as ASCII digits only (Python's
/// also matches other scripts' digits) and `\s` also matches the separators \x1c-\x1f.
fn rx(pattern: &str) -> regex::Regex {
    regex::Regex::new(&pattern.replace(r"\d", "[0-9]").replace(r"\s", r"[\s\x1c-\x1f]")).unwrap()
}

/// An event on g: g, lo and hi rounded to 0.1 ms, the detail cut at 160 characters.
fn event(g: f64, source: &str, detail: &str, lo: Option<f64>, hi: Option<f64>, note: &str) -> V {
    V::Dict(vec![
        ("g".into(), V::Float(py::round(g, 4))),
        ("lo".into(), V::Float(py::round(lo.unwrap_or(g), 4))),
        ("hi".into(), V::Float(py::round(hi.unwrap_or(g), 4))),
        ("source".into(), V::str(source)),
        ("detail".into(), V::str(py::head(detail, 160))),
        ("note".into(), V::str(note)),
        ("missing".into(), V::str("")),
    ])
}

/// A phase no source shows, and why.
fn missing(reason: &str) -> V {
    V::Dict(vec![
        ("g".into(), V::Null),
        ("lo".into(), V::Null),
        ("hi".into(), V::Null),
        ("source".into(), V::str("")),
        ("detail".into(), V::str("")),
        ("note".into(), V::str("")),
        ("missing".into(), V::str(reason)),
    ])
}

fn g_of(e: Option<&V>) -> Option<f64> {
    e.and_then(|e| e.get("g")).and_then(V::num)
}

#[derive(Parser, Debug)]
#[command(
    name = "boot-timeline",
    args_override_self = true,
    infer_long_args = true,
    about = "boot-timeline: when each phase of a run's boot happened, on one clock, from the artifacts the run \
             already has."
)]
struct Args {
    run_dir: Option<String>,
    /// unifiedlog.jsonl(.gz), when it is not in RUN_DIR/macos-logs
    #[arg(long)]
    ulog: Option<String>,
    /// the logarchive's timesync directory
    #[arg(long)]
    timesync: Option<String>,
    /// a screenshot directory, DIR or DIR:LABEL
    #[arg(long, action = clap::ArgAction::Append, allow_hyphen_values = true)]
    frames: Vec<String>,
    /// TSV with host_realtime_ms and guest_ms, for epoch_ms frames
    #[arg(long)]
    bridge: Option<String>,
    /// beringia-gpud's log (FRAME lines)
    #[arg(long)]
    gpud_log: Option<String>,
    /// log lines per process in the first N s (120)
    #[arg(long, value_parser = window, allow_negative_numbers = true)]
    window: Option<f64>,
    /// the result as JSON
    #[arg(long)]
    json: bool,
    /// ktsum's --marks for this boot: NAME=SECONDS,... (launchd, WindowServer, the login, the Dock, LoginComplete)
    #[arg(long, conflicts_with = "json")]
    marks: bool,
    /// a Markdown table of --json results
    #[arg(long, value_name = "RESULT.json", num_args = 1..)]
    table: Option<Vec<String>>,
}

fn window(s: &str) -> Result<f64, String> {
    py::float(s).ok_or_else(|| format!("invalid float value: {}", py::repr_str(s)))
}

/// `beringia perf boot-timeline ARGS`; returns the exit status.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let argv = std::iter::once("boot-timeline".to_string()).chain(args.iter().cloned());
    let parsed = Args::command().try_get_matches_from(argv).and_then(|m| {
        let mut a = Args::from_arg_matches(&m)?;
        // argparse's nargs="+" keeps the last --table's files, not all of them
        if let Ok(Some(mut occurrences)) = m.try_get_occurrences::<String>("table") {
            a.table = occurrences.next_back().map(|o| o.cloned().collect());
        }
        Ok(a)
    });
    let a = match parsed {
        Ok(a) => a,
        Err(e) => {
            let text = e.render().to_string();
            return if e.use_stderr() {
                let _ = write!(err, "{text}");
                2
            } else {
                let _ = write!(out, "{text}");
                0
            };
        }
    };
    match run(&a) {
        Ok(Some(text)) => {
            let _ = out.write_all(text.as_bytes());
            0
        }
        Ok(None) => {
            let e = Args::command().error(clap::error::ErrorKind::MissingRequiredArgument, "RUN_DIR or --table");
            let _ = write!(err, "{}", e.render());
            2
        }
        Err(e) => {
            let _ = writeln!(err, "boot-timeline: {e}");
            1
        }
    }
}

/// The output, or None for neither RUN_DIR nor --table.
fn run(a: &Args) -> R<Option<String>> {
    if let Some(table) = &a.table {
        let mut results = Vec::new();
        for p in table {
            let data = std::fs::read(p).map_err(|e| py::os_error(&e, p))?;
            let text = String::from_utf8(data).map_err(|_| format!("{p}: not UTF-8"))?;
            results.push(py::json_loads(&text).map_err(|e| format!("{p}: {e}"))?);
        }
        return render::render_table(&results).map(Some);
    }
    let Some(run_dir) = a.run_dir.as_deref().filter(|d| !d.is_empty()) else {
        return Ok(None);
    };
    let mut frames = Vec::new();
    for spec in &a.frames {
        let (mut d, mut label) = (spec.clone(), py::basename(&py::normpath(spec)).to_string());
        if let Some((dir, l)) = spec.rsplit_once(':') {
            if !l.contains('/') {
                (d, label) = (dir.to_string(), l.to_string());
            }
        }
        frames.push((d, label, a.bridge.clone()));
    }
    let opts = Opts {
        ulog: a.ulog.clone(),
        timesync: a.timesync.clone(),
        frames,
        gpud_log: a.gpud_log.clone(),
        window: a.window.unwrap_or(120.0),
        top: 5,
    };
    let (res, other_boots) = timeline(run_dir, &opts)?;
    Ok(Some(if a.json {
        py::json_dump(&res) + "\n"
    } else if a.marks {
        marks(&res)? + "\n"
    } else {
        render::render_text(&res, &other_boots)?
    }))
}

/// The milestones `beringia perf ktsum --marks` takes, in this order, as NAME=SECONDS on the guest's clock (two
/// decimals); a milestone the boot did not reach is left out.
pub const MARKS: [(&str, &str); 5] = [
    ("launchd", "launchd"),
    ("windowserver", "WindowServer"),
    ("autologin", "login"),
    ("dock", "Dock"),
    ("desktop", "LoginComplete"),
];

/// `--marks`: the result's MARKS joined with commas (tools/perf/boot-record.sh passes them to ktsum).
pub fn marks(res: &V) -> R<String> {
    let events = py::item(res, "events")?;
    let mut parts = Vec::new();
    for (key, name) in MARKS {
        if let Some(e) = py::get(events, key)?.filter(|e| !e.is_null()) {
            if let Some(g) = py::get(e, "g")?.filter(|g| !g.is_null()) {
                parts.push(format!("{name}={}", py::f(py::num(g)?, 2)));
            }
        }
    }
    Ok(parts.join(","))
}

/// What `timeline` reads besides the run directory.
pub struct Opts {
    pub ulog: Option<String>,
    pub timesync: Option<String>,
    /// (directory, label, bridge TSV).
    pub frames: Vec<(String, String, Option<String>)>,
    pub gpud_log: Option<String>,
    pub window: f64,
    pub top: usize,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            ulog: None,
            timesync: None,
            frames: Vec::new(),
            gpud_log: None,
            window: 120.0,
            top: 5,
        }
    }
}

/// meta.txt's keys, each its first value; none when it cannot be read.
fn read_meta(run_dir: &str) -> Vec<(String, String)> {
    let mut meta: Vec<(String, String)> = Vec::new();
    for line in py::read_lines(&py::join(run_dir, "meta.txt")).unwrap_or_default() {
        if let Some((k, v)) = line.split_once('=') {
            if !meta.iter().any(|(m, _)| m == k) {
                meta.push((k.to_string(), v.to_string()));
            }
        }
    }
    meta
}

fn is_file(p: &str) -> bool {
    std::path::Path::new(p).is_file()
}

fn is_dir(p: &str) -> bool {
    std::path::Path::new(p).is_dir()
}

/// The crash reports: each one's process, file, bug type and g (from its first line's timestamp), by g.
fn crash_reports(dir: &str, clock: Option<&ulog::UClock>) -> R<Vec<V>> {
    let mut out: Vec<(Option<f64>, String, V)> = Vec::new();
    for p in ulog::glob(dir, ".ips") {
        let head = match std::fs::File::open(&p) {
            Ok(file) => {
                let mut first = None;
                let _ = py::each_line(BufReader::new(file), |l| {
                    first = Some(l.to_string());
                    Err(String::new())
                });
                py::json_loads(&first.unwrap_or_default()).unwrap_or(V::Dict(Vec::new()))
            }
            Err(_) => V::Dict(Vec::new()),
        };
        let file = py::basename(&p).to_string();
        let get = |k: &str| py::get(&head, k);
        let mut name = get("app_name")?.cloned().unwrap_or(V::Null);
        if !name.truthy() {
            name = get("name")?.cloned().unwrap_or(V::Null);
        }
        if !name.truthy() {
            name = V::str(file.split('-').next().unwrap_or(""));
        }
        let w = match get("timestamp")? {
            Some(V::Str(ts)) => py::ips_timestamp(ts),
            _ => None,
        };
        let g = match (clock, w) {
            (Some(c), Some(w)) => Some(py::round(ulog::to_g(c, w).0, 3)),
            _ => None,
        };
        let entry = V::Dict(vec![
            ("process".into(), name),
            ("file".into(), V::str(&file)),
            ("bug_type".into(), get("bug_type")?.cloned().unwrap_or(V::Null)),
            ("g".into(), V::opt(g)),
        ]);
        out.push((g, file, entry));
    }
    // (g is None, g or 0, file)
    out.sort_by(|a, b| {
        let key = |x: &(Option<f64>, String, V)| (x.0.is_none(), x.0.unwrap_or(0.0));
        let (ka, kb) = (key(a), key(b));
        ka.0.cmp(&kb.0)
            .then(ka.1.partial_cmp(&kb.1).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.1.cmp(&b.1))
    });
    Ok(out.into_iter().map(|x| x.2).collect())
}

/// `bisect.bisect_left` and `bisect_right` of a sorted list.
fn bisect(a: &[f64], x: f64, right: bool) -> usize {
    let (mut lo, mut hi) = (0, a.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        // x < a[mid] is false for a NaN on either side, as in Python
        let go_right = if right {
            x.partial_cmp(&a[mid]) != Some(std::cmp::Ordering::Less)
        } else {
            a[mid] < x
        };
        if go_right {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Everything this tool knows about one run, JSON-ready, and the repr of the unified log's other boots for the text.
pub fn timeline(run_dir: &str, o: &Opts) -> R<(V, String)> {
    let run_dir = py::abspath(run_dir);
    let meta = read_meta(&run_dir);
    let meta_of = |k: &str| meta.iter().find(|(m, _)| m == k).map(|(_, v)| v.clone());
    let run_id = meta_of("run_id")
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| py::basename(&run_dir).to_string());
    let meta_keys = [
        "ncpus",
        "golden",
        "boot_args",
        "beringia_rev",
        "commit",
        "gate",
        "note",
        "date",
        "xnu_rev",
        "linux_cpu",
    ];
    let mut res = V::Dict(vec![
        ("run".into(), V::str(&run_id)),
        ("dir".into(), V::str(&run_dir)),
        (
            "meta".into(),
            V::Dict(
                meta_keys
                    .iter()
                    .map(|k| (k.to_string(), meta_of(k).map_or(V::Null, V::Str)))
                    .collect(),
            ),
        ),
        (
            "phases".into(),
            V::List(
                PHASES
                    .iter()
                    .map(|(k, l)| V::List(vec![V::str(*k), V::str(*l)]))
                    .collect(),
            ),
        ),
        ("events".into(), V::Dict(Vec::new())),
        ("clock".into(), V::Dict(Vec::new())),
        ("frames".into(), V::List(Vec::new())),
        ("cpu".into(), V::Null),
        ("segments".into(), V::List(Vec::new())),
        ("log_window".into(), V::Null),
        ("crashes".into(), V::List(Vec::new())),
        ("sources".into(), V::Dict(Vec::new())),
    ]);
    let mut sources = V::Dict(Vec::new());
    let mut clock = V::Dict(Vec::new());

    let cpath = ["console.log", "console-run.log", "trace.txt"]
        .iter()
        .map(|n| py::join(&run_dir, n))
        .find(|p| is_file(p));
    let lines = match &cpath {
        Some(p) => console::read_console(&py::read_lines(p)?, &run_id),
        None => Vec::new(),
    };
    sources.set("console", cpath.clone().map_or(V::Null, V::Str));
    let cclock = console::console_clock(&lines);
    clock.set("console", cclock.to_v());
    let cev = if lines.is_empty() {
        V::Dict(
            console::rxs()
                .events
                .iter()
                .map(|(k, _, _)| (k.to_string(), missing("没有 console.log 或 trace.txt")))
                .collect(),
        )
    } else {
        console::console_events(&lines, &cclock)?
    };
    let cpu = if lines.is_empty() {
        Vec::new()
    } else {
        console::cpu_intervals(&lines, &cclock)?
    };
    let wall = if lines.is_empty() {
        Vec::new()
    } else {
        console::launchd_wall_events(&lines, &cclock)?
    };
    res.set(
        "cpu",
        if cpu.is_empty() {
            V::Null
        } else {
            V::List(cpu.iter().map(console::Cpu::to_v).collect())
        },
    );

    let upath = o.ulog.clone().filter(|u| !u.is_empty()).or_else(|| {
        ["unifiedlog.jsonl.gz", "unifiedlog.jsonl"]
            .iter()
            .map(|n| py::join(&py::join(&run_dir, "macos-logs"), n))
            .find(|p| is_file(p))
    });
    sources.set("ulog", upath.clone().map_or(V::Null, V::Str));
    let mut ul: Option<ulog::Ulog> = None;
    let mut uclock: Option<ulog::UClock> = None;
    let mut other_boots = String::new();
    if let Some(upath) = &upath {
        let file = std::fs::File::open(upath).map_err(|e| py::os_error(&e, upath))?;
        let empty = file.metadata().is_ok_and(|m| m.len() == 0);
        let u = if upath.ends_with(".gz") && empty {
            // gzip reads an empty file as no lines
            ulog::read_ulog(&b""[..])
        } else if upath.ends_with(".gz") {
            ulog::read_ulog(BufReader::new(flate2::read::MultiGzDecoder::new(BufReader::new(file))))
        } else {
            ulog::read_ulog(BufReader::new(file))
        }
        .map_err(|e| {
            if e.starts_with("OSError") {
                format!("{e}: {}", py::repr_str(upath))
            } else {
                e
            }
        })?;
        let tdir = o
            .timesync
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| py::join(&py::join(&py::join(&run_dir, "macos-logs"), "logarchive"), "timesync"));
        let recs = if is_dir(&tdir) {
            ulog::read_timesync(&tdir)?
        } else {
            Vec::new()
        };
        sources.set("timesync", if recs.is_empty() { V::Null } else { V::str(&tdir) });
        let pairs = ulog::launchd_pairs(&lines, &cclock, &u.u);
        let mut uc = ulog::ulog_clock(&u, &recs, &pairs)?;
        if uc.is_none() {
            // the last resort: launchd's first line in the log is its start in the console
            if let (Some(lw), Some(g)) = (u.u.first_of("/sbin/launchd"), g_of(cev.get("launchd"))) {
                uc = ulog::ulog_clock(&u, &[], &[(g, lw)])?;
                if let Some(c) = uc.as_mut() {
                    c.note += "; anchored on launchd's exec and its first log line (they differ by about 1 s)";
                }
            }
        }
        if let Some(c) = uc.as_mut() {
            let mut cc = V::Dict(vec![("n".into(), V::Int(pairs.len() as i128))]);
            if !pairs.is_empty() {
                // the console prints a line after it is logged, late when the console is backlogged, never early
                let r: Vec<f64> = pairs.iter().map(|(g, w)| ulog::to_g(c, *w).0 - g).collect();
                let min = r.iter().copied().fold(f64::INFINITY, f64::min);
                let max = r.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let late = -min;
                let early = max;
                cc.set("median", V::Float(py::round(py::median(&r), 4)));
                cc.set("agree", V::Int(r.iter().filter(|x| x.abs() <= 0.010).count() as i128));
                cc.set(
                    "console_late_max",
                    V::Float(py::round(if late > 0.0 { late } else { 0.0 }, 4)),
                );
                cc.set(
                    "console_early_max",
                    V::Float(py::round(if early > 0.0 { early } else { 0.0 }, 4)),
                );
            }
            c.crosscheck = Some(cc);
            let (Some(wmin), Some(wmax)) = (u.u.wmin, u.u.wmax) else {
                return Err("TypeError: unsupported operand type(s) for -: 'NoneType' and 'float'".into());
            };
            let mut others = Vec::new();
            for (k, n) in &u.other_boots {
                others.push((py::json_key(k), V::Int(*n as i128)));
            }
            other_boots = ulog::other_boots_repr(&u.other_boots);
            c.coverage = Some(V::Dict(vec![
                ("entries".into(), V::Int(u.u.n as i128)),
                ("first_g".into(), V::Float(py::round(ulog::to_g(c, wmin).0, 3))),
                ("last_g".into(), V::Float(py::round(ulog::to_g(c, wmax).0, 3))),
                ("other_boots".into(), V::Dict(others)),
                ("bad_lines".into(), V::Int(u.bad as i128)),
            ]));
        }
        uclock = uc;
        ul = Some(u);
    }
    clock.set("ulog", uclock.as_ref().map_or(V::Null, ulog::UClock::to_v));
    clock.set(
        "crosscheck",
        uclock
            .as_ref()
            .and_then(|c| c.crosscheck.clone())
            .unwrap_or(V::Dict(vec![("n".into(), V::Int(0))])),
    );

    let mut ev = cev.clone();
    let first_unlock = wall.iter().find(|(k, _)| *k == "first_unlock").map(|(_, e)| e.clone());
    ev.set(
        "first_unlock",
        first_unlock.unwrap_or_else(|| missing("console 里没有这行 launchd，或没有可配对的 boot task")),
    );
    for k in ["windowserver", "loginwindow"] {
        ev.set(
            &format!("{k}_console"),
            cev.get(k).cloned().unwrap_or_else(|| missing("")),
        );
    }
    match (&ul, &uclock) {
        (Some(u), Some(c)) => {
            let uev = ulog::ulog_events(&u.u, c)?;
            if let V::Dict(items) = &uev {
                for (k, v) in items {
                    if (k == "windowserver" || k == "loginwindow")
                        && g_of(Some(v)).is_none()
                        && g_of(cev.get(k)).is_some()
                    {
                        continue;
                    }
                    ev.set(k, v.clone());
                }
            }
            let launchd_ulog = uev.get("launchd_ulog").unwrap();
            if g_of(ev.get("launchd")).is_none() && g_of(Some(launchd_ulog)).is_some() {
                let mut e = launchd_ulog.clone();
                e.set("note", V::str("console 里没有 launchd 的 exec：取统一日志的第一行"));
                ev.set("launchd", e);
            }
        }
        _ => {
            let why = if ul.is_none() {
                "没有统一日志（macos-logs/unifiedlog.jsonl.gz）"
            } else {
                "统一日志没有可用的时钟锚点"
            };
            for k in ["autologin", "dock", "finder", "desktop"] {
                ev.set(k, missing(why));
            }
            for k in ["windowserver", "loginwindow"] {
                if g_of(ev.get(k)).is_none() {
                    ev.set(k, missing(&format!("{why}，console 里也没有")));
                }
            }
        }
    }

    let mut series = Vec::new();
    for (d, label, bridge) in &o.frames {
        let b = match bridge.as_deref().filter(|b| !b.is_empty()) {
            Some(b) => Some(frames::read_bridge(b)?),
            None => None,
        };
        series.push(frames::frame_series(d, label, b.as_deref())?);
    }
    let fnum = |s: &V, k: &str| s.get(k).and_then(V::num);
    let mut best: Option<&V> = None;
    for s in &series {
        if let Some(x) = fnum(s, "first_nonblack") {
            if best.is_none_or(|b| x < fnum(b, "first_nonblack").unwrap()) {
                best = Some(s);
            }
        }
    }
    let label_of = |s: &V| format!("frames:{}", s.get("label").and_then(V::as_str).unwrap_or(""));
    match best {
        Some(b) => {
            let (start, dur) = (fnum(b, "black_start").unwrap(), fnum(b, "black_s").unwrap());
            ev.set(
                "first_nonblack",
                event(
                    fnum(b, "first_nonblack").unwrap(),
                    &label_of(b),
                    &format!("after black from {} ({} s)", py::f(start, 2), py::f(dur, 1)),
                    None,
                    None,
                    "",
                ),
            );
            ev.set(
                "black_start",
                event(start, &label_of(b), "the longest black stretch", None, None, ""),
            );
        }
        None => {
            let why = if series.is_empty() {
                "没有截图序列（--frames）".to_string()
            } else {
                series
                    .iter()
                    .map(|s| {
                        format!(
                            "{}: {}",
                            s.get("label").and_then(V::as_str).unwrap_or(""),
                            s.get("note").and_then(V::as_str).unwrap_or("")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            ev.set("first_nonblack", missing(&why));
        }
    }
    let mut firsts: Option<&V> = None;
    for s in &series {
        if let Some(x) = fnum(s, "first") {
            if firsts.is_none_or(|b| x < fnum(b, "first").unwrap()) {
                firsts = Some(s);
            }
        }
    }
    if let Some(s) = firsts {
        ev.set(
            "frame_first",
            event(
                fnum(s, "first").unwrap(),
                &label_of(s),
                "the first frame",
                None,
                None,
                "",
            ),
        );
    }
    if let Some(gl) = o.gpud_log.as_deref().filter(|g| !g.is_empty()) {
        let e = match frames::gpud_first_present(gl)? {
            (Some(g), n) => event(g, "gpud", &format!("the first FRAME line of {n}"), None, None, ""),
            (None, _) => missing("gpud.log 里没有 FRAME 行"),
        };
        ev.set("first_present", e);
    }
    res.set("frames", V::List(series.clone()));

    // the largest gaps between consecutive milestones, and what ran in them
    let mut chain: Vec<(f64, String)> = Vec::new();
    if let V::Dict(items) = &ev {
        for (k, v) in items {
            if let Some(g) = g_of(Some(v)) {
                if !CHAIN_SKIP.contains(&k.as_str()) && !k.ends_with("_console") {
                    chain.push((g, k.clone()));
                }
            }
        }
    }
    chain.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut gtimes: Vec<(String, Vec<f64>)> = Vec::new();
    if let (Some(u), Some(c)) = (&ul, &uclock) {
        for (proc_, ws) in &u.u.times {
            let mut gs: Vec<f64> = ws.iter().map(|w| ulog::to_g(c, *w).0).collect();
            gs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            gtimes.push((proc_.clone(), gs));
        }
    }
    let writers = |a: f64, b: f64| {
        let mut c: Vec<(String, i64)> = gtimes
            .iter()
            .map(|(p, gs)| (p.clone(), bisect(gs, b, true) as i64 - bisect(gs, a, false) as i64))
            .filter(|x| x.1 > 0)
            .collect();
        c.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
        c
    };
    let as_list = |w: &[(String, i64)]| {
        V::List(
            w.iter()
                .map(|(p, n)| V::List(vec![V::str(p), V::Int(*n as i128)]))
                .collect(),
        )
    };
    let mut segs: Vec<(f64, V)> = Vec::new();
    for pair in chain.windows(2) {
        let ((a, ka), (b, kb)) = (&pair[0], &pair[1]);
        let (a, b) = (*a, *b);
        if b - a <= 0.0 {
            continue;
        }
        let (busy, cover) = console::busy_between(&cpu, a, b);
        let w = writers(a, b);
        let total: i64 = w.iter().map(|x| x.1).sum();
        let dur = py::round(b - a, 3);
        segs.push((
            dur,
            V::Dict(vec![
                ("from".into(), V::str(ka)),
                ("to".into(), V::str(kb)),
                ("a".into(), V::Float(py::round(a, 3))),
                ("b".into(), V::Float(py::round(b, 3))),
                ("dur".into(), V::Float(dur)),
                ("busy".into(), V::opt(busy)),
                ("busy_cover".into(), V::Float(cover)),
                (
                    "top".into(),
                    if gtimes.is_empty() {
                        V::Null
                    } else {
                        as_list(&w[..w.len().min(o.top)])
                    },
                ),
                (
                    "lines_per_s".into(),
                    if gtimes.is_empty() {
                        V::Null
                    } else {
                        V::Float(py::round(total as f64 / (b - a), 1))
                    },
                ),
            ]),
        ));
    }
    segs.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
    res.set("segments", V::List(segs.into_iter().map(|s| s.1).collect()));
    if !gtimes.is_empty() {
        let w = writers(0.0, o.window);
        res.set(
            "log_window",
            V::Dict(vec![
                ("seconds".into(), V::Float(o.window)),
                ("total".into(), V::Int(w.iter().map(|x| x.1 as i128).sum())),
                ("top".into(), as_list(&w[..w.len().min(15)])),
            ]),
        );
    }
    let crash_dir = py::join(&py::join(&run_dir, "macos-logs"), "DiagnosticReports");
    let crashes = if is_dir(&crash_dir) {
        crash_reports(&crash_dir, uclock.as_ref())?
    } else {
        Vec::new()
    };
    res.set("crashes", V::List(crashes));
    res.set("events", ev);
    res.set("clock", clock);
    res.set("sources", sources);
    Ok((res, other_boots))
}
