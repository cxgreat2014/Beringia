#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""disk.py: `beringia disk`, the user's system disk: a VHDX on Windows (sparse or fixed, beringia.exe makes it with
virtdisk.dll) that beringia.exe attaches to WSL with `wsl --mount --vhd PATH --bare`. WSL shows it as one more
/dev/sdX "Virtual Disk", as its own disks are, so it is known by what it holds, never by its name: the golden image is
a bare APFS container (macOS boots it as rd=disk0, no partition table), and the disk is found by that container's UUID
(the config key disk.uuid, exported as BERINGIA_SYSTEM_UUID).

    disk.py find UUID                    the attached disk's device (exit 1: not attached)
    disk.py status [--json]              the configured disk: its UUID, device, whether attached
    disk.py init DEVICE --size BYTES     (root) write the golden image onto the disk beringia.exe has just attached and
                                         made (BYTES: its size, which names it), and record its UUID in the config
    disk.py reclaim DEVICE [--dry-run]   (root, macOS off) give the disk below the blocks its APFS container records
                                         as free: macOS does not unmap what it deletes on this disk, so beringia.exe
                                         runs this before it compacts the VHDX. The work is the Rust command's
                                         (`beringia disk reclaim`, crates/cli; cargo xtask build -p beringia --release)

The boot of a user's disk: scripts/run/desktop.sh with BERINGIA_SYSTEM_UUID set boots the device as it is
(BERINGIA_DISK_MODE=device in scripts/run/disk-copy.sh), and its writes stay; tests and experiments boot snapshots of
the golden image and never touch it.
"""
import argparse
import json
import os
import subprocess
import sys

LSBLK = ["lsblk", "-J", "-b", "-d", "-o", "NAME,TYPE,SIZE,MODEL,FSTYPE,UUID"]


class DiskError(Exception):
    pass


def parse_lsblk(text):
    disks = []
    for d in json.loads(text).get("blockdevices", []):
        disks.append({"name": d.get("name") or "", "type": d.get("type") or "", "size": int(d.get("size") or 0),
                      "model": (d.get("model") or "").strip(), "fstype": d.get("fstype") or "",
                      "uuid": (d.get("uuid") or "").lower()})
    return disks


def lsblk():
    return parse_lsblk(subprocess.run(LSBLK, capture_output=True, text=True, check=True).stdout)


def find(uuid, disks):
    """The device of the one whole disk holding the APFS container with this UUID; None if none. Loop devices (the
    golden image) and device-mapper snapshots (runs) hold the same container and are not disks."""
    want = uuid.strip().lower()
    hits = [d for d in disks if d["type"] == "disk" and d["fstype"] == "apfs" and want and d["uuid"] == want]
    if len(hits) > 1:
        raise DiskError("%d attached disks hold the container %s (%s): detach the copies"
                        % (len(hits), uuid, ", ".join("/dev/" + d["name"] for d in hits)))
    return "/dev/" + hits[0]["name"] if hits else None


def init_refusal(device, size, disks, mounts, swaps, golden_size):
    """Why the golden image must not be written onto `device`, or None. Only the disk just attached: a whole disk of
    exactly `size` bytes (beringia.exe made the VHDX that size), at least as big as the image, nothing of it mounted
    or swapped on (WSL's own disks are mounted or swap)."""
    name = device.rsplit("/", 1)[-1]
    d = next((x for x in disks if x["name"] == name), None)
    if d is None or d["type"] != "disk":
        return "%s is not an attached disk" % device
    for line in mounts.splitlines():
        src = line.split(" ", 1)[0]
        if src == device or (src.startswith(device) and src[len(device):].lstrip("p").isdigit()):
            return "%s is mounted (%s)" % (device, line.split(" ")[1] if " " in line else src)
    for line in swaps.splitlines():
        src = line.split(" ", 1)[0]
        if src == device or (src.startswith(device) and src[len(device):].lstrip("p").isdigit()):
            return "%s is swap" % device
    if d["size"] != size:
        return "%s has size %d, not the %d bytes of the disk asked for" % (device, d["size"], size)
    if size < golden_size:
        return "%s (%d bytes) is smaller than the golden image (%d bytes)" % (device, size, golden_size)
    return None


def _env(name):
    v = os.environ.get(name)
    if v is not None:
        return v
    env_sh = os.path.join(os.path.dirname(os.path.realpath(__file__)), "..", "..", "scripts", "lib", "env.sh")
    r = subprocess.run(["bash", "-c", '. "$1" > /dev/null 2>&1; printf %s "${!2-}"', "_", env_sh, name],
                       capture_output=True, text=True)
    return r.stdout


def _read(path):
    try:
        with open(path) as f:
            return f.read()
    except OSError:
        return ""


def cmd_find(a):
    try:
        dev = find(a.uuid, lsblk())
    except DiskError as e:
        print(e, file=sys.stderr)
        return 2
    if dev is None:
        return 1
    print(dev)
    return 0


def cmd_status(a):
    pt = _env("BERINGIA_SYSTEM_UUID")
    out = {"uuid": pt, "device": None, "attached": False, "error": None}
    if pt:
        try:
            out["device"] = find(pt, lsblk())
            out["attached"] = out["device"] is not None
        except DiskError as e:
            out["error"] = str(e)
    if a.json:
        print(json.dumps(out))
    else:
        print("no system disk configured (disk.uuid)" if not pt else
              "%s: %s" % (pt, out["device"] or out["error"] or "not attached"))
    return 0


def cmd_init(a):
    if os.geteuid() != 0:
        print("disk init writes a disk: run as root", file=sys.stderr)
        return 2
    golden = _env("BERINGIA_GOLDEN")
    if not golden or not os.path.isfile(golden) or not os.path.isfile(golden + ".provenance"):
        print("no warm golden image at %r (tools/disk/warm-golden.sh)" % golden, file=sys.stderr)
        return 2
    why = init_refusal(a.device, a.size, lsblk(), _read("/proc/mounts"), _read("/proc/swaps"),
                       os.path.getsize(golden))
    if why:
        print("refused: " + why, file=sys.stderr)
        return 2
    # sparse: the zero blocks of the image are not written, so a sparse VHDX stays small
    r = subprocess.run(["dd", "if=" + golden, "of=" + a.device, "bs=16M", "conv=sparse,fsync", "oflag=direct",
                        "status=none"])
    if r.returncode != 0:
        print("writing the golden image onto %s failed" % a.device, file=sys.stderr)
        return 1
    subprocess.run(["blockdev", "--rereadpt", a.device], capture_output=True)
    probe = subprocess.run(["blkid", "-p", "-o", "export", a.device], capture_output=True, text=True).stdout
    found = dict(line.split("=", 1) for line in probe.splitlines() if "=" in line)
    pt = found.get("UUID", "").lower() if found.get("TYPE") == "apfs" else ""
    if not pt:
        print("%s holds no APFS container after the copy" % a.device, file=sys.stderr)
        return 1
    here = os.path.dirname(os.path.realpath(__file__))
    sys.path.insert(0, here)
    import config as bconfig
    bconfig.set_value("disk.uuid", pt, getattr(a, "config_path", None))
    print(json.dumps({"device": a.device, "uuid": pt, "golden": golden}))
    return 0


def rust_cli(build):
    """The Rust `beringia` that `cargo xtask build -p beringia --release` writes into the build root BUILD."""
    return os.path.join(build, "target", "release", "beringia") if build else None


def reclaim_argv(exe, device, dry_run):
    return [exe, "disk", "reclaim"] + (["--dry-run"] if dry_run else []) + [device]


def cmd_reclaim(a):
    if os.geteuid() != 0 and not a.dry_run:
        print("disk reclaim discards blocks of a disk: run as root", file=sys.stderr)
        return 2
    exe = rust_cli(_env("BERINGIA_BUILD"))
    if not exe or not os.access(exe, os.X_OK):
        print("no %s: as the tree's owner, cargo xtask build -p beringia --release" % exe, file=sys.stderr)
        return 2
    return subprocess.run(reclaim_argv(exe, a.device, a.dry_run)).returncode


def main(argv=None, config_path=None):
    ap = argparse.ArgumentParser(prog="beringia disk")
    sub = ap.add_subparsers(dest="op", required=True)
    f = sub.add_parser("find")
    f.add_argument("uuid")
    s = sub.add_parser("status")
    s.add_argument("--json", action="store_true")
    i = sub.add_parser("init")
    i.add_argument("device")
    i.add_argument("--size", type=int, required=True)
    r = sub.add_parser("reclaim")
    r.add_argument("device")
    r.add_argument("--dry-run", action="store_true")
    a = ap.parse_args(argv)
    a.config_path = config_path
    return {"find": cmd_find, "status": cmd_status, "init": cmd_init, "reclaim": cmd_reclaim}[a.op](a)


if __name__ == "__main__":
    sys.exit(main())
