#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""VAIL v2 Windows tests: the read-only mapper and the multi-surface native presenter.

Phase 1 (B3, unchanged): the test process is the fake producer. Python ctypes creates a
pagefile-backed section in this session's BaseNamedObjects, writes the frozen vail_pool_v2.h header
and two surfaces with known geometry, window origin and latest frames, and keeps the section mapped while
vail-map2.exe opens it read-only. The mapper must print each surface's
id/window_id/win_x/win_y/epoch/geometry/format/latest_frame/latest_slot and exit 0. A missing section, a bad
magic/version, a total size outside the frozen 256 MiB ceiling or larger than the mapping, and an
out-of-bounds slot offset must each exit nonzero with a message on stderr.

Phase 2 (C1): the same fake producer publishes two window surfaces (ids 1 and 2, 60 paced frames
each) into a real section and hosts the test-only control endpoint that beringia-presenter reaches
with --control-tcp. The presenter must create one borderless, movable, topmost window per surface
with the surface's geometry, present each complete frame exactly once and ACK {surface_id, frame,
epoch} only after Present returns. The test asserts the window set, geometry and styles from the
real HWNDs, that no surface-0 window exists, and that every surface ACKed each published complete
frame exactly once after the final frame stayed stable (a duplicate Present would add a second ACK).

Phase 3 (C2): window lifecycle and input. The fake producer adds surface 2 next to surface 1,
changes surface 1's epoch (the window must be rebuilt), sends mouse and keyboard messages to a
surface window (the presenter must emit a 64-byte VAIL2_CTRL_INPUT record on the same control
channel, mapping the client point to guest_abs = surface origin + local and then scaling it onto the
HID 0..32767 axes as round(guest * 32767 / 1920 or / 1080)), toggles WM_MODE_FULLSCREEN with Alt+F11
(both halves consumed; windows hidden, ACKs still advance), forwards bare F11 down and up to the
guest, removes surface 1 (its window is destroyed) and closes surface 2 (its window is hidden and
stops ACKing). A fourth phase starts the presenter with the
test-only --window-cap 2: a hidden window is evicted for a third surface and a fourth surface is
rejected and counted. A fifth phase drives the rejection bookkeeping: a surface rejected at the cap,
accepted after a slot frees, removed, and then a new surface rejected (the removed id must not stay
in the counted set), and (in a second presenter life) the same id rejected again (that rejection
must be counted again).

beringia-presenter.exe and vail-map2.exe are built from source by tools/winview/build.sh through WSL
(the MinGW cross compiler lives there); --mapper/--presenter skip their builds. Run from Windows:

  python -I '\\\\wsl.localhost\\Ubuntu-24.04\\home\\solar\\wt\\gpu-main\\tools\\winview\\vail2_present_test.py' \
    --out '\\\\wsl.localhost\\Ubuntu-24.04\\home\\solar\\beringia-work\\c1-vail2'
