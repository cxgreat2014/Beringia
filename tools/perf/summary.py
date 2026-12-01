#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""
summary.py: tools/perf's numbers from one or more run directories side by side, as a Markdown table.

    tools/perf/summary.py RUN_DIR [RUN_DIR...]

Each run directory's perf/perf.jsonl (tools/perf/fbperf.sh) holds one record per measurement. Rows are the labels;
when every label of a run starts with the same PREFIX- (tools/perf/chrome-set.sh PREFIX), that prefix is dropped so
that runs line up, otherwise the full labels are kept (two prefixes in one run never collide). Columns are the runs. A
rate cell is "estimated/s (updates-changed looks), hosted CPUs busy %" (records older than the estimate:
"updates/s (changed looks)"); a latency cell is "median / p90 ms".
"""
import json
import os
import sys


def load(run_dir):
    path = os.path.join(run_dir, "perf", "perf.jsonl")
    records = []
    with open(path) as f:
        for line in f:
            line = line.strip()
            if line:
                records.append(json.loads(line))
    labels = [r.get("label", "") for r in records]
    prefixes = {lb.split("-", 1)[0] for lb in labels if "-" in lb}
    strip = len(prefixes) == 1 and all("-" in lb for lb in labels)
    keyed = {}
    for r, lb in zip(records, labels):
        keyed[lb.split("-", 1)[1] if strip else lb] = r     # a label measured twice: the later one
    return keyed


def cell(r):
    if r is None:
        return ""
    if r.get("mode") == "latency":
        d = r.get("latency_ms", {})
        if d.get("median") is None:
            return "no change"
        t = " (%d timed out)" % r["timeouts"] if r.get("timeouts") else ""
        return "%.1f / %.1f ms%s" % (d["median"], d["p90"], t)
    busy = r.get("hosted_busy_mean_pct")
    b = ", CPUs %.0f%%" % busy if busy is not None else ""
    if "est_fps" in r:
        return "%.1f/s (%.1f-%.1f)%s" % (r["est_fps"], r["ups"], r["fps"], b)
    return "%.1f/s (%.1f)%s" % (r["ups"], r["fps"], b)


def main(argv):
    if not argv:
        print(__doc__.strip())
        return 2
    runs = [(os.path.basename(os.path.normpath(d)), load(d)) for d in argv]
    names = []
    for _, recs in runs:
        for n in recs:
            if n not in names:
                names.append(n)
    print("| measurement | " + " | ".join(r for r, _ in runs) + " |")
    print("|---|" + "---|" * len(runs))
    for n in names:
        print("| %s | %s |" % (n, " | ".join(cell(recs.get(n)) for _, recs in runs)))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
