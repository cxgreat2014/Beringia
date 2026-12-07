#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""
hcstats.py: what a host call costs, from a run's trace.txt: XNU's round trips (hosted patch 0063, boot-arg
beringia_hcstats=1: "BERINGIA hc N KIND: ...") against the loader's handling of the same calls (beringia_xnu.ko
stats_timing=1: "xnu: handling, all CPUs, ..."), per kind, over every interval of the run or a range of them.

    tools/perf/hcstats.py RUN_DIR [FIRST [LAST]]       intervals counted from 1, 30 s each (stats_secs)

Columns: calls (all CPUs), XNU's round trip and the loader's handling (means of the calls, and the calls' median
interval by interval, bucket floors, in ns), and their difference: the world switch out and back, with whatever the
host does around the handler (the state check, the FPU). The two sides' intervals are not aligned in time (each
starts its own clock), so a range is only approximately the same stretch of the run on both.
"""
import os
import re
import sys

XNU = re.compile(r"BERINGIA hc (\d+) (\w+): (\d+) calls, mean (\d+) ns, p50 (\d+), p90 (\d+), p99 (\d+)")
LDR = re.compile(r"xnu: handling, all CPUs, [\d.]+ s: (.*)")
LDR_KIND = re.compile(r"(\w+) (\d+) calls mean (\d+) ns p50 (\d+) p90 (\d+) p99 (\d+)")


def main(argv):
    if not argv:
        print(__doc__.strip())
        return 2
    trace = os.path.join(argv[0], "trace.txt")
    first = int(argv[1]) if len(argv) > 1 else 1
    last = int(argv[2]) if len(argv) > 2 else 10 ** 9
    xnu, ldr = {}, {}
    ldr_ix = 0
    with open(trace, errors="replace") as f:
        for line in f:
            m = XNU.search(line)
            if m:
                ix, kind = int(m.group(1)), m.group(2)
                if first <= ix <= last:
                    n, mean, p50 = int(m.group(3)), int(m.group(4)), int(m.group(5))
                    a = xnu.setdefault(kind, [0, 0, []])
                    a[0] += n
                    a[1] += n * mean
                    a[2].append(p50)
                continue
            m = LDR.search(line)
            if m:
                ldr_ix += 1
                if not first <= ldr_ix <= last:
                    continue
                for k in m.group(1).split("; "):
                    km = LDR_KIND.match(k)
                    if km:
                        n, mean, p50 = int(km.group(2)), int(km.group(3)), int(km.group(4))
                        a = ldr.setdefault(km.group(1), [0, 0, []])
                        a[0] += n
                        a[1] += n * mean
                        a[2].append(p50)
    if not xnu and not ldr:
        print("no host-call statistics in %s (beringia_hcstats=1, stats_timing=1)" % trace)
        return 1

    def med(v):
        v = sorted(v)
        return v[len(v) // 2] if v else 0

    print("| kind | calls (XNU) | XNU round trip, mean / median ns | loader handling, mean / median ns | "
          "switch and the rest, mean ns |")
    print("|---|---|---|---|---|")
    for kind in sorted(set(xnu) | set(ldr), key=lambda k: -(xnu.get(k, [0])[0])):
        x, l = xnu.get(kind), ldr.get(kind)
        xm = x[1] / x[0] if x and x[0] else None
        lm = l[1] / l[0] if l and l[0] else None
        print("| %s | %s | %s | %s | %s |" % (
            kind, x[0] if x else "-",
            "%.0f / %d" % (xm, med(x[2])) if xm is not None else "-",
            "%.0f / %d" % (lm, med(l[2])) if lm is not None else "-",
            "%.0f" % (xm - lm) if xm is not None and lm is not None and kind != "idle" else "-"))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
