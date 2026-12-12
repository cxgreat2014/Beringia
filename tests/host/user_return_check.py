#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""user_return_check.py CPU SECONDS: a user process on one Linux CPU that keeps returning to user mode there.

While a hosted CPU's thread is in Linux for a host call, its Linux CPU still holds the foreign kernel's syscall MSRs
and TSC_AUX (native/linux/host/arch/x86_64/world.c, "The lazy MSRs"); Linux's must be back before anything returns to user mode
on that CPU. This process sleeps, wakes and makes a system call every 2 ms, pinned to CPU, and reads its CPU number
the way the vDSO does (sched_getcpu: rdpid, that is TSC_AUX). A wrong number is a TSC_AUX that was not put back.
scripts/run/selftest.sh starts one per CPU of the self-test (BERINGIA_SELFTEST_USER=1). Standard library only."""
import ctypes
import os
import sys
import time


def main():
    cpu, seconds = int(sys.argv[1]), float(sys.argv[2])
    os.sched_setaffinity(0, {cpu})
    libc = ctypes.CDLL(None, use_errno=True)
    end = time.monotonic() + seconds
    n = wrong = 0
    first = None
    while time.monotonic() < end:
        time.sleep(0.002)
        os.getppid()
        got = libc.sched_getcpu()
        n += 1
        if got != cpu:
            wrong += 1
            first = got if first is None else first
    print("user check: cpu %d: %d wakeups, %d wrong CPU numbers%s"
          % (cpu, n, wrong, "" if first is None else " (the first: %d)" % first))
    return 1 if wrong or not n else 0


if __name__ == "__main__":
    sys.exit(main())
