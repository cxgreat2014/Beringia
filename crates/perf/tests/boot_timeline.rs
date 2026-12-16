// SPDX-License-Identifier: GPL-2.0-only
//! `beringia perf boot-timeline`: a run's boot phases on one clock (the cases of tests/tools/test_boot_timeline.py,
//! and the branches they missed).
//!
//! The clock is g, the guest's mach_absolute_time in seconds (zero at XNU's rtclock_early_init). Every source is put
//! on it: the console (Linux printk time, through launchd's "[System Event] [mach ns]" lines), the unified log (the
//! guest's calendar, which timed steps back during the boot: its settimeofday lines and the timesync records give the
//! offsets), the screenshots (gpud's guest_ms directly, the viewer's epoch_ms through a bridge), a trace.txt without
//! host time (between anchors), the loader's per-CPU statistics. A phase that no source shows is missing (None, "缺"
//! in the text), never 0.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use beringia_perf::boot_timeline::py::{self, V};
use beringia_perf::boot_timeline::{console, frames, render, timeline, ulog, Opts};
use serde_json::json;

const RUN: &str = "20991231-000000";
/// The console's printk time at g 0 (from the System Event lines below).
const T0: f64 = 1000.015;
/// The guest's calendar minus g before timed's step.
const PRE: f64 = 1796650000.0;
/// timed's settimeofday, at g 17.0 ...
const STEP_G: f64 = 17.0;
/// ... moves the calendar back 2 s.
const ADJUST: f64 = -2.0;
const POST: f64 = PRE + ADJUST;

const CONSOLE: &str = "\
[  400.000000] beringia: run 20991230-000000 begins
[  400.100000] beringia: xnu: entering vstart at 0xffffff802059e0e0 (stack 0xffffff80201ad000, CR3 0x231c1000)
[  402.000000] beringia: xnu0: BSD root: disk0, major 1, minor 0
[  999.900000] beringia: run 20991231-000000 begins
[ 1000.000000] beringia: xnu: entering vstart at 0xffffff802059e0e0 (stack 0xffffff80201ad000, CR3 0x231c1000)
[ 1000.001000] beringia: xnu0: revision      0x1
[ 1002.515000] beringia: xnu0: BSD root: disk0, major 1, minor 0
[ 1002.615000] beringia: xnu1: load_init_program: attempting to load /sbin/launchd
[ 1003.515000] beringia: xnu0: com.apple.xpc.launchd|2026-12-07 12:00:00.000000 <Notice>: boot-args = -v debug=0x8\r
[ 1004.515000] beringia: xnu3: [System Event] [4500000000] [INFO] [Subsystem: launchd] [Event: fsck] Doing boot task\r
[ 1005.020000] beringia: xnu3: [System Event] [5000000000] [INFO] [Subsystem: launchd] [Event: mount-phase-1] Doing boot task\r
[ 1006.015000] beringia: xnu2: AGXDISC: 138 WindowServer open #1 type 2 (0x2) on the display's accelerator -> 0
[ 1007.015000] beringia: xnu1: \"AppleKeyStore\":pid:163,sel:31:7947: unexpected session uid: -1 requested by: loginwindow (163)
[ 1030.015000] beringia: xnu: cpu 0: 30.0 s, idle 20.0% (800/s), timer 2000/s (later 0/s), ipi 1000/s, irq 3000/s, yield 0/s, other 500/s
[ 1030.016000] beringia: xnu: forwarded 100 irqs (vec 251; cpu 1 was at kernel 0xffffff80205a7018)
[ 1030.017000] beringia: xnu: cpu 1: 30.0 s, idle 40.0% (900/s), timer 2000/s (later 0/s), ipi 1000/s, irq 3000/s, yield 0/s, other 500/s
[ 1060.015000] beringia: xnu: cpu 0: 30.0 s, idle 90.0% (100/s), timer 200/s (later 0/s), ipi 10/s, irq 30/s, yield 0/s, other 5/s
[ 1060.016000] beringia: xnu: cpu 1: 30.0 s, idle 100.0% (100/s), timer 200/s (later 0/s), ipi 10/s, irq 30/s, yield 0/s, other 5/s
";

const TRACE: &str = "\
beringia_host 1 loading, instance 0 (tsc 3494400000 Hz)
xnu: entering vstart at 0xffffff802059e0e0 (stack 0xffffff80201ad000, CR3 0x231c1000)
xnu0: BSD root: disk0, major 1, minor 0
xnu1: load_init_program: attempting to load /sbin/launchd
xnu3: com.apple.xpc.launchd|2026-12-01 18:40:50.000000 (fsck) <Notice>: Doing boot task
xnu3: [System Event] [4500000000] [INFO] [Subsystem: launchd] [Event: fsck] Doing boot task
xnu1: \"AppleKeyStore\":pid:163,sel:31:7947: unexpected session uid: -1 requested by: loginwindow (163)
xnu1: com.apple.xpc.launchd|2026-12-01 10:41:12.500000 <Notice>: Got first unlock unregistering for AKS events
xnu: cpu 0: 30.0 s, idle 20.0% (315/s), timer 2092/s (same 22/s), ipi 889/s, irq 1100/s, yield 0/s, other 474/s
xnu: cpu 1: 30.0 s, idle 40.0% (313/s), timer 2081/s (same 52/s), ipi 829/s, irq 1847/s, yield 0/s, other 285/s
xnu2: AGXDISC: 159 WindowServer open #1 type 2 (0x2) on the display's accelerator -> 0
xnu: cpu 0: 30.0 s, idle 90.0% (315/s), timer 2092/s (same 22/s), ipi 889/s, irq 1100/s, yield 0/s, other 474/s
xnu: cpu 1: 30.0 s, idle 100.0% (313/s), timer 2081/s (same 52/s), ipi 829/s, irq 1847/s, yield 0/s, other 285/s
";

const LW: &str = "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow";
const DOCK: &str = "/System/Library/CoreServices/Dock.app/Contents/MacOS/Dock";
const FINDER: &str = "/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder";
const WS: &str = "/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer";

// ---- helpers ------------------------------------------------------------------------------------------------------

