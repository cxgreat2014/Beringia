#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Host & material pre-flight check (`beringia doctor [--json]`).

Returns a JSON array of items:
    {"id": str, "state": "ok"|"warn"|"fail", "detail": str, "fix": str}

Exits with 1 when any item is in state "fail", else 0.
Never prints the contents of paths.osk_file.
"""
from dataclasses import dataclass
import json
import os
import pathlib
import plistlib
import platform
import re
import shutil
import struct
import subprocess
import sys
from typing import Callable, Optional, Tuple

_HERE = os.path.dirname(os.path.realpath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

import config as bconfig  # noqa: E402
import kcrc  # noqa: E402

REPO_ROOT = pathlib.Path(_HERE).resolve().parents[1]
REQUIRED_MACOS_BUILD = bconfig.macos_build()
MIN_FREE_GIB = 50
CRLF = bytes([13, 10])


@dataclass
class DoctorProbes:
    proc_version: Optional[str] = None
    uname_release: Optional[str] = None
    proc_cmdline: Optional[str] = None
    proc_iomem: Optional[str] = None
    proc_mounts: Optional[str] = None
    module_path: Optional[str] = None
    module_vermagic: Optional[str] = None
    module_versions: Optional[dict] = None      # symbol -> CRC the module asks for (with module_vermagic)
    kernel_crcs_fn: Optional[Callable[[], Tuple[Optional[dict], str]]] = None   # (running kernel's CRCs, where from)
    env: Optional[dict] = None                  # the settings as scripts/lib/env.sh resolves them
    dxg_path: str = "/dev/dxg"
    wayland_socket: str = "/mnt/wslg/runtime-dir/wayland-0"
    free_bytes: Optional[int] = None
    warm_check_fn: Optional[Callable[[pathlib.Path], Tuple[bool, str]]] = None


def _read_text(path: str) -> str:
    try:
        return pathlib.Path(path).read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ""


def _item(check_id: str, state: str, detail: str, fix: str = "") -> dict:
    return {"id": check_id, "state": state, "detail": detail, "fix": fix}


def _check_wsl2(probes: DoctorProbes) -> dict:
    ver = probes.proc_version if probes.proc_version is not None else _read_text("/proc/version")
    low = ver.lower()
    if "microsoft" in low and "wsl2" in low:
        rel = probes.uname_release or platform.release()
        return _item("wsl2", "ok", f"WSL2 kernel {rel}")
    return _item("wsl2", "fail", f"Not running on WSL2 ({ver.strip()[:80] or 'unreadable /proc/version'})", "host.setup_wsl2")


# The settings a run would use, from the place the run takes them from: scripts/lib/env.sh (the caller's environment,
# local.env, then the configuration file). A check that looked anywhere else would judge paths no run reads.
ENV_VARS = ("BERINGIA_WORK", "BERINGIA_ASSETS", "BERINGIA_KDK", "BERINGIA_KDK_EXTENSIONS", "BERINGIA_OSK_FILE",
            "BERINGIA_GOLDEN", "BERINGIA_APFS_KO", "LINUX_KDIR", "BERINGIA_CARVE")


def effective_env(config_path=None) -> Optional[dict]:
    script = '. "$1/scripts/lib/env.sh" > /dev/null 2>&1 || exit 3; shift; for v; do printf "%s=%s\\0" "$v" "${!v-}"; done'
    env = dict(os.environ)
    if config_path:
        env["BERINGIA_CONFIG"] = str(config_path)
    try:
        r = subprocess.run(["bash", "-c", script, "bash", str(REPO_ROOT), *ENV_VARS], capture_output=True, env=env, timeout=30)
    except (OSError, subprocess.SubprocessError):
        return None
    if r.returncode != 0:
        return None
    out = {}
    for field in r.stdout.split(bytes(1)):
        k, sep, v = field.decode("utf-8", "replace").partition("=")
        if sep:
            out[k] = v
    return out if set(ENV_VARS) <= set(out) else None


def _fallback_env(cfg: dict) -> dict:
    """Without scripts/lib/env.sh: the configuration file, the environment, env.sh's defaults."""
    paths = cfg.get("paths", {})
    work = os.environ.get("BERINGIA_WORK") or str(pathlib.Path.home() / "beringia-work")
    assets = paths.get("assets") or os.environ.get("BERINGIA_ASSETS") or f"{work}/assets/{REQUIRED_MACOS_BUILD}"
    kdk = paths.get("kdk") or os.environ.get("BERINGIA_KDK") or f"{work}/kdk/{REQUIRED_MACOS_BUILD}"
    return {
        "BERINGIA_WORK": work,
        "BERINGIA_ASSETS": assets,
        "BERINGIA_KDK": kdk,
        "BERINGIA_KDK_EXTENSIONS": os.environ.get("BERINGIA_KDK_EXTENSIONS") or f"{kdk}/System/Library/Extensions",
        "BERINGIA_OSK_FILE": paths.get("osk_file") or os.environ.get("BERINGIA_OSK_FILE", ""),
        "BERINGIA_GOLDEN": os.environ.get("BERINGIA_GOLDEN", f"{assets}/system.warm.img"),
        "BERINGIA_APFS_KO": os.environ.get("BERINGIA_APFS_KO", ""),
        "LINUX_KDIR": os.environ.get("LINUX_KDIR", ""),
        "BERINGIA_CARVE": os.environ.get("BERINGIA_CARVE", ""),
    }


