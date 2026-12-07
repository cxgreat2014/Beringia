#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
# The stress test's numbers (tests/stress/desktop-30min.sh): the checks that come from its round and monitor logs,
# and the timing of every kind of step.
#
#   summary.py checks OUT_DIR     one "CHECK PASS|FAIL DETAIL" line per check, read by desktop-30min.sh
#   summary.py timing OUT_DIR     the timing tables (seconds per step and per round, the monitor's samples)
#
# OUT_DIR is <run dir>/stress, with steps.tsv (round, step, status, seconds, summary) and monitor.log (one line of
# key=value words per sample). The checks and their limits:
#   steps-ok              no step hung (ran into its timeout) and at most 5% of the steps failed
#   xnu-stayed-up         every sample saw XNU's state "running" and no "XNU PANIC" in Linux's log
#   ssh-kept-answering    a new ssh connection never failed twice in a row (a minute or more without ssh)
#   screen-kept-changing  the framebuffer never stayed the same for three samples in a row (three minutes or more)
#   linux-log-quiet       no BUG, Oops, WARNING or stall in Linux's log at any sample
#   vm-never-reset        the watchdog's marker named this run at every sample, and it recorded no incident
# Standard library only.
import collections
import os
import statistics
import sys


def steps(out):
    rows = []
    with open(os.path.join(out, "steps.tsv")) as f:
        next(f, None)
        for line in f:
            p = line.rstrip("\n").split("\t")
            if len(p) >= 4:
                try:
                    rows.append((int(p[0]), p[1], p[2], float(p[3]), p[4] if len(p) > 4 else ""))
                except ValueError:
                    pass
    return rows


def monitor(out):
    samples = []
    path = os.path.join(out, "monitor.log")
    if not os.path.exists(path):
        return samples
    with open(path) as f:
        for line in f:
            samples.append(dict(w.split("=", 1) for w in line.split() if "=" in w))
    return samples


def pct(values, q):
    if not values:
        return 0.0
    v = sorted(values)
    return v[min(len(v) - 1, int(q * len(v)))]


def longest(flags):
    best = run = 0
    for f in flags:
        run = run + 1 if f else 0
        best = max(best, run)
    return best


def checks(out):
    rows = [r for r in steps(out) if r[1] != "round"]
    mon = monitor(out)
    res = []
    hung = [r for r in rows if r[2] == "timeout"]
    bad = [r for r in rows if r[2] != "ok"]
    byname = collections.Counter(r[1] for r in bad)
    detail = "%d steps in %d rounds, %d failed%s" % (
        len(rows), len({r[0] for r in rows}), len(bad),
        (": " + ", ".join("%s x%d" % kv for kv in byname.most_common(8))) if bad else "")
    ok = rows and not hung and len(bad) <= 0.05 * len(rows)
    res.append(("steps-ok", ok, detail + ("; hung: %s" % ", ".join("%s (round %d)" % (r[1], r[0]) for r in hung[:4])
                                          if hung else "")))
    if not mon:
        res.append(("xnu-stayed-up", False, "no monitor samples"))
        return res
    notrun = [m for m in mon if m.get("state") != "running"]
    panics = max(int(m.get("panic", "0")) for m in mon)
    res.append(("xnu-stayed-up", not notrun and panics == 0,
                "%d samples, %d not running%s, %d panic lines" % (
                    len(mon), len(notrun), (" (first at %s s: %s)" % (notrun[0].get("t"), notrun[0].get("state"))
                                            if notrun else ""), panics)))
    probes = [m["ssh"] for m in mon if "ssh" in m]
    lat = [float(p) for p in probes if p != "fail"]
    fails = [p == "fail" for p in probes]
    run = longest(fails)
    res.append(("ssh-kept-answering", bool(probes) and run < 2,
                "%d new connections, %d failed (at most %d in a row); %.2f s median, %.2f s max" % (
                    len(probes), sum(fails), run, statistics.median(lat) if lat else 0, max(lat) if lat else 0)))
    shots = [m["fb"] for m in mon if "fb" in m and m["fb"] != "first"]
    # A grab that keeps failing is not a screen that keeps changing: count it as unchanged, so three in a row fail.
    same = [s in ("same", "no-grab") for s in shots]
    frac = [float(s.split(":", 1)[1]) for s in shots if s.startswith("changed:")]
    run = longest(same)
    res.append(("screen-kept-changing", bool(shots) and run < 3,
                "%d minute-apart comparisons, %d unchanged (at most %d in a row); median %.3f of the screen changed" % (
                    len(shots), sum(same), run, statistics.median(frac) if frac else 0)))
    lb = [m for m in mon if m.get("linux-bad", "0") != "0"]
    res.append(("linux-log-quiet", not lb,
                "no BUG/Oops/WARNING/stall at any sample" if not lb else
                "%s lines at %s s (dmesg-bad.txt)" % (lb[0].get("linux-bad"), lb[0].get("t"))))
    unarmed = [m for m in mon if m.get("armed") != "yes"]
    inc = max(int(m.get("incidents", "0")) for m in mon)
    res.append(("vm-never-reset", not unarmed and inc == 0,
                "armed at every sample, no watchdog incident" if not unarmed and inc == 0 else
                "%d samples not armed, %d incident files" % (len(unarmed), inc)))
    return res


def timing(out):
    rows = steps(out)
    mon = monitor(out)
    lines = ["step timing (seconds)", "  %-26s %5s %5s %7s %7s %7s %7s" % ("step", "runs", "fail", "median", "p90",
                                                                           "max", "total")]
    groups = collections.OrderedDict()
    for r in rows:
        groups.setdefault(r[1], []).append(r)
    order = sorted(groups, key=lambda k: (k == "round", k))
    for name in order:
        g = groups[name]
        t = [r[3] for r in g]
        lines.append("  %-26s %5d %5d %7.1f %7.1f %7.1f %7.0f" % (
            name, len(g), sum(r[2] != "ok" for r in g), statistics.median(t), pct(t, 0.9), max(t), sum(t)))
    if mon:
        busy = [float(m["busy-mean"]) for m in mon if m.get("busy-mean")]
        lines.append("monitor: %d samples over %s s; hosted CPUs busy %.0f%% mean (p10 %.0f%%, p90 %.0f%%)" % (
            len(mon), mon[-1].get("t", "?"), statistics.mean(busy) if busy else 0, pct(busy, 0.1), pct(busy, 0.9)))
    return lines


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in ("checks", "timing"):
        raise SystemExit("usage: summary.py checks|timing OUT_DIR")
    if sys.argv[1] == "checks":
        for name, ok, detail in checks(sys.argv[2]):
            print("%s %s %s" % (name, "PASS" if ok else "FAIL", detail))
    else:
        print("\n".join(timing(sys.argv[2])))


if __name__ == "__main__":
    main()