/// A temporary directory, removed when dropped.
struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Tmp {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "boot-timeline-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }

    fn path(&self, rel: &str) -> String {
        self.0.join(rel).to_string_lossy().into_owned()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn days_to_civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

/// "YYYY-MM-DD?HH:MM:SS" of whole seconds since the epoch.
fn civil(sec: i64, sep: char) -> String {
    let (y, m, d) = days_to_civil(sec.div_euclid(86400));
    let s = sec.rem_euclid(86400);
    format!(
        "{y:04}-{m:02}-{d:02}{sep}{:02}:{:02}:{:02}",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

/// The decoder's timestamp string of calendar time w (seconds).
fn iso(w: f64) -> String {
    let sec = w.trunc() as i64;
    let ns = ((w - sec as f64) * 1e9).round() as i64;
    format!("{}.{ns:09}Z", civil(sec, 'T'))
}

/// What the decoder shows for an entry logged at g: the calendar before or after the step.
fn wall(g: f64) -> f64 {
    (if g < STEP_G { PRE } else { POST }) + g
}

fn entry(g: f64, process: &str, message: &str) -> serde_json::Value {
    json!({"timestamp": iso(wall(g)), "time": wall(g) * 1e9, "process": process, "pid": 1, "category": null,
           "subsystem": null, "message": message})
}

fn state(g: f64, s: &str) -> serde_json::Value {
    entry(
        g,
        LW,
        &format!("-[SessionStateMonitor setLoginState:] | ************* login state: {s}"),
    )
}

fn ulog_entries() -> Vec<serde_json::Value> {
    let mut e = vec![
        entry(3.4, "/sbin/launchd", "hello, launchd"),
        entry(3.5, "/sbin/launchd", "boot-args = -v debug=0x8"),
        entry(5.0, WS, "Server is starting up"),
        entry(5.5, LW, "main | Login Window Application Started"),
        state(5.5, "InitialStartup"),
        state(16.5, "WindowServerConnectionMade"), // logged before the step: its calendar time is ambiguous
        entry(
            17.002,
            "/usr/libexec/timed",
            "cmd,apply,src,settimeofday,rtc_s,17.000000000,rtc_unc_s,0.000000003,t_s,818356708.243787050,\
             unc_s,0.083475946,mach,17000000000,adjust,-2.000000000,success,1,after_m,17000000300",
        ),
        state(20.0, "StartedAuthCopy"),
        state(22.0, "ReturnFromAuthCopy"),
        state(22.5, "CreateAndSwitch"),
        state(22.6, "UAULaunched"),
        state(50.0, "UAUEnded"),
        entry(50.4, DOCK, "activating connection"),
        state(50.6, "FinderEtcLaunched"),
        entry(50.7, FINDER, "activating connection"),
        state(55.6, "ContinueAfterDesktopReady"),
        state(60.0, "LoginComplete"),
        entry(
            61.0,
            LW,
            "-[ApplicationManager desktopReadyRegistered:] | enter. DeskTopReady notification received \
             setting _desktopReadyIsRegistered to YES",
        ),
        json!({"timestamp": iso(wall(30.0)), "process": null, "pid": 0, "message": "no process"}),
    ];
    e.extend((0..30).map(|i| entry(23.0 + i as f64 * 0.9, "/usr/libexec/trustd", "evaluating")));
    e.extend((0..10).map(|i| entry(24.0 + i as f64, "/usr/libexec/lsd", "seeding")));
    e.reverse(); // the decoder's order is not time order
    e
}

fn jsonl(entries: &[serde_json::Value]) -> String {
    entries.iter().map(|e| format!("{e}\n")).collect()
}

/// A .timesync file: the boot record, then (kernel_time_ns, walltime_ns, flags) records.
fn timesync_file(records: &[(u64, i64, u32)]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&0xbbb0u16.to_le_bytes());
    b.extend_from_slice(&48u16.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&[0u8; 16]);
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&((PRE * 1e9) as i64).to_le_bytes());
    b.extend_from_slice(&480i32.to_le_bytes());
    b.extend_from_slice(&0i32.to_le_bytes());
    for &(kt, wt, fl) in records {
        b.extend_from_slice(&0x207354u32.to_le_bytes());
        b.extend_from_slice(&fl.to_le_bytes());
        b.extend_from_slice(&kt.to_le_bytes());
        b.extend_from_slice(&wt.to_le_bytes());
        b.extend_from_slice(&480i32.to_le_bytes());
        b.extend_from_slice(&0i32.to_le_bytes());
    }
    b
}

fn sync_records() -> Vec<(u64, i64, u32)> {
    vec![
        (6_000_000_000, ((PRE + 6.0) * 1e9) as i64, 0),
        (17_000_500_000, ((POST + 17.0005) * 1e9) as i64, 1),
        (300_000_000_000, ((POST + 300.0) * 1e9) as i64, 0),
    ]
}

/// A crash report's first line: its timestamp is the guest's calendar in its time zone (here UTC-8).
fn ips(g: f64, name: &str) -> String {
    let w = wall(g) - 8.0 * 3600.0;
    let sec = w.floor() as i64;
    let cs = ((w - sec as f64) * 1e6).round() as i64 / 10_000;
    let ts = format!("{}.{cs:02} -0800", civil(sec, ' '));
    format!(
        "{}\n{{}}\n",
        json!({"app_name": name, "timestamp": ts, "bug_type": "309", "name": name})
    )
}

fn grey(v: u8) -> Vec<u8> {
    [v, v, v, 255].repeat(64)
}

fn write_frames(dir: &str, clock: &str, frames: &[(u64, Vec<u8>)]) {
    std::fs::create_dir_all(dir).unwrap();
    let mut s = beringia_shots::Shots::open(Path::new(dir), clock).unwrap();
    for (i, (t, px)) in frames.iter().enumerate() {
        s.frame(*t, &format!("f{i:04}.png"), px, 8, 8, 32).unwrap();
    }
}

fn write(path: &str, data: impl AsRef<[u8]>) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn gz(path: &str, text: &str) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(path).unwrap(), flate2::Compression::default());
    e.write_all(text.as_bytes()).unwrap();
    e.finish().unwrap();
}

/// A temporary run directory.
struct Run {
    _tmp: Tmp,
    dir: String,
}

struct RunOpts {
    console: Option<String>,
    trace: Option<String>,
    ulog: bool,
    timesync: bool,
    crash: bool,
}

impl Default for RunOpts {
    fn default() -> Self {
        RunOpts {
            console: Some(CONSOLE.into()),
            trace: None,
            ulog: true,
            timesync: false,
            crash: false,
        }
    }
}

