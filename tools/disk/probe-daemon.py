#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Install a probe program as a root LaunchDaemon in a mounted system image (bring-up experiments).

    probe-daemon.py [--agent | --aqua | --session NAME] [--keepalive | --interval SECONDS] LABEL PROGRAM [ARG...] MNT

PROGRAM (a host path, e.g. a tools/macos/ build) is copied to /usr/local/libexec/beringia/ in the image and started
once at load by launchd with ARGs; its stdout and stderr go to /var/tmp/LABEL.log. Read the log after the run with
tools/debug/run-files.sh. Meant for `experiment.sh --image-patch`, which appends the mount point. The label must not
start with com.apple. With --agent it is a LaunchAgent instead (/Library/LaunchAgents), loaded into the loginwindow and
Aqua GUI sessions, so it can open windows; with --aqua only into the user's (Aqua) session, so it starts after a login.
--session NAME loads the agent into one session type of launchctl(1)'s -S: Aqua (its default; the same as --aqua),
LoginWindow (while the login window shows, before a login; such agents run as root) or Background. An agent runs as
that session's user, so the log file is made beforehand and writable by it.

--keepalive (agents only) adds KeepAlive {Crashed: true} and ThrottleInterval 10: the product capture agent runs
with --seconds 0 and is restarted after a crash, but an ordinary exit (exit 3 for a missing grant, exit 8 for a
missing host, or a deliberate stop) is not restarted. A probe that exits after N seconds must not use it, or
launchd would start it again.

--interval SECONDS adds StartInterval SECONDS, for a probe that takes a snapshot and exits: launchd starts it again
every SECONDS, and skips a firing while it still runs. It also sets ThrottleInterval to SECONDS, since launchd by
default spawns a job at most once every 10 s (launchd.plist(5)), which would stretch a shorter interval.

