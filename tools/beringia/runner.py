#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Lifecycle control for Beringia (`beringia start [--json]`, `stop`, `status --json`)."""
import json
import os
import pathlib
import re
import signal
import subprocess
import sys
import time
from typing import Optional

_HERE = os.path.dirname(os.path.realpath(__file__))
REPO_ROOT = pathlib.Path(_HERE).resolve().parents[1]

PHASES = ("modules", "kernel", "windowserver", "login", "desktop")
HELP_BY_PHASE = {
    "modules": "docs/debugging.md#booting",
    "kernel": "docs/debugging.md#reading-a-panic",
    "windowserver": "docs/debugging.md#the-screen",
    "login": "docs/debugging.md#macoss-own-logs",
    "desktop": "docs/debugging.md#the-screen",
}
# What scripts/run/desktop.sh prints with BERINGIA_EMIT_PHASES=1: the run's id, and the lines of tools/beringia/phases.py
# ("BERINGIA_PHASE <phase> done <seconds>", or "... failed <seconds> <why>": a phase is printed when it is reached).
RUN_RE = re.compile(r"^BERINGIA_RUN\s+(\S+)$")
PHASE_RE = re.compile(r"^BERINGIA_PHASE\s+(\S+)\s+(done|failed)(?:\s+\S+)?(?:\s+(.*))?$")


def sudo_argv(keep: str) -> list:
    """`sudo -n` keeping the variables named in KEEP and the caller's PATH: sudo's secure_path drops WSL's Windows
    directories, and root's scripts start Windows programs (the desktop's window: scripts/lib/display.sh)."""
    return ["sudo", "-n", f"--preserve-env={keep}", "env", f"PATH={os.environ.get('PATH', '')}"]


def root_argv(argv: list, euid: int, env) -> Optional[list]:
    """How `beringia start`/`stop` runs again as root when a user called it (the control panel runs as the
    distribution's user; macOS's entry, scripts/run/desktop.sh, and the run's state in /run are root's): through
    `sudo -n` (the runtime's user may, without a password: cargo xtask release), keeping the user's configuration
    (config.py finds it through SUDO_USER) and the run's settings. None when it already is root, or when a test's
    stand-in entry (BERINGIA_DESKTOP_SCRIPT) runs."""
    if euid == 0 or env.get("BERINGIA_DESKTOP_SCRIPT"):
        return None
    return sudo_argv("BERINGIA_CONFIG,BERINGIA_INSTANCE,BERINGIA_EMIT_PHASES") + [sys.executable, "-I"] + list(argv)


def _state_dir(instance: int = 0) -> pathlib.Path:
    override = os.environ.get("BERINGIA_STATE_DIR")
    if override:
        return pathlib.Path(override)
    sfx = "" if instance == 0 else str(instance)
    return pathlib.Path(f"/run/beringia{sfx}")


def _desktop_script() -> pathlib.Path:
    override = os.environ.get("BERINGIA_DESKTOP_SCRIPT")
    if override:
        return pathlib.Path(override)
    return REPO_ROOT / "scripts" / "run" / "desktop.sh"


def _proc_modules_path() -> pathlib.Path:
    override = os.environ.get("BERINGIA_PROC_MODULES")
    if override:
        return pathlib.Path(override)
    return pathlib.Path("/proc/modules")


def _modules_loaded(instance: int = 0) -> bool:
    sfx = "" if instance == 0 else str(instance)
    names = {f"beringia_host{sfx}", f"beringia_xnu{sfx}"}
    p = _proc_modules_path()
    try:
        for line in p.read_text(encoding="utf-8", errors="replace").splitlines():
            mod = line.split(" ", 1)[0]
            if mod in names:
                return True
    except OSError:
        pass
    return False


def _pid_alive(pid: int) -> bool:
    if pid <= 0:
        return False
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def _read_pid(sdir: pathlib.Path) -> Optional[int]:
    pf = sdir / "desktop.pid"
    if not pf.is_file():
        return None
    try:
        return int(pf.read_text(encoding="utf-8").strip())
    except (OSError, ValueError):
        return None


def _write_status(sdir: pathlib.Path, state: str, run_id: str = "") -> None:
    try:
        sdir.mkdir(parents=True, exist_ok=True)
        (sdir / "status.json").write_text(
            json.dumps({"state": state, "run_id": run_id}),
            encoding="utf-8",
        )
    except OSError:
        pass


def get_status(instance: int = 0) -> dict:
    sdir = _state_dir(instance)
    pid = _read_pid(sdir)
    alive = _pid_alive(pid) if pid is not None else False
    loaded = _modules_loaded(instance)

    saved_state = ""
    run_id = ""
    sf = sdir / "status.json"
    if sf.is_file():
        try:
            data = json.loads(sf.read_text(encoding="utf-8"))
            saved_state = data.get("state", "")
            run_id = data.get("run_id", "")
        except Exception:
            pass

    if not alive and not loaded:
        return {"state": "stopped", "run_id": "", "instance": instance}

    if saved_state in ("starting", "running", "stopping"):
        return {"state": saved_state, "run_id": run_id, "instance": instance}

    return {"state": "running" if loaded else "starting", "run_id": run_id, "instance": instance}


