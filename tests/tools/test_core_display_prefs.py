#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/disk/core-display-prefs.py: the CoreDisplay preference writes.

The tool writes com.apple.CoreDisplay preferences into a mounted macOS image (the system domain,
/Library/Preferences, which WindowServer reads as root). "1 1" turns on the DisplaySurfacePool path
(useIOP + the per-GPU switches + displaySurfaceUsesIOSurface); "1 0" is the default display acceptance configuration
and must write nothing; "0 0" turns useGPUWrangler off.
"""
import os
import plistlib
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
TOOL = os.path.join(REPO, "tools", "disk", "core-display-prefs.py")
PLIST = "Library/Preferences/com.apple.CoreDisplay.plist"
POOL_KEYS = ("useIOP", "useIOP_onNVIDIA", "useIOP_onAMD", "useIOP_onAPV", "useIOP_onIG",
             "displaySurfaceUsesIOSurface")


def run(mnt, *args):
    return subprocess.run([sys.executable, "-I", TOOL, mnt] + list(args),
                          capture_output=True, text=True)


def load(mnt):
    with open(os.path.join(mnt, PLIST), "rb") as f:
        return plistlib.load(f)


def test_iop_writes_the_pool_keys():
    mnt = tempfile.mkdtemp(prefix="core-display-iop-")
    r = run(mnt, "1", "1")
    assert r.returncode == 0, r.stdout + r.stderr
    d = load(mnt)
    for key in POOL_KEYS:
        assert d.get(key) is True, (key, d)


def test_default_writes_nothing():
    mnt = tempfile.mkdtemp(prefix="core-display-default-")
    r = run(mnt, "1", "0")
    assert r.returncode == 0, r.stdout + r.stderr
    assert not os.path.exists(os.path.join(mnt, PLIST))


def test_gpuwrangler_zero():
    mnt = tempfile.mkdtemp(prefix="core-display-gw-")
    r = run(mnt, "0", "0")
    assert r.returncode == 0, r.stdout + r.stderr
    d = load(mnt)
    assert d.get("useGPUWrangler") is False, d
    for key in POOL_KEYS:
        assert key not in d, (key, d)


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all core_display_prefs tests passed")