"""
import argparse
import ctypes
import pathlib
import re
import socket
import struct
import subprocess
import sys
import threading
import time
import traceback
import uuid
from ctypes import wintypes

# ---- tools/winview/vail_pool_v2.h (frozen by B2; do not change) ----
VAIL2_MAGIC = 0x4C494156
VAIL2_VERSION = 3
VAIL2_MAX_SURFACES = 16
VAIL2_SLOTS = 2
VAIL2_MAX_BYTES = 256 << 20
VAIL2_GLOBAL_BYTES = 64
VAIL2_SURFACE_OFF = 0x40
VAIL2_SURFACE_BYTES = 128
VAIL2_DATA_OFF = 0x1000
VAIL2_SURFACE_LIVE = 1
VAIL2_FMT_BGRA = 0x42475241

# struct vail2_global: magic, version, surfaces, stop, control_seq, publishes, bytes + 3 reserved u64
VAIL2_GLOBAL_FMT = "<4I3Q3Q"
# struct vail2_surface: id, window_id, window_x, window_y, epoch, w, h, stride, format, latest_frame,
#                       latest_slot, flags, slot_off[2], slot_size, publish_seq, reserved[5]
VAIL2_SURF_FMT = "<2I2iQ4IQ2I2QQQ5Q"
assert struct.calcsize(VAIL2_GLOBAL_FMT) == VAIL2_GLOBAL_BYTES
assert struct.calcsize(VAIL2_SURF_FMT) == VAIL2_SURFACE_BYTES

PAGE_READWRITE = 0x04
FILE_MAP_READ = 0x0004
FILE_MAP_WRITE = 0x0002

# Surface A is 64x32 BGRA, surface B is 48x24 BGRA; each owns two contiguous 8 KiB slots.
SECTION_BYTES = 0x9000
SURFACES = (
    {
        "id": 101, "window_id": 7001, "window_x": 11, "window_y": -7, "epoch": 11,
        "width": 64, "height": 32, "stride": 256,
        "format": VAIL2_FMT_BGRA, "latest_frame": 41, "latest_slot": 1, "slot_size": 8192,
        "publish_seq": 8, "slot_off": (0x1000, 0x3000),
    },
    {
        "id": 202, "window_id": 7002, "window_x": 300, "window_y": 42, "epoch": 22,
        "width": 48, "height": 24, "stride": 192,
        "format": VAIL2_FMT_BGRA, "latest_frame": 42, "latest_slot": 0, "slot_size": 8192,
        "publish_seq": 4, "slot_off": (0x5000, 0x7000),
    },
)

# ---- C1: two window surfaces. Surface 0 is the reserved full-screen display ring and is never
# written into the VAIL v2 section, so the presenter must never create a window for it. ----
PRESENTER_SURFACE_SPECS = (
    {"id": 1, "epoch": 0x11, "width": 320, "height": 200},
    {"id": 2, "epoch": 0x22, "width": 240, "height": 160},
)
PRESENTER_FRAMES = 60
PRESENTER_PREFIX = "Beringia surface "
PRESENTER_CLASS = "BeringiaPresenterV2"
VAIL2_CONTROL_ACK = 2

# struct vail2_control: type, surface_id, reserved, reserved2, frame, epoch
VAIL2_CONTROL_FMT = "<4I2Q"
assert struct.calcsize(VAIL2_CONTROL_FMT) == 32

# ---- C2: window lifecycle and the input bridge ----
VAIL2_CTRL_INPUT = 4
VAIL2_INPUT_KEY = 1
VAIL2_INPUT_POINTER = 2
VAIL2_INPUT_SCROLL = 3
VAIL2_INPUT_KEEP = 0xFFFFFFFF
# struct input_event_wire, the Windows twin of tools/input/inject.py's EVENT struct.
INPUT_FMT = "<IIiiIIQ"
assert struct.calcsize(INPUT_FMT) == 32

# Byte offsets inside one 128-byte struct vail2_surface that the publisher updates per frame.
SURF_LATEST_FRAME_OFF = 40
SURF_LATEST_SLOT_OFF = 48
SURF_PUBLISH_SEQ_OFF = 80
SURF_EPOCH_OFF = 16
SURF_FLAGS_OFF = 52
GLOBAL_SURFACES_OFF = 8

# Win32 messages the lifecycle phase posts to a surface window.
WM_CLOSE = 0x0010
WM_KEYDOWN = 0x0100
WM_KEYUP = 0x0101
WM_SYSKEYDOWN = 0x0104
WM_SYSKEYUP = 0x0105
WM_MOUSEMOVE = 0x0200
WM_LBUTTONDOWN = 0x0201
WM_LBUTTONUP = 0x0202
WM_NCHITTEST = 0x0084
HTCLIENT = 1
VK_F11 = 0x7A
MK_LBUTTON = 0x0001

# V1 input scaling: guest screen points -> the guest HID's absolute 0..32767 axes, assuming the
# ruling's fixed 1920x1080 guest display (tools/winview/input_bridge.h).
INPUT_DISPLAY_WIDTH = 1920
INPUT_DISPLAY_HEIGHT = 1080
INPUT_HID_MAX = 32767


def hid_axis(guest, extent):
    """input_bridge.cpp's scale_axis(): round to nearest and clamp to 0..32767."""
    scaled = guest * INPUT_HID_MAX
    if scaled <= 0:
        return 0
    return min(INPUT_HID_MAX, (scaled + extent // 2) // extent)


def MAKELPARAM(x, y):
    return (x & 0xFFFF) | ((y & 0xFFFF) << 16)
# Global publishes counter (struct vail2_global: magic, version, surfaces, stop, control_seq,
# publishes, bytes, reserved[3]).
GLOBAL_PUBLISHES_OFF = 24


class Failure(Exception):
    pass


class Log:
    def __init__(self, path):
        self.path = path
        path.write_text("", encoding="utf-8")

    def write(self, line):
        with open(self.path, "a", encoding="utf-8") as stream:
            stream.write(line + "\n")


def kernel32():
    """Bind the Win32 calls the fake producer needs (Windows only)."""
    lib = ctypes.WinDLL("kernel32", use_last_error=True)
    lib.CreateFileMappingW.argtypes = [wintypes.HANDLE, wintypes.LPVOID, wintypes.DWORD,
                                       wintypes.DWORD, wintypes.DWORD, wintypes.LPCWSTR]
    lib.CreateFileMappingW.restype = wintypes.HANDLE
    lib.MapViewOfFile.argtypes = [wintypes.HANDLE, wintypes.DWORD, wintypes.DWORD,
                                  wintypes.DWORD, ctypes.c_size_t]
    lib.MapViewOfFile.restype = wintypes.LPVOID
    lib.UnmapViewOfFile.argtypes = [wintypes.LPCVOID]
    lib.UnmapViewOfFile.restype = wintypes.BOOL
    lib.CloseHandle.argtypes = [wintypes.HANDLE]
    lib.CloseHandle.restype = wintypes.BOOL
    return lib


class Producer:
    """A named pagefile-backed section holding the frozen VAIL v2 layout."""

    def __init__(self, lib, name, size):
        self.lib = lib
        self.name = name
        self.size = size
        self.mapping = lib.CreateFileMappingW(wintypes.HANDLE(-1), None, PAGE_READWRITE,
                                              size >> 32, size & 0xFFFFFFFF, name)
        if not self.mapping:
            raise Failure(f"CreateFileMappingW {name}: {ctypes.get_last_error()}")
        base = lib.MapViewOfFile(self.mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, size)
        if not base:
            error = ctypes.get_last_error()
            lib.CloseHandle(self.mapping)
            raise Failure(f"MapViewOfFile {name}: {error}")
        self.base = base
        ctypes.memset(base, 0, size)

    def write(self, offset, data):
        if offset + len(data) > self.size:
            raise Failure(f"write at {offset:#x} exceeds the {self.size:#x}-byte section")
        ctypes.memmove(self.base + offset, data, len(data))

    def close(self):
        if self.base:
            self.lib.UnmapViewOfFile(self.base)
            self.base = None
        if self.mapping:
            self.lib.CloseHandle(self.mapping)
            self.mapping = None


def create_section(lib, name, magic=VAIL2_MAGIC, version=VAIL2_VERSION, header_bytes=SECTION_BYTES,
                   surfaces=SURFACES, slot_override=None):
    """Publish a complete VAIL v2 image in a SECTION_BYTES mapping, optionally corrupted."""
    producer = Producer(lib, name, SECTION_BYTES)
    try:
        producer.write(0, struct.pack(VAIL2_GLOBAL_FMT, magic, version, len(surfaces), 0, 5, 7,
                                      header_bytes, 0, 0, 0))
        for index, surface in enumerate(surfaces):
            offsets = list(surface["slot_off"])
            if slot_override is not None and index == slot_override[0]:
                offsets[slot_override[1]] = slot_override[2]
            producer.write(VAIL2_SURFACE_OFF + index * VAIL2_SURFACE_BYTES, struct.pack(
                VAIL2_SURF_FMT, surface["id"], surface["window_id"],
                surface["window_x"], surface["window_y"], surface["epoch"],
                surface["width"], surface["height"], surface["stride"], surface["format"],
                surface["latest_frame"], surface["latest_slot"], VAIL2_SURFACE_LIVE,
                offsets[0], offsets[1], surface["slot_size"], surface["publish_seq"],
                0, 0, 0, 0, 0))
        return producer
    except Exception:
        producer.close()
        raise


def run_mapper(mapper, name, log):
    command = [str(mapper), "--section", name]
    log.write(f"mapper: {command!r}")
    completed = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                               encoding="utf-8", errors="replace", timeout=30)
    log.write(f"exit: {completed.returncode}")
    log.write(f"stdout:\n{completed.stdout.rstrip()}")
    log.write(f"stderr:\n{completed.stderr.rstrip()}")
    return completed


def parse_fields(line, skip):
    fields = {}
    for token in line.split()[skip:]:
        key, separator, value = token.partition("=")
        if separator:
            fields[key] = value
    return fields


def parse_surfaces(stdout):
    surfaces = {}
    for line in stdout.splitlines():
        if not line.startswith("vail-map2: surface "):
            continue
        fields = parse_fields(line, 2)
        try:
            surfaces[int(fields["id"], 0)] = fields
        except (KeyError, ValueError):
            raise Failure(f"unparseable surface line: {line!r}")
    return surfaces


def check_surface(fields, surface):
    for key in ("window_id", "epoch", "width", "height", "stride", "format", "latest_frame",
                "latest_slot", "slot_size"):
        got = int(fields[key], 0)
        if got != surface[key]:
            raise Failure(f"surface {surface['id']} {key}={got}, wanted {surface[key]}")
    for mapper_key, spec_key in (("win_x", "window_x"), ("win_y", "window_y")):
        got = int(fields[mapper_key], 0)
        if got != surface[spec_key]:
            raise Failure(f"surface {surface['id']} {mapper_key}={got}, wanted {surface[spec_key]}")
    for key, wanted in zip(("slot_off0", "slot_off1"), surface["slot_off"]):
        got = int(fields[key], 0)
        if got != wanted:
            raise Failure(f"surface {surface['id']} {key}={got:#x}, wanted {wanted:#x}")
        if got < VAIL2_DATA_OFF or got % 4096 or got + surface["slot_size"] > SECTION_BYTES:
            raise Failure(f"surface {surface['id']} {key}={got:#x} is outside the section")


def presenter_layout():
    """Lay out two window surfaces and their two contiguous, page-aligned slots."""
    base = VAIL2_DATA_OFF
    layout = []
    for spec in PRESENTER_SURFACE_SPECS:
        stride = spec["width"] * 4
        slot_size = (stride * spec["height"] + 4095) & ~4095
        layout.append({
            "id": spec["id"], "window_id": 0, "window_x": 0, "window_y": 0, "epoch": spec["epoch"],
            "width": spec["width"], "height": spec["height"], "stride": stride,
            "format": VAIL2_FMT_BGRA, "slot_size": slot_size,
            "slot_off": (base, base + slot_size),
            "publish_seq": 0, "latest_frame": 0, "latest_slot": 0,
            "slot_frame": [None, None],
        })
        base += 2 * slot_size
    return layout, base


def create_presenter_section(lib, name, layout, total):
    """Publish a complete VAIL v2 image whose two surfaces start with no latest frame."""
    producer = Producer(lib, name, total)
    try:
        producer.write(0, struct.pack(VAIL2_GLOBAL_FMT, VAIL2_MAGIC, VAIL2_VERSION, len(layout), 0,
                                      0, 0, total, 0, 0, 0))
        for index, surface in enumerate(layout):
            producer.write(VAIL2_SURFACE_OFF + index * VAIL2_SURFACE_BYTES, struct.pack(
                VAIL2_SURF_FMT, surface["id"], surface["window_id"],
                surface["window_x"], surface["window_y"], surface["epoch"],
                surface["width"], surface["height"], surface["stride"], surface["format"],
                surface["latest_frame"], surface["latest_slot"], VAIL2_SURFACE_LIVE,
                surface["slot_off"][0], surface["slot_off"][1], surface["slot_size"],
                surface["publish_seq"], 0, 0, 0, 0, 0))
        return producer
    except Exception:
        producer.close()
        raise


def surface_field(producer, index, offset, fmt, value):
    producer.write(VAIL2_SURFACE_OFF + index * VAIL2_SURFACE_BYTES + offset,
                   struct.pack(fmt, value))


def publish_frame(producer, index, surface, frame, slot, publishes):
    """Copy one frame into a free slot, then publish it with the v2 seqlock protocol.

    The writer makes publish_seq odd while it copies, stores latest_frame/latest_slot, and finally
    makes publish_seq even, so a reader that sees an unchanged even sequence saw a complete record.
    x86 store order, which both sides share, is what makes the Python stores visible in this order.
    """
    surface_field(producer, index, SURF_PUBLISH_SEQ_OFF, "<Q", surface["publish_seq"] + 1)
    surface["publish_seq"] += 1
    row = bytes((surface["id"] * 67 + frame * 13 + (i & 0xFF)) & 0xFF
                for i in range(surface["stride"]))
    producer.write(surface["slot_off"][slot], row * surface["height"])
    surface_field(producer, index, SURF_LATEST_FRAME_OFF, "<Q", frame)
    surface_field(producer, index, SURF_LATEST_SLOT_OFF, "<I", slot)
    surface["latest_frame"] = frame
    surface["latest_slot"] = slot
    surface_field(producer, index, SURF_PUBLISH_SEQ_OFF, "<Q", surface["publish_seq"] + 1)
    surface["publish_seq"] += 1
    producer.write(GLOBAL_PUBLISHES_OFF, struct.pack("<Q", publishes))


# ---- C2: mutable section helpers for lifecycle phases ----

def align4k(n):
    return (n + 4095) & ~4095


def lifecycle_layout(specs):
    """Lay out dynamic window surfaces, each with two contiguous page-aligned slots."""
    base = VAIL2_DATA_OFF
    layout = []
    for spec in specs:
        stride = spec["width"] * 4
        slot_size = align4k(stride * spec["height"])
        origin = spec.get("origin", (0, 0))
        layout.append({
            "id": spec["id"], "window_id": spec.get("window_id", 7000 + spec["id"]),
            "window_x": origin[0], "window_y": origin[1], "epoch": spec["epoch"],
            "width": spec["width"], "height": spec["height"], "stride": stride,
            "format": VAIL2_FMT_BGRA, "slot_size": slot_size,
            "slot_off": (base, base + slot_size), "publish_seq": 0,
            "latest_frame": 0, "latest_slot": 0, "slot_frame": [None, None],
            "index": len(layout),
        })
        base += 2 * slot_size
    return layout, base


def create_dynamic_section(lib, name, total):
    """A section with an empty surface table that the test fills and empties in place."""
    producer = Producer(lib, name, total)
    try:
        producer.write(0, struct.pack(VAIL2_GLOBAL_FMT, VAIL2_MAGIC, VAIL2_VERSION, 0, 0, 0, 0,
                                      total, 0, 0, 0))
        return producer
    except Exception:
        producer.close()
        raise


def set_surface_count(producer, count):
    producer.write(GLOBAL_SURFACES_OFF, struct.pack("<I", count))


def write_surface(producer, surface, live=True):
    """Publish one surface record; the LIVE flag is the last store, so a reader never sees a
    half-written record. A dead surface keeps its slot bytes but its flag is cleared."""
    offset = VAIL2_SURFACE_OFF + surface["index"] * VAIL2_SURFACE_BYTES
    producer.write(offset, struct.pack(
        VAIL2_SURF_FMT, surface["id"], surface["window_id"],
        surface["window_x"], surface["window_y"], surface["epoch"],
        surface["width"], surface["height"], surface["stride"], surface["format"],
        surface["latest_frame"], surface["latest_slot"], 0,
        surface["slot_off"][0], surface["slot_off"][1], surface["slot_size"],
        surface["publish_seq"], 0, 0, 0, 0, 0))
    producer.write(offset + SURF_FLAGS_OFF, struct.pack("<I", VAIL2_SURFACE_LIVE if live else 0))


def change_epoch(producer, surface, epoch):
    """Retire the old epoch's latest frame and install a new epoch, inside the seqlock."""
    offset = VAIL2_SURFACE_OFF + surface["index"] * VAIL2_SURFACE_BYTES
    surface_field(producer, surface["index"], SURF_PUBLISH_SEQ_OFF, "<Q",
                  surface["publish_seq"] + 1)
    surface["publish_seq"] += 1
    producer.write(offset + SURF_LATEST_FRAME_OFF, struct.pack("<Q", 0))
    surface["latest_frame"] = 0
    producer.write(offset + SURF_EPOCH_OFF, struct.pack("<Q", epoch))
    surface["epoch"] = epoch
    surface_field(producer, surface["index"], SURF_PUBLISH_SEQ_OFF, "<Q",
                  surface["publish_seq"] + 1)
    surface["publish_seq"] += 1


def publish_lifecycle_frame(producer, surface, frame, server, publishes):
    """Publish frame N after its slot's previous frame was ACKed, then count it."""
    slot = (frame - 1) % VAIL2_SLOTS
    previous = surface["slot_frame"][slot]
    if previous is not None:
        server.wait_frame(surface["id"], previous, 5)
    publish_frame(producer, surface["index"], surface, frame, slot, publishes + 1)
    surface["slot_frame"][slot] = frame
    return publishes + 1


def check_lifecycle_window(window, surface):
    wanted = (surface["width"], surface["height"])
    if window["client"] != wanted or window["window"] != wanted:
        raise Failure(f"surface {surface['id']} window geometry {window['client']}/"
                      f"{window['window']}, wanted {wanted}")
    if window["style"] & 0x00C00000:  # WS_CAPTION
        raise Failure(f"surface {surface['id']} window is not borderless")


def parse_summary(stdout):
    for line in stdout.splitlines():
        if line.startswith("presenter: summary "):
            return dict(item.split("=", 1) for item in line.split()[2:] if "=" in item)
    raise Failure(f"presenter printed no summary line: {stdout[-2000:]}")


class ControlServer:
    """The test-only --control-tcp endpoint: collect and validate the presenter's ACK records."""

    def __init__(self, epochs, frames):
        self.epochs = dict(epochs)
        self.frames = frames
        self.listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen(1)
        self.port = self.listener.getsockname()[1]
        self.conn = None
        self.cond = threading.Condition()
        self.by_frame = {surface_id: {} for surface_id in self.epochs}
        self.duplicates = []
        self.invalid = []
        self.inputs = []
        self.input_invalid = []
        self.closed = False
        self.reader = None

    def accept(self, timeout):
        self.listener.settimeout(timeout)
        self.conn, _ = self.listener.accept()
        self.listener.close()
        self.listener = None
        self.conn.settimeout(None)
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()

    def _read(self):
        buffer = b""
        try:
            while True:
                chunk = self.conn.recv(4096)
                if not chunk:
                    break
                buffer += chunk
                while len(buffer) >= 32:
                    message_type = struct.unpack_from("<I", buffer, 0)[0]
                    if message_type == VAIL2_CTRL_INPUT:
                        if len(buffer) < 64:
                            break
                        self._input_record(buffer[:64])
                        buffer = buffer[64:]
                    else:
                        self._record(buffer[:32])
                        buffer = buffer[32:]
        except OSError:
            pass
        finally:
            with self.cond:
                self.closed = True
                self.cond.notify_all()

    def _record(self, raw):
        message_type, surface_id, reserved, reserved2, frame, epoch = struct.unpack(
            VAIL2_CONTROL_FMT, raw)
        problem = None
        if message_type != VAIL2_CONTROL_ACK:
            problem = f"type {message_type}"
        elif surface_id not in self.by_frame:
            problem = f"surface_id {surface_id}"
        elif reserved or reserved2:
            problem = f"reserved {reserved}/{reserved2}"
        elif not 1 <= frame <= self.frames:
            problem = f"frame {frame}"
        elif epoch != self.epochs[surface_id]:
            problem = f"epoch {epoch}, wanted {self.epochs[surface_id]}"
        with self.cond:
            if problem:
                self.invalid.append(f"control record {raw.hex()}: {problem}")
            else:
                if frame in self.by_frame[surface_id]:
                    self.duplicates.append((surface_id, frame))
                self.by_frame[surface_id][frame] = epoch
            self.cond.notify_all()

    def _input_record(self, raw):
        """One 64-byte VAIL2_CTRL_INPUT record: a 32-byte control header plus a 32-byte event."""
        message_type, surface_id, reserved, reserved2, frame, epoch = struct.unpack(
            VAIL2_CONTROL_FMT, raw[:32])
        etype, code, x, y, buttons, down, timestamp = struct.unpack(INPUT_FMT, raw[32:])
        problem = None
        if message_type != VAIL2_CTRL_INPUT:
            problem = f"type {message_type}"
        elif surface_id not in self.by_frame:
            problem = f"surface_id {surface_id}"
        elif reserved or reserved2 or frame or epoch:
            problem = f"header {reserved}/{reserved2}/{frame}/{epoch}"
        elif etype not in (VAIL2_INPUT_KEY, VAIL2_INPUT_POINTER, VAIL2_INPUT_SCROLL):
            problem = f"event type {etype}"
        elif etype == VAIL2_INPUT_KEY and (code == 0 or down not in (0, 1)):
            problem = f"key code {code} down {down}"
        elif etype == VAIL2_INPUT_POINTER and down:
            problem = f"pointer down {down}"
        elif etype == VAIL2_INPUT_POINTER and (x < -1 or x > 32767 or y < -1 or y > 32767):
            problem = f"pointer x/y {x}/{y}"
        elif etype == VAIL2_INPUT_POINTER and buttons != VAIL2_INPUT_KEEP and buttons & ~0x7:
            problem = f"pointer buttons {buttons:#x}"
        elif etype == VAIL2_INPUT_SCROLL and (code or buttons or down):
            problem = f"scroll code/buttons/down {code}/{buttons}/{down}"
        record = {"surface_id": surface_id, "type": etype, "code": code, "x": x, "y": y,
                  "buttons": buttons, "down": down, "timestamp": timestamp, "raw": raw}
        with self.cond:
            if problem:
                self.input_invalid.append(f"input record {raw.hex()}: {problem}")
            self.inputs.append(record)
            self.cond.notify_all()

    def set_epoch(self, surface_id, epoch):
        with self.cond:
            self.epochs[surface_id] = epoch

    def wait_frame(self, surface_id, frame, timeout):
        deadline = time.monotonic() + timeout
        with self.cond:
            while frame not in self.by_frame[surface_id]:
                if self.closed:
                    raise Failure(f"control channel closed before surface {surface_id} "
                                  f"frame {frame} was ACKed")
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise Failure(f"timeout waiting for surface {surface_id} frame {frame} ACK")
                self.cond.wait(remaining)

    def wait_no_frame(self, surface_id, frame, timeout):
        deadline = time.monotonic() + timeout
        with self.cond:
            while time.monotonic() < deadline:
                if frame in self.by_frame[surface_id]:
                    raise Failure(f"surface {surface_id} frame {frame} was ACKed, but that "
                                  f"surface should have stopped presenting")
                self.cond.wait(min(0.05, max(0.0, deadline - time.monotonic())))

    def wait_inputs(self, count, timeout):
        deadline = time.monotonic() + timeout
        with self.cond:
            while len(self.inputs) < count:
                if self.closed and len(self.inputs) < count:
                    raise Failure(f"control channel closed after {len(self.inputs)} input "
                                  f"records, wanted {count}")
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise Failure(f"timeout waiting for {count} input records, saw "
                                  f"{len(self.inputs)}")
                self.cond.wait(remaining)
            return list(self.inputs[:count])

    def close(self):
        if self.conn:
            try:
                self.conn.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            self.conn.close()
            self.conn = None
        if self.listener:
            self.listener.close()
            self.listener = None


class RECT(ctypes.Structure):
    _fields_ = [("left", wintypes.LONG), ("top", wintypes.LONG),
                ("right", wintypes.LONG), ("bottom", wintypes.LONG)]


class POINT(ctypes.Structure):
    _fields_ = [("x", wintypes.LONG), ("y", wintypes.LONG)]


def enumerate_presenter_windows(pid, visible_only=True):
    """Return the presenter's top-level windows of its class (visible ones by default)."""
    user32 = ctypes.WinDLL("user32", use_last_error=True)
    # Compare physical pixels like the presenter does: the window sizes are surface geometry.
    try:
        user32.SetProcessDpiAwarenessContext.argtypes = [wintypes.HANDLE]
        user32.SetProcessDpiAwarenessContext.restype = wintypes.BOOL
        user32.SetProcessDpiAwarenessContext(wintypes.HANDLE(-4))  # per-monitor aware v2
    except (AttributeError, OSError):
        try:
            user32.SetProcessDPIAware()
        except (AttributeError, OSError):
            pass
    enum_proc = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    user32.EnumWindows.argtypes = [enum_proc, wintypes.LPARAM]
    user32.EnumWindows.restype = wintypes.BOOL
    user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    user32.GetWindowThreadProcessId.restype = wintypes.DWORD
    user32.IsWindowVisible.argtypes = [wintypes.HWND]
    user32.IsWindowVisible.restype = wintypes.BOOL
    user32.IsIconic.argtypes = [wintypes.HWND]
    user32.IsIconic.restype = wintypes.BOOL
    user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
    user32.GetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
    user32.GetClientRect.argtypes = [wintypes.HWND, ctypes.POINTER(RECT)]
    user32.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(RECT)]
    user32.GetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int]
    user32.GetWindowLongW.restype = wintypes.LONG

    windows = []

    @enum_proc
    def callback(hwnd, _lparam):
        owner = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value != pid:
            return True
        class_name = ctypes.create_unicode_buffer(128)
        user32.GetClassNameW(hwnd, class_name, 128)
        if class_name.value != PRESENTER_CLASS:
            return True
        visible = bool(user32.IsWindowVisible(hwnd))
        if visible_only and not visible:
            return True
        title = ctypes.create_unicode_buffer(256)
        user32.GetWindowTextW(hwnd, title, 256)
        client, window = RECT(), RECT()
        user32.GetClientRect(hwnd, ctypes.byref(client))
        user32.GetWindowRect(hwnd, ctypes.byref(window))
        windows.append({
            "hwnd": int(hwnd),
            "title": title.value,
            "visible": visible,
            "iconic": bool(user32.IsIconic(hwnd)),
            "client": (client.right - client.left, client.bottom - client.top),
            "window": (window.right - window.left, window.bottom - window.top),
            "style": user32.GetWindowLongW(hwnd, -16) & 0xFFFFFFFF,   # GWL_STYLE
            "exstyle": user32.GetWindowLongW(hwnd, -20) & 0xFFFFFFFF, # GWL_EXSTYLE
        })
        return True

    if not user32.EnumWindows(callback, 0):
        raise Failure(f"EnumWindows: {ctypes.get_last_error()}")
    return windows