def _find_modules(probes: DoctorProbes, env: dict) -> list:
    """The modules a run loads, the host module first: the tree's own builds, else an installed runtime's; and
    linux-apfs-rw's, when the settings name one (scripts/run/experiment.sh loads it)."""
    if probes.module_path is not None:
        p = pathlib.Path(probes.module_path)
        return [p] if p.is_file() else []
    out = []
    for name, sub in (("beringia_host.ko", "native/linux/host"), ("beringia_xnu.ko", "native/linux/loader")):
        for cand in (REPO_ROOT / sub / name, pathlib.Path("/opt/beringia/modules") / name):
            if cand.is_file():
                out.append(cand)
                break
        else:
            if name == "beringia_host.ko":
                return []
    apfs = env.get("BERINGIA_APFS_KO") or ""
    if apfs and pathlib.Path(apfs).is_file():
        out.append(pathlib.Path(apfs))
    return out


def _module_facts(mod: pathlib.Path, probes: DoctorProbes):
    """(vermagic, {symbol: CRC}) of a module; ("", {}) when it cannot be read as one."""
    if probes.module_vermagic is not None:
        return probes.module_vermagic, dict(probes.module_versions or {})
    try:
        return kcrc.module_info(mod.read_bytes())
    except (OSError, ValueError, struct.error):
        return "", {}


def _running_kernel_crcs(probes: DoctorProbes):
    if probes.kernel_crcs_fn is not None:
        return probes.kernel_crcs_fn()
    ver = probes.proc_version if probes.proc_version is not None else _read_text("/proc/version")
    mounts = probes.proc_mounts if probes.proc_mounts is not None else _read_text("/proc/mounts")
    return kcrc.running_kernel_crcs(ver, mounts)


