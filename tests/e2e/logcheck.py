#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
# Crash and throttle counts per launchd service from a decoded unified log (tools/debug/harvest.sh's
# unifiedlog.jsonl.gz). launchd logs a service's exit with the service as the entry's subsystem, e.g.
# "gui/501/com.apple.iconservices.iconservicesagent [1094]" and "exited due to SIGSEGV | sent by exc handler[1094] ...".
#
#   logcheck.py UNIFIEDLOG.jsonl.gz [SERVICE-SUBSTRING...]
#
# Prints "crashes LABEL N" and "throttled LABEL N" lines, most first, then "watched SUBSTRING crashes N throttled N"
# for each SERVICE-SUBSTRING given (matched without regard to case). Exit status 1 if any watched service crashed or
# was throttled, or never appears in launchd's log at all (a name that matches nothing would otherwise pass). Standard
# library only.
import collections
import gzip
import json
import re
import sys


def label(subsystem):
    s = re.sub(r"\s*\[\d+\]$", "", subsystem or "")
    return s.rsplit("/", 1)[-1] if "/" in s else s


def main():
    if len(sys.argv) < 2:
        raise SystemExit("usage: logcheck.py UNIFIEDLOG.jsonl.gz [SERVICE-SUBSTRING...]")
    crashes, throttled = collections.Counter(), collections.Counter()
    watched = [w.lower() for w in sys.argv[2:]]
    seen = set()
    with gzip.open(sys.argv[1], "rt", errors="replace") as f:
        for line in f:
            if '"process":' in line and "launchd" in line:
                low = line.lower()
                seen.update(w for w in watched if w in low)
            if '"exited due to SIG' not in line and "Pushing respawn out" not in line:
                continue
            try:
                e = json.loads(line)
            except ValueError:
                continue
            if not str(e.get("process", "")).endswith("launchd"):
                continue
            msg, lab = str(e.get("message", "")), label(e.get("subsystem"))
            if msg.startswith("exited due to SIG"):
                crashes[lab] += 1
            elif "Pushing respawn out" in msg:
                throttled[lab] += 1
    for name, counter in (("crashes", crashes), ("throttled", throttled)):
        for lab, n in counter.most_common(12):
            print("%s %s %d" % (name, lab, n))
    bad = 0
    for want in watched:
        c = sum(n for lab, n in crashes.items() if want in lab.lower())
        t = sum(n for lab, n in throttled.items() if want in lab.lower())
        if want in seen:
            print("watched %s crashes %d throttled %d" % (want, c, t))
        else:
            print("watched %s not-seen (no launchd entry names it)" % want)
        bad |= bool(c or t or want not in seen)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
