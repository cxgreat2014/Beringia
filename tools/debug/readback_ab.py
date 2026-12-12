#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Compare two display acceptance evidence directories for the read-whole readback A/B.

    python3 -I tools/debug/readback_ab.py --off DIR --on DIR

Each directory is one run's evidence: probe2.log (the phase-B SUMMARY), xcm-perf.log (the
WindowServer XCM PERF lines) and gpud.log (the BUDGET lines). The comparison reports the
probe rate, the display get_bytes mean (weighted by n over the XCM records) and the plain
readback budget mean. A missing file leaves its value None; the command still exits 0.
Standard library only.
"""
import argparse
import pathlib
import re
import sys

_REPO = pathlib.Path(__file__).resolve().parents[2]
if str(_REPO) not in sys.path:
    sys.path.insert(0, str(_REPO))
from tools.debug.rates import parse_gpud, parse_probe

# ... WindowServer: (XnuCpuMetal) XCM PERF get_bytes n=9159 mean=10.310 ms p50<private> ...
_GET_BYTES_RE = re.compile(r"XCM PERF get_bytes n=(\d+) mean=([\d.]+) ms")


def _probe_rate(directory):
    """Frames with a surface per second from the phase-B SUMMARY (probe1.log as a fallback)."""
    for name in ("probe2.log", "probe1.log"):
        path = directory / name
        if not path.is_file():
            continue
        summary = parse_probe(path.read_text(errors="replace"))["summary"]
        if summary and summary["frames"] > 0 and summary["avg_fps"] > 0:
            return (summary["frames"] - summary["idle"]) / (summary["frames"] / summary["avg_fps"])
    return None


def _get_bytes(directory):
    """The n-weighted mean of the display get_bytes records, or None."""
    path = directory / "xcm-perf.log"
    if not path.is_file():
        return None
    pairs = [(int(n), float(mean)) for n, mean in _GET_BYTES_RE.findall(path.read_text(errors="replace"))]
    total = sum(n for n, _ in pairs)
    return sum(n * mean for n, mean in pairs) / total if total else None


def compare(off_dir, on_dir):
    """Two evidence dirs -> {off_rate, on_rate, off_get_bytes_ms, on_get_bytes_ms, off_readback_ms, on_readback_ms,
    off_read_whole, on_read_whole}."""
    def side(directory):
        directory = pathlib.Path(directory)
        path = directory / "gpud.log"
        gpud = parse_gpud(path.read_text(errors="replace")) if path.is_file() else {}
        summary_path = directory / "summary.txt"
        summary_text = summary_path.read_text(errors="replace") if summary_path.is_file() else ""
        switch = re.search(r"^read_whole=([01])", summary_text, re.MULTILINE)
        return (_probe_rate(directory), _get_bytes(directory), gpud.get("readback_ms"),
                int(switch.group(1)) if switch else None)

    off_rate, off_get_bytes, off_readback, off_switch = side(off_dir)
    on_rate, on_get_bytes, on_readback, on_switch = side(on_dir)
    return {
        "off_rate": off_rate,
        "on_rate": on_rate,
        "off_get_bytes_ms": off_get_bytes,
        "on_get_bytes_ms": on_get_bytes,
        "off_readback_ms": off_readback,
        "on_readback_ms": on_readback,
        "off_read_whole": off_switch,
        "on_read_whole": on_switch,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description="compare the read-whole readback A/B evidence")
    parser.add_argument("--off", required=True, type=pathlib.Path, help="evidence with the switch off")
    parser.add_argument("--on", required=True, type=pathlib.Path, help="evidence with /var/tmp/xm2v-read-whole")
    args = parser.parse_args(argv)
    r = compare(args.off, args.on)

    def fmt(value, unit=""):
        return "n/a" if value is None else "%.2f%s" % (value, unit)

    print("probe rate: off %s -> on %s (fps)" % (fmt(r["off_rate"]), fmt(r["on_rate"])))
    print("get_bytes:  off %s -> on %s (ms)" % (fmt(r["off_get_bytes_ms"]), fmt(r["on_get_bytes_ms"])))
    print("readback:   off %s -> on %s (ms)" % (fmt(r["off_readback_ms"]), fmt(r["on_readback_ms"])))

    def state(value):
        return "n/a" if value is None else str(value)

    print("read_whole: off %s -> on %s" % (state(r["off_read_whole"]), state(r["on_read_whole"])))
    if r["off_read_whole"] is not None and r["off_read_whole"] == r["on_read_whole"]:
        print("warning: both sides have the same read_whole state")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