def user32():
    """The Win32 message/show calls the lifecycle phase uses on the presenter's windows."""
    lib = ctypes.WinDLL("user32", use_last_error=True)
    lib.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
    lib.PostMessageW.restype = wintypes.BOOL
    lib.SendMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
    lib.SendMessageW.restype = wintypes.LPARAM
    lib.ShowWindow.argtypes = [wintypes.HWND, ctypes.c_int]
    lib.ShowWindow.restype = wintypes.BOOL
    lib.IsWindow.argtypes = [wintypes.HWND]
    lib.IsWindow.restype = wintypes.BOOL
    lib.ClientToScreen.argtypes = [wintypes.HWND, ctypes.POINTER(POINT)]
    lib.ClientToScreen.restype = wintypes.BOOL
    return lib


def presenter_title_surface(title):
    match = re.fullmatch(re.escape(PRESENTER_PREFIX) + r"(\d+)", title)
    return int(match.group(1)) if match else None


def window_for(windows, surface_id):
    for window in windows:
        if presenter_title_surface(window["title"]) == surface_id:
            return window
    return None


def wait_windows(description, pid, predicate, timeout=8.0):
    deadline = time.monotonic() + timeout
    windows = []
    while time.monotonic() < deadline:
        windows = enumerate_presenter_windows(pid, visible_only=False)
        if predicate(windows):
            return windows
        time.sleep(0.02)
    raise Failure(f"timed out waiting for {description}; windows="
                  f"{[(w['title'], w['visible'], w['iconic']) for w in windows]}")