def _check_kernel_modules(probes: DoctorProbes, env: dict) -> dict:
    """Would the modules load? The release in vermagic must be the running kernel's, and every kernel symbol a module
    imports must have the CRC the module was built with: a module built against another configuration of the same
    release passes the first test and fails to load (docs/research/2026-12-09-launcher-phase0.md, I1)."""
    rel = probes.uname_release or platform.release()
    mods = _find_modules(probes, env)
    if not mods:
        return _item("kernel_modules", "fail", "beringia_host.ko not found", "runtime.update_modules")
    facts = []
    for mod in mods:
        vermagic, versions = _module_facts(mod, probes)
        if not vermagic:
            return _item("kernel_modules", "fail", f"could not read vermagic from {mod}", "runtime.update_modules")
        mod_rel = vermagic.split()[0]
        if mod_rel != rel:
            return _item("kernel_modules", "fail",
                         f"kernel mismatch: running {rel}, {mod.name} built for {mod_rel}", "runtime.update_modules")
        facts.append((mod, versions))
    names = ", ".join(m.name for m, _ in facts)
    crcs, where = _running_kernel_crcs(probes)
    if crcs is None:
        return _item("kernel_modules", "warn",
                     f"{names}: built for {rel}; symbol versions not compared ({where}): a module built against "
                     "another configuration of this release would not load")
    checked = 0
    for mod, versions in facts:
        known = {s: c for s, c in versions.items() if s in crcs}       # the rest come from other modules
        if not known:
            return _item("kernel_modules", "warn",
                         f"{mod.name}: built for {rel}, but it carries no symbol versions to compare")
        bad = sorted(s for s, c in known.items() if crcs[s] != c)
        if bad:
            return _item("kernel_modules", "fail",
                         f"{mod.name}: {len(bad)} of the {len(known)} kernel symbols it imports have another version in "
                         f"the running kernel ({', '.join(bad[:3])}{', ...' if len(bad) > 3 else ''}): it was built "
                         f"against another configuration of {rel} and would not load", "runtime.update_modules")
        checked += len(known)
    return _item("kernel_modules", "ok", f"{names}: release and all {checked} imported symbol versions match the running kernel")


_SIZE = {"": 1, "K": 1 << 10, "M": 1 << 20, "G": 1 << 30, "T": 1 << 40}


def _memparse(text: str) -> Optional[int]:
    """The kernel's memparse: a number (0x for hex) and an optional K, M, G or T."""
    m = re.fullmatch(r"(0[xX][0-9a-fA-F]+|\d+)([KMGTkmgt]?)", text.strip())
    if not m:
        return None
    return int(m.group(1), 0) * _SIZE[m.group(2).upper()]


def memmap_reserved(cmdline: str) -> list:
    """The [base, end) ranges the command line's memmap=SIZE$BASE parameters reserve (a comma-separated list in one
    parameter too, as arch/x86/kernel/e820.c parse_memmap_opt reads it); memmap's other kinds (@ # ! %) reserve nothing
    for a run."""
    ranges = []
    for tok in cmdline.split():
        if not tok.startswith("memmap="):
            continue
        for one in tok[len("memmap="):].split(","):
            size, sep, base = one.partition("$")
            n, b = _memparse(size), _memparse(base) if sep else None
            if n and b is not None:
                ranges.append((b, b + n))
    return ranges


def _check_memory_reservation(env: dict, probes: DoctorProbes) -> dict:
    """What a run reads (scripts/lib/env.sh): BERINGIA_CARVE, BASE:SIZE,... Each range must lie inside one that the
    WSL kernel's command line reserves (.wslconfig kernelCommandLine memmap=SIZE$BASE), or Linux uses that memory."""
    cmdline = probes.proc_cmdline if probes.proc_cmdline is not None else _read_text("/proc/cmdline")
    carve = (env.get("BERINGIA_CARVE") or "").strip()
    if not carve:
        return _item("memory_reservation", "fail", "BERINGIA_CARVE is not set: no memory for macOS",
                     "host.configure_wslconfig")
    reserved = memmap_reserved(cmdline)
    total, missing = 0, []
    for r in carve.replace(",", " ").split():
        base, _, size = r.partition(":")
        b, n = _memparse(base), _memparse(size)
        if b is None or not n:
            return _item("memory_reservation", "fail", f"BERINGIA_CARVE range {r!r} is not BASE:SIZE",
                         "host.configure_wslconfig")
        total += n
        if not any(lo <= b and b + n <= hi for lo, hi in reserved):
            missing.append(f"{b:#x}+{n >> 20} MiB")
    if missing:
        return _item("memory_reservation", "fail",
                     "not reserved by the kernel's command line (memmap=SIZE$BASE): " + ", ".join(missing),
                     "host.configure_wslconfig")
    return _item("memory_reservation", "ok",
                 f"BERINGIA_CARVE reserved: {total / (1 << 30):g} GiB in {len(carve.split(','))} range(s)")


