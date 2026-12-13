#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Acceptance gate for the zero-copy direct-write (Z1) experiment.

    python3 -I tests/gpu/display_write_check.py --evidence DIR [--min-fps 11.1] [--injected]

The normal gate: the display ring shows no unknown / dropped / seq gaps, a nonzero
pending_shown (the ACK path was exercised), a window rate at least 1.5x the measured
7.4 fps baseline, and no recorded noise/stale marker (the operator records a visual
failure by creating noise.txt or stale.txt in the evidence dir).

--injected is for the 50/500 ms delay runs: they must drop frames (dropped or
pending_dropped above zero) and must not record noise/stale; the window-rate and
pending_shown rules do not apply, because a stalled pipeline is the point of the run.

A missing or unreadable file is a PENDING reason naming it, never an exception. The
pending counters are cumulative and are printed from the first present on, so every
value is taken from the **last** match in the log. Exit 0 on PASS, 2 on PENDING.
Standard library only.
"""
import argparse
import pathlib
import re

# [1] ring 1 (display): 2105 sent, 2105 answers, 2105 shown, 0 unknown, 0 dropped, 0 bad, 0 seq_gaps, ...
_RING_RE = re.compile(
    r"ring \d+ \(display\): (\d+) sent, (\d+) answers, (\d+) shown, (\d+) unknown, "
    r"(\d+) dropped, (\d+) bad, (\d+) seq_gaps")
# pending_shown 3216 (the ring line) or pending_shown=3216 (FRAME lines and the T5/T6 records)
_PENDING_RE = re.compile(r"pending_shown\s*=?\s*(\d+)")
_PENDING_DROPPED_RE = re.compile(r"pending_dropped\s*=?\s*(\d+)")
# the window's last line (crates/windows/src/fps.rs): beringia-windows: 2531 frames in 66.0 s: 38.3 fps; an older run's
# WSLg viewer: beringia-viewer: 2375 frames in 322.9 s: 12.0 fps; ...
_WINDOW_RE = re.compile(r"frames in [\d.]+ s: ([\d.]+) fps")
# 1.5x the measured 7.4 fps baseline (docs/research/2026-12-06-zero-copy-protocol.md).
MIN_FPS = 11.1
_MARKERS = ("noise.txt", "stale.txt")


def _read(path):
    """File text, or None when it is missing or unreadable."""
    try:
        return path.read_text(errors="replace")
    except OSError:
        return None


def _log(evidence_dir, names):
    """The first of the files `names` (globs) in the directory that can be read: gpud-TAG.log and windows-TAG.log
    (scripts/lib/display.sh), gpud.log and viewer.log in an older run's evidence."""
    for name in names:
        for path in sorted(evidence_dir.glob(name)):
            text = _read(path)
            if text is not None:
                return text
    return None


def _last_int(pattern, text):
    """The last integer a pattern matches in the text, or None."""
    matches = pattern.findall(text or "")
    return int(matches[-1]) if matches else None


def check(evidence_dir, min_fps=MIN_FPS, injected=False):
    """Evidence directory -> ("PASS", []) or ("PENDING", reasons)."""
    evidence_dir = pathlib.Path(evidence_dir)
    reasons = []
    gpud = _log(evidence_dir, ("gpud-*.log", "gpud.log"))
    ring = None
    if gpud:
        for line in gpud.splitlines():
            match = _RING_RE.search(line)
            if match:
                ring = match
    if ring is None:
        reasons.append("gpud's log: no display ring line")
    else:
        sent, answers, shown, unknown, dropped, bad, gaps = (int(v) for v in ring.groups())
        if unknown:
            reasons.append("ring: unknown=%d" % unknown)
        if gaps:
            reasons.append("ring: seq_gaps=%d" % gaps)
        if injected:
            pending_dropped = _last_int(_PENDING_DROPPED_RE, gpud) or 0
            if dropped <= 0 and pending_dropped <= 0:
                reasons.append("injected run: no dropped frame (the delay path was not exercised)")
        else:
            if dropped:
                reasons.append("ring: dropped=%d" % dropped)
            if not (_last_int(_PENDING_RE, gpud) or 0):
                reasons.append("pending_shown is 0 (the ACK path was not exercised)")
    if not injected:
        window = _log(evidence_dir, ("windows-*.log", "viewer.log"))
        found = _WINDOW_RE.findall(window or "")
        if not found:
            reasons.append("the window's log: no frame-count line")
        elif float(found[-1]) < min_fps:
            reasons.append("window %.1f fps below %.1f" % (float(found[-1]), min_fps))
    for name in _MARKERS:
        if (evidence_dir / name).exists():
            reasons.append("%s recorded" % name)
    return ("PASS" if not reasons else "PENDING"), reasons


def main(argv=None):
    parser = argparse.ArgumentParser(description="check a Z1 direct-write run's evidence")
    parser.add_argument("--evidence", required=True, type=pathlib.Path)
    parser.add_argument("--min-fps", type=float, default=MIN_FPS)
    parser.add_argument("--injected", action="store_true",
                        help="judge a 50/500 ms delay run (drops required; no fps rule)")
    args = parser.parse_args(argv)
    verdict, reasons = check(args.evidence, args.min_fps, args.injected)
    print(verdict)
    for reason in reasons:
        print(reason)
    return 0 if verdict == "PASS" else 2


if __name__ == "__main__":
    raise SystemExit(main())