impl Run {
    fn new(o: RunOpts) -> Run {
        let tmp = Tmp::new();
        let dir = tmp.path(RUN);
        write(
            &format!("{dir}/meta.txt"),
            format!("run_id={RUN}\nncpus=2\ngolden=/x/system.container.img\nboot_args=-v debug=0x8\n"),
        );
        if let Some(c) = &o.console {
            write(&format!("{dir}/console.log"), c);
        }
        if let Some(t) = &o.trace {
            write(&format!("{dir}/trace.txt"), t);
        }
        if o.ulog {
            gz(
                &format!("{dir}/macos-logs/unifiedlog.jsonl.gz"),
                &(jsonl(&ulog_entries()) + "not json\n"),
            );
        }
        if o.timesync {
            write(
                &format!("{dir}/macos-logs/logarchive/timesync/0000000000000002.timesync"),
                timesync_file(&sync_records()),
            );
        }
        if o.crash {
            write(
                &format!("{dir}/macos-logs/DiagnosticReports/WindowServer-2026-12-07-120000.ips"),
                ips(40.0, "WindowServer"),
            );
        }
        Run { _tmp: tmp, dir }
    }
}

fn lines(text: &str) -> Vec<String> {
    text.lines().map(|l| l.trim_end_matches('\r').to_string()).collect()
}

fn g(ev: &V, key: &str, field: &str) -> Option<f64> {
    ev.get(key)
        .unwrap_or_else(|| panic!("no {key}"))
        .get(field)
        .and_then(V::num)
}

fn close(a: f64, b: f64, places: i32) {
    assert!(
        (a - b).abs() < 0.5 * 10f64.powi(-places),
        "{a} != {b} to {places} places"
    );
}

/// `beringia perf boot-timeline ARGS`: (exit status, stdout, stderr).
fn cli(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = beringia_perf::main("boot-timeline", &args, &mut out, &mut err);
    (rc, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

fn read_ulog(entries: &[serde_json::Value]) -> ulog::Ulog {
    ulog::read_ulog(jsonl(entries).as_bytes()).unwrap()
}

// ---- the console --------------------------------------------------------------------------------------------------

#[test]
fn console_g_from_system_event_lines_within_the_run() {
    let l = console::read_console(&lines(CONSOLE), RUN);
    let clock = console::console_clock(&l);
    assert_eq!(clock.method, "system-event");
    close(clock.t0.unwrap(), T0, 6);
    let ev = console::console_events(&l, &clock).unwrap();
    close(g(&ev, "kernel", "g").unwrap(), -0.015, 6);
    close(g(&ev, "bsd_root", "g").unwrap(), 2.5, 6); // not the earlier run's BSD root
    close(g(&ev, "launchd", "g").unwrap(), 2.6, 6);
    close(g(&ev, "windowserver", "g").unwrap(), 6.0, 6);
    close(g(&ev, "loginwindow", "g").unwrap(), 7.0, 6);
}

#[test]
fn without_system_event_lines_vstart_is_zero() {
    let text: Vec<String> = lines(CONSOLE)
        .into_iter()
        .filter(|l| !l.contains("System Event"))
        .collect();
    let l = console::read_console(&text, RUN);
    let clock = console::console_clock(&l);
    assert_eq!(clock.method, "vstart");
    close(clock.t0.unwrap(), 1000.0, 6);
}

#[test]
fn without_system_event_or_vstart_lines_the_console_has_no_clock() {
    let text: Vec<String> = lines(CONSOLE)
        .into_iter()
        .filter(|l| !l.contains("System Event") && !l.contains("vstart"))
        .collect();
    let l = console::read_console(&text, RUN);
    let clock = console::console_clock(&l);
    assert_eq!(clock.method, "none");
    let ev = console::console_events(&l, &clock).unwrap();
    // no anchor at all: only the lower bound 0
    assert_eq!(g(&ev, "bsd_root", "g"), Some(0.0));
    assert_eq!(
        ev.get("bsd_root").unwrap().get("source").unwrap().as_str(),
        Some("none")
    );
    assert_eq!(
        ev.get("kernel").unwrap().get("missing").unwrap().as_str(),
        Some("console 里没有“xnu: entering vstart”")
    );
}

#[test]
fn loader_statistics_per_interval() {
    let l = console::read_console(&lines(CONSOLE), RUN);
    let cpu = console::cpu_intervals(&l, &console::console_clock(&l)).unwrap();
    assert_eq!(cpu.len(), 2);
    close(cpu[0].g0, 0.0, 3);
    close(cpu[0].g1, 30.0, 3);
    close(cpu[0].busy, 70.0, 7);
    assert_eq!(cpu[0].per_cpu, vec![80.0, 60.0]);
    // world switches a second, the mean of CPU 0 (7300) and 1 (7400): a whole mean stays an int, as Python's
    assert_eq!(cpu[0].switches, V::Int(7350));
    close(cpu[1].busy, 5.0, 7);
}

#[test]
fn a_fractional_mean_of_world_switches_is_a_float_rounded_to_a_tenth() {
    let text = "xnu: cpu 0: 30.0 s, idle 33.3% (1/s), timer 2/s (later 0/s), ipi 0/s, irq 0/s, yield 0/s, other 0/s\n\
                xnu: cpu 1: 30.0 s, idle 12.345% (2/s), timer 2/s (same 1/s), ipi 0/s, irq 0/s, yield 0/s, other 0/s\n\
                xnu: cpu 2: 30.0 s, idle 7.5% (2/s), timer 2/s (same 1/s), ipi 0/s, irq 0/s, yield 0/s, other 0/s\n";
    let l = console::read_console(&lines(text), RUN);
    let cpu = console::cpu_intervals(&l, &console::console_clock(&l)).unwrap();
    assert_eq!(cpu[0].switches, V::Float(3.7));
    assert_eq!(cpu[0].per_cpu, vec![66.7, 87.66, 92.5]); // round(100 - 12.345, 2) is 87.66: 87.655 is below the half
    assert_eq!(cpu[0].busy, 82.29);
}

#[test]
fn a_malformed_statistics_line_stops_the_tool() {
    let text = "xnu: cpu 0: 30.0 s, idle 1.2.3% (1/s), timer 2/s (later 0/s), ipi 0/s, irq 0/s, yield 0/s, other 0/s\n";
    let l = console::read_console(&lines(text), RUN);
    let e = console::cpu_intervals(&l, &console::console_clock(&l)).unwrap_err();
    assert_eq!(e, "ValueError: could not convert string to float: '1.2.3'");
}

#[test]
fn trace_without_host_time_brackets_events_between_anchors() {
    let l = console::read_console(&lines(TRACE), RUN);
    let clock = console::console_clock(&l);
    assert_eq!(clock.method, "trace");
    let ev = console::console_events(&l, &clock).unwrap();
    assert_eq!(
        (g(&ev, "bsd_root", "lo"), g(&ev, "bsd_root", "hi")),
        (Some(0.0), Some(4.5))
    );
    assert_eq!(
        (g(&ev, "loginwindow", "lo"), g(&ev, "loginwindow", "hi")),
        (Some(4.5), Some(30.0))
    );
    assert_eq!(
        (g(&ev, "windowserver", "lo"), g(&ev, "windowserver", "hi")),
        (Some(30.0), Some(60.0))
    );
    let cpu = console::cpu_intervals(&l, &clock).unwrap();
    let got: Vec<(f64, f64, f64)> = cpu.iter().map(|c| (c.g0, c.g1, c.busy)).collect();
    assert_eq!(got, vec![(0.0, 30.0, 70.0), (30.0, 60.0, 5.0)]);
}

#[test]
fn a_trace_line_after_the_last_anchor_has_only_a_lower_bound() {
    let text: String = TRACE
        .lines()
        .filter(|l| !l.contains("BSD root"))
        .map(|l| format!("{l}\n"))
        .collect::<String>()
        + "xnu0: BSD root: disk0\n";
    let l = console::read_console(&lines(&text), RUN);
    let ev = console::console_events(&l, &console::console_clock(&l)).unwrap();
    let e = ev.get("bsd_root").unwrap();
    assert_eq!(
        (g(&ev, "bsd_root", "g"), g(&ev, "bsd_root", "hi")),
        (Some(60.0), Some(60.0))
    );
    assert_eq!(e.get("note").unwrap().as_str(), Some("在最后一个锚点之后，只有下界"));
    assert_eq!(e.get("source").unwrap().as_str(), Some("trace"));
}

#[test]
fn launchd_calendar_lines_on_g_through_its_boot_task_events() {
    // launchd logs a boot task twice, with its calendar ("(fsck) <Notice>: Doing boot task", here in UTC before
    // tzinit) and with mach time ("[System Event] [ns] ... [Event: fsck] Doing boot task"): the pair is the offset;
    // a later line is in local time (UTC-8) and lands in its bracket
    let l = console::read_console(&lines(TRACE), RUN);
    let ev = console::launchd_wall_events(&l, &console::console_clock(&l)).unwrap();
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].0, "first_unlock");
    close(ev[0].1.get("g").unwrap().num().unwrap(), 27.0, 3);
    assert!(ev[0].1.get("note").unwrap().as_str().unwrap().contains("timed"));
}

