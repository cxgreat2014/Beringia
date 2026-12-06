#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
# Disable (or re-enable) launchd jobs on a mounted macOS system volume, through launchd's own override database: the
# job's plist stays untouched, so --undo is exact.
#
#   tools/disk/launchd-disabled.py [--undo | --enable] [--user UID] LABEL... ROOT
#
# The system domain's overrides are /private/var/db/com.apple.xpc.launchd/disabled.plist; a user's (its gui/UID and
# user/UID domains: LaunchAgents) are disabled.UID.plist next to it, as `launchctl disable gui/UID/LABEL` writes them.
# macOS 26's launchd reads both ("%s/disabled.plist", "%s/disabled.%u.plist" in /sbin/launchd of 25A353). An entry is
# LABEL -> true (disabled) or false (enabled even though the job's plist says Disabled, as Remote Login's ssh.plist
# does); --enable writes false, --undo removes the entry.
#
# ROOT is the volume's mount point (last, so that scripts/run/experiment.sh --image-patch can append it; for a
# container, its Data volume's, as tools/disk/container-mount.sh mounts it read-write). Prints the labels disabled and
# enabled afterwards. Keeps the file's format (binary or XML). Standard library only; run it with python3 -I. Other
# tools import update() (tools/disk/remote-login.py, hosted-settings.py).
import os
import plistlib
import sys


def path_for(root, uid=None):
    name = "disabled.plist" if uid is None else "disabled.%d.plist" % uid
    return os.path.join(root, "private", "var", "db", "com.apple.xpc.launchd", name)


def update(root, labels, value, uid=None):
    """Set each label's override to value (True: disabled, False: enabled, None: no override). Returns the dict."""
    # a single-volume image's root, or a container's Data volume (where private/var/db is)
    if not os.path.isdir(os.path.join(root, "System", "Library")) and \
       not os.path.isdir(os.path.join(root, "private", "var", "db")):
        raise SystemExit("error: %s is not the root of a macOS system volume" % root)
    path = path_for(root, uid)
    d, fmt = {}, plistlib.FMT_XML
    if os.path.exists(path):
        raw = open(path, "rb").read()
        fmt = plistlib.FMT_BINARY if raw.startswith(b"bplist") else plistlib.FMT_XML
        d = plistlib.loads(raw)
    for label in labels:
        if value is None:
            d.pop(label, None)
        else:
            d[label] = value
    if value is None and not d:
        # no overrides: launchd reads a missing file the same way, and this leaves --undo nothing behind
        try:
            os.unlink(path)
        except FileNotFoundError:
            pass
    else:
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            plistlib.dump(d, f, fmt=fmt)
        if os.geteuid() == 0:
            os.chown(path, 0, 0)     # root:wheel 0644, as launchd keeps it
        os.chmod(path, 0o644)
    return d


def main(argv):
    value, uid = True, None
    while argv and argv[0].startswith("--"):
        if argv[0] == "--undo":
            value, argv = None, argv[1:]
        elif argv[0] == "--enable":
            value, argv = False, argv[1:]
        elif argv[0] == "--user" and len(argv) > 1 and argv[1].isdigit():
            uid, argv = int(argv[1]), argv[2:]
        else:
            sys.exit("usage: launchd-disabled.py [--undo | --enable] [--user UID] LABEL... ROOT")
    if len(argv) < 2:
        sys.exit("usage: launchd-disabled.py [--undo | --enable] [--user UID] LABEL... ROOT")
    *labels, root = argv
    d = update(root, labels, value, uid)
    print("%s: disabled %s, enabled %s" % (os.path.basename(path_for(root, uid)),
                                           sorted(k for k, v in d.items() if v),
                                           sorted(k for k, v in d.items() if not v)))


if __name__ == "__main__":
    main(sys.argv[1:])
