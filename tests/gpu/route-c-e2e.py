#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Route C V1 end-to-end runner: the stages that are executable without a macOS guest.

    python -I tests/gpu/route-c-e2e.py --out DIR [--list] [--real] [--skip-build]

Default: build the Linux/Windows-stage artifacts, then run the five stage suites in this order:

    capture-ring      gpu/remote/test/capture_ring_test.c    (the capture wire format on a real ring)
    capture-surface   gpu/remote/test/capture_surface_test.c (two-slot registry, epoch, ACK, stall)
    viewer-link2      tests/gpu/viewer-link2.sh              (viewer-link v2 round trip, no guest)
    vail-relay2       tools/winview/vail_relay2_test.py      (relay into a VAIL v2 section, no guest)
    vail2-present     tools/winview/vail2_present_test.py    (native presenter on a fake producer)

Each stage prints PASS <stage> or FAIL <stage>; the command exits 0 only when every stage passed.
Every stage's output is kept under --out, and a failure's tail is printed, so nothing is hidden.

What this is not
----------------
This machine cannot run the guest half: ScreenCaptureKit, TCC, the capture ring through the kext,
beringia-gpud's CAPTURE counters, the real VAIL section and the visible full-screen viewer all need a
runq macOS boot. Those are the P1/P2/P3/soak gates. The local run proves the stage suites and their
protocols only; it never reports a real gate as PASS. `--real` prints the pending gate checklist with
the exact commands and required observations and exits 0 without booting anything.

Run the full runner from Windows (Git Bash or PowerShell): the presenter stage is a Windows process
and needs real HWNDs. From a WSL shell stages 1-4 run natively and stage 5 fails with that reason.
Linux stages are invoked through `wsl.exe -d <distro> --exec bash -lc ...`; `--exec` (not a bare `--`)
forwards the arguments after the bash script (the same workaround the other Windows-side tests use).