#[test]
fn a_launchd_line_with_an_impossible_date_stops_the_tool() {
    let text = "xnu0: com.apple.xpc.launchd|2026-02-30 12:00:00 <Notice>: x\n";
    let l = console::read_console(&lines(text), RUN);
    let e = console::launchd_wall_events(&l, &console::console_clock(&l)).unwrap_err();
    assert_eq!(e, "ValueError: day is out of range for month");
}

#[test]
fn the_run_s_own_lines_end_at_the_next_run() {
    let text = format!("{CONSOLE}[ 2000.0] beringia: run 20991231-000001 begins\n[ 2000.1] beringia: xnu: late\n");
    let l = console::read_console(&lines(&text), RUN);
    assert!(l.iter().all(|x| x.msg != "xnu: late"));
    assert_eq!(
        l[0].msg,
        "xnu: entering vstart at 0xffffff802059e0e0 (stack 0xffffff80201ad000, CR3 0x231c1000)"
    );
    // the run begun twice (a restart that kept its id): the lines after the second begins line
    let again = format!("{CONSOLE}[ 2000.0] beringia: run {RUN} begins\n[ 2000.1] beringia: xnu: again\n");
    let l = console::read_console(&lines(&again), RUN);
    assert_eq!(l.iter().map(|x| x.msg.as_str()).collect::<Vec<_>>(), vec!["xnu: again"]);
    assert_eq!(l[0].t, Some(2000.1));
    // a file that does not name the run: every line, the begins lines included
    let other = console::read_console(&lines(CONSOLE), "20991231-999999");
    assert_eq!(other.len(), lines(CONSOLE).len());
}

// ---- the unified log ----------------------------------------------------------------------------------------------

#[test]
fn timed_step_puts_entries_on_g_across_the_step() {
    let u = read_ulog(&ulog_entries());
    let clock = ulog::ulog_clock(&u, &[], &[]).unwrap().unwrap();
    assert_eq!(clock.method, "timed");
    let ev = ulog::ulog_events(&u.u, &clock).unwrap();
    close(g(&ev, "launchd_ulog", "g").unwrap(), 3.4, 2);
    close(g(&ev, "windowserver", "g").unwrap(), 5.0, 2);
    close(g(&ev, "loginwindow", "g").unwrap(), 5.5, 2);
    close(g(&ev, "autologin", "g").unwrap(), 22.5, 2);
    close(g(&ev, "dock", "g").unwrap(), 50.4, 2);
    close(g(&ev, "finder", "g").unwrap(), 50.7, 2);
    close(g(&ev, "desktop", "g").unwrap(), 60.0, 2);
    close(g(&ev, "desktop_ready_registered", "g").unwrap(), 61.0, 2);
    // logged 0.5 s before the step: its calendar time also fits 1.5 s after it
    close(g(&ev, "state:WindowServerConnectionMade", "lo").unwrap(), 16.5, 2);
    close(g(&ev, "state:WindowServerConnectionMade", "hi").unwrap(), 18.5, 2);
    assert!(ev
        .get("state:WindowServerConnectionMade")
        .unwrap()
        .get("note")
        .unwrap()
        .as_str()
        .unwrap()
        .contains("16.50"));
}

#[test]
fn timesync_records_give_the_same_clock() {
    let u = read_ulog(&ulog_entries());
    let rec = ulog::parse_timesync(&timesync_file(&sync_records()));
    assert_eq!(rec.len(), 3);
    let clock = ulog::ulog_clock(&u, &rec, &[]).unwrap().unwrap();
    assert_eq!(clock.method, "timesync");
    let ev = ulog::ulog_events(&u.u, &clock).unwrap();
    close(g(&ev, "dock", "g").unwrap(), 50.4, 3);
    close(g(&ev, "windowserver", "g").unwrap(), 5.0, 3);
    assert!(g(&ev, "state:WindowServerConnectionMade", "hi").is_some());
}

