#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Decode the host's VAIL capability bit from the output of tools/debug/vail-probe.bt.

    python3 -I tools/debug/vail_probe.py --log FILE

dxgkrnl receives `is_vail_supported` in its internal-adapter-info reply but keeps only the
LUIDs, the description and `async_msg_enabled` (drivers/hv/dxgkrnl/dxgvmbus.c), so the bit
can only be read by tools/debug/vail-probe.bt while the adapter is recreated. The probe
prints the first four raw words of the reply next to the bits it extracted:

    vail_probe: ret=%d size=%u w0=%08x w1=%08x w2=%08x w3=%08x vail_supported=%d va_backed=%d async_msg=%d hw_sch=%d

`decode` takes the last such line and re-derives the bits from w3 itself
(struct dxgkvmb_command_getinternaladapterinfo_return, byte 12: bit 2 is_vail_supported,
bit 3 hw_sch_enabled, bit 5 va_backed_vm, bit 6 async_msg_enabled; checked with pahole
against the running kernel's BTF). Statuses:

    captured      the reply was read and the printed bits agree with w3
    failed        the call returned ret < 0: the reply buffer is not valid
    short         result_size < 16: the reply does not cover w3
    mismatch      a printed bit disagrees with w3 (the probe's format is wrong)
    no-raw        only an old-style `vail_supported=` line, without raw words
    not-captured  no capture at all (the probe did not see the reply)

Only `captured` yields a value. The CLI prints VAIL_SUPPORTED=0|1|unknown,
VAIL_STATUS=<status> and VAIL_W3=0x%08x|none, and exits 0 for captured, 2 for mismatch,
1 otherwise. Standard library only.
"""
import argparse
import pathlib
import re

_VAIL_RE = re.compile(r"vail_supported=([01])")

_CAPTURE_RE = re.compile(
    r"vail_probe: ret=(?P<ret>-?\d+) size=(?P<size>\d+)"
    r" w0=(?P<w0>[0-9a-fA-F]+) w1=(?P<w1>[0-9a-fA-F]+)"
    r" w2=(?P<w2>[0-9a-fA-F]+) w3=(?P<w3>[0-9a-fA-F]+)"
    r" vail_supported=(?P<vail_supported>\d+) va_backed=(?P<va_backed>\d+)"
    r" async_msg=(?P<async_msg>\d+) hw_sch=(?P<hw_sch>\d+)")

# printed field -> bit of w3 (byte 12 of the reply)
_W3_BITS = (("vail_supported", 2), ("va_backed", 5), ("async_msg", 6), ("hw_sch", 3))

# reply bytes needed to cover w3
_MIN_SIZE = 16


def extract(text):
    """Log text -> 0 or 1 from the first vail_supported= line, else None."""
    match = _VAIL_RE.search(text)
    return int(match.group(1)) if match else None


def decode(text):
    """Probe output -> {"status", "vail_supported", "w3"}; see the module docstring."""
    captures = list(_CAPTURE_RE.finditer(text))
    if not captures:
        status = "no-raw" if _VAIL_RE.search(text) else "not-captured"
        return {"status": status, "vail_supported": None, "w3": None}
    last = captures[-1]
    if int(last["ret"]) < 0:
        return {"status": "failed", "vail_supported": None, "w3": None}
    if int(last["size"]) < _MIN_SIZE:
        return {"status": "short", "vail_supported": None, "w3": None}
    w3 = int(last["w3"], 16)
    for name, bit in _W3_BITS:
        if int(last[name]) != (w3 >> bit) & 1:
            return {"status": "mismatch", "vail_supported": None, "w3": w3}
    return {"status": "captured", "vail_supported": (w3 >> 2) & 1, "w3": w3}


def main(argv=None):
    parser = argparse.ArgumentParser(description="decode the VAIL capability bit from vail-probe.bt output")
    parser.add_argument("--log", required=True, type=pathlib.Path)
    args = parser.parse_args(argv)
    result = decode(args.log.read_text(errors="replace"))
    value, w3 = result["vail_supported"], result["w3"]
    print("VAIL_SUPPORTED=%s" % ("unknown" if value is None else value))
    print("VAIL_STATUS=%s" % result["status"])
    print("VAIL_W3=%s" % ("none" if w3 is None else "0x%08x" % w3))
    return {"captured": 0, "mismatch": 2}.get(result["status"], 1)


if __name__ == "__main__":
    raise SystemExit(main())