The repository is three directories above this file; output goes to --out (never into the repository).
"""

import argparse
import os
import pathlib
import shlex
import subprocess
import sys
import time

DISTRO = "Ubuntu-24.04"
HERE = pathlib.Path(__file__).resolve()
REPO = HERE.parent.parent.parent
WINDOWS = os.name == "nt"

# name, kind, timeout (seconds), command (shell string for linux stages; built for the windows stage)
STAGES = [
    ("capture-ring", "linux", 300,
     '. scripts/lib/env.sh && exec "$BERINGIA_WORK/gpu/remote/capture-ring-test"'),
    ("capture-surface", "linux", 300,
     '. scripts/lib/env.sh && exec "$BERINGIA_WORK/gpu/remote/capture-surface-test"'),
    ("viewer-link2", "linux", 300, "bash tests/gpu/viewer-link2.sh"),
    ("vail-relay2", "linux", 600,
     'python3 -I tools/winview/vail_relay2_test.py --out "{out}/vail-relay2"'),
    ("vail2-present", "windows", 900, None),
]


class RunnerError(Exception):
    pass


def say(text):
    print(text, flush=True)


def to_wsl_path(path, distro=None):
    """A Windows path (including \\\\wsl.localhost\\DISTRO\\...) as its WSL path."""
    distro = distro or DISTRO
    text = str(path)
    slashed = text.replace("\\", "/")
    for prefix in (f"//wsl.localhost/{distro}", f"//wsl$/{distro}"):
        if slashed.lower() == prefix.lower():
            return "/"
        if slashed.lower().startswith(prefix.lower() + "/"):
            return slashed[len(prefix):]
    completed = subprocess.run(
        ["wsl.exe", "-d", distro, "--", "wslpath", "-u", slashed],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        encoding="utf-8", errors="replace")
    if completed.returncode != 0 or not completed.stdout.strip():
        raise RunnerError(f"cannot translate {text!r} to a WSL path: {completed.stderr.strip()}")
    return completed.stdout.strip()


def tail(path, lines=40):
    try:
        text = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return ""
    return "\n".join(text[-lines:])


def run_logged(command, log_path, timeout):
    """Run command with combined output in log_path. Returns (ok, seconds, detail)."""
    log_path.parent.mkdir(parents=True, exist_ok=True)
    header = "$ " + " ".join(shlex.quote(str(part)) for part in command)
    started = time.monotonic()
    try:
        with open(log_path, "w", encoding="utf-8", errors="replace") as log:
            log.write(header + "\n")
            log.flush()
            completed = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT,
                                       timeout=timeout)
        seconds = time.monotonic() - started
        if completed.returncode != 0:
            return False, seconds, f"exit {completed.returncode}"
        return True, seconds, "ok"
    except subprocess.TimeoutExpired:
        seconds = time.monotonic() - started
        return False, seconds, f"timeout after {timeout}s"
    except FileNotFoundError as error:
        seconds = time.monotonic() - started
        return False, seconds, str(error)


def wsl_run(command, log_path, timeout, repo_wsl):
    script = f"cd {shlex.quote(str(repo_wsl))} && {command}"
    return run_logged(["wsl.exe", "-d", DISTRO, "--exec", "bash", "-lc", script], log_path, timeout)


def native_run(command, log_path, timeout):
    script = f"cd {shlex.quote(str(REPO))} && {command}"
    return run_logged(["bash", "-lc", script], log_path, timeout)


def build_steps(out, out_wsl, repo_wsl):
    """The three build steps; each returns (label, ok, seconds, detail)."""
    winview = out / "winview"
    winview_wsl = out_wsl.rstrip("/") + "/winview"
    winview_args = " ".join(shlex.quote(f"{winview_wsl}/{leaf}") for leaf in (
        "winview.exe", "feed-server", "shm-server", "winfeed",
        "vail-relay2", "vail-map2.exe", "beringia-presenter.exe"))
    steps = [
        ("build/gpu-remote", 1800, "bash gpu/remote/scripts/build.sh"),
        ("build/agent-check", 1200, "bash tests/gpu/build-agent-check.sh"),
        ("build/winview", 900, f"bash tools/winview/build.sh {winview_args}"),
    ]
    results = []
    for label, timeout, command in steps:
        log = out / (label.replace("/", "-") + ".log")
        if WINDOWS:
            ok, seconds, detail = wsl_run(command, log, timeout, repo_wsl)
        else:
            ok, seconds, detail = native_run(command, log, timeout)
        results.append((label, ok, seconds, detail, log))
        say(f"{'PASS' if ok else 'FAIL'} {label} {seconds:.1f}s (log {log})")
        if not ok:
            if log.exists():
                say(tail(log))
            break
    return results


def presenter_command(out):
    """The Windows presenter stage: the test is run with python -I, as the other Windows tests are."""
    test = REPO / "tools" / "winview" / "vail2_present_test.py"
    winview = out / "winview"
    return [sys.executable, "-I", str(test), "--out", str(out / "vail2-present"),
            "--mapper", str(winview / "vail-map2.exe"),
            "--presenter", str(winview / "beringia-presenter.exe")]


def run_local(out, skip_build):
    out.mkdir(parents=True, exist_ok=True)
    repo_wsl = None
    out_wsl = None
    if not WINDOWS:
        out_wsl = str(out)
    else:
        try:
            out_wsl = to_wsl_path(out)
        except RunnerError as error:
            say(f"FAIL setup: {error}")
            return 1
    if WINDOWS:
        try:
            repo_wsl = to_wsl_path(REPO)
        except RunnerError as error:
            say(f"FAIL setup: {error}")
            return 1

    build_ok = True
    if skip_build:
        say("SKIP build (--skip-build)")
    else:
        steps = build_steps(out, out_wsl, repo_wsl)
        build_ok = bool(steps) and all(step[1] for step in steps)
        if not build_ok:
            say("FAIL build (a build step failed; the stages are not run)")

    results = []
    for name, kind, timeout, linux_command in STAGES:
        if not build_ok:
            results.append((name, False, 0.0, "not run: build failed", None))
            say(f"FAIL {name} (not run: build failed)")
            continue
        if kind == "windows" and not WINDOWS:
            results.append((name, False, 0.0, "needs Windows", None))
            say(f"FAIL {name} (this stage needs Windows; run the runner from Git Bash or PowerShell)")
            continue
        log = out / f"{name}.log"
        if kind == "windows":
            ok, seconds, detail = run_logged(presenter_command(out), log, timeout)
        elif WINDOWS:
            command = linux_command.replace("{out}", out_wsl.rstrip("/"))
            ok, seconds, detail = wsl_run(command, log, timeout, repo_wsl)
        else:
            command = linux_command.replace("{out}", out_wsl.rstrip("/"))
            ok, seconds, detail = native_run(command, log, timeout)
        results.append((name, ok, seconds, detail, log))
        say(f"{'PASS' if ok else 'FAIL'} {name} {seconds:.1f}s (log {log})")
        if not ok:
            if log.exists():
                say(tail(log))
            else:
                say(f"  {detail}")

    passed = sum(1 for result in results if result[1])
    total = len(STAGES)
    ok = passed == total and build_ok
    summary = [
        "route-c-e2e local stages (no guest, no macOS boot, no runq, no VM)",
        f"repo: {REPO}",
        f"distro: {DISTRO}",
        f"build: {'PASS' if build_ok else 'FAIL'}",
    ]
    for name, stage_ok, seconds, detail, log in results:
        summary.append(f"{name}: {'PASS' if stage_ok else 'FAIL'} ({detail}, {seconds:.1f}s)")
    summary += [
        "P1 capture-probe: PENDING (real runq gate; run --real)",
        "P2 agent + gpud: PENDING (real runq gate; run --real)",
        "P3 relay + presenter: PENDING (real runq gate; run --real)",
        "soak 1800 s: PENDING (real runq gate; run --real)",
        f"result: {'PASS' if ok else 'FAIL'} ({passed}/{total} local stages)",
    ]
    (out / "summary.txt").write_text("\n".join(summary) + "\n", encoding="utf-8")
    say(summary[-1])
    say(f"summary: {out / 'summary.txt'}")
    return 0 if ok else 1


REAL_CHECKLIST = """\
Route C V1 real-run gate checklist
==================================
STATUS: PENDING. This run did NOT boot macOS, did NOT use runq, and did NOT start a VM.
Nothing below has been run. The first go/no-go is P1; if P1 fails, stop and evaluate C2/C3
before building or running P2/P3.

