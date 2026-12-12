#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""phases.py: say when a booting instance reaches each phase, from what the running system shows.

    tools/beringia/phases.py [-i N] [--timeout SECS]

One line a phase, printed when the phase is reached, in this order (SECONDS: since this program started):

    BERINGIA_PHASE <phase> done <SECONDS>

    modules       both kernel modules of the instance are loaded (/proc/modules)
    kernel        XNU has started Beringia's kexts: the console channel's driver made its first host call
                  (native/macos/kexts/BeringiaChannel probes the host when it starts; native/linux/host/chan.c counts the calls in
                  /sys/class/misc/beringia-chanN/stats, guest_calls), about 3 s into the boot
    windowserver  a WindowServer process exists
    login         /dev/console belongs to a user account (uid 501 or more: loginwindow gives it to whoever logs in)
    desktop       the Dock and Finder are running

Nothing is inferred: a phase that no signal shows is not printed. The modules and the kernel are seen from this side.
The three phases after them are asked of macOS through the console channel (tools/beringia/beringia exec; macOS's
end is beringia-chand, which scripts/run/desktop.sh installs in the run's snapshot), one command that waits for each in
turn; when the channel does not answer yet, or breaks, the command is started again. launchd starts the daemon some
12 to 17 s into the boot, after its own services, so windowserver is reported then, later than WindowServer started
(tools/perf/boot-timeline.py gives its time from the logs after the run); a login or a desktop after that moment is
reported when it happens. None of the checks depends on the boot arguments (a quiet boot prints nothing to wait for)
or on the display path.

Ends with 0 when the desktop is reached. Otherwise the last line names the phase that was not reached,

    BERINGIA_PHASE <phase> failed <SECONDS> <why>

and the exit status is 1 (--timeout passed, default 600 s) or 2 (the run ended: the modules are gone, or XNU halted).
Run it as the user the channel's device belongs to (the tree's owner). Standard library only; run it with python3 -I.
"""
import argparse
import os
import select
import shlex
import subprocess
import sys
import time

PHASES = ("modules", "kernel", "windowserver", "login", "desktop")
# What macOS runs (/bin/zsh -f): each phase is waited for only after the one before it. The waiting itself starts no
# process: a launch costs this macOS some 30 ms of CPU (docs/research/2026-12-12-boot-record.md), and a loop of pgrep,
# stat and sleep five times a second took a fifth of a CPU through the login. zsh's own stat and zselect do the
# looking and the sleeping (the external ones only if a module is missing); pgrep runs every 0.3 s, and only where no
# builtin can look: for WindowServer, which is there by the time the channel answers, and from the login to the desktop.
GUEST = """zmodload zsh/stat zsh/zselect 2> /dev/null
nap() { zselect -t $1 2> /dev/null; (( $? == 1 )) || /bin/sleep 0.$1 }
until /usr/bin/pgrep -x WindowServer > /dev/null; do nap 30; done; print windowserver
until { zstat -A u +uid /dev/console 2> /dev/null || u=($(/usr/bin/stat -f %u /dev/console)) } && (( ${u[1]:-0} >= 501 )); do nap 20; done; print login
until r=$(/usr/bin/pgrep -lx 'Dock|Finder') && [[ $r == *Dock* && $r == *Finder* ]]; do nap 30; done; print desktop
"""
HERE = os.path.dirname(os.path.realpath(__file__))


def loaded_modules(sfx):
    """Which of the instance's two modules /proc/modules lists: a set of "host", "xnu"."""
    want = {"beringia_host" + sfx: "host", "beringia_xnu" + sfx: "xnu"}
    try:
        with open(os.environ.get("BERINGIA_PROC_MODULES", "/proc/modules"), encoding="utf-8", errors="replace") as f:
            return {want[m] for m in (line.split(" ", 1)[0] for line in f) if m in want}
    except OSError:
        return set()


