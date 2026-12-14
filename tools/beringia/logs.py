#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""logs.py: `beringia logs --json`, the lines of a run's console.log that beringia.exe's log card shows.

    logs.py [--runs DIR] (--last | --follow RUN_ID) [-n N]

One JSON line each, {"run_id": …, "line": …}: macOS's own lines without the host's prefix ("[time] beringia: xnuN: ");
the host's bookkeeping (timer fires, forwarded interrupts) and other kernel messages left out. --last: the last N
lines of the newest run (the window's off state); --follow: the last N, then every new line until the run's
directory goes or the caller ends it. DIR defaults to BERINGIA_RUNS_DIR (scripts/lib/env.sh).
"""
import argparse
import json
import os
import re
import subprocess
import sys
import time

PREFIX = re.compile(r"^\[[\d.\s]+\] beringia: xnu\d+: ")
NOISE = re.compile(r"^(host timer fire \d+|forwarded \d+ irqs|kernel_startup_initialize_upto)")


def clean(line):
    """The line as the window shows it, or None."""
    m = PREFIX.match(line)
    if not m:
        return None
    rest = line[m.end():].rstrip("\r\n")
    if not rest.strip() or NOISE.match(rest):
        return None
    return rest


def runs_dir():
    d = os.environ.get("BERINGIA_RUNS_DIR")
    if d:
        return d
    env_sh = os.path.join(os.path.dirname(os.path.realpath(__file__)), "..", "..", "scripts", "lib", "env.sh")
    r = subprocess.run(["bash", "-c", '. "$1" > /dev/null 2>&1; printf %s "$BERINGIA_RUNS_DIR"', "_", env_sh],
                       capture_output=True, text=True)
    return r.stdout


def emit(run_id, line):
    print(json.dumps({"run_id": run_id, "line": line}, ensure_ascii=False), flush=True)


def main(argv):
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", default=None)
    g = ap.add_mutually_exclusive_group(required=True)
    g.add_argument("--last", action="store_true")
    g.add_argument("--follow", metavar="RUN_ID")
    ap.add_argument("-n", type=int, default=20)
    ap.add_argument("--json", action="store_true", help="(the only output)")
    a = ap.parse_args(argv)
    base = a.runs or runs_dir()
    if not base or not os.path.isdir(base):
        print("no runs directory", file=sys.stderr)
        return 1
    run = a.follow
    if a.last:
        runs = sorted(r for r in os.listdir(base) if re.fullmatch(r"\d{8}-\d{6}", r) and
                      os.path.isfile(os.path.join(base, r, "console.log")))
        if not runs:
            return 0
        run = runs[-1]
    path = os.path.join(base, run, "console.log")
    try:
        f = open(path, encoding="utf-8", errors="replace")
    except OSError as e:
        print(e, file=sys.stderr)
        return 1
    tail = [l for l in (clean(x) for x in f) if l][-a.n:] if a.n > 0 else []
    try:
        for l in tail:
            emit(run, l)
        if a.follow:
            while os.path.isdir(os.path.join(base, run)):
                x = f.readline()
                if not x:
                    time.sleep(0.5)
                    continue
                l = clean(x)
                if l:
                    emit(run, l)
    except (BrokenPipeError, KeyboardInterrupt):
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
