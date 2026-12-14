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
(the window shows a dash), never guessed. "cores" is each hosted CPU's load from the Linux side (Cores); empty when
it cannot be read.
"""
import json
import pathlib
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


class Cores:
    """Per-core load in %, one value per hosted CPU. Each hosted CPU is a Linux thread on its own Linux CPU, from
    beringia_host's linux_cpu= for ncpus= (native/linux/host/cpu.c:112-114), and the thread sleeps while XNU idles
    (bh_idle, cpu.c:955; idle_poll_us is 0, so no poll first): that Linux CPU's busy share between two readings of
    /proc/stat is the core's load. [] when there is no earlier reading or no run of this instance."""

    def __init__(self, instance, stat="/proc/stat", modules="/sys/module"):
        self.stat = pathlib.Path(stat)
        self.params = pathlib.Path(modules) / f"beringia_host{instance or ''}" / "parameters"
        self.prev = None

    def _placement(self):
        try:
            first = int((self.params / "linux_cpu").read_text())
            count = int((self.params / "ncpus").read_text())
        except (OSError, ValueError):
            return None
        return range(first, first + count)

    def _times(self, cpus):
        want = {f"cpu{n}" for n in cpus}
        out = {}
        try:
            for line in self.stat.read_text().splitlines():
                f = line.split()
                if f and f[0] in want:
                    v = [int(x) for x in f[1:9]]        # user nice system idle iowait irq softirq steal
                    out[f[0]] = (sum(v), v[3] + v[4])   # guest time is in user already
        except (OSError, ValueError):
            return None
        return [out.get(f"cpu{n}") for n in cpus]

    def sample(self):
        cpus = self._placement()
        now = self._times(cpus) if cpus else None
        prev, self.prev = self.prev, (cpus, now)
        if not now or None in now or not prev or prev[0] != cpus or not prev[1] or None in prev[1]:
            return []
        out = []
        for (t1, i1), (t0, i0) in zip(now, prev[1]):
            dt = t1 - t0
            out.append(round(100.0 * (dt - (i1 - i0)) / dt, 1) if dt > 0 else 0.0)
        return out


def run(beringia, instance):
    """Streams samples until the session ends (macOS stops, or the caller is killed); exit status 0 if any came."""
    cmd = [sys.executable, "-I", beringia, "-i", str(instance), "exec", "-n", "--", "/bin/zsh", "-f", "-c", GUEST]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, bufsize=1)
    state, cores, any_sample = State(), Cores(instance), False
    assert proc.stdout is not None
    try:
        for line in proc.stdout:
            sample = state.feed(line.rstrip("\n"))
            if sample is not None:
                any_sample = True
                sample["cores"] = cores.sample()
                print(json.dumps(sample), flush=True)
    except (BrokenPipeError, KeyboardInterrupt):
        pass
    finally:
        proc.kill()
    return 0 if any_sample else 1
