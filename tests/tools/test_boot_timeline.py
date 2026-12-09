#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/perf/boot-timeline.py: a run's boot phases on one clock.

The clock is g, the guest's mach_absolute_time in seconds (zero at XNU's rtclock_early_init). Every source is put on it:
the console (Linux printk time, through launchd's "[System Event] [mach ns]" lines), the unified log (the guest's
calendar, which timed steps back during the boot: its settimeofday lines and the timesync records give the offsets), the
screenshots (gpud's guest_ms directly, the viewer's epoch_ms through a bridge), a trace.txt without host time (between
anchors), the loader's per-CPU statistics. A phase that no source shows is missing (None, "缺" in the text), never 0.
"""
import calendar
import datetime
import gzip
import importlib.util
import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
TOOL = os.path.join(REPO, "tools", "perf", "boot-timeline.py")


def load(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(REPO, *path))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


shots = load("shots", "tools", "debug", "shots.py")
bt = load("boot_timeline", "tools", "perf", "boot-timeline.py")

RUN = "20991231-000000"
T0 = 1000.015                   # the console's printk time at g 0 (from the System Event lines below)
PRE = 1796650000.0              # the guest's calendar minus g before timed's step
STEP_G = 17.0                   # timed's settimeofday, at g 17.0 ...
ADJUST = -2.0                   # ... moves the calendar back 2 s
POST = PRE + ADJUST

CONSOLE = """\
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
[ 1007.015000] beringia: xnu1: "AppleKeyStore":pid:163,sel:31:7947: unexpected session uid: -1 requested by: loginwindow (163)
[ 1030.015000] beringia: xnu: cpu 0: 30.0 s, idle 20.0% (800/s), timer 2000/s (later 0/s), ipi 1000/s, irq 3000/s, yield 0/s, other 500/s
[ 1030.016000] beringia: xnu: forwarded 100 irqs (vec 251; cpu 1 was at kernel 0xffffff80205a7018)
[ 1030.017000] beringia: xnu: cpu 1: 30.0 s, idle 40.0% (900/s), timer 2000/s (later 0/s), ipi 1000/s, irq 3000/s, yield 0/s, other 500/s
[ 1060.015000] beringia: xnu: cpu 0: 30.0 s, idle 90.0% (100/s), timer 200/s (later 0/s), ipi 10/s, irq 30/s, yield 0/s, other 5/s
[ 1060.016000] beringia: xnu: cpu 1: 30.0 s, idle 100.0% (100/s), timer 200/s (later 0/s), ipi 10/s, irq 30/s, yield 0/s, other 5/s
"""

TRACE = """\
beringia_host 1 loading, instance 0 (tsc 3494400000 Hz)
xnu: entering vstart at 0xffffff802059e0e0 (stack 0xffffff80201ad000, CR3 0x231c1000)
xnu0: BSD root: disk0, major 1, minor 0
xnu1: load_init_program: attempting to load /sbin/launchd
xnu3: com.apple.xpc.launchd|2026-12-01 18:40:50.000000 (fsck) <Notice>: Doing boot task
xnu3: [System Event] [4500000000] [INFO] [Subsystem: launchd] [Event: fsck] Doing boot task
xnu1: "AppleKeyStore":pid:163,sel:31:7947: unexpected session uid: -1 requested by: loginwindow (163)
xnu1: com.apple.xpc.launchd|2026-12-01 10:41:12.500000 <Notice>: Got first unlock unregistering for AKS events
xnu: cpu 0: 30.0 s, idle 20.0% (315/s), timer 2092/s (same 22/s), ipi 889/s, irq 1100/s, yield 0/s, other 474/s
xnu: cpu 1: 30.0 s, idle 40.0% (313/s), timer 2081/s (same 52/s), ipi 829/s, irq 1847/s, yield 0/s, other 285/s
xnu2: AGXDISC: 159 WindowServer open #1 type 2 (0x2) on the display's accelerator -> 0
xnu: cpu 0: 30.0 s, idle 90.0% (315/s), timer 2092/s (same 22/s), ipi 889/s, irq 1100/s, yield 0/s, other 474/s
xnu: cpu 1: 30.0 s, idle 100.0% (313/s), timer 2081/s (same 52/s), ipi 829/s, irq 1847/s, yield 0/s, other 285/s
"""

LW = "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow"
DOCK = "/System/Library/CoreServices/Dock.app/Contents/MacOS/Dock"
FINDER = "/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder"
WS = "/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer"


def iso(w):
    """The decoder's timestamp string of calendar time w (seconds)."""
    sec = int(w)
    ns = int(round((w - sec) * 1e9))
    return datetime.datetime.fromtimestamp(sec, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S") + ".%09dZ" % ns


def wall(g):
    """What the decoder shows for an entry logged at g: the calendar before or after the step."""
    return (PRE if g < STEP_G else POST) + g


def entry(g, process, message, pid=1, category=None):
    return {"timestamp": iso(wall(g)), "time": wall(g) * 1e9, "process": process, "pid": pid, "category": category,
            "subsystem": None, "message": message}


def state(g, s):
    return entry(g, LW, "-[SessionStateMonitor setLoginState:] | ************* login state: " + s, 141, "KeyMilestone")


def ulog_entries():
    e = [
        entry(3.4, "/sbin/launchd", "hello, launchd"),
        entry(3.5, "/sbin/launchd", "boot-args = -v debug=0x8"),
        entry(5.0, WS, "Server is starting up", 138),
        entry(5.5, LW, "main | Login Window Application Started", 141, "KeyMilestone"),
        state(5.5, "InitialStartup"),
        state(16.5, "WindowServerConnectionMade"),      # logged before the step: its calendar time is ambiguous
        entry(17.002, "/usr/libexec/timed",
              "cmd,apply,src,settimeofday,rtc_s,17.000000000,rtc_unc_s,0.000000003,t_s,818356708.243787050,"
              "unc_s,0.083475946,mach,17000000000,adjust,-2.000000000,success,1,after_m,17000000300", 111),
        state(20.0, "StartedAuthCopy"),
        state(22.0, "ReturnFromAuthCopy"),
        state(22.5, "CreateAndSwitch"),
        state(22.6, "UAULaunched"),
        state(50.0, "UAUEnded"),
        entry(50.4, DOCK, "activating connection", 411),
        state(50.6, "FinderEtcLaunched"),
        entry(50.7, FINDER, "activating connection", 415),
        state(55.6, "ContinueAfterDesktopReady"),
        state(60.0, "LoginComplete"),
        entry(61.0, LW, "-[ApplicationManager desktopReadyRegistered:] | enter. DeskTopReady notification received "
              "setting _desktopReadyIsRegistered to YES", 141),
        {"timestamp": iso(wall(30.0)), "process": None, "pid": 0, "message": "no process"},
    ]
    e += [entry(23.0 + i * 0.9, "/usr/libexec/trustd", "evaluating", 167) for i in range(30)]
    e += [entry(24.0 + i, "/usr/libexec/lsd", "seeding", 148) for i in range(10)]
    e.reverse()                                          # the decoder's order is not time order
    return e


def timesync_file(records):
    """A .timesync file: the boot record, then (kernel_time_ns, walltime_ns, flags) records."""
    b = struct.pack("<HHI", 0xbbb0, 48, 0) + bytes(16) + struct.pack("<IIqii", 1, 1, int(PRE * 1e9), 480, 0)
    for kt, wt, fl in records:
        b += struct.pack("<IIQqii", 0x207354, fl, kt, wt, 480, 0)
    return b


def ips(g, name):
    """A crash report's first line: its timestamp is the guest's calendar in its time zone (here UTC-8)."""
    t = datetime.datetime.fromtimestamp(wall(g), datetime.timezone(datetime.timedelta(hours=-8)))
    return json.dumps({"app_name": name, "timestamp": t.strftime("%Y-%m-%d %H:%M:%S.%f")[:-4] + " -0800",
                       "bug_type": "309", "name": name}) + "\n{}\n"


def grey(v, w=8, h=8):
    return bytes((v, v, v, 255)) * (w * h)


def write_frames(d, clock, frames):
    os.makedirs(d, exist_ok=True)
    f = shots.Frames(d, clock)
    for i, (t, px) in enumerate(frames):
        f.add(t, "f%04d.png" % i, 8, 8, px)


class Run:
    """A temporary run directory."""

    def __init__(self, console=CONSOLE, trace=None, ulog=True, timesync=False, crash=False, meta=True):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = os.path.join(self.tmp.name, RUN)
        os.makedirs(self.dir)
        if meta:
            with open(os.path.join(self.dir, "meta.txt"), "w") as f:
                f.write("run_id=%s\nncpus=2\ngolden=/x/system.container.img\nboot_args=-v debug=0x8\n" % RUN)
        if console is not None:
            with open(os.path.join(self.dir, "console.log"), "w", newline="") as f:
                f.write(console)
        if trace is not None:
            with open(os.path.join(self.dir, "trace.txt"), "w") as f:
                f.write(trace)
        logs = os.path.join(self.dir, "macos-logs")
        if ulog:
            os.makedirs(logs, exist_ok=True)
            with gzip.open(os.path.join(logs, "unifiedlog.jsonl.gz"), "wt") as f:
                for e in ulog_entries():
                    f.write(json.dumps(e) + "\n")
                f.write("not json\n")
        if timesync:
            d = os.path.join(logs, "logarchive", "timesync")
            os.makedirs(d)
            with open(os.path.join(d, "0000000000000002.timesync"), "wb") as f:
                f.write(timesync_file([(int(6e9), int((PRE + 6) * 1e9), 0),
                                       (int(17.0005e9), int((POST + 17.0005) * 1e9), 1),
                                       (int(300e9), int((POST + 300) * 1e9), 0)]))
        if crash:
            d = os.path.join(logs, "DiagnosticReports")
            os.makedirs(d)
            with open(os.path.join(d, "WindowServer-2026-12-07-120000.ips"), "w") as f:
                f.write(ips(40.0, "WindowServer"))

    def close(self):
        self.tmp.cleanup()


class ConsoleClock(unittest.TestCase):
    def test_console_g_from_system_event_lines_within_the_run(self):
        lines = bt.read_console(CONSOLE.splitlines(), RUN)
        clock = bt.console_clock(lines)
        self.assertEqual(clock["method"], "system-event")
        self.assertAlmostEqual(clock["t0"], T0, places=6)
        ev = bt.console_events(lines, clock)
        self.assertAlmostEqual(ev["kernel"]["g"], -0.015, places=6)
        self.assertAlmostEqual(ev["bsd_root"]["g"], 2.5, places=6)    # not the earlier run's BSD root
        self.assertAlmostEqual(ev["launchd"]["g"], 2.6, places=6)
        self.assertAlmostEqual(ev["windowserver"]["g"], 6.0, places=6)
        self.assertAlmostEqual(ev["loginwindow"]["g"], 7.0, places=6)

    def test_without_system_event_lines_vstart_is_zero(self):
        text = "".join(l + "\n" for l in CONSOLE.splitlines() if "System Event" not in l)
        lines = bt.read_console(text.splitlines(), RUN)
        clock = bt.console_clock(lines)
        self.assertEqual(clock["method"], "vstart")
        self.assertAlmostEqual(clock["t0"], 1000.0, places=6)

    def test_loader_statistics_per_interval(self):
        lines = bt.read_console(CONSOLE.splitlines(), RUN)
        cpu = bt.cpu_intervals(lines, bt.console_clock(lines))
        self.assertEqual(len(cpu), 2)
        self.assertAlmostEqual(cpu[0]["g0"], 0.0, places=3)
        self.assertAlmostEqual(cpu[0]["g1"], 30.0, places=3)
        self.assertAlmostEqual(cpu[0]["busy"], 70.0)
        self.assertEqual(cpu[0]["per_cpu"], [80.0, 60.0])
        self.assertEqual(cpu[0]["switches"], 7350.0)     # world switches a second, the mean of CPU 0 (7300) and 1 (7400)
        self.assertAlmostEqual(cpu[1]["busy"], 5.0)

    def test_trace_without_host_time_brackets_events_between_anchors(self):
        lines = bt.read_console(TRACE.splitlines(), RUN)
        clock = bt.console_clock(lines)
        self.assertEqual(clock["method"], "trace")
        ev = bt.console_events(lines, clock)
        self.assertEqual((ev["bsd_root"]["lo"], ev["bsd_root"]["hi"]), (0.0, 4.5))
        self.assertEqual((ev["loginwindow"]["lo"], ev["loginwindow"]["hi"]), (4.5, 30.0))
        self.assertEqual((ev["windowserver"]["lo"], ev["windowserver"]["hi"]), (30.0, 60.0))
        cpu = bt.cpu_intervals(lines, clock)
        self.assertEqual([(c["g0"], c["g1"], c["busy"]) for c in cpu], [(0.0, 30.0, 70.0), (30.0, 60.0, 5.0)])

    def test_launchd_calendar_lines_on_g_through_its_boot_task_events(self):
        # launchd logs a boot task twice, with its calendar ("(fsck) <Notice>: Doing boot task", here in UTC before
        # tzinit) and with mach time ("[System Event] [ns] ... [Event: fsck] Doing boot task"): the pair is the offset;
        # a later line is in local time (UTC-8) and lands in its bracket
        lines = bt.read_console(TRACE.splitlines(), RUN)
        ev = bt.launchd_wall_events(lines, bt.console_clock(lines))
        self.assertAlmostEqual(ev["first_unlock"]["g"], 27.0, places=3)
        self.assertEqual(sorted(ev), ["first_unlock"])
        self.assertIn("timed", ev["first_unlock"]["note"])


class UnifiedLogClock(unittest.TestCase):
    def test_timed_step_puts_entries_on_g_across_the_step(self):
        u = bt.read_ulog(json.dumps(e) for e in ulog_entries())
        clock = bt.ulog_clock(u, timesync=None)
        self.assertEqual(clock["method"], "timed")
        ev = bt.ulog_events(u, clock)
        self.assertAlmostEqual(ev["launchd_ulog"]["g"], 3.4, places=2)
        self.assertAlmostEqual(ev["windowserver"]["g"], 5.0, places=2)
        self.assertAlmostEqual(ev["loginwindow"]["g"], 5.5, places=2)
        self.assertAlmostEqual(ev["autologin"]["g"], 22.5, places=2)
        self.assertAlmostEqual(ev["dock"]["g"], 50.4, places=2)
        self.assertAlmostEqual(ev["finder"]["g"], 50.7, places=2)
        self.assertAlmostEqual(ev["desktop"]["g"], 60.0, places=2)
        self.assertAlmostEqual(ev["desktop_ready_registered"]["g"], 61.0, places=2)
        # logged 0.5 s before the step: its calendar time also fits 1.5 s after it
        ws = ev["state:WindowServerConnectionMade"]
        self.assertAlmostEqual(ws["lo"], 16.5, places=2)
        self.assertAlmostEqual(ws["hi"], 18.5, places=2)

    def test_timesync_records_give_the_same_clock(self):
        u = bt.read_ulog(json.dumps(e) for e in ulog_entries())
        rec = bt.parse_timesync(timesync_file([(int(6e9), int((PRE + 6) * 1e9), 0),
                                               (int(17.0005e9), int((POST + 17.0005) * 1e9), 1),
                                               (int(300e9), int((POST + 300) * 1e9), 0)]))
        self.assertEqual(len(rec), 3)
        clock = bt.ulog_clock(u, timesync=rec)
        self.assertEqual(clock["method"], "timesync")
        ev = bt.ulog_events(u, clock)
        self.assertAlmostEqual(ev["dock"]["g"], 50.4, places=3)
        self.assertAlmostEqual(ev["windowserver"]["g"], 5.0, places=3)
        self.assertIsNotNone(ev["state:WindowServerConnectionMade"]["hi"])

    def test_without_timed_or_timesync_one_anchor(self):
        u = bt.read_ulog(json.dumps(e) for e in ulog_entries() if "timed" not in str(e["process"]))
        # a console line is printed after it is logged, never before: the least-delayed pair is the offset
        clock = bt.ulog_clock(u, timesync=None, anchors=[(3.5, wall(3.5)), (10.0, wall(5.0))])
        self.assertEqual(clock["method"], "anchor")
        ev = bt.ulog_events(u, clock)
        self.assertAlmostEqual(ev["windowserver"]["g"], 5.0, places=3)
        # the step is not known: an entry after it reads 2 s early, and the result says the clock is uncorrected
        self.assertAlmostEqual(ev["dock"]["g"], 48.4, places=3)
        self.assertIn("step", clock["note"])


class Frames(unittest.TestCase):
    def test_first_nonblack_after_the_black_screen(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = os.path.join(tmp, "gpud")
            black, cursor = grey(0), bytearray(grey(0))
            cursor[36:40] = b"\xff\xff\xff\xff"                     # a cursor on black is still black
            write_frames(d, "guest_ms", [(1000, black), (2000, black), (3000, grey(190)), (27000, black),
                                         (30000, black), (40000, bytes(cursor)), (55000, grey(46)),
                                         (96000, grey(120))])
            f = bt.frame_series(d, "gpud")
            self.assertAlmostEqual(f["first"], 1.0)
            self.assertAlmostEqual(f["black_start"], 27.0)
            self.assertAlmostEqual(f["first_nonblack"], 55.0)
            self.assertAlmostEqual(f["black_s"], 28.0)

    def test_epoch_frames_through_a_bridge_and_none_without(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = os.path.join(tmp, "viewer")
            base = int(PRE * 1000)
            write_frames(d, "epoch_ms", [(base + 3000, grey(190)), (base + 27000, grey(0)),
                                         (base + 55500, grey(46))])
            bridge = os.path.join(tmp, "bridge.tsv")
            with open(bridge, "w") as f:
                f.write("host_realtime_ms\tguest_ms\thost_minus_guest_ms\tkind\n")
                f.write("%d\t10000\t%d\tframe\n%d\t60000\t%d\tframe\n" % (base + 10000, base, base + 60000, base))
            f = bt.frame_series(d, "viewer", bridge=bt.read_bridge(bridge))
            self.assertAlmostEqual(f["first_nonblack"], 55.5)
            f = bt.frame_series(d, "viewer")
            self.assertIsNone(f["first_nonblack"])
            self.assertIn("bridge", f["note"])


class WholeRun(unittest.TestCase):
    def test_phases_on_one_clock(self):
        r = Run(timesync=True, crash=True)
        try:
            with tempfile.TemporaryDirectory() as tmp:
                d = os.path.join(tmp, "gpud")
                write_frames(d, "guest_ms", [(22000, grey(190)), (27000, grey(0)), (54900, grey(46))])
                res = bt.timeline(r.dir, frames=[(d, "gpud", None)], window=60)
            ev = res["events"]
            self.assertAlmostEqual(ev["kernel"]["g"], -0.015, places=3)
            self.assertAlmostEqual(ev["launchd"]["g"], 2.6, places=3)           # the console's exec of launchd
            self.assertAlmostEqual(ev["windowserver"]["g"], 5.0, places=3)      # the unified log, before the console
            self.assertAlmostEqual(ev["dock"]["g"], 50.4, places=3)
            self.assertAlmostEqual(ev["first_nonblack"]["g"], 54.9, places=3)
            self.assertAlmostEqual(ev["desktop"]["g"], 60.0, places=3)
            # the same launchd line in the console and in the unified log lands on the same g
            self.assertEqual(res["clock"]["crosscheck"]["n"], 1)
            self.assertLess(abs(res["clock"]["crosscheck"]["median"]), 0.005)
            self.assertEqual(res["meta"]["ncpus"], "2")
            self.assertEqual([c["process"] for c in res["crashes"]], ["WindowServer"])
            self.assertAlmostEqual(res["crashes"][0]["g"], 40.0, places=2)
            self.assertEqual(res["log_window"]["top"][0], ["trustd", 30])
            seg = res["segments"][0]
            self.assertEqual((seg["from"], seg["to"]), ("state:UAULaunched", "state:UAUEnded"))
            self.assertAlmostEqual(seg["dur"], 27.4, places=3)
            self.assertAlmostEqual(seg["busy"], (7.4 * 70 + 20.0 * 5) / 27.4, places=3)
            self.assertEqual(seg["top"][0], ["trustd", 30])
        finally:
            r.close()

    def test_missing_phases_are_missing_not_zero(self):
        r = Run(ulog=False)
        try:
            res = bt.timeline(r.dir)
            for k in ("autologin", "dock", "finder", "first_nonblack", "desktop"):
                self.assertIsNone(res["events"][k]["g"], k)
                self.assertTrue(res["events"][k]["missing"], k)
            text = bt.render_text(res)
            for label in ("Dock", "Finder", "桌面可用", "首个非黑帧", "自动登录完成"):
                row = [l for l in text.splitlines() if l.lstrip().startswith(label)]
                self.assertTrue(row, label)
                self.assertIn("缺", row[0])
                self.assertNotIn("0.0", row[0].split("缺")[0])
        finally:
            r.close()

    def test_no_cpu_statistics_is_missing(self):
        text = "".join(l + "\n" for l in CONSOLE.splitlines() if "xnu: cpu" not in l)
        r = Run(console=text, ulog=False)
        try:
            res = bt.timeline(r.dir)
            self.assertIsNone(res["cpu"])
            self.assertIn("缺", bt.render_text(res))
        finally:
            r.close()

    def test_table_and_command_line(self):
        r = Run(timesync=True)
        r2 = Run(ulog=False)
        try:
            out = subprocess.run([sys.executable, "-I", TOOL, r.dir, "--json"], capture_output=True, text=True)
            self.assertEqual(out.returncode, 0, out.stderr)
            a = json.loads(out.stdout)
            self.assertAlmostEqual(a["events"]["dock"]["g"], 50.4, places=3)
            out = subprocess.run([sys.executable, "-I", TOOL, r2.dir], capture_output=True, text=True)
            self.assertEqual(out.returncode, 0, out.stderr)
            self.assertIn("缺", out.stdout)
            b = json.loads(subprocess.run([sys.executable, "-I", TOOL, r2.dir, "--json"], capture_output=True,
                                          text=True).stdout)
            with tempfile.TemporaryDirectory() as tmp:
                pa, pb = os.path.join(tmp, "a.json"), os.path.join(tmp, "b.json")
                for p, x in ((pa, a), (pb, b)):
                    with open(p, "w") as f:
                        json.dump(x, f)
                out = subprocess.run([sys.executable, "-I", TOOL, "--table", pa, pb], capture_output=True, text=True)
            self.assertEqual(out.returncode, 0, out.stderr)
            dock = [l for l in out.stdout.splitlines() if l.startswith("| Dock")][0]
            self.assertIn("50.4", dock)
            self.assertIn("缺", dock)
        finally:
            r.close()
            r2.close()


if __name__ == "__main__":
    unittest.main()
