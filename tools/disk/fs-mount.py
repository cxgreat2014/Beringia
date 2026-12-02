#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Install beringia-mount, which mounts BeringiaFS's drives at boot, as a root LaunchDaemon in a mounted image (as root).

    fs-mount.py [--user NAME] PROGRAM DRIVE... MOUNTPOINT

PROGRAM is tools/fs/build.sh's beringia-mount. It goes to /usr/local/libexec/beringia/, and launchd starts it at boot
(org.beringia.fs): it mounts each DRIVE that Linux's beringia-fsd serves (tools/fs/beringia-fs.sh) at /Volumes/DRIVE
for NAME (default beringia, tools/disk/gui-user.py's account), trying again until the server answers, and unmounts
them at the shutdown. Its log is /var/tmp/org.beringia.fs.log. With the mount point last it fits
scripts/run/experiment.sh --image-patch.
"""
import os
import plistlib
import re
import shutil
import sys

LABEL = "org.beringia.fs"
LIBEXEC = "usr/local/libexec/beringia"


def main(argv):
    user = "beringia"
    if len(argv) >= 2 and argv[0] == "--user":
        user, argv = argv[1], argv[2:]
    if len(argv) < 3:
        sys.exit(__doc__.strip().splitlines()[2].strip())
    program, drives, mount = argv[0], argv[1:-1], argv[-1]
    if not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]*", user):
        sys.exit("fs-mount: bad user name %r" % user)
    for d in drives:
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9 _.-]{0,30}", d):
            sys.exit("fs-mount: bad drive name %r" % d)
    with open(program, "rb") as f:
        if f.read(4) not in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe"):
            sys.exit("fs-mount: %s is not a Mach-O program (tools/fs/build.sh builds one)" % program)
    if not os.path.isdir(os.path.join(mount, "System/Library")):
        sys.exit("fs-mount: %s does not look like a mounted system volume" % mount)

    libexec = os.path.join(mount, LIBEXEC)
    os.makedirs(libexec, exist_ok=True)
    target = os.path.join(libexec, "beringia-mount")
    shutil.copyfile(program, target)
    os.chown(target, 0, 0)
    os.chmod(target, 0o755)
    log = "/var/tmp/%s.log" % LABEL
    plist = {
        "Label": LABEL,
        "ProgramArguments": ["/" + LIBEXEC + "/beringia-mount", "-u", user] + drives,
        "RunAtLoad": True,
        "KeepAlive": True,
        "ThrottleInterval": 5,
        "ExitTimeOut": 30,              # time to unmount at the shutdown
        "StandardOutPath": log,
        "StandardErrorPath": log,
    }
    path = os.path.join(mount, "Library", "LaunchDaemons", LABEL + ".plist")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        plistlib.dump(plist, f)
    os.chown(path, 0, 0)
    os.chmod(path, 0o644)
    print("fs-mount: %s -> /%s/beringia-mount, drives %s for %s, log %s" % (LABEL, LIBEXEC, " ".join(drives), user, log))


if __name__ == "__main__":
    main(sys.argv[1:])
