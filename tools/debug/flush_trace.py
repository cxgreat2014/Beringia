#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Summarize the XnuCpuMetal per-command-buffer IOSurface flush trace.

    python3 -I tools/debug/flush_trace.py FILE

The plugin prints one line per IOSurface flushed at a command buffer's completion when
XNU_CPU_METAL_FLUSH_TRACE is set:

    XCM FLUSH cb=0x7f1a sid=0x2a bytes=4096000

Summary keys: flushes, bytes (the summed surface sizes), by_sid (surface id -> flushes)
and per_cb (command-buffer token -> flushes). Streaming; standard library only.
"""
import argparse
import pathlib
import re

_FLUSH_RE = re.compile(r"XCM FLUSH cb=(\S+) sid=0x([0-9a-fA-F]+) bytes=(\d+)")


def summary(path):
    """Trace file -> {"flushes", "bytes", "by_sid", "per_cb"}."""
    flushes = total = 0
    by_sid = {}
    per_cb = {}
    with open(path, "r", encoding="utf-8", errors="replace") as f:
        for line in f:
            match = _FLUSH_RE.search(line)
            if not match:
                continue
            cb, sid, nbytes = int(match.group(1), 16), int(match.group(2), 16), int(match.group(3))
            flushes += 1
            total += nbytes
            by_sid[sid] = by_sid.get(sid, 0) + 1
            per_cb[cb] = per_cb.get(cb, 0) + 1
    return {"flushes": flushes, "bytes": total, "by_sid": by_sid, "per_cb": per_cb}


def main(argv=None):
    parser = argparse.ArgumentParser(description="summarize the IOSurface flush trace")
    parser.add_argument("file", type=pathlib.Path)
    args = parser.parse_args(argv)
    s = summary(args.file)
    print("flushes: %d over %d bytes; %d surfaces; %d command buffers"
          % (s["flushes"], s["bytes"], len(s["by_sid"]), len(s["per_cb"])))
    for sid, count in sorted(s["by_sid"].items(), key=lambda kv: -kv[1])[:10]:
        print("  sid=0x%x flushes=%d" % (sid, count))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
