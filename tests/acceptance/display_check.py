#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Display acceptance checker: turn one run's evidence directory into PASS or PENDING reasons.

    python3 -I tests/acceptance/display_check.py --evidence DIR [--json]

The run has two capture-probe phases: phase A (probe1.log) and phase B (probe2.log, after the TCC
daemon restart and the second agent start). Both phases must satisfy every rule; phase B's
summary.txt must carry tccd_restarted=1 (the run restarts tccd by process and records whether the
pid changed), falling back to the old tccd-restart.log heuristic when the marker is absent; and
the run's window events must be recorded in redwindow.log (authoritative when present, with the
hide/show pair) or, when that log is absent, in summary.txt. The window's side must have worked too: the relay
started, the window's control channel connected, and the input check's clicks reached gpud. A missing, unreadable or empty file is
a PENDING reason naming it, never an exception. Exit 0 on PASS, 2 on PENDING.
Standard library only.
"""
import argparse
import json
import pathlib
import re
import sys

_REPO = pathlib.Path(__file__).resolve().parents[2]
if str(_REPO) not in sys.path:
    sys.path.insert(0, str(_REPO))
from tools.debug.rates import parse_probe

# Phase label -> capture-probe log. The phase name prefixes every reason.
_PHASES = (("A", "probe1.log"), ("B", "probe2.log"))
# Frames with a surface per second, from the SUMMARY: (frames - idle) / (frames / avg_fps).
MIN_RATE = 55.0
# capture-probe: selected id=31 owner='redwindow' title='' 640x400
_SELECTED_RE = re.compile(r"selected id=\d+ owner='redwindow'")
# A verbose frame line's dirty count; the lookbehind keeps SUMMARY's last_dirty= out.
_DIRTY_RE = re.compile(r"(?<![A-Za-z0-9_])dirty=(\d+)")
# summary.txt's redwindow_events value must show the phase-B window events.
_SUMMARY_EVENTS = ("resized", "shown", "closed")
# redwindow.log is authoritative when present: the four scheduled events (resize, hide, show, close).
_REDWINDOW_EVENTS = ("resized", "hidden", "shown", "closed")
# Lines in tccd-restart.log that mean the kickstart did not restart the daemon.
_TCCD_FAILURES = ("Could not find service", "Could not kickstart", "No such process")
# summary.txt's authoritative restart signal: display-acceptance.sh writes 1 only when tccd's pid changed.
_TCCD_MARKER_RE = re.compile(r"^tccd_restarted=(\d+)[ \t]*$", re.MULTILINE)
# tccd-restart.log's pid line: display-acceptance.sh writes before=<pid> after=<pid> ("none" when not running).
_TCCD_PIDS_RE = re.compile(r"^before=(\S+) after=(\S+)[ \t]*$", re.MULTILINE)


def _read(path):
    """File text, or None when it is missing or unreadable."""
    try:
        return path.read_text(errors="replace")
    except OSError:
        return None


def _rate(summary):
    """Frames that made progress per second, 0.0 when frames or avg_fps cannot define it."""
    if summary["frames"] <= 0 or summary["avg_fps"] <= 0:
        return 0.0
    return (summary["frames"] - summary["idle"]) / (summary["frames"] / summary["avg_fps"])


def _check_phase(phase, text, reasons):
    """Append one reason per failed rule for one phase's probe log."""
    probe = parse_probe(text)
    if "TCC preflight=1" not in text:
        reasons.append("phase %s: TCC preflight is not 1" % phase)
    if not _SELECTED_RE.search(text):
        reasons.append("phase %s: redwindow is not the selected window" % phase)
    summary = probe["summary"]
    if summary is None:
        reasons.append("phase %s: %s" % (phase, probe["start_error"] or "no SUMMARY"))
        return
    rate = _rate(summary)
    if rate < MIN_RATE:
        reasons.append("phase %s: rate %.2f below 55" % (phase, rate))
    if summary["no_surface"] > summary["idle"]:
        reasons.append("phase %s: no_surface %d above idle %d"
                       % (phase, summary["no_surface"], summary["idle"]))
    if summary["lock_failed"] != 0:
        reasons.append("phase %s: lock_failed is %d" % (phase, summary["lock_failed"]))
    if summary["stoppedWithError"] != 0:
        reasons.append("phase %s: stoppedWithError is %d"
                       % (phase, summary["stoppedWithError"]))
    if summary["seed_changes"] <= 0:
        reasons.append("phase %s: seed_changes is 0" % phase)


