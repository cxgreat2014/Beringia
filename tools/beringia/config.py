#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""User-facing configuration for Beringia (~/.config/beringia/config.toml).

Uses only the Python 3 standard library (tomllib for reading, deterministic TOML writer for saving).
Never reads or outputs the contents of paths.osk_file.
"""
import re
import json
import os
import pathlib
import re
import shlex
import subprocess
import sys
import tomllib

DEFAULT_CONFIG_PATH = pathlib.Path.home() / ".config" / "beringia" / "config.toml"
NL = chr(10)
CR = chr(13)
NUL = chr(0)


class ConfigError(ValueError):
    """Raised when a configuration key or value is invalid (CLI exit code 2)."""


def macos_build():
    """The macOS build Beringia targets: $MACOS_BUILD, else the configuration's (crates/core/src/rules.rs pins it)."""
    if os.environ.get("MACOS_BUILD"):
        return os.environ["MACOS_BUILD"]
    env_sh = pathlib.Path(__file__).resolve().parents[2] / "scripts" / "lib" / "env.sh"
    r = subprocess.run(["bash", "-c", '. "$1" > /dev/null && printf %s "$MACOS_BUILD"', "_", str(env_sh)],
                       capture_output=True, text=True)
    if r.returncode != 0 or not r.stdout:
        raise RuntimeError(f"no MACOS_BUILD from {env_sh}: {r.stderr.strip()}")
    return r.stdout