def check_presenter_windows(windows, layout):
    expected = {surface["id"]: surface for surface in layout}
    seen = {}
    for window in windows:
        match = re.fullmatch(re.escape(PRESENTER_PREFIX) + r"(\d+)", window["title"])
        if not match:
            raise Failure(f"unexpected presenter window title {window['title']!r}")
        surface_id = int(match.group(1))
        if surface_id == 0:
            raise Failure("presenter created a surface-0 (full-screen) window")
        if surface_id not in expected:
            raise Failure(f"presenter created a window for unknown surface {surface_id}")
        if surface_id in seen:
            raise Failure(f"presenter created two windows for surface {surface_id}")
        seen[surface_id] = window
    if set(seen) != set(expected):
        raise Failure(f"presenter windows {sorted(seen)}, wanted {sorted(expected)}")
    for surface_id, window in seen.items():
        surface = expected[surface_id]
        wanted = (surface["width"], surface["height"])
        if window["client"] != wanted:
            raise Failure(f"surface {surface_id} client area {window['client']}, wanted {wanted}")
        if window["window"] != wanted:
            raise Failure(f"surface {surface_id} window size {window['window']}, wanted {wanted}")
        if window["style"] & 0x00C00000:  # WS_CAPTION
            raise Failure(f"surface {surface_id} window is not borderless (style "
                          f"{window['style']:#x})")
        if not window["exstyle"] & 0x00000008:  # WS_EX_TOPMOST
            raise Failure(f"surface {surface_id} window is not topmost (exstyle "
                          f"{window['exstyle']:#x})")