def _check_gpu_dxg(cfg: dict, probes: DoctorProbes) -> dict:
    display_path = cfg.get("display", {}).get("path", "gpu")
    if os.path.exists(probes.dxg_path):
        return _item("gpu_dxg", "ok", f"{probes.dxg_path} available")
    if display_path == "software":
        return _item("gpu_dxg", "warn", f"{probes.dxg_path} not present (software display selected)")
    return _item("gpu_dxg", "fail", f"{probes.dxg_path} not found (GPU display requires D3D12 paravirtualization)", "host.check_gpu_driver")


def _check_wslg(probes: DoctorProbes) -> dict:
    if os.path.exists(probes.wayland_socket):
        return _item("wslg", "ok", f"WSLg Wayland socket available ({probes.wayland_socket})")
    return _item("wslg", "fail", f"WSLg Wayland socket not found at {probes.wayland_socket}", "host.enable_wslg")


def _check_disk_space(env: dict, probes: DoctorProbes) -> dict:
    if probes.free_bytes is not None:
        free_b = probes.free_bytes
    else:
        target = env.get("BERINGIA_ASSETS") or str(pathlib.Path.home())
        while target and not os.path.exists(target):
            parent = os.path.dirname(target)
            if parent == target:
                break
            target = parent
        free_b = shutil.disk_usage(target or "/").free
    free_gib = free_b / (1024 ** 3)
    if free_gib >= MIN_FREE_GIB:
        return _item("disk_space", "ok", f"{free_gib:.1f} GiB free (>= {MIN_FREE_GIB} GiB required)")
    return _item("disk_space", "fail", f"only {free_gib:.1f} GiB free ({MIN_FREE_GIB} GiB required)", "host.free_disk_space")


def _check_macos_assets(env: dict) -> dict:
    assets_dir = pathlib.Path(env["BERINGIA_ASSETS"])
    if not assets_dir.is_dir():
        return _item("macos_assets", "fail", f"assets directory not found: {assets_dir}", "setup.update.unpack")
    markers = [assets_dir / "ota" / "AssetData" / "payloadv2", assets_dir / "system.warm.img",
               assets_dir / "system.container.img"]
    if any(m.exists() for m in markers):
        return _item("macos_assets", "ok", f"macOS {REQUIRED_MACOS_BUILD} assets present at {assets_dir}")
    return _item("macos_assets", "fail", f"assets directory {assets_dir} is empty/incomplete", "setup.update.unpack")


def _detect_kdk_build(kdk_dir: pathlib.Path) -> str:
    for cand in [kdk_dir / "Info.plist", kdk_dir / "System" / "Library" / "CoreServices" / "SystemVersion.plist"]:
        if cand.is_file():
            try:
                data = plistlib.loads(cand.read_bytes())
                for key in ("CFBundleVersion", "ProductBuildVersion", "BuildVersion"):
                    if key in data and isinstance(data[key], str):
                        return data[key]
            except Exception:
                pass
    m = re.search(REQUIRED_MACOS_BUILD, str(kdk_dir))
    return m.group(0) if m else ""


def _check_kdk(env: dict) -> dict:
    kdk_dir = pathlib.Path(env["BERINGIA_KDK"])
    ext_dir = pathlib.Path(env["BERINGIA_KDK_EXTENSIONS"])     # the KDK's kexts, which may live apart from its headers
    if not ext_dir.is_dir():
        return _item("kdk", "fail", f"KDK extensions not found at {ext_dir}", "setup.kdk.import")
    build = _detect_kdk_build(kdk_dir)
    if build and build != REQUIRED_MACOS_BUILD:
        return _item("kdk", "fail", f"KDK build is {build}, expected {REQUIRED_MACOS_BUILD}", "setup.kdk.import")
    return _item("kdk", "ok", f"KDK {build or REQUIRED_MACOS_BUILD} present at {kdk_dir} (kexts: {ext_dir})")