Preconditions for every gate
----------------------------
* Run on the run-queue machine, with the user's authorization. runq only; never headless.
* Keep the trial's normal live viewer on (scripts/run/experiment.sh --keep-running, or
  gpu/dxg/scripts/ws-metal-trial.sh, which starts the view-only beringia-viewer).
* Boot variant pipe+present2: beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2.
* Full-screen stays on the existing viewer/winview process; the window presenter runs beside it.
* Windows display settings are not changed (1920x1080 / 2560x1440 active signal stay as they are).
* Image edits are made on the per-run disk copy by experiment.sh --image-patch, never on the golden image.

P1 - capture-probe (FIRST GO/NO-GO)
-----------------------------------
Build and install into the per-run image:
  bash tools/macos/build.sh capture-probe
  python3 -I tools/disk/probe-daemon.py --agent org.beringia.capture-probe \\
      tools/macos/build/capture-probe --window-id <ID> --seconds 60 "$MNT"
Grant TCC by path on the per-run copy:
  python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture \\
      /usr/local/libexec/beringia/capture-probe "$MNT"
Boot (one visible window, e.g. redwindow):
  scripts/run/experiment.sh --note "P1 capture-probe" --keep-running \\
      --image-patch "<install capture-probe + tcc-grant>" --do "20:<launch redwindow>"
Required observations:
  * CGPreflightScreenCaptureAccess is true before any stream; the grant survives a tccd restart
    (launchctl kickstart -k system/com.apple.tccd) and a second agent start.
  * One window's SCK stream runs 60 s at >=55 frames/s; the IOSurface checksum matches the guest.
  * Resize, minimize and close are handled without a crash and without a stalled stream.
  * PASS only if all of the above hold; otherwise this is the go/no-go failure to escalate.

P2 - agent + beringia-gpud (one window)
---------------------------------------
Build check (executable locally, already green): bash tests/gpu/build-agent-check.sh
Install the agent and grant TCC by path:
  python3 -I tools/disk/probe-daemon.py --agent org.beringia.capture \\
      "$BERINGIA_BUILD/tools/macos/beringia-capture" --owner redwindow --seconds 60 --fps 60 "$MNT"
  python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture \\
      /usr/local/libexec/beringia/beringia-capture "$MNT"
  # isolate the transport first: beringia-capture --synthetic --seconds 60 --fps 60 (no SCK/TCC)
Boot with one visible window:
  scripts/run/experiment.sh --note "P2 agent one window" --keep-running \\
      --image-patch "<install agent + tcc-grant>" --do "20:<launch redwindow>" --do "30:<agent start>"
