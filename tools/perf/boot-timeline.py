#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""boot-timeline.py: when each phase of a run's boot happened, on one clock, from the artifacts the run already has.

    tools/perf/boot-timeline.py RUN_DIR [--ulog FILE] [--timesync DIR] [--frames DIR[:LABEL] ...] [--bridge FILE]
                                [--gpud-log FILE] [--window N] [--json]
    tools/perf/boot-timeline.py --table RESULT.json ...      a Markdown table of several runs' --json results

The clock is g: the guest's mach_absolute_time in seconds, which XNU's rtclock_early_init sets to 0 a few milliseconds
after the loader enters vstart (osfmk/i386/i386_init.c: rtclock_early_init; osfmk/i386/rtclock.c: rtc_nanotime_init(0)).
Each source is put on it:

- the console (RUN/console.log, or console-run.log of older runs): Linux printk time t; g = t - t0, with t0 the least
  t - N/1e9 over launchd's "[System Event] [N]" lines (N is mach_absolute_time in ns when launchd logged the line; a
  console line arrives later, never earlier). Without such lines t0 is the printk time of "xnu: entering vstart".
- a trace.txt alone (no host time): a line lies between the anchors around it: vstart (0), the System Event lines, and
  the loader's statistics blocks (block k is printed at k x stats_secs).
- the unified log (RUN/macos-logs/unifiedlog.jsonl.gz, from tools/debug/harvest.sh): its timestamps are the guest's
  calendar as the decoder rebuilds it from the timesync records, and timed steps that calendar during the boot. The
  offsets come from the timesync records (RUN/macos-logs/logarchive/timesync), else from timed's own "cmd,apply,src,
  settimeofday,...,mach,M,adjust,A,...,after_m,M2" lines, else from launchd lines found in both the console and the
  unified log (a step is then not corrected). A calendar time just after a backward step fits two values of g: both
  are kept (lo, hi).
