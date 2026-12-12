# SPDX-License-Identifier: GPL-2.0-only
"""A BeringiaFS client for tests: the kext's side of the protocol (native/include/beringia/bfs.h) in Python.

Requests go out on a byte stream (a Unix socket to beringia-fsd -l, or tests/fs/kmod's /dev/beringia-fs-guest); a
reader thread matches replies to waiting callers by unique, so several threads can call at once.
"""
import errno
import os
import socket
import struct
import threading

IN_HDR = struct.Struct("<IIQQIIIHH")       # len, opcode, unique, nodeid, uid, gid, pid, total_extlen, padding
OUT_HDR = struct.Struct("<IiQ")             # len, error, unique
ATTR = struct.Struct("<QQQQQQIIIIIIIIII")   # ino size blocks atime mtime ctime ansec mnsec cnsec mode nlink uid gid rdev blksize flags
ENTRY = struct.Struct("<QQQQII")            # nodeid generation entry_valid attr_valid evnsec avnsec, then the attr
DIRENT = struct.Struct("<QQII")             # ino off namelen type

LOOKUP, FORGET, GETATTR, SETATTR, READLINK, SYMLINK = 1, 2, 3, 4, 5, 6
MKDIR, UNLINK, RMDIR, RENAME, LINK, OPEN, READ, WRITE, STATFS, RELEASE = 9, 10, 11, 12, 13, 14, 15, 16, 17, 18
FSYNC, FLUSH, INIT, OPENDIR, READDIR, RELEASEDIR, CREATE = 20, 25, 26, 27, 28, 29, 35
BATCH_FORGET, READDIRPLUS, RENAME2, ATTACH = 42, 44, 45, 4096
FATTR_MODE, FATTR_SIZE, FATTR_ATIME, FATTR_MTIME, FATTR_FH = 1, 8, 16, 32, 64
MAX_IO = 256 * 1024
O_RDONLY, O_WRONLY, O_RDWR, O_CREAT, O_EXCL, O_TRUNC, O_APPEND = 0, 1, 2, 0o100, 0o200, 0o1000, 0o2000


def align(n):
    return (n + 7) & ~7


class FsError(OSError):
    pass


def attr_of(buf, off=0):
    v = ATTR.unpack_from(buf, off)
    keys = "ino size blocks atime mtime ctime atimensec mtimensec ctimensec mode nlink uid gid rdev blksize flags"
    return dict(zip(keys.split(), v))


def entry_of(buf, off=0):
    nodeid, _, ev, av, _, _ = ENTRY.unpack_from(buf, off)
    return {"nodeid": nodeid, "entry_valid": ev, "attr_valid": av, "attr": attr_of(buf, off + ENTRY.size)}