def run_presenter_phase(lib, presenter, log):
    layout, total = presenter_layout()
    name = f"beringia-vail2-present-{uuid.uuid4().hex}"
    producer = create_presenter_section(lib, name, layout, total)
    server = ControlServer({surface["id"]: surface["epoch"] for surface in layout},
                           PRESENTER_FRAMES)
    process = None
    publishes = 0
    try:
        command = [str(presenter), "--section", name,
                   "--control-tcp", f"127.0.0.1:{server.port}", "--seconds", "5", "--sync0"]
        log.write(f"presenter: {command!r}")
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   text=True, encoding="utf-8", errors="replace")
        server.accept(timeout=20)
        log.write("presenter: control channel connected")

        # Publish frame N+1 only after frame N was ACKed, so every complete frame reaches the
        # presenter exactly once instead of being skipped as a newer frame replaces it.
        for frame in range(1, PRESENTER_FRAMES + 1):
            for index, surface in enumerate(layout):
                slot = (frame - 1) % VAIL2_SLOTS
                previous = surface["slot_frame"][slot]
                if previous is not None:
                    server.wait_frame(surface["id"], previous, 5)
                publish_frame(producer, index, surface, frame, slot, publishes + 1)
                publishes += 1
                surface["slot_frame"][slot] = frame
            for surface in layout:
                server.wait_frame(surface["id"], frame, 5)
        log.write(f"presenter: published and ACKed {publishes} complete frames")

        if process.poll() is not None:
            raise Failure(f"presenter exited early with code {process.returncode}")
        windows = enumerate_presenter_windows(process.pid)
        check_presenter_windows(windows, layout)
        log.write("presenter windows: " + repr(
            sorted((w["title"], w["client"], w["window"], hex(w["style"]), hex(w["exstyle"]))
                   for w in windows)))

        # The last published frame stays latest while the presenter keeps polling. A presenter that
        # presented or ACKed a stable record again would produce a second ACK for frame 60.
        time.sleep(1.0)

        stdout, stderr = process.communicate(timeout=15)
        log.write(f"presenter exit: {process.returncode}")
        log.write(f"presenter stdout:\n{stdout.rstrip()}")
        log.write(f"presenter stderr:\n{stderr.rstrip()}")
        if process.returncode != 0:
            raise Failure(f"beringia-presenter exited {process.returncode}: {stderr.strip()}")

        if server.invalid:
            raise Failure(f"bad control records: {server.invalid[:4]}")
        if server.duplicates:
            raise Failure(f"duplicate ACKs for stable frames: {server.duplicates[:8]}")
        for surface in layout:
            frames = sorted(server.by_frame[surface["id"]])
            wanted = list(range(1, PRESENTER_FRAMES + 1))
            if frames != wanted:
                missing = sorted(set(wanted) - set(frames))
                extra = sorted(set(frames) - set(wanted))
                raise Failure(f"surface {surface['id']} ACKs {len(frames)}, wanted "
                              f"{PRESENTER_FRAMES}; missing {missing[:8]} extra {extra[:8]}")
        if publishes != PRESENTER_FRAMES * len(layout):
            raise Failure(f"published {publishes} frames, wanted {PRESENTER_FRAMES * len(layout)}")
        log.write(f"presenter: {len(windows)} windows, {publishes} published frames, "
                  f"{sum(len(v) for v in server.by_frame.values())} ACKs, no duplicates")
    finally:
        if process is not None and process.poll() is None:
            process.kill()
            process.communicate()
        server.close()
        producer.close()