- screenshots (--frames, tools/debug/shots.py series): guest_ms (beringia-gpud's present dump) is g directly; epoch_ms
  (the viewer, the Windows capture) goes through --bridge, a TSV with host_realtime_ms and guest_ms columns.
- the loader's statistics ("xnu: cpu N: S s, idle X% ...", beringia_xnu.ko stats_secs): each hosted CPU's busy share
  (100 - idle) and world switches a second, per interval.

Phases (the same definition for every run; a phase no source shows is missing, "缺", never 0):
  内核启动  console "xnu: entering vstart"             BSD root  console "BSD root:"
  launchd   console "load_init_program: attempting to load /sbin/launchd" (else its first unified log line)
  WindowServer, loginwindow  their first unified log line ("Login Window Application Started"); else the first console
            line naming them (later: a kext's or the kernel's message)
  自动登录完成  loginwindow's "login state: CreateAndSwitch" (authenticated, keychain and keybag unlocked, the user's
            session created)
  Dock, Finder  their first unified log line
  首个非黑帧  the first frame after the longest stretch of black frames (mean of R, G, B below 8, as
            tests/gpu/boot_ui_check.py's BLANK_MEAN), the earliest over the series given
  桌面可用  loginwindow's "login state: LoginComplete", its last login state

Also: launchd's "Got first unlock" (the user's keybag unlocked at login, a few tenths of a second before
loginwindow's KeybagUnlocked) from launchd's own calendar time in its console line, paired with its "[System Event]"
twins: it needs no unified log and no host time, so a trace.txt alone has it, but timed's later step of the calendar is
not corrected (against the unified log's g of the same line: -2.20 to +0.49 s over ten runs). Every loginwindow login
state; the largest gaps between consecutive milestones with the hosted CPUs' busy share
and the unified log's writers in each; each process's log lines in the first N seconds; the crash reports
(macos-logs/DiagnosticReports/*.ips). Standard library only; run it with python3 -I.
"""
import argparse
import bisect
import calendar
import collections
import datetime
import glob
import gzip
import importlib.util
import json
import os
import re
import statistics
import struct
import sys
import time


def _load_shots():
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "debug", "shots.py")
    spec = importlib.util.spec_from_file_location("shots", path)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


shots = _load_shots()

PHASES = (("kernel", "内核启动"), ("bsd_root", "BSD root"), ("launchd", "launchd"), ("windowserver", "WindowServer"),
          ("loginwindow", "loginwindow"), ("autologin", "自动登录完成"), ("dock", "Dock"), ("finder", "Finder"),
          ("first_nonblack", "首个非黑帧"), ("desktop", "桌面可用"))
MISSING = "缺"
BLACK_MEAN = 8.0                    # tests/gpu/boot_ui_check.py BLANK_MEAN
AMBIGUOUS = 0.005                   # two readings of a calendar time closer than this are one

PRINTK = re.compile(r"^\[\s*(\d+\.\d+)\]\s(.*)$")
BEGINS = re.compile(r"beringia: run (\S+) begins")
VSTART = re.compile(r"^xnu: entering vstart")
SYSEV = re.compile(r"\[System Event\] \[(\d+)\]")
STATS = re.compile(r"^xnu: cpu (\d+): ([\d.]+) s, idle ([\d.]+)% \((\d+)/s\), timer (\d+)/s \((?:later|same) \d+/s\), "
                   r"ipi (\d+)/s, irq (\d+)/s, yield (\d+)/s, other (\d+)/s")
CONSOLE_EVENTS = (
    ("kernel", re.compile(r"^xnu: entering vstart"), "xnu: entering vstart"),
    ("bsd_root", re.compile(r"^xnu\d*: BSD root: "), "BSD root:"),
    ("launchd", re.compile(r"load_init_program: attempting to load /sbin/launchd"), "load_init_program /sbin/launchd"),
    ("windowserver", re.compile(r"\bWindowServer\b"), "the first line naming WindowServer"),
    ("loginwindow", re.compile(r"\bloginwindow\b"), "the first line naming loginwindow"),
)
LAUNCHD_CONSOLE = re.compile(r"com\.apple\.xpc\.launchd\|\S+ \S+ (?:\(([^)]*)\) )?<\w+>: (.*)$")
LOGIN_STATE = re.compile(r"login state: (\w+)")
LW_STARTED = "Login Window Application Started"
DESKTOP_READY = "DeskTopReady notification received"
TIMED_APPLY = re.compile(r"cmd,apply,src,settimeofday,.*?,mach,(\d+),adjust,(-?[\d.]+),success,1,after_m,(\d+)")
GPUD_FRAME = re.compile(r"FRAME ring=\d+ seq=\d+ .*?guest_ns=(\d+)")

Line = collections.namedtuple("Line", "n t msg")


def event(g, source, detail="", lo=None, hi=None, note=""):
    lo = g if lo is None else lo
    hi = g if hi is None else hi
    return {"g": round(g, 4), "lo": round(lo, 4), "hi": round(hi, 4), "source": source, "detail": detail[:160],
            "note": note, "missing": ""}


def missing(reason):
    return {"g": None, "lo": None, "hi": None, "source": "", "detail": "", "note": "", "missing": reason}


# ---------------------------------------------------------------------------------------------------------- console

def read_console(lines, run_id=None):
    """The run's own lines (from its "beringia: run ID begins" to the next run's, if the file names runs), each
    (index, printk seconds or None for trace.txt, message without the "beringia: " prefix and the CR)."""
    before, mine, state = [], [], 0
    for raw in lines:
        raw = raw.rstrip("\n").rstrip("\r")
        m = PRINTK.match(raw)
        t, msg = (float(m.group(1)), m.group(2)) if m else (None, raw)
        if msg.startswith("beringia: "):
            msg = msg[len("beringia: "):]
        msg = msg.rstrip("\r")
        b = BEGINS.search(raw)
        if b:
            if run_id and b.group(1) == run_id:
                state, mine = 1, []
                continue
            if state == 1:
                break
        (mine if state == 1 else before).append((t, msg))
    rows = mine if state == 1 else before
    return [Line(i, t, msg) for i, (t, msg) in enumerate(rows)]


def console_clock(lines):
    """How the console's lines map to g: {"method": "system-event" | "vstart" | "trace" | "none", "t0": printk s}."""
    timed = [l for l in lines if l.t is not None]
    if not timed:
        return {"method": "trace" if lines else "none", "t0": None, "n": 0}
    c = []
    for l in timed:
        m = SYSEV.search(l.msg)
        if m:
            c.append(l.t - int(m.group(1)) / 1e9)
    if c:
        return {"method": "system-event", "t0": min(c), "n": len(c), "latency_median": statistics.median(c) - min(c)}
    v = [l.t for l in timed if VSTART.search(l.msg)]
    if v:
        return {"method": "vstart", "t0": v[0], "n": 0}
    return {"method": "none", "t0": None, "n": 0}


def _stats_blocks(lines):
    """The loader's statistics, a block per interval: [(first line, seconds, {cpu: numbers})]."""
    blocks, prev = [], None
    for l in lines:
        m = STATS.search(l.msg)
        if not m:
            continue
        cpu = int(m.group(1))
        if prev is None or cpu <= prev:
            blocks.append((l, float(m.group(2)), {}))
        prev = cpu
        idle, rate, timer, ipi, irq, yld, other = (float(m.group(3)),) + tuple(int(m.group(i)) for i in range(4, 10))
        blocks[-1][2][cpu] = {"idle": idle, "switches": rate + timer + ipi + irq + yld + other}
    return blocks


def _anchors(lines):
    """(line index, g) of the lines whose g a trace.txt shows: vstart, System Event lines, statistics blocks."""
    a = [(l.n, 0.0) for l in lines if VSTART.search(l.msg)][:1]
    for l in lines:
        m = SYSEV.search(l.msg)
        if m:
            a.append((l.n, int(m.group(1)) / 1e9))
    g = 0.0
    for l, secs, _ in _stats_blocks(lines):
        g += secs
        a.append((l.n, g))
    return sorted(a)


def _line_g(line, clock, anchors):
    """(g, lo, hi) of a console line."""
    if clock["t0"] is not None and line.t is not None:
        g = line.t - clock["t0"]
        return g, g, g
    lo = max((g for n, g in anchors if n <= line.n), default=0.0)
    hi = min((g for n, g in anchors if n >= line.n), default=None)
    if hi is None:
        return lo, lo, None
    return (lo + hi) / 2, lo, hi


def console_events(lines, clock):
    """The console's phases: {key: event}; in a trace.txt, lo and hi are the anchors around the line."""
    anchors = _anchors(lines) if clock["method"] == "trace" else []
    ev = {}
    for key, rx, what in CONSOLE_EVENTS:
        hit = next((l for l in lines if rx.search(l.msg)), None)
        if hit is None:
            ev[key] = missing("console 里没有“%s”" % what)
            continue
        if clock["method"] == "trace" and key == "kernel":
            ev[key] = event(0.0, "trace", hit.msg, note="trace.txt 没有主机时间：按定义取 0")
            continue
        g, lo, hi = _line_g(hit, clock, anchors)
        if hi is None:
            ev[key] = event(lo, clock["method"], hit.msg, lo, lo, note="在最后一个锚点之后，只有下界")
        else:
            ev[key] = event(g, "console" if clock["method"] != "trace" else "trace", hit.msg, lo, hi)
    return ev


LAUNCHD_WALL = re.compile(r"com\.apple\.xpc\.launchd\|(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(?:\.\d+)?) "
                          r"(?:\(([^)]*)\) )?<\w+>: (.*)$")
SYSEV_TASK = re.compile(r"\[System Event\] \[(\d+)\] \[\w+\] \[Subsystem: launchd\] \[Event: ([^\]]+)\] (.*)$")
WALL_EVENTS = (("first_unlock", lambda label, msg: msg.startswith("Got first unlock"), "launchd: Got first unlock"),)


def _naive(s):
    head, _, frac = s.partition(".")
    return calendar.timegm(time.strptime(head, "%Y-%m-%d %H:%M:%S")) + (int(frac) / 10 ** len(frac) if frac else 0.0)


def launchd_wall_events(lines, clock):
    """launchd's console lines carry its own calendar time ("com.apple.xpc.launchd|DATE TIME (label) <Level>: msg"),
    which a backlogged console does not delay. A boot task's line and its "[System Event] [mach ns] ... [Event:
    label] msg" twin are logged together: their difference is the calendar's offset from g (in whole half-hours apart
    where launchd switched from UTC to the local zone at tzinit, which the line's own bracket or printk time settles).
    timed's later step of the calendar is not known here (with a unified log it is: -0.55 to -4.39 s in the runs
    measured, at g 17-21 s), so a line after it reads early by that much. {key: event}, {} without such pairs."""
    sysev = {}
    for l in lines:
        m = SYSEV_TASK.search(l.msg)
        if m:
            sysev.setdefault((m.group(2), m.group(3).rstrip()), int(m.group(1)) / 1e9)
    walls, offs = [], []
    for l in lines:
        m = LAUNCHD_WALL.search(l.msg)
        if not m:
            continue
        w, label, msg = _naive(m.group(1)), m.group(2), m.group(3).rstrip()
        walls.append((w, label, msg, l))
        g = sysev.get((label, msg))
        if g is not None:
            offs.append(w - g)
    if not offs:
        return {}
    base = offs[0]
    off = statistics.median(o - round((o - base) / 1800.0) * 1800.0 for o in offs)
    anchors = _anchors(lines) if clock["method"] == "trace" else []
    ev = {}
    for key, match, what in WALL_EVENTS:
        hit = next(((w, l) for w, label, msg, l in walls if match(label, msg)), None)
        if hit is None:
            continue
        ref = _line_g(hit[1], clock, anchors)[0]
        g = hit[0] - off
        g -= round((g - ref) / 1800.0) * 1800.0
        ev[key] = event(g, "launchd calendar", what + " (%d pairs)" % len(offs),
                        note="launchd 自己的日历时间，经 %d 对 boot task 换到 g；timed 的日历回拨未校正" % len(offs))
    return ev


def cpu_intervals(lines, clock):
    """The hosted CPUs' busy share per statistics interval: [{"g0", "g1", "busy", "per_cpu", "switches"}]."""
    out, g = [], 0.0
    for l, secs, cpus in _stats_blocks(lines):
        if clock["t0"] is not None and l.t is not None:
            g1 = l.t - clock["t0"]
        else:
            g1 = g + secs
        g = g1
        order = sorted(cpus)
        per = [round(100.0 - cpus[c]["idle"], 2) for c in order]
        out.append({"g0": round(g1 - secs, 3), "g1": round(g1, 3), "busy": round(statistics.mean(per), 2),
                    "per_cpu": per, "switches": round(statistics.mean(cpus[c]["switches"] for c in order), 1)})
    return out


def busy_between(cpu, a, b):
    """(time-weighted busy share, the share of [a, b] the intervals cover) of the hosted CPUs between g a and b."""
    if not cpu or b <= a:
        return None, 0.0
    tot = cov = 0.0
    for c in cpu:
        o = min(b, c["g1"]) - max(a, c["g0"])
        if o > 0:
            tot += o * c["busy"]
            cov += o
    if cov <= 0:
        return None, 0.0
    return round(tot / cov, 4), round(cov / (b - a), 3)


# ------------------------------------------------------------------------------------------------------ unified log

_SECONDS = {}


def _epoch(ts):
    """Seconds since the epoch of the decoder's "2026-12-07T17:18:18.690205696Z"."""
    head = ts[:19]
    s = _SECONDS.get(head)
    if s is None:
        s = _SECONDS[head] = calendar.timegm(time.strptime(head, "%Y-%m-%dT%H:%M:%S"))
    frac = ts[20:].rstrip("Z") if len(ts) > 20 and ts[19] == "." else ""
    return s + (int(frac) / 10 ** len(frac) if frac else 0.0)


def _new_boot():
    return {"n": 0, "first": {}, "times": collections.defaultdict(list), "lw": [], "timed": [],
            "launchd": collections.defaultdict(list), "wmin": None, "wmax": None}


def read_ulog(lines):
    """The unified log's lines (JSON, macos-UnifiedLogs' unifiedlog_iterator) of the run's own boot (the boot with the
    latest line; other boots' lines are counted in "other_boots"): each process's first time and all its times, the
    loginwindow milestones, timed's settimeofday lines and launchd's messages."""
    boots, bad, noproc = {}, 0, 0
    for line in lines:
        try:
            o = json.loads(line)
            w = _epoch(o["timestamp"])
        except (ValueError, KeyError, TypeError, AttributeError):
            bad += 1
            continue
        p = o.get("process")
        if not p:
            noproc += 1
            continue
        u = boots.get(o.get("boot_uuid"))
        if u is None:
            u = boots[o.get("boot_uuid")] = _new_boot()
        u["n"] += 1
        if u["wmin"] is None or w < u["wmin"]:
            u["wmin"] = w
        if u["wmax"] is None or w > u["wmax"]:
            u["wmax"] = w
        f = u["first"].get(p)
        if f is None or w < f:
            u["first"][p] = w
        u["times"][p.rsplit("/", 1)[-1]].append(w)
        msg = o.get("message") or ""
        if p.endswith("/loginwindow"):
            if LW_STARTED in msg or DESKTOP_READY in msg or LOGIN_STATE.search(msg):
                u["lw"].append((w, msg))
        elif p.endswith("/timed"):
            if "cmd,apply,src,settimeofday" in msg:
                u["timed"].append((w, msg))
        elif p == "/sbin/launchd":
            u["launchd"][msg].append(w)
    if not boots:
        u = _new_boot()
        u.update(boot=None, other_boots={}, bad=bad, noproc=noproc)
        return u
    boot = max(boots, key=lambda b: boots[b]["wmax"])
    u = boots[boot]
    u.update(boot=boot, other_boots={b: v["n"] for b, v in boots.items() if b != boot}, bad=bad, noproc=noproc)
    return u


def parse_timesync(data):
    """The sync records of a .timesync file: [{"boot", "kt", "wall", "flags"}], kt the boot's continuous time and wall
    the calendar, in seconds (the format macos-UnifiedLogs reads: a 48-byte boot record, 0xbbb0, then 32-byte "Ts"
    records)."""
    out, i, boot = [], 0, None
    while i + 8 <= len(data):
        if struct.unpack_from("<H", data, i)[0] == 0xbbb0:
            size = struct.unpack_from("<H", data, i + 2)[0]
            boot = data[i + 8:i + 24].hex()
            i += max(size, 48)
        elif struct.unpack_from("<I", data, i)[0] == 0x207354 and i + 32 <= len(data):
            flags, kt, wall = struct.unpack_from("<IQq", data, i + 4)
            out.append({"boot": boot, "kt": kt / 1e9, "wall": wall / 1e9, "flags": flags})
            i += 32
        else:
            break
    return out


def read_timesync(directory):
    recs = []
    for p in sorted(glob.glob(os.path.join(directory, "*.timesync"))):
        with open(p, "rb") as f:
            recs += parse_timesync(f.read())
    return recs


def timed_steps(u):
    """timed's calendar steps: [{"mach": g of the step, "adjust": s, "post": calendar - g after it}]."""
    steps = []
    for w, msg in u["timed"]:
        m = TIMED_APPLY.search(msg)
        if m:
            steps.append({"mach": int(m.group(1)) / 1e9, "adjust": float(m.group(2)),
                          "post": w - int(m.group(3)) / 1e9})
    return sorted(steps, key=lambda s: s["mach"])


def ulog_clock(u, timesync=None, anchors=None):
    """How the unified log's calendar times map to g: segments [[g where it starts (None: from the start), calendar -
    g]], from the timesync records, else timed's settimeofday lines, else (g, calendar) anchors. None without any."""
    steps = timed_steps(u)
    note = ""
    if timesync:
        recs = [r for r in timesync if r["boot"] == u.get("boot")] or \
            [r for r in timesync if r["boot"] == timesync[-1]["boot"]]
        segs = []
        for r in sorted(recs, key=lambda r: r["kt"]):
            off = r["wall"] - r["kt"]
            if segs and abs(off - segs[-1][1]) < AMBIGUOUS:
                continue
            segs.append([None if not segs else r["kt"], off])
        method = "timesync"
    elif steps:
        segs = [[None, steps[0]["post"] - steps[0]["adjust"]]] + [[s["mach"], s["post"]] for s in steps]
        method = "timed"
    elif anchors:
        # an anchor's console g is late by the console's delay, never early: the largest calendar - g is the closest
        segs = [[None, max(w - g for g, w in anchors)]]
        method = "anchor"
        note = ("no timesync records and no settimeofday line of timed: one offset, from the least-delayed of %d "
                "anchor(s); a step of the guest's calendar is not corrected" % len(anchors))
    else:
        return None
    return {"method": method, "segments": segs, "steps": steps, "note": note}


def to_g(clock, w):
    """(g, lo, hi) of calendar time w: lo and hi differ where a backward step lets w fit two segments."""
    segs = clock["segments"]
    cands = []
    for i, (start, off) in enumerate(segs):
        g = w - off
        end = segs[i + 1][0] if i + 1 < len(segs) else None
        if (start is None or g >= start) and (end is None or g < end):
            cands.append(g)
    if not cands:                   # in the gap a forward step leaves: the nearest reading
        cands = [min((abs(w - off - (start or 0.0)), w - off) for start, off in segs)[1]]
    lo, hi = min(cands), max(cands)
    if hi - lo < AMBIGUOUS:
        return (lo + hi) / 2, (lo + hi) / 2, (lo + hi) / 2
    return (lo + hi) / 2, lo, hi


def _ulog_event(clock, w, detail):
    g, lo, hi = to_g(clock, w)
    note = "日历回拨的重叠区：g 在 %.2f 或 %.2f" % (lo, hi) if hi - lo >= AMBIGUOUS else ""
    return event(g, "unified log", detail, lo, hi, note)


def ulog_events(u, clock):
    """The unified log's phases and loginwindow's login states ("state:NAME"), on g."""
    ev = {}
    span = ""
    if u.get("wmin") is not None:
        span = "（统一日志从 g %.1f 起）" % to_g(clock, u["wmin"])[0]

    def first(suffix):
        ws = [w for p, w in u["first"].items() if p == suffix or p.endswith(suffix)]
        return min(ws) if ws else None

    def put(key, w, detail, why):
        ev[key] = _ulog_event(clock, w, detail) if w is not None else missing(why + span)

    put("launchd_ulog", first("/sbin/launchd"), "the first /sbin/launchd line", "统一日志里没有 launchd 的行")
    put("windowserver", first("/WindowServer"), "the first WindowServer line", "统一日志里没有 WindowServer 的行")
    started = [w for w, m in u["lw"] if LW_STARTED in m]
    if started:
        put("loginwindow", min(started), LW_STARTED, "")
    else:
        put("loginwindow", first("/loginwindow"), "the first loginwindow line", "统一日志里没有 loginwindow 的行")
    states = {}
    for w, m in u["lw"]:
        s = LOGIN_STATE.search(m)
        if s and (s.group(1) not in states or w < states[s.group(1)]):
            states[s.group(1)] = w
    for s, w in states.items():
        ev["state:" + s] = _ulog_event(clock, w, "login state: " + s)
    put("autologin", states.get("CreateAndSwitch"), "login state: CreateAndSwitch",
        "统一日志里没有 loginwindow 的 CreateAndSwitch")
    put("desktop", states.get("LoginComplete"), "login state: LoginComplete",
        "统一日志里没有 loginwindow 的 LoginComplete")
    put("dock", first("/Dock.app/Contents/MacOS/Dock"), "the first Dock line", "统一日志里没有 Dock 的行")
    put("finder", first("/Finder.app/Contents/MacOS/Finder"), "the first Finder line", "统一日志里没有 Finder 的行")
    ready = [w for w, m in u["lw"] if DESKTOP_READY in m]
    put("desktop_ready_registered", min(ready) if ready else None, "loginwindow: " + DESKTOP_READY,
        "统一日志里没有 loginwindow 的 DeskTopReady")
    return ev


def launchd_pairs(lines, cclock, u):
    """(console g, unified log calendar time) of launchd messages that appear once in each: the same event twice."""
    if cclock["t0"] is None:
        return []
    seen = collections.defaultdict(list)
    for l in lines:
        m = LAUNCHD_CONSOLE.search(l.msg)
        if m and l.t is not None:
            g = l.t - cclock["t0"]
            msg = m.group(2).rstrip()
            seen[msg].append(g)
            if m.group(1):
                seen["(%s) %s" % (m.group(1), msg)].append(g)
    pairs = []
    for msg, gs in seen.items():
        ws = u["launchd"].get(msg) if u else None
        if len(gs) == 1 and ws and len(ws) == 1:
            pairs.append((gs[0], ws[0]))
    return sorted(pairs)


# -------------------------------------------------------------------------------------------------------- the frames

def read_bridge(path):
    """[(host_realtime_ms, host - guest ms)] from a TSV with host_realtime_ms and guest_ms columns."""
    rows = []
    with open(path) as f:
        head = f.readline().rstrip("\n").split("\t")
        hi, gi = head.index("host_realtime_ms"), head.index("guest_ms")
        for line in f:
            x = line.rstrip("\n").split("\t")
            if len(x) > max(hi, gi):
                h, g = float(x[hi]), float(x[gi])
                rows.append((h, h - g))
    return sorted(rows)


def _mean(path, cache):
    m = cache.get(path)
    if m is None:
        w, h, px = shots.image_read(path)
        m = cache[path] = (sum(px[0::4]) + sum(px[1::4]) + sum(px[2::4])) / (3.0 * w * h)
    return m


def frame_series(directory, label, bridge=None):
    """A screenshot series on g: its first frame, and its longest stretch of black frames (black_start, the first
    non-black frame after it, black_s)."""
    res = {"label": label, "dir": directory, "clock": None, "n": 0, "first": None, "black_start": None,
           "first_nonblack": None, "black_s": None, "note": ""}
    clock, frames = shots.series(directory)
    res["clock"], res["n"] = clock, len(frames)
    if not frames:
        res["note"] = "no frames"
        return res
    if clock == "epoch_ms" and not bridge:
        res["note"] = "epoch_ms frames need a bridge to guest time (--bridge)"
        return res
    keys = [b[0] for b in bridge or ()]

    def g_of(t):
        if clock == "guest_ms":
            return t / 1000.0
        i = bisect.bisect_left(keys, t)
        near = min((j for j in (i - 1, i) if 0 <= j < len(keys)), key=lambda j: abs(keys[j] - t))
        return (t - bridge[near][1]) / 1000.0

    cache, pts = {}, []
    for f in frames:
        try:
            black = _mean(os.path.join(directory, f.file), cache) < BLACK_MEAN
        except (OSError, ValueError):
            continue
        pts.append((g_of(f.time), black))
    pts.sort()
    if not pts:
        res["note"] = "no readable frames"
        return res
    res["first"] = round(pts[0][0], 3)
    best, i = None, 0
    while i < len(pts):
        if not pts[i][1]:
            i += 1
            continue
        j = i
        while j < len(pts) and pts[j][1]:
            j += 1
        after = pts[j][0] if j < len(pts) else None
        dur = (after if after is not None else pts[-1][0]) - pts[i][0]
        if best is None or dur > best[0]:
            best = (dur, pts[i][0], after)
        i = j
    if best:
        res["black_start"], res["black_s"] = round(best[1], 3), round(best[0], 3)
        res["first_nonblack"] = round(best[2], 3) if best[2] is not None else None
        if best[2] is None:
            res["note"] = "the series ends black"
    else:
        res["note"] = "no black frame"
    return res


def gpud_first_present(path):
    gs = []
    with open(path, errors="replace") as f:
        for line in f:
            m = GPUD_FRAME.search(line)
            if m:
                gs.append(int(m.group(1)) / 1e9)
    return (min(gs), len(gs)) if gs else (None, 0)


# ----------------------------------------------------------------------------------------------------------- the run

def read_meta(run_dir):
    meta = {}
    try:
        with open(os.path.join(run_dir, "meta.txt"), errors="replace") as f:
            for line in f:
                k, sep, v = line.rstrip("\n").partition("=")
                if sep and k not in meta:
                    meta[k] = v
    except OSError:
        pass
    return meta


def _ips_epoch(ts):
    try:
        return datetime.datetime.strptime(ts, "%Y-%m-%d %H:%M:%S.%f %z").timestamp()
    except (TypeError, ValueError):
        return None


def crash_reports(directory, clock):
    out = []
    for p in sorted(glob.glob(os.path.join(directory, "*.ips"))):
        try:
            with open(p, errors="replace") as f:
                head = json.loads(f.readline())
        except (OSError, ValueError):
            head = {}
        name = head.get("app_name") or head.get("name") or os.path.basename(p).split("-")[0]
        w = _ips_epoch(head.get("timestamp"))
        g = to_g(clock, w)[0] if clock and w is not None else None
        out.append({"process": name, "file": os.path.basename(p), "bug_type": head.get("bug_type"),
                    "g": round(g, 3) if g is not None else None})
    return sorted(out, key=lambda c: (c["g"] is None, c["g"] or 0, c["file"]))


def _open_text(path):
    return gzip.open(path, "rt", errors="replace") if path.endswith(".gz") else open(path, errors="replace")


CHAIN_SKIP = {"autologin", "desktop", "first_nonblack", "black_start", "frame_first", "first_present", "first_unlock"}


def timeline(run_dir, ulog=None, timesync=None, frames=(), gpud_log=None, window=120.0, top=5):
    """Everything this tool knows about one run, JSON-ready."""
    run_dir = os.path.abspath(run_dir)
    meta = read_meta(run_dir)
    run_id = meta.get("run_id") or os.path.basename(run_dir)
    res = {"run": run_id, "dir": run_dir, "meta": {k: meta.get(k) for k in (
        "ncpus", "golden", "boot_args", "beringia_rev", "commit", "gate", "note", "date", "xnu_rev", "linux_cpu")},
        "phases": [list(p) for p in PHASES], "events": {}, "clock": {}, "frames": [], "cpu": None, "segments": [],
        "log_window": None, "crashes": [], "sources": {}}

    cpath = next((os.path.join(run_dir, n) for n in ("console.log", "console-run.log", "trace.txt")
                  if os.path.isfile(os.path.join(run_dir, n))), None)
    lines = []
    if cpath:
        with open(cpath, errors="replace") as f:
            lines = read_console(f, run_id)
    res["sources"]["console"] = cpath
    cclock = console_clock(lines)
    res["clock"]["console"] = cclock
    cev = console_events(lines, cclock) if lines else {k: missing("没有 console.log 或 trace.txt") for k, _, _ in
                                                       CONSOLE_EVENTS}
    cpu = cpu_intervals(lines, cclock) if lines else []
    wall = launchd_wall_events(lines, cclock) if lines else {}
    res["cpu"] = cpu or None

    upath = ulog or next((os.path.join(run_dir, "macos-logs", n) for n in ("unifiedlog.jsonl.gz", "unifiedlog.jsonl")
                          if os.path.isfile(os.path.join(run_dir, "macos-logs", n))), None)
    res["sources"]["ulog"] = upath
    u = uclock = None
    if upath:
        with _open_text(upath) as f:
            u = read_ulog(f)
        tdir = timesync or os.path.join(run_dir, "macos-logs", "logarchive", "timesync")
        recs = read_timesync(tdir) if os.path.isdir(tdir) else []
        res["sources"]["timesync"] = tdir if recs else None
        pairs = launchd_pairs(lines, cclock, u)
        uclock = ulog_clock(u, timesync=recs, anchors=pairs)
        if uclock is None:
            # the last resort: launchd's first line in the log is its start in the console
            lw = u["first"].get("/sbin/launchd")
            if lw is not None and cev.get("launchd", {}).get("g") is not None:
                uclock = ulog_clock(u, anchors=[(cev["launchd"]["g"], lw)])
                uclock["note"] += "; anchored on launchd's exec and its first log line (they differ by about 1 s)"
        if uclock:
            cc = {"n": len(pairs)}
            if pairs:
                # the console prints a line after it is logged, late when the console is backlogged, never early
                r = [to_g(uclock, w)[0] - g for g, w in pairs]
                cc.update(median=round(statistics.median(r), 4), agree=sum(abs(x) <= 0.010 for x in r),
                          console_late_max=round(max(0.0, -min(r)), 4), console_early_max=round(max(0.0, max(r)), 4))
            uclock["crosscheck"] = cc
            uclock["coverage"] = {"entries": u["n"], "first_g": round(to_g(uclock, u["wmin"])[0], 3),
                                  "last_g": round(to_g(uclock, u["wmax"])[0], 3), "other_boots": u["other_boots"],
                                  "bad_lines": u["bad"]}
    res["clock"]["ulog"] = uclock
    res["clock"]["crosscheck"] = uclock["crosscheck"] if uclock else {"n": 0}

    ev = dict(cev)
    for k, _, _ in WALL_EVENTS:
        ev[k] = wall.get(k) or missing("console 里没有这行 launchd，或没有可配对的 boot task")
    for k in ("windowserver", "loginwindow"):
        ev[k + "_console"] = cev.get(k, missing(""))
    if u is not None and uclock is not None:
        uev = ulog_events(u, uclock)
        for k, v in uev.items():
            if k in ("windowserver", "loginwindow") and v["g"] is None and cev.get(k, {}).get("g") is not None:
                continue
            ev[k] = v
        if ev.get("launchd", {}).get("g") is None and uev["launchd_ulog"]["g"] is not None:
            ev["launchd"] = dict(uev["launchd_ulog"], note="console 里没有 launchd 的 exec：取统一日志的第一行")
    else:
        why = "没有统一日志（macos-logs/unifiedlog.jsonl.gz）" if u is None else "统一日志没有可用的时钟锚点"
        for k in ("autologin", "dock", "finder", "desktop"):
            ev[k] = missing(why)
        for k in ("windowserver", "loginwindow"):
            if ev[k]["g"] is None:
                ev[k] = missing(why + "，console 里也没有")

    series = []
    for d, label, bridge in frames:
        series.append(frame_series(d, label, read_bridge(bridge) if bridge else None))
    res["frames"] = series
    fn = [s for s in series if s["first_nonblack"] is not None]
    if fn:
        best = min(fn, key=lambda s: s["first_nonblack"])
        ev["first_nonblack"] = event(best["first_nonblack"], "frames:" + best["label"],
                                     "after black from %.2f (%.1f s)" % (best["black_start"], best["black_s"]))
        ev["black_start"] = event(best["black_start"], "frames:" + best["label"], "the longest black stretch")
    else:
        ev["first_nonblack"] = missing("; ".join("%s: %s" % (s["label"], s["note"]) for s in series) if series else
                                       "没有截图序列（--frames）")
    firsts = [s for s in series if s["first"] is not None]
    if firsts:
        s = min(firsts, key=lambda s: s["first"])
        ev["frame_first"] = event(s["first"], "frames:" + s["label"], "the first frame")
    if gpud_log:
        g, n = gpud_first_present(gpud_log)
        ev["first_present"] = event(g, "gpud", "the first FRAME line of %d" % n) if g is not None else \
            missing("gpud.log 里没有 FRAME 行")
    res["events"] = ev

    # the largest gaps between consecutive milestones, and what ran in them
    chain = sorted(((v["g"], k) for k, v in ev.items() if v["g"] is not None and k not in CHAIN_SKIP and
                    not k.endswith("_console")), key=lambda x: x[0])
    gtimes = {}
    if u is not None and uclock is not None:
        for proc, ws in u["times"].items():
            gtimes[proc] = sorted(to_g(uclock, w)[0] for w in ws)

    def writers(a, b):
        c = [[p, bisect.bisect_right(gs, b) - bisect.bisect_left(gs, a)] for p, gs in gtimes.items()]
        c = [x for x in c if x[1] > 0]
        c.sort(key=lambda x: (-x[1], x[0]))
        return c

    segs = []
    for (a, ka), (b, kb) in zip(chain, chain[1:]):
        if b - a <= 0:
            continue
        busy, cover = busy_between(cpu, a, b)
        w = writers(a, b)
        segs.append({"from": ka, "to": kb, "a": round(a, 3), "b": round(b, 3), "dur": round(b - a, 3), "busy": busy,
                     "busy_cover": cover, "top": w[:top] if gtimes else None,
                     "lines_per_s": round(sum(x[1] for x in w) / (b - a), 1) if gtimes else None})
    segs.sort(key=lambda s: -s["dur"])
    res["segments"] = segs
    if gtimes:
        w = writers(0.0, window)
        res["log_window"] = {"seconds": window, "total": sum(x[1] for x in w), "top": w[:15]}
    crash_dir = os.path.join(run_dir, "macos-logs", "DiagnosticReports")
    res["crashes"] = crash_reports(crash_dir, uclock) if os.path.isdir(crash_dir) else []
    return res


# ---------------------------------------------------------------------------------------------------------- output

def _fmt(e, width=8):
    if e is None or e.get("g") is None:
        return MISSING
    if e["lo"] is not None and e["hi"] is not None and e["hi"] - e["lo"] >= AMBIGUOUS:
        return "%.2f–%.2f" % (e["lo"], e["hi"])
    return "%.2f" % e["g"]


def render_text(res):
    out = []
    m = res["meta"]
    out.append("run %s  ncpus=%s  golden=%s  rev=%s  gate=%s" % (
        res["run"], m.get("ncpus"), os.path.basename(m.get("golden") or "") or None, m.get("beringia_rev"),
        m.get("gate")))
    out.append("时钟 g：guest 的 mach_absolute_time，秒（rtclock_early_init 时为 0）")
    cc = res["clock"]["console"]
    if cc["method"] == "system-event":
        out.append("  console：t0 = %.3f（printk 秒；%d 行 [System Event] 的 t - mach 的最小值，中位延迟 %.3f s）" % (
            cc["t0"], cc["n"], cc["latency_median"]))
    elif cc["method"] == "vstart":
        out.append("  console：t0 = %.3f（printk 秒；没有 [System Event] 行，取 vstart，偏早约 0.01 s）" % cc["t0"])
    elif cc["method"] == "trace":
        out.append("  console：只有 trace.txt，没有主机时间：各行取前后锚点（vstart、[System Event]、统计块）之间")
    else:
        out.append("  console：缺")
    uc = res["clock"]["ulog"]
    if uc:
        steps = "；".join("g %.3f 处日历 %+.3f s" % (s["mach"], s["adjust"]) for s in uc["steps"]) or "没有 settimeofday"
        out.append("  统一日志：%s，%d 段（%s）%s" % (uc["method"], len(uc["segments"]), steps,
                                              "；" + uc["note"] if uc["note"] else ""))
        cov = uc.get("coverage")
        if cov:
            out.append("    覆盖 g %.1f–%.1f，%d 行%s" % (cov["first_g"], cov["last_g"], cov["entries"],
                                                     "；别的 boot 的行 %s" % cov["other_boots"] if cov["other_boots"]
                                                     else ""))
        x = uc.get("crosscheck", {})
        if x.get("n"):
            out.append("    互校：launchd 的同一行在 console 和统一日志里各一次，n=%d：%d 行相差不到 10 ms；console 最多晚 %.3f s"
                       "（console 积压），最多早 %.3f s" % (x["n"], x["agree"], x["console_late_max"],
                                                     x["console_early_max"]))
        else:
            out.append("    互校：缺（没有两边各出现一次的 launchd 行）")
    else:
        out.append("  统一日志：缺" if not res["sources"].get("ulog") else "  统一日志：没有时钟锚点")
    out.append("")
    out.append("%-14s %16s %10s  %s" % ("阶段", "g (s)", "距上一阶段", "来源"))
    prev = None
    for key, label in res["phases"]:
        e = res["events"].get(key)
        if e is None or e["g"] is None:
            out.append("%-14s %s（%s）" % (label, MISSING, e["missing"] if e else ""))
            continue
        d = "%+.2f" % (e["g"] - prev) if prev is not None else ""
        src = e["source"] + (": " + e["detail"] if e["detail"] else "") + ("；" + e["note"] if e["note"] else "")
        out.append("%-14s %16s %10s  %s" % (label, _fmt(e), d, src[:110]))
        prev = e["g"]
    states = sorted(((v["g"], k[6:], v) for k, v in res["events"].items() if k.startswith("state:")),
                    key=lambda x: x[0])
    if states:
        out.append("")
        out.append("loginwindow 登录状态（KeyMilestone）：")
        for g, s, v in states:
            out.append("  %-28s %16s" % (s, _fmt(v)))
        dr = res["events"].get("desktop_ready_registered")
        out.append("  %-28s %16s" % ("(DeskTopReady received)", _fmt(dr)))
    for k, label in (("first_unlock", "launchd: Got first unlock（日历时间）"), ("frame_first", "首帧"),
                     ("first_present", "gpud 首个 PRESENT")):
        if k in res["events"]:
            out.append("%s：%s" % (label, _fmt(res["events"][k])))
    if res["frames"]:
        out.append("")
        out.append("截图序列：")
        for s in res["frames"]:
            if s["first"] is None:
                out.append("  %s：%s（%s）" % (s["label"], MISSING, s["note"]))
            else:
                out.append("  %s：%s，%d 帧，首帧 %.2f，最长黑屏 %s–%s（%s s）%s" % (
                    s["label"], s["clock"], s["n"], s["first"], s["black_start"], s["first_nonblack"] or MISSING,
                    s["black_s"], "；" + s["note"] if s["note"] else ""))
    out.append("")
    if res["cpu"]:
        out.append("hosted CPU（loader 每 %.0f s 的统计；忙 = 100 − idle）：" % (res["cpu"][0]["g1"] - res["cpu"][0]["g0"]))
        for c in res["cpu"]:
            out.append("  g %7.1f–%7.1f  忙 %5.1f%%  每 CPU %s  world switch %s/s/CPU" % (
                c["g0"], c["g1"], c["busy"], " ".join("%.0f" % x for x in c["per_cpu"]), "{:,.0f}".format(
                    c["switches"])))
    else:
        out.append("hosted CPU 忙闲：%s（console 里没有 loader 的 stats 行）" % MISSING)
    if res["segments"]:
        out.append("")
        out.append("最大的几段：")
        for i, s in enumerate(res["segments"][:5], 1):
            busy = "%s（覆盖 %.0f%%）" % ("%.0f%%" % s["busy"], s["busy_cover"] * 100) if s["busy"] is not None \
                else MISSING
            top = ", ".join("%s %d" % (p, n) for p, n in s["top"]) if s["top"] else MISSING
            out.append("  %d. %s → %s：%.2f s（g %.2f–%.2f）  CPU 忙 %s  日志 %s 行/s  %s" % (
                i, s["from"], s["to"], s["dur"], s["a"], s["b"], busy,
                s["lines_per_s"] if s["lines_per_s"] is not None else MISSING, top))
    out.append("")
    lw = res["log_window"]
    if lw:
        out.append("开机后 %.0f s 内日志行数（共 %d 行）：%s" % (lw["seconds"], lw["total"],
                                                   ", ".join("%s %d" % (p, n) for p, n in lw["top"])))
    else:
        out.append("开机后日志行数：%s（没有统一日志）" % MISSING)
    if res["crashes"]:
        c = collections.Counter(x["process"] for x in res["crashes"])
        out.append("崩溃报告 %d 份：%s" % (len(res["crashes"]), ", ".join("%s %d" % kv for kv in c.most_common())))
        for x in res["crashes"][:20]:
            out.append("  %8s  %s" % ("%.2f" % x["g"] if x["g"] is not None else MISSING, x["file"]))
    else:
        out.append("崩溃报告：0 份" if res["sources"].get("ulog") else "崩溃报告：%s（没有 macos-logs）" % MISSING)
    return "\n".join(out) + "\n"


TABLE_EXTRA = (("first_unlock", "launchd：Got first unlock（日历）"), ("state:StartedAuthCopy", "登录：开始认证"), ("state:UAULaunched", "登录：UAU 开始"),
               ("state:UAUEnded", "登录：UAU 结束"), ("state:FinderEtcLaunched", "登录：FinderEtcLaunched"),
               ("state:ContinueAfterDesktopReady", "登录：ContinueAfterDesktopReady"),
               ("desktop_ready_registered", "loginwindow 收到 DeskTopReady"), ("black_start", "黑屏开始"),
               ("first_present", "gpud 首个 PRESENT"))


def _cell(e):
    """A table cell: † marks WindowServer or loginwindow read from the console (the first line naming the process,
    later than its start), not from the unified log."""
    s = _fmt(e)
    return s + "†" if e and e.get("g") is not None and e.get("source") in ("console", "trace") and \
        ("WindowServer" in e.get("detail", "") or "loginwindow" in e.get("detail", "")) else s


def render_table(results):
    cols = [r["run"] for r in results]
    out = ["| 阶段 | " + " | ".join(cols) + " |", "|---|" + "---|" * len(cols)]
    out.append("| ncpus | " + " | ".join(str(r["meta"].get("ncpus")) for r in results) + " |")
    for key, label in list(PHASES) + list(TABLE_EXTRA):
        out.append("| %s | %s |" % (label, " | ".join(_cell(r["events"].get(key)) for r in results)))
    n = max((len(r["cpu"] or []) for r in results), default=0)
    for i in range(min(n, 6)):
        cells = []
        for r in results:
            c = (r["cpu"] or [None] * (i + 1))[i] if r["cpu"] and i < len(r["cpu"]) else None
            cells.append("%.0f%%" % c["busy"] if c else MISSING)
        span = next(((c["g0"], c["g1"]) for r in results if r["cpu"] and i < len(r["cpu"]) for c in [r["cpu"][i]]),
                    (0, 0))
        out.append("| CPU 忙 g %.0f–%.0f | %s |" % (span[0], span[1], " | ".join(cells)))
    out.append("")
    out.append("g：guest 的 mach_absolute_time（秒）。缺：没有来源。a–b：只知道在这两个时刻之间（trace.txt 的锚点），或日历回拨的"
               "两种读法。†：console 里第一次提到这个进程的行，晚于它启动。")
    return "\n".join(out) + "\n"


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("run_dir", nargs="?")
    ap.add_argument("--ulog", help="unifiedlog.jsonl(.gz), when it is not in RUN_DIR/macos-logs")
    ap.add_argument("--timesync", help="the logarchive's timesync directory")
    ap.add_argument("--frames", action="append", default=[], help="a screenshot directory, DIR or DIR:LABEL")
    ap.add_argument("--bridge", help="TSV with host_realtime_ms and guest_ms, for epoch_ms frames")
    ap.add_argument("--gpud-log", help="beringia-gpud's log (FRAME lines)")
    ap.add_argument("--window", type=float, default=120.0, help="log lines per process in the first N s (120)")
    ap.add_argument("--json", action="store_true", help="the result as JSON")
    ap.add_argument("--table", nargs="+", metavar="RESULT.json", help="a Markdown table of --json results")
    a = ap.parse_args(argv)
    if a.table:
        results = []
        for p in a.table:
            with open(p) as f:
                results.append(json.load(f))
        sys.stdout.write(render_table(results))
        return 0
    if not a.run_dir:
        ap.error("RUN_DIR or --table")
    frames = []
    for spec in a.frames:
        d, label = spec, os.path.basename(os.path.normpath(spec))
        if ":" in spec and "/" not in spec.rsplit(":", 1)[1]:
            d, label = spec.rsplit(":", 1)
        frames.append((d, label, a.bridge))
    res = timeline(a.run_dir, ulog=a.ulog, timesync=a.timesync, frames=frames, gpud_log=a.gpud_log, window=a.window)
    if a.json:
        json.dump(res, sys.stdout, ensure_ascii=False, indent=1)
        sys.stdout.write("\n")
    else:
        sys.stdout.write(render_text(res))
    return 0


if __name__ == "__main__":
    sys.exit(main())