class Client:
    def __init__(self, stream):
        """stream: a connected socket, or a file descriptor (the guest device)."""
        self.sock = stream if isinstance(stream, socket.socket) else None
        self.fd = None if self.sock else stream
        self.lock = threading.Lock()
        self.cond = threading.Condition()
        self.replies = {}
        self.unique = 0
        self.dead = None
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()

    def close(self):
        """End the stream (the reader thread sees it end)."""
        try:
            if self.sock:
                self.sock.shutdown(socket.SHUT_RDWR)
                self.sock.close()
            else:
                os.close(self.fd)
        except OSError:
            pass

    def _recv(self, n):
        return self.sock.recv(n) if self.sock else os.read(self.fd, n)

    def _send(self, data):
        view = memoryview(data)
        while view:
            n = self.sock.send(view) if self.sock else os.write(self.fd, view)
            view = view[n:]

    def _read(self):
        buf = bytearray()
        try:
            while True:
                data = self._recv(1 << 20)
                if not data:
                    raise ConnectionError("the stream ended")
                buf += data
                off = 0
                while len(buf) - off >= OUT_HDR.size:
                    ln, err, unique = OUT_HDR.unpack_from(buf, off)
                    if ln < OUT_HDR.size or len(buf) - off < align(ln):
                        break
                    payload = bytes(buf[off + OUT_HDR.size:off + ln])
                    off += align(ln)
                    with self.cond:
                        self.replies[unique] = (err, payload)
                        self.cond.notify_all()
                del buf[:off]
        except (OSError, ConnectionError) as e:
            with self.cond:
                self.dead = e
                self.cond.notify_all()

    def call(self, opcode, nodeid=0, payload=b"", reply=True, timeout=60):
        with self.lock:
            self.unique += 1
            unique = self.unique
            msg = IN_HDR.pack(IN_HDR.size + len(payload), opcode, unique, nodeid, 0, 0, os.getpid(), 0, 0) + payload
            self._send(msg + b"\0" * (align(len(msg)) - len(msg)))
        if not reply:
            return b""
        with self.cond:
            ok = self.cond.wait_for(lambda: unique in self.replies or self.dead, timeout)
            if unique not in self.replies:
                raise ConnectionError("no reply to opcode %d: %s" % (opcode, self.dead or "timeout"))
            err, data = self.replies.pop(unique)
        if err:
            raise FsError(-err, "%s (opcode %d)" % (os.strerror(-err), opcode))
        return data

    # the operations

    def init(self):
        return struct.unpack_from("<IIII", self.call(INIT, 0, struct.pack("<IIII", 7, 31, MAX_IO, 0)))

    def attach(self, name):
        d = self.call(ATTACH, 0, name.encode() + b"\0")
        root, flags, drive = struct.unpack_from("<QII", d)
        linux_root = d[16:16 + 256].split(b"\0")[0].decode()
        return {"root": root, "flags": flags, "drive": drive, "linux_root": linux_root, "attr": attr_of(d, 272)}

    def lookup(self, dirid, name):
        return entry_of(self.call(LOOKUP, dirid, os.fsencode(name) + b"\0"))

    def forget(self, nodeid, n=1):
        self.call(FORGET, nodeid, struct.pack("<Q", n), reply=False)

    def getattr(self, nodeid):
        return attr_of(self.call(GETATTR, nodeid, struct.pack("<IIQ", 0, 0, 0)), 16)

    def setattr(self, nodeid, size=None, mode=None, mtime=None, fh=None):
        valid = (FATTR_SIZE if size is not None else 0) | (FATTR_MODE if mode is not None else 0) | \
            (FATTR_MTIME if mtime is not None else 0) | (FATTR_FH if fh is not None else 0)
        p = struct.pack("<IIQQQQQQIIIIIIII", valid, 0, fh or 0, size or 0, 0, 0, int(mtime or 0), 0, 0, 0, 0,
                        mode or 0, 0, 0, 0, 0)
        return attr_of(self.call(SETATTR, nodeid, p), 16)

    def mkdir(self, dirid, name, mode=0o755):
        return entry_of(self.call(MKDIR, dirid, struct.pack("<II", mode, 0) + os.fsencode(name) + b"\0"))

    def create(self, dirid, name, flags=O_RDWR, mode=0o644):
        d = self.call(CREATE, dirid, struct.pack("<IIII", flags, mode, 0, 0) + os.fsencode(name) + b"\0")
        return entry_of(d), struct.unpack_from("<Q", d, ENTRY.size + ATTR.size)[0]

    def open(self, nodeid, flags=O_RDONLY):
        return struct.unpack_from("<Q", self.call(OPEN, nodeid, struct.pack("<II", flags, 0)))[0]

    def release(self, fh, op=RELEASE):
        self.call(op, 0, struct.pack("<QIIQ", fh, 0, 0, 0))

    def read(self, fh, offset, size):
        return self.call(READ, 0, struct.pack("<QQIIQII", fh, offset, size, 0, 0, 0, 0))

    def write(self, fh, offset, data, nodeid):
        d = self.call(WRITE, nodeid, struct.pack("<QQIIQII", fh, offset, len(data), 0, 0, 0, 0) + data)
        return struct.unpack_from("<I", d)[0]

    def unlink(self, dirid, name):
        self.call(UNLINK, dirid, os.fsencode(name) + b"\0")

    def rmdir(self, dirid, name):
        self.call(RMDIR, dirid, os.fsencode(name) + b"\0")

    def rename(self, dirid, old, newdir, new, flags=0):
        self.call(RENAME2, dirid, struct.pack("<QII", newdir, flags, 0) + os.fsencode(old) + b"\0" +
                  os.fsencode(new) + b"\0")

    def link(self, oldid, newdir, name):
        return entry_of(self.call(LINK, newdir, struct.pack("<Q", oldid) + os.fsencode(name) + b"\0"))

    def symlink(self, dirid, name, target):
        return entry_of(self.call(SYMLINK, dirid, os.fsencode(name) + b"\0" + os.fsencode(target) + b"\0"))

    def readlink(self, nodeid):
        return os.fsdecode(self.call(READLINK, nodeid))

    def statfs(self, nodeid):
        return struct.unpack_from("<QQQQQIII", self.call(STATFS, nodeid))

    def fsync(self, fh):
        self.call(FSYNC, 0, struct.pack("<QII", fh, 0, 0))

    def listdir(self, dirid, plus=True, chunk=65536):
        """Every entry: (name, type, entry or None); with plus, the caller owns one lookup of each entry."""
        fh = struct.unpack_from("<Q", self.call(OPENDIR, dirid, struct.pack("<II", 0, 0)))[0]
        out, off = [], 0
        try:
            while True:
                d = self.call(READDIRPLUS if plus else READDIR, dirid,
                              struct.pack("<QQIIQII", fh, off, chunk, 0, 0, 0, 0))
                if not d:
                    return out
                p = 0
                while p < len(d):
                    base, entry, head = p, None, 0
                    if plus:
                        entry = entry_of(d, p)
                        head = ENTRY.size + ATTR.size
                    ino, noff, nl, typ = DIRENT.unpack_from(d, p + head)
                    name = os.fsdecode(d[p + head + DIRENT.size:p + head + DIRENT.size + nl])
                    p = base + align(head + DIRENT.size + nl)
                    out.append((name, typ, entry))
                    off = noff
        finally:
            self.release(fh, RELEASEDIR)


def expect_errno(fn, *codes):
    """fn() must fail with one of the errno values; returns the one it gave."""
    try:
        fn()
    except FsError as e:
        if not codes or e.errno in codes:
            return e.errno
        raise AssertionError("expected %s, got %s" % ([errno.errorcode.get(c, c) for c in codes],
                                                      errno.errorcode.get(e.errno, e.errno)))
    raise AssertionError("expected an error, got success")
