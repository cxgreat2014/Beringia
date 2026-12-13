#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
# Parse one display acceptance run's evidence directory into a rates dict.
#
#   python3 -I tools/debug/rates.py EVIDENCE_DIR [--json]
#
# Reads probe1.log (phase A), probe2.log (phase B), gpud's log (gpud-TAG.log, scripts/lib/display.sh; gpud.log before
# 2026-12-13) and the desktop window's (windows-TAG.log; the WSLg viewer's viewer.log before) when they are present, and
# reports the capture-probe rates, the guest present count, the window's rate and the gpud display budget. A missing file
# leaves its fields None and the command still exits 0. Standard library only.
import argparse
import json
import pathlib
import re

# capture-probe: pid=... seconds=60 fps=120
_HEADER_RE = re.compile(r"seconds=(\d+) fps=(\d+)")
# capture-probe: t=1755000001s fps=13.4 frames=807 ... (one line per reporting interval)
_SERIES_RE = re.compile(r"capture-probe: t=[\d.]+s fps=([\d.]+)")
# capture-probe: startCapture timed out / shareable content failed: ...
_START_ERROR_RE = re.compile(r"capture-probe: (shareable content .*|startCapture .*)")
# Key order is the order capture-probe.m prints its SUMMARY line.
_SUMMARY_KEYS = ("frames", "complete", "idle", "blank", "started", "stopped", "other",
                 "seed_changes", "no_surface", "lock_failed", "avg_fps", "best_fps",
                 "last_dirty", "stoppedWithError")
_SUMMARY_FLOATS = {"avg_fps", "best_fps"}
_SUMMARY_RE = re.compile(
    r"capture-probe: SUMMARY frames=(\d+) complete=(\d+) idle=(\d+) blank=(\d+) "
    r"started=(\d+) stopped=(\d+) other=(\d+) seed_changes=(\d+) "
    r"no_surface=(\d+) lock_failed=(\d+) avg_fps=([\d.]+) best_fps=([\d.]+) "
    r"last_dirty=(-?\d+) stoppedWithError=(\d+)")
# [683467] ring 1 (display): 5523 sent, ...
_GPUD_RING_RE = re.compile(r"ring 1 \(display\): (\d+) sent")
# [683467] BUDGET display_process n=11 mean=1.275 ms ...
_GPUD_BUDGET_RE = re.compile(r"BUDGET display_process n=\d+ mean=([\d.]+) ms")
# [683467] BUDGET readback n=120 mean=8.734 ms ... (pid and n are used to pick the serving process)
_GPUD_READBACK_RE = re.compile(r"(?:\[(\d+)\] )?BUDGET readback n=(\d+) mean=([\d.]+) ms")
# beringia-windows: 2531 frames in 66.0 s: 38.3 fps (crates/windows/src/fps.rs); the WSLg viewer's before it:
# beringia-viewer: 6492 frames in 1009.2 s: 6.4 fps; ...
_WINDOW_RE = re.compile(r"(\d+) frames in ([\d.]+) s: ([\d.]+) fps")


def parse_probe(text):
    """Capture-probe log -> header seconds, SUMMARY, start error and the per-interval fps series."""
    header = _HEADER_RE.search(text)
    summary = None
    m = _SUMMARY_RE.search(text)
    if m:
        summary = {}
        for key, value in zip(_SUMMARY_KEYS, m.groups()):
            summary[key] = float(value) if key in _SUMMARY_FLOATS else int(value)
    error = _START_ERROR_RE.search(text)
    return {
        "seconds": int(header.group(1)) if header else None,
        "summary": summary,
        "start_error": error.group(1).strip() if error else None,
        "fps_series": [float(v) for v in _SERIES_RE.findall(text)],
    }


def parse_gpud(text):
    """gpud log -> the last display-ring sent count, the display_process mean and the plain readback
    mean of the serving process with the most readback samples (budget lines are per pid and reset
    every window, so the last line alone can come from an arbitrary process)."""
    presents = _GPUD_RING_RE.findall(text)
    means = _GPUD_BUDGET_RE.findall(text)
    by_pid = {}
    for pid, n, mean in _GPUD_READBACK_RE.findall(text):
        by_pid.setdefault(pid, []).append((int(n), float(mean)))
    readback = None
    if by_pid:
        best = max(by_pid, key=lambda pid: sum(n for n, _ in by_pid[pid]))
        windows = by_pid[best]
        total = sum(n for n, _ in windows)
        readback = sum(n * mean for n, mean in windows) / total if total else None
    return {
        "display_presents": int(presents[-1]) if presents else None,
        "display_process_ms": float(means[-1]) if means else None,
        "readback_ms": readback,
    }


def parse_window(text):
    """The window's log -> its final frames / seconds / fps line, or None when it never printed one."""
    found = _WINDOW_RE.findall(text)
    if not found:
        return None
    frames, seconds, fps = found[-1]
    return {"frames": int(frames), "seconds": float(seconds), "fps": float(fps)}


def _read(path):
    try:
        return path.read_text(errors="replace")
    except OSError:
        return None


def _elapsed(summary):
    """Seconds the probe actually ran for, from its own frames and average rate."""
    if summary["avg_fps"] <= 0:
        return None
    elapsed = summary["frames"] / summary["avg_fps"]
    return elapsed if elapsed > 0 else None


