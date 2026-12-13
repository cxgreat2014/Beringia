#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""stats.py: `beringia stats --json`, macOS's processor and memory, one JSON line a second (beringia.exe's cards).

One console-channel session runs GUEST in macOS: iostat and vm_stat stream a line a second (one process each, started
once: a process start costs this macOS some 30 ms of CPU, docs/research/2026-12-12-boot-record.md) and sysctl runs
every 5 s for the memory pressure level and the swap in use. Each line comes back tagged (I, V, S) and State turns
them into the sample:

    {"cpu_user": 14.0, "cpu_system": 9.0, "cores": [], "mem_used": …, "mem_app": …, "mem_wired": …,
     "mem_compressed": …, "mem_cached": …, "swap_used": …, "pressure": "normal"}

Memory as Activity Monitor counts it: App = anonymous less purgeable, Wired, Compressed = the pages the compressor
occupies, Cached files = file-backed and purgeable, Used = App + Wired + Compressed. A value no line gave is left out
(the window shows a dash), never guessed. Per-core load is not in it yet (the host module's per-CPU counters are not
exported; plan G2.3): "cores" is empty.
"""
import json
import re
import subprocess
import sys

GUEST = r"""
/usr/sbin/iostat -n 0 -w 1 | /usr/bin/awk '{ print "I " $0; fflush() }' &
/usr/bin/vm_stat 1 | /usr/bin/awk '{ print "V " $0; fflush() }' &
while :; do
  /usr/sbin/sysctl kern.memorystatus_vm_pressure_level vm.swapusage | /usr/bin/awk '{ print "S " $0; fflush() }'
  sleep 5
done
"""

PRESSURE = {1: "normal", 2: "warn", 4: "critical"}


class State:
    def __init__(self):
        self.io_cols = None
        self.io_rows = 0
        self.page = None
        self.vm_cols = None
        self.vm = None
        self.pressure = None
        self.swap = None

    def memory(self):
        out = {}
        if self.vm and self.page:
            v, p = self.vm, self.page
            get = lambda k: v.get(k)  # noqa: E731
            if None not in (get("anonymous"), get("prgable")):
                out["mem_app"] = (v["anonymous"] - v["prgable"]) * p
            if get("wired") is not None:
                out["mem_wired"] = v["wired"] * p
            if get("cmprssor") is not None:
                out["mem_compressed"] = v["cmprssor"] * p
            if None not in (get("file-backed"), get("prgable")):
                out["mem_cached"] = (v["file-backed"] + v["prgable"]) * p
            if all(k in out for k in ("mem_app", "mem_wired", "mem_compressed")):
                out["mem_used"] = out["mem_app"] + out["mem_wired"] + out["mem_compressed"]
        if self.pressure is not None:
            out["pressure"] = self.pressure
        if self.swap is not None:
            out["swap_used"] = self.swap
        return out

    def feed(self, line):
        """One tagged line; the sample when the line completes one (an iostat row), else None."""
        tag, _, rest = line.partition(" ")
        if tag == "I":
            toks = rest.split()
            if "us" in toks and "sy" in toks:
                self.io_cols = toks
                self.io_rows = 0
                return None
            if not self.io_cols or not toks or not all(re.fullmatch(r"[\d.]+", t) for t in toks):
                return None
            self.io_rows += 1
            if self.io_rows == 1:
                return None  # iostat's first row is the average since boot
            row = dict(zip(self.io_cols, toks))
            sample = {"cpu_user": float(row["us"]), "cpu_system": float(row["sy"]), "cores": []}
            sample.update(self.memory())
            return sample
        if tag == "V":
            m = re.search(r"page size of (\d+) bytes", rest)
            if m:
                self.page = int(m.group(1))
                return None
            toks = rest.split()
            if "free" in toks and "wired" in toks:
                self.vm_cols = toks
                return None
            if self.vm_cols and toks and all(t.isdigit() for t in toks) and len(toks) == len(self.vm_cols):
                self.vm = dict(zip(self.vm_cols, (int(t) for t in toks)))
            return None
        if tag == "S":
            m = re.match(r"kern\.memorystatus_vm_pressure_level:\s*(\d+)", rest)
            if m:
                self.pressure = PRESSURE.get(int(m.group(1)), "normal")
            m = re.search(r"used = ([\d.]+)([KMG])", rest)
            if rest.startswith("vm.swapusage") and m:
                self.swap = int(float(m.group(1)) * {"K": 1 << 10, "M": 1 << 20, "G": 1 << 30}[m.group(2)])
        return None


def run(beringia, instance):
    """Streams samples until the session ends (macOS stops, or the caller is killed); exit status 0 if any came."""
    cmd = [sys.executable, "-I", beringia, "-i", str(instance), "exec", "-n", "--", "/bin/zsh", "-f", "-c", GUEST]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, bufsize=1)
    state, any_sample = State(), False
    assert proc.stdout is not None
    try:
        for line in proc.stdout:
            sample = state.feed(line.rstrip("\n"))
            if sample is not None:
                any_sample = True
                print(json.dumps(sample), flush=True)
    except (BrokenPipeError, KeyboardInterrupt):
        pass
    finally:
        proc.kill()
    return 0 if any_sample else 1
