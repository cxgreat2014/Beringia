#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Is a mounted system image a warm golden image: booted and logged in once, then cleaned of that boot's logs?

    warm-check.py [--user NAME] MOUNTPOINT

MOUNTPOINT is the image as tools/disk/container-mount.sh mounts it (either way: the Data volume alone, or the whole
system read-only; every path below is on the Data volume). tools/disk/warm-golden.sh runs this before it seals the
image, and refuses to seal one that fails. What it looks for, and why (docs/research/
2026-12-08-first-login-black-screen.md):

  account       the local user's record (tools/disk/gui-user.py), so that no run makes the account again
  autologin     loginwindow's autoLoginUser and /etc/kcpassword
  logged-in     the user's login keychain: loginwindow creates it at the first login ("Creating login keychain"), so
                an image without it has never been logged in to and every run would pay the first login again
  logs-cleared  no unified log, launchd log or diagnostic report of the warm-up boot (tools/debug/harvest.sh --clear,
                and warm-golden.sh for the reports that are not crash reports): a run's logs are its own

Prints one line per check; exit 1 when any fails."""
import argparse
import glob
import os
import plistlib
import sys


def check_account(root, user):
    p = os.path.join(root, "private/var/db/dslocal/nodes/Default/users", user + ".plist")
    if not os.path.isfile(p):
        return "no user record %s" % p
    try:
        with open(p, "rb") as f:
            rec = plistlib.load(f)
    except Exception as e:  # a record opendirectoryd could not read either
        return "unreadable user record %s: %s" % (p, e)
    if rec.get("name") != [user]:
        return "the record %s names %r, not %r" % (p, rec.get("name"), user)
    return None


def check_autologin(root, user):
    p = os.path.join(root, "Library/Preferences/com.apple.loginwindow.plist")
    try:
        with open(p, "rb") as f:
            got = plistlib.load(f).get("autoLoginUser")
    except FileNotFoundError:
        return "no %s" % p
    except Exception as e:
        return "unreadable %s: %s" % (p, e)
    if got != user:
        return "autoLoginUser is %r, not %r" % (got, user)
    k = os.path.join(root, "private/etc/kcpassword")
    if not os.path.isfile(k) or os.path.getsize(k) == 0:
        return "no %s" % k
    return None


def check_logged_in(root, user):
    p = os.path.join(root, "Users", user, "Library/Keychains/login.keychain-db")
    if not os.path.isfile(p) or os.path.getsize(p) == 0:
        return "no login keychain %s: the image has never been logged in to" % p
    return None


def check_logs_cleared(root):
    left = []
    for pat in ("private/var/db/diagnostics/**/*.tracev3", "private/var/db/diagnostics/**/*.timesync",
                "private/var/log/com.apple.xpc.launchd/launchd.log*", "Library/Logs/DiagnosticReports/**/*",
                "Users/*/Library/Logs/DiagnosticReports/**/*"):
        left += [f for f in glob.glob(os.path.join(root, pat), recursive=True) if os.path.isfile(f)]
    if left:
        return "%d log file(s) of an earlier boot, e.g. %s" % (len(left), os.path.relpath(left[0], root))
    return None


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--user", default="beringia")
    p.add_argument("mountpoint")
    a = p.parse_args()
    if not os.path.isdir(a.mountpoint):
        p.error("no directory %s" % a.mountpoint)
    checks = [("account", check_account(a.mountpoint, a.user)), ("autologin", check_autologin(a.mountpoint, a.user)),
              ("logged-in", check_logged_in(a.mountpoint, a.user)), ("logs-cleared", check_logs_cleared(a.mountpoint))]
    bad = 0
    for name, why in checks:
        print("%-12s %s" % (name, "ok" if why is None else "FAIL: " + why))
        bad += why is not None
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
