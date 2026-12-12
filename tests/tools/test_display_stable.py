#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/disk/display-stable.py: disabling the login-time display configuration in an image.

The tool merges launchd's disable overrides (/private/var/db/com.apple.xpc.launchd/disabled.plist and
disabled.501.plist) with the display jobs the boot handoff work disables
(com.apple.preference.displays.MirrorDisplays and com.apple.displaypolicyd). "default" is a no-op so
display-acceptance.sh can always call it.
"""
import os
import plistlib
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
TOOL = os.path.join(REPO, "tools", "disk", "display-stable.py")
LABELS = ("com.apple.preference.displays.MirrorDisplays", "com.apple.displaypolicyd")


def run(mnt, *args):
    return subprocess.run([sys.executable, "-I", TOOL, mnt] + list(args),
                          capture_output=True, text=True)


def make_mnt(entries=None):
    mnt = tempfile.mkdtemp(prefix="display-stable-")
    if entries is not None:
        d = os.path.join(mnt, "private/var/db/com.apple.xpc.launchd")
        os.makedirs(d)
        with open(os.path.join(d, "disabled.501.plist"), "wb") as f:
            plistlib.dump(entries, f, fmt=plistlib.FMT_BINARY)
    return mnt


def load(mnt, name):
    path = os.path.join(mnt, "private/var/db/com.apple.xpc.launchd", name)
    with open(path, "rb") as f:
        return plistlib.load(f)


def test_default_is_a_noop():
    mnt = make_mnt()
    r = run(mnt, "default")
    assert r.returncode == 0, r.stdout + r.stderr
    assert not os.path.exists(os.path.join(mnt, "private/var/db/com.apple.xpc.launchd/disabled.plist"))


def test_stable_disables_the_display_jobs_and_keeps_other_entries():
    mnt = make_mnt({"com.example.other": True})
    r = run(mnt, "stable")
    assert r.returncode == 0, r.stdout + r.stderr
    d501 = load(mnt, "disabled.501.plist")
    assert d501["com.example.other"] is True
    for label in LABELS:
        assert d501[label] is True, (label, d501)
    d0 = load(mnt, "disabled.plist")
    for label in LABELS:
        assert d0[label] is True, (label, d0)


def test_stable_is_idempotent():
    mnt = make_mnt()
    assert run(mnt, "stable").returncode == 0
    first = load(mnt, "disabled.plist")
    assert run(mnt, "stable").returncode == 0
    assert load(mnt, "disabled.plist") == first


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all display_stable tests passed")