--agent installs the program in both sessions, so two instances run at once, writing one log. For a probe or agent
that must own a window or a capture surface (the Route C gates), use --aqua: one instance, in the user's session.
The same program in two sessions needs two labels (the label names the plist and the log), e.g. --aqua
org.beringia.windowlist and --session LoginWindow --interval 2 org.beringia.windowlist-lw. An install under a label
the image already has for another session or as the other kind of job is refused; the same install again is not.
"""
import os
import plistlib
import re
import shutil
import sys

LIBEXEC = "usr/local/libexec/beringia"
# The session types launchctl(1) -S names for a per-user launchd ("Relevant sessions are Aqua (the default),
# Background and LoginWindow"). A misspelt one would load the agent into no session at all.
SESSIONS = ("Aqua", "LoginWindow", "Background")


def parse_args(argv):
    """The options and operands of a command line (without the program name); exits with a message on a bad one."""
    o = {"sessions": None, "keepalive": False, "interval": None}
    while argv and argv[0] in ("--agent", "--aqua", "--session", "--keepalive", "--interval"):
        flag, argv = argv[0], argv[1:]
        if flag in ("--agent", "--aqua", "--session") and o["sessions"] is not None:
            sys.exit("one of --agent, --aqua and --session, once")
        if flag == "--agent":
            # --agent: the loginwindow and the user's (Aqua) sessions; --aqua: the user's (Aqua) only
            o["sessions"] = ["LoginWindow", "Aqua"]
        elif flag == "--aqua":
            o["sessions"] = ["Aqua"]
        elif flag == "--keepalive":
            o["keepalive"] = True
        elif flag == "--session":
            if not argv or argv[0] not in SESSIONS:
                sys.exit("--session takes one of %s" % ", ".join(SESSIONS))
            o["sessions"], argv = [argv[0]], argv[1:]
        else:
            if not argv or not re.fullmatch(r"[0-9]+", argv[0]) or int(argv[0]) < 1:
                sys.exit("--interval takes a whole number of seconds, at least 1")
            o["interval"], argv = int(argv[0]), argv[1:]
    if o["keepalive"] and o["sessions"] is None:
        sys.exit("--keepalive is for an agent (--agent, --aqua or --session)")
    if o["keepalive"] and o["interval"] is not None:
        sys.exit("--keepalive keeps a program running, --interval starts again one that exits: not both")
    if len(argv) < 3:
        sys.exit(__doc__.strip().splitlines()[2].strip())
    o["label"], o["program"], o["args"], o["mount"] = argv[0], argv[1], argv[2:-1], argv[-1]
    if not re.fullmatch(r"[A-Za-z0-9.-]+", o["label"]) or o["label"].startswith("com.apple."):
        sys.exit("bad label %r" % o["label"])
    return o


def make_plist(o):
    """The launchd job of parsed options o: a LaunchDaemon's, or a LaunchAgent's when o["sessions"] is set."""
    log = "/var/tmp/%s.log" % o["label"]
    plist = {
        "Label": o["label"],
        "ProgramArguments": ["/" + LIBEXEC + "/" + os.path.basename(o["program"])] + o["args"],
        "RunAtLoad": True,
        "StandardOutPath": log,
        "StandardErrorPath": log,
    }
    if o["interval"] is not None:
        # launchd.plist(5): StartInterval starts the job every N seconds; ThrottleInterval, by default 10 s, is the
        # least time between two spawns, so it must not exceed the interval
        plist["StartInterval"] = o["interval"]
        plist["ThrottleInterval"] = o["interval"]
    if o["sessions"] is not None:
        plist["LimitLoadToSessionType"] = o["sessions"]
        if o["keepalive"]:
            # Restart after a crash (a signal), not after an ordinary exit: a persistent TCC denial
            # (exit 3) or an unavailable host (exit 8) must not become a throttled restart loop.
            plist["KeepAlive"] = {"Crashed": True}
            plist["ThrottleInterval"] = 10
    return plist


def job_kind(sessions):
    """A job as this tool installs it: a daemon (sessions None) or an agent for LimitLoadToSessionType sessions."""
    if sessions is None:
        return "a daemon"
    return "an agent for %s" % ("+".join(sessions) or "no session type")


def installed_kinds(mount, label):
    """job_kind() of each launchd plist the image at mount already has under label."""
    kinds = []
    for folder, agent in (("LaunchAgents", True), ("LaunchDaemons", False)):
        path = os.path.join(mount, "Library", folder, label + ".plist")
        if os.path.exists(path):
            with open(path, "rb") as f:
                sessions = plistlib.load(f).get("LimitLoadToSessionType", []) if agent else None
            kinds.append(job_kind([sessions] if isinstance(sessions, str) else sessions))
    return kinds


def install(o):
    """Copy the program into the image at o["mount"] and write its launchd plist there; returns the plist's path."""
    mount = o["mount"]
    if not os.path.isfile(o["program"]):
        sys.exit("no program %s" % o["program"])
    if not os.path.isdir(os.path.join(mount, "System/Library")):
        sys.exit("%s does not look like a mounted system volume" % mount)
    agent = o["sessions"] is not None
    # The label names the plist and the log: a job of another kind or session under a label already installed would
    # replace that job's plist (or sit beside it as the other kind) and write into its log. Refuse before writing.
    kind = job_kind(o["sessions"])
    for old in installed_kinds(mount, o["label"]):
        if old != kind:
            sys.exit("%s is already %s in this image; %s needs a label of its own (the label names the plist and "
                     "the log)%s" % (o["label"], old, kind,
                                     ", e.g. %s-lw" % o["label"] if o["sessions"] == ["LoginWindow"] else ""))

    libexec = os.path.join(mount, LIBEXEC)
    os.makedirs(libexec, exist_ok=True)
    target = os.path.join(libexec, os.path.basename(o["program"]))
    shutil.copyfile(o["program"], target)
    os.chown(target, 0, 0)
    os.chmod(target, 0o755)

    plist = make_plist(o)
    log = plist["StandardOutPath"]
    if agent:
        # an agent runs as the session's user: the log must exist and be writable by it before launchd opens it
        logpath = os.path.join(mount, "private" + log)
        os.makedirs(os.path.dirname(logpath), exist_ok=True)
        open(logpath, "a").close()
        os.chmod(logpath, 0o666)
    path = os.path.join(mount, "Library", "LaunchAgents" if agent else "LaunchDaemons", o["label"] + ".plist")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        plistlib.dump(plist, f)
    os.chown(path, 0, 0)          # launchd refuses a daemon plist not owned by root or writable by others
    os.chmod(path, 0o644)
    print("probe %s (%s): %s %s -> %s" % (o["label"], "agent" if agent else "daemon", target[len(mount):],
                                          " ".join(o["args"]), log))
    return path


def main():
    install(parse_args(sys.argv[1:]))


if __name__ == "__main__":
    main()
