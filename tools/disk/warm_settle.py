#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Has a booted macOS settled? Reads the loader's per-CPU lines (native/linux/loader/cpustats.c, one per hosted CPU every
stats_secs), from a run's trace.txt or the kernel log:

    xnu: cpu 2: 30.0 s, idle 92.4% (412/s), timer 1150/s, ipi 38/s, irq 152/s, yield 0/s, other 9/s

    warm_settle.py [--min-idle PCT] [--windows N] [FILE]      (FILE default: stdin)

A window is one line of every hosted CPU that reported in it (the lines of one interval follow each other; a CPU's
second line starts the next window). Settled: the last N windows (default 2) each have every CPU at or above PCT idle
(default 85). Exit 0 when settled, 1 when not (or with fewer than N windows), 2 when FILE cannot be read; prints every window's lowest and highest
idle share, so that a build that gives up can say what it saw. tools/disk/warm-golden.sh waits on this before it seals
the golden image: the first boot's work must not be left for every run to finish (docs/research/
2026-12-08-first-login-black-screen.md, section 6: 0% idle from 60 to 210 s, 41-46% at 390 s)."""
import argparse
import re
import sys

LINE = re.compile(r"xnu: cpu (\d+): [0-9.]+ s, idle ([0-9.]+)%")


def windows(lines):
    """[{cpu: idle}, ...] in order."""
    out, cur = [], {}
    for line in lines:
        m = LINE.search(line)
        if not m:
            continue
        cpu, idle = int(m.group(1)), float(m.group(2))
        if cpu in cur:
            out.append(cur)
            cur = {}
        cur[cpu] = idle
    if cur:
        out.append(cur)
    return out


def settled(wins, min_idle, count):
    """The last COUNT windows all have every CPU at or above MIN_IDLE. A window with fewer CPUs than the widest one
    seen is incomplete (the log was read mid-interval) and is not judged."""
    if not wins:
        return False
    width = max(len(w) for w in wins)
    full = [w for w in wins if len(w) == width]
    if len(full) < count:
        return False
    return all(min(w.values()) >= min_idle for w in full[-count:])


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--min-idle", type=float, default=85.0)
    p.add_argument("--windows", type=int, default=2)
    p.add_argument("file", nargs="?")
    a = p.parse_args()
    if a.windows < 1:
        p.error("--windows must be at least 1")
    try:
        f = open(a.file, errors="replace") if a.file else sys.stdin
    except OSError as e:
        print("warm_settle: %s" % e, file=sys.stderr)
        return 2
    wins = windows(f)
    for i, w in enumerate(wins):
        print("window %d: %d CPUs, idle %.1f-%.1f%%" % (i + 1, len(w), min(w.values()), max(w.values())))
    ok = settled(wins, a.min_idle, a.windows)
    print("settled" if ok else "not settled (wanted the last %d windows at %.0f%% idle or more)" % (a.windows, a.min_idle))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
