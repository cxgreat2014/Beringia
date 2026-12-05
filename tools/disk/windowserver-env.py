#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Set environment variables on the WindowServer launchd job in a mounted system image.

    windowserver-env.py KEY=VALUE... MOUNTPOINT        (run as root, like the other image tools)

The CPU Metal bundle reads XNU_CPU_METAL_PERF at load (gpu/cpu-metal/src/bundle/
XnuCpuMetalPlugin.mm) and, when set, logs its latency histograms through os_log every
15 s. WindowServer starts long before ssh, so the variable has to be in its launchd job
rather than in a later launchctl setenv. The job's plist is found by its standard path
and, failing that, by scanning the two launchd directories for its Label.
"""
import os
import pathlib
import plistlib
import sys

LABEL = "com.apple.WindowServer"
DIRS = ("System/Library/LaunchDaemons", "System/Library/LaunchAgents")


def find_windowserver_plist(mount):
    mount = pathlib.Path(mount)
    checked = []
    for relative in DIRS:
        path = mount / relative / (LABEL + ".plist")
        checked.append(str(path))
        if path.is_file():
            return path
    for relative in DIRS:
        directory = mount / relative
        checked.append(str(directory))
        if not directory.is_dir():
            continue
        for path in sorted(directory.glob("*.plist")):
            try:
                data = plistlib.loads(path.read_bytes())
            except Exception:
                continue
            if isinstance(data, dict) and data.get("Label") == LABEL:
                return path
    raise SystemExit("windowserver-env: no %s job under %s" % (LABEL, ", ".join(checked)))


def set_env(plist_path, values):
    path = pathlib.Path(plist_path)
    raw = path.read_bytes()
    data = plistlib.loads(raw)
    env = dict(data.get("EnvironmentVariables") or {})
    changed = []
    for key, value in values.items():
        if env.get(key) != value:
            env[key] = value
            changed.append(key)
    if not changed:
        return False
    data["EnvironmentVariables"] = env
    fmt = plistlib.FMT_BINARY if raw.startswith(b"bplist00") else plistlib.FMT_XML
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_bytes(plistlib.dumps(data, fmt=fmt))
    os.replace(tmp, path)
    for key in changed:
        print("windowserver-env: %s: %s=%s" % (path, key, env[key]))
    return True


def main(argv=None):
    argv = list(sys.argv[1:] if argv is None else argv)
    if len(argv) < 2:
        sys.exit("usage: windowserver-env.py KEY=VALUE... MOUNTPOINT")
    mount, pairs = argv[-1], argv[:-1]
    values = {}
    for pair in pairs:
        key, sep, value = pair.partition("=")
        if not sep or not key:
            sys.exit("windowserver-env: bad assignment %r" % pair)
        values[key] = value
    set_env(find_windowserver_plist(pathlib.Path(mount)), values)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
