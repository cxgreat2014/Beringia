#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Generate a sanitized diagnostic bundle (`beringia report [--out PATH] [--json]`).

Collects:
  - doctor.json    (`beringia doctor --json` output)
  - config.json    (sanitized user configuration; never includes key file contents)
  - version.json   (kernel release, git commit if available, python version, timestamp)
  - run/<name>     (allowlisted plain-text summaries from the most recent run only, redacted)

Never includes DSMOS keys, Apple binaries, disk images, or unrelated home-directory files.
"""
import datetime
import io
import json
import os
import pathlib
import platform
import subprocess
import sys
import tarfile
from typing import Optional

_HERE = os.path.dirname(os.path.realpath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

import config as bconfig  # noqa: E402
import doctor as bdoctor  # noqa: E402

REPO_ROOT = pathlib.Path(_HERE).resolve().parents[1]
CRLF = bytes([13, 10])

# Strict allowlist of plain-text log/summary files copied from the latest run directory.
ALLOWLIST_RUN_FILES = (
    "meta.txt",
    "summary.txt",
    "trace.txt",
    "gpud.log",
    "dmesg-stop.txt",
    "experiment.log",
)
MAX_LOG_BYTES = 512 * 1024


def _read_osk_for_redaction(cfg: dict) -> Optional[str]:
    p = cfg.get("paths", {}).get("osk_file") or os.environ.get("BERINGIA_OSK_FILE", "")
    if not p:
        return None
    fp = pathlib.Path(p)
    if not fp.is_file():
        return None
    try:
        raw = fp.read_bytes().rstrip(CRLF).decode("ascii", errors="ignore")
        return raw if len(raw) >= 16 else None
    except OSError:
        return None


def _redact(text: str, secret: Optional[str]) -> str:
    if secret:
        text = text.replace(secret, "<REDACTED_OSK>")
    return text


def _git_rev() -> str:
    try:
        r = subprocess.run(
            ["git", "-C", str(REPO_ROOT), "rev-parse", "--short", "HEAD"],
            capture_output=True, text=True, timeout=5,
        )
        if r.returncode == 0:
            return r.stdout.strip()
    except OSError:
        pass
    return "unknown"


def _find_latest_run(runs_dir: Optional[pathlib.Path]) -> Optional[pathlib.Path]:
    if runs_dir is None or not runs_dir.is_dir():
        return None
    cands = sorted(
        [d for d in runs_dir.iterdir() if d.is_dir() and d.name.startswith("2")],
        key=lambda d: d.name,
    )
    return cands[-1] if cands else None


def _add_bytes(tf: tarfile.TarFile, arcname: str, data: bytes) -> None:
    ti = tarfile.TarInfo(name=arcname)
    ti.size = len(data)
    ti.mtime = int(datetime.datetime.now(datetime.timezone.utc).timestamp())
    ti.mode = 0o644
    tf.addfile(ti, io.BytesIO(data))


def build_report_archive(
    out_path: pathlib.Path,
    cfg_path: Optional[str] = None,
    runs_dir: Optional[pathlib.Path] = None,
) -> dict:
    cfg = bconfig.load_config(cfg_path)
    secret = _read_osk_for_redaction(cfg)
    doctor_items = bdoctor.run_doctor(cfg)

    version_info = {
        "timestamp_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "git_rev": _git_rev(),
        "kernel_release": platform.release(),
        "python_version": platform.python_version(),
    }

    if runs_dir is None:
        env_runs = os.environ.get("BERINGIA_RUNS_DIR")
        if env_runs:
            runs_dir = pathlib.Path(env_runs)
        else:
            work = pathlib.Path(os.environ.get("BERINGIA_WORK") or (pathlib.Path.home() / "beringia-work"))
            runs_dir = work / "runs"

    latest_run = _find_latest_run(runs_dir)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    included = []

    with tarfile.open(out_path, "w:gz") as tf:
        doc_bytes = _redact(json.dumps(doctor_items, indent=2, ensure_ascii=False), secret).encode("utf-8")
        _add_bytes(tf, "doctor.json", doc_bytes)
        included.append("doctor.json")

        cfg_bytes = _redact(json.dumps(cfg, indent=2, ensure_ascii=False), secret).encode("utf-8")
        _add_bytes(tf, "config.json", cfg_bytes)
        included.append("config.json")

        ver_bytes = json.dumps(version_info, indent=2, ensure_ascii=False).encode("utf-8")
        _add_bytes(tf, "version.json", ver_bytes)
        included.append("version.json")

        if latest_run is not None:
            for fname in ALLOWLIST_RUN_FILES:
                fp = latest_run / fname
                if fp.is_file() and not fp.is_symlink():
                    raw = fp.read_bytes()
                    if len(raw) > MAX_LOG_BYTES:
                        raw = raw[-MAX_LOG_BYTES:]
                    text = _redact(raw.decode("utf-8", errors="replace"), secret)
                    arc = f"run/{latest_run.name}/{fname}"
                    _add_bytes(tf, arc, text.encode("utf-8"))
                    included.append(arc)

    return {
        "archive": str(out_path),
        "latest_run": latest_run.name if latest_run else "",
        "files": included,
    }


def cmd_report(args) -> int:
    ts = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%d-%H%M%S")
    out_arg = getattr(args, "out", None)
    out_path = pathlib.Path(out_arg) if out_arg else (pathlib.Path.cwd() / f"beringia-report-{ts}.tar.gz")
    result = build_report_archive(out_path, cfg_path=getattr(args, "config_path", None))
    if getattr(args, "json", False):
        print(json.dumps(result, indent=2, ensure_ascii=False))
    else:
        print(f"diagnostic bundle written: {result['archive']} ({len(result['files'])} files)")
    return 0
