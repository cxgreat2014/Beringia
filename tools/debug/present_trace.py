#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Trace the guest display pipe's present rate and the display ring's frame timing.

    present_trace.py FILE [--json]

FILE is a kernel console log (the kext's BeringiaDisplayPipe lines) or any text that
contains them; the gpud FRAME lines may be in the same file or in a gpud log. Lines
are read one at a time, so a multi-gigabyte console never has to fit in memory.
"""
import argparse
import json
import pathlib
import re
import statistics

KEXT_RE = re.compile(
    r"BeringiaDisplayPipe: (\d+) ms: (\d+) presents \(([\d.]+)/s\), (\d+) copied, "
    r"(\d+) sent, (\d+) surface changes; (\d+) in all; display ring open: (\d+) sent, "
    r"(\d+) not sent \(full\), (\d+) answers: (\d+) shown, (\d+) unknown surfaces, (\d+) dropped")
FRAME_RE = re.compile(
    r"\[(\d+)\] FRAME ring=(\d+) seq=(\d+) sid=(\d+) seed=\S+ "
    r"guest_ns=(\d+) recv_ns=(\d+) done_ns=(\d+)")


def _window(match):
    values = [int(match.group(i)) for i in (1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13)]
    return {
        "ms": values[0],
        "presents": values[1],
        "rate": float(match.group(3)),
        "copied": values[2],
        "sent": values[3],
        "switches": values[4],
        "total": values[5],
        "ring_sent": values[6],
        "ring_full": values[7],
        "answers": values[8],
        "shown": values[9],
        "unknown": values[10],
        "dropped": values[11],
    }


def _frame(match):
    return {
        "ring": int(match.group(2)),
        "seq": int(match.group(3)),
        "sid": int(match.group(4)),
        "guest_ns": int(match.group(5)),
        "recv_ns": int(match.group(6)),
        "done_ns": int(match.group(7)),
    }


def _kext_result(windows):
    rates = [w["rate"] for w in windows]
    return {
        "windows": windows,
        "rates": rates,
        "median_rate": statistics.median(rates) if rates else None,
        "max_rate": max(rates) if rates else None,
    }


def _percentiles(values, scale):
    values = [v / scale for v in values]
    if not values:
        return {"p50": None, "p95": None, "max": None}
    ordered = sorted(values)
    n = len(ordered)
    return {
        "p50": ordered[min(n - 1, round(0.50 * (n - 1)))],
        "p95": ordered[min(n - 1, round(0.95 * (n - 1)))],
        "max": ordered[-1],
    }


def _frames_result(frames):
    intervals = [b["guest_ns"] - a["guest_ns"] for a, b in zip(frames, frames[1:])]
    latencies = [f["done_ns"] - f["recv_ns"] for f in frames]
    surfaces = {}
    transitions = []
    for f in frames:
        key = str(f["sid"])
        s = surfaces.get(key)
        if s is None:
            surfaces[key] = {"n": 1, "first_guest_ns": f["guest_ns"], "last_guest_ns": f["guest_ns"],
                             "first_recv_ns": f["recv_ns"], "last_recv_ns": f["recv_ns"]}
        else:
            s["n"] += 1
            s["last_guest_ns"] = f["guest_ns"]
            s["last_recv_ns"] = f["recv_ns"]
        if not transitions or transitions[-1]["sid"] != f["sid"]:
            transitions.append({"sid": f["sid"], "guest_ns": f["guest_ns"], "recv_ns": f["recv_ns"]})
    return {
        "frames": frames,
        "surfaces": surfaces,
        "transitions": transitions,
        "guest_interval_ms": _percentiles(intervals, 1e6),
        "host_latency_ms": _percentiles(latencies, 1e6),
    }


def parse_kext(text):
    return _kext_result([_window(m) for m in map(KEXT_RE.search, text.splitlines()) if m])


def parse_frames(text):
    return _frames_result([_frame(m) for m in map(FRAME_RE.search, text.splitlines()) if m])


def summary(path):
    windows, frames = [], []
    with open(path, "r", encoding="utf-8", errors="replace") as f:
        for line in f:
            match = KEXT_RE.search(line)
            if match:
                windows.append(_window(match))
                continue
            match = FRAME_RE.search(line)
            if match:
                frames.append(_frame(match))
    return {"kext": _kext_result(windows), "frames": _frames_result(frames)}


def main(argv=None):
    parser = argparse.ArgumentParser(description="trace the guest pipe's present rate")
    parser.add_argument("file", type=pathlib.Path)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    result = summary(args.file)
    if args.json:
        print(json.dumps(result, indent=1, sort_keys=True))
        return 0
    kext, frames = result["kext"], result["frames"]["guest_interval_ms"]
    median = "n/a" if kext["median_rate"] is None else "%.1f" % kext["median_rate"]
    maximum = "n/a" if kext["max_rate"] is None else "%.1f" % kext["max_rate"]
    p50 = "n/a" if frames["p50"] is None else "%.1f" % frames["p50"]
    host = result["frames"]["host_latency_ms"]["p50"]
    host = "n/a" if host is None else "%.1f" % host
    print("kext presents: median %s/s max %s/s (%d windows); "
          "frames: guest interval p50 %s ms, host latency p50 %s ms"
          % (median, maximum, len(kext["windows"]), p50, host))
    surf = result["frames"]["surfaces"]
    if surf:
        print("surfaces: " + ", ".join("sid %s n=%d" % (key, surf[key]["n"])
                                        for key in sorted(surf, key=int)))
    for t in result["frames"]["transitions"]:
        print("transition sid %d at guest %.1f s (recv %.1f s)"
              % (t["sid"], t["guest_ns"] / 1e9, t["recv_ns"] / 1e9))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
