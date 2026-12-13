#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The console channel without macOS: beringia-chand built for Linux, the real CLI and multiplexer.

    tests/chan/loopback.py [--daemon PATH] [--keep DIR]                     # over a Unix socket (any user)
    tests/chan/loopback.py --daemon PATH --device HOST_DEV GUEST_DEV        # through native/linux/host/chan.c (tests/chan/run.sh)

Without --daemon it builds tools/beringia/chand.c with cc. Over a socket the daemon serves `-l SOCKET` and the CLI uses
--chan unix:SOCKET; with --device the daemon holds GUEST_DEV (beringia_chantest.ko's stand-in for the kext) and the
CLI HOST_DEV (native/linux/host/chan.c's device), so the stream crosses the real host code, resets included.

One PASS or FAIL line per check; the exit status is the number of failures. Every command has a time limit.
"""
import argparse
import importlib.machinery
import importlib.util
import os
import pty
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
CLI = os.path.join(ROOT, "tools", "beringia", "beringia")
fails = 0


def res(name, ok, detail=""):
    global fails
    print("%-4s %-24s %s" % ("PASS" if ok else "FAIL", name, detail), flush=True)
    if not ok:
        fails += 1


class Env:
    def __init__(self, args, work):
        self.args, self.work = args, work
        self.daemon = None
        # a Unix socket's path has at most 107 bytes: the socket goes into a short directory of its own
        self.sockdir = None if args.device else tempfile.mkdtemp(prefix="bch-", dir="/tmp")
        self.chan = args.device[0] if args.device else "unix:" + os.path.join(self.sockdir, "sock")
        # the multiplexer's socket goes into a private runtime directory of the test's own
        self.xdg = tempfile.mkdtemp(prefix="bxdg-", dir="/tmp")
        self.env = dict(os.environ, BERINGIA_MUX_LOG=os.path.join(work, "mux.log"), BERINGIA_MUX_DIR=self.xdg)

    def start_daemon(self):
        log = open(os.path.join(self.work, "chand.log"), "ab")
        argv = [self.args.daemon, "-v"]
        argv += [self.args.device[1]] if self.args.device else ["-l", self.chan[5:]]
        self.daemon = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        log.close()
        if not self.args.device:
            for _ in range(50):
                if os.path.exists(self.chan[5:]):
                    break
                time.sleep(0.05)

    def stop_daemon(self, sig=signal.SIGTERM):
        if self.daemon:
            self.daemon.send_signal(sig)
            try:
                self.daemon.wait(5)
            except subprocess.TimeoutExpired:
                self.daemon.kill()
                self.daemon.wait()
            self.daemon = None

    def cli(self, *argv):
        return [sys.executable, "-I", CLI, "--chan", self.chan, "--wait", "10"] + list(argv)

    def run(self, *argv, stdin=b"", timeout=30):
        try:
            p = subprocess.run(self.cli(*argv), input=stdin, capture_output=True, timeout=timeout, env=self.env)
            return p.returncode, p.stdout, p.stderr
        except subprocess.TimeoutExpired as e:
            return "timeout", e.stdout or b"", e.stderr or b""

    def popen(self, *argv, **kw):
        return subprocess.Popen(self.cli(*argv), env=self.env, **kw)


def gone(marker, secs):
    """No process with this command line within secs."""
    end = time.monotonic() + secs
    while time.monotonic() < end:
        if subprocess.run(["pgrep", "-f", marker], capture_output=True).returncode != 0:
            return True
        time.sleep(0.2)
    return False


def appears(marker, secs):
    end = time.monotonic() + secs
    while time.monotonic() < end:
        if subprocess.run(["pgrep", "-f", marker], capture_output=True).returncode == 0:
            return True
        time.sleep(0.1)
    return False


def console(e, lines, secs=20):
    """`beringia console` on a pty, as a person would: type each line, collect what comes back."""
    pid, fd = pty.fork()
    if pid == 0:
        os.environ.update(e.env)
        os.environ["TERM"] = "dumb"
        os.execv(sys.executable, e.cli("console"))
    out = b""
    end = time.monotonic() + secs
    pending = list(lines)
    next_at = time.monotonic() + 1.5           # the login shell's start
    status = None
    while time.monotonic() < end:
        if pending and time.monotonic() >= next_at:
            os.write(fd, pending.pop(0))
            next_at = time.monotonic() + 0.7
        r, _, _ = select.select([fd], [], [], 0.1)
        if r:
            try:
                data = os.read(fd, 65536)
            except OSError:
                data = b""
            out += data
            if not data:
                end = min(end, time.monotonic() + 5)   # the terminal closed: the CLI has ended or is ending
                time.sleep(0.05)
        wpid, st = os.waitpid(pid, os.WNOHANG)
        if wpid:
            status = os.waitstatus_to_exitcode(st)
            break
    if status is None:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    os.close(fd)
    return status, out


def cli_module():
    """tools/beringia/beringia as a module, for the paths it computes."""
    loader = importlib.machinery.SourceFileLoader("beringia_cli", CLI)
    spec = importlib.util.spec_from_loader("beringia_cli", loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


def socket_checks(e):
    """The multiplexer's socket: nobody else's listener gets anything (batch 7 review)."""
    # a listener on the abstract name the multiplexer used before: the client never goes there
    spec = e.chan if e.chan.startswith("unix:") else os.path.realpath(e.chan)
    squat = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    squat.bind("\0beringia-mux:" + spec)
    squat.listen(4)
    rc, out, _ = e.run("exec", "echo", "not-for-the-squatter")
    r, _, _ = select.select([squat], [], [], 0.5)
    squat.close()
    res("squatter-gets-nothing", rc == 0 and out == b"not-for-the-squatter\n" and not r,
        "rc %s %r; a listener on the old abstract name got %s" % (rc, out, "a connection" if r else "nothing"))

    # a socket directory others can enter is refused, and nothing is sent
    xdg = tempfile.mkdtemp(prefix="bxdg-", dir="/tmp")
    os.mkdir(os.path.join(xdg, "beringia"), 0o755)
    os.chmod(os.path.join(xdg, "beringia"), 0o755)
    env = dict(e.env, BERINGIA_MUX_DIR=xdg)
    p = subprocess.run(e.cli("ping"), capture_output=True, timeout=30, env=env)
    res("shared-dir-refused", p.returncode == 255 and b"only you can enter" in p.stderr,
        "rc %s: %r" % (p.returncode, p.stderr.strip()[-120:]))
    shutil.rmtree(xdg, ignore_errors=True)

    # a socket in the right place, but another uid's: refused before a byte is sent (root only: it needs that uid)
    if os.geteuid() != 0:
        print("SKIP %-24s %s" % ("other-uid-refused", "needs root (a listener of another uid)"), flush=True)
        return
    xdg = tempfile.mkdtemp(prefix="bxdg-", dir="/tmp")
    env = dict(e.env, BERINGIA_MUX_DIR=xdg)
    saved = os.environ.get("BERINGIA_MUX_DIR")
    os.environ["BERINGIA_MUX_DIR"] = xdg
    path, _ = cli_module().mux_paths(0, e.chan)
    if saved is None:
        del os.environ["BERINGIA_MUX_DIR"]
    else:
        os.environ["BERINGIA_MUX_DIR"] = saved
    rfd, wfd = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(rfd)
        ls = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        ls.bind(path)                   # as root, in root's private directory
        os.setgid(65534)
        os.setuid(65534)                # SO_PEERCRED reports the credentials at listen()
        ls.listen(4)
        os.write(wfd, b"r")
        got = b""
        r, _, _ = select.select([ls], [], [], 15)
        if r:
            c, _ = ls.accept()
            c.settimeout(3)
            try:
                got = c.recv(65536)
            except OSError:
                pass
        os.write(wfd, b"%d" % len(got))
        os._exit(0)
    os.close(wfd)
    os.read(rfd, 1)
    p = subprocess.run(e.cli("exec", "echo", "secret-argv"), capture_output=True, timeout=30, env=env)
    os.waitpid(pid, 0)
    sent = os.read(rfd, 64)
    os.close(rfd)
    res("other-uid-refused", p.returncode == 255 and b"answers as uid 65534" in p.stderr and sent == b"0",
        "rc %s: %r; the listener received %s bytes" % (p.returncode, p.stderr.strip()[-100:], sent.decode()))
    shutil.rmtree(xdg, ignore_errors=True)


def checks(e):
    root = os.geteuid() == 0

    rc, out, err = e.run("ping")
    res("ping", rc == 0 and b"beringia-chand" in out, (out or err).decode(errors="replace").strip())

    rc, out, err = e.run("exec", "uname", "-a")
    res("exec-uname", rc == 0 and out.startswith(os.uname().sysname.encode()), "rc %s: %r" % (rc, out[:60]))

    rc, out, _ = e.run("exec", "tr", "a-z", "A-Z", stdin=b"hello from stdin\n")
    res("exec-stdin", rc == 0 and out == b"HELLO FROM STDIN\n", "rc %s: %r" % (rc, out))

    rc, out, err = e.run("exec", "sh", "-c", "echo out; echo err >&2; exit 7")
    res("exec-exit-status", rc == 7 and out == b"out\n" and err == b"err\n", "rc %s, %r, %r" % (rc, out, err))

    rc, _, err = e.run("exec", "no-such-command-here")
    res("exec-not-found", rc == 127 and b"no-such-command-here" in err, "rc %s: %r" % (rc, err.strip()))

    rc, _, _ = e.run("exec", "-n", "sh", "-c", "kill -TERM $$")
    res("exec-killed", rc == 128 + signal.SIGTERM, "rc %s" % rc)

    rc, out, _ = e.run("exec", "-C", "/", "-e", "BERINGIA_T=forty-two", "sh", "-c", 'pwd; echo "$BERINGIA_T"')
    res("exec-cwd-env", rc == 0 and out == b"/\nforty-two\n", "rc %s: %r" % (rc, out))

    rc, out, _ = e.run("exec", "-t", "sh", "-c", "test -t 0 && test -t 1 && echo on-a-tty")
    res("exec-tty", rc == 0 and b"on-a-tty" in out, "rc %s: %r" % (rc, out))

    if root:
        rc, out, _ = e.run("exec", "-u", "nobody", "id", "-un")
        res("exec-as-user", rc == 0 and out.strip() == b"nobody", "rc %s: %r" % (rc, out))
    rc, _, err = e.run("exec", "-u", "no-such-user-here", "true")
    res("exec-unknown-user", rc == 1 and b"no user" in err, "rc %s: %r" % (rc, err.strip()))

    data = os.urandom(5 << 20)
    t0 = time.monotonic()
    rc, out, _ = e.run("exec", "cat", stdin=data, timeout=120)
    dt = time.monotonic() - t0
    res("exec-5MiB-round-trip", rc == 0 and out == data, "rc %s, %d bytes back, %.2f s (%.1f MB/s each way)" %
        (rc, len(out), dt, len(data) / dt / 1e6))

    t0 = time.monotonic()
    rc, out, _ = e.run("exec", "-n", "head", "-c", str(32 << 20), "/dev/zero", timeout=120)
    dt = time.monotonic() - t0
    res("exec-32MiB-output", rc == 0 and len(out) == 32 << 20, "rc %s, %d bytes, %.2f s (%.1f MB/s)" %
        (rc, len(out), dt, len(out) / dt / 1e6))

    # Background output keeps its pipe open; the session ends a second after the command does.
    t0 = time.monotonic()
    rc, out, _ = e.run("exec", "-n", "sh", "-c", "sleep 37.25 & echo started")
    dt = time.monotonic() - t0
    res("exec-background-linger", rc == 0 and out == b"started\n" and 0.9 < dt < 5, "rc %s in %.1f s" % (rc, dt))
    subprocess.run(["pkill", "-f", "^sleep 37.25$"])

    # Sessions are independent: one whose reader does not read does not hold up another.
    stuck = e.popen("exec", "-n", "sh", "-c", "exec yes stuck-reader-marker", stdout=subprocess.PIPE,
                    stderr=subprocess.DEVNULL)
    time.sleep(1.5)
    t0 = time.monotonic()
    rc, out, _ = e.run("exec", "echo", "beside")
    dt = time.monotonic() - t0
    res("sessions-independent", rc == 0 and out == b"beside\n" and dt < 5,
        "rc %s in %.2f s beside a session with 256 KiB unread" % (rc, dt))
    stuck.kill()
    stuck.wait()
    res("client-gone-kills-command", gone("^yes stuck-reader-marker$", 6), "the command of a killed client ended")

    # Ctrl-C reaches the command.
    p = e.popen("exec", "-n", "sh", "-c", "trap 'echo got-int; exit 5' INT; while :; do sleep 0.1; done",
                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    time.sleep(1.5)
    p.send_signal(signal.SIGINT)
    try:
        out, _ = p.communicate(timeout=10)
        res("exec-signal-forwarded", p.returncode == 5 and b"got-int" in out, "rc %s: %r" % (p.returncode, out))
    except subprocess.TimeoutExpired:
        p.kill()
        p.wait()
        res("exec-signal-forwarded", False, "timeout")

    status, out = console(e, [b"echo marker-$((6*7))\r", b"ls /\r", b"exit 0\r"])
    text = out.decode(errors="replace")
    res("console", status == 0 and "marker-42" in text and "usr" in text, "status %s, %d bytes" %
        (status, len(out)))

    # macOS's daemon restarts: the sessions it had end with the channel's error, and the next command works.
    p = e.popen("exec", "-n", "sh", "-c", "exec sleep 41.75", stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    ok = appears("^sleep 41.75$", 10)
    e.stop_daemon(signal.SIGKILL)
    try:
        out, err = p.communicate(timeout=15)
        rc = p.returncode
    except subprocess.TimeoutExpired:
        p.kill()
        out, err = p.communicate()
        rc = "timeout"
    subprocess.run(["pkill", "-f", "^sleep 41.75$"])
    e.start_daemon()
    rc2, out2, _ = e.run("exec", "echo", "after-restart")
    res("daemon-restart", ok and rc == 255 and rc2 == 0 and out2 == b"after-restart\n",
        "the session: rc %s %r; then rc %s %r" % (rc, err.strip()[-80:], rc2, out2))

    # The multiplexer dies: macOS's end drops what it ran, and a new one takes over.
    p = e.popen("exec", "-n", "sh", "-c", "exec sleep 43.5", stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    ok = appears("^sleep 43.5$", 10)
    subprocess.run(["pkill", "-KILL", "-f", "--", "--chan %s mux" % e.chan], capture_output=True)
    try:
        p.wait(10)
    except subprocess.TimeoutExpired:
        p.kill()
        p.wait()
    killed = gone("^sleep 43.5$", 8)
    rc, out, _ = e.run("exec", "echo", "new-mux")
    res("mux-restart", ok and killed and rc == 0 and out == b"new-mux\n",
        "the old session's command %s; then rc %s %r" % ("ended" if killed else "still runs", rc, out))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--daemon")
    ap.add_argument("--device", nargs=2, metavar=("HOST_DEV", "GUEST_DEV"))
    ap.add_argument("--keep", help="work directory to keep (logs)")
    args = ap.parse_args()
    work = args.keep or tempfile.mkdtemp(prefix="beringia-chan-")
    os.makedirs(work, exist_ok=True)
    if not args.daemon:
        args.daemon = os.path.join(work, "beringia-chand")
        subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", "-o", args.daemon,
                        os.path.join(ROOT, "tools", "beringia", "chand.c"), "-lutil"], check=True)
    e = Env(args, work)
    e.start_daemon()
    try:
        checks(e)
        socket_checks(e)
    finally:
        e.stop_daemon()
        subprocess.run(["pkill", "-f", "--", "--chan %s mux" % e.chan], capture_output=True)
        if e.sockdir:
            shutil.rmtree(e.sockdir, ignore_errors=True)
        shutil.rmtree(e.xdg, ignore_errors=True)
        if not args.keep:
            shutil.rmtree(work, ignore_errors=True)
    print("%d failed" % fails)
    return fails


if __name__ == "__main__":
    sys.exit(main())
