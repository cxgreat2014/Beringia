#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Install a probe program as a root LaunchDaemon in a mounted system image (bring-up experiments).

    probe-daemon.py [--agent | --aqua] [--keepalive] LABEL PROGRAM [ARG...] MOUNTPOINT

PROGRAM (a host path, e.g. a tools/macos/ build) is copied to /usr/local/libexec/beringia/ in the image and started
once at load by launchd with ARGs; its stdout and stderr go to /var/tmp/LABEL.log. Read the log after the run with
tools/debug/run-files.sh. Meant for `experiment.sh --image-patch`, which appends the mount point. The label must not
start with com.apple. With --agent it is a LaunchAgent instead (/Library/LaunchAgents), loaded into the loginwindow and
Aqua GUI sessions, so it can open windows; with --aqua only into the user's (Aqua) session, so it starts after a login.
An agent runs as that session's user, so the log file is made beforehand and writable by it.

--keepalive (agents only) adds KeepAlive {Crashed: true} and ThrottleInterval 10: the product capture agent runs
with --seconds 0 and is restarted after a crash, but an ordinary exit (exit 3 for a missing grant, exit 8 for a
missing host, or a deliberate stop) is not restarted. A probe that exits after N seconds must not use it, or
launchd would start it again.

--agent installs the program in both sessions, so two instances run at once. For a probe or agent that must own a
window or a capture surface (the Route C gates), use --aqua: one instance, in the user's session.
"""
import os
import plistlib
import re
import shutil
import sys

LIBEXEC = "usr/local/libexec/beringia"


def main():
    argv = sys.argv[1:]
    sessions = None
    keepalive = False
    while argv and argv[0] in ("--agent", "--aqua", "--keepalive"):
        if argv[0] == "--agent":
            # --agent: the loginwindow and the user's (Aqua) sessions; --aqua: the user's (Aqua) only
            sessions = ["LoginWindow", "Aqua"]
        elif argv[0] == "--aqua":
            sessions = ["Aqua"]
        else:
            keepalive = True
        argv = argv[1:]
    agent = sessions is not None
    if keepalive and not agent:
        sys.exit("--keepalive is for an agent (--agent or --aqua)")
    if len(argv) < 3:
        sys.exit(__doc__.strip().splitlines()[2].strip())
    label, program, args, mount = argv[0], argv[1], argv[2:-1], argv[-1]
    if not re.fullmatch(r"[A-Za-z0-9.-]+", label) or label.startswith("com.apple."):
        sys.exit("bad label %r" % label)
    if not os.path.isfile(program):
        sys.exit("no program %s" % program)
    if not os.path.isdir(os.path.join(mount, "System/Library")):
        sys.exit("%s does not look like a mounted system volume" % mount)

    libexec = os.path.join(mount, LIBEXEC)
    os.makedirs(libexec, exist_ok=True)
    target = os.path.join(libexec, os.path.basename(program))
    shutil.copyfile(program, target)
    os.chown(target, 0, 0)
    os.chmod(target, 0o755)

    log = "/var/tmp/%s.log" % label
    plist = {
        "Label": label,
        "ProgramArguments": ["/" + LIBEXEC + "/" + os.path.basename(program)] + args,
        "RunAtLoad": True,
        "StandardOutPath": log,
        "StandardErrorPath": log,
    }
    if agent:
        plist["LimitLoadToSessionType"] = sessions
        if keepalive:
            # Restart after a crash (a signal), not after an ordinary exit: a persistent TCC denial
            # (exit 3) or an unavailable host (exit 8) must not become a throttled restart loop.
            plist["KeepAlive"] = {"Crashed": True}
            plist["ThrottleInterval"] = 10
        # an agent runs as the session's user: the log must exist and be writable by it before launchd opens it
        logpath = os.path.join(mount, "private" + log)
        os.makedirs(os.path.dirname(logpath), exist_ok=True)
        open(logpath, "a").close()
        os.chmod(logpath, 0o666)
    path = os.path.join(mount, "Library", "LaunchAgents" if agent else "LaunchDaemons", label + ".plist")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        plistlib.dump(plist, f)
    os.chown(path, 0, 0)          # launchd refuses a daemon plist not owned by root or writable by others
    os.chmod(path, 0o644)
    print("probe %s (%s): %s %s -> %s" % (label, "agent" if agent else "daemon", target[len(mount):], " ".join(args), log))


if __name__ == "__main__":
    main()
