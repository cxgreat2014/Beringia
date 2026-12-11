#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""spinsum.py: where the CPU time of a spindump report went (heavy format, as `spindump -i TRACE -o REPORT` writes it).

    spinsum.py REPORT [--kernel KERNEL_UNSTRIPPED] [--top N] [--proc NAME]

A sample is counted where it was taken (self time): the count of a frame less the counts of its children. Kernel
frames are the ones spindump marks with *. Prints the processes by samples with their kernel share, the kernel's self
time by function, the way into the kernel (the first two kernel frames under the user frames) and the user self time
by binary. With --proc, the same for one process name only.
"""
import argparse
import bisect
import collections
import re
import subprocess
import sys

ap = argparse.ArgumentParser()
ap.add_argument("report")
ap.add_argument("--kernel")
ap.add_argument("--nm", default="/usr/lib/llvm-21/bin/llvm-nm")
ap.add_argument("--top", type=int, default=40)
ap.add_argument("--proc")
a = ap.parse_args()

syms, addrs = [], []
if a.kernel:
    for line in subprocess.run([a.nm, "--defined-only", a.kernel], capture_output=True, text=True, check=True).stdout.splitlines():
        p = line.split()
        # t: text; s: the other sections, where the assembly routines are (bzero, bcopy, memmove)
        if len(p) >= 3 and p[1].lower() in "ts":
            syms.append((int(p[0], 16), p[2]))
    syms.sort()
    addrs = [s[0] for s in syms]


def ksym(addr):
    if addr >= 0xffffff8000000000 and addrs:
        i = bisect.bisect_right(addrs, addr) - 1
        if i >= 0 and addr - addrs[i] < 0x40000:
            return syms[i][1]
    if 0xffffff7f00000000 <= addr < 0xffffff8000000000:
        return "kext@%#x" % (addr & ~0xfff)
    return "%#x" % addr


FRAME = re.compile(r"^( *)(\*?)(\d+) +(.*)$")
ADDR = re.compile(r"\[(0x[0-9a-f]+)\]")
BIN = re.compile(r"\(([^()]+?) \+ \d+\) \[0x")

proc = None
per_proc = collections.defaultdict(lambda: [0, 0])      # name -> [user self, kernel self]
kself = collections.Counter()
kentry = collections.Counter()
uself = collections.Counter()
ufunc = collections.Counter()
stack = []      # [col, count, childsum, kernel?, key, entry key]


def close(upto):
    while stack and stack[-1][0] >= upto:
        col, count, childsum, kern, key, entry = stack.pop()
        self_ = count - childsum
        if self_ <= 0 or proc is None or (a.proc and proc != a.proc):
            continue
        per_proc[proc][1 if kern else 0] += self_
        if kern:
            kself[key] += self_
            kentry[entry] += self_
        else:
            uself[key[0]] += self_
            ufunc[key] += self_


with open(a.report, errors="replace") as f:
    for line in f:
        if line.startswith("Process:"):
            close(0)
            proc = line.split(None, 1)[1].rsplit(" [", 1)[0].strip()
            continue
        m = FRAME.match(line)
        if not m or not line.startswith("  "):
            if line.strip() == "" or line.startswith("  Thread") or line.startswith("  Binary Images"):
                close(0)
            continue
        col = len(m.group(1)) + len(m.group(2))
        count = int(m.group(3))
        kern = m.group(2) == "*"
        rest = m.group(4)
        close(col)
        if stack:
            stack[-1][2] += count
        if kern:
            am = ADDR.search(rest)
            key = ksym(int(am.group(1), 16)) if am else rest[:40]
            if stack and stack[-1][3]:
                parent_entry = stack[-1][5]
                entry = parent_entry if parent_entry.count(" > ") >= 2 else parent_entry + " > " + key
            else:
                entry = key
        else:
            bm = BIN.search(rest)
            key = (bm.group(1) if bm else "?", rest.split(" + ")[0].split(" (")[0][:70])
            entry = None
        stack.append([col, count, 0, kern, key, entry])
close(0)

total = sum(u + k for u, k in per_proc.values())
ktotal = sum(k for _, k in per_proc.values())
print("samples %d (1 per ms on a CPU): kernel %d (%.1f%%), user %d" % (total, ktotal, 100.0 * ktotal / max(total, 1), total - ktotal))
print("\n== processes by samples: total, kernel share")
merged = collections.defaultdict(lambda: [0, 0])
for name, (u, k) in per_proc.items():
    merged[name][0] += u
    merged[name][1] += k
for name, (u, k) in sorted(merged.items(), key=lambda kv: -(kv[1][0] + kv[1][1]))[:a.top]:
    print("%7d  %5.1f%%  kernel %3.0f%%  %s" % (u + k, 100.0 * (u + k) / total, 100.0 * k / (u + k), name))
print("\n== kernel self time by function")
for key, n in kself.most_common(a.top):
    print("%7d  %5.1f%%  %s" % (n, 100.0 * n / max(ktotal, 1), key))
print("\n== the way into the kernel (first kernel frames), self samples below it")
for key, n in kentry.most_common(a.top):
    print("%7d  %5.1f%%  %s" % (n, 100.0 * n / max(ktotal, 1), key))
print("\n== user self time by binary")
for key, n in uself.most_common(25):
    print("%7d  %5.1f%%  %s" % (n, 100.0 * n / max(total - ktotal, 1), key))
print("\n== user self time by function")
for key, n in ufunc.most_common(25):
    print("%7d  %5.1f%%  %s  %s" % (n, 100.0 * n / max(total - ktotal, 1), key[0], key[1]))