#[test]
fn without_timed_or_timesync_one_anchor() {
    let entries: Vec<_> = ulog_entries()
        .into_iter()
        .filter(|e| !e["process"].to_string().contains("timed"))
        .collect();
    let u = read_ulog(&entries);
    // a console line is printed after it is logged, never before: the least-delayed pair is the offset
    let clock = ulog::ulog_clock(&u, &[], &[(3.5, wall(3.5)), (10.0, wall(5.0))])
        .unwrap()
        .unwrap();
    assert_eq!(clock.method, "anchor");
    let ev = ulog::ulog_events(&u.u, &clock).unwrap();
    close(g(&ev, "windowserver", "g").unwrap(), 5.0, 3);
    // the step is not known: an entry after it reads 2 s early, and the result says the clock is uncorrected
    close(g(&ev, "dock", "g").unwrap(), 48.4, 3);
    assert!(clock.note.contains("step"));
    assert!(ulog::ulog_clock(&u, &[], &[]).unwrap().is_none());
}

#[test]
fn a_calendar_time_in_a_forward_step_s_gap_takes_the_nearest_reading() {
    let clock = ulog::UClock {
        method: "timed",
        segments: vec![(None, PRE), (Some(17.0), PRE + 3.0)],
        steps: Vec::new(),
        note: String::new(),
        crosscheck: None,
        coverage: None,
    };
    assert_eq!(ulog::to_g(&clock, PRE + 18.0), (15.0, 15.0, 15.0));
    assert_eq!(ulog::to_g(&clock, PRE + 3.0 + 20.0), (20.0, 20.0, 20.0));
}

#[test]
fn the_run_s_boot_is_the_one_with_the_latest_line() {
    let mut entries = ulog_entries();
    for e in entries.iter_mut() {
        e["boot_uuid"] = json!("AAAA");
    }
    let mut early = entry(1.0, "/sbin/launchd", "x");
    early["boot_uuid"] = json!("BBBB");
    entries.push(early.clone());
    entries.push(early);
    let mut none = entry(2.0, "/sbin/launchd", "x");
    none["boot_uuid"] = json!(null);
    entries.push(none);
    let mut text = jsonl(&entries);
    text += "[1, 2]\n{\"timestamp\": 5}\n{\"timestamp\": \"2026-13-01T00:00:00Z\"}\n\n";
    let u = ulog::read_ulog(text.as_bytes()).unwrap();
    assert_eq!(u.boot, Some(V::str("AAAA")));
    assert_eq!(u.other_boots, vec![(V::str("BBBB"), 2), (V::Null, 1)]);
    assert_eq!(u.bad, 4);
    assert_eq!(u.noproc, 1);
    assert_eq!(ulog::other_boots_repr(&u.other_boots), "{'BBBB': 2, None: 1}");
}

#[test]
fn a_process_that_is_not_a_string_stops_the_tool() {
    let mut e = entry(1.0, "/x", "y");
    e["process"] = json!(5);
    let err = ulog::read_ulog(jsonl(&[e]).as_bytes()).err().unwrap();
    assert_eq!(err, "AttributeError: 'int' object has no attribute 'rsplit'");
    let mut e = entry(1.0, "/x", "y");
    e["boot_uuid"] = json!([1]);
    assert_eq!(
        ulog::read_ulog(jsonl(&[e]).as_bytes()).err().unwrap(),
        "TypeError: unhashable type: 'list'"
    );
}

// ---- the frames ---------------------------------------------------------------------------------------------------

#[test]
fn first_nonblack_after_the_black_screen() {
    let tmp = Tmp::new();
    let d = tmp.path("gpud");
    let black = grey(0);
    let mut cursor = grey(0);
    cursor[36..40].copy_from_slice(&[255; 4]); // a cursor on black is still black
    write_frames(
        &d,
        "guest_ms",
        &[
            (1000, black.clone()),
            (2000, black.clone()),
            (3000, grey(190)),
            (27000, black.clone()),
            (30000, black.clone()),
            (40000, cursor),
            (55000, grey(46)),
            (96000, grey(120)),
        ],
    );
    let f = frames::frame_series(&d, "gpud", None).unwrap();
    assert_eq!(f.get("first"), Some(&V::Float(1.0)));
    assert_eq!(f.get("black_start"), Some(&V::Float(27.0)));
    assert_eq!(f.get("first_nonblack"), Some(&V::Float(55.0)));
    assert_eq!(f.get("black_s"), Some(&V::Float(28.0)));
}

#[test]
fn epoch_frames_through_a_bridge_and_none_without() {
    let tmp = Tmp::new();
    let d = tmp.path("viewer");
    let base = (PRE * 1000.0) as u64;
    write_frames(
        &d,
        "epoch_ms",
        &[
            (base + 3000, grey(190)),
            (base + 27000, grey(0)),
            (base + 55500, grey(46)),
        ],
    );
    let bridge = tmp.path("bridge.tsv");
    write(
        &bridge,
        format!(
            "host_realtime_ms\tguest_ms\thost_minus_guest_ms\tkind\n{}\t10000\t{base}\tframe\n{}\t60000\t{base}\tframe\n",
            base + 10000,
            base + 60000
        ),
    );
    let b = frames::read_bridge(&bridge).unwrap();
    let f = frames::frame_series(&d, "viewer", Some(&b)).unwrap();
    close(f.get("first_nonblack").unwrap().num().unwrap(), 55.5, 7);
    let f = frames::frame_series(&d, "viewer", None).unwrap();
    assert!(f.get("first_nonblack").unwrap().is_null());
    assert!(f.get("note").unwrap().as_str().unwrap().contains("bridge"));
}

#[test]
fn a_series_that_ends_black_or_has_no_black_frame_says_so() {
    let tmp = Tmp::new();
    let (a, b, c) = (tmp.path("a"), tmp.path("b"), tmp.path("c"));
    write_frames(&a, "guest_ms", &[(1000, grey(100)), (2000, grey(0)), (3000, grey(0))]);
    write_frames(&b, "guest_ms", &[(1000, grey(100)), (2000, grey(200))]);
    std::fs::create_dir_all(&c).unwrap();
    let fa = frames::frame_series(&a, "a", None).unwrap();
    assert_eq!(fa.get("note").unwrap().as_str(), Some("the series ends black"));
    assert_eq!(fa.get("black_s"), Some(&V::Float(1.0)));
    assert!(fa.get("first_nonblack").unwrap().is_null());
    assert_eq!(
        frames::frame_series(&b, "b", None)
            .unwrap()
            .get("note")
            .unwrap()
            .as_str(),
        Some("no black frame")
    );
    let fc = frames::frame_series(&c, "c", None).unwrap();
    assert_eq!(fc.get("note").unwrap().as_str(), Some("no frames"));
    assert!(fc.get("clock").unwrap().is_null());
}