Required observations:
  * gpud counters: CAPTURE surfaces=1 dropped=0.
  * >=55 frames/s for 60 s; the agent log reports sent=/avg_fps= and exits 0.
  * Full-screen T5/T6 counters are unchanged from the P0 baseline (143.5/s and the T5/T6 counts).
  * Restart tccd, rerun, and confirm the path grant still produces surfaces=1 (record both runs).

P3 - relay + presenter + full-screen regression (two windows)
-------------------------------------------------------------
Build the Windows-side binaries through WSL:
  bash tools/winview/build.sh "$OUT/winview.exe" "$OUT/feed-server" "$OUT/shm-server" \\
      "$OUT/winfeed" "$OUT/vail-relay2" "$OUT/vail-map2.exe" "$OUT/beringia-presenter.exe"
Boot pipe+present2 with the visible full-screen viewer, then start the relay in the user distribution:
  <vail-relay2> --link /mnt/wslg/beringia-vail2.sock --section beringia-vail2 \\
      --mount /mnt/shared_memory --port 47839 --vm <VM-GUID>
Start the native window presenter beside the existing full-screen process (Windows):
  beringia-presenter.exe --section beringia-vail2 --control-port 47839 --vm <VM-GUID> --seconds 240
Guest workload: two visible windows (e.g. redwindow and a second app), agent --all --seconds 300 --fps 60.
Required observations:
  * CAPTURE surfaces=2; each window >=55 frames/s.
  * unknown=0; dropped=0 (bounded drops of NEW frames are allowed only if the log proves no OLD frame
    was overwritten; an unacknowledged slot is never reused).
  * Full-screen T5/T6 counters unchanged and the full-screen rate still ~143.5/s while both windows run.
  * No duplicate/stale/wrong-epoch ACK; presenter RSS is flat.
  * T-P2 uses one window (surfaces=1); T-P3 uses two windows (surfaces=2).

Soak - 30 minutes
------------------
Keep the P3 setup (two windows, full-screen viewer, relay, presenter) running for 1800 s:
  repeat the P3 commands with --seconds 1800 (presenter and agent), and sample every 60 s:
  * presenter RSS and process thread/handle counts;
  * gpud CAPTURE lines (surfaces, dropped, stalled, unknown);
  * full-screen T5/T6 counters and frame rate.
Required observations:
  * 30 min continuous with no crash and no restart.
  * RSS and slot counts bounded and flat (no monotonic growth); no unACKed-slot growth.
  * Both window rates and the full-screen rate hold; unknown=0 throughout.
Record every gate's run id, commit, commands and observations in
docs/research/2026-12-05-route-c-update.md before the next boot.
"""


def print_real(out=None):
    say(REAL_CHECKLIST)
    if out is not None:
        out.mkdir(parents=True, exist_ok=True)
        path = out / "real-run-checklist.txt"
        path.write_text(REAL_CHECKLIST, encoding="utf-8")
        say(f"checklist: {path}")
    say("route-c-e2e --real: checklist printed; no boot, no runq, no VM was started.")
    return 0


def main(argv=None):
    global DISTRO
    parser = argparse.ArgumentParser(
        description="Route C V1 end-to-end runner: local stage suites and the pending real-run gates.")
    parser.add_argument("--out", help="directory for the logs and summary.txt")
    parser.add_argument("--list", action="store_true", dest="list_stages",
                        help="print the stage names and exit")
    parser.add_argument("--real", action="store_true",
                        help="print the P1/P2/P3/soak checklist and exit without booting")
    parser.add_argument("--skip-build", action="store_true",
                        help="skip the runner's build steps and use existing artifacts "
                             "(a stage may still build its own binaries)")
    parser.add_argument("--distro", default=DISTRO, help="WSL distribution for the Linux stages")
    args = parser.parse_args(argv)

    DISTRO = args.distro

    if args.list_stages:
        for name, _kind, _timeout, _command in STAGES:
            say(name)
        return 0
    if args.real:
        return print_real(pathlib.Path(args.out) if args.out else None)
    if not args.out:
        parser.error("--out is required for a run (or use --list / --real)")
    try:
        return run_local(pathlib.Path(args.out).resolve(), args.skip_build)
    except KeyboardInterrupt:
        say("route-c-e2e: interrupted")
        return 130


if __name__ == "__main__":
    sys.exit(main())