def run_lifecycle_phase(lib, presenter, log):
    """C2: epoch rebuild, input mapping, fullscreen mode, removal and close."""
    specs = (
        {"id": 1, "epoch": 0x31, "width": 160, "height": 120, "origin": (120, -30)},
        {"id": 2, "epoch": 0x32, "width": 140, "height": 100, "origin": (300, 42)},
    )
    layout, total = lifecycle_layout(specs)
    name = f"beringia-vail2-lifecycle-{uuid.uuid4().hex}"
    producer = create_dynamic_section(lib, name, total)
    server = ControlServer({surface["id"]: surface["epoch"] for surface in layout}, 10)
    process = None
    publishes = 0
    try:
        command = [str(presenter), "--section", name,
                   "--control-tcp", f"127.0.0.1:{server.port}", "--seconds", "10", "--sync0"]
        log.write(f"lifecycle presenter: {command!r}")
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   text=True, encoding="utf-8", errors="replace")
        server.accept(timeout=20)
        log.write("lifecycle presenter: control channel connected")

        for surface in layout:
            write_surface(producer, surface)
        set_surface_count(producer, len(layout))

        # ---- two surfaces appear, each with its own window ----
        for surface in layout:
            publishes = publish_lifecycle_frame(producer, surface, 1, server, publishes)
            server.wait_frame(surface["id"], 1, 5)
        windows = wait_windows("two lifecycle windows", process.pid,
                               lambda ws: len(ws) == 2)
        for surface in layout:
            window = window_for(windows, surface["id"])
            if window is None:
                raise Failure(f"surface {surface['id']} has no window: {windows}")
            check_lifecycle_window(window, surface)
            if not window["visible"]:
                raise Failure(f"surface {surface['id']} window is not visible in WM_MODE_WINDOWS")
        log.write("lifecycle windows: " + repr(sorted(
            (w["title"], w["client"], w["window"], w["visible"]) for w in windows)))

        # ---- mouse and keyboard on surface 2 map to guest points, then to the HID axes ----
        u32 = user32()
        window2 = window_for(windows, 2)
        hwnd2 = window2["hwnd"]

        # The whole client area is clickable without Alt; Alt+drag is the move affordance.
        screen = POINT(5, 5)
        if not u32.ClientToScreen(hwnd2, ctypes.byref(screen)):
            raise Failure(f"ClientToScreen: {ctypes.get_last_error()}")
        hit = u32.SendMessageW(hwnd2, WM_NCHITTEST, 0, MAKELPARAM(screen.x, screen.y))
        if hit != HTCLIENT:
            raise Failure(f"WM_NCHITTEST without Alt returned {hit}, wanted HTCLIENT ({HTCLIENT})")
        log.write("lifecycle hit test: the top-left client point is HTCLIENT without Alt")

        base_inputs = len(server.inputs)
        for message, wp, x, y in ((WM_MOUSEMOVE, 0, 13, 9),
                                  (WM_LBUTTONDOWN, MK_LBUTTON, 13, 9),
                                  (WM_LBUTTONUP, 0, 13, 9)):
            if not u32.PostMessageW(hwnd2, message, wp, MAKELPARAM(x, y)):
                raise Failure(f"PostMessageW mouse {message:#x}: {ctypes.get_last_error()}")
        inputs = server.wait_inputs(base_inputs + 3, 5)
        pointer_events = inputs[base_inputs:]
        origin_x, origin_y = (300, 42)
        wanted_xy = (hid_axis(origin_x + 13, INPUT_DISPLAY_WIDTH),
                     hid_axis(origin_y + 9, INPUT_DISPLAY_HEIGHT))
        wanted_buttons = (VAIL2_INPUT_KEEP, 1, 0)
        for index, record in enumerate(pointer_events):
            if record["surface_id"] != 2 or record["type"] != VAIL2_INPUT_POINTER:
                raise Failure(f"pointer record {index} is {record}")
            if (record["x"], record["y"]) != wanted_xy:
                raise Failure(f"pointer record {index} maps to ({record['x']},{record['y']}), "
                              f"wanted {wanted_xy} (guest "
                              f"({origin_x + 13},{origin_y + 9}) scaled to 0..32767)")
            if record["buttons"] != wanted_buttons[index]:
                raise Failure(f"pointer record {index} buttons {record['buttons']:#x}, "
                              f"wanted {wanted_buttons[index]:#x}")
            if record["down"] or record["code"]:
                raise Failure(f"pointer record {index} carries code/down {record['code']}/"
                              f"{record['down']}")
        log.write(f"lifecycle pointer input: {[(r['x'], r['y'], r['buttons']) for r in pointer_events]}")
        log.write(f"lifecycle pointer scaling: guest ({origin_x + 13},{origin_y + 9}) -> "
                  f"{wanted_xy} on the 0..32767 HID axes")

        base_inputs = len(server.inputs)
        if not u32.PostMessageW(hwnd2, WM_KEYDOWN, 0x41, 0):   # 'A' -> HID usage 0x04
            raise Failure(f"PostMessageW WM_KEYDOWN: {ctypes.get_last_error()}")
        if not u32.PostMessageW(hwnd2, WM_KEYUP, 0x41, 0xC0000001):
            raise Failure(f"PostMessageW WM_KEYUP: {ctypes.get_last_error()}")
        inputs = server.wait_inputs(base_inputs + 2, 5)
        for index, record in enumerate(inputs[base_inputs:]):
            if record["surface_id"] != 2 or record["type"] != VAIL2_INPUT_KEY:
                raise Failure(f"key record {index} is {record}")
            if (record["code"], record["down"]) != (0x04, 1 - index):
                raise Failure(f"key record {index} is code {record['code']} down "
                              f"{record['down']}")
            if record["x"] or record["y"] or record["buttons"]:
                raise Failure(f"key record {index} carries pointer fields {record}")
        log.write("lifecycle keyboard input: HID usage 0x04 down/up on surface 2")

        # ---- bare F11 is a guest key: both halves are forwarded, and the mode does not change ----
        base_inputs = len(server.inputs)
        if not u32.PostMessageW(hwnd2, WM_KEYDOWN, VK_F11, 0):
            raise Failure(f"PostMessageW bare F11 down: {ctypes.get_last_error()}")
        if not u32.PostMessageW(hwnd2, WM_KEYUP, VK_F11, 0xC0000001):
            raise Failure(f"PostMessageW bare F11 up: {ctypes.get_last_error()}")
        inputs = server.wait_inputs(base_inputs + 2, 5)
        for index, record in enumerate(inputs[base_inputs:]):
            if record["surface_id"] != 2 or record["type"] != VAIL2_INPUT_KEY:
                raise Failure(f"bare F11 record {index} is {record}")
            if (record["code"], record["down"]) != (0x44, 1 - index):
                raise Failure(f"bare F11 record {index} is code {record['code']} down "
                              f"{record['down']}, wanted 0x44 {1 - index}")
        plain = enumerate_presenter_windows(process.pid)
        if len(plain) != 2 or not all(w["visible"] for w in plain):
            raise Failure("bare F11 changed the window mode")
        log.write("lifecycle bare F11: down/up forwarded to the guest, mode unchanged")

        # ---- an epoch change rebuilds only that surface's window ----
        old_window1 = window_for(windows, 1)
        change_epoch(producer, layout[0], 0x99)
        server.set_epoch(1, 0x99)
        publishes = publish_lifecycle_frame(producer, layout[0], 2, server, publishes)
        server.wait_frame(1, 2, 5)
        windows = wait_windows("surface 1's rebuilt window", process.pid,
                               lambda ws: (window_for(ws, 1) or {}).get("hwnd") not in
                               (None, old_window1["hwnd"]))
        new_window1 = window_for(windows, 1)
        if new_window1["hwnd"] == old_window1["hwnd"]:
            raise Failure("the epoch change did not rebuild surface 1's window")
        check_lifecycle_window(new_window1, layout[0])
        if window_for(windows, 2)["hwnd"] != hwnd2:
            raise Failure("the epoch change of surface 1 rebuilt surface 2's window")
        log.write(f"lifecycle epoch: surface 1 rebuilt {old_window1['hwnd']:#x} -> "
                  f"{new_window1['hwnd']:#x}")

        # ---- Alt+F11 hides the window surfaces; the capture stream and ACKs continue. Both the
        # down and the up are consumed: the combination only toggles the mode. ----
        alt_base = len(server.inputs)
        if not u32.PostMessageW(hwnd2, WM_SYSKEYDOWN, VK_F11, 0):
            raise Failure(f"PostMessageW Alt+F11 down: {ctypes.get_last_error()}")
        windows = wait_windows("WM_MODE_FULLSCREEN to hide both windows", process.pid,
                               lambda ws: len(ws) == 2 and not any(w["visible"] for w in ws))
        if not u32.PostMessageW(hwnd2, WM_SYSKEYUP, VK_F11, 0xC0000001):
            raise Failure(f"PostMessageW Alt+F11 up: {ctypes.get_last_error()}")
        for surface in layout:
            publishes = publish_lifecycle_frame(producer, surface, 3, server, publishes)
            server.wait_frame(surface["id"], 3, 5)
        log.write("lifecycle fullscreen: both windows hidden, ACKs advanced")

        if not u32.PostMessageW(hwnd2, WM_SYSKEYDOWN, VK_F11, 0):
            raise Failure(f"PostMessageW Alt+F11 down: {ctypes.get_last_error()}")
        windows = wait_windows("WM_MODE_WINDOWS to show both windows", process.pid,
                               lambda ws: len(ws) == 2 and all(w["visible"] for w in ws))
        if not u32.PostMessageW(hwnd2, WM_SYSKEYUP, VK_F11, 0xC0000001):
            raise Failure(f"PostMessageW Alt+F11 up: {ctypes.get_last_error()}")
        if len(server.inputs) != alt_base:
            raise Failure(f"Alt+F11 leaked {len(server.inputs) - alt_base} input records to the "
                          f"guest")
        log.write("lifecycle Alt+F11: mode toggled both ways, no input records")

        # ---- F11 held across an Alt press: the Alt+F11 auto-repeat (lParam bit 30) is ignored
        # whole, so the bare down's release still reaches the guest and the key cannot stick. ----
        repeat = 0x40000001     # WM_KEY*DOWN bit 30: an auto-repeat, not a fresh press
        key_up = 0xC0000001     # WM_KEY*UP bits 30+31: previous state down, released
        base_inputs = len(server.inputs)
        if not u32.PostMessageW(hwnd2, WM_KEYDOWN, VK_F11, 0):
            raise Failure(f"PostMessageW bare F11 down: {ctypes.get_last_error()}")
        inputs = server.wait_inputs(base_inputs + 1, 5)
        if (inputs[base_inputs]["code"], inputs[base_inputs]["down"]) != (0x44, 1):
            raise Failure(f"bare F11 down record is {inputs[base_inputs]}")
        if not u32.PostMessageW(hwnd2, WM_SYSKEYDOWN, VK_F11, repeat):
            raise Failure(f"PostMessageW Alt+F11 repeat: {ctypes.get_last_error()}")
        if not u32.PostMessageW(hwnd2, WM_SYSKEYUP, VK_F11, key_up):
            raise Failure(f"PostMessageW Alt+F11 up: {ctypes.get_last_error()}")
        inputs = server.wait_inputs(base_inputs + 2, 5)
        if (inputs[base_inputs + 1]["code"], inputs[base_inputs + 1]["down"]) != (0x44, 0):
            raise Failure(f"F11 up record after the Alt repeat is {inputs[base_inputs + 1]}")
        plain = enumerate_presenter_windows(process.pid)
        if len(plain) != 2 or not all(w["visible"] for w in plain):
            raise Failure("an Alt+F11 repeat toggled the mode while F11 was held")
        log.write("lifecycle F11 repeat 1: bare down + Alt repeat + release -> one down/up, no toggle")

        # ---- the reverse: a consumed Alt+F11 down, Alt released, then a bare F11 repeat and up.
        # Nothing may reach the guest and the repeat must not toggle a second time. ----
        base_inputs = len(server.inputs)
        if not u32.PostMessageW(hwnd2, WM_SYSKEYDOWN, VK_F11, 0):
            raise Failure(f"PostMessageW Alt+F11 down: {ctypes.get_last_error()}")
        wait_windows("Alt+F11 repeat sequence to hide both windows", process.pid,
                     lambda ws: len(ws) == 2 and not any(w["visible"] for w in ws))
        if not u32.PostMessageW(hwnd2, WM_KEYDOWN, VK_F11, repeat):
            raise Failure(f"PostMessageW bare F11 repeat: {ctypes.get_last_error()}")
        if not u32.PostMessageW(hwnd2, WM_KEYUP, VK_F11, key_up):
            raise Failure(f"PostMessageW bare F11 up: {ctypes.get_last_error()}")
        if not u32.PostMessageW(hwnd2, WM_SYSKEYDOWN, VK_F11, 0):
            raise Failure(f"PostMessageW Alt+F11 down: {ctypes.get_last_error()}")
        wait_windows("Alt+F11 repeat sequence to show both windows", process.pid,
                     lambda ws: len(ws) == 2 and all(w["visible"] for w in ws))
        if not u32.PostMessageW(hwnd2, WM_SYSKEYUP, VK_F11, key_up):
            raise Failure(f"PostMessageW Alt+F11 up: {ctypes.get_last_error()}")
        if len(server.inputs) != base_inputs:
            raise Failure(f"the consumed Alt+F11 sequence leaked "
                          f"{len(server.inputs) - base_inputs} guest key records")
        log.write("lifecycle F11 repeat 2: Alt down + bare repeat + up -> no guest key, one toggle")

        # ---- a removed surface's window is destroyed ----
        write_surface(producer, layout[0], live=False)
        windows = wait_windows("surface 1's window to be destroyed", process.pid,
                               lambda ws: window_for(ws, 1) is None and window_for(ws, 2) is not None)
        log.write("lifecycle remove: surface 1's window is gone")

        # ---- a close request hides the window and stops its ACKs ----
        window2 = window_for(windows, 2)
        if not u32.PostMessageW(window2["hwnd"], WM_CLOSE, 0, 0):
            raise Failure(f"PostMessageW WM_CLOSE: {ctypes.get_last_error()}")
        wait_windows("WM_CLOSE to hide surface 2's window", process.pid,
                     lambda ws: (window_for(ws, 2) or {}).get("visible") is False)
        publishes = publish_lifecycle_frame(producer, layout[1], 4, server, publishes)
        server.wait_no_frame(2, 4, 1.0)
        if not u32.IsWindow(window2["hwnd"]):
            raise Failure("WM_CLOSE destroyed the window; V1 only hides it and stops the stream")
        log.write("lifecycle close: surface 2's window is hidden and stopped ACKing")

        stdout, stderr = process.communicate(timeout=20)
        log.write(f"lifecycle presenter exit: {process.returncode}")
        log.write(f"lifecycle presenter stdout:\n{stdout.rstrip()}")
        log.write(f"lifecycle presenter stderr:\n{stderr.rstrip()}")
        if process.returncode != 0:
            raise Failure(f"lifecycle presenter exited {process.returncode}: {stderr.strip()}")
        if server.input_invalid:
            raise Failure(f"bad input records: {server.input_invalid[:4]}")
        if server.invalid:
            raise Failure(f"bad control records: {server.invalid[:4]}")
        summary = parse_summary(stdout)
        wanted = {"created": "2", "rebuilt": "1", "evicted": "0", "rejected": "0",
                  "closed": "1", "input": "9", "input_errors": "0", "mode": "windows"}
        for key, value in wanted.items():
            if summary.get(key) != value:
                raise Failure(f"summary {key}={summary.get(key)}, wanted {value}: {summary}")
        log.write(f"lifecycle summary: {summary}")
    finally:
        if process is not None and process.poll() is None:
            process.kill()
            process.communicate()
        server.close()
        producer.close()


