#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
# Summarize one run directory (scripts/run/experiment.sh calls it): writes summary.json and summary.txt there.
#
#   tools/debug/run-summary.py RUN_DIR [--grep REGEX ...]
#
# Collects: the run's meta.txt; each screenshot (fb-<T>s.png and frames.tsv from tools/debug/fbshot.py --series, a
# repeated shot a "=prev" line; an older run's fb-*.png alone) with the share of pixels that are
# not near-black and the number of distinct colours (so "did anything appear on screen" needs no eyes); kernel panics
# and Linux warnings in the saved dmesg files and watchdog incidents; macOS crash reports; launchd's exits by service;
# the unified log's size, top writers and the messages matching --grep. Standard library only; run it with python3 -I.
import argparse
import collections
import glob
import gzip
import importlib.util
import json
import os
import re


def _load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(os.path.dirname(os.path.abspath(__file__)),
                                                                     name + ".py"))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


shots = _load("shots")


def png_stats(path):
    """(non-black share, distinct colours) of a screenshot (tools/debug/shots.py's PNG, or an older run's RGB PNG); its
    alpha, the framebuffer's X byte, does not count. None when it cannot be read."""
    try:
        w, h, rgba = shots.png_read(path)
    except (OSError, ValueError):
        return None
    lit = total = 0
    colours = set()
    for y in range(0, h, 4):                    # every 4th row and column is plenty for a summary
        for x in range(0, w, 4):
            o = (y * w + x) * 4
            r, g, b = rgba[o:o + 3]
            total += 1
            if r + g + b > 48:
                lit += 1
            if len(colours) < 5000:
                colours.add((r, g, b))
    return {"lit": round(lit / total, 4) if total else 0, "colours": len(colours)}


def screenshots(d):
    """[{file, lit, colours}] for the run's screenshots in time order: frames.tsv's lines (a =prev line's picture
    named), or an older run's fb-*.png by the number in their names."""
    out, stats = [], {}
    if os.path.exists(os.path.join(d, shots.TSV)):
        try:
            rows = shots.read_frames(d)[1]
        except (OSError, ValueError) as e:
            return [{"file": shots.TSV, "unreadable": str(e)}]
        for r in rows:
            if r.file not in stats:
                stats[r.file] = png_stats(os.path.join(d, r.file))
            name = dict(file=shots.PREV, picture=r.file) if r.repeat else dict(file=r.file)
            out.append(dict(name, **(stats[r.file] or {"unreadable": True})))
        return out
    for f in sorted(glob.glob(os.path.join(d, "fb-*.png")), key=lambda f: int(re.sub(r"\D", "", os.path.basename(f)) or 0)):
        st = png_stats(f)
        out.append(dict({"file": os.path.basename(f)}, **(st or {"unreadable": True})))
    return out