def default_cpus():
    """The hosted CPUs of a machine that says nothing: eight, or half of Linux's where that is fewer (the hosted CPUs
    are Linux CPUs 1.., and Linux keeps the rest). scripts/lib/env.sh has the same rule for a run without a
    configuration file; tests/tools/test_hosted_cpus.py holds the two together."""
    return max(1, min(8, (os.cpu_count() or 1) // 2))


def default_config():
    return {
        "cpus": default_cpus(),
        "instance": 0,
        "memory": {
            "low_gib": 3,
            "high_gib": 4,
        },
        "display": {
            "path": "gpu",
            "width": 1280,
            "height": 800,
            "scale": "default",
            "refresh": 60,
        },
        "sound": {
            "output": "",
            "input": "",
            "mic_on_demand": True,
        },
        "input": {
            "win_as_cmd": True,
            "natural_scroll": True,
            "scroll_speed": "medium",
        },
        "startup": {
            "autostart": False,
            "on_close": "keep",
        },
        "network": {
            "enabled": True,
        },
        "share": {
            "windows_dir": "",
        },
        "boot": {
            "verbose": False,
        },
        "paths": {
            "assets": "",
            "kdk": "",
            "osk_file": "",
        },
        "disk": {
            "vhdx": "",
            "uuid": "",
            "auto_snapshots": True,
            "grow_pending": False,
        },
        "dev": {
            "queue": "",
        },
    }


def _validate_int(key, val, lo, hi, from_str=False, multiple_of=None):
    if from_str and isinstance(val, str):
        s = val.strip()
        if not s or (s[0] in "+-" and not s[1:].isdigit()) or (s[0] not in "+-" and not s.isdigit()):
            raise ConfigError(f"{key}: expected integer in [{lo}, {hi}], got {val!r}")
        val = int(s)
    if isinstance(val, bool) or not isinstance(val, int):
        raise ConfigError(f"{key}: expected integer in [{lo}, {hi}], got {val!r}")
    if val < lo or val > hi:
        raise ConfigError(f"{key}: value {val} out of range [{lo}, {hi}]")
    if multiple_of is not None and val % multiple_of != 0:
        raise ConfigError(f"{key}: value {val} must be a multiple of {multiple_of}")
    return val


def _validate_bool(key, val, from_str=False):
    if from_str and isinstance(val, str):
        low = val.strip().lower()
        if low in ("true", "1", "yes", "on"):
            return True
        if low in ("false", "0", "no", "off"):
            return False
        raise ConfigError(f"{key}: expected boolean (true/false), got {val!r}")
    if not isinstance(val, bool):
        raise ConfigError(f"{key}: expected boolean (true/false), got {val!r}")
    return val


def _validate_int_choice(key, val, choices, from_str=False):
    val = _validate_int(key, val, min(choices), max(choices), from_str)
    if val not in choices:
        raise ConfigError(f"{key}: expected one of {list(choices)}, got {val!r}")
    return val


def _validate_choice(key, val, choices, from_str=False):
    if not isinstance(val, str) or val not in choices:
        raise ConfigError(f"{key}: expected one of {list(choices)}, got {val!r}")
    return val


def _validate_str(key, val, from_str=False):
    if not isinstance(val, str):
        raise ConfigError(f"{key}: expected string, got {val!r}")
    if NL in val or CR in val or NUL in val:
        raise ConfigError(f"{key}: string must not contain newlines or NUL bytes")
    return val


def _validate_uuid(key, val, from_str=False):
    val = _validate_str(key, val, from_str)
    if val and not re.fullmatch(r"[0-9a-fA-F]{8}-([0-9a-fA-F]{4}-){3}[0-9a-fA-F]{12}", val):
        raise ConfigError(f"{key}: expected a GUID, got {val!r}")
    return val.lower()


SCHEMA = {
    "cpus": lambda v, fs: _validate_int("cpus", v, 1, 64, fs),
    "instance": lambda v, fs: _validate_int("instance", v, 0, 1, fs),
    "memory.low_gib": lambda v, fs: _validate_int("memory.low_gib", v, 1, 3, fs),
    "memory.high_gib": lambda v, fs: _validate_int("memory.high_gib", v, 0, 128, fs),
    "display.path": lambda v, fs: _validate_choice("display.path", v, ("gpu", "software"), fs),
    "display.width": lambda v, fs: _validate_int("display.width", v, 640, 4096, fs, multiple_of=8),
    "display.height": lambda v, fs: _validate_int("display.height", v, 480, 4096, fs),
    "network.enabled": lambda v, fs: _validate_bool("network.enabled", v, fs),
    "share.windows_dir": lambda v, fs: _validate_str("share.windows_dir", v, fs),
    "boot.verbose": lambda v, fs: _validate_bool("boot.verbose", v, fs),
    "paths.assets": lambda v, fs: _validate_str("paths.assets", v, fs),
    "paths.kdk": lambda v, fs: _validate_str("paths.kdk", v, fs),
    "paths.osk_file": lambda v, fs: _validate_str("paths.osk_file", v, fs),
    # the user's system disk (tools/beringia/disk.py): its VHDX on Windows, and its partition table's GUID in WSL
    "disk.vhdx": lambda v, fs: _validate_str("disk.vhdx", v, fs),
    "disk.uuid": lambda v, fs: _validate_uuid("disk.uuid", v, fs),
    "disk.auto_snapshots": lambda v, fs: _validate_bool("disk.auto_snapshots", v, fs),
    "disk.grow_pending": lambda v, fs: _validate_bool("disk.grow_pending", v, fs),
    # beringia.exe's configuration page (docs/config.md: where each takes effect)
    "display.scale": lambda v, fs: _validate_choice("display.scale", v, ("default", "larger", "space"), fs),
    "display.refresh": lambda v, fs: _validate_int_choice("display.refresh", v, (60, 120, 144), fs),
    "sound.output": lambda v, fs: _validate_str("sound.output", v, fs),
    "sound.input": lambda v, fs: _validate_str("sound.input", v, fs),
    "sound.mic_on_demand": lambda v, fs: _validate_bool("sound.mic_on_demand", v, fs),
    "input.win_as_cmd": lambda v, fs: _validate_bool("input.win_as_cmd", v, fs),
    "input.natural_scroll": lambda v, fs: _validate_bool("input.natural_scroll", v, fs),
    "input.scroll_speed": lambda v, fs: _validate_choice("input.scroll_speed", v, ("slow", "medium", "fast"), fs),
    "startup.autostart": lambda v, fs: _validate_bool("startup.autostart", v, fs),
    "startup.on_close": lambda v, fs: _validate_choice("startup.on_close", v, ("keep", "sleep"), fs),
    # developer mode: the run queue's reader (r0/runq-list.py), which beringia.exe's queue page runs
    "dev.queue": lambda v, fs: _validate_str("dev.queue", v, fs),
}


def resolve_config_path(path=None):
    if path is not None:
        return pathlib.Path(path)
    env_p = os.environ.get("BERINGIA_CONFIG")
    if env_p:
        return pathlib.Path(env_p)
    sudo_user = os.environ.get("SUDO_USER")
    if os.geteuid() == 0 and sudo_user and sudo_user != "root":
        try:
            import pwd
            home = pathlib.Path(pwd.getpwnam(sudo_user).pw_dir)
            return home / ".config" / "beringia" / "config.toml"
        except KeyError:
            pass
    return DEFAULT_CONFIG_PATH


def _merge_and_validate(raw):
    cfg = default_config()
    if not isinstance(raw, dict):
        raise ConfigError("config root must be a TOML table")
    for k, v in raw.items():
        if isinstance(v, dict):
            if k not in cfg or not isinstance(cfg[k], dict):
                raise ConfigError(f"unknown config section: {k!r}")
            for subk, subv in v.items():
                full = f"{k}.{subk}"
                if full not in SCHEMA:
                    raise ConfigError(f"unknown config key: {full!r}")
                cfg[k][subk] = SCHEMA[full](subv, False)
        else:
            if k not in SCHEMA:
                raise ConfigError(f"unknown config key: {k!r}")
            cfg[k] = SCHEMA[k](v, False)
    return cfg


def load_config(path=None):
    p = resolve_config_path(path)
    if not p.exists():
        return default_config()
    try:
        data = tomllib.loads(p.read_text(encoding="utf-8"))
    except tomllib.TOMLDecodeError as e:
        raise ConfigError(f"failed to parse {p}: {e}") from e
    return _merge_and_validate(data)


def _toml_value(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, str):
        return json.dumps(v, ensure_ascii=False)
    raise ConfigError(f"unsupported TOML value type: {type(v).__name__}")


def dump_toml(cfg):
    lines = ["# Beringia user configuration (managed by `beringia config`)", ""]
    top_scalars = [(k, v) for k, v in cfg.items() if not isinstance(v, dict)]
    sections = [(k, v) for k, v in cfg.items() if isinstance(v, dict)]
    for k, v in top_scalars:
        lines.append(f"{k} = {_toml_value(v)}")
    for sec, table in sections:
        lines.append("")
        lines.append(f"[{sec}]")
        for k, v in table.items():
            lines.append(f"{k} = {_toml_value(v)}")
    lines.append("")
    return NL.join(lines)


def save_config(cfg, path=None):
    validated = _merge_and_validate(cfg)
    p = resolve_config_path(path)
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_name(p.name + ".tmp")
    tmp.write_text(dump_toml(validated), encoding="utf-8")
    os.replace(tmp, p)
    return validated


def get_value(key, path=None):
    if key not in SCHEMA:
        raise ConfigError(f"unknown config key: {key!r} (valid keys: {', '.join(sorted(SCHEMA))})")
    cfg = load_config(path)
    parts = key.split(".")
    cur = cfg
    for part in parts:
        cur = cur[part]
    return cur


def set_value(key, val, path=None, from_str=False):
    if key not in SCHEMA:
        raise ConfigError(f"unknown config key: {key!r} (valid keys: {', '.join(sorted(SCHEMA))})")
    parsed = SCHEMA[key](val, from_str)
    cfg = load_config(path)
    parts = key.split(".")
    if len(parts) == 1:
        cfg[parts[0]] = parsed
    else:
        cfg[parts[0]][parts[1]] = parsed
    save_config(cfg, path)
    return parsed


def format_env_exports(cfg):
    """Emit POSIX sh assignments that only fill unset variables (caller env takes precedence)."""
    fb = f"{cfg['display']['width']}x{cfg['display']['height']}"
    mapping = [
        ("BERINGIA_NCPUS", str(cfg["cpus"])),
        ("BERINGIA_DISPLAY_PATH", cfg["display"]["path"]),
        ("BERINGIA_FB", fb),
        ("BERINGIA_NETWORK_ENABLED", "1" if cfg["network"]["enabled"] else "0"),
        ("BERINGIA_BOOT_VERBOSE", "1" if cfg["boot"]["verbose"] else "0"),
    ]
    if cfg["share"]["windows_dir"]:
        mapping.append(("BERINGIA_SHARE_WINDOWS_DIR", cfg["share"]["windows_dir"]))
    if cfg["paths"]["assets"]:
        mapping.append(("BERINGIA_ASSETS", cfg["paths"]["assets"]))
    if cfg["paths"]["kdk"]:
        mapping.append(("BERINGIA_KDK", cfg["paths"]["kdk"]))
    if cfg["paths"]["osk_file"]:
        mapping.append(("BERINGIA_OSK_FILE", cfg["paths"]["osk_file"]))
    if cfg["disk"]["uuid"]:
        mapping.append(("BERINGIA_SYSTEM_UUID", cfg["disk"]["uuid"]))
    if cfg["instance"] != 0:
        mapping.append(("BERINGIA_INSTANCE", str(cfg["instance"])))

    lines = []
    for var, val in mapping:
        q = shlex.quote(val)
        lines.append(f'[ -n "${{{var}+x}}" ] || {var}={q}')
    return NL.join(lines) + NL


def limits(env, cmdline):
    """What this machine allows the configuration, for beringia.exe's configuration page: the memory macOS can have
    without a change to .wslconfig (BERINGIA_CARVE's ranges, as scripts/lib/env.sh reads them, that the WSL kernel's
    command line reserves) and Linux's CPUs (the hosted CPUs are Linux CPUs 1.., docs/adr/0009)."""
    import doctor
    reserved = doctor.memmap_reserved(cmdline)
    carve = 0
    for r in (env.get("BERINGIA_CARVE") or "").replace(",", " ").split():
        try:
            base, size = (int(x, 0) for x in r.split(":"))
        except ValueError:
            continue
        if any(lo <= base and base + size <= hi for lo, hi in reserved):
            carve += size
    return {"carve_gib": carve >> 30, "linux_cpus": os.cpu_count() or 1}


def format_scalar(val):
    if isinstance(val, bool):
        return "true" if val else "false"
    return str(val)


def cmd_config(args):
    cfg_path = getattr(args, "config_path", None)
    try:
        if args.config_cmd == "show":
            cfg = load_config(cfg_path)
            if getattr(args, "json", False):
                print(json.dumps(cfg, indent=2, ensure_ascii=False))
            else:
                sys.stdout.write(dump_toml(cfg))
            return 0
        if args.config_cmd == "get":
            val = get_value(args.key, cfg_path)
            if getattr(args, "json", False):
                print(json.dumps({"key": args.key, "value": val}, ensure_ascii=False))
            else:
                print(format_scalar(val))
            return 0
        if args.config_cmd == "set":
            val = set_value(args.key, args.value, cfg_path, from_str=True)
            if getattr(args, "json", False):
                print(json.dumps({"key": args.key, "value": val}, ensure_ascii=False))
            return 0
        if args.config_cmd == "limits":
            try:
                cmdline = pathlib.Path("/proc/cmdline").read_text()
            except OSError:
                cmdline = ""
            import doctor
            # the carve a run reads: scripts/lib/env.sh's (local.env, the configuration file), as the doctor reads it
            env = doctor.effective_env(cfg_path) or os.environ
            print(json.dumps(limits(env, cmdline)))
            return 0
        if args.config_cmd == "env":
            cfg = load_config(cfg_path)
            sys.stdout.write(format_env_exports(cfg))
            return 0
        raise ConfigError(f"unknown config subcommand: {args.config_cmd!r}")
    except ConfigError as e:
        print(f"beringia config: {e}", file=sys.stderr)
        return 2
