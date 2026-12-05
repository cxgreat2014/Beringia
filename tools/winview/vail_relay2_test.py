#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""vail-relay2: relay viewer-link v2 frames into a VAIL v2 section.

The test process is the fake viewer-link v2 server (a memfd pool plus SCM_RIGHTS SETUP, FRAME and
UNMAP over AF_UNIX/SOCK_SEQPACKET) and the presenter (32-byte ACK/STOP controls). It builds the relay
from source, starts it against both endpoints, and inspects the VAIL v2 section file the relay creates:

  * two surfaces appear at surface[] with their geometry, latest_frame/latest_slot and a slot offset
    4 KiB aligned at or after 0x1000; each publish moves the surface's seqlock (publish_seq) and the
    slot named by latest_slot holds exactly that frame's pixels;
  * a presenter ACK {surface_id, frame, epoch} frees the surface's VAIL slot by frame and is forwarded
    to the link server as the same {surface_id, frame, epoch};
  * a duplicate, a late (unknown frame) and a wrong-epoch ACK are ignored: nothing is forwarded and
    no slot is freed;
  * a surface that does not fit the section is refused, not half-written;
  * UNMAP clears the surface's record;
  * STOP freezes the section: a frame published afterwards is not copied.

The relay's vsock control channel cannot be exercised in the WSL user distro (there is no vsock
loopback here), so the relay accepts --control PATH: the same 32-byte records over AF_UNIX/SOCK_STREAM.
The production default remains AF_VSOCK --port N.
"""
import argparse
import mmap
import os
import pathlib
import select
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

# ---- gpu/remote/viewer_link2.h ----
BGR_LINK2_MAGIC = 0x324C4742
BGR_LINK2_VERSION = 2
BGR_LINK2_HDR = 4096
BGR_LINK2_SLOTS = 2
BGR_LINK2_STATE_READY = 1
BGR_LINK2_HELLO = 1
BGR_LINK2_SETUP = 2
BGR_LINK2_FRAME = 3
BGR_LINK2_ACK = 4
BGR_LINK2_UNMAP = 5
BGR_LINK2_BYE = 6
BGR_LINK2_FMT_BGRA = 0x42475241

# struct bgr_link2_surface, 80 bytes: 8 u32 then 6 u64
LINK2_SURF_FMT = "<8I6Q"
LINK2_SURF_BYTES = struct.calcsize(LINK2_SURF_FMT)
# struct bgr_link2_shm's fixed part, 56 bytes: 6 u32 then 4 u64
LINK2_HDR_FMT = "<6I4Q"
LINK2_HDR_BYTES = struct.calcsize(LINK2_HDR_FMT)

# ---- tools/winview/vail_pool_v2.h ----
VAIL2_MAGIC = 0x4C494156
VAIL2_VERSION = 2
VAIL2_MAX_SURFACES = 16
VAIL2_SLOTS = 2
VAIL2_GLOBAL_BYTES = 64
VAIL2_SURFACE_OFF = 0x40
VAIL2_SURFACE_BYTES = 128
VAIL2_DATA_OFF = 0x1000
VAIL2_CONTROL_ACK = 2
VAIL2_CONTROL_STOP = 3
VAIL2_CONTROL_FMT = "<4I2Q"

# struct vail2_global: magic, version, surfaces, stop, control_seq, publishes, bytes + 3 reserved u64
VAIL2_GLOBAL_FMT = "<4I3Q3Q"
# struct vail2_surface: id, window_id, epoch, w, h, stride, format, latest_frame, latest_slot, flags,
#                       slot_off[2], slot_size, publish_seq, reserved[6]
VAIL2_SURF_FMT = "<2IQ4IQ2I2QQQ6Q"

SURF_A = 101
SURF_B = 202
SURF_C = 303
EPOCH_A = 11
EPOCH_B = 22
EPOCH_C = 33

# The VAIL section is exactly two 4 KiB-aligned slots per surface for A and B; C cannot fit.
SECTION_BYTES = VAIL2_DATA_OFF + 2 * (VAIL2_SLOTS * 8192)


def align4k(n):
    return (n + 4095) & ~4095


# A pixel carries the surface, the frame and its position, so a misplaced frame is visible.
def pixel(sid, frame, x, y):
    return 0xFF000000 | ((sid & 0xFF) << 16) | ((frame & 0xFF) << 8) | ((x * 7 + y) & 0xFF)


class Failure(Exception):
    pass


class Log:
    def __init__(self, path):
        self.path = path
        self.lines = []
        self.lock = threading.Lock()

    def write(self, line):
        with self.lock:
            self.lines.append(line)
            try:
                with open(self.path, "a", encoding="utf-8") as stream:
                    stream.write(line + "\n")
            except OSError:
                pass


class Output:
    """Collect a child's stdout/stderr and wait for a line."""

    def __init__(self, process):
        self.lines = []
        self.cond = threading.Condition()
        self.thread = threading.Thread(target=self._run, args=(process,), daemon=True)
        self.thread.start()

    def _run(self, process):
        for line in process.stdout:
            with self.cond:
                self.lines.append(line.rstrip("\n"))
                self.cond.notify_all()

    def wait_for(self, prefix, timeout):
        deadline = time.monotonic() + timeout
        with self.cond:
            while True:
                for line in self.lines:
                    if line.startswith(prefix):
                        return line
                left = deadline - time.monotonic()
                if left <= 0:
                    return None
                self.cond.wait(left)

    def text(self):
        with self.cond:
            return "\n".join(self.lines)


