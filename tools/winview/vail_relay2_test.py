#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""vail-relay2: relay viewer-link v2 frames into a VAIL v2 section.

The test process is the fake viewer-link v2 server (a memfd pool plus SCM_RIGHTS SETUP, FRAME and
UNMAP over AF_UNIX/SOCK_SEQPACKET) and the presenter (32-byte ACK/STOP controls). It builds the relay
from source, starts it against both endpoints, and inspects the VAIL v2 section file the relay creates.

Phases (--phase, default all):

  main     two surfaces appear at surface[] with their geometry, window_id, window origin, latest_frame/latest_slot
           and 4 KiB-aligned slots at or after 0x1000; each publish moves the surface's seqlock
           (publish_seq) and the slot named by latest_slot holds exactly that frame's pixels. A
           presenter ACK {surface_id, frame, epoch} frees the VAIL slot by frame and is forwarded to
           the link server. Duplicate, late and wrong-epoch ACKs are ignored. A presenter reconnect
           is adopted without restarting the relay. A surface that does not fit is refused whole and
           its frame is ACKed upstream (buffer release); once UNMAP frees room the same surface is
           retried and published. STOP freezes the section.
  death    the link dies -> the relay exits nonzero and unlinks the section.
  restart  a clean exit unlinks the section, and a second run with the same --section NAME starts.
  stall    a silent presenter: the relay releases the oldest unACKed slot after --stall-ms (default
           500 ms, mirroring A3's STALLED), ACKs it upstream and publishes fresh frames again.
  input    a 64-byte VAIL2_CTRL_INPUT record (a 32-byte control header plus a 32-byte
           input_event_wire) is written to --input-device as exactly its 32-byte event; invalid
           events and an unwritable device are counted without dropping the control loop.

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

# ---- native/linux/link/viewer_link2.h ----
BGR_LINK2_MAGIC = 0x324C4742
BGR_LINK2_VERSION = 3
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

# struct bgr_link2_surface, 88 bytes: 8 u32, window_x/window_y (int32), then 6 u64
LINK2_SURF_FMT = "<8I2i6Q"
LINK2_SURF_BYTES = struct.calcsize(LINK2_SURF_FMT)
assert LINK2_SURF_BYTES == 88
# struct bgr_link2_shm's fixed part, 56 bytes: 6 u32 then 4 u64
LINK2_HDR_FMT = "<6I4Q"
LINK2_HDR_BYTES = struct.calcsize(LINK2_HDR_FMT)

# ---- tools/winview/vail_pool_v2.h ----
VAIL2_MAGIC = 0x4C494156
VAIL2_VERSION = 3
VAIL2_MAX_SURFACES = 16
VAIL2_SLOTS = 2
VAIL2_GLOBAL_BYTES = 64
VAIL2_SURFACE_OFF = 0x40
VAIL2_SURFACE_BYTES = 128
VAIL2_DATA_OFF = 0x1000
VAIL2_CONTROL_ACK = 2
VAIL2_CONTROL_STOP = 3
VAIL2_CTRL_INPUT = 4
VAIL2_CONTROL_FMT = "<4I2Q"

# struct input_event_wire: type, code, x, y, buttons, down, timestamp (the inject.py layout).
INPUT_FMT = "<IIiiIIQ"
assert struct.calcsize(INPUT_FMT) == 32
INPUT_TYPE_KEY = 1
INPUT_TYPE_POINTER = 2
INPUT_TYPE_SCROLL = 3
INPUT_KEEP = 0xFFFFFFFF

# struct vail2_global: magic, version, surfaces, stop, control_seq, publishes, bytes + 3 reserved u64
VAIL2_GLOBAL_FMT = "<4I3Q3Q"
# struct vail2_surface: id, window_id, window_x, window_y, epoch, w, h, stride, format, latest_frame,
#                       latest_slot, flags, slot_off[2], slot_size, publish_seq, reserved[5]
VAIL2_SURF_FMT = "<2I2iQ4IQ2I2QQQ5Q"
assert struct.calcsize(VAIL2_SURF_FMT) == VAIL2_SURFACE_BYTES

SURF_A = 101
SURF_B = 202
SURF_C = 303
EPOCH_A = 11
EPOCH_B = 22
EPOCH_C = 33
WIN_A = 7001
WIN_B = 7002
WIN_C = 7003
# The guest window origin (screen points) each surface carries through the link and into the section.
ORIGIN_A = (120, -30)
ORIGIN_B = (-64, 75)
ORIGIN_C = (300, 400)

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
        self.lock = threading.Lock()

    def write(self, line):
        with self.lock:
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

    def add_surface(self, sid, epoch, width, height, window_id, origin=(0, 0), fmt=BGR_LINK2_FMT_BGRA):
        stride = width * 4
        slot_size = align4k(stride * height)
        offsets = []
        for _ in range(BGR_LINK2_SLOTS):
            offsets.append(self.next_off)
            self.next_off += slot_size
        self.surfaces[sid] = {
            "id": sid,
            "window_id": window_id,
            "window_x": origin[0],
            "window_y": origin[1],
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
                record["slots"], record["latest_slot"], record["window_id"],
                record["window_x"], record["window_y"], record["epoch"],
                record["latest_frame"], record["publish_seq"], record["slot_size"],
                record["slot_off"][0], record["slot_off"][1],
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

    def close_conn(self):
        if self.conn is not None:
            self.conn.close()
            self.conn = None

    def close(self):
        self.close_conn()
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

    def send_input(self, surface_id, event):
        """One 64-byte VAIL2_CTRL_INPUT record: a 32-byte header plus a 32-byte event."""
        if len(event) != 32:
            raise Failure("input event is not 32 bytes")
        header = struct.pack(VAIL2_CONTROL_FMT, VAIL2_CTRL_INPUT, surface_id, 0, 0, 0, 0)
        self.sock.sendall(header + event)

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
            if values[0] == sid and values[11] != 0:
                return {
                    "index": i, "id": values[0], "window_id": values[1],
                    "window_x": values[2], "window_y": values[3], "epoch": values[4],
                    "width": values[5], "height": values[6], "stride": values[7], "format": values[8],
                    "latest_frame": values[9], "latest_slot": values[10], "flags": values[11],
                    "slot_off": [values[12], values[13]], "slot_size": values[14],
                    "publish_seq": values[15],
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


class RelayRun:
    """One vail-relay2 process plus its fake link server and presenter."""

    def __init__(self, binary, work, section, link_name, log, extra=()):
        self.binary = binary
        self.work = work
        self.section = section
        self.section_path = work / section
        self.link_path = str(work / link_name)
        self.control_path = str(work / (link_name + ".control"))
        self.extra = list(extra)
        self.log = log
        self.link = LinkServer(self.link_path)
        self.proc = None
        self.output = None
        self.control = None
        self.ready = ""
        self.stats = {}

    def start(self):
        command = [
            str(self.binary), "--link", self.link_path, "--control", self.control_path,
            "--mount", str(self.work), "--section", self.section,
            "--object-root", "\\TEST\\wslg", "--connect-timeout", "10",
        ] + self.extra
        self.log.write(f"relay: {command!r}")
        self.proc = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                     text=True, encoding="utf-8", errors="replace", bufsize=1)
        self.output = Output(self.proc)

    def wait_ready(self, timeout=15):
        ready = self.output.wait_for("VAIL2_RELAY_READY ", timeout)
        if ready is None:
            raise Failure(f"relay never became ready; output:\n{self.output.text()}")
        self.ready = ready
        self.log.write(f"ready: {ready}")
        fields = dict(item.split("=", 1) for item in ready.split()[1:] if "=" in item)
        if pathlib.Path(fields["file"]) != self.section_path:
            raise Failure(f"section file {fields['file']} != {self.section_path}")
        if fields.get("path") != "\\TEST\\wslg\\" + self.section:
            raise Failure(f"object path {fields.get('path')!r} ignores --object-root")
        return fields

    def accept(self):
        self.link.accept(10)

    def connect_control(self):
        self.control = Control(self.control_path, 10)

    def reconnect_control(self):
        if self.control is not None:
            self.control.close()
        self.control = Control(self.control_path, 10)

    def close_control(self):
        if self.control is not None:
            self.control.close()
            self.control = None

    def terminate(self):
        if self.proc is not None and self.proc.poll() is None:
            self.proc.terminate()

    def finish(self, expected_result, timeout=10):
        done = self.output.wait_for("VAIL2_RELAY_DONE ", timeout)
        if done is None:
            raise Failure(f"relay did not finish; output:\n{self.output.text()}")
        self.log.write(f"done: {done}")
        self.stats = dict(item.split("=", 1) for item in done.split()[1:] if "=" in item)
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            raise Failure(f"relay did not exit; output:\n{self.output.text()}")
        if self.stats.get("result") != str(expected_result):
            raise Failure(f"DONE result={self.stats.get('result')}, wanted {expected_result}: {done}")
        if self.proc.returncode != expected_result:
            raise Failure(f"relay exited {self.proc.returncode}, wanted {expected_result}")
        return self.stats

    def check_section_gone(self):
        if self.section_path.exists():
            raise Failure(f"the relay left {self.section_path} behind")

    def cleanup(self):
        try:
            self.close_control()
        except OSError:
            pass
        if self.proc is not None and self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait()
        self.link.close()


def build_relay(root, out, cc, log):
    binary = out / "vail-relay2"
    command = [
        cc, "-std=gnu11", "-O2", "-g", "-Wall", "-Wextra",
        "-I", str(root / "native" / "linux" / "link"), "-I", str(root / "tools" / "winview"),
        "-o", str(binary),
        str(root / "tools" / "winview" / "vail_relay2.c"),
        str(root / "native" / "linux" / "link" / "viewer_link2.c"),
    ]
    log.write(f"build: {command!r}")
    completed = subprocess.run(command, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                               text=True, encoding="utf-8", errors="replace")
    log.write(completed.stdout.rstrip())
    if completed.returncode != 0:
        raise Failure(f"relay did not build (cc exit {completed.returncode})")
    return binary


def check_stats(stats, want):
    for key, value in want.items():
        if stats.get(key) != value:
            raise Failure(f"DONE {key}={stats.get(key)}, wanted {value}: {stats}")


def phase_main(binary, work, log):
    run = RelayRun(binary, work, "vail2-main", "link-main.sock", log,
                   ["--section-bytes", str(SECTION_BYTES), "--stall-ms", "5000"])
    run.start()
    try:
        fields = run.wait_ready()
        if int(fields["bytes"]) != SECTION_BYTES:
            raise Failure(f"section is {fields['bytes']} bytes, wanted {SECTION_BYTES}")
        run.accept()
        run.connect_control()

        pool = FakePool(0xD000)
        # B1 starts header-only and re-sends SETUP when the pool grows; exercise both mappings.
        run.link.send_setup(pool)
        pool.set_map_size(0xD000)
        pool.add_surface(SURF_A, EPOCH_A, 64, 32, WIN_A, ORIGIN_A)
        pool.add_surface(SURF_B, EPOCH_B, 48, 24, WIN_B, ORIGIN_B)
        pool.add_surface(SURF_C, EPOCH_C, 64, 32, WIN_C, ORIGIN_C)
        run.link.send_setup(pool)

        vail = Vail(str(run.section_path), SECTION_BYTES)
        header = vail.global_header()
        log.write(f"global: {header}")
        if header["magic"] != VAIL2_MAGIC or header["version"] != VAIL2_VERSION:
            raise Failure(f"bad section header {header}")
        if header["bytes"] != SECTION_BYTES or header["surfaces"] != 0:
            raise Failure(f"bad initial section header {header}")

        # ---- A and B appear, each slot holds exactly its frame ----
        slot1 = pool.publish(SURF_A, 1)
        run.link.send(frame_message(SURF_A, slot1, 1, EPOCH_A))
        wait_until("A latest_frame 1", lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 1)
        record = vail.surface(SURF_A)
        log.write(f"after A1: {record}")
        if record["epoch"] != EPOCH_A or record["width"] != 64 or record["height"] != 32 or \
                record["stride"] != 256 or record["format"] != BGR_LINK2_FMT_BGRA:
            raise Failure(f"surface A geometry is wrong: {record}")
        if record["window_id"] != WIN_A:
            raise Failure(f"surface A window_id {record['window_id']} != {WIN_A}")
        if (record["window_x"], record["window_y"]) != ORIGIN_A:
            raise Failure(f"surface A origin {record['window_x'], record['window_y']} != {ORIGIN_A}")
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
        run.link.send(frame_message(SURF_A, slot2, 2, EPOCH_A))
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
        run.link.send(frame_message(SURF_B, slotb, 1, EPOCH_B))
        wait_until("B latest_frame 1", lambda: (vail.surface(SURF_B) or {}).get("latest_frame") == 1)
        recordb = vail.surface(SURF_B)
        log.write(f"after B1: {recordb}")
        if recordb["width"] != 48 or recordb["height"] != 24 or recordb["stride"] != 192 or \
                recordb["epoch"] != EPOCH_B:
            raise Failure(f"surface B geometry is wrong: {recordb}")
        if recordb["window_id"] != WIN_B:
            raise Failure(f"surface B window_id {recordb['window_id']} != {WIN_B}")
        if (recordb["window_x"], recordb["window_y"]) != ORIGIN_B:
            raise Failure(f"surface B origin {recordb['window_x'], recordb['window_y']} != {ORIGIN_B}")
        vail.check_frame_pixels(SURF_B, recordb["latest_slot"], 1)
        header = vail.global_header()
        if header["surfaces"] != 2:
            raise Failure(f"section has {header['surfaces']} surfaces, wanted 2")

        # ---- the presenter may reconnect without restarting the relay ----
        run.reconnect_control()
        log.write("presenter reconnected")

        # ---- an ACK frees by frame and is forwarded verbatim ----
        run.control.send(control_message(VAIL2_CONTROL_ACK, SURF_A, 1, EPOCH_A))
        forwarded = run.link.recv_ack(5)
        if forwarded != (SURF_A, 1, EPOCH_A):
            raise Failure(f"forwarded ACK {forwarded} != ({SURF_A}, 1, {EPOCH_A})")
        if not pool.ack(SURF_A, 1, EPOCH_A):
            raise Failure("fake pool did not hold A1")
        log.write(f"forwarded ACK: {forwarded}")

        slot3 = pool.publish(SURF_A, 3)
        run.link.send(frame_message(SURF_A, slot3, 3, EPOCH_A))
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
            run.control.send(message)
            if run.link.recv_record(0.3) is not None:
                raise Failure(f"{description} ACK was forwarded")
            log.write(f"{description} ACK: ignored")

        # ---- the free slot was frame-keyed: A2's ACK frees slot 1, not A3's ----
        run.control.send(control_message(VAIL2_CONTROL_ACK, SURF_A, 2, EPOCH_A))
        forwarded = run.link.recv_ack(5)
        if forwarded != (SURF_A, 2, EPOCH_A):
            raise Failure(f"forwarded ACK {forwarded} != ({SURF_A}, 2, {EPOCH_A})")
        if not pool.ack(SURF_A, 2, EPOCH_A):
            raise Failure("fake pool did not hold A2")
        slot4 = pool.publish(SURF_A, 4)
        run.link.send(frame_message(SURF_A, slot4, 4, EPOCH_A))
        wait_until("A latest_frame 4", lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 4)
        record = vail.surface(SURF_A)
        log.write(f"after A4: {record}")
        vail.check_frame_pixels(SURF_A, record["latest_slot"], 4)

        # A3's ACK is the fourth and last accepted one (it also frees a fake-pool slot for A5).
        run.control.send(control_message(VAIL2_CONTROL_ACK, SURF_A, 3, EPOCH_A))
        forwarded = run.link.recv_ack(5)
        if forwarded != (SURF_A, 3, EPOCH_A):
            raise Failure(f"forwarded ACK {forwarded} != ({SURF_A}, 3, {EPOCH_A})")
        if not pool.ack(SURF_A, 3, EPOCH_A):
            raise Failure("fake pool did not hold A3")

        # ---- B's ACK, then a second B frame ----
        run.control.send(control_message(VAIL2_CONTROL_ACK, SURF_B, 1, EPOCH_B))
        forwarded = run.link.recv_ack(5)
        if forwarded != (SURF_B, 1, EPOCH_B):
            raise Failure(f"forwarded ACK {forwarded} != ({SURF_B}, 1, {EPOCH_B})")
        if not pool.ack(SURF_B, 1, EPOCH_B):
            raise Failure("fake pool did not hold B1")
        slotb2 = pool.publish(SURF_B, 2)
        run.link.send(frame_message(SURF_B, slotb2, 2, EPOCH_B))
        wait_until("B latest_frame 2", lambda: (vail.surface(SURF_B) or {}).get("latest_frame") == 2)
        vail.check_frame_pixels(SURF_B, vail.surface(SURF_B)["latest_slot"], 2)

        # ---- a surface that does not fit is refused whole and its frame is released upstream ----
        before = vail.global_header()
        slotc = pool.publish(SURF_C, 1)
        run.link.send(frame_message(SURF_C, slotc, 1, EPOCH_C))
        released = run.link.recv_ack(5)
        if released != (SURF_C, 1, EPOCH_C):
            raise Failure(f"refused frame was not ACKed upstream: {released}")
        if not pool.ack(SURF_C, 1, EPOCH_C):
            raise Failure("fake pool did not hold C1")
        time.sleep(0.05)
        after = vail.global_header()
        if vail.surface(SURF_C) is not None:
            raise Failure("a surface that does not fit was written to the section")
        if after["surfaces"] != 2 or after["publishes"] != before["publishes"]:
            raise Failure(f"refused surface changed the section: {before} -> {after}")
        log.write(f"surface C refused and released upstream: {before} -> {after}")

        # ---- UNMAP frees B's region; the refused surface is retried and now fits ----
        run.link.send(unmap_message(SURF_B, EPOCH_B))
        wait_until("B unmap", lambda: vail.surface(SURF_B) is None)
        if vail.global_header()["surfaces"] != 1:
            raise Failure("UNMAP did not decrement the live surface count")
        slotc2 = pool.publish(SURF_C, 2)
        run.link.send(frame_message(SURF_C, slotc2, 2, EPOCH_C))
        wait_until("C retried", lambda: (vail.surface(SURF_C) or {}).get("latest_frame") == 2)
        recordc = vail.surface(SURF_C)
        log.write(f"after C2: {recordc}")
        if recordc["window_id"] != WIN_C:
            raise Failure(f"surface C window_id {recordc['window_id']} != {WIN_C}")
        if (recordc["window_x"], recordc["window_y"]) != ORIGIN_C:
            raise Failure(f"surface C origin {recordc['window_x'], recordc['window_y']} != {ORIGIN_C}")
        vail.check_frame_pixels(SURF_C, recordc["latest_slot"], 2)
        if vail.global_header()["surfaces"] != 2:
            raise Failure("the retried surface was not added to the section")

        # ---- STOP freezes the section ----
        run.control.send(control_message(VAIL2_CONTROL_STOP))
        wait_until("global stop", lambda: vail.global_header()["stop"] == 1)
        record = vail.surface(SURF_A)
        frozen = (record["latest_frame"], record["publish_seq"], vail.global_header()["publishes"])
        slot5 = pool.publish(SURF_A, 5)
        run.link.send(frame_message(SURF_A, slot5, 5, EPOCH_A))
        time.sleep(0.3)
        record = vail.surface(SURF_A)
        now = (record["latest_frame"], record["publish_seq"], vail.global_header()["publishes"])
        if now != frozen:
            raise Failure(f"STOP did not freeze the section: {frozen} -> {now}")
        log.write(f"STOP froze the section at {frozen}")

        # ---- a clean shutdown (SIGTERM, not a dying link) exits zero and unlinks the section ----
        run.close_control()
        run.terminate()
        stats = run.finish(0)
        check_stats(stats, {
            "published": "7",   # A1, A2, A3, A4, B1, B2, C2
            "acks": "4",        # presenter ACKs A1, A2, A3, B1
            "ignored": "3",     # duplicate, late, wrong epoch
            "dropped": "0",
            "refused": "1",     # C1
            "refused_surfaces": "1",
            "released": "1",    # C1 was ACKed upstream on refusal
            "stalled": "0",
            "stopped": "1",     # A5 after STOP
            "surfaces": "2",    # A and the retried C
            "stop": "1",
            "setups": "2",
            "unmaps": "1",
            "control_connects": "2",
            "ack_errors": "0",
            "link_gone": "0",
        })
        run.check_section_gone()
        log.write("phase main: PASS")
    finally:
        run.cleanup()


def phase_death(binary, work, log):
    run = RelayRun(binary, work, "vail2-death", "link-death.sock", log,
                   ["--section-bytes", str(SECTION_BYTES), "--stall-ms", "5000"])
    run.start()
    try:
        run.wait_ready()
        run.accept()
        run.connect_control()
        # The daemon dies: the relay must notice EOF, exit nonzero and clean the section up.
        run.link.close_conn()
        stats = run.finish(1)
        if stats.get("link_gone") != "1":
            raise Failure(f"link death was not reported: {stats}")
        run.check_section_gone()
        log.write("phase death: PASS")
    finally:
        run.cleanup()


def phase_restart(binary, work, log):
    first = RelayRun(binary, work, "vail2-restart", "link-restart1.sock", log,
                     ["--section-bytes", str(SECTION_BYTES), "--stall-ms", "5000"])
    first.start()
    try:
        first.wait_ready()
        if not first.section_path.exists():
            raise Failure("the relay did not create its section file")
        first.terminate()
        first.finish(0)
        first.check_section_gone()
    finally:
        first.cleanup()
    # The same --section NAME must start again: the previous run left no file behind.
    second = RelayRun(binary, work, "vail2-restart", "link-restart2.sock", log,
                      ["--section-bytes", str(SECTION_BYTES), "--stall-ms", "5000"])
    second.start()
    try:
        second.wait_ready()
        second.terminate()
        second.finish(0)
        second.check_section_gone()
        log.write("phase restart: PASS")
    finally:
        second.cleanup()


def phase_stall(binary, work, log):
    run = RelayRun(binary, work, "vail2-stall", "link-stall.sock", log,
                   ["--section-bytes", str(SECTION_BYTES), "--stall-ms", "150"])
    run.start()
    try:
        run.wait_ready()
        run.accept()
        run.connect_control()
        pool = FakePool(0x5000)
        pool.set_map_size(0x5000)
        pool.add_surface(SURF_A, EPOCH_A, 64, 32, WIN_A, ORIGIN_A)
        run.link.send_setup(pool)
        vail = Vail(str(run.section_path), SECTION_BYTES)

        slot1 = pool.publish(SURF_A, 1)
        run.link.send(frame_message(SURF_A, slot1, 1, EPOCH_A))
        wait_until("stall A latest_frame 1",
                   lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 1)
        slot2 = pool.publish(SURF_A, 2)
        run.link.send(frame_message(SURF_A, slot2, 2, EPOCH_A))
        wait_until("stall A latest_frame 2",
                   lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 2)

        # No presenter ACK: after the stall deadline the relay releases the unACKed slots upstream.
        time.sleep(0.4)
        released = []
        while True:
            forwarded = run.link.recv_ack(0.4)
            if forwarded is None:
                break
            released.append(forwarded)
            if not pool.ack(*forwarded):
                raise Failure(f"stall released a frame the fake pool did not hold: {forwarded}")
        if not released:
            raise Failure("a silent presenter left both slots wedged (no upstream release)")
        for sid, frame, epoch in released:
            if sid != SURF_A or epoch != EPOCH_A or frame not in (1, 2):
                raise Failure(f"unexpected stall release {sid, frame, epoch}")
        log.write(f"stall released: {released}")

        # The freed slot accepts a fresh frame again.
        slot3 = pool.publish(SURF_A, 3)
        run.link.send(frame_message(SURF_A, slot3, 3, EPOCH_A))
        wait_until("stall A latest_frame 3",
                   lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 3)
        vail.check_frame_pixels(SURF_A, vail.surface(SURF_A)["latest_slot"], 3)

        run.close_control()
        run.terminate()
        stats = run.finish(0)
        if int(stats.get("stalled", "0")) < 1:
            raise Failure(f"no stalled frame was counted: {stats}")
        if int(stats.get("released", "0")) < 1:
            raise Failure(f"no released frame was counted: {stats}")
        if stats.get("published") != "3" or stats.get("surfaces") != "1":
            raise Failure(f"unexpected stall-run counters: {stats}")
        run.check_section_gone()
        log.write("phase stall: PASS")
    finally:
        run.cleanup()


def phase_input(binary, work, log):
    """C2: 64-byte VAIL2_CTRL_INPUT records reach --input-device as their 32-byte events.

    Run 1 writes valid pointer/key/scroll events to a temp file, drops two invalid events
    without writing them, and proves the control loop still forwards a later ACK. Run 2 points
    --input-device at an unwritable path: the write failure is counted and the loop stays alive.
    """
    device = work / "beringia-input0"
    device.write_bytes(b"")
    run = RelayRun(binary, work, "vail2-input", "link-input.sock", log,
                   ["--section-bytes", str(SECTION_BYTES), "--stall-ms", "5000",
                    "--input-device", str(device)])
    run.start()
    try:
        fields = run.wait_ready()
        if fields.get("input") != str(device):
            raise Failure(f"relay did not report --input-device {device}: {fields}")
        run.accept()
        run.connect_control()
        pool = FakePool(0x5000)
        pool.set_map_size(0x5000)
        pool.add_surface(SURF_A, EPOCH_A, 64, 32, WIN_A, ORIGIN_A)
        run.link.send_setup(pool)
        vail = Vail(str(run.section_path), SECTION_BYTES)
        slot1 = pool.publish(SURF_A, 1)
        run.link.send(frame_message(SURF_A, slot1, 1, EPOCH_A))
        wait_until("input phase A1", lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 1)

        pointer = struct.pack(INPUT_FMT, INPUT_TYPE_POINTER, 0, 320, 51, 1, 0, 0)
        key = struct.pack(INPUT_FMT, INPUT_TYPE_KEY, 0x04, 0, 0, 0, 1, 0)
        scroll = struct.pack(INPUT_FMT, INPUT_TYPE_SCROLL, 0, 0, 120, 0, 0, 0)
        expected = b""
        for event in (pointer, key, scroll):
            run.control.send_input(SURF_A, event)
            expected += event
            wait_until(f"input device received {len(expected)} bytes",
                       lambda: device.read_bytes() == expected)
        log.write(f"input: {len(expected)} bytes written to {device}")

        # Invalid embedded events are consumed but never written.
        for bad in (struct.pack(INPUT_FMT, 9, 0, 0, 0, 0, 0, 0),
                    struct.pack(INPUT_FMT, INPUT_TYPE_POINTER, 0, 40000, 0, 1, 0, 0)):
            run.control.send_input(SURF_A, bad)
        time.sleep(0.1)
        if device.read_bytes() != expected:
            raise Failure("an invalid input event reached --input-device")

        # The control loop survived: the next ACK is still forwarded to the link server.
        run.control.send(control_message(VAIL2_CONTROL_ACK, SURF_A, 1, EPOCH_A))
        forwarded = run.link.recv_ack(5)
        if forwarded != (SURF_A, 1, EPOCH_A):
            raise Failure(f"forwarded ACK after inputs {forwarded} != ({SURF_A}, 1, {EPOCH_A})")
        if not pool.ack(SURF_A, 1, EPOCH_A):
            raise Failure("fake pool did not hold A1")

        run.close_control()
        run.terminate()
        stats = run.finish(0)
        check_stats(stats, {"inputs": "3", "input_invalid": "2", "input_errors": "0"})
        log.write("phase input: valid/invalid events PASS")
    finally:
        run.cleanup()

    # An input device that cannot be opened is a counted error, not a dead control loop.
    missing = work / "missing" / "beringia-input"
    run = RelayRun(binary, work, "vail2-input-error", "link-input-error.sock", log,
                   ["--section-bytes", str(SECTION_BYTES), "--stall-ms", "5000",
                    "--input-device", str(missing)])
    run.start()
    try:
        run.wait_ready()
        run.accept()
        run.connect_control()
        pool = FakePool(0x5000)
        pool.set_map_size(0x5000)
        pool.add_surface(SURF_A, EPOCH_A, 64, 32, WIN_A, ORIGIN_A)
        run.link.send_setup(pool)
        vail = Vail(str(run.section_path), SECTION_BYTES)
        slot1 = pool.publish(SURF_A, 1)
        run.link.send(frame_message(SURF_A, slot1, 1, EPOCH_A))
        wait_until("input error phase A1",
                   lambda: (vail.surface(SURF_A) or {}).get("latest_frame") == 1)

        run.control.send_input(SURF_A, struct.pack(INPUT_FMT, INPUT_TYPE_KEY, 0x04, 0, 0, 0, 1, 0))
        time.sleep(0.1)
        run.control.send(control_message(VAIL2_CONTROL_ACK, SURF_A, 1, EPOCH_A))
        forwarded = run.link.recv_ack(5)
        if forwarded != (SURF_A, 1, EPOCH_A):
            raise Failure(f"forwarded ACK after a write failure {forwarded}")
        if not pool.ack(SURF_A, 1, EPOCH_A):
            raise Failure("fake pool did not hold A1")

        run.close_control()
        run.terminate()
        stats = run.finish(0)
        check_stats(stats, {"inputs": "0", "input_invalid": "0", "input_errors": "1"})
        log.write("phase input: unwritable device is counted and the loop survives")
    finally:
        run.cleanup()
    log.write("phase input: PASS")


PHASES = {
    "main": phase_main,
    "death": phase_death,
    "restart": phase_restart,
    "stall": phase_stall,
    "input": phase_input,
}


def run(args):
    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    log_path = out / "vail-relay2-test.log"
    log_path.write_text("", encoding="utf-8")
    log = Log(str(log_path))
    root = pathlib.Path(__file__).resolve().parent.parent.parent
    relay_binary = build_relay(root, out, args.cc, log)

    work = pathlib.Path(tempfile.mkdtemp(prefix="vail-relay2-"))
    try:
        selected = list(PHASES) if args.phase == "all" else [args.phase]
        for name in selected:
            log.write(f"=== phase {name}")
            PHASES[name](relay_binary, work, log)
        log.write("PASS")
        print("vail_relay2_test: PASS")
        return 0
    finally:
        shutil.rmtree(work, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True, help="directory for the build and the test log")
    parser.add_argument("--cc", default=os.environ.get("CC", "cc"))
    parser.add_argument("--phase", choices=["all"] + list(PHASES), default="all")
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