def _emit(ev: dict, as_json: bool) -> None:
    if as_json:
        print(json.dumps(ev, ensure_ascii=False), flush=True)
    else:
        phase = ev.get("phase", "")
        state = ev.get("state", "")
        t = ev.get("t", 0.0)
        extra = ""
        if "run_id" in ev and ev["run_id"]:
            extra += f" run_id={ev['run_id']}"
        if "error" in ev and ev["error"]:
            extra += f" error={ev['error']}"
        if "help" in ev and ev["help"]:
            extra += f" ({ev['help']})"
        print(f"[{t:5.1f}s] {phase}: {state}{extra}", flush=True)


def cmd_status(args) -> int:
    inst = getattr(args, "instance", 0) or 0
    st = get_status(inst)
    if getattr(args, "json", False):
        print(json.dumps(st, ensure_ascii=False))
    else:
        rid = f" (run {st['run_id']})" if st["run_id"] else ""
        print(f"{st['state']}{rid}")
    return 0


def cmd_stop(args) -> int:
    inst = getattr(args, "instance", 0) or 0
    as_json = getattr(args, "json", False)
    sdir = _state_dir(inst)
    st = get_status(inst)
    if st["state"] == "stopped":
        out = {"state": "stopped", "run_id": "", "instance": inst}
        if as_json:
            print(json.dumps(out, ensure_ascii=False))
        else:
            print("stopped (already stopped)")
        return 0

    _write_status(sdir, "stopping", st.get("run_id", ""))
    script = _desktop_script()
    pid = _read_pid(sdir)
    if script.is_file():
        r = subprocess.run([str(script), "--stop"], capture_output=True, text=True)
        if r.returncode != 0 and pid and _pid_alive(pid):
            try:
                os.kill(pid, signal.SIGTERM)
            except OSError:
                pass
    elif pid and _pid_alive(pid):
        try:
            os.kill(pid, signal.SIGTERM)
        except OSError:
            pass

    _write_status(sdir, "stopped", "")
    out = {"state": "stopped", "run_id": "", "instance": inst}
    if as_json:
        print(json.dumps(out, ensure_ascii=False))
    else:
        print("stopped")
    return 0


def cmd_start(args) -> int:
    inst = getattr(args, "instance", 0) or 0
    as_json = getattr(args, "json", False)
    sdir = _state_dir(inst)
    t0 = time.monotonic()

    st = get_status(inst)
    if st["state"] != "stopped":
        _emit(
            {
                "phase": "modules",
                "state": "failed",
                "t": round(time.monotonic() - t0, 3),
                "error": f"instance {inst} is already {st['state']} (run {st['run_id'] or 'active'})",
                "help": HELP_BY_PHASE["modules"],
            },
            as_json,
        )
        return 1

    script = _desktop_script()
    if not script.is_file():
        _emit(
            {
                "phase": "modules",
                "state": "failed",
                "t": round(time.monotonic() - t0, 3),
                "error": f"desktop entry script not found: {script}",
                "help": HELP_BY_PHASE["modules"],
            },
            as_json,
        )
        return 1

    _write_status(sdir, "starting", "")
    env = dict(os.environ)
    # BERINGIA_INSTANCE unset is one run with all of the machine; 0 or 1 is one of two that share it, half each
    # (scripts/lib/env.sh, docs/adr/0009-two-instances.md): set only when an instance was asked for
    if inst != 0 or "BERINGIA_INSTANCE" in env:
        env["BERINGIA_INSTANCE"] = str(inst)
    env["BERINGIA_EMIT_PHASES"] = "1"

    proc = subprocess.Popen(
        [str(script)],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        bufsize=1,
        env=env,
    )

    reached = []          # the phases the boot has shown, in order
    run_id = ""
    failed_phase = phase_error = last_error_line = ""

    assert proc.stdout is not None
    for raw in proc.stdout:
        line = raw.rstrip()
        if not line:
            continue
        m_run = RUN_RE.match(line)
        if m_run:
            run_id = m_run.group(1)
            _write_status(sdir, "starting", run_id)
            continue
        m_ph = PHASE_RE.match(line)
        if m_ph:
            ph, pstate, why = m_ph.group(1), m_ph.group(2), m_ph.group(3) or ""
            if ph not in PHASES:
                continue
            if pstate == "failed":
                failed_phase, phase_error = ph, why
                continue
            reached.append(ph)
            ev = {"phase": ph, "state": "done", "t": round(time.monotonic() - t0, 3)}
            if ph == "desktop":
                if run_id:
                    ev["run_id"] = run_id
                _write_status(sdir, "running", run_id)
            _emit(ev, as_json)
            continue
        if "error:" in line.lower() or "failed" in line.lower() or "panic" in line.lower():
            last_error_line = line

    rc = proc.wait()
    _write_status(sdir, "stopped", "")
    if rc == 130:        # the entry was asked to end (`beringia stop`, Ctrl-C): it ended as asked
        return 0
    if rc != 0:
        # the phase the boot stopped before: the one the watcher named, else the first one it did not show
        phase = failed_phase or next((ph for ph in PHASES if ph not in reached), PHASES[-1])
        _emit(
            {
                "phase": phase,
                "state": "failed",
                "t": round(time.monotonic() - t0, 3),
                "error": phase_error or last_error_line or f"desktop entry exited with code {rc}",
                "help": HELP_BY_PHASE[phase],
            },
            as_json,
        )
    return rc