def wait_until(description, predicate, timeout=5.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.005)
    raise Failure(f"timed out waiting for {description}")


class FakePool:
    """The link server's memfd pool: a 4 KiB header and two slots per surface."""

    def __init__(self, size):
        self.fd = os.memfd_create("vail-relay2-test-pool", 0)
        os.ftruncate(self.fd, size)
        self.map = mmap.mmap(self.fd, size)
        self.size = size
        self.header_map_size = BGR_LINK2_HDR     # the header-only pool B1 starts with
        self.surfaces = {}
        self.order = []
        self.busy = {}
        self.publishes = 0
        self.next_off = BGR_LINK2_HDR
        self._write_header()

    def set_map_size(self, size):
        self.header_map_size = size
        self._write_header()

    def add_surface(self, sid, epoch, width, height, fmt=BGR_LINK2_FMT_BGRA):
        stride = width * 4
        slot_size = align4k(stride * height)
        offsets = []
        for _ in range(BGR_LINK2_SLOTS):
            offsets.append(self.next_off)
            self.next_off += slot_size
        self.surfaces[sid] = {
            "id": sid,
            "epoch": epoch,
            "width": width,
            "height": height,
            "stride": stride,
            "format": fmt,
            "slots": BGR_LINK2_SLOTS,
            "latest_frame": 0,
            "latest_slot": 0,
            "publish_seq": 0,
            "slot_size": slot_size,
            "slot_off": offsets,
            "index": len(self.order),
        }
        self.order.append(sid)
        self.busy[sid] = [None, None]
        self._write_header()
        return self.surfaces[sid]

    def _write_header(self):
        live = sum(1 for sid in self.order if self.surfaces[sid]["slots"] == BGR_LINK2_SLOTS)
        struct.pack_into(
            LINK2_HDR_FMT, self.map, 0,
            BGR_LINK2_MAGIC, BGR_LINK2_VERSION, BGR_LINK2_STATE_READY, BGR_LINK2_SLOTS,
            live, 0, self.header_map_size, self.publishes, 0, 0,
        )
        for sid in self.order:
            record = self.surfaces[sid]
            struct.pack_into(
                LINK2_SURF_FMT, self.map, LINK2_HDR_BYTES + record["index"] * LINK2_SURF_BYTES,
                record["id"], record["width"], record["height"], record["stride"], record["format"],
                record["slots"], record["latest_slot"], 0, record["epoch"], record["latest_frame"],
                record["publish_seq"], record["slot_size"], record["slot_off"][0],
                record["slot_off"][1],
            )

    def _fill(self, offset, record, frame):
        for y in range(record["height"]):
            line = bytearray()
            for x in range(record["width"]):
                line += struct.pack("<I", pixel(record["id"], frame, x, y))
            self.map[offset + y * record["stride"]:offset + y * record["stride"] + len(line)] = line

    def publish(self, sid, frame):
        record = self.surfaces[sid]
        try:
            slot = self.busy[sid].index(None)
        except ValueError:
            raise Failure(f"fake pool: surface {sid} has no FREE slot for frame {frame}")
        self._fill(record["slot_off"][slot], record, frame)
        record["latest_frame"] = frame
        record["latest_slot"] = slot
        record["publish_seq"] += 1
        self.busy[sid][slot] = frame
        self.publishes += 1
        self._write_header()
        return slot

    def ack(self, sid, frame, epoch):
        record = self.surfaces.get(sid)
        if not record or record["epoch"] != epoch:
            return False
        for slot, held in enumerate(self.busy[sid]):
            if held == frame:
                self.busy[sid][slot] = None
                return True
        return False

    def unmap(self, sid, epoch):
        record = self.surfaces.get(sid)
        if not record or record["epoch"] != epoch:
            return False
        record["slots"] = 0
        self.busy[sid] = [None, None]
        self._write_header()
        return True

    def setup_message(self):
        live = sum(1 for sid in self.order if self.surfaces[sid]["slots"] == BGR_LINK2_SLOTS)
        return struct.pack(
            "<6I3Q", BGR_LINK2_SETUP, BGR_LINK2_VERSION, live, BGR_LINK2_SLOTS, BGR_LINK2_HDR, 0,
            self.header_map_size, self.publishes, 0)


