#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Mount the Windows folders tools/net/beringia-share.sh shares, in macOS at boot (a mounted system image, as root).

    windows-share.py [--user NAME] CLIENT_CONF MOUNTPOINT

- CLIENT_CONF is the instance's client.conf from `beringia-share.sh prepare` (/run/beringia/share/client.conf, instance
  N: /run/beringiaN/share/): the server (the Linux end of the instance's link), the login, this run's password, the
  mount options and the share names. It is copied to /private/var/db/beringia/windows-share.conf,
  root:wheel 0600, so in macOS too only root reads it. Each run's image copy gets the password of that run.
- tools/net/share-mount.sh becomes the LaunchDaemon org.beringia.windows-share (/usr/local/libexec/beringia/), which
  mounts every share for NAME at /Volumes/SHARE once the server answers, and unmounts them at the shutdown; its log is
  /var/tmp/org.beringia.windows-share.log.
- NAME's Finder shows connected servers on the desktop (com.apple.finder ShowMountedServersOnDesktop).
- The mount options are client.conf's (options=, default soft; see share-mount.sh).

NAME (default beringia) is gui-user.py's account, which must exist: run this after gui-user.py.
"""
import os
import plistlib
import re
import shutil
import sys

LABEL = "org.beringia.windows-share"
LIBEXEC = "usr/local/libexec/beringia"


def main(argv):
    name = "beringia"
    if len(argv) > 2 and argv[0] == "--user":
        name, argv = argv[1], argv[2:]
    if len(argv) != 2:
        sys.exit("usage: windows-share.py [--user NAME] CLIENT_CONF MOUNTPOINT")
    conf, root = argv
    if not os.path.isdir(os.path.join(root, "System/Library")):
        sys.exit("%s does not look like a mounted system volume" % root)
    with open(conf) as f:
        text = f.read()
    keys = dict(l.split("=", 1) for l in text.splitlines() if "=" in l and not l.startswith("share="))
    if not re.fullmatch(r"[a-z,=0-9]*", keys.get("options", "")):
        sys.exit("%s: unexpected mount options %r" % (conf, keys["options"]))
    shares = [l[6:] for l in text.splitlines() if l.startswith("share=")]
    if not all(keys.get(k) for k in ("host", "user", "password")) or not shares:
        sys.exit("%s: want host=, user=, password= and share= lines (beringia-share.sh prepare)" % conf)
    # share-mount.sh puts these into an smb:// URL and mount point names as they are
    if not re.fullmatch(r"[A-Za-z0-9]+", keys["password"]) or not all(
            re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", s) for s in shares):
        sys.exit("%s: unexpected characters in the password or a share name" % conf)

    nodes = os.path.join(root, "private/var/db/dslocal/nodes/Default/users")
    upath = os.path.join(nodes, name + ".plist")
    if not os.path.exists(upath):
        sys.exit("windows-share: no account %s in the image (tools/disk/gui-user.py first)" % name)
    with open(upath, "rb") as f:
        account = plistlib.load(f)
    uid, gid = int(account["uid"][0]), int(account["gid"][0])
    home = os.path.join(root, account["home"][0].lstrip("/"))

    # the credentials: root only
    db = os.path.join(root, "private/var/db/beringia")
    os.makedirs(db, exist_ok=True)
    os.chown(db, 0, 0)
    os.chmod(db, 0o700)
    target = os.path.join(db, "windows-share.conf")
    fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(text)
    os.chown(target, 0, 0)
    os.chmod(target, 0o600)

    libexec = os.path.join(root, LIBEXEC)
    os.makedirs(libexec, exist_ok=True)
    script = os.path.join(libexec, "share-mount.sh")
    shutil.copyfile(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../net/share-mount.sh"), script)
    os.chown(script, 0, 0)
    os.chmod(script, 0o755)

    log = "/var/tmp/%s.log" % LABEL
    plist = {
        "Label": LABEL,
        "ProgramArguments": ["/bin/sh", "/" + LIBEXEC + "/share-mount.sh", name],
        "RunAtLoad": True,
        "StandardOutPath": log,
        "StandardErrorPath": log,
        # share-mount.sh unmounts on SIGTERM; a server that is already gone must not hold the shutdown long
        "ExitTimeOut": 15,
    }
    path = os.path.join(root, "Library/LaunchDaemons", LABEL + ".plist")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        plistlib.dump(plist, f)
    os.chown(path, 0, 0)          # launchd refuses a daemon plist not owned by root or writable by others
    os.chmod(path, 0o644)

    # Finder: connected servers on the desktop, so the shares show without opening a window
    prefs = os.path.join(home, "Library/Preferences")
    finder = os.path.join(prefs, "com.apple.finder.plist")
    value = {}
    if os.path.exists(finder):
        with open(finder, "rb") as f:
            value = plistlib.load(f)
    value["ShowMountedServersOnDesktop"] = True
    os.makedirs(prefs, exist_ok=True)
    with open(finder, "wb") as f:
        plistlib.dump(value, f, fmt=plistlib.FMT_BINARY)
    os.chown(finder, uid, gid)
    os.chmod(finder, 0o600)
    print("windows-share: %s for %s at %s from //%s@%s (%s)" % (
        LABEL, name, ", ".join("/Volumes/" + s for s in shares), keys["user"], keys["host"], log))


if __name__ == "__main__":
    main(sys.argv[1:])
