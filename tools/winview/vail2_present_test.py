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
VAIL2_VERSION = 2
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

# Byte offsets inside one 128-byte struct vail2_surface that the publisher updates per frame.
SURF_LATEST_FRAME_OFF = 40
SURF_LATEST_SLOT_OFF = 48
SURF_PUBLISH_SEQ_OFF = 80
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


def enumerate_presenter_windows(pid):
    """Return the visible top-level windows of presenter PID with its window class."""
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
        if owner.value != pid or not user32.IsWindowVisible(hwnd):
            return True
        class_name = ctypes.create_unicode_buffer(128)
        user32.GetClassNameW(hwnd, class_name, 128)
        if class_name.value != PRESENTER_CLASS:
            return True
        title = ctypes.create_unicode_buffer(256)
        user32.GetWindowTextW(hwnd, title, 256)
        client, window = RECT(), RECT()
        user32.GetClientRect(hwnd, ctypes.byref(client))
        user32.GetWindowRect(hwnd, ctypes.byref(window))
        windows.append({
            "hwnd": int(hwnd),
            "title": title.value,
            "client": (client.right - client.left, client.bottom - client.top),
            "window": (window.right - window.left, window.bottom - window.top),
            "style": user32.GetWindowLongW(hwnd, -16) & 0xFFFFFFFF,   # GWL_STYLE
            "exstyle": user32.GetWindowLongW(hwnd, -20) & 0xFFFFFFFF, # GWL_EXSTYLE
        })
        return True

    if not user32.EnumWindows(callback, 0):
        raise Failure(f"EnumWindows: {ctypes.get_last_error()}")
    return windows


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