def main():
    p = argparse.ArgumentParser(description="Summarize a Beringia run directory")
    p.add_argument("run_dir")
    p.add_argument("--grep", action="append", default=[])
    a = p.parse_args()
    d = a.run_dir
    s = {"run_dir": d}

    meta = {}
    if os.path.exists(os.path.join(d, "meta.txt")):
        for line in open(os.path.join(d, "meta.txt"), errors="replace"):
            k, _, v = line.rstrip("\n").partition("=")
            meta[k] = v
    s["meta"] = {k: meta[k] for k in ("run_id", "instance", "date", "boot_args", "disk", "golden", "fb", "note", "image_patch")
                 if k in meta}

    screens = screenshots(d)
    s["screenshots"] = screens

    kern = collections.Counter()
    panic_lines = []
    # XNU's lines carry the run's instance's prefix (docs/adr/0009-two-instances.md); the kernel log may also hold
    # another instance's run, whose panic is not this run's. Linux's own warnings are the machine's either way.
    inst = meta.get("instance", "0").split()[0]
    prefix = "beringia%s: " % ("" if inst == "0" else inst)
    for f in glob.glob(os.path.join(d, "dmesg*.txt")):
        for line in open(f, errors="replace"):
            for key, pat in (("xnu_panic", "XNU PANIC"), ("linux_bug", "BUG:"), ("linux_oops", "Oops:"),
                             ("linux_warning", "WARNING:"), ("rcu_stall", "rcu: INFO"), ("soft_lockup", "soft lockup")):
                if pat in line and (key != "xnu_panic" or prefix in line):
                    kern[key] += 1
            if "panic(cpu" in line and prefix in line and len(panic_lines) < 5:
                panic_lines.append(line.strip()[-200:])
    s["kernel"] = dict(kern)
    s["panic"] = panic_lines
    s["watchdog_incidents"] = sorted(os.path.basename(f) for f in glob.glob(os.path.join(d, "incident-*.txt")))

    logs = os.path.join(d, "macos-logs")
    s["crash_reports"] = sorted(os.path.basename(f) for f in glob.glob(os.path.join(logs, "DiagnosticReports", "*.ips")))
    exits = collections.Counter()
    for f in glob.glob(os.path.join(logs, "launchd", "launchd.log*")):
        for line in open(f, errors="replace"):
            m = re.search(r"\((?:system|user/\d+|gui/\d+|loginwindow/\d+)/([^ )\[]+)[^)]*\) <Notice>: exited ", line)
            if m:
                exits[m.group(1)] += 1
    s["launchd_exits"] = exits.most_common(15)

    ul = os.path.join(logs, "unifiedlog.jsonl.gz")
    if os.path.exists(ul):
        writers = collections.Counter()
        pats = [re.compile(g) for g in a.grep]
        per_pat = collections.Counter()         # the first 25 matches of each pattern, so one noisy pattern
        matches = []                            # does not crowd out the others
        n = 0
        last = ""
        with gzip.open(ul, "rt", encoding="utf-8", errors="replace") as f:
            for line in f:
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                n += 1
                proc = (r.get("process") or "").rsplit("/", 1)[-1]
                writers[proc] += 1
                ts = r.get("timestamp") or ""
                last = max(last, ts)
                msg = r.get("message") or ""
                for i, p in enumerate(pats):
                    if per_pat[i] < 25 and (p.search(msg) or p.search(proc)):
                        per_pat[i] += 1
                        matches.append("%s %s[%s] %s" % (ts[11:23], proc, r.get("pid"),
                                                         msg.replace("\n", " | ")[:300]))
                        break
        s["unified_log"] = {"entries": n, "last": last, "top_writers": writers.most_common(10),
                            "matches_per_grep": {g: per_pat[i] for i, g in enumerate(a.grep)}}
        s["matches"] = sorted(matches)

    with open(os.path.join(d, "summary.json"), "w") as f:
        json.dump(s, f, indent=1)
    out = ["run %s  %s" % (s["meta"].get("run_id", "?"), s["meta"].get("note", ""))]
    out.append("screenshots: " + ", ".join("%s%s lit=%s colours=%s" % (
        x["file"], " (%s)" % x["picture"] if "picture" in x else "", x.get("lit"), x.get("colours")) for x in screens))
    out.append("kernel: %s%s" % (dict(kern) or "clean", "; PANIC" if panic_lines else ""))
    out += ["  " + l for l in panic_lines]
    if s["watchdog_incidents"]:
        out.append("watchdog incidents: %s" % s["watchdog_incidents"])
    out.append("crash reports: %d %s" % (len(s["crash_reports"]),
                                        sorted(collections.Counter(re.sub(r"-\d{4}-.*", "", c)
                                                                   for c in s["crash_reports"]).items())))
    out.append("launchd exits: %s" % s["launchd_exits"][:8])
    if "unified_log" in s:
        out.append("unified log: %(entries)d entries, last %(last)s" % s["unified_log"])
        out.append("  top writers: %s" % s["unified_log"]["top_writers"][:6])
        out += ["  " + m for m in s.get("matches", [])]
    open(os.path.join(d, "summary.txt"), "w").write("\n".join(out) + "\n")
    print("\n".join(out))


if __name__ == "__main__":
    main()