/// A BMP as the producers wrote them before the PNGs: one colour, 32 bpp bottom-up or 24 bpp top-down.
fn bmp(path: &str, w: u32, h: u32, bgra: [u8; 4], bpp: u16, topdown: bool) {
    let stride = (w * bpp as u32 / 8).div_ceil(4) * 4;
    let mut row: Vec<u8> = (0..w).flat_map(|_| bgra[..bpp as usize / 8].to_vec()).collect();
    row.resize(stride as usize, 0);
    let data = row.repeat(h as usize);
    let mut f = Vec::new();
    f.extend_from_slice(b"BM");
    f.extend_from_slice(&(54 + data.len() as u32).to_le_bytes());
    f.extend_from_slice(&[0; 4]);
    f.extend_from_slice(&54u32.to_le_bytes());
    f.extend_from_slice(&40u32.to_le_bytes());
    f.extend_from_slice(&(w as i32).to_le_bytes());
    f.extend_from_slice(&(if topdown { -(h as i32) } else { h as i32 }).to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&bpp.to_le_bytes());
    f.extend_from_slice(&[0; 24]);
    f.extend_from_slice(&data);
    write(path, f);
}

#[test]
fn bmps_of_older_directories_and_a_migration_half_done() {
    let tmp = Tmp::new();
    let d = tmp.path("present");
    bmp(
        &format!("{d}/present-g1000-sid1-seed0-4x3.bmp"),
        4,
        3,
        [0, 0, 0, 255],
        32,
        false,
    );
    bmp(
        &format!("{d}/present-g20000-sid1-seed0-4x3.bmp"),
        4,
        3,
        [0, 0, 0, 255],
        32,
        false,
    );
    bmp(
        &format!("{d}/present-g25000-sid1-seed0-4x3.bmp"),
        4,
        3,
        [200, 0, 0, 255],
        24,
        true,
    );
    write(&format!("{d}/present-g26000-x.BMP"), "not a frame");
    let f = frames::frame_series(&d, "p", None).unwrap();
    assert_eq!(f.get("clock").unwrap().as_str(), Some("guest_ms"));
    assert_eq!(f.get("n"), Some(&V::Int(3)));
    assert_eq!(
        (f.get("black_start"), f.get("first_nonblack")),
        (Some(&V::Float(1.0)), Some(&V::Float(25.0)))
    );
    // frames.tsv lists 1000: the BMP of that time is left out; 12000 is not listed and counts
    let m = tmp.path("mixed");
    write_frames(&m, "guest_ms", &[(1000, grey(200)), (30000, grey(90))]);
    bmp(&format!("{m}/present-g1000-a.bmp"), 4, 3, [0, 0, 0, 255], 32, false);
    bmp(&format!("{m}/present-g12000-a.bmp"), 4, 3, [0, 0, 0, 255], 32, false);
    let f = frames::frame_series(&m, "m", None).unwrap();
    assert_eq!(f.get("n"), Some(&V::Int(3)));
    assert_eq!(
        (f.get("black_start"), f.get("first_nonblack")),
        (Some(&V::Float(12.0)), Some(&V::Float(30.0)))
    );
    // BMPs of two clocks
    let two = tmp.path("two");
    bmp(&format!("{two}/present-g1000-a.bmp"), 4, 3, [0, 0, 0, 255], 32, false);
    bmp(&format!("{two}/cap-1000.bmp"), 4, 3, [0, 0, 0, 255], 32, false);
    let e = frames::frame_series(&two, "t", None).unwrap_err();
    assert!(
        e.ends_with("BMPs ['epoch_ms', 'guest_ms'] on another clock than each other's"),
        "{e}"
    );
}

#[test]
fn a_frame_that_cannot_be_read_is_left_out() {
    let tmp = Tmp::new();
    let d = tmp.path("f");
    write_frames(&d, "guest_ms", &[(1000, grey(0)), (2000, grey(50))]);
    std::fs::remove_file(format!("{d}/f0001.png")).unwrap();
    let f = frames::frame_series(&d, "f", None).unwrap();
    assert_eq!(f.get("n"), Some(&V::Int(2)));
    assert_eq!(f.get("note").unwrap().as_str(), Some("the series ends black"));
    std::fs::remove_file(format!("{d}/f0000.png")).unwrap();
    let f = frames::frame_series(&d, "f", None).unwrap();
    assert_eq!(f.get("note").unwrap().as_str(), Some("no readable frames"));
}

// ---- the whole run ------------------------------------------------------------------------------------------------

#[test]
fn phases_on_one_clock() {
    let r = Run::new(RunOpts {
        timesync: true,
        crash: true,
        ..Default::default()
    });
    let tmp = Tmp::new();
    let d = tmp.path("gpud");
    write_frames(
        &d,
        "guest_ms",
        &[(22000, grey(190)), (27000, grey(0)), (54900, grey(46))],
    );
    let opts = Opts {
        frames: vec![(d, "gpud".into(), None)],
        window: 60.0,
        ..Default::default()
    };
    let (res, _) = timeline(&r.dir, &opts).unwrap();
    let ev = res.get("events").unwrap();
    close(g(ev, "kernel", "g").unwrap(), -0.015, 3);
    close(g(ev, "launchd", "g").unwrap(), 2.6, 3); // the console's exec of launchd
    close(g(ev, "windowserver", "g").unwrap(), 5.0, 3); // the unified log, before the console
    close(g(ev, "dock", "g").unwrap(), 50.4, 3);
    close(g(ev, "first_nonblack", "g").unwrap(), 54.9, 3);
    close(g(ev, "desktop", "g").unwrap(), 60.0, 3);
    // the same launchd line in the console and in the unified log lands on the same g
    let cc = res.get("clock").unwrap().get("crosscheck").unwrap();
    assert_eq!(cc.get("n"), Some(&V::Int(1)));
    assert!(cc.get("median").unwrap().num().unwrap().abs() < 0.005);
    assert_eq!(res.get("meta").unwrap().get("ncpus"), Some(&V::str("2")));
    let crashes = match res.get("crashes").unwrap() {
        V::List(l) => l.clone(),
        _ => panic!(),
    };
    assert_eq!(crashes.len(), 1);
    assert_eq!(crashes[0].get("process"), Some(&V::str("WindowServer")));
    close(crashes[0].get("g").unwrap().num().unwrap(), 40.0, 2);
    match res.get("log_window").unwrap().get("top").unwrap() {
        V::List(l) => assert_eq!(l[0], V::List(vec![V::str("trustd"), V::Int(30)])),
        _ => panic!(),
    }
    let seg = match res.get("segments").unwrap() {
        V::List(l) => l[0].clone(),
        _ => panic!(),
    };
    assert_eq!(
        (seg.get("from").unwrap().as_str(), seg.get("to").unwrap().as_str()),
        (Some("state:UAULaunched"), Some("state:UAUEnded"))
    );
    close(seg.get("dur").unwrap().num().unwrap(), 27.4, 3);
    close(
        seg.get("busy").unwrap().num().unwrap(),
        (7.4 * 70.0 + 20.0 * 5.0) / 27.4,
        3,
    );
    match seg.get("top").unwrap() {
        V::List(l) => assert_eq!(l[0], V::List(vec![V::str("trustd"), V::Int(30)])),
        _ => panic!(),
    }
}

