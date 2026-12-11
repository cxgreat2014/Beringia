#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""ktsum.py: a boot second by second, from a kernel trace file (`ktrace dump`, the chunked format: file header
0x55aa0300, events in the chunks with tag 0x1e00, 64-byte kd_buf records after an 8-byte time).

    ktsum.py TRACE [--marks NAME=SECONDS,...] [--top N]

Needs the scheduler's events (class 1 subclass 0x40), the trace's own thread and exec records (class 7, always there),
and for the I/O part the disk's (class 3 subclass 2). Time is XNU's mach_absolute_time in seconds, as in
tools/perf/boot-timeline.py. CPU time is what the scheduler's switches say (MACH_SCHED, MACH_STACK_HANDOFF: the thread
in arg5 leaves the CPU, the one in arg2 takes it); a CPU's idle thread is the one that logs MACH_IDLE.
"""
import argparse
import collections
import struct
import sys

import mmap

ap = argparse.ArgumentParser()
ap.add_argument("trace")
ap.add_argument("--marks", default="")
ap.add_argument("--top", type=int, default=40)
a = ap.parse_args()

REC = struct.Struct("<QQQQQQIIQ")
SCHED, HANDOFF, IDLE = 0x01400000, 0x01400008, 0x01400024
NEWTHREAD, EXEC, S_NEWTHREAD, S_EXEC = 0x07000004, 0x07000008, 0x07010004, 0x07010008
WANT = {0x0140, 0x0700, 0x0701, 0x0302, 0x0401}

f = open(a.trace, "rb")
mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
tag, _, _, ln = struct.unpack_from("<IHHQ", mm, 0)
if tag != 0x55aa0300:
    sys.exit("not a chunked trace file (tag %#x)" % tag)
numer, denom = struct.unpack_from("<II", mm, 16)
scale = numer / denom / 1e9
chunks = []
off = 16 + ((ln + 7) & ~7)
while off + 16 <= len(mm):
    tag, _, _, ln = struct.unpack_from("<IHHQ", mm, off)
    if tag == 0x1e00 and ln >= 8 + 64:
        chunks.append((off + 24, (ln - 8) // 64))
    off += 16 + ((ln + 7) & ~7)


def events():
    view = memoryview(mm)
    for start, n in chunks:
        yield from REC.iter_unpack(view[start:start + n * 64])


# pass 1: the span, the classes, the idle threads, the order
classes = collections.Counter()
idle_tids = set()
n_events = disorder = 0
first_ts = last_ts = None
for ts, a1, a2, a3, a4, tid, did, cpu, _ in events():
    n_events += 1
    if first_ts is None:
        first_ts = ts
    if last_ts is not None and ts < last_ts:
        disorder += 1
    else:
        last_ts = ts
    classes[did >> 16] += 1
    if did & ~3 == IDLE:
        idle_tids.add(tid)
t_first, t_last = first_ts * scale, last_ts * scale
print("%d events, %.3f s to %.3f s (%.0f events/s); %d out of time order" % (n_events, t_first, t_last, n_events / (t_last - t_first), disorder))
for i, c in classes.most_common(12):
    print("  class %#04x subclass %#04x: %8d events (%.0f/s)" % (i >> 8, i & 0xff, c, c / (t_last - t_first)))


def text(a1, a2, a3, a4):
    return struct.pack("<QQQQ", a1, a2, a3, a4).split(b"\0")[0].decode("latin-1")


tid_pid = {}
pid_name = {0: "kernel_task"}

nbins = int(t_last) + 2
cpu_bin = [collections.Counter() for _ in range(nbins)]      # second -> name -> ns
cpu_tot = collections.Counter()
cpu_pid = collections.Counter()
execs_bin = [0] * nbins
threads_bin = [0] * nbins
exec_names = collections.Counter()
exec_log = []
io_bin = [[0, 0, 0, 0] for _ in range(nbins)]       # read bytes, write bytes, reads, writes
io_proc = collections.defaultdict(lambda: [0, 0, 0, 0])
io_open = {}
io_lat = []
on_cpu = {}     # cpu -> (tid, since)
pending_new = {}        # creating tid -> pid of the thread just made


def name_of(tid):
    if tid in idle_tids:
        return "(idle)"
    return pid_name.get(tid_pid.get(tid, 0), "pid %d" % tid_pid.get(tid, 0))


marks = [("start", t_first)] + [(m.split("=")[0], float(m.split("=")[1])) for m in a.marks.split(",") if m] + [("end", t_last)]
stretches = [(int(round(t0 / scale)), int(round(t1 / scale)), collections.Counter()) for (_, t0), (_, t1) in zip(marks, marks[1:])]
reads = []      # (time, bytes)


def charge(tid, t0, t1):
    if t1 <= t0:
        return
    n = name_of(tid)
    for lo, hi, acc in stretches:
        if t0 < hi and t1 > lo:
            acc[n] += min(t1, hi) - max(t0, lo)
    cpu_tot[n] += t1 - t0
    if tid not in idle_tids:
        cpu_pid[tid_pid.get(tid, 0)] += t1 - t0
    b0, b1 = int(t0 * scale), int(t1 * scale)
    if b0 == b1:
        cpu_bin[b0][n] += t1 - t0
    else:
        for b in range(b0, b1 + 1):
            lo, hi = max(t0, b / scale), min(t1, (b + 1) / scale)
            if hi > lo:
                cpu_bin[b][n] += hi - lo


for ts, a1, a2, a3, a4, tid, did, cpu, _ in events():
    if did >> 16 not in WANT:
        continue
    c = did & ~3
    if c == SCHED or c == HANDOFF:
        cur = on_cpu.get(cpu)
        if cur:
            charge(cur[0], cur[1], ts)
        else:
            charge(tid, first_ts, ts)
        on_cpu[cpu] = (a2, ts)
    elif c == NEWTHREAD:
        tid_pid[a1] = a2
        pending_new[tid] = a2
        threads_bin[int(ts * scale)] += 1
    elif c == S_NEWTHREAD:
        pid = pending_new.pop(tid, None)
        if pid is not None and pid not in pid_name:
            pid_name[pid] = text(a1, a2, a3, a4)
    elif c == EXEC:
        tid_pid[tid] = a1
        pending_new[("exec", tid)] = a1
        execs_bin[int(ts * scale)] += 1
    elif c == S_EXEC:
        pid = pending_new.pop(("exec", tid), tid_pid.get(tid))
        cur = on_cpu.get(cpu)
        if cur and cur[0] == tid:       # what the thread did before the exec belongs to the program it was
            charge(tid, cur[1], ts)
            on_cpu[cpu] = (tid, ts)
        if pid is not None:
            n = text(a1, a2, a3, a4)
            pid_name[pid] = n
            exec_names[n] += 1
            exec_log.append((ts * scale, pid, n))
    elif did >> 16 == 0x0302:
        flags = (c & 0xffff) >> 2
        if flags & 1:        # done
            st = io_open.pop(a1, None)
            if st:
                io_lat.append((ts - st[0]) * scale * 1e3)
        else:
            io_open[a1] = (ts, a4)
            b = io_bin[int(ts * scale)]
            n = name_of(tid)
            if flags & 2:
                b[0] += a4; b[2] += 1; io_proc[n][0] += a4; io_proc[n][2] += 1
                reads.append((ts, a4))
            else:
                b[1] += a4; b[3] += 1; io_proc[n][1] += a4; io_proc[n][3] += 1
for cpu, cur in on_cpu.items():
    charge(cur[0], cur[1], last_ts)

ncpu = len(on_cpu)
print("\n%d CPUs; %d threads made, %d execs, %d process names" % (ncpu, sum(threads_bin), sum(execs_bin), len(exec_names)))
print("\n== second by second: busy share of the CPUs, execs, threads made, disk MB read/written (requests), the five busiest")
for b in range(int(t_first), nbins):
    tot = sum(cpu_bin[b].values())
    if not tot:
        continue
    idle = cpu_bin[b].get("(idle)", 0)
    top = [(n, v) for n, v in cpu_bin[b].most_common(7) if n != "(idle)"][:5]
    print("%3d s  busy %5.1f%%  exec %3d  thr %4d  rd %6.1f MB (%4d)  wr %5.1f MB (%4d) | %s" % (
        b, 100.0 * (tot - idle) / tot, execs_bin[b], threads_bin[b], io_bin[b][0] / 1e6, io_bin[b][2], io_bin[b][1] / 1e6, io_bin[b][3],
        ", ".join("%s %.0f" % (n[:18], v * scale * 1e3) for n, v in top)))
busy = sum(v for n, v in cpu_tot.items() if n != "(idle)")
print("\n== CPU time by process name over the trace: %.1f s busy, %.1f s idle" % (busy * scale, cpu_tot.get("(idle)", 0) * scale))
for n, v in cpu_tot.most_common(a.top + 1):
    if n != "(idle)":
        print("%8.0f ms  %5.1f%%  execs %4d  %s" % (v * scale * 1e3, 100.0 * v / busy, exec_names.get(n, 0), n))
print("\n== programs by the number of execs")
for n, c in exec_names.most_common(25):
    print("%5d  %8.0f ms  %s" % (c, cpu_tot.get(n, 0) * scale * 1e3, n))
print("\n== between the marks: seconds, busy share, execs, MB read, the eight busiest (ms)")
for ((n0, t0), (n1, t1)), (lo, hi, acc) in zip(zip(marks, marks[1:]), stretches):
    tot = sum(acc.values()) or 1
    idle = acc.get("(idle)", 0)
    ex = sum(1 for t, _, _ in exec_log if t0 <= t < t1)
    rd = sum(size for t, size in reads if lo <= t < hi) / 1e6
    print("%s -> %s: %.2f s, busy %.1f%%, %d execs, %.0f MB read | %s" % (
        n0, n1, t1 - t0, 100.0 * (tot - idle) / tot, ex, rd,
        ", ".join("%s %.0f" % (n[:18], v * scale * 1e3) for n, v in acc.most_common(9) if n != "(idle)")))
print("\n== disk requests by the process whose thread issued them: MB read (requests), MB written (requests)")
for n, v in sorted(io_proc.items(), key=lambda kv: -(kv[1][0] + kv[1][1]))[:25]:
    print("%8.1f MB (%5d)  %7.1f MB (%5d)  %s" % (v[0] / 1e6, v[2], v[1] / 1e6, v[3], n))
if io_lat:
    lat = sorted(io_lat)
    pct = lambda q: lat[min(len(lat) - 1, int(q * len(lat)))]
    print("\n== disk request latency, ms: %d requests, mean %.2f, p50 %.2f, p90 %.2f, p99 %.2f, max %.1f" % (
        len(lat), sum(lat) / len(lat), pct(0.5), pct(0.9), pct(0.99), lat[-1]))