def frame_message(sid, slot, frame, epoch):
    return struct.pack("<4I2Q", BGR_LINK2_FRAME, sid, slot, 0, frame, epoch)


def ack_message(sid, frame, epoch):
    return struct.pack("<2I2Q", BGR_LINK2_ACK, sid, frame, epoch)


def unmap_message(sid, epoch):
    return struct.pack("<2IQ", BGR_LINK2_UNMAP, sid, epoch)


def control_message(kind, sid=0, frame=0, epoch=0):
    return struct.pack(VAIL2_CONTROL_FMT, kind, sid, 0, 0, frame, epoch)


class LinkServer:
    """The fake viewer-link v2 server socket."""

    def __init__(self, path):
        self.path = path
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.listener.bind(path)
        self.listener.listen(1)
        self.conn = None

    def accept(self, timeout):
        self.listener.settimeout(timeout)
        self.conn, _ = self.listener.accept()
        self.conn.settimeout(5)
        hello = self.conn.recv(256)
        if hello != struct.pack("<4I", BGR_LINK2_HELLO, BGR_LINK2_VERSION, 0, 0):
            raise Failure(f"bad HELLO from the relay: {hello!r}")
        return self.conn

    def send_setup(self, pool):
        socket.send_fds(self.conn, [pool.setup_message()], [pool.fd])

    def send(self, data):
        self.conn.send(data)

    def recv_record(self, timeout):
        if not select.select([self.conn], [], [], timeout)[0]:
            return None
        data = self.conn.recv(4096)
        if not data:
            raise Failure("the relay closed the link while the test was waiting")
        return data

    def recv_ack(self, timeout):
        data = self.recv_record(timeout)
        if data is None:
            return None
        if len(data) != 24:
            raise Failure(f"forwarded ACK is {len(data)} bytes, not 24: {data!r}")
        kind, sid, frame, epoch = struct.unpack("<2I2Q", data)
        if kind != BGR_LINK2_ACK:
            raise Failure(f"record of type {kind}, not ACK")
        return sid, frame, epoch

    def close(self):
        if self.conn is not None:
            self.conn.close()
        self.listener.close()


class Control:
    """The presenter's 32-byte control channel (AF_UNIX stand-in for AF_VSOCK in this kernel)."""

    def __init__(self, path, timeout):
        self.path = path
        deadline = time.monotonic() + timeout
        while True:
            self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                self.sock.connect(path)
                break
            except OSError as error:
                self.sock.close()
                if time.monotonic() >= deadline:
                    raise Failure(f"control connect {path}: {error}")
                time.sleep(0.01)

    def send(self, data):
        if len(data) != 32:
            raise Failure("control record is not 32 bytes")
        self.sock.sendall(data)

    def close(self):
        self.sock.close()


