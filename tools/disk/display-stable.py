#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Disable the login-time display configuration jobs in a mounted macOS image (boot handoff A/B).

    display-stable.py MOUNT [default|stable]

"stable" merges launchd's disable overrides (/private/var/db/com.apple.xpc.launchd/disabled.plist and
disabled.501.plist) with the display jobs the boot UI continuity work disables:

  - com.apple.preference.displays.MirrorDisplays   the displays menu's mirroring helper (spawned by a
                                                   notifyd display-availability event at guest ~16.5 s)
  - com.apple.displaypolicyd                       the display policy daemon (runs guest 5.8-16.0 s)

The question the A/B answers: does the WindowServer's switch to a new display surface at guest ~16.5 s
still happen with these jobs out of the way (docs/research/2026-12-06-boot-presentation-trace.md)?
"default" is a no-op, so display-acceptance.sh can call the tool unconditionally. Other override entries are kept;
a second run changes nothing.
"""
import os
import plistlib
import sys

LABELS = ("com.apple.preference.displays.MirrorDisplays", "com.apple.displaypolicyd")
STATE = "private/var/db/com.apple.xpc.launchd"
FILES = ("disabled.plist", "disabled.501.plist")


def merge(path, labels):
    data = {}
    if os.path.exists(path):
        try:
            with open(path, "rb") as f:
                data = plistlib.load(f)
        except Exception:
            data = {}
    changed = [l for l in labels if data.get(l) is not True]
    for l in labels:
        data[l] = True
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        plistlib.dump(data, f, fmt=plistlib.FMT_BINARY)
    return changed


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit("usage: display-stable.py MOUNT [default|stable]")
    mnt = sys.argv[1]
    mode = sys.argv[2] if len(sys.argv) > 2 else "default"
    if mode == "default":
        print("display-stable: display configuration unchanged")
        return
    if mode != "stable":
        sys.exit("display-stable: want default or stable, not %s" % mode)
    d = os.path.join(mnt, STATE)
    for name in FILES:
        changed = merge(os.path.join(d, name), LABELS)
        print("display-stable: %s: %d label(s) set%s" % (
            name, len(LABELS), " (newly: %s)" % ", ".join(changed) if changed else ""))


if __name__ == "__main__":
    main()
