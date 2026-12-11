#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Did a warm-up boot still do work that only a first boot does? Read from that boot's unified log.

    warm-converged.py UNIFIEDLOG

UNIFIEDLOG is the boot's decoded unified log (tools/debug/harvest.sh: unifiedlog.jsonl.gz, one JSON object per entry
after a header line; plain or gzip). tools/disk/warm-golden.sh boots the image again until this says a boot did none:
every run is a snapshot of the golden image and is thrown away, so first-time work the golden image still holds is paid
by every run, where a Mac pays it once. What counts (docs/research/2026-12-12-boot-record.md, section 9):

  first-login         loginwindow makes the login keychain: the user had never logged in
  wallpaper-download  the aerial wallpaper's full-length video is fetched in the background; the wallpaper is that
                      file from the next boot on
  wallpaper-frame     the wallpaper's first frame is not in its image cache, so the video is decoded for it while
                      the Dock, and with it loginwindow, waits for the wallpaper (the cache is written afterwards)

Prints one line per kind of work found, or "converged"; exit 0 when the boot did none, 1 when it did some, 2 when the
log cannot be read or holds no login (an empty log proves nothing)."""
import gzip
import json
import re
import sys

LOGIN = ("loginwindow", re.compile(r"login state: FinderEtcLaunched"))
FIRST_TIME = (
    ("first-login", "loginwindow", re.compile(r"Creating login keychain")),
    ("wallpaper-download", "WallpaperAerialsExtension", re.compile(r"Attempting to download full length default aerial")),
    ("wallpaper-frame", "WallpaperAerialsExtension", re.compile(r"Image cache lookup.*Failed to create image source")),
)


def entries(path):
    """(process name, message) of every entry; lines that are not JSON objects with both are skipped."""
    with open(path, "rb") as f:
        zipped = f.read(2) == b"\x1f\x8b"
    with (gzip.open if zipped else open)(path, "rt", errors="replace") as f:
        for line in f:
            try:
                o = json.loads(line)
            except ValueError:
                continue
            if isinstance(o, dict) and isinstance(o.get("process"), str):
                yield o["process"].rsplit("/", 1)[-1], o.get("message") or ""


def scan(path):
    """(logged in?, {kind: [count, first message]}) for one log."""
    login = False
    found = {}
    for proc, msg in entries(path):
        if proc == LOGIN[0] and LOGIN[1].search(msg):
            login = True
        for kind, who, pat in FIRST_TIME:
            if proc == who and pat.search(msg):
                found.setdefault(kind, [0, msg])[0] += 1
    return login, found


def main(argv):
    if len(argv) != 2:
        print(__doc__.split("\n\n")[1].strip(), file=sys.stderr)
        return 2
    try:
        login, found = scan(argv[1])
    except (OSError, EOFError) as e:
        print(f"warm-converged: {argv[1]}: {e}", file=sys.stderr)
        return 2
    if not login:
        print(f"warm-converged: {argv[1]}: no login in this log", file=sys.stderr)
        return 2
    if not found:
        print("converged: no first-time work in this boot's log")
        return 0
    for kind, _, _ in FIRST_TIME:
        if kind in found:
            n, msg = found[kind]
            print(f"first-time work: {kind}: {n} ({' '.join(msg.split())[:120]})")
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