def run_eviction_phase(lib, presenter, log):
    """C2: at the window cap, evict a hidden window, then reject and count the next surface."""
    specs = (
        {"id": 1, "epoch": 0x41, "width": 64, "height": 48},
        {"id": 2, "epoch": 0x42, "width": 64, "height": 48},
        {"id": 3, "epoch": 0x43, "width": 64, "height": 48},
        {"id": 4, "epoch": 0x44, "width": 64, "height": 48},
    )
    layout, total = lifecycle_layout(specs)
    name = f"beringia-vail2-evict-{uuid.uuid4().hex}"
    producer = create_dynamic_section(lib, name, total)
    # The section's 16-entry table is the production cap; a test-only lower cap reaches the same
    # eviction/rejection branch without needing a 17th table entry.
    server = ControlServer({1: 0x41, 2: 0x42, 3: 0x43, 4: 0x44}, 10)
    process = None
    publishes = 0
    try:
        command = [str(presenter), "--section", name,
                   "--control-tcp", f"127.0.0.1:{server.port}", "--seconds", "10", "--sync0",
                   "--window-cap", "2"]
        log.write(f"eviction presenter: {command!r}")
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   text=True, encoding="utf-8", errors="replace")
        server.accept(timeout=20)
        u32 = user32()

        for surface in layout[:2]:
            write_surface(producer, surface)
        set_surface_count(producer, 2)
        for surface in layout[:2]:
            publishes = publish_lifecycle_frame(producer, surface, 1, server, publishes)
            server.wait_frame(surface["id"], 1, 5)
        windows = wait_windows("two windows at cap 2", process.pid, lambda ws: len(ws) == 2)
        victim = window_for(windows, 2)
        if not u32.ShowWindow(victim["hwnd"], 0):  # SW_HIDE
            raise Failure(f"ShowWindow(SW_HIDE): {ctypes.get_last_error()}")
        wait_windows("surface 2's window to be hidden", process.pid,
                     lambda ws: (window_for(ws, 2) or {}).get("visible") is False)

        # ---- the third surface evicts the hidden window ----
        write_surface(producer, layout[2])
        set_surface_count(producer, 3)
        publishes = publish_lifecycle_frame(producer, layout[2], 1, server, publishes)
        server.wait_frame(3, 1, 5)
        windows = wait_windows("surface 3 to replace the hidden surface 2", process.pid,
                               lambda ws: window_for(ws, 3) is not None and
                               window_for(ws, 2) is None)
        if window_for(windows, 1) is None:
            raise Failure("the eviction also removed surface 1's window")
        if u32.IsWindow(victim["hwnd"]):
            raise Failure("the evicted window was hidden but not destroyed")
        log.write("eviction: surface 2's hidden window was evicted for surface 3")

        # ---- the fourth surface is refused while both windows are visible ----
        write_surface(producer, layout[3])
        set_surface_count(producer, 4)
        publishes = publish_lifecycle_frame(producer, layout[3], 1, server, publishes)
        server.wait_no_frame(4, 1, 1.0)
        windows = enumerate_presenter_windows(process.pid, visible_only=False)
        if window_for(windows, 4) is not None:
            raise Failure("the rejected surface 4 got a window")
        log.write("eviction: surface 4 was rejected at the window cap")

        stdout, stderr = process.communicate(timeout=20)
        log.write(f"eviction presenter exit: {process.returncode}")
        log.write(f"eviction presenter stdout:\n{stdout.rstrip()}")
        log.write(f"eviction presenter stderr:\n{stderr.rstrip()}")
        if process.returncode != 0:
            raise Failure(f"eviction presenter exited {process.returncode}: {stderr.strip()}")
        if server.input_invalid:
            raise Failure(f"bad input records: {server.input_invalid[:4]}")
        summary = parse_summary(stdout)
        # Surface 2 is still live after its window was evicted, so its next frame is retried and
        # rejected at the now-full cap as well: two rejections (surface 2's retry and surface 4).
        wanted = {"created": "3", "rebuilt": "0", "evicted": "1", "rejected": "2",
                  "closed": "0", "mode": "windows"}
        for key, value in wanted.items():
            if summary.get(key) != value:
                raise Failure(f"eviction summary {key}={summary.get(key)}, wanted {value}: "
                              f"{summary}")
        log.write(f"eviction summary: {summary}")
    finally:
        if process is not None and process.poll() is None:
            process.kill()
            process.communicate()
        server.close()
        producer.close()


def run_rejection_case(lib, presenter, log, re_reject):
    """One presenter life at --window-cap 1: A holds the slot, X is rejected, accepted and removed,
    A returns, then Y is rejected. With re_reject, X also returns and its rejection is counted anew."""
    layout, total = rejection_layout()
    holder, removed, fresh = layout[0], layout[1], layout[2]
    name = f"beringia-vail2-reject-{uuid.uuid4().hex}"
    producer = create_dynamic_section(lib, name, total)
    server = ControlServer({surface["id"]: surface["epoch"] for surface in layout}, 10)
    process = None
    publishes = 0
    label = "re-reject" if re_reject else "stale-prune"
    try:
        for surface in layout:
            write_surface(producer, surface, live=False)
        set_surface_count(producer, len(layout))
        command = [str(presenter), "--section", name,
                   "--control-tcp", f"127.0.0.1:{server.port}", "--seconds", "8", "--sync0",
                   "--window-cap", "1"]
        log.write(f"{label} presenter: {command!r}")
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   text=True, encoding="utf-8", errors="replace")
        server.accept(timeout=20)

        # A holds the only window slot.
        write_surface(producer, holder, live=True)
        publishes = publish_lifecycle_frame(producer, holder, 1, server, publishes)
        server.wait_frame(holder["id"], 1, 5)
        wait_windows(f"{label}: the cap holder's window", process.pid,
                     lambda ws: window_for(ws, holder["id"]) is not None)

        # The removed id is rejected at the cap.
        publish_frame(producer, removed["index"], removed, 1, 0, publishes + 1)
        publishes += 1
        write_surface(producer, removed, live=True)
        server.wait_no_frame(removed["id"], 1, 1.0)

        # Free the slot: the removed id takes it.
        write_surface(producer, holder, live=False)
        server.wait_frame(removed["id"], 1, 5)
        wait_windows(f"{label}: the freed slot goes to the rejected id", process.pid,
                     lambda ws: window_for(ws, removed["id"]) is not None and
                     window_for(ws, holder["id"]) is None)

        # Remove it again: its counted entry must be pruned with it.
        write_surface(producer, removed, live=False)
        wait_windows(f"{label}: the accepted window is gone", process.pid, lambda ws: not ws)

        # A returns under a new epoch and holds the slot again.
        change_epoch(producer, holder, holder["epoch"] + 0x10)
        server.set_epoch(holder["id"], holder["epoch"])
        publishes = publish_lifecycle_frame(producer, holder, 2, server, publishes)
        write_surface(producer, holder, live=True)
        server.wait_frame(holder["id"], 2, 5)
        wait_windows(f"{label}: the cap holder's rebuilt window", process.pid,
                     lambda ws: window_for(ws, holder["id"]) is not None)

        # A different id is rejected now; the set must hold it alone, not the removed id.
        publish_frame(producer, fresh["index"], fresh, 1, 0, publishes + 1)
        publishes += 1
        write_surface(producer, fresh, live=True)
        server.wait_no_frame(fresh["id"], 1, 1.0)

        if re_reject:
            # The removed id returns and is rejected again: this is a new rejection.
            change_epoch(producer, removed, removed["epoch"] + 0x10)
            server.set_epoch(removed["id"], removed["epoch"])
            publish_frame(producer, removed["index"], removed, 2, 1, publishes + 1)
            publishes += 1
            write_surface(producer, removed, live=True)
            server.wait_no_frame(removed["id"], 2, 1.0)
        else:
            time.sleep(0.2)

        stdout, stderr = process.communicate(timeout=20)
        log.write(f"{label} presenter exit: {process.returncode}")
        log.write(f"{label} presenter stdout:\n{stdout.rstrip()}")
        log.write(f"{label} presenter stderr:\n{stderr.rstrip()}")
        if process.returncode != 0:
            raise Failure(f"{label} presenter exited {process.returncode}: {stderr.strip()}")
        if server.invalid:
            raise Failure(f"{label}: bad control records: {server.invalid[:4]}")
        if server.duplicates:
            raise Failure(f"{label}: duplicate ACKs: {server.duplicates[:8]}")
        summary = parse_summary(stdout)
        # created: the holder, the removed id once accepted, the holder again.
        # stale-prune: X and Y rejected, only Y stays counted.
        # re-reject: X, Y and the returned X rejected, X and Y stay counted.
        wanted = {"created": "3", "evicted": "0",
                  "rejected": "3" if re_reject else "2",
                  "counted": "2" if re_reject else "1"}
        for key, value in wanted.items():
            if summary.get(key) != value:
                raise Failure(f"{label} summary {key}={summary.get(key)}, wanted {value}: "
                              f"{summary}")
        log.write(f"{label} summary: {summary}")
    finally:
        if process is not None and process.poll() is None:
            process.kill()
            process.communicate()
        server.close()
        producer.close()


