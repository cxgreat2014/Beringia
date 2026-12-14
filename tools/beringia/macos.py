#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""A macOS update installed over the user's own system: `beringia macos install --zip ZIP --build BUILD [--json]`
(the control panel's 安装, after it took the snapshot the user keeps and attached the disk).

    1. unpack   the members of Apple's full update package the image builder reads (the payload, the image patches,
                the root hashes, trust caches and manifests, the Cryptex1 ticket) into BERINGIA_WORK/assets/BUILD/ota;
                a member already there whole is kept, so a stopped unpack goes on where it stopped
    2. cryptexes  the OS and App cryptex images, restored by macOS's own RawImagePatch in one bootstrap boot
                (tools/disk/restore-cryptexes.sh), unless assets/BUILD/cryptex1 has them
    3. system   the user's disk (config disk.uuid, attached) gets the update: its System volume and Preboot's cryptexes
                written anew, its Data volume kept (tools/disk/build-native.sh --update)

Each step prints, with --json, {"step", "state": running|done|skipped|failed, "progress": 0..1, "message"} lines, as
`beringia setup` does. Steps 2 and 3 are root's: a user's call goes through sudo (runner.root_argv).
"""
import argparse
import fnmatch
import json
import os
import pathlib
import subprocess
import sys
import zipfile

_HERE = os.path.dirname(os.path.realpath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

REPO_ROOT = pathlib.Path(_HERE).resolve().parents[1]

# what tools/disk/build-native.sh and restore-cryptexes.sh read of the package (K4's list, by pattern: the product
# numbers of the root hashes change with each update)
WANTED = (
    "AssetData/payloadv2/payload.[0-9]*",
    "AssetData/payloadv2/links.txt",
    "AssetData/payloadv2/fixup.manifest",
    "AssetData/payloadv2/firmlinks_payload",
    "AssetData/payloadv2/payload_chunks.txt",
    "AssetData/payloadv2/image_patches/cryptex-*",
    "AssetData/boot/Firmware/*.root_hash",
    "AssetData/boot/Firmware/*.trustcache",
    "AssetData/boot/Firmware/*.mtree",
    "AssetData/boot/Firmware/Manifests/Boot/restore/cryptex1/apticket.x86legacyap.im4m",
)


class InstallError(Exception):
    pass


def wanted(name: str) -> bool:
    """Whether a member of the package is one the image builder reads (and a safe path)."""
    if name.startswith("/") or ".." in name.split("/") or name.endswith("/"):
        return False
    return any(fnmatch.fnmatchcase(name, p) for p in WANTED)


def assets_dir(build: str) -> pathlib.Path:
    import disk as bdisk
    work = bdisk._env("BERINGIA_WORK")    # as the scripts have it (local.env, the caller's home through sudo)
    if not work:
        raise InstallError("BERINGIA_WORK is not known (scripts/lib/env.sh)")
    return pathlib.Path(work) / "assets" / build


def unpack(zip_path, ota: pathlib.Path, emit) -> int:
    """The wanted members of the package into ota (paths kept); returns the bytes written. A member already there with
    its size is kept; one written in part is written again."""
    with zipfile.ZipFile(zip_path) as z:
        members = [i for i in z.infolist() if wanted(i.filename)]
        if not any(fnmatch.fnmatchcase(i.filename, "AssetData/payloadv2/payload.[0-9]*") for i in members):
            raise InstallError(f"{zip_path}: no AssetData/payloadv2/payload.NNN: not a full update package")
        total = sum(i.file_size for i in members) or 1
        done = written = 0
        last = -1
        for i in members:
            dst = ota / i.filename
            if dst.is_file() and dst.stat().st_size == i.file_size:
                done += i.file_size
                continue
            dst.parent.mkdir(parents=True, exist_ok=True)
            part = dst.with_name(dst.name + ".part")
            with z.open(i) as src, open(part, "wb") as out:
                while True:
                    chunk = src.read(1 << 20)
                    if not chunk:
                        break
                    out.write(chunk)
                    done += len(chunk)
                    written += len(chunk)
                    pct = done * 100 // total
                    if pct != last:
                        last = pct
                        emit("unpack", "running", done / total, i.filename)
            os.replace(part, dst)
    return written


def steps(build: str, device: str, assets: pathlib.Path) -> list:
    """The root commands of steps 2 and 3, as (step, argv); step 2 only when the cryptexes are not restored yet."""
    ota = assets / "ota" / "AssetData"
    out = []
    if not (assets / "cryptex1" / "os.dmg").is_file():
        out.append(("cryptexes", [str(REPO_ROOT / "tools" / "disk" / "restore-cryptexes.sh"), str(assets)]))
    out.append(("system", [str(REPO_ROOT / "tools" / "disk" / "build-native.sh"), "--update", str(ota / "payloadv2"),
                           str(assets / "cryptex1"), device]))
    return out


def find_device(config_path=None) -> str:
    import config as bconfig
    import disk as bdisk
    uuid = bconfig.load_config(config_path)["disk"]["uuid"]
    if not uuid:
        raise InstallError("no system disk in the configuration (disk.uuid)")
    try:
        dev = bdisk.find(uuid, bdisk.lsblk())
    except bdisk.DiskError as e:
        raise InstallError(str(e))
    if not dev:
        raise InstallError(f"the system disk (APFS container {uuid}) is not attached")
    return dev


def run_step(step: str, argv: list, emit) -> None:
    emit(step, "running", 0.0, " ".join(argv))
    p = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1)
    last = ""
    assert p.stdout is not None
    for line in p.stdout:
        line = line.rstrip()
        if line:
            last = line
            emit(step, "running", 0.5, line)
    if p.wait() != 0:
        raise InstallError(last or f"{argv[0]} exited with {p.returncode}")


def cmd_install(a) -> int:
    def emit(step, state, progress, message):
        if a.json:
            print(json.dumps({"step": step, "state": state, "progress": round(progress, 3), "message": message},
                             ensure_ascii=False), flush=True)
        else:
            print(f"[{state.upper():7s}] {step} ({int(progress * 100):3d}%): {message}", flush=True)
    step = "unpack"
    try:
        if os.geteuid() != 0:
            raise InstallError("run as root (beringia goes through sudo)")
        assets = assets_dir(a.build)
        ota = assets / "ota"
        if (ota / "AssetData/payloadv2/payload.000").is_file() and not a.zip:
            emit(step, "skipped", 1.0, f"{ota} is there")
        else:
            if not a.zip:
                raise InstallError(f"no {ota} and no --zip")
            n = unpack(a.zip, ota, emit)
            emit(step, "done", 1.0, f"{n} bytes into {ota}")
        device = find_device(getattr(a, "config_path", None))
        for step, argv in steps(a.build, device, assets):
            run_step(step, argv, emit)
            emit(step, "done", 1.0, f"{step} complete")
    except (InstallError, OSError, zipfile.BadZipFile) as e:
        emit(step, "failed", 0.0, str(e))
        return 1
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="beringia macos")
    sub = ap.add_subparsers(dest="op", required=True)
    i = sub.add_parser("install", help="install a macOS update over the user's system (macOS off, the disk attached)")
    i.add_argument("--build", required=True, help="the update's build, e.g. 25F80")
    i.add_argument("--zip", default=None, help="Apple's full update package (not needed once unpacked)")
    i.add_argument("--json", action="store_true")
    a = ap.parse_args(argv)
    return {"install": cmd_install}[a.op](a)


if __name__ == "__main__":
    sys.exit(main())
