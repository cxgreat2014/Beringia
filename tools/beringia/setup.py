#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Resumable preparation pipeline (`beringia setup --json [--only STEP]`).

Each line emitted in --json mode is:
    {"step": str, "state": "running"|"done"|"skipped"|"failed", "progress": 0..1, "message": str}

Per Decision D2, XNU and the kernel collection are built/linked locally on the user's machine.
Each completed step writes a stamp file containing the input hash and output hash; re-running
skips steps whose inputs and outputs are unchanged.
"""
import hashlib
import json
import os
import pathlib
import plistlib
import re
import subprocess
import sys
from typing import Callable, Optional

_HERE = os.path.dirname(os.path.realpath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

import config as bconfig  # noqa: E402
import runner as brunner  # noqa: E402

REPO_ROOT = pathlib.Path(_HERE).resolve().parents[1]
REQUIRED_MACOS_BUILD = bconfig.macos_build()
CRLF = bytes([13, 10])

# A new machine, from what the control panel downloaded (the KDK's .dmg, Apple's full update package) to the warm
# golden image every run boots: the runtime's artifacts linked; the KDK imported (Apple's signature checked); the
# DSMOS key checked; the Darwin toolchain, XNU and the kernel collection built here (ADR 0014: nothing built from the
# KDK is shipped); the update unpacked; its cryptexes restored by macOS's own RawImagePatch in one bootstrap boot; the
# native image built and warmed. The last three are root's (through sudo).
STEPS = (
    "runtime.link",
    "kdk.import",
    "key.check",
    "toolchain",
    "xnu.build",
    "kc.link",
    "update.unpack",
    "cryptexes",
    "image.build",
    "image.warm",
)


class SetupStepError(RuntimeError):
    """Raised when a setup step fails."""


def _default_state_dir() -> pathlib.Path:
    override = os.environ.get("BERINGIA_SETUP_STATE_DIR")
    if override:
        return pathlib.Path(override)
    work = os.environ.get("BERINGIA_WORK") or str(pathlib.Path.home() / "beringia-work")
    return pathlib.Path(work) / "setup-stamps"


def _hash_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _hash_path(p: Optional[pathlib.Path]) -> str:
    if p is None or not p.exists():
        return "missing"
    if p.is_file():
        st = p.stat()
        # For large disk images (> 32 MiB) hash size+mtime+head/tail; for small files hash full content.
        if st.st_size <= 32 * 1024 * 1024:
            return _hash_bytes(p.read_bytes())
        h = hashlib.sha256()
        h.update(f"{st.st_size}:{st.st_mtime_ns}".encode())
        with p.open("rb") as f:
            h.update(f.read(65536))
            f.seek(max(0, st.st_size - 65536))
            h.update(f.read(65536))
        return h.hexdigest()
    # Directory: hash sorted immediate entry names + sizes
    h = hashlib.sha256()
    for child in sorted(p.iterdir(), key=lambda x: x.name):
        try:
            st = child.stat()
            h.update(f"{child.name}:{st.st_size}:{st.st_mtime_ns}".encode())
        except OSError:
            h.update(child.name.encode())
    return h.hexdigest()


def _resolve_paths(cfg: dict) -> dict:
    work = pathlib.Path(os.environ.get("BERINGIA_WORK") or (pathlib.Path.home() / "beringia-work"))
    assets = pathlib.Path(cfg["paths"]["assets"] or os.environ.get("BERINGIA_ASSETS") or (work / "assets" / REQUIRED_MACOS_BUILD))
    kdk = pathlib.Path(cfg["paths"]["kdk"] or os.environ.get("BERINGIA_KDK") or (work / "kdk" / REQUIRED_MACOS_BUILD))
    osk_str = cfg["paths"]["osk_file"] or os.environ.get("BERINGIA_OSK_FILE", "")
    osk = pathlib.Path(osk_str) if osk_str else None
    build = pathlib.Path(os.environ.get("BERINGIA_BUILD") or (work / "build"))
    return {"work": work, "assets": assets, "kdk": kdk, "osk": osk, "build": build}


PREBUILT = REPO_ROOT / "prebuilt"


def link_runtime(prebuilt: pathlib.Path, work: pathlib.Path, build: pathlib.Path) -> list:
    """The runtime package's prebuilt artifacts (cargo xtask release: prebuilt/LINKS lists them, as work/... and
    build/...) linked where the scripts look for them, in BERINGIA_WORK and BERINGIA_BUILD; dzn's ICD manifest written
    for where its library is. A link of an older runtime is replaced; a file or directory of the user's own is kept.
    Returns what was linked and what was kept."""
    done = []
    roots = {"work": work, "build": build}
    for line in (prebuilt / "LINKS").read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line:
            continue
        top, _, rest = line.partition("/")
        if top not in roots or not rest or ".." in rest.split("/"):
            raise SetupStepError(f"prebuilt/LINKS: {line!r} is not under work/ or build/")
        src, dst = prebuilt / line, roots[top] / rest
        if dst.is_symlink():
            dst.unlink()
        elif dst.exists():
            done.append(f"kept {dst}")
            continue
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.symlink_to(src)
        done.append(f"linked {dst}")
    lib = prebuilt / "work/gpu/dzn/install/lib/libvulkan_dzn.so"
    if lib.exists():
        icd = {"ICD": {"api_version": "1.1.363", "library_arch": "64", "library_path": str(lib)},
               "file_format_version": "1.0.1"}
        (work / "gpu/dzn").mkdir(parents=True, exist_ok=True)
        (work / "gpu/dzn/dzn_icd.json").write_text(json.dumps(icd, indent=4) + "\n", encoding="utf-8")
        done.append(f"wrote {work / 'gpu/dzn/dzn_icd.json'}")
    return done


def compute_input_hash(step: str, cfg: dict) -> str:
    p = _resolve_paths(cfg)
    h = hashlib.sha256()
    h.update(step.encode())
    inputs = cfg.get("inputs") or {}
    ota = p["assets"] / "ota" / "AssetData"
    if step == "runtime.link":
        h.update(_hash_path(REPO_ROOT / "RELEASE").encode())
        h.update(str(p["work"]).encode() + str(p["build"]).encode())
    elif step == "kdk.import":
        h.update(str(p["kdk"]).encode())
        h.update(_hash_path(p["kdk"] / "System" / "Library" / "Extensions").encode())
    elif step == "key.check":
        h.update(str(p["osk"] or "").encode())
        h.update(_hash_path(p["osk"]).encode())
    elif step == "toolchain":
        h.update(_hash_path(REPO_ROOT / "scripts" / "toolchain" / "setup.sh").encode())
    elif step == "xnu.build":
        h.update(_hash_path(p["kdk"]).encode())
        h.update(_hash_path(REPO_ROOT / "patches" / "xnu" / "series").encode())
    elif step == "kc.link":
        h.update(_hash_path(p["kdk"] / "System" / "Library" / "Extensions").encode())
        h.update(_hash_path(REPO_ROOT / "scripts" / "kc" / "full-system.kexts").encode())
    elif step == "update.unpack":
        h.update(str(inputs.get("update_file", "")).encode())
        h.update(_hash_path(ota / "payloadv2").encode())
    elif step == "cryptexes":
        h.update(_hash_path(ota / "payloadv2" / "image_patches").encode())
    elif step == "image.build":
        h.update(_hash_path(p["assets"] / "cryptex1").encode())
        h.update(_hash_path(ota / "payloadv2").encode())
    elif step == "image.warm":
        h.update(_hash_path(p["assets"] / "system.container.img").encode())
        h.update(_hash_path(p["osk"]).encode())
    return h.hexdigest()


def _detect_kdk_build(kdk_dir: pathlib.Path) -> str:
    for cand in [kdk_dir / "Info.plist", kdk_dir / "System" / "Library" / "CoreServices" / "SystemVersion.plist"]:
        if cand.is_file():
            try:
                data = plistlib.loads(cand.read_bytes())
                for k in ("CFBundleVersion", "ProductBuildVersion", "BuildVersion"):
                    if k in data and isinstance(data[k], str):
                        return data[k]
            except Exception:
                pass
    m = re.search(REQUIRED_MACOS_BUILD, str(kdk_dir))
    return m.group(0) if m else ""


def _run_subprocess(cmd: list, env: dict, step: str, emit: Callable) -> None:
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=env, bufsize=1)
    last_line = ""
    assert proc.stdout is not None
    for raw in proc.stdout:
        line = raw.rstrip()
        if not line:
            continue
        last_line = line
        m = re.search(r"BERINGIA_PROGRESS\s+([0-9.]+)\s*(.*)", line)
        if m:
            try:
                prog = max(0.0, min(1.0, float(m.group(1))))
                emit({"step": step, "state": "running", "progress": prog, "message": m.group(2) or line})
            except ValueError:
                pass
    rc = proc.wait()
    if rc != 0:
        raise SetupStepError(last_line or f"command exited with status {rc}: {' '.join(cmd)}")


def _cli() -> str:
    """The Rust beringia (image pkg-expand, extract, dyld-cache), where tools/disk/build-native.sh finds it."""
    return os.environ.get("BERINGIA_CLI") or str(REPO_ROOT / "target" / "release" / "beringia")


def _as_root(cmd: list) -> list:
    """A command of root's: through sudo for a user (the runtime's user may, without a password), the user's
    configuration and BERINGIA_WORK kept (scripts/lib/env.sh finds them through SUDO_USER)."""
    if os.geteuid() == 0:
        return cmd
    return brunner.sudo_argv("BERINGIA_CONFIG,BERINGIA_ASSETS,BERINGIA_KDK,BERINGIA_OSK_FILE") + cmd


def default_execute_step(step: str, cfg: dict, emit: Callable) -> Optional[pathlib.Path]:
    p = _resolve_paths(cfg)
    env = dict(os.environ)
    env["BERINGIA_ASSETS"] = str(p["assets"])
    env["BERINGIA_KDK"] = str(p["kdk"])
    if p["osk"]:
        env["BERINGIA_OSK_FILE"] = str(p["osk"])

    if step == "runtime.link":
        p = _resolve_paths(cfg)
        if not (PREBUILT / "LINKS").is_file():
            emit({"step": step, "state": "running", "progress": 1.0,
                  "message": "no runtime package here (a development tree): nothing to link"})
            return None
        for line in link_runtime(PREBUILT, p["work"], p["build"]):
            emit({"step": step, "state": "running", "progress": 0.5, "message": line})
        return p["work"]

    if step == "kdk.import":
        ext = p["kdk"] / "System" / "Library" / "Extensions"
        if not ext.is_dir():
            src = (cfg.get("inputs") or {}).get("kdk_file")
            if not src:
                raise SetupStepError(f"no KDK at {p['kdk']}: give the KDK's .dmg ({REQUIRED_MACOS_BUILD}) with --kdk-file")
            import kdk as bkdk
            try:
                bkdk.import_kdk(pathlib.Path(src), p["kdk"], _cli(),
                                lambda m: emit({"step": step, "state": "running", "progress": 0.5, "message": m}))
            except bkdk.KdkError as e:
                raise SetupStepError(str(e))
        build = _detect_kdk_build(p["kdk"])
        if build and build != REQUIRED_MACOS_BUILD:
            raise SetupStepError(f"KDK build mismatch: found {build}, expected {REQUIRED_MACOS_BUILD}")
        return ext

    if step == "key.check":
        if p["osk"] is None or not p["osk"].is_file():
            raise SetupStepError("DSMOS key file not configured or missing (set paths.osk_file)")
        raw = p["osk"].read_bytes().rstrip(CRLF)
        if len(raw) != 64 or not all(0x20 <= b <= 0x7E for b in raw):
            raise SetupStepError(f"DSMOS key invalid: expected 64 printable ASCII characters, got {len(raw)} bytes")
        return p["osk"]

    if step == "toolchain":
        _run_subprocess(["bash", str(REPO_ROOT / "scripts" / "toolchain" / "setup.sh")], env, step, emit)
        return None

    if step == "xnu.build":
        for sc in ("prepare.sh", "fakeroot.sh", "build.sh"):
            _run_subprocess(["bash", str(REPO_ROOT / "scripts" / "xnu" / sc)], env, step, emit)
        return p["build"] / "xnu"

    if step == "kc.link":
        _run_subprocess(["bash", str(REPO_ROOT / "scripts" / "kc" / "build-full.sh")], env, step, emit)
        return p["build"] / "kc"

    ota = p["assets"] / "ota"
    if step == "update.unpack":
        src = (cfg.get("inputs") or {}).get("update_file")
        if (ota / "AssetData" / "payloadv2" / "payload.000").is_file() and not src:
            return ota
        if not src:
            raise SetupStepError(f"no {ota}: give Apple's full update package ({REQUIRED_MACOS_BUILD}) with --update-file")
        import macos as bmacos
        try:
            bmacos.unpack(src, ota, lambda st, sta, prog, msg: emit({"step": step, "state": "running",
                                                                     "progress": prog, "message": msg}))
        except (bmacos.InstallError, OSError) as e:
            raise SetupStepError(str(e))
        return ota

    if step == "cryptexes":
        if not (p["assets"] / "cryptex1" / "os.dmg").is_file():
            _run_subprocess(_as_root([str(REPO_ROOT / "tools" / "disk" / "restore-cryptexes.sh"), str(p["assets"])]),
                            env, step, emit)
        return p["assets"] / "cryptex1"

    if step == "image.build":
        out = p["assets"] / "system.container.img"
        _run_subprocess(_as_root(["bash", "-c", 'if [ -e "$1" ]; then chattr -i "$1"; rm -f "$1"; fi', "_", str(out)]),
                        env, step, emit)
        _run_subprocess(_as_root([str(REPO_ROOT / "tools" / "disk" / "build-native.sh"),
                                  str(ota / "AssetData" / "payloadv2"), str(p["assets"] / "cryptex1"), str(out)]),
                        env, step, emit)
        return out

    if step == "image.warm":
        out = p["assets"] / "system.warm.img"
        # a failed try's leftovers too: warm-golden.sh keeps its half-done .tmp "for a look" and refuses while it exists
        _run_subprocess(_as_root(["bash", "-c", 'for f in "$1" "$1.tmp"; do if [ -e "$f" ]; then chattr -i "$f" 2> /dev/null; '
                                  'fi; done; rm -f "$1" "$1.tmp" "$1.provenance" "$1.sha256"', "_", str(out)]), env, step, emit)
        _run_subprocess(_as_root([str(REPO_ROOT / "tools" / "disk" / "warm-golden.sh"),
                                  str(p["assets"] / "system.container.img"), str(out)]), env, step, emit)
        return out

    raise SetupStepError(f"unknown setup step: {step}")


def _stamp_path(state_dir: pathlib.Path, step: str) -> pathlib.Path:
    return state_dir / f"{step}.stamp.json"


def _is_step_up_to_date(state_dir: pathlib.Path, step: str, input_hash: str) -> bool:
    sp = _stamp_path(state_dir, step)
    if not sp.is_file():
        return False
    try:
        stamp = json.loads(sp.read_text(encoding="utf-8"))
    except Exception:
        return False
    if stamp.get("input_hash") != input_hash:
        return False
    out_path_str = stamp.get("output_path", "")
    if out_path_str:
        out_p = pathlib.Path(out_path_str)
        if not out_p.exists():
            return False
        if _hash_path(out_p) != stamp.get("output_hash"):
            return False
    return True


def _write_stamp(state_dir: pathlib.Path, step: str, input_hash: str, output_path: Optional[pathlib.Path]) -> None:
    state_dir.mkdir(parents=True, exist_ok=True)
    payload = {
        "step": step,
        "input_hash": input_hash,
        "output_path": str(output_path) if output_path else "",
        "output_hash": _hash_path(output_path) if output_path else "",
    }
    _stamp_path(state_dir, step).write_text(json.dumps(payload, indent=2), encoding="utf-8")


def run_setup(
    cfg: dict,
    only: Optional[str] = None,
    state_dir: Optional[pathlib.Path] = None,
    executor: Optional[Callable] = None,
    emit_fn: Optional[Callable] = None,
) -> int:
    sdir = state_dir or _default_state_dir()
    exec_fn = executor or default_execute_step
    emit = emit_fn or (lambda ev: print(json.dumps(ev, ensure_ascii=False), flush=True))

    if only is not None:
        if only not in STEPS:
            emit({"step": only, "state": "failed", "progress": 0.0, "message": f"unknown step {only!r}; valid: {', '.join(STEPS)}"})
            return 2
        selected = [only]
    else:
        selected = list(STEPS)

    for step in selected:
        in_hash = compute_input_hash(step, cfg)
        if _is_step_up_to_date(sdir, step, in_hash):
            emit({"step": step, "state": "skipped", "progress": 1.0, "message": "inputs and output unchanged"})
            continue

        emit({"step": step, "state": "running", "progress": 0.0, "message": f"starting {step}"})
        try:
            out_path = exec_fn(step, cfg, emit)
        except SetupStepError as e:
            emit({"step": step, "state": "failed", "progress": 0.0, "message": str(e)})
            return 1
        except Exception as e:
            emit({"step": step, "state": "failed", "progress": 0.0, "message": f"unexpected error: {e}"})
            return 1

        _write_stamp(sdir, step, in_hash, out_path)
        emit({"step": step, "state": "done", "progress": 1.0, "message": f"{step} complete"})

    return 0


def cmd_setup(args) -> int:
    cfg = bconfig.load_config(getattr(args, "config_path", None))
    # the downloads given once are kept for the next run (a stopped setup goes on without them again)
    sdir = _default_state_dir()
    kept = sdir / "inputs.json"
    try:
        inputs = json.loads(kept.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        inputs = {}
    for key in ("kdk_file", "update_file"):
        v = getattr(args, key, None)
        if v:
            inputs[key] = str(pathlib.Path(v).resolve())
    if inputs:
        sdir.mkdir(parents=True, exist_ok=True)
        kept.write_text(json.dumps(inputs, indent=2), encoding="utf-8")
    cfg = dict(cfg, inputs=inputs)
    as_json = getattr(args, "json", False)

    def _emit(ev: dict):
        if as_json:
            print(json.dumps(ev, ensure_ascii=False), flush=True)
        else:
            pct = int(round(ev["progress"] * 100))
            print(f"[{ev['state'].upper():7s}] {ev['step']} ({pct:3d}%): {ev['message']}", flush=True)

    return run_setup(cfg, only=getattr(args, "only", None), emit_fn=_emit)
