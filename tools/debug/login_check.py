#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Was a run's login the login of a system that had been logged in to before? From the run's decoded unified log.

    login_check.py [--max-dock SECONDS] RUN_DIR | UNIFIEDLOG.jsonl.gz

A run boots a snapshot of the warm golden image (tools/disk/warm-golden.sh), so its login must not be a first login.
A first login is what made the screen black for about 27 s (docs/research/2026-12-08-first-login-black-screen.md):
loginwindow waits for UserAccountUpdater, which runs for a new user, and starts Dock only after it. Checks, on the one
boot the log must hold:

  one-boot    the log holds one boot (boot_uuid): a run's log is its own, the golden image's was cleared
  not-new     no UserAccountUpdater line says "was newUser: true"
  dock        launchd spawned Dock within --max-dock seconds (default 10) of loginwindow's first
              "SASetSessionState: enter" (0.8-3.8 s on the warm image, 28-31 s on a first login)

Prints one line per check and the two times; exit 0 when all pass, 1 when one fails, 2 when the log cannot be read or
holds no login (the run did not get that far)."""
import argparse
import collections
import datetime
import gzip
import json
import os
import sys


def stamp(s):
    return datetime.datetime.fromisoformat(s[:26].replace("Z", "")).timestamp()


def read(path):
    """{boot_uuid: {"n", "session", "dock", "new_user"}} of a decoded unified log."""
    boots = collections.OrderedDict()
    with gzip.open(path, "rt", errors="replace") as f:
        for line in f:
            try:
                e = json.loads(line)
            except ValueError:
                continue
            ts, uuid = e.get("timestamp"), e.get("boot_uuid")
            if not ts or not uuid:
                continue
            b = boots.setdefault(uuid, {"n": 0, "session": None, "dock": None, "new_user": False})
            b["n"] += 1
            proc = (e.get("process") or "").rsplit("/", 1)[-1]
            msg = e.get("message") or ""
            if proc == "loginwindow" and b["session"] is None and "SASetSessionState: enter" in msg:
                b["session"] = stamp(ts)
            elif proc == "launchd" and b["dock"] is None and "Successfully spawned Dock[" in msg:
                b["dock"] = stamp(ts)
            elif proc == "UserAccountUpdater" and "was newUser: true" in msg:
                b["new_user"] = True
    return boots


def judge(boots, max_dock):
    """[(name, ok, text)], or None when no boot of the log reached a login."""
    real = [b for b in boots.values() if b["n"] >= 1000]	# a boot, not a stray line of another one
    logged = [b for b in real if b["session"] is not None]
    if not logged:
        return None
    b = logged[-1]
    out = [("one-boot", len(real) == 1, "%d boot(s) in the log" % len(real)),
           ("not-new", not b["new_user"], "UserAccountUpdater says \"was newUser: true\"" if b["new_user"]
            else "no first-login line of UserAccountUpdater")]
    if b["dock"] is None:
        out.append(("dock", False, "launchd never spawned Dock"))
    else:
        d = b["dock"] - b["session"]
        out.append(("dock", 0 <= d <= max_dock, "Dock %.2f s after the session began (limit %g s)" % (d, max_dock)))
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--max-dock", type=float, default=10.0)
    p.add_argument("path")
    a = p.parse_args()
    path = a.path
    if os.path.isdir(path):
        path = os.path.join(path, "macos-logs", "unifiedlog.jsonl.gz")
    try:
        boots = read(path)
    except OSError as e:
        print("login_check: %s" % e, file=sys.stderr)
        return 2
    res = judge(boots, a.max_dock)
    if res is None:
        print("login_check: no login in %s (%d boot(s))" % (path, len(boots)), file=sys.stderr)
        return 2
    bad = 0
    for name, ok, text in res:
        print("%-9s %s: %s" % (name, "ok" if ok else "FAIL", text))
        bad += not ok
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