def _check_osk_key(env: dict) -> dict:
    osk_path_str = env.get("BERINGIA_OSK_FILE") or ""
    if not osk_path_str:
        return _item("osk_key", "fail", "DSMOS key path not configured (paths.osk_file)", "setup.key.check")
    osk_path = pathlib.Path(osk_path_str)
    if not osk_path.is_file():
        return _item("osk_key", "fail", f"DSMOS key file not found at {osk_path}", "setup.key.check")
    try:
        raw = osk_path.read_bytes().rstrip(CRLF)
    except OSError as e:
        return _item("osk_key", "fail", f"DSMOS key file unreadable: {e.strerror}", "setup.key.check")
    # Check format ONLY (64 printable ASCII bytes); NEVER include content in detail.
    if len(raw) != 64 or not all(0x20 <= b <= 0x7E for b in raw):
        return _item("osk_key", "fail", f"DSMOS key format invalid (expected 64 ASCII characters, got {len(raw)} bytes)", "setup.key.check")
    return _item("osk_key", "ok", f"DSMOS key file valid (64 ASCII characters) at {osk_path}")


def _default_warm_check(img_path: pathlib.Path) -> Tuple[bool, str]:
    prov = img_path.with_name(img_path.name + ".provenance")
    if prov.is_file() and prov.stat().st_size > 0:
        return True, f"warm golden image and provenance present ({img_path})"
    return False, f"missing provenance file beside {img_path} (run tools/disk/warm-golden.sh)"


def _check_golden_image(env: dict, probes: DoctorProbes) -> dict:
    golden = env.get("BERINGIA_GOLDEN") or ""
    if not golden:
        return _item("golden_image", "fail", "no golden image is configured (BERINGIA_GOLDEN is empty)", "setup.image.warm")
    img_path = pathlib.Path(golden)
    if not img_path.is_file():
        return _item("golden_image", "fail", f"warm golden image not found at {img_path}", "setup.image.warm")
    checker = probes.warm_check_fn or _default_warm_check
    ok, detail = checker(img_path)
    if ok:
        return _item("golden_image", "ok", detail)
    return _item("golden_image", "fail", detail, "setup.image.warm")


def run_doctor(cfg: Optional[dict] = None, probes: Optional[DoctorProbes] = None, config_path=None) -> list:
    if cfg is None:
        cfg = bconfig.load_config(config_path)
    if probes is None:
        probes = DoctorProbes()
    env = probes.env if probes.env is not None else (effective_env(config_path) or _fallback_env(cfg))
    return [
        _check_wsl2(probes),
        _check_kernel_modules(probes, env),
        _check_memory_reservation(env, probes),
        _check_gpu_dxg(cfg, probes),
        _check_wslg(probes),
        _check_disk_space(env, probes),
        _check_macos_assets(env),
        _check_kdk(env),
        _check_osk_key(env),
        _check_golden_image(env, probes),
    ]


def cmd_doctor(args) -> int:
    config_path = getattr(args, "config_path", None)
    items = run_doctor(bconfig.load_config(config_path), config_path=config_path)
    if getattr(args, "json", False):
        print(json.dumps(items, indent=2, ensure_ascii=False))
    else:
        for item in items:
            suffix = f" [fix: {item['fix']}]" if item["fix"] else ""
            print(f"[{item['state'].upper():4s}] {item['id']}: {item['detail']}{suffix}")
    return 1 if any(i["state"] == "fail" for i in items) else 0


if __name__ == "__main__":
    import argparse
    ap = argparse.ArgumentParser(prog="beringia doctor")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--config", dest="config_path", default=None)
    sys.exit(cmd_doctor(ap.parse_args()))
