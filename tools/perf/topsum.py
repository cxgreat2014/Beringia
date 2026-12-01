#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""
topsum.py: the processes that kept the hosted CPUs busy, from tools/perf/macos-top.sh's log.

    tools/perf/topsum.py LOG [N]

LOG is the probe's /var/tmp/LABEL.log copied out of the run's image (tools/debug/run-files.sh). Prints, for each top
sample after the first (which has no CPU deltas), the machine's user/sys/idle shares and the N (default 6) busiest
processes, then each process's mean %CPU over the samples (100% is one CPU).
"""
import collections
import re
import sys


def samples(text):
    for chunk in text.split("Processes:")[1:]:
        load = re.search(r"CPU usage: ([\d.]+)% user, ([\d.]+)% sys, ([\d.]+)% idle", chunk)
        procs = collections.Counter()
        table = False
        for line in chunk.splitlines():
            t = line.split()
            if t[:2] == ["PID", "COMMAND"]:
                table = True
                continue
            # PID COMMAND... %CPU TIME #TH STATE: the command may have spaces, so the rest is taken from the right
            if table and len(t) >= 6 and t[0].isdigit():
                try:
                    procs[" ".join(t[1:-4])] += float(t[-4])
                except ValueError:
                    pass
        yield (load.groups() if load else ("?", "?", "?")), procs


def main(argv):
    if not argv:
        print(__doc__.strip())
        return 2
    n = int(argv[1]) if len(argv) > 1 else 6
    with open(argv[0], errors="replace") as f:
        all_samples = list(samples(f.read()))[1:]
    total = collections.Counter()
    for i, (load, procs) in enumerate(all_samples, 1):
        total.update(procs)
        busiest = ", ".join("%s %.0f" % kv for kv in procs.most_common(n))
        print("%2d  user %s%% sys %s%% idle %s%%: %s" % (i, load[0], load[1], load[2], busiest))
    if all_samples:
        print("mean %CPU: " + ", ".join("%s %.0f" % (k, v / len(all_samples)) for k, v in total.most_common(12)))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