def _window_events_ok(evidence_dir):
    """redwindow.log records all four events; summary.txt covers only its three.

    The real run writes redwindow.log with ``hidden (ordered out)``; when it is
    present it is authoritative and must show the hide/show pair. Only when the
    log is absent does summary.txt's redwindow_events (resized/shown/closed)
    stand in for it.
    """
    log_text = _read(evidence_dir / "redwindow.log")
    if log_text is not None:
        return all(word in log_text for word in _REDWINDOW_EVENTS)
    summary_text = _read(evidence_dir / "summary.txt")
    if summary_text is not None:
        for line in summary_text.splitlines():
            if line.startswith("redwindow_events="):
                events = line[len("redwindow_events="):]
                return all(word in events for word in _SUMMARY_EVENTS)
    return False


def _tccd_restart_reason(evidence_dir):
    """Reason string when phase B's tccd restart is missing or failed, else None.

    summary.txt's tccd_restarted marker is authoritative when present: display-acceptance.sh
    writes 1 only after tccd's pid changed across the process restart. Older
    evidence without the marker falls back to tccd-restart.log, where an empty
    file records a restart that printed nothing, i.e. it succeeded; when the log
    carries its before=<pid> after=<pid> line, both pids must be live and differ.
    """
    summary_text = _read(evidence_dir / "summary.txt")
    if summary_text is not None:
        match = _TCCD_MARKER_RE.search(summary_text)
        if match:
            return None if match.group(1) == "1" else "phase B: tccd restart failed (marker)"
    text = _read(evidence_dir / "tccd-restart.log")
    if text is None:
        return "phase B: tccd-restart.log missing"
    for line in text.splitlines():
        if any(marker in line for marker in _TCCD_FAILURES):
            return "phase B: tccd restart failed: %s" % line.strip()
    match = _TCCD_PIDS_RE.search(text)
    if match:
        before, after = match.group(1), match.group(2)
        if before == "none" or after == "none" or before == after:
            return "phase B: tccd did not restart (before=%s after=%s)" % (before, after)
    return None


def _display_side_reasons(evidence_dir):
    """The window's side of the run, which the probes inside macOS do not see: the relay started (its READY line;
    else its last error), the window's control channel connected (else no input reaches macOS), and the input
    check's clicks reached gpud (input_inputs > 0, when the run made the check). Display acceptance run
    20261214-093724 had none of the three and every probe rule met."""
    reasons = []
    relay = _read(evidence_dir / "relay-acceptance.log")
    if relay is None:
        reasons.append("relay-acceptance.log missing")
    elif "VAIL2_RELAY_READY" not in relay:
        errors = [line.strip() for line in relay.splitlines() if line.startswith("beringia-relay:")]
        reasons.append("the relay did not start" + (": " + errors[-1] if errors else ""))
    window = _read(evidence_dir / "windows-acceptance.log")
    if window is None:
        reasons.append("windows-acceptance.log missing")
    elif "control connected" not in window:
        reasons.append("the window's control channel never connected (no input reaches macOS)")
    summary = _read(evidence_dir / "summary.txt") or ""
    match = re.search(r"^input_inputs=(-?\d+)[ \t]*$", summary, re.MULTILINE)
    if match and int(match.group(1)) <= 0:
        reasons.append("input: no click reached gpud (input_inputs=%s)" % match.group(1))
    return reasons


def check_evidence(evidence_dir):
    """Evidence directory -> ("PASS", []) or ("PENDING", reasons)."""
    evidence_dir = pathlib.Path(evidence_dir)
    reasons = []
    dirty_text = []
    for phase, name in _PHASES:
        text = _read(evidence_dir / name)
        if not text:
            reasons.append("phase %s: %s missing" % (phase, name))
            continue
        dirty_text.append(text)
        _check_phase(phase, text, reasons)
    # --verbose logs a dirty= count per frame; the changing window must show a non-empty one.
    if not any(int(count) >= 1 for count in _DIRTY_RE.findall("\n".join(dirty_text))):
        reasons.append("phase B: no verbose dirty= line")
    tccd_reason = _tccd_restart_reason(evidence_dir)
    if tccd_reason is not None:
        reasons.append(tccd_reason)
    if not _window_events_ok(evidence_dir):
        reasons.append("phase B: window events missing")
    reasons.extend(_display_side_reasons(evidence_dir))
    return ("PASS" if not reasons else "PENDING"), reasons


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Check a display acceptance run's evidence against the acceptance rules.")
    parser.add_argument("--evidence", required=True, type=pathlib.Path,
                        help="run evidence directory")
    parser.add_argument("--json", action="store_true",
                        help='print {"verdict": ..., "reasons": [...]}')
    args = parser.parse_args(argv)
    verdict, reasons = check_evidence(args.evidence)
    if args.json:
        print(json.dumps({"verdict": verdict, "reasons": reasons}))
    else:
        print(verdict)
        for reason in reasons:
            print(reason)
    return 0 if verdict == "PASS" else 2


if __name__ == "__main__":
    raise SystemExit(main())
