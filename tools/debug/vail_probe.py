#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Extract the host's VAIL capability bit from a saved kernel log.

    python3 -I tools/debug/vail_probe.py --log FILE

dxgkrnl receives `is_vail_supported` in its internal-adapter-info answer but stores only
four other fields (drivers/hv/dxgkrnl/dxgvmbus.c). A probe build that logs the bit emits a
line containing `vail_supported=0` or `vail_supported=1`; this tool reads that line and
prints `VAIL_SUPPORTED=0|1|unknown`. Standard library only.
"""
import argparse
import pathlib
import re

_VAIL_RE = re.compile(r"vail_supported=([01])")


def extract(text):
    """Log text -> 0 or 1 from the first vail_supported= line, else None."""
    match = _VAIL_RE.search(text)
    return int(match.group(1)) if match else None


def main(argv=None):
    parser = argparse.ArgumentParser(description="read the VAIL capability bit from a kernel log")
    parser.add_argument("--log", required=True, type=pathlib.Path)
    args = parser.parse_args(argv)
    value = extract(args.log.read_text(errors="replace"))
    print("VAIL_SUPPORTED=%s" % ("unknown" if value is None else value))
    return 0 if value is not None else 1


if __name__ == "__main__":
    raise SystemExit(main())
