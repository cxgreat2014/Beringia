#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""BeringiaFS's Linux side without macOS: beringia-fsd against a scratch folder, through the protocol the kext speaks.

    tests/fs/fstest.py --daemon PATH --root DIR [--big MiB] [--files N]                     # over a Unix socket
    tests/fs/fstest.py --daemon PATH --root DIR --device HOST_DEV GUEST_DEV ...             # through native/linux/host/fs.c

DIR is made by the test (it must not exist, or be empty) and is the only place it writes: DIR/rw is drive T, DIR/ro
drive R (read-only), DIR/outside.txt and DIR/outside/ are what the escape checks try to reach. Over a socket the
daemon serves -l SOCKET; with --device it holds HOST_DEV (native/linux/host/fs.c's device in tests/fs/kmod) and the client speaks
through GUEST_DEV (the stand-in for the kext's ring). One PASS or FAIL line per check; the exit status is the number of
failures. DIR is removed at the end unless --keep.
"""
import argparse
import errno
import hashlib
import os
import random
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import bfsclient as b  # noqa: E402

fails = 0


def res(name, ok, detail=""):
    global fails
    print("%-4s %-26s %s" % ("PASS" if ok else "FAIL", name, detail), flush=True)
    if not ok:
        fails += 1


ONLY = set()


def check(name):
    """A check: its function returns a detail string; an exception fails it. --only skips the others."""
    def wrap(fn):
        def run(*a):
            if ONLY and name not in ONLY:
                return
            try:
                res(name, True, fn(*a) or "")
            except Exception as e:  # noqa: BLE001 - every failure is reported, the next check runs
                res(name, False, "%s: %s" % (type(e).__name__, e))
        return run
    return wrap


class Env:
    def __init__(self, args):
        self.args = args
        self.root = os.path.abspath(args.root)
        self.rw, self.ro = os.path.join(self.root, "rw"), os.path.join(self.root, "ro")
        self.daemon = None
        self.sockdir = None

    def start(self):
        argv = [self.args.daemon, "-v", "-d", "T=" + self.rw, "-d", "R=" + self.ro + ":ro"]
        log = open(os.path.join(self.root, "fsd.log"), "ab")
        if self.args.device:
            argv.append(self.args.device[0])
        else:
            self.sockdir = tempfile.mkdtemp(prefix="bfs-", dir="/tmp")
            argv += ["-l", os.path.join(self.sockdir, "sock")]
        self.daemon = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        log.close()
        for _ in range(100):
            if self.args.device or os.path.exists(os.path.join(self.sockdir, "sock")):
                break
            time.sleep(0.05)
        time.sleep(0.2)

    def connect(self):
        if self.args.device:
            # one opener at a time: a guest end just closed is released once its reader's read returns
            for _ in range(100):
                try:
                    return b.Client(os.open(self.args.device[1], os.O_RDWR))
                except OSError as ex:
                    if ex.errno != errno.EBUSY:
                        raise
                    time.sleep(0.1)
            raise OSError(errno.EBUSY, "the guest device stays busy")
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.connect(os.path.join(self.sockdir, "sock"))
        return b.Client(s)

    def stop(self):
        if self.daemon:
            self.daemon.send_signal(signal.SIGTERM)
            try:
                self.daemon.wait(5)
            except subprocess.TimeoutExpired:
                self.daemon.kill()
                self.daemon.wait()
        if self.sockdir:
            shutil.rmtree(self.sockdir, ignore_errors=True)


def setup(root):
    if os.path.exists(root) and os.listdir(root):
        sys.exit("fstest: %s exists and is not empty: give a new folder" % root)
    os.makedirs(os.path.join(root, "rw"), exist_ok=True)
    os.makedirs(os.path.join(root, "ro", "sub"), exist_ok=True)
    with open(os.path.join(root, "ro", "readme.txt"), "w") as f:
        f.write("read only\n")
    with open(os.path.join(root, "outside.txt"), "w") as f:
        f.write("outside the share\n")
    os.makedirs(os.path.join(root, "outside"), exist_ok=True)
    with open(os.path.join(root, "outside", "secret.txt"), "w") as f:
        f.write("not to be reached\n")


def run_checks(e):
    c = e.connect()
    major, minor, _, _ = c.init()
    t = c.attach("T")
    r = c.attach("R")
    T, R = t["root"], r["root"]
    res("init-attach", major == 7 and t["linux_root"] == e.rw and r["flags"] & 1,
        "protocol %d.%d, T=%s, R read-only" % (major, minor, t["linux_root"]))

    @check("statfs")
    def _():
        blocks, bfree, bavail, files, ffree, bsize, namelen, frsize = c.statfs(T)
        assert blocks > 0 and bsize > 0
        return "%.1f GiB free of %.1f" % (bavail * frsize / 2**30, blocks * frsize / 2**30)
    _()

    @check("basic-ops")
    def _():
        d = c.mkdir(T, "dir1")["nodeid"]
        ent, fh = c.create(d, "hello.txt", b.O_RDWR)
        f = ent["nodeid"]
        assert c.write(fh, 0, b"hello world\n", f) == 12
        c.release(fh)
        fh = c.open(f, b.O_RDONLY)
        assert c.read(fh, 0, 100) == b"hello world\n"
        assert c.read(fh, 6, 5) == b"world"
        assert c.read(fh, 100, 10) == b""
        c.release(fh)
        assert c.getattr(f)["size"] == 12
        names = sorted(n for n, _, _ in c.listdir(d))
        assert names == ["hello.txt"], names
        c.rename(d, "hello.txt", T, "moved.txt")
        b.expect_errno(lambda: c.lookup(d, "hello.txt"), errno.ENOENT)
        m = c.lookup(T, "moved.txt")
        assert m["nodeid"] == f, "a rename keeps the node (the same inode)"
        with open(os.path.join(e.rw, "moved.txt"), "rb") as x:
            assert x.read() == b"hello world\n"
        c.setattr(f, size=5)
        assert c.getattr(f)["size"] == 5 and os.path.getsize(os.path.join(e.rw, "moved.txt")) == 5
        c.setattr(f, mtime=1000000000)
        assert int(os.path.getmtime(os.path.join(e.rw, "moved.txt"))) == 1000000000
        ln = c.link(f, T, "hard.txt")
        assert ln["nodeid"] == f and c.getattr(f)["nlink"] == 2
        s = c.symlink(T, "sym", "moved.txt")
        assert c.readlink(s["nodeid"]) == "moved.txt" and os.readlink(os.path.join(e.rw, "sym")) == "moved.txt"
        for n in ("moved.txt", "hard.txt", "sym"):
            c.unlink(T, n)
        c.rmdir(T, "dir1")
        assert os.listdir(e.rw) == []
        return "mkdir, create, write, read, readdir, rename, truncate, utimes, link, symlink, unlink, rmdir"
    _()

    @check("rename-moves-paths")
    def _():
        a = c.mkdir(T, "a")["nodeid"]
        bdir = c.mkdir(a, "b")["nodeid"]
        ent, fh = c.create(bdir, "f", b.O_RDWR)
        f = ent["nodeid"]
        c.write(fh, 0, b"deep\n", f)
        c.release(fh)
        c.rename(T, "a", T, "z")
        assert c.getattr(f)["size"] == 5, "a node under a renamed folder keeps working"
        fh = c.open(f, b.O_RDONLY)
        assert c.read(fh, 0, 10) == b"deep\n"
        c.release(fh)
        assert c.lookup(bdir, "f")["nodeid"] == f
        # renamed over: the node of the file that was replaced is gone
        ent2, fh2 = c.create(T, "victim", b.O_RDWR)
        c.release(fh2)
        c.rename(bdir, "f", T, "victim")
        b.expect_errno(lambda: c.getattr(ent2["nodeid"]), errno.ENOENT)
        assert c.getattr(f)["size"] == 5
        # unlinked while open: the open file still reads, the node's GETATTR by path fails
        fh = c.open(f, b.O_RDONLY)
        c.unlink(T, "victim")
        assert c.read(fh, 0, 10) == b"deep\n"
        c.release(fh)
        b.expect_errno(lambda: c.getattr(f), errno.ENOENT)
        c.rmdir(c.lookup(T, "z")["nodeid"], "b")
        c.rmdir(T, "z")
        return "children of a renamed folder, a file renamed over another, an unlinked open file"
    _()

    @check("case")
    def _():
        _, fh = c.create(T, "MixedCase.txt", b.O_RDWR)
        c.release(fh)
        n1 = c.lookup(T, "MixedCase.txt")["nodeid"]
        try:
            n2 = c.lookup(T, "mixedcase.TXT")["nodeid"]
        except b.FsError:
            c.unlink(T, "MixedCase.txt")
            return "case-sensitive here (not drvfs): other cases are other names"
        assert n1 == n2, "two cases of one name are one node"
        c.unlink(T, "MixedCase.txt")
        return "case-insensitive (drvfs): two cases of one name are one node"
    _()

    @check("errors")
    def _():
        b.expect_errno(lambda: c.lookup(T, "nothing-here"), errno.ENOENT)
        c.mkdir(T, "d")
        b.expect_errno(lambda: c.mkdir(T, "d"), errno.EEXIST)
        ent, fh = c.create(T, "f", b.O_RDWR)
        c.release(fh)
        b.expect_errno(lambda: c.create(T, "f", b.O_RDWR | b.O_EXCL), errno.EEXIST)
        b.expect_errno(lambda: c.rmdir(T, "f"), errno.ENOTDIR)
        c.create(c.lookup(T, "d")["nodeid"], "inner", b.O_RDWR)
        b.expect_errno(lambda: c.rmdir(T, "d"), errno.ENOTEMPTY, errno.EEXIST)
        b.expect_errno(lambda: c.getattr(987654321), errno.ENOENT)
        b.expect_errno(lambda: c.read(424242, 0, 10), errno.EBADF)
        os.unlink(os.path.join(e.rw, "d", "inner"))
        os.rmdir(os.path.join(e.rw, "d"))
        os.unlink(os.path.join(e.rw, "f"))
        return "ENOENT, EEXIST, ENOTDIR, ENOTEMPTY, unknown nodes and handles"
    _()

    @check("read-only-drive")
    def _():
        rd = c.lookup(R, "readme.txt")["nodeid"]
        fh = c.open(rd, b.O_RDONLY)
        assert c.read(fh, 0, 100) == b"read only\n"
        c.release(fh)
        b.expect_errno(lambda: c.create(R, "x", b.O_RDWR), errno.EROFS)
        b.expect_errno(lambda: c.mkdir(R, "x"), errno.EROFS)
        b.expect_errno(lambda: c.unlink(R, "readme.txt"), errno.EROFS)
        b.expect_errno(lambda: c.open(rd, b.O_WRONLY), errno.EROFS)
        b.expect_errno(lambda: c.setattr(rd, size=0), errno.EROFS)
        b.expect_errno(lambda: c.rename(R, "readme.txt", R, "y"), errno.EROFS)
        b.expect_errno(lambda: c.rename(T, "nothing", R, "y"), errno.EXDEV, errno.ENOENT)
        assert sorted(os.listdir(e.ro)) == ["readme.txt", "sub"]
        return "reads work; create, mkdir, unlink, open for writing, truncate, rename: EROFS"
    _()

    @check("escape-names")
    def _():
        for name in ("..", ".", "../outside.txt", "/etc/passwd", "sub/../..", "a/b", ""):
            b.expect_errno(lambda n=name: c.lookup(T, n), errno.EINVAL, errno.ENOENT)
            b.expect_errno(lambda n=name: c.create(T, n, b.O_RDWR), errno.EINVAL, errno.ENOENT)
            b.expect_errno(lambda n=name: c.mkdir(T, n), errno.EINVAL, errno.ENOENT, errno.EEXIST)
        b.expect_errno(lambda: c.lookup(R, ".."), errno.EINVAL)
        b.expect_errno(lambda: c.rename(T, "..", T, "x"), errno.EINVAL)
        b.expect_errno(lambda: c.unlink(R, ".."), errno.EINVAL, errno.EROFS)
        b.expect_errno(lambda: c.lookup(T, "x" * 300), errno.EINVAL, errno.ENAMETOOLONG)
        assert sorted(os.listdir(e.root)) == ["fsd.log", "outside", "outside.txt", "ro", "rw"]
        return "'..', '.', names with '/', absolute paths, an empty name, a 300-byte name: refused"
    _()

    @check("escape-symlinks")
    def _():
        out_txt = os.path.join(e.root, "outside.txt")
        before = open(out_txt, "rb").read()
        # links made in the share (from macOS or from Windows) that point out of it
        os.symlink("../outside.txt", os.path.join(e.rw, "up-file"))
        os.symlink("../outside", os.path.join(e.rw, "up-dir"))
        os.symlink(os.path.join(e.root, "outside"), os.path.join(e.rw, "abs-dir"))
        c.symlink(T, "made-here", "/etc/passwd")
        for name in ("up-file", "up-dir", "abs-dir", "made-here"):
            n = c.lookup(T, name)
            assert n["attr"]["mode"] & 0o170000 == 0o120000, "%s is the link itself" % name
            nid = n["nodeid"]
            b.expect_errno(lambda: c.open(nid, b.O_RDONLY), errno.ELOOP, errno.EINVAL)
            b.expect_errno(lambda: c.open(nid, b.O_RDWR | b.O_TRUNC), errno.ELOOP, errno.EINVAL)
            b.expect_errno(lambda: c.lookup(nid, "secret.txt"), errno.ENOTDIR)
            b.expect_errno(lambda: c.create(nid, "new", b.O_RDWR), errno.ENOTDIR)
            b.expect_errno(lambda: c.mkdir(nid, "new"), errno.ENOTDIR, errno.ENOENT)
            b.expect_errno(lambda: c.listdir(nid), errno.ENOTDIR)
            b.expect_errno(lambda: c.setattr(nid, size=0), errno.ELOOP)
        # a folder looked up, then swapped for a link out of the share (from Windows, say): nothing under it reaches out
        sw = c.mkdir(T, "swap")["nodeid"]
        ent, fh = c.create(sw, "secret.txt", b.O_RDWR)
        inner = ent["nodeid"]
        c.release(fh)
        os.rename(os.path.join(e.rw, "swap"), os.path.join(e.rw, "swap.old"))
        os.symlink("../outside", os.path.join(e.rw, "swap"))
        b.expect_errno(lambda: c.getattr(inner), errno.ELOOP, errno.ENOENT)
        b.expect_errno(lambda: c.open(inner, b.O_RDWR | b.O_TRUNC), errno.ELOOP, errno.ENOENT)
        b.expect_errno(lambda: c.lookup(sw, "secret.txt"), errno.ELOOP, errno.ENOENT)
        b.expect_errno(lambda: c.create(sw, "planted", b.O_RDWR), errno.ELOOP, errno.ENOENT)
        b.expect_errno(lambda: c.unlink(sw, "secret.txt"), errno.ELOOP, errno.ENOENT)
        b.expect_errno(lambda: c.listdir(sw), errno.ELOOP, errno.ENOENT)
        os.unlink(os.path.join(e.rw, "swap"))
        shutil.rmtree(os.path.join(e.rw, "swap.old"))
        # creating over a link must not write through it
        b.expect_errno(lambda: c.create(T, "up-file", b.O_RDWR | b.O_TRUNC), errno.ELOOP, errno.EEXIST)
        assert open(out_txt, "rb").read() == before
        assert c.readlink(c.lookup(T, "up-file")["nodeid"]) == "../outside.txt"
        assert sorted(os.listdir(os.path.join(e.root, "outside"))) == ["secret.txt"]
        assert open(os.path.join(e.root, "outside", "secret.txt"), "rb").read() == b"not to be reached\n"
        for name in ("up-file", "up-dir", "abs-dir", "made-here"):
            c.unlink(T, name)
        return "links to files and folders outside, relative and absolute, and a folder swapped for one after its " \
               "lookup: open, lookup through, create through, truncate refused; the outside is unchanged"
    _()

    @check("big-file")
    def _():
        size = e.args.big << 20
        data = random.Random(7).randbytes(1 << 20)
        ent, fh = c.create(T, "big.bin", b.O_RDWR)
        f = ent["nodeid"]
        h = hashlib.sha256()
        t0 = time.monotonic()
        lock = threading.Lock()
        offsets = list(range(0, size, b.MAX_IO))

        def writer(chunks):
            for off in chunks:
                piece = data[off % (1 << 20):off % (1 << 20) + b.MAX_IO]
                assert c.write(fh, off, piece, f) == len(piece)
        threads = [threading.Thread(target=writer, args=(offsets[i::4],)) for i in range(4)]
        [x.start() for x in threads]
        [x.join() for x in threads]
        wt = time.monotonic() - t0
        for off in offsets:
            h.update(data[off % (1 << 20):off % (1 << 20) + b.MAX_IO])
        c.fsync(fh)
        c.release(fh)
        disk = hashlib.sha256(open(os.path.join(e.rw, "big.bin"), "rb").read()).hexdigest()
        assert disk == h.hexdigest(), "what reached the folder differs"
        fh = c.open(f, b.O_RDONLY)
        back = {}
        t0 = time.monotonic()

        def reader(chunks):
            for off in chunks:
                d = c.read(fh, off, b.MAX_IO)
                with lock:
                    back[off] = d
        threads = [threading.Thread(target=reader, args=(offsets[i::4],)) for i in range(4)]
        [x.start() for x in threads]
        [x.join() for x in threads]
        rt = time.monotonic() - t0
        c.release(fh)
        h2 = hashlib.sha256()
        for off in offsets:
            h2.update(back[off])
        assert h2.hexdigest() == h.hexdigest(), "what came back differs"
        c.unlink(T, "big.bin")
        return "%d MiB: write %.0f MB/s, read %.0f MB/s, sha256 equal (4 requests in flight)" % (
            e.args.big, size / wt / 1e6, size / rt / 1e6)
    _()

    @check("many-files")
    def _():
        n = e.args.files
        d = c.mkdir(T, "many")["nodeid"]
        t0 = time.monotonic()
        for i in range(n):
            _, fh = c.create(d, "f%05d" % i, b.O_RDWR)
            c.write(fh, 0, b"%d\n" % i, 0)
            c.release(fh)
        ct = time.monotonic() - t0
        t0 = time.monotonic()
        ents = c.listdir(d, plus=True)
        lt = time.monotonic() - t0
        assert len(ents) == n and all(x[2]["attr"]["size"] == len(b"%d\n" % int(x[0][1:])) for x in ents)
        t0 = time.monotonic()
        for i in range(n):
            c.lookup(d, "f%05d" % i)
        st = time.monotonic() - t0
        for name, _, ent in ents:
            c.forget(ent["nodeid"], 3)  # the create's, the listing's and the lookup's
        t0 = time.monotonic()
        for i in range(n):
            c.unlink(d, "f%05d" % i)
        ut = time.monotonic() - t0
        c.rmdir(T, "many")
        return "%d files: create+write %.0f/s, one READDIRPLUS listing %.2f s, lookup %.0f/s, unlink %.0f/s" % (
            n, n / ct, lt, n / st, n / ut)
    _()

    @check("races")
    def _():
        d = c.mkdir(T, "race")["nodeid"]
        for nm in ("a", "b", "c"):
            _, fh = c.create(d, nm, b.O_RDWR)
            c.release(fh)
        stop = time.monotonic() + e.args.race_secs
        counts = {"ok": 0, "err": 0}
        lock = threading.Lock()
        unexpected = []

        def racer(seed):
            rnd = random.Random(seed)
            while time.monotonic() < stop:
                op = rnd.randrange(5)
                x, y = rnd.sample("abcd", 2)
                try:
                    if op == 0:
                        c.rename(d, x, d, y)
                    elif op == 1:
                        c.unlink(d, x)
                    elif op == 2:
                        _, fh = c.create(d, x, b.O_RDWR)
                        c.write(fh, 0, b"x" * rnd.randrange(1, 5000), 0)
                        c.release(fh)
                    elif op == 3:
                        ent = c.lookup(d, x)
                        fh = c.open(ent["nodeid"], b.O_RDONLY)
                        c.read(fh, 0, 4096)
                        c.release(fh)
                    else:
                        for _, _, ent in c.listdir(d):
                            c.forget(ent["nodeid"])
                    with lock:
                        counts["ok"] += 1
                except b.FsError as ex:
                    with lock:
                        counts["err"] += 1
                        if ex.errno not in (errno.ENOENT, errno.EEXIST, errno.EBADF, errno.ESTALE):
                            unexpected.append(errno.errorcode.get(ex.errno, ex.errno))
        threads = [threading.Thread(target=racer, args=(i,)) for i in range(8)]
        [x.start() for x in threads]
        [x.join() for x in threads]
        left = sorted(os.listdir(os.path.join(e.rw, "race")))
        for nm in left:
            os.unlink(os.path.join(e.rw, "race", nm))
        c.rmdir(T, "race")
        assert not unexpected, "unexpected errors: %s" % sorted(set(unexpected))
        assert c.getattr(T)["mode"] & 0o40000, "the server still answers"
        return "8 threads for %d s: %d operations, %d failed as expected (ENOENT/EEXIST); left %s" % (
            e.args.race_secs, counts["ok"] + counts["err"], counts["err"], left)
    _()

    @check("forget")
    def _():
        _, fh = c.create(T, "fg", b.O_RDWR)
        c.release(fh)
        n1 = c.lookup(T, "fg")["nodeid"]
        n2 = c.lookup(T, "fg")["nodeid"]
        assert n1 == n2
        c.forget(n1, 3)                 # the create's and the two lookups'
        time.sleep(0.2)
        b.expect_errno(lambda: c.getattr(n1), errno.ENOENT)
        n3 = c.lookup(T, "fg")["nodeid"]
        assert n3 != n1, "a forgotten node's id is not reused"
        c.unlink(T, "fg")
        return "a node goes when its lookups are forgotten; its id is not reused"
    _()
    return c


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--daemon", required=True)
    ap.add_argument("--root", required=True)
    ap.add_argument("--device", nargs=2, metavar=("HOST_DEV", "GUEST_DEV"))
    ap.add_argument("--big", type=int, default=64, help="MiB for the big-file check (default 64)")
    ap.add_argument("--files", type=int, default=2000)
    ap.add_argument("--race-secs", type=int, default=10)
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--only", help="comma-separated checks to run (default: all)")
    args = ap.parse_args()
    if args.only:
        ONLY.update(args.only.split(","))
    setup(args.root)
    e = Env(args)
    e.start()
    try:
        c = run_checks(e)
        # a garbage request ends the stream; the next one is served afresh
        try:
            c._send(b"\x08\0\0\0" + b"\0" * 36)
            time.sleep(0.5)
            c.close()
            c2 = e.connect()
            c2.init()
            res("bad-frame-recovery", c2.getattr(c2.attach("T")["root"])["mode"] & 0o40000, "a new stream after it")
        except Exception as ex:  # noqa: BLE001
            res("bad-frame-recovery", False, str(ex))
        res("daemon-alive", e.daemon.poll() is None, "after all of it")
    finally:
        e.stop()
        if not args.keep:
            shutil.rmtree(args.root, ignore_errors=True)
    print("%d failed" % fails)
    return fails


if __name__ == "__main__":
    sys.exit(main())
