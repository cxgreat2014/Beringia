#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Install beringia-chand, macOS's end of the console channel, as a root LaunchDaemon in a mounted image (as root).

    chan-daemon.py [--user NAME] PROGRAM MOUNTPOINT

PROGRAM is tools/beringia/build.sh's beringia-chand. It goes to /usr/local/libexec/beringia/ and launchd keeps it
running (org.beringia.chand: started at boot, restarted if it exits). It holds /dev/beringia-chan, which
native/macos/kexts/BeringiaChannel makes, and runs what Linux's tools/beringia/beringia asks for; a session that names no user runs
as NAME (default beringia, tools/disk/gui-user.py's account; root if the image has no such account). Its log is
/var/tmp/org.beringia.chand.log (tools/debug/run-files.sh reads it after a run). With the mount point last it fits
scripts/run/experiment.sh --image-patch.
"""
import os
import plistlib
import re
import shutil
import sys

LABEL = "org.beringia.chand"
LIBEXEC = "usr/local/libexec/beringia"


def main(argv):
    user = "beringia"
    if len(argv) >= 2 and argv[0] == "--user":
        user, argv = argv[1], argv[2:]
    if len(argv) != 2:
        sys.exit(__doc__.strip().splitlines()[2].strip())
    program, mount = argv
    if not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]*", user):
        sys.exit("chan-daemon: bad user name %r" % user)
    if not os.path.isfile(program):
        sys.exit("chan-daemon: no program %s (tools/beringia/build.sh)" % program)
    with open(program, "rb") as f:
        if f.read(4) not in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe"):
            sys.exit("chan-daemon: %s is not a Mach-O program (tools/beringia/build.sh builds one)" % program)
    if not os.path.isdir(os.path.join(mount, "System/Library")):
        sys.exit("chan-daemon: %s does not look like a mounted system volume" % mount)

    libexec = os.path.join(mount, LIBEXEC)
    os.makedirs(libexec, exist_ok=True)
    target = os.path.join(libexec, "beringia-chand")
    shutil.copyfile(program, target)
    os.chown(target, 0, 0)
    os.chmod(target, 0o755)

    log = "/var/tmp/%s.log" % LABEL
    plist = {
        "Label": LABEL,
        "ProgramArguments": ["/" + LIBEXEC + "/beringia-chand", "-u", user],
        "RunAtLoad": True,
        "KeepAlive": True,
        "ThrottleInterval": 5,
        # without it launchd gives a daemon its default limits on CPU and I/O, and under load (the minute after a
        # login) a command asked for over the channel waits tens of seconds for its turn
        "ProcessType": "Interactive",
        "StandardOutPath": log,
        "StandardErrorPath": log,
    }
    path = os.path.join(mount, "Library", "LaunchDaemons", LABEL + ".plist")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        plistlib.dump(plist, f)
    os.chown(path, 0, 0)          # launchd refuses a daemon plist not owned by root or writable by others
    os.chmod(path, 0o644)
    print("chan-daemon: %s -> /%s/beringia-chand, sessions as %s, log %s" % (LABEL, LIBEXEC, user, log))


if __name__ == "__main__":
    main(sys.argv[1:])
