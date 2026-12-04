#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Summarize Beringia's G0 frame-budget and bench logs.

    tools/perf/frame-budget.py LOG... [--csv FRAMES.csv] [--json REPORT.json]

LOG may be a gpud log (FRAME, BUDGET and display counter lines), a bench.c log, or a mixture. FRAME lines are sampled
clock anchors, not a per-frame trace. BUDGET lines with bins= can be aggregated exactly at bin resolution; older logs
without bins report only their worst per-window percentile, never a fabricated whole-run percentile. recv_ns-guest_ns
includes both clock offset and transport delay, so it is reported raw and never presented as absolute one-way latency.
"""
import argparse
import csv
import gzip
import json
import math
import os
import re
import sys

EDGES_MS = [0.050, 0.100, 0.200, 0.350, 0.500, 0.750, 1.0, 1.5, 2.0, 3.0, 4.0, 6.944, 10.0, 20.0, 50.0, 100.0, math.inf]
XCM_EDGES_MS = [0.010, 0.025, 0.050, 0.100, 0.250, 0.500, 1.0, 2.0, 4.0, 6.940, 10.0, 16.670, 33.333, 50.0, 100.0, math.inf]
KV = re.compile(r"([a-z_]+)=([^\s]+)")
BENCH = re.compile(r"bench:\s+(\S+)\s+n\s+(\d+)\s+median\s+([\d.]+) us\s+p95\s+([\d.]+) us\s+p99\s+([\d.]+) us")


def number(value):
    try:
        return int(value, 0)
    except ValueError:
        try:
            return float(value)
        except ValueError:
            return value


def percentile(values, pct):
    if not values:
        return None
    values = sorted(values)
    return values[min(int(len(values) * pct), len(values) - 1)]


def binned_percentile(bins, pct, edges=EDGES_MS):
    total = sum(bins)
    if not total:
        return None
    want = (total * pct + 99) // 100
    seen = 0
    for count, edge in zip(bins, edges):
        seen += count
        if seen >= want:
            return edge
    return None


def fmt_ms(value, bound=False):
    if value is None:
        return "n/a"
    if math.isinf(value):
        return ">100.000"
    return ("<=" if bound else "") + "%.3f" % value


def parse(paths):
    frames, budgets, display, benches = [], [], [], []
    wanted = (" FRAME ", " BUDGET ", "(display):", "bench:", "XCM PERF ")
    for path in paths:
        opener = gzip.open if path.endswith(".gz") else open
        with opener(path, "rt", errors="replace") as source:
            for line in source:
                if not any(token in line for token in wanted):
                    continue
                if "XCM PERF " in line and line.lstrip().startswith("{"):
                    try:
                        line = str(json.loads(line).get("message", ""))
                    except (ValueError, AttributeError):
                        continue
                if " FRAME " in line:
                    row = {k: number(v) for k, v in KV.findall(line)}
                    row["source"] = path
                    frames.append(row)
                elif " BUDGET " in line or "XCM PERF " in line:
                    guest = "XCM PERF " in line
                    row = {k: number(v) for k, v in KV.findall(line)}
                    match = re.search(r"XCM PERF ([a-z_]+) " if guest else r" BUDGET ([a-z_]+) ", line)
                    if match:
                        row["name"] = ("guest_" if guest else "") + match.group(1)
                        row["layout"] = "xcm" if guest else "gpud"
                        row["source"] = path
                        for pct, operator, value in re.findall(r"\bp(50|95|99)(<=|>)([0-9.]+)(?:\s+ms|\s)", line):
                            parsed = float(value)
                            row["p" + pct] = math.inf if operator == ">" or (guest and parsed > 1e12) else parsed
                        budgets.append(row)
                elif "(display):" in line:
                    match = re.search(r"ring (\d+) \(display\): (.*)", line)
                    if match:
                        row = {"ring": int(match.group(1)), "source": path}
                        names = ["sent", "answers", "shown", "unknown", "dropped", "bad", "seq_gaps",
                                 "seq_gap_events", "seq_repeats", "seq_out_of_order"]
                        values = re.findall(r"\d+", match.group(2))
                        row.update(zip(names, map(int, values)))
                        display.append(row)
                match = BENCH.search(line)
                if match:
                    benches.append({"source": path, "name": match.group(1), "n": int(match.group(2)),
                                    "median_ms": float(match.group(3)) / 1000,
                                    "p95_ms": float(match.group(4)) / 1000,
                                    "p99_ms": float(match.group(5)) / 1000})
    return frames, budgets, display, benches


def frame_summary(frames):
    summaries = []
    for ring in sorted({f.get("ring", -1) for f in frames}):
        rows = [f for f in frames if f.get("ring", -1) == ring]
        rows.sort(key=lambda f: f.get("recv_ns", 0))
        process = [(f["done_ns"] - f["recv_ns"]) / 1e6 for f in rows if "done_ns" in f and "recv_ns" in f]
        offsets = [(f["recv_ns"] - f["guest_ns"]) / 1e6 for f in rows if "recv_ns" in f and "guest_ns" in f]
        intervals = []
        for previous, current in zip(rows, rows[1:]):
            dt = (current.get("recv_ns", 0) - previous.get("recv_ns", 0)) / 1e9
            if dt <= 0:
                continue
            item = {"seconds": dt}
            for key in ["sent", "answers", "shown", "unknown", "dropped", "bad", "seq_gaps", "seq_gap_events",
                        "seq_repeats", "seq_out_of_order"]:
                if key in previous and key in current:
                    item[key] = current[key] - previous[key]
            if "sent" not in item and "shown" in item and "unknown" in item:
                item["sent"] = item["shown"] + item["unknown"]
                item["sent_is_status_sum"] = True
            intervals.append(item)
        duration = sum(i["seconds"] for i in intervals)
        sent = sum(i.get("sent", 0) for i in intervals)
        summary = {"ring": ring, "anchors": len(rows), "sampled_seconds": duration, "sent": sent,
                   "display_seq_per_s": sent / duration if duration else None,
                   "process_p50_ms": percentile(process, .50), "process_p95_ms": percentile(process, .95),
                   "process_p99_ms": percentile(process, .99),
                   "clock_offset_min_ms": min(offsets) if offsets else None,
                   "clock_offset_median_ms": percentile(offsets, .50),
                   "clock_offset_max_ms": max(offsets) if offsets else None,
                   "clock_offset_drift_ms": offsets[-1] - offsets[0] if len(offsets) > 1 else None,
                   "rows": rows, "intervals": intervals}
        for key in ["shown", "unknown", "dropped", "bad", "seq_gaps", "seq_gap_events", "seq_repeats",
                    "seq_out_of_order"]:
            summary[key] = sum(i.get(key, 0) for i in intervals)
        summaries.append(summary)
    return summaries


def budget_summary(budgets):
    result = []
    for name in sorted({b["name"] for b in budgets}):
        rows = [b for b in budgets if b["name"] == name and b.get("n", 0)]
        n = sum(int(b["n"]) for b in rows)
        item = {"name": name, "windows": len(rows), "n": n,
                "mean_ms": sum(float(b["mean"]) * int(b["n"]) for b in rows) / n if n else None,
                "max_ms": max((float(b["max"]) for b in rows), default=None)}
        binned = [b for b in rows if isinstance(b.get("bins"), str)]
        if binned and sum(int(b["n"]) for b in binned) == n:
            edges = XCM_EDGES_MS if rows[0].get("layout") == "xcm" else EDGES_MS
            bins = [0] * len(edges)
            for row in binned:
                values = [int(v) for v in row["bins"].split(",")]
                if len(values) != len(bins) or sum(values) != int(row["n"]):
                    raise ValueError("bad budget bins for %s in %s" % (name, row["source"]))
                bins = [a + b for a, b in zip(bins, values)]
            item["bins"] = bins
            item["bin_edges_ms"] = edges
            for pct in [50, 95, 99]:
                item["p%d_ms" % pct] = binned_percentile(bins, pct, edges)
            item["percentiles"] = "whole-run bin upper bounds"
        else:
            for pct in [50, 95, 99]:
                key = "p%d" % pct
                values = [b[key] for b in rows if key in b]
                item[key + "_worst_window_ms"] = max(values) if values else None
            item["percentiles"] = "worst reported window; no whole-run percentile without bins"
        result.append(item)
    return result


def render(frames, budgets, benches):
    lines = ["# Beringia frame-budget report", "", "## Display clock anchors", "",
             "Rates cover intervals between sampled anchors. They count display seq messages, not proof of changed pixels. "
             "`recv-guest` is clock offset plus transport delay, not absolute latency.", "",
             "| ring | anchors | sampled s | display seq/s | shown | unknown | dropped | bad | seq gaps | repeats | out-of-order | process p50 ms | p95 ms | p99 ms |",
             "|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for s in frames:
        lines.append("| {ring} | {anchors} | {sampled_seconds:.3f} | {rate} | {shown} | {unknown} | {dropped} | {bad} | "
                     "{seq_gaps} | {seq_repeats} | {seq_out_of_order} | {p50} | {p95} | {p99} |".format(
                         rate=fmt_ms(s["display_seq_per_s"]), p50=fmt_ms(s["process_p50_ms"]),
                         p95=fmt_ms(s["process_p95_ms"]), p99=fmt_ms(s["process_p99_ms"]), **s))
    if not frames:
        lines.append("| n/a | 0 | 0 | n/a | 0 | 0 | 0 | 0 | 0 | 0 | 0 | n/a | n/a | n/a |")
    lines += ["", "## Operation budgets", "",
              "gpud bin edges (ms): " + ", ".join("inf" if math.isinf(e) else "%g" % e for e in EDGES_MS) + ".",
              "guest XCM bin edges (ms): " + ", ".join("inf" if math.isinf(e) else "%g" % e for e in XCM_EDGES_MS) + ".", "",
              "| metric | windows | n | mean ms | p50 ms | p95 ms | p99 ms | max ms | percentile basis |",
              "|---|---:|---:|---:|---:|---:|---:|---:|---|"]
    for b in budgets:
        binned = "bins" in b
        lines.append("| {name} | {windows} | {n} | {mean} | {p50} | {p95} | {p99} | {max} | {percentiles} |".format(
            mean=fmt_ms(b["mean_ms"]), max=fmt_ms(b["max_ms"]),
            p50=fmt_ms(b["p50_ms"] if binned else b.get("p50_worst_window_ms"), bound=True),
            p95=fmt_ms(b["p95_ms"] if binned else b.get("p95_worst_window_ms"), bound=True),
            p99=fmt_ms(b["p99_ms"] if binned else b.get("p99_worst_window_ms"), bound=True), **b))
    if benches:
        lines += ["", "## bench.c measurements", "", "| source | metric | n | median ms | p95 ms | p99 ms |",
                  "|---|---|---:|---:|---:|---:|"]
        for b in benches:
            lines.append("| {source} | {name} | {n} | {median_ms:.3f} | {p95_ms:.3f} | {p99_ms:.3f} |".format(**b))
    return "\n".join(lines) + "\n"


def json_safe(value):
    if isinstance(value, float) and not math.isfinite(value):
        return "inf" if value > 0 else "-inf"
    if isinstance(value, dict):
        return {k: json_safe(v) for k, v in value.items()}
    if isinstance(value, list):
        return [json_safe(v) for v in value]
    return value


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+")
    parser.add_argument("--csv", help="write all sampled FRAME clock anchors")
    parser.add_argument("--json", help="write the parsed, replayable measurements and summaries")
    args = parser.parse_args(argv)
    frames_raw, budgets_raw, display, benches = parse(args.logs)
    frames = frame_summary(frames_raw)
    budgets = budget_summary(budgets_raw)
    sys.stdout.write(render(frames, budgets, benches))
    if args.csv:
        keys = sorted({k for f in frames_raw for k in f if k != "source"})
        with open(args.csv, "w", newline="") as out:
            writer = csv.DictWriter(out, fieldnames=["source"] + keys)
            writer.writeheader()
            writer.writerows(frames_raw)
    if args.json:
        serial_frames = [{k: v for k, v in s.items() if k not in ("rows", "intervals")} for s in frames]
        with open(args.json, "w") as out:
            json.dump(json_safe({"frames": serial_frames, "budgets": budgets, "display_counters": display,
                                 "bench": benches, "frame_anchors": frames_raw}), out, indent=2, allow_nan=False)
            out.write("\n")
    if not frames_raw and not budgets_raw and not benches:
        print("no FRAME, BUDGET or bench records found", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