#[test]
fn missing_phases_are_missing_not_zero() {
    let r = Run::new(RunOpts {
        ulog: false,
        ..Default::default()
    });
    let (res, other) = timeline(&r.dir, &Opts::default()).unwrap();
    let ev = res.get("events").unwrap();
    for k in ["autologin", "dock", "finder", "first_nonblack", "desktop"] {
        assert!(g(ev, k, "g").is_none(), "{k}");
        assert!(ev.get(k).unwrap().get("missing").unwrap().truthy(), "{k}");
    }
    let text = render::render_text(&res, &other).unwrap();
    for label in ["Dock", "Finder", "桌面可用", "首个非黑帧", "自动登录完成"] {
        let row = text
            .lines()
            .find(|l| l.trim_start().starts_with(label))
            .unwrap_or_else(|| panic!("{label}"));
        assert!(row.contains("缺"), "{row}");
        assert!(!row.split("缺").next().unwrap().contains("0.0"), "{row}");
    }
}

#[test]
fn no_cpu_statistics_is_missing() {
    let text: String = CONSOLE
        .lines()
        .filter(|l| !l.contains("xnu: cpu"))
        .map(|l| format!("{l}\n"))
        .collect();
    let r = Run::new(RunOpts {
        console: Some(text),
        ulog: false,
        ..Default::default()
    });
    let (res, other) = timeline(&r.dir, &Opts::default()).unwrap();
    assert!(res.get("cpu").unwrap().is_null());
    assert!(render::render_text(&res, &other).unwrap().contains("缺"));
}

#[test]
fn table_and_command_line() {
    let r = Run::new(RunOpts {
        timesync: true,
        ..Default::default()
    });
    let r2 = Run::new(RunOpts {
        ulog: false,
        ..Default::default()
    });
    let (rc, out, err) = cli(&[&r.dir, "--json"]);
    assert_eq!(rc, 0, "{err}");
    let a = py::json_loads(&out).unwrap();
    close(g(a.get("events").unwrap(), "dock", "g").unwrap(), 50.4, 3);
    let (rc, out, err) = cli(&[&r2.dir]);
    assert_eq!(rc, 0, "{err}");
    assert!(out.contains("缺"));
    let (_, b, _) = cli(&[&r2.dir, "--json"]);
    let tmp = Tmp::new();
    let (pa, pb) = (tmp.path("a.json"), tmp.path("b.json"));
    write(&pa, out_of(&a));
    write(&pb, &b);
    let (rc, out, err) = cli(&["--table", &pa, &pb]);
    assert_eq!(rc, 0, "{err}");
    let dock = out.lines().find(|l| l.starts_with("| Dock")).unwrap();
    assert!(dock.contains("50.4"));
    assert!(dock.contains("缺"));
    // argparse keeps the last --table's files
    let (_, last, _) = cli(&["--table", &pa, "--table", &pb]);
    assert_eq!(last.lines().next().unwrap(), format!("| 阶段 | {RUN} |"));
    assert!(!last.contains("50.4"));
}

fn out_of(v: &V) -> String {
    py::json_dump(v)
}

#[test]
fn the_json_keeps_python_s_layout() {
    let r = Run::new(RunOpts {
        ulog: false,
        ..Default::default()
    });
    let (rc, out, _) = cli(&[&r.dir, "--json"]);
    assert_eq!(rc, 0);
    assert!(out.starts_with(&format!("{{\n \"run\": \"{RUN}\",\n \"dir\": ")));
    assert!(out.contains("\n \"phases\": [\n  [\n   \"kernel\",\n   \"内核启动\"\n  ],"));
    assert!(out.contains("\"switches\": 7350\n"));
    assert!(out.contains("\"busy\": 70.0,"));
    assert!(out.contains("\"log_window\": null,"));
    assert!(out.ends_with("\",\n  \"ulog\": null\n }\n}\n"));
}

#[test]
fn a_trace_alone_has_launchd_s_first_unlock_and_brackets_in_the_table() {
    let r = Run::new(RunOpts {
        console: None,
        trace: Some(TRACE.into()),
        ulog: false,
        ..Default::default()
    });
    let (rc, out, _) = cli(&[&r.dir]);
    assert_eq!(rc, 0);
    assert!(out.contains("  console：只有 trace.txt，没有主机时间"));
    assert!(out.contains("launchd: Got first unlock（日历时间）：27.00"));
    let (_, json, _) = cli(&[&r.dir, "--json"]);
    let tmp = Tmp::new();
    write(&tmp.path("t.json"), json);
    let (rc, table, _) = cli(&["--table", &tmp.path("t.json")]);
    assert_eq!(rc, 0);
    assert!(table.contains("| WindowServer | 30.00–60.00† |"), "{table}");
    assert!(table.contains("| CPU 忙 g 0–30 | 70% |"));
}

#[test]
fn crash_reports_by_g_and_their_names() {
    let r = Run::new(RunOpts {
        crash: true,
        ..Default::default()
    });
    let dir = format!("{}/macos-logs/DiagnosticReports", r.dir);
    write(&format!("{dir}/Dock-2026-12-07-120001.ips"), ips(52.0, "Dock"));
    write(&format!("{dir}/bad-1.ips"), "not json\n");
    write(
        &format!("{dir}/n-1.ips"),
        "{\"name\": \"named\", \"timestamp\": \"2026-12-07 12:00:61.5 +0000\"}\n",
    );
    write(&format!("{dir}/.hidden.ips"), "{}\n");
    let (rc, out, _) = cli(&[&r.dir]);
    assert_eq!(rc, 0);
    assert!(
        out.contains("崩溃报告 4 份：WindowServer 1, Dock 1, bad 1, named 1\n"),
        "{out}"
    );
    assert!(out.contains("     40.00  WindowServer-2026-12-07-120000.ips\n     52.00  Dock-2026-12-07-120001.ips\n"));
    assert!(out.contains("         缺  bad-1.ips\n"));
    write(&format!("{dir}/list-1.ips"), "[1]\n");
    let (rc, out, err) = cli(&[&r.dir]);
    assert_eq!((rc, out.as_str()), (1, ""));
    assert_eq!(
        err,
        "boot-timeline: AttributeError: 'list' object has no attribute 'get'\n"
    );
}

