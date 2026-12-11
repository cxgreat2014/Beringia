#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/perf/ktsum.py: a boot second by second from a kernel trace file.

The file is the chunked format `ktrace dump` writes: a header chunk (tag 0x55aa0300, the timebase first), then
chunks; the events are in the ones with tag 0x1e00, 64-byte records after an 8-byte time. The trace built here has two
CPUs: CPU 0 idles, runs one thread of a process that execs half way, and idles again; CPU 1 idles throughout.
"""
import os
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(os.path.dirname(HERE)), "tools", "perf", "ktsum.py")

SCHED, IDLE = 0x01400000, 0x01400024
NEWTHREAD, EXEC, S_NEWTHREAD, S_EXEC = 0x07000004, 0x07000008, 0x07010004, 0x07010008
DK_READ, DK_READ_DONE = 0x03020000 | (2 << 2), 0x03020000 | (3 << 2)


def chunk(tag, data):
    return struct.pack("<IHHQ", tag, 1, 0, len(data)) + data + b"\0" * (-len(data) % 8)


def ev(seconds, did, cpu, tid, a1=0, a2=0, a3=0, a4=0):
    return struct.pack("<QQQQQQIIQ", int(seconds * 1e9), a1, a2, a3, a4, tid, did, cpu, 0)


def name(s):
    return struct.unpack("<QQQQ", s.encode().ljust(32, b"\0"))


def trace(events, extra=b""):
    header = struct.pack("<IHHQ", 0x55aa0300, 1, 0, 40) + struct.pack("<II", 1, 1) + b"\0" * 32
    return header + extra + chunk(0x1e00, struct.pack("<Q", 0) + b"".join(events))


EVENTS = [
    ev(0.5, IDLE | 1, 0, 10),
    ev(0.5, IDLE | 1, 1, 11),
    ev(0.9, NEWTHREAD, 1, 1, a1=100, a2=5),
    ev(0.9, S_NEWTHREAD, 1, 1, *name("launchd")),
    ev(1.0, SCHED, 0, 10, a2=100),
    ev(1.2, DK_READ, 0, 100, a1=0xabc, a4=4096),
    ev(1.201, DK_READ_DONE, 1, 11, a1=0xabc),
    ev(1.25, EXEC, 0, 100, a1=5),
    ev(1.25, S_EXEC, 0, 100, *name("sleep")),
    ev(1.5, SCHED, 0, 100, a2=10),
    ev(2.0, SCHED, 1, 11, a2=11),
]


class Ktsum(unittest.TestCase):
    def run_tool(self, data, *args):
        with tempfile.NamedTemporaryFile(suffix=".ktrace") as f:
            f.write(data)
            f.flush()
            return subprocess.run([sys.executable, "-I", TOOL, f.name, *args], capture_output=True, text=True)

    def test_cpu_time_goes_to_the_program_that_ran_and_the_idle_threads_are_idle(self):
        r = self.run_tool(trace(EVENTS))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("11 events, 0.500 s to 2.000 s", r.stdout)
        self.assertIn("2 CPUs; 1 threads made, 1 execs, 1 process names", r.stdout)
        self.assertIn("0.5 s busy, 2.5 s idle", r.stdout)
        # the quarter second before the exec is the old program's, the one after it the new one's
        self.assertRegex(r.stdout, r"250 ms +50\.0% +execs +0 +launchd")
        self.assertRegex(r.stdout, r"250 ms +50\.0% +execs +1 +sleep")

    def test_a_second_of_the_boot(self):
        r = self.run_tool(trace(EVENTS))
        line = next(l for l in r.stdout.splitlines() if l.startswith("  1 s"))
        self.assertIn("busy  25.0%", line)
        self.assertIn("exec   1", line)
        self.assertIn("rd    0.0 MB (   1)", line)
        self.assertIn("launchd 250, sleep 250", line)

    def test_the_disk_request_is_its_issuers_and_has_a_latency(self):
        r = self.run_tool(trace(EVENTS))
        self.assertRegex(r.stdout, r"0\.0 MB \( +1\) +0\.0 MB \( +0\) +launchd")
        self.assertIn("1 requests, mean 1.00", r.stdout)

    def test_marks_cut_the_boot_into_stretches(self):
        r = self.run_tool(trace(EVENTS), "--marks", "exec=1.25")
        self.assertRegex(r.stdout, r"start -> exec: 0\.75 s, busy 16\.7%, 0 execs")
        self.assertRegex(r.stdout, r"exec -> end: 0\.75 s, busy 16\.7%, 1 execs")

    def test_other_chunks_are_skipped_and_another_file_is_refused(self):
        r = self.run_tool(trace(EVENTS, extra=chunk(0x8002, b"x" * 13)))
        self.assertIn("11 events", r.stdout)
        r = self.run_tool(b"\0" * 64)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("not a chunked trace file", r.stderr)


if __name__ == "__main__":
    unittest.main()
