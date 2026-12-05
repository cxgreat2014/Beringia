#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Acceptance gate for the zero-copy direct-write (Z1) experiment.

    python3 -I tests/gpu/display_write_check.py --evidence DIR [--min-fps 7.0]

The experiment replaces the guest IOSurface readback with a daemon write into the guest
pages and uses the PRESENT answer as the reuse ACK. Its evidence must show a clean display
ring (no unknown / dropped / seq gaps), a nonzero pending_shown (the ACK path was actually
exercised), a viewer rate at least the baseline, and no recorded noise/stale marker (the
operator records a visual failure by creating noise.txt or stale.txt in the evidence dir).
A missing file is a PENDING reason naming it, never an exception. Exit 0 on PASS, 2 on
PENDING. Standard library only.
"""
import argparse
import pathlib
import re

# [1] ring 1 (display): 2105 sent, 2105 answers, 2105 shown, 0 unknown, 0 dropped, 0 bad, 0 seq_gaps, ...
_RING_RE = re.compile(
    r"ring \d+ \(display\): (\d+) sent, (\d+) answers, (\d+) shown, (\d+) unknown, "
    r"(\d+) dropped, (\d+) bad, (\d+) seq_gaps")
# pending_shown 3216 (the ring line) or pending_shown=3216 (the T5/T6 records)
_PENDING_RE = re.compile(r"pending_shown\s*=?\s*(\d+)")
# beringia-viewer: 2375 frames in 322.9 s: 7.4 fps; ...
_VIEWER_RE = re.compile(r"([\d.]+) fps")
MIN_FPS = 7.0
_MARKERS = ("noise.txt", "stale.txt")


def _read(path):
    """File text, or None when it is missing or unreadable."""
    try:
        return path.read_text(errors="replace")
    except OSError:
        return None


def check(evidence_dir, min_fps=MIN_FPS):
    """Evidence directory -> ("PASS", []) or ("PENDING", reasons)."""
    evidence_dir = pathlib.Path(evidence_dir)
    reasons = []
    gpud = _read(evidence_dir / "gpud.log")
    ring = None
    if gpud:
        for line in gpud.splitlines():
            match = _RING_RE.search(line)
            if match:
                ring = match
    if ring is None:
        reasons.append("gpud.log: no display ring line")
    else:
        sent, answers, shown, unknown, dropped, bad, gaps = (int(v) for v in ring.groups())
        if unknown:
            reasons.append("ring: unknown=%d" % unknown)
        if dropped:
            reasons.append("ring: dropped=%d" % dropped)
        if gaps:
            reasons.append("ring: seq_gaps=%d" % gaps)
    pending = _PENDING_RE.search(gpud or "")
    if not pending or int(pending.group(1)) <= 0:
        reasons.append("pending_shown is 0 (the ACK path was not exercised)")
    viewer = _read(evidence_dir / "viewer.log")
    rate = _VIEWER_RE.search(viewer or "")
    if rate is None:
        reasons.append("viewer.log: no fps line")
    elif float(rate.group(1)) < min_fps:
        reasons.append("viewer %.1f fps below %.1f" % (float(rate.group(1)), min_fps))
    for name in _MARKERS:
        if (evidence_dir / name).exists():
            reasons.append("%s recorded" % name)
    return ("PASS" if not reasons else "PENDING"), reasons


def main(argv=None):
    parser = argparse.ArgumentParser(description="check a Z1 direct-write run's evidence")
    parser.add_argument("--evidence", required=True, type=pathlib.Path)
    parser.add_argument("--min-fps", type=float, default=MIN_FPS)
    args = parser.parse_args(argv)
    verdict, reasons = check(args.evidence, args.min_fps)
    print(verdict)
    for reason in reasons:
        print(reason)
    return 0 if verdict == "PASS" else 2


if __name__ == "__main__":
    raise SystemExit(main())
