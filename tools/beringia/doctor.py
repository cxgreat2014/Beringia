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
import subprocess
import sys
from typing import Callable, Optional, Tuple

_HERE = os.path.dirname(os.path.realpath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

import config as bconfig  # noqa: E402

REPO_ROOT = pathlib.Path(_HERE).resolve().parents[1]
REQUIRED_MACOS_BUILD = "25A353"
MIN_FREE_GIB = 50
CRLF = bytes([13, 10])


@dataclass
class DoctorProbes:
    proc_version: Optional[str] = None
    uname_release: Optional[str] = None
    proc_cmdline: Optional[str] = None
    proc_iomem: Optional[str] = None
    module_path: Optional[str] = None
    module_vermagic: Optional[str] = None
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


def _find_host_module(probes: DoctorProbes) -> Optional[pathlib.Path]:
    if probes.module_path is not None:
        p = pathlib.Path(probes.module_path)
        return p if p.is_file() else None
    for cand in [
        REPO_ROOT / "host" / "beringia_host.ko",
        pathlib.Path("/opt/beringia/modules/beringia_host.ko"),
    ]:
        if cand.is_file():
            return cand
    return None


def _get_mod_vermagic(mod_path: pathlib.Path, probes: DoctorProbes) -> str:
    if probes.module_vermagic is not None:
        return probes.module_vermagic
    try:
        r = subprocess.run(["modinfo", "-F", "vermagic", str(mod_path)], capture_output=True, text=True, timeout=5)
        if r.returncode == 0:
            return r.stdout.strip()
    except OSError:
        pass
    return ""


def _check_kernel_modules(probes: DoctorProbes) -> dict:
    rel = probes.uname_release or platform.release()
    mod = _find_host_module(probes)
    if mod is None:
        return _item("kernel_modules", "fail", "beringia_host.ko not found", "runtime.update_modules")
    vermagic = _get_mod_vermagic(mod, probes)
    if not vermagic:
        return _item("kernel_modules", "fail", f"could not read vermagic from {mod}", "runtime.update_modules")
    mod_rel = vermagic.split()[0]
    if mod_rel != rel:
        return _item(
            "kernel_modules",
            "fail",
            f"kernel mismatch: running {rel}, module built for {mod_rel}",
            "runtime.update_modules",
        )
    return _item("kernel_modules", "ok", f"beringia_host.ko matches {rel}")


def _check_memory_reservation(cfg: dict, probes: DoctorProbes) -> dict:
    cmdline = probes.proc_cmdline if probes.proc_cmdline is not None else _read_text("/proc/cmdline")
    iomem = probes.proc_iomem if probes.proc_iomem is not None else _read_text("/proc/iomem")
    low_gib = cfg.get("memory", {}).get("low_gib", 3)
    high_gib = cfg.get("memory", {}).get("high_gib", 4)
    has_low_cmd = f"memmap={low_gib}G$" in cmdline
    has_high_cmd = (high_gib == 0) or (f"memmap={high_gib}G$" in cmdline) or (f"cma={high_gib}G@" in cmdline)
    has_reserved_iomem = "reserved" in iomem.lower()
    if has_low_cmd and has_high_cmd and (has_reserved_iomem or not iomem):
        return _item("memory_reservation", "ok", f"memmap active ({low_gib}G low + {high_gib}G high)")
    missing = []
    if not has_low_cmd:
        missing.append(f"memmap={low_gib}G$...")
    if not has_high_cmd:
        missing.append(f"memmap={high_gib}G$...")
    if iomem and not has_reserved_iomem:
        missing.append("no Reserved entry in /proc/iomem")
    return _item(
        "memory_reservation",
        "fail",
        "memory reservation missing: " + ", ".join(missing),
        "host.configure_wslconfig",
    )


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


def _check_disk_space(cfg: dict, probes: DoctorProbes) -> dict:
    if probes.free_bytes is not None:
        free_b = probes.free_bytes
    else:
        target = cfg.get("paths", {}).get("assets") or str(pathlib.Path.home())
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


def _resolve_assets_dir(cfg: dict) -> pathlib.Path:
    p = cfg.get("paths", {}).get("assets") or os.environ.get("BERINGIA_ASSETS")
    if p:
        return pathlib.Path(p)
    work = os.environ.get("BERINGIA_WORK") or str(pathlib.Path.home() / "beringia-work")
    return pathlib.Path(work) / "assets" / REQUIRED_MACOS_BUILD


def _check_macos_assets(cfg: dict) -> dict:
    assets_dir = _resolve_assets_dir(cfg)
    if not assets_dir.is_dir():
        return _item("macos_assets", "fail", f"assets directory not found: {assets_dir}", "setup.assets.fetch")
    markers = [assets_dir / "final-root", assets_dir / "system.warm.img", assets_dir / "system.container.img"]
    if any(m.exists() for m in markers):
        return _item("macos_assets", "ok", f"macOS {REQUIRED_MACOS_BUILD} assets present at {assets_dir}")
    return _item("macos_assets", "fail", f"assets directory {assets_dir} is empty/incomplete", "setup.assets.fetch")


def _resolve_kdk_dir(cfg: dict) -> pathlib.Path:
    p = cfg.get("paths", {}).get("kdk") or os.environ.get("BERINGIA_KDK")
    if p:
        return pathlib.Path(p)
    work = os.environ.get("BERINGIA_WORK") or str(pathlib.Path.home() / "beringia-work")
    return pathlib.Path(work) / "kdk" / REQUIRED_MACOS_BUILD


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
    m = re.search(r"25A353", str(kdk_dir))
    return m.group(0) if m else ""


def _check_kdk(cfg: dict) -> dict:
    kdk_dir = _resolve_kdk_dir(cfg)
    ext_dir = kdk_dir / "System" / "Library" / "Extensions"
    if not ext_dir.is_dir():
        return _item("kdk", "fail", f"KDK extensions not found at {ext_dir}", "setup.kdk.import")
    build = _detect_kdk_build(kdk_dir)
    if build and build != REQUIRED_MACOS_BUILD:
        return _item("kdk", "fail", f"KDK build is {build}, expected {REQUIRED_MACOS_BUILD}", "setup.kdk.import")
    return _item("kdk", "ok", f"KDK {build or REQUIRED_MACOS_BUILD} present at {kdk_dir}")


def _check_osk_key(cfg: dict) -> dict:
    osk_path_str = cfg.get("paths", {}).get("osk_file") or os.environ.get("BERINGIA_OSK_FILE", "")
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


def _check_golden_image(cfg: dict, probes: DoctorProbes) -> dict:
    assets_dir = _resolve_assets_dir(cfg)
    golden_env = os.environ.get("BERINGIA_GOLDEN")
    img_path = pathlib.Path(golden_env) if golden_env else (assets_dir / "system.warm.img")
    if not img_path.is_file():
        return _item("golden_image", "fail", f"warm golden image not found at {img_path}", "setup.image.warm")
    checker = probes.warm_check_fn or _default_warm_check
    ok, detail = checker(img_path)
    if ok:
        return _item("golden_image", "ok", detail)
    return _item("golden_image", "fail", detail, "setup.image.warm")


def run_doctor(cfg: Optional[dict] = None, probes: Optional[DoctorProbes] = None) -> list:
    if cfg is None:
        cfg = bconfig.load_config()
    if probes is None:
        probes = DoctorProbes()
    return [
        _check_wsl2(probes),
        _check_kernel_modules(probes),
        _check_memory_reservation(cfg, probes),
        _check_gpu_dxg(cfg, probes),
        _check_wslg(probes),
        _check_disk_space(cfg, probes),
        _check_macos_assets(cfg),
        _check_kdk(cfg),
        _check_osk_key(cfg),
        _check_golden_image(cfg, probes),
    ]


def cmd_doctor(args) -> int:
    cfg = bconfig.load_config(getattr(args, "config_path", None))
    items = run_doctor(cfg)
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
