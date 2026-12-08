#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
# Crash and throttle counts per launchd service from a decoded unified log (tools/debug/harvest.sh's
# unifiedlog.jsonl.gz). launchd logs a service's exit with the service as the entry's subsystem, e.g.
# "gui/501/com.apple.iconservices.iconservicesagent [1094]" and "exited due to SIGSEGV | sent by exc handler[1094] ...".
#
#   logcheck.py [--lookups MACH-SERVICE] UNIFIEDLOG.jsonl.gz [SERVICE-SUBSTRING...]
#
# A service launchd itself ends during the system's shutdown is not a crash and is not counted.
# Prints "crashes LABEL N" and "throttled LABEL N" lines, most first, then "watched SUBSTRING crashes N throttled N"
# for each SERVICE-SUBSTRING given (matched without regard to case). Exit status 1 if any watched service crashed or
# was throttled, or never appears in launchd's log at all (a name that matches nothing would otherwise pass).
# With --lookups, also launchd's "failed lookup: name = MACH-SERVICE, requestor = NAME[PID]" entries: a "lookups NAME N"
# line per requestor, most first, then "lookups-total MACH-SERVICE N" (information; the exit status does not change).
# A process that retries a missing service without pause makes hundreds of thousands of them (run 20261201-054038:
# ContextStoreAgent and tipsd, com.apple.server.bluetooth.general.xpc). One pass over the log. Standard library only.
import collections
import gzip
import json
import re
import sys


def label(subsystem):
    s = re.sub(r"\s*\[\d+\]$", "", subsystem or "")
    return s.rsplit("/", 1)[-1] if "/" in s else s


def main():
    args = sys.argv[1:]
    lookup = None
    if len(args) >= 2 and args[0] == "--lookups":
        lookup, args = args[1], args[2:]
    if not args:
        raise SystemExit("usage: logcheck.py [--lookups MACH-SERVICE] UNIFIEDLOG.jsonl.gz [SERVICE-SUBSTRING...]")
    crashes, throttled, lookups = collections.Counter(), collections.Counter(), collections.Counter()
    watched = [w.lower() for w in args[1:]]
    seen = set()
    marker = "failed lookup: name = %s, requestor = " % lookup if lookup else None
    with gzip.open(args[0], "rt", errors="replace") as f:
        for line in f:
            if '"process":' in line and "launchd" in line:
                low = line.lower()
                seen.update(w for w in watched if w in low)
            if marker and marker in line:
                m = re.search(re.escape(marker) + r"([^,\[\]]*)", line)
                lookups[m.group(1) if m else "?"] += 1
                continue
            if '"exited due to SIG' not in line and "Pushing respawn out" not in line:
                continue
            try:
                e = json.loads(line)
            except ValueError:
                continue
            if not str(e.get("process", "")).endswith("launchd"):
                continue
            msg, lab = str(e.get("message", "")), label(e.get("subsystem"))
            # launchd ends what still runs when the system shuts down ("exited due to SIGKILL | sent by launchd[1]
            # during system shutdown"): hundreds of services in a log that reaches the shutdown (408 in run
            # 20261209-080428), none of them a crash
            if msg.startswith("exited due to SIG") and "during system shutdown" not in msg:
                crashes[lab] += 1
            elif "Pushing respawn out" in msg:
                throttled[lab] += 1
    for name, counter in (("crashes", crashes), ("throttled", throttled)):
        for lab, n in counter.most_common(12):
            print("%s %s %d" % (name, lab, n))
    if lookup:
        for who, n in lookups.most_common(12):
            print("lookups %s %d" % (who, n))
        print("lookups-total %s %d" % (lookup, sum(lookups.values())))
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