def halted(sfx):
    """Whether the loader says XNU halted (native/linux/loader/main.c, the state parameter: a panic, or macOS shut down)."""
    path = os.path.join(os.environ.get("BERINGIA_SYSFS", "/sys"), "module", "beringia_xnu" + sfx, "parameters/state")
    try:
        with open(path, encoding="utf-8") as f:
            return f.read().strip() == "halted"
    except OSError:
        return False


def guest_calls(sfx):
    """How many host calls macOS's end of the console channel has made (native/linux/host/chan.c's stats); 0 when it says none."""
    path = os.path.join(os.environ.get("BERINGIA_SYSFS", "/sys"), "class/misc", "beringia-chan" + sfx, "stats")
    try:
        with open(path, encoding="utf-8") as f:
            words = f.read().split()
        return int(words[words.index("guest_calls") + 1])
    except (OSError, ValueError, IndexError):
        return 0


def guest_command(instance):
    """The command that asks macOS: BERINGIA_PHASES_EXEC (a shell command line; the tests' stand-in), else the channel."""
    fake = os.environ.get("BERINGIA_PHASES_EXEC")
    if fake:
        return shlex.split(fake)
    return [sys.executable, "-I", os.path.join(HERE, "beringia"), "-i", str(instance), "--wait", "5",
            "exec", "-n", "--", "/bin/zsh", "-f", "-c", GUEST]


class Guest:
    """The command in macOS, started again when it ends before the desktop: tokens() gives the lines it has printed."""

    def __init__(self, argv):
        self.argv, self.proc, self.buf, self.retry_at = argv, None, b"", 0.0

    def tokens(self, wait):
        if self.proc is None:
            if time.monotonic() < self.retry_at:
                time.sleep(wait)
                return []
            self.proc = subprocess.Popen(self.argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                         stderr=subprocess.DEVNULL)
            self.buf = b""
        fd = self.proc.stdout.fileno()
        if not select.select([fd], [], [], wait)[0]:
            return []
        data = os.read(fd, 4096)
        if not data:        # it ended: the channel did not answer, or broke
            self.close()
            self.retry_at = time.monotonic() + 0.5
            return []
        self.buf += data
        *lines, self.buf = self.buf.split(b"\n")
        return [line.decode("utf-8", "replace").strip() for line in lines]

    def close(self):
        if self.proc is not None:
            if self.proc.poll() is None:
                self.proc.kill()
            self.proc.stdout.close()
            self.proc.wait()
            self.proc = None


def watch(instance, timeout, out=sys.stdout):
    sfx = str(instance) if instance else ""
    t0 = time.monotonic()
    done = 0                    # how many phases are reached

    def say(state, why=""):
        out.write("BERINGIA_PHASE %s %s %.1f%s\n" % (PHASES[done], state, time.monotonic() - t0, why and " " + why))
        out.flush()

    guest = Guest(guest_command(instance))
    try:
        while done < len(PHASES):
            if time.monotonic() - t0 > timeout:
                say("failed", "not reached within %g s" % timeout)
                return 1
            mods = loaded_modules(sfx)
            if done == 0:
                if mods == {"host", "xnu"}:
                    say("done")
                    done = 1
                else:
                    time.sleep(0.2)
                continue
            if "xnu" not in mods:
                say("failed", "the run ended: the modules are not loaded any more")
                return 2
            if halted(sfx):
                say("failed", "XNU halted (a panic, or macOS shut down)")
                return 2
            if done == 1:
                if guest_calls(sfx) > 0:
                    say("done")
                    done = 2
                else:
                    time.sleep(0.2)
                continue
            for token in guest.tokens(0.5):
                if done < len(PHASES) and token == PHASES[done]:    # phases already reached are printed again
                    say("done")                                      # when the command is started again
                    done += 1
        return 0
    finally:
        guest.close()


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("-i", "--instance", type=int, default=int(os.environ.get("BERINGIA_INSTANCE") or 0),
                   help="the hosted instance (default: BERINGIA_INSTANCE, else 0)")
    p.add_argument("--timeout", type=float, default=600, help="give up after this many seconds (default 600)")
    args = p.parse_args()
    return watch(args.instance, args.timeout)


if __name__ == "__main__":
    sys.exit(main())