def _probe_rate(probe):
    """Frames that made progress (frames - idle) per second, or None without a SUMMARY."""
    if not probe or not probe["summary"]:
        return None
    summary = probe["summary"]
    elapsed = _elapsed(summary)
    if elapsed is None:
        return None
    return (summary["frames"] - summary["idle"]) / elapsed


def _seed_rate(summary):
    """Captured seed changes per second, or None without a SUMMARY."""
    if not summary:
        return None
    elapsed = _elapsed(summary)
    if elapsed is None:
        return None
    return summary["seed_changes"] / elapsed


def _presents_rate(presents, window, probe_a, probe_b):
    """Guest display presents per second and the basis it was measured over.

    The window's own seconds are the most direct span; without them the measured
    phase-B elapsed (frames / avg_fps) is used, then phase A. No presents or no
    span leaves (None, None).
    """
    if presents is None:
        return None, None
    if window is not None and window["seconds"] > 0:
        return presents / window["seconds"], "window"
    for basis, probe in (("probe_b", probe_b), ("probe_a", probe_a)):
        if probe and probe["summary"]:
            elapsed = _elapsed(probe["summary"])
            if elapsed is not None:
                return presents / elapsed, basis
    return None, None


def _log(evidence_dir, names):
    """The first of the files `names` (globs) in the directory that can be read."""
    for name in names:
        for path in sorted(evidence_dir.glob(name)):
            text = _read(path)
            if text is not None:
                return text
    return None


def rates(evidence_dir):
    """Read an evidence directory into {probe_a, probe_b, gpud, window, derived}.

    Missing probe1.log/probe2.log/window logs give None; gpud stays a dict with None fields so a
    caller can read display_presents unconditionally.
    """
    evidence_dir = pathlib.Path(evidence_dir)

    def probe(name):
        text = _read(evidence_dir / name)
        return parse_probe(text) if text is not None else None

    probe_a = probe("probe1.log")
    probe_b = probe("probe2.log")
    gpud_text = _log(evidence_dir, ("gpud-*.log", "gpud.log"))
    window_text = _log(evidence_dir, ("windows-*.log", "viewer.log"))
    gpud = parse_gpud(gpud_text if gpud_text is not None else "")
    window = parse_window(window_text) if window_text is not None else None
    presents_per_s, presents_basis = _presents_rate(
        gpud["display_presents"], window, probe_a, probe_b)
    # One seed-change rate for the run: the measured phase B, falling back to phase A when B did not
    # produce a SUMMARY (a phase A timeout leaves only what B recorded).
    seed_probe = probe_b if probe_b and probe_b["summary"] else probe_a
    return {
        "probe_a": probe_a,
        "probe_b": probe_b,
        "gpud": gpud,
        "window": window,
        "derived": {
            "probe_a_rate": _probe_rate(probe_a),
            "probe_b_rate": _probe_rate(probe_b),
            "seed_changes_per_s": _seed_rate(seed_probe["summary"]) if seed_probe else None,
            "display_presents_per_s": presents_per_s,
            "presents_basis": presents_basis,
        },
    }


def _probe_line(label, probe, rate):
    if probe is None:
        return "%s: missing" % label
    if rate is None:
        return "%s: %s" % (label, probe["start_error"] or "no SUMMARY")
    s = probe["summary"]
    return ("%s: %.1f/s frames=%d idle=%d avg_fps=%.1f seed_changes=%d seconds=%s"
            % (label, rate, s["frames"], s["idle"], s["avg_fps"], s["seed_changes"],
               "missing" if probe["seconds"] is None else probe["seconds"]))


def main(argv=None):
    parser = argparse.ArgumentParser(description="Print the rates a display acceptance run's evidence records.")
    parser.add_argument("evidence_dir", type=pathlib.Path, help="run evidence directory")
    parser.add_argument("--json", action="store_true", help="print the whole dict as JSON")
    args = parser.parse_args(argv)
    r = rates(args.evidence_dir)
    if args.json:
        print(json.dumps(r, indent=2, sort_keys=True))
        return 0
    derived = r["derived"]
    print(_probe_line("probe A", r["probe_a"], derived["probe_a_rate"]))
    print(_probe_line("probe B", r["probe_b"], derived["probe_b_rate"]))
    seed = derived["seed_changes_per_s"]
    print("seed_changes: %s" % ("missing" if seed is None else "%.1f/s" % seed))
    gpud = r["gpud"]
    presents = gpud["display_presents"]
    if presents is not None and derived["display_presents_per_s"] is not None:
        print("guest presents: %d (%.1f/s over %s)"
              % (presents, derived["display_presents_per_s"], derived["presents_basis"]))
    else:
        print("guest presents: %s" % ("missing" if presents is None else presents))
    print("gpud display_process: %s" % ("missing" if gpud["display_process_ms"] is None
                                        else "%.3f ms" % gpud["display_process_ms"]))
    window = r["window"]
    print("window: %s" % ("missing" if window is None
                          else "%.1f fps (%d frames in %.1f s)"
                          % (window["fps"], window["frames"], window["seconds"])))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