class Vail:
    """The relay's section file, read through a shared mapping."""

    def __init__(self, path, size):
        self.path = path
        self.size = size
        self.fd = os.open(path, os.O_RDONLY)
        self.map = mmap.mmap(self.fd, size, access=mmap.ACCESS_READ)

    def global_header(self):
        values = struct.unpack_from(VAIL2_GLOBAL_FMT, self.map, 0)
        return {
            "magic": values[0], "version": values[1], "surfaces": values[2], "stop": values[3],
            "control_seq": values[4], "publishes": values[5], "bytes": values[6],
        }

    def surface(self, sid):
        for i in range(VAIL2_MAX_SURFACES):
            values = struct.unpack_from(VAIL2_SURF_FMT, self.map, VAIL2_SURFACE_OFF + i * VAIL2_SURFACE_BYTES)
            if values[0] == sid and values[9] != 0:
                return {
                    "index": i, "id": values[0], "window_id": values[1], "epoch": values[2],
                    "width": values[3], "height": values[4], "stride": values[5], "format": values[6],
                    "latest_frame": values[7], "latest_slot": values[8], "flags": values[9],
                    "slot_off": [values[10], values[11]], "slot_size": values[12],
                    "publish_seq": values[13],
                }
        return None

    def slot_pixel(self, sid, slot, x, y):
        record = self.surface(sid)
        if record is None:
            raise Failure(f"surface {sid} is not live")
        offset = record["slot_off"][slot] + y * record["stride"] + x * 4
        return struct.unpack_from("<I", self.map, offset)[0]

    def check_frame_pixels(self, sid, slot, frame):
        record = self.surface(sid)
        for x, y in ((0, 0), (record["width"] - 1, record["height"] - 1), (record["width"] // 2, 1)):
            got = self.slot_pixel(sid, slot, x, y)
            want = pixel(sid, frame, x, y)
            if got != want:
                raise Failure(
                    f"surface {sid} slot {slot} frame {frame} pixel ({x},{y}): {got:#x} != {want:#x}")


def build_relay(root, out, cc, log):
    binary = out / "vail-relay2"
    command = [
        cc, "-std=gnu11", "-O2", "-g", "-Wall", "-Wextra",
        "-I", str(root / "gpu" / "remote"), "-I", str(root / "tools" / "winview"),
        "-o", str(binary),
        str(root / "tools" / "winview" / "vail_relay2.c"),
        str(root / "gpu" / "remote" / "viewer_link2.c"),
    ]
    log.write(f"build: {command!r}")
    completed = subprocess.run(command, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                               text=True, encoding="utf-8", errors="replace")
    log.write(completed.stdout.rstrip())
    if completed.returncode != 0:
        raise Failure(f"relay did not build (cc exit {completed.returncode})")
    return binary


def run(args):
    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    log_path = out / "vail-relay2-test.log"
    log_path.write_text("", encoding="utf-8")
    log = Log(str(log_path))
    root = pathlib.Path(__file__).resolve().parent.parent.parent
    relay_binary = build_relay(root, out, args.cc, log)

    work = pathlib.Path(tempfile.mkdtemp(prefix="vail-relay2-"))
    link_path = str(work / "link.sock")
    control_path = str(work / "control.sock")
    section_name = "vail2-section"
    section_path = work / section_name
    link = LinkServer(link_path)
    relay_command = [
        str(relay_binary), "--link", link_path, "--control", control_path,
        "--mount", str(work), "--section", section_name,
        "--section-bytes", str(SECTION_BYTES),
        "--object-root", "\\TEST\\wslg", "--connect-timeout", "10",
    ]
    log.write(f"relay: {relay_command!r}")
    relay = subprocess.Popen(relay_command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             text=True, encoding="utf-8", errors="replace", bufsize=1)
    output = Output(relay)
    control = None
    try:
        ready = output.wait_for("VAIL2_RELAY_READY ", 15)
        if ready is None:
            raise Failure(f"relay never became ready; output:\n{output.text()}")
        fields = dict(item.split("=", 1) for item in ready.split()[1:] if "=" in item)
        log.write(f"ready: {ready}")
        if int(fields["bytes"]) != SECTION_BYTES:
            raise Failure(f"section is {fields['bytes']} bytes, wanted {SECTION_BYTES}")
        if pathlib.Path(fields["file"]) != section_path:
            raise Failure(f"section file {fields['file']} != {section_path}")
        if fields.get("path") != "\\TEST\\wslg\\" + section_name:
            raise Failure(f"object path {fields.get('path')!r} ignores --object-root")

        link.accept(10)
        control = Control(control_path, 10)

        pool = FakePool(0xD000)
        # B1 starts header-only and re-sends SETUP when the pool grows; exercise both mappings.
        link.send_setup(pool)
        pool.set_map_size(0xD000)
        pool.add_surface(SURF_A, EPOCH_A, 64, 32)
        pool.add_surface(SURF_B, EPOCH_B, 48, 24)
        pool.add_surface(SURF_C, EPOCH_C, 64, 32)
        link.send_setup(pool)

        vail = Vail(str(section_path), SECTION_BYTES)
        header = vail.global_header()
        log.write(f"global: {header}")
        if header["magic"] != VAIL2_MAGIC or header["version"] != VAIL2_VERSION:
            raise Failure(f"bad section header {header}")
        if header["bytes"] != SECTION_BYTES or header["surfaces"] != 0:
            raise Failure(f"bad initial section header {header}")

        # ---- A and B appear, each slot holds exactly its frame ----
        slot1 = pool.publish(SURF_A, 1)
        link.send(frame_message(SURF_A, slot1, 1, EPOCH_A))
        wait_until("A latest_frame 1", lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 1)
        record = vail.surface(SURF_A)
        log.write(f"after A1: {record}")
        if record["epoch"] != EPOCH_A or record["width"] != 64 or record["height"] != 32 or \
                record["stride"] != 256 or record["format"] != BGR_LINK2_FMT_BGRA:
            raise Failure(f"surface A geometry is wrong: {record}")
        if record["window_id"] != 0:
            raise Failure(f"surface A window_id {record['window_id']}")
        if record["slot_size"] != 8192:
            raise Failure(f"surface A slot_size {record['slot_size']}")
        for offset in record["slot_off"]:
            if offset < VAIL2_DATA_OFF or offset % 4096 or offset + record["slot_size"] > SECTION_BYTES:
                raise Failure(f"surface A slot offset {offset:#x} is outside the section")
        if record["slot_off"][0] == record["slot_off"][1]:
            raise Failure("surface A's two slots share an offset")
        if record["publish_seq"] % 2:
            raise Failure(f"surface A publish_seq {record['publish_seq']} is odd (a torn publish)")
        seq1 = record["publish_seq"]
        a1_latest_slot = record["latest_slot"]
        vail.check_frame_pixels(SURF_A, record["latest_slot"], 1)

        slot2 = pool.publish(SURF_A, 2)
        link.send(frame_message(SURF_A, slot2, 2, EPOCH_A))
        wait_until("A latest_frame 2", lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 2)
        record = vail.surface(SURF_A)
        log.write(f"after A2: {record}")
        if record["latest_slot"] == a1_latest_slot:
            raise Failure("surface A wrote frame 2 over frame 1's unACKed slot")
        if record["publish_seq"] <= seq1:
            raise Failure(f"surface A seqlock did not advance: {seq1} -> {record['publish_seq']}")
        if record["publish_seq"] % 2:
            raise Failure(f"surface A publish_seq {record['publish_seq']} is odd")
        seq2 = record["publish_seq"]
        vail.check_frame_pixels(SURF_A, record["latest_slot"], 2)

        slotb = pool.publish(SURF_B, 1)
        link.send(frame_message(SURF_B, slotb, 1, EPOCH_B))
        wait_until("B latest_frame 1", lambda: (vail.surface(SURF_B) or {}).get("latest_frame") == 1)
        recordb = vail.surface(SURF_B)
        log.write(f"after B1: {recordb}")
        if recordb["width"] != 48 or recordb["height"] != 24 or recordb["stride"] != 192 or \
                recordb["epoch"] != EPOCH_B:
            raise Failure(f"surface B geometry is wrong: {recordb}")
        vail.check_frame_pixels(SURF_B, recordb["latest_slot"], 1)
        header = vail.global_header()
        if header["surfaces"] != 2:
            raise Failure(f"section has {header['surfaces']} surfaces, wanted 2")

        # ---- an ACK frees by frame and is forwarded verbatim ----
        control.send(control_message(VAIL2_CONTROL_ACK, SURF_A, 1, EPOCH_A))
        forwarded = link.recv_ack(5)
        if forwarded != (SURF_A, 1, EPOCH_A):
            raise Failure(f"forwarded ACK {forwarded} != ({SURF_A}, 1, {EPOCH_A})")
        if not pool.ack(SURF_A, 1, EPOCH_A):
            raise Failure("fake pool did not hold A1")
        log.write(f"forwarded ACK: {forwarded}")

        slot3 = pool.publish(SURF_A, 3)
        link.send(frame_message(SURF_A, slot3, 3, EPOCH_A))
        wait_until("A latest_frame 3", lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 3)
        record = vail.surface(SURF_A)
        log.write(f"after A3: {record}")
        if record["latest_slot"] not in (0, 1):
            raise Failure(f"surface A latest_slot {record['latest_slot']} is not a slot")
        vail.check_frame_pixels(SURF_A, record["latest_slot"], 3)
        if record["publish_seq"] <= seq2:
            raise Failure("surface A seqlock did not advance for frame 3")
        if record["publish_seq"] % 2:
            raise Failure(f"surface A publish_seq {record['publish_seq']} is odd")

        # ---- duplicate, late and wrong-epoch ACKs are ignored ----
        for description, message in (
            ("duplicate", control_message(VAIL2_CONTROL_ACK, SURF_A, 1, EPOCH_A)),
            ("late", control_message(VAIL2_CONTROL_ACK, SURF_A, 999, EPOCH_A)),
            ("wrong epoch", control_message(VAIL2_CONTROL_ACK, SURF_A, 2, EPOCH_A + 1000)),
        ):
            control.send(message)
            if link.recv_record(0.3) is not None:
                raise Failure(f"{description} ACK was forwarded")
            log.write(f"{description} ACK: ignored")

        # ---- the free slot was frame-keyed: A2's ACK frees slot 1, not A3's ----
        control.send(control_message(VAIL2_CONTROL_ACK, SURF_A, 2, EPOCH_A))
        forwarded = link.recv_ack(5)
        if forwarded != (SURF_A, 2, EPOCH_A):
            raise Failure(f"forwarded ACK {forwarded} != ({SURF_A}, 2, {EPOCH_A})")
        if not pool.ack(SURF_A, 2, EPOCH_A):
            raise Failure("fake pool did not hold A2")
        slot4 = pool.publish(SURF_A, 4)
        link.send(frame_message(SURF_A, slot4, 4, EPOCH_A))
        wait_until("A latest_frame 4", lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 4)
        record = vail.surface(SURF_A)
        log.write(f"after A4: {record}")
        vail.check_frame_pixels(SURF_A, record["latest_slot"], 4)

        # A3's ACK is the fourth and last accepted one (it also frees a fake-pool slot for A5).
        control.send(control_message(VAIL2_CONTROL_ACK, SURF_A, 3, EPOCH_A))
        forwarded = link.recv_ack(5)
        if forwarded != (SURF_A, 3, EPOCH_A):
            raise Failure(f"forwarded ACK {forwarded} != ({SURF_A}, 3, {EPOCH_A})")
        if not pool.ack(SURF_A, 3, EPOCH_A):
            raise Failure("fake pool did not hold A3")

        # ---- B's ACK, then a second B frame ----
        control.send(control_message(VAIL2_CONTROL_ACK, SURF_B, 1, EPOCH_B))
        forwarded = link.recv_ack(5)
        if forwarded != (SURF_B, 1, EPOCH_B):
            raise Failure(f"forwarded ACK {forwarded} != ({SURF_B}, 1, {EPOCH_B})")
        if not pool.ack(SURF_B, 1, EPOCH_B):
            raise Failure("fake pool did not hold B1")
        slotb2 = pool.publish(SURF_B, 2)
        link.send(frame_message(SURF_B, slotb2, 2, EPOCH_B))
        wait_until("B latest_frame 2", lambda: (vail.surface(SURF_B) or {}).get("latest_frame") == 2)
        vail.check_frame_pixels(SURF_B, vail.surface(SURF_B)["latest_slot"], 2)

        # ---- a surface that does not fit is refused and not half-written ----
        before = vail.global_header()
        slotc = pool.publish(SURF_C, 1)
        link.send(frame_message(SURF_C, slotc, 1, EPOCH_C))
        time.sleep(0.3)
        after = vail.global_header()
        if vail.surface(SURF_C) is not None:
            raise Failure("a surface that does not fit was written to the section")
        if after["surfaces"] != 2 or after["publishes"] != before["publishes"]:
            raise Failure(f"refused surface changed the section: {before} -> {after}")
        log.write(f"surface C refused: {before} -> {after}")

        # ---- UNMAP clears the record ----
        link.send(unmap_message(SURF_B, EPOCH_B))
        wait_until("B unmap", lambda: vail.surface(SURF_B) is None)
        if vail.global_header()["surfaces"] != 1:
            raise Failure("UNMAP did not decrement the live surface count")

        # ---- STOP freezes the section ----
        control.send(control_message(VAIL2_CONTROL_STOP))
        wait_until("global stop", lambda: vail.global_header()["stop"] == 1)
        record = vail.surface(SURF_A)
        frozen = (record["latest_frame"], record["publish_seq"], vail.global_header()["publishes"])
        slot5 = pool.publish(SURF_A, 5)
        link.send(frame_message(SURF_A, slot5, 5, EPOCH_A))
        time.sleep(0.3)
        record = vail.surface(SURF_A)
        now = (record["latest_frame"], record["publish_seq"], vail.global_header()["publishes"])
        if now != frozen:
            raise Failure(f"STOP did not freeze the section: {frozen} -> {now}")
        log.write(f"STOP froze the section at {frozen}")

        control.close()
        control = None
        try:
            done = output.wait_for("VAIL2_RELAY_DONE ", 10)
        except Exception:
            done = None
        if done is None:
            raise Failure(f"relay did not finish; output:\n{output.text()}")
        log.write(f"done: {done}")
        stats = dict(item.split("=", 1) for item in done.split()[1:] if "=" in item)
        if stats.get("result") != "0":
            raise Failure(f"relay result {stats.get('result')}: {done}")
        want = {
            "published": "6",   # A1, A2, A3, A4, B1, B2
            "acks": "4",        # A1, A2, A3, B1
            "ignored": "3",     # duplicate, late, wrong epoch
            "dropped": "0",
            "refused": "1",     # C1
            "refused_surfaces": "1",
            "stopped": "1",     # A5 after STOP
            "surfaces": "1",    # B was unmapped
            "stop": "1",
            "setups": "2",      # the header-only SETUP and the grown one
        }
        for key, value in want.items():
            if stats.get(key) != value:
                raise Failure(f"DONE {key}={stats.get(key)}, wanted {value}: {done}")
        relay.wait(timeout=10)
        if relay.returncode != 0:
            raise Failure(f"relay exited {relay.returncode}")
        log.write("PASS")
        print("vail_relay2_test: PASS")
        return 0
    finally:
        if control is not None:
            try:
                control.close()
            except OSError:
                pass
        if relay.poll() is None:
            relay.terminate()
            try:
                relay.wait(timeout=5)
            except subprocess.TimeoutExpired:
                relay.kill()
                relay.wait()
        link.close()
        shutil.rmtree(work, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True, help="directory for the build and the test log")
    parser.add_argument("--cc", default=os.environ.get("CC", "cc"))
    args = parser.parse_args()
    try:
        return run(args)
    except Failure as error:
        print(f"vail_relay2_test: FAIL: {error}")
        return 1
    except Exception as error:  # keep the failure visible in the log too
        import traceback
        traceback.print_exc()
        print(f"vail_relay2_test: FAIL: {error}")
        return 1


if __name__ == "__main__":
    sys.exit(main())