def rejection_layout():
    """A cap holder, an id that is rejected then accepted and removed, and a fresh id."""
    specs = (
        {"id": 1, "epoch": 0x51, "width": 64, "height": 48},
        {"id": 3, "epoch": 0x53, "width": 64, "height": 48},
        {"id": 4, "epoch": 0x54, "width": 64, "height": 48},
    )
    return lifecycle_layout(specs)


def run_rejection_count_phase(lib, presenter, log):
    """C2: counted_ keeps only live/blocked ids; a returning id's rejection is counted again."""
    run_rejection_case(lib, presenter, log, re_reject=False)
    run_rejection_case(lib, presenter, log, re_reject=True)
    log.write("rejection bookkeeping: stale ids pruned, a returning rejection counted again")


def expect_failure(completed, description, needle):
    if completed.returncode == 0:
        raise Failure(f"{description}: vail-map2 exited 0")
    message = completed.stderr.strip()
    if not message:
        raise Failure(f"{description}: vail-map2 wrote no diagnostic")
    if needle.lower() not in message.lower():
        raise Failure(f"{description}: diagnostic {message!r} does not mention {needle!r}")


def run_cases(lib, mapper, log):
    # ---- two surfaces with known geometry and latest frames ----
    name = f"beringia-vail2-test-{uuid.uuid4().hex}"
    producer = create_section(lib, name)
    try:
        completed = run_mapper(mapper, name, log)
        if completed.returncode != 0:
            raise Failure(f"valid section: vail-map2 exited {completed.returncode}: "
                          f"{completed.stderr.strip()}")
        surfaces = parse_surfaces(completed.stdout)
        if set(surfaces) != {surface["id"] for surface in SURFACES}:
            raise Failure(f"mapper printed surfaces {sorted(surfaces)}, wanted "
                          f"{sorted(surface['id'] for surface in SURFACES)}")
        for surface in SURFACES:
            check_surface(surfaces[surface["id"]], surface)
        if "vail-map2: OK" not in completed.stdout:
            raise Failure(f"mapper did not report OK: {completed.stdout!r}")
        log.write(f"valid section: {len(surfaces)} surfaces verified")
    finally:
        producer.close()

    # ---- a section that does not exist ----
    missing = f"beringia-vail2-missing-{uuid.uuid4().hex}"
    expect_failure(run_mapper(mapper, missing, log), "missing section", "NtOpenSection")

    # ---- validation rejects a corrupt image instead of printing it ----
    cases = (
        ("bad magic", {"magic": 0}, "magic"),
        ("bad version", {"version": VAIL2_VERSION + 1}, "version"),
        ("impossible total size", {"header_bytes": VAIL2_MAX_BYTES + 0x1000}, "size"),
        ("section larger than its mapping", {"header_bytes": SECTION_BYTES + 0x1000}, "mapped"),
        ("out-of-bounds slot", {"slot_override": (0, 1, SECTION_BYTES)}, "slot"),
    )
    for description, corruption, needle in cases:
        name = f"beringia-vail2-{description.replace(' ', '-')}-{uuid.uuid4().hex}"
        producer = create_section(lib, name, **corruption)
        try:
            expect_failure(run_mapper(mapper, name, log), description, needle)
        finally:
            producer.close()
        log.write(f"{description}: rejected")


def to_wsl_path(path, distro):
    text = str(path)
    for prefix in (f"\\\\wsl.localhost\\{distro}", f"\\\\wsl$\\{distro}"):
        if text.lower().startswith(prefix.lower()):
            posix = text[len(prefix):].replace("\\", "/")
            return posix if posix else "/"
    completed = subprocess.run(["wsl.exe", "-d", distro, "--", "wslpath", "-u",
                                text.replace("\\", "/")],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                               encoding="utf-8", errors="replace")
    if completed.returncode != 0 or not completed.stdout.strip():
        raise Failure(f"cannot translate {text!r} to a WSL path: {completed.stderr.strip()}")
    return completed.stdout.strip()


def ensure_binaries(args, out, log):
    mapper = pathlib.Path(args.mapper) if args.mapper else out / "vail-map2.exe"
    presenter = pathlib.Path(args.presenter) if args.presenter else out / "beringia-presenter.exe"
    if mapper.exists() and presenter.exists():
        log.write(f"mapper: {mapper}")
        log.write(f"presenter: {presenter}")
        return mapper, presenter
    script = pathlib.Path(__file__).resolve()
    repo = args.repo or to_wsl_path(script.parent.parent.parent, args.distro)
    out_wsl = to_wsl_path(out, args.distro).rstrip("/")
    mapper_wsl = to_wsl_path(mapper, args.distro)
    presenter_wsl = to_wsl_path(presenter, args.distro)
    # --exec (not a bare --) so wsl.exe forwards the arguments after the bash -c script.
    command = [
        "wsl.exe", "-d", args.distro, "--exec", "bash", "-lc",
        'cd "$1" && shift && exec tools/winview/build.sh "$@"', "c1-build",
        repo, f"{out_wsl}/winview.exe", f"{out_wsl}/feed-server", f"{out_wsl}/shm-server",
        f"{out_wsl}/winfeed", f"{out_wsl}/vail-relay2", mapper_wsl, presenter_wsl,
    ]
    log.write(f"build: {command!r}")
    completed = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                               encoding="utf-8", errors="replace", timeout=300)
    log.write(f"build exit: {completed.returncode}\n{completed.stdout.rstrip()}")
    if completed.returncode != 0:
        raise Failure(f"the winview tools did not build (build.sh exit {completed.returncode})")
    for path in (mapper, presenter):
        if not path.exists():
            raise Failure(f"build.sh did not produce {path}")
    return mapper, presenter


def run(args):
    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    log = Log(out / "vail2-present.log")
    mapper, presenter = ensure_binaries(args, out, log)
    lib = kernel32()
    run_cases(lib, mapper, log)
    run_presenter_phase(lib, presenter, log)
    run_lifecycle_phase(lib, presenter, log)
    run_eviction_phase(lib, presenter, log)
    run_rejection_count_phase(lib, presenter, log)
    log.write("PASS")
    print("vail2_present_test: PASS")
    return 0


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True, help="directory for the build and the test log")
    parser.add_argument("--mapper", help="prebuilt vail-map2.exe (default: OUT/vail-map2.exe)")
    parser.add_argument("--presenter",
                        help="prebuilt beringia-presenter.exe "
                             "(default: OUT/beringia-presenter.exe)")
    parser.add_argument("--distro", default="Ubuntu-24.04",
                        help="WSL distribution that carries the MinGW cross compiler")
    parser.add_argument("--repo", help="WSL path of the repository root (default: from this file)")
    args = parser.parse_args()
    if sys.platform != "win32":
        print("vail2_present_test: FAIL: run this test on Windows (it is the fake producer)")
        return 1
    try:
        return run(args)
    except Failure as error:
        print(f"vail2_present_test: FAIL: {error}")
        return 1
    except Exception as error:
        traceback.print_exc()
        print(f"vail2_present_test: FAIL: {error}")
        return 1


if __name__ == "__main__":
    sys.exit(main())
