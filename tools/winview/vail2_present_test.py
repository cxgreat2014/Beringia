#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""vail-map2: map a VAIL v2 section on Windows and verify its printed layout.

The test process is the fake producer. Python ctypes creates a pagefile-backed section in this
session's BaseNamedObjects, writes the frozen vail_pool_v2.h header and two surfaces with known
geometry and latest frames, and keeps the section mapped while vail-map2.exe opens it read-only. The
mapper must print each surface's id/window_id/epoch/geometry/format/latest_frame/latest_slot and exit
0. A missing section, a bad magic/version, a total size outside the frozen 256 MiB ceiling or larger
than the mapping, and an out-of-bounds slot offset must each exit nonzero with a message on stderr.

vail-map2.exe is built from source by tools/winview/build.sh through WSL (the MinGW cross compiler
lives there); --mapper skips the build. Run the test from Windows, e.g.:

  python -I '\\\\wsl.localhost\\Ubuntu-24.04\\home\\solar\\wt\\gpu-main\\tools\\winview\\vail2_present_test.py' \
    --out '\\\\wsl.localhost\\Ubuntu-24.04\\home\\solar\\beringia-work\\b3-vail2'
"""
import argparse
import ctypes
import pathlib
import struct
import subprocess
import sys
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
# struct vail2_surface: id, window_id, epoch, w, h, stride, format, latest_frame, latest_slot, flags,
#                       slot_off[2], slot_size, publish_seq, reserved[6]
VAIL2_SURF_FMT = "<2IQ4IQ2I2QQQ6Q"
assert struct.calcsize(VAIL2_GLOBAL_FMT) == VAIL2_GLOBAL_BYTES
assert struct.calcsize(VAIL2_SURF_FMT) == VAIL2_SURFACE_BYTES

PAGE_READWRITE = 0x04
FILE_MAP_READ = 0x0004
FILE_MAP_WRITE = 0x0002

# Surface A is 64x32 BGRA, surface B is 48x24 BGRA; each owns two contiguous 8 KiB slots.
SECTION_BYTES = 0x9000
SURFACES = (
    {
        "id": 101, "window_id": 7001, "epoch": 11, "width": 64, "height": 32, "stride": 256,
        "format": VAIL2_FMT_BGRA, "latest_frame": 41, "latest_slot": 1, "slot_size": 8192,
        "publish_seq": 8, "slot_off": (0x1000, 0x3000),
    },
    {
        "id": 202, "window_id": 7002, "epoch": 22, "width": 48, "height": 24, "stride": 192,
        "format": VAIL2_FMT_BGRA, "latest_frame": 42, "latest_slot": 0, "slot_size": 8192,
        "publish_seq": 4, "slot_off": (0x5000, 0x7000),
    },
)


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
                VAIL2_SURF_FMT, surface["id"], surface["window_id"], surface["epoch"],
                surface["width"], surface["height"], surface["stride"], surface["format"],
                surface["latest_frame"], surface["latest_slot"], VAIL2_SURFACE_LIVE,
                offsets[0], offsets[1], surface["slot_size"], surface["publish_seq"],
                0, 0, 0, 0, 0, 0))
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
    for key, wanted in zip(("slot_off0", "slot_off1"), surface["slot_off"]):
        got = int(fields[key], 0)
        if got != wanted:
            raise Failure(f"surface {surface['id']} {key}={got:#x}, wanted {wanted:#x}")
        if got < VAIL2_DATA_OFF or got % 4096 or got + surface["slot_size"] > SECTION_BYTES:
            raise Failure(f"surface {surface['id']} {key}={got:#x} is outside the section")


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


def ensure_mapper(args, out, log):
    mapper = pathlib.Path(args.mapper) if args.mapper else out / "vail-map2.exe"
    if mapper.exists():
        log.write(f"mapper: {mapper}")
        return mapper
    script = pathlib.Path(__file__).resolve()
    repo = args.repo or to_wsl_path(script.parent.parent.parent, args.distro)
    out_wsl = to_wsl_path(out, args.distro).rstrip("/")
    mapper_wsl = to_wsl_path(mapper, args.distro)
    # --exec (not a bare --) so wsl.exe forwards the arguments after the bash -c script.
    command = [
        "wsl.exe", "-d", args.distro, "--exec", "bash", "-lc",
        'cd "$1" && shift && exec tools/winview/build.sh "$@"', "b3-build",
        repo, f"{out_wsl}/winview.exe", f"{out_wsl}/feed-server", f"{out_wsl}/shm-server",
        f"{out_wsl}/winfeed", f"{out_wsl}/vail-relay2", mapper_wsl,
    ]
    log.write(f"build: {command!r}")
    completed = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                               encoding="utf-8", errors="replace", timeout=300)
    log.write(f"build exit: {completed.returncode}\n{completed.stdout.rstrip()}")
    if completed.returncode != 0:
        raise Failure(f"vail-map2 did not build (build.sh exit {completed.returncode})")
    if not mapper.exists():
        raise Failure(f"build.sh did not produce {mapper}")
    return mapper


def run(args):
    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    log = Log(out / "vail2-present.log")
    mapper = ensure_mapper(args, out, log)
    run_cases(kernel32(), mapper, log)
    log.write("PASS")
    print("vail2_present_test: PASS")
    return 0


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True, help="directory for the build and the test log")
    parser.add_argument("--mapper", help="prebuilt vail-map2.exe (default: OUT/vail-map2.exe)")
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