#[test]
fn gpud_s_first_present_and_the_window() {
    let r = Run::new(RunOpts::default());
    let tmp = Tmp::new();
    let log = tmp.path("gpud.log");
    write(
        &log,
        "x\nFRAME ring=0 seq=1 w=1 guest_ns=25000000000\nFRAME ring=1 seq=2 a guest_ns=24500000000 b\n",
    );
    let (rc, out, _) = cli(&[&r.dir, "--gpud-log", &log, "--window", "30"]);
    assert_eq!(rc, 0);
    assert!(out.contains("gpud 首个 PRESENT：24.50\n"));
    assert!(
        out.contains(
            "开机后 30 s 内日志行数（共 26 行）：trustd 8, loginwindow 7, lsd 7, launchd 2, WindowServer 1, timed 1\n"
        ),
        "{out}"
    );
    write(&log, "nothing\n");
    let (_, json, _) = cli(&[&r.dir, "--gpud-log", &log, "--json", "--win", "1_0"]);
    assert!(json.contains("\"missing\": \"gpud.log 里没有 FRAME 行\""));
    assert!(json.contains("\"seconds\": 10.0,"));
}

#[test]
fn usage_and_failures() {
    let (rc, out, err) = cli(&[]);
    assert_eq!((rc, out.as_str()), (2, ""));
    assert!(err.contains("RUN_DIR or --table"));
    let (rc, _, err) = cli(&["x", "--window", "abc"]);
    assert_eq!(rc, 2);
    assert!(err.contains("invalid float value: 'abc'"));
    let (rc, _, err) = cli(&["--table", "/nonexistent/a.json"]);
    assert_eq!(rc, 1);
    assert_eq!(
        err,
        "boot-timeline: [Errno 2] No such file or directory: '/nonexistent/a.json'\n"
    );
    let r = Run::new(RunOpts {
        ulog: false,
        ..Default::default()
    });
    let (rc, _, err) = cli(&[&r.dir, "--frames", "/nonexistent/frames"]);
    assert_eq!(rc, 1);
    assert!(err.starts_with("boot-timeline: [Errno 2] No such file or directory"));
    // a run directory that does not exist has every phase missing
    let (rc, out, _) = cli(&["/nonexistent/run"]);
    assert_eq!(rc, 0);
    assert!(out.starts_with("run run  ncpus=None  golden=None  rev=None  gate=None\n"));
    assert!(out.contains("  console：缺\n  统一日志：缺\n"));
}

// ---- Python's formatting ------------------------------------------------------------------------------------------

#[test]
fn python_s_float_repr_round_and_mean() {
    for (x, s) in [
        (1e16, "1e+16"),
        (1e-5, "1e-05"),
        (1e-4, "0.0001"),
        (0.1 + 0.2, "0.30000000000000004"),
        (-0.0, "-0.0"),
        (7350.0, "7350.0"),
        (1.5e300, "1.5e+300"),
        (123456789012345680.0, "1.2345678901234568e+17"),
    ] {
        assert_eq!(py::repr_float(x), s);
    }
    assert_eq!(py::round(2.675, 2), 2.67);
    assert_eq!(py::round(0.125, 2), 0.12);
    assert_eq!(py::round0(2.5), 2.0);
    assert_eq!(py::mean_floats(&[0.1, 0.2, 0.3]), 0.2);
    assert_eq!(py::mean_ints(&[1, 2]), V::Float(1.5));
    assert_eq!(py::f_thousands(-1234567.5), "-1,234,568");
    assert_eq!(
        py::json_dump(&V::Dict(vec![(
            "a".into(),
            V::List(vec![V::Float(f64::NAN), V::List(vec![])])
        )])),
        "{\n \"a\": [\n  NaN,\n  []\n ]\n}"
    );
    assert_eq!(
        py::json_loads("{\"a\": 1, \"b\": 2, \"a\": 3}").unwrap(),
        V::Dict(vec![("a".into(), V::Int(3)), ("b".into(), V::Int(2))])
    );
    assert_eq!(py::ips_timestamp("2026-12-07 12:00:00.5 +08:00"), Some(1796616000.5));
    assert_eq!(py::ips_timestamp("2026-12-07 12:00:60.5 +0000"), None);
    assert_eq!(py::timegm_t("2026-12-07t12:00:00"), Some(1796644800));
}

#[test]
fn text_mode_lines() {
    let mut got = Vec::new();
    py::each_line(&b"a\r\nb\rc\n\nd\xff\r"[..], |l| {
        got.push(l.to_string());
        Ok(())
    })
    .unwrap();
    assert_eq!(got, vec!["a", "b", "c", "", "d\u{fffd}"]);
}

/// What boot-record.sh's inline Python made of the --json result before --marks.
fn marks_of(json: &str) -> String {
    let v = py::json_loads(json).unwrap();
    let ev = v.get("events").unwrap();
    let names = [
        ("launchd", "launchd"),
        ("windowserver", "WindowServer"),
        ("autologin", "login"),
        ("dock", "Dock"),
        ("desktop", "LoginComplete"),
    ];
    let parts: Vec<String> = names
        .iter()
        .filter_map(|(k, n)| g(ev, k, "g").map(|x| format!("{n}={x:.2}")))
        .collect();
    parts.join(",")
}

#[test]
fn the_marks_are_the_milestones_the_boot_reached() {
    for opts in [
        RunOpts::default(),
        RunOpts {
            ulog: false,
            ..Default::default()
        },
    ] {
        let r = Run::new(opts);
        let (_, json, _) = cli(&[&r.dir, "--json"]);
        let (rc, out, err) = cli(&[&r.dir, "--marks"]);
        assert_eq!((rc, err.as_str()), (0, ""));
        assert_eq!(out, marks_of(&json) + "\n");
    }
    let r = Run::new(RunOpts::default());
    let (_, out, _) = cli(&[&r.dir, "--marks"]);
    assert!(out.contains("Dock=50.40"), "{out}");
    assert_eq!(cli(&[&r.dir, "--marks", "--json"]).0, 2);
}
