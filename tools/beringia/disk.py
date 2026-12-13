#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""disk.py: `beringia disk`, the user's system disk: a VHDX on Windows (sparse or fixed, beringia.exe makes it with
virtdisk.dll) that beringia.exe attaches to WSL with `wsl --mount --vhd PATH --bare`. WSL shows it as one more
/dev/sdX "Virtual Disk", as its own disks are, so it is known by its GPT's GUID (the config key disk.ptuuid, exported
as BERINGIA_SYSTEM_PTUUID), never by its name.

    disk.py find PTUUID                  the attached disk's device (exit 1: not attached)
    disk.py status [--json]              the configured disk: its GUID, device, whether attached
    disk.py init DEVICE --size BYTES     (root) write the golden image onto the disk beringia.exe has just attached and
                                         made (BYTES: its size, which names it), and record its GUID in the config

The boot of a user's disk: scripts/run/desktop.sh with BERINGIA_SYSTEM_PTUUID set boots the device as it is
(BERINGIA_DISK_MODE=device in scripts/run/disk-copy.sh), and its writes stay; tests and experiments boot snapshots of
the golden image and never touch it.
"""
import argparse
import json
import os
import subprocess
import sys

LSBLK = ["lsblk", "-J", "-b", "-d", "-o", "NAME,TYPE,SIZE,MODEL,PTUUID"]


class DiskError(Exception):
    pass


def parse_lsblk(text):
    disks = []
    for d in json.loads(text).get("blockdevices", []):
        disks.append({"name": d.get("name") or "", "type": d.get("type") or "", "size": int(d.get("size") or 0),
                      "model": (d.get("model") or "").strip(), "ptuuid": (d.get("ptuuid") or "").lower()})
    return disks


def lsblk():
    return parse_lsblk(subprocess.run(LSBLK, capture_output=True, text=True, check=True).stdout)


def find(ptuuid, disks):
    """The device of the one whole disk with this partition table GUID; None if none. Loop devices (the golden image)
    and device-mapper snapshots (runs) carry the same GUID and are not disks."""
    want = ptuuid.strip().lower()
    hits = [d for d in disks if d["type"] == "disk" and want and d["ptuuid"] == want]
    if len(hits) > 1:
        raise DiskError("%d attached disks have the partition table %s (%s): detach the copies"
                        % (len(hits), ptuuid, ", ".join("/dev/" + d["name"] for d in hits)))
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
        dev = find(a.ptuuid, lsblk())
    except DiskError as e:
        print(e, file=sys.stderr)
        return 2
    if dev is None:
        return 1
    print(dev)
    return 0


def cmd_status(a):
    pt = _env("BERINGIA_SYSTEM_PTUUID")
    out = {"ptuuid": pt, "device": None, "attached": False, "error": None}
    if pt:
        try:
            out["device"] = find(pt, lsblk())
            out["attached"] = out["device"] is not None
        except DiskError as e:
            out["error"] = str(e)
    if a.json:
        print(json.dumps(out))
    else:
        print("no system disk configured (disk.ptuuid)" if not pt else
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
    pt = subprocess.run(["blkid", "-p", "-o", "value", "-s", "PTUUID", a.device], capture_output=True,
                        text=True).stdout.strip().lower()
    if not pt:
        print("%s has no partition table after the copy" % a.device, file=sys.stderr)
        return 1
    here = os.path.dirname(os.path.realpath(__file__))
    sys.path.insert(0, here)
    import config as bconfig
    bconfig.set_value("disk.ptuuid", pt, getattr(a, "config_path", None))
    print(json.dumps({"device": a.device, "ptuuid": pt, "golden": golden}))
    return 0


def main(argv=None, config_path=None):
    ap = argparse.ArgumentParser(prog="beringia disk")
    sub = ap.add_subparsers(dest="op", required=True)
    f = sub.add_parser("find")
    f.add_argument("ptuuid")
    s = sub.add_parser("status")
    s.add_argument("--json", action="store_true")
    i = sub.add_parser("init")
    i.add_argument("device")
    i.add_argument("--size", type=int, required=True)
    a = ap.parse_args(argv)
    a.config_path = config_path
    return {"find": cmd_find, "status": cmd_status, "init": cmd_init}[a.op](a)


if __name__ == "__main__":
    sys.exit(main())
