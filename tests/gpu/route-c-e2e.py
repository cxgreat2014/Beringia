#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Route C V1 end-to-end runner: the stages that are executable without a macOS guest.

    python -I tests/gpu/route-c-e2e.py --out DIR [--list] [--real] [--soak SECONDS] [--self-test]
                                       [--skip-build] [--distro NAME] [--repo WSL_PATH]

Default: build the Linux/Windows-stage artifacts, then run the six stage suites in this order:

    capture-ring      tools/macos/test/capture_ring_test.c   (the capture wire format on a real ring)
    capture-surface   crates/gpud/tests/capture_surface.rs   (two-slot registry, epoch, ACK, stall, geometry)
    capture-chain     tests/gpu/route-c-chain.sh             (capture ring -> gpud -> viewer-link v2 -> fake relay)
    viewer-link2      crates/gpud/tests/link2.rs             (viewer-link v2's daemon end against a relay, no guest)
    vail-relay2       tools/winview/vail_relay2_test.py      (relay into a VAIL v2 section, no guest)
    vail2-present     tools/winview/vail2_present_test.py    (native presenter on a fake producer)

Each stage prints PASS <stage> or FAIL <stage>; the command exits 0 only when every stage passed.
Every stage's output is kept under --out, and a failure's tail is printed, so nothing is hidden.
--out must not be inside the repository (the runner refuses with exit 2).

What this is not
----------------
This machine cannot run the guest half: ScreenCaptureKit, TCC, the capture ring through the kext,
beringia-gpud's CAPTURE counters, the real VAIL section and the visible full-screen viewer all need a
runq macOS boot. Those are the capture-probe/capture-agent/capture-presenter/capture-soak gates. The local run proves the stage suites and their
protocols only; it never reports a real gate as PASS. `--real` prints the pending gate checklist with
the exact commands and required observations and exits 0 without booting anything. `--soak` is a
real-gate-only mode: it prints the soak procedure and exits 2 locally instead of faking a run.

Run the full runner from Windows (Git Bash or PowerShell): the presenter stage is a Windows process
and needs real HWNDs. From a WSL shell stages 1-4 run natively and stage 5 fails with that reason.
Linux stages are invoked through `wsl.exe -d <distro> --exec bash -lc ...`; `--exec` (not a bare `--`)
forwards the arguments after the bash script (the same workaround the other Windows-side tests use).

Timeouts start the child in its own session/process group and kill that group. On Windows
`taskkill /T` kills wsl.exe and its Windows children; a Linux process already running under WSL may
outlive a killed wsl.exe. The stage is still reported FAIL with its log, so the timeout is visible.

The repository is three directories above this file; output goes to --out (never into the repository).
"""

import argparse
import contextlib
import io
import os
import pathlib
import shlex
import signal
import subprocess
import sys
import tempfile
import time

DISTRO = "Ubuntu-24.04"
HERE = pathlib.Path(__file__).resolve()
REPO = HERE.parent.parent.parent
WINDOWS = os.name == "nt"

# name, kind, timeout (seconds), command (shell string for linux stages; built for the windows stage)
STAGES = [
    ("capture-ring", "linux", 300,
     '. scripts/lib/env.sh && exec "$BERINGIA_GPUD_OUT/capture-ring-test"'),
    ("capture-surface", "linux", 600, "cargo test -q --locked -p beringia-gpud --test capture_surface"),
    ("capture-chain", "linux", 300, "bash tests/gpu/route-c-chain.sh"),
    ("viewer-link2", "linux", 600, "cargo test -q --locked -p beringia-gpud --test link2"),
    ("vail-relay2", "linux", 600,
     'python3 -I tools/winview/vail_relay2_test.py --out "{out}/vail-relay2"'),
    ("vail2-present", "windows", 900, None),
]

# The self-test's one stage points at a binary that does not exist; it must FAIL visibly and exit 1.
SELF_TEST_STAGES = [
    ("capture-ring", "linux", 120,
     '. scripts/lib/env.sh && exec "$BERINGIA_GPUD_OUT/route-c-e2e-self-test-missing"'),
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


def inside_repo(path):
    try:
        path.resolve().relative_to(REPO.resolve())
        return True
    except ValueError:
        return False


def tail(path, lines=40):
    try:
        text = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return ""
    return "\n".join(text[-lines:])


def kill_tree(process):
    """Kill the child's process group (POSIX) or process tree (Windows)."""
    if os.name == "nt":
        try:
            subprocess.run(["taskkill", "/F", "/T", "/PID", str(process.pid)],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                           timeout=5, check=False)
        except (OSError, subprocess.SubprocessError):
            pass
    else:
        try:
            os.killpg(os.getpgid(process.pid), signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
    try:
        process.kill()
    except ProcessLookupError:
        pass


def run_logged(command, log_path, timeout):
    """Run command with combined output in log_path. Returns (ok, seconds, detail)."""
    log_path.parent.mkdir(parents=True, exist_ok=True)
    header = "$ " + " ".join(shlex.quote(str(part)) for part in command)
    started = time.monotonic()
    group = ({"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP}
             if os.name == "nt" else {"start_new_session": True})
    try:
        with open(log_path, "w", encoding="utf-8", errors="replace") as log:
            log.write(header + "\n")
            log.flush()
            process = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, **group)
            try:
                process.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                kill_tree(process)
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    pass  # a hung child (or a missing taskkill) still reports the stage timeout
                return False, time.monotonic() - started, f"timeout after {timeout}s"
        seconds = time.monotonic() - started
        if process.returncode != 0:
            return False, seconds, f"exit {process.returncode}"
        return True, seconds, "ok"
    except FileNotFoundError as error:
        return False, time.monotonic() - started, str(error)


def wsl_run(command, log_path, timeout, repo_wsl):
    script = f"cd {shlex.quote(str(repo_wsl))} && {command}"
    return run_logged(["wsl.exe", "-d", DISTRO, "--exec", "bash", "-lc", script], log_path, timeout)


def capture_wsl(script, timeout, repo_wsl):
    """Run a command in the repository and capture its output (provenance checks)."""
    command = f"cd {shlex.quote(str(repo_wsl))} && {script}"
    argv = (["wsl.exe", "-d", DISTRO, "--exec", "bash", "-lc", command]
            if WINDOWS else ["bash", "-lc", command])
    try:
        return subprocess.run(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return subprocess.CompletedProcess(argv, 124, "", f"timeout after {timeout}s")


def artifact_check(out_wsl, repo_wsl):
    """--skip-build consumes these: gpud and this out's winview must be fresh."""
    checks = (
        ("gpud", ". scripts/lib/env.sh && python3 -I tools/build/check_artifacts.py --need gpud"),
        ("winview",
         ". scripts/lib/env.sh && python3 -I tools/build/e2e_provenance.py check "
         + shlex.quote(out_wsl)),
    )
    for label, script in checks:
        result = capture_wsl(script, 120, repo_wsl)
        if result.returncode != 0:
            say(f"FAIL artifact check: {label} is stale or has no manifest")
            for line in (result.stderr or result.stdout).splitlines():
                say(f"  {line}")
            return False
    return True


def native_run(command, log_path, timeout, repo_path):
    script = f"cd {shlex.quote(str(repo_path))} && {command}"
    return run_logged(["bash", "-lc", script], log_path, timeout)


def build_steps(out, out_wsl, repo_wsl):
    """The three build steps; each returns (label, ok, seconds, detail, log)."""
    winview_wsl = out_wsl.rstrip("/") + "/winview"
    winview_args = " ".join(shlex.quote(f"{winview_wsl}/{leaf}") for leaf in (
        "winview.exe", "feed-server", "shm-server", "winfeed",
        "vail-relay2", "vail-map2.exe", "beringia-presenter.exe"))
    steps = [
        ("build/gpud", 1800,
         ". scripts/lib/env.sh && bash gpu/dxg/scripts/build-m2v-bridge.sh && "
         "python3 -I tools/build/manifest.py write m2v-bridge && "
         "cargo xtask gpud && "
         "python3 -I tools/build/manifest.py write gpud"),
        ("build/agent-check", 1200, "bash tests/gpu/build-agent-check.sh"),
        ("build/winview", 900,
         f"bash tools/winview/build.sh {winview_args} && . scripts/lib/env.sh && "
         f"python3 -I tools/build/e2e_provenance.py write {shlex.quote(out_wsl)}"),
    ]
    results = []
    for label, timeout, command in steps:
        log = out / (label.replace("/", "-") + ".log")
        if WINDOWS:
            ok, seconds, detail = wsl_run(command, log, timeout, repo_wsl)
        else:
            ok, seconds, detail = native_run(command, log, timeout, repo_wsl)
        results.append((label, ok, seconds, detail, log))
        say(f"{'PASS' if ok else 'FAIL'} {label} {seconds:.1f}s (log {log})")
        if not ok:
            if log.exists():
                say(tail(log))
            break
    return results


def presenter_command(out, repo_wsl):
    """The Windows presenter stage: run with python -I as the other Windows tests, with the same
    --distro/--repo the runner was given (the test uses them if it has to build the binaries)."""
    test = REPO / "tools" / "winview" / "vail2_present_test.py"
    winview = out / "winview"
    return [sys.executable, "-I", str(test), "--out", str(out / "vail2-present"),
            "--mapper", str(winview / "vail-map2.exe"),
            "--presenter", str(winview / "beringia-presenter.exe"),
            "--distro", DISTRO, "--repo", str(repo_wsl)]


def run_local(out, skip_build, stages=STAGES, repo=None, skip_artifact_check=False):
    if inside_repo(out):
        say(f"FAIL setup: --out {out} is inside the repository ({REPO}); write logs outside it")
        return 2
    out.mkdir(parents=True, exist_ok=True)
    out_wsl = str(out) if not WINDOWS else None
    try:
        if repo:
            repo_wsl = repo
        elif WINDOWS:
            repo_wsl = to_wsl_path(REPO)
        else:
            repo_wsl = str(REPO)
        if WINDOWS and out_wsl is None:
            out_wsl = to_wsl_path(out)
    except RunnerError as error:
        say(f"FAIL setup: {error}")
        return 1

    build_ok = True
    if skip_build:
        if not skip_artifact_check and not artifact_check(out_wsl, repo_wsl):
            say("FAIL preflight: --skip-build refuses stale artifacts")
            return 2
        say("SKIP build (--skip-build)")
    else:
        steps = build_steps(out, out_wsl, repo_wsl)
        build_ok = bool(steps) and all(step[1] for step in steps)
        if not build_ok:
            say("FAIL build (a build step failed; the stages are not run)")

    results = []
    for name, kind, timeout, linux_command in stages:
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
            ok, seconds, detail = run_logged(presenter_command(out, repo_wsl), log, timeout)
        elif WINDOWS:
            command = linux_command.replace("{out}", out_wsl.rstrip("/"))
            ok, seconds, detail = wsl_run(command, log, timeout, repo_wsl)
        else:
            command = linux_command.replace("{out}", out_wsl.rstrip("/"))
            ok, seconds, detail = native_run(command, log, timeout, repo_wsl)
        results.append((name, ok, seconds, detail, log))
        say(f"{'PASS' if ok else 'FAIL'} {name} {seconds:.1f}s (log {log})")
        if not ok:
            if log.exists():
                say(tail(log))
            else:
                say(f"  {detail}")

    passed = sum(1 for result in results if result[1])
    total = len(stages)
    ok = passed == total and build_ok
    provenance = capture_wsl(
        ". scripts/lib/env.sh && python3 -I tools/build/e2e_provenance.py summary "
        + shlex.quote(out_wsl), 120, repo_wsl)
    provenance_lines = (provenance.stdout.splitlines() if provenance.returncode == 0
                        else ["provenance: unavailable"])
    summary = [
        "route-c-e2e local stages (no guest, no macOS boot, no runq, no VM)",
        f"repo: {REPO}",
        f"distro: {DISTRO}",
        f"build: {'PASS' if build_ok else 'FAIL'}",
        *provenance_lines,
    ]
    for name, stage_ok, seconds, detail, log in results:
        summary.append(f"{name}: {'PASS' if stage_ok else 'FAIL'} ({detail}, {seconds:.1f}s)")
    summary += [
        "capture-probe: PENDING (real runq gate; run --real)",
        "capture-agent (agent + gpud): PENDING (real runq gate; run --real)",
        "capture-presenter (relay + presenter): PENDING (real runq gate; run --real)",
        "capture-soak: PENDING (real runq gate; run --soak SECONDS)",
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
Nothing below has been run. The first go/no-go is capture-probe; if capture-probe fails, stop and evaluate C2/C3
before building or running capture-agent/capture-presenter.

Preconditions for every gate
----------------------------
* Run on the run-queue machine, with the user's authorization. runq only; never headless.
* Keep the trial's normal live viewer on (scripts/run/experiment.sh --keep-running, or
  gpu/dxg/scripts/ws-metal-trial.sh, which starts the view-only beringia-viewer).
* Boot variant pipe+present2: beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2.
* Full-screen stays on the existing viewer/winview process; the window presenter runs beside it.
* Windows display settings are not changed (1920x1080 / 2560x1440 active signal stay as they are).
* Image edits are made on the per-run disk copy by experiment.sh --image-patch, never on the golden
  image. experiment.sh runs one --image-patch shell line from the repository root and appends the
  mount point as its last argument; the strings below consume that argument once through a shell
  function and never pass "$MNT" to experiment.sh itself.
* The probe path below is this tree's build directory ($BERINGIA_WORK/wt/gpu-main/build/tools/macos,
  BERINGIA_BUILD in local.env); substitute it if the run uses another build.

capture-probe (FIRST GO/NO-GO)
------------------------------
Build the probe and the window owner:
  bash tools/macos/build.sh capture-probe redwindow
One image patch installs redwindow first and capture-probe second, then grants TCC by path
(--aqua installs one user-session agent; --agent would install LoginWindow and Aqua copies):
  scripts/run/experiment.sh --note "capture-probe" --keep-running \\
    --image-patch 'patch() { m=$1; python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture-probe "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/capture-probe" --owner redwindow --delay 30 --seconds 60 "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe "$m"; }; patch'
Layer 0 is required: the shared selector (tools/macos/sck-window.m) drops every window whose
windowLayer != 0, while redwindow defaults to NSScreenSaverWindowLevel. Pass redwindow --level 0
(or the selector finds nothing). Enumeration guarantee: capture-probe sleeps --delay 30 s and then
calls getShareableContent exactly once. redwindow is installed before it as a RunAtLoad LaunchAgent
and its 640x400 layer-0 window must already be on screen when the delay ends; if it is not, the
probe exits 4 ("no matching window"). Exit 4 is an ordering/enumeration failure, not a TCC failure:
increase --delay and rerun, and do not record it as a capture-probe go/no-go result. No window id is needed
because --owner redwindow selects the window. For an explicit id, run capture-probe --list once: it
prints the enumerated "[i] id=... layer=... owner=..." lines and returns before "selected id=...",
so read the id from those lines in /var/tmp/org.beringia.capture-probe.log.
Required observations:
  * The log shows TCC preflight=1 before any stream (the grant survives launchctl kickstart -k
    system/com.apple.tccd and a second agent start).
  * selected id=... owner='redwindow'; one window's SCK stream runs 60 s at >=55 frames/s at --fps 60.
  * The IOSurface checksum matches the guest; distinct seeds; dirty rects non-empty while it changes.
  * Resize, minimize and close are handled without a crash or a stalled stream.
  * PASS only if all of the above hold; otherwise this is the go/no-go failure to escalate.

capture-agent - agent + beringia-gpud (one window)
--------------------------------------------------
Build check (executable locally, already green): bash tests/gpu/build-agent-check.sh
capture-agent has no relay, so start the trial with BERINGIA_CAPTURE_SINK=1: the A3 test sink acknowledges
each frame at once. Without it gpud publishes over viewer-link v2 and, with no relay, both slots
fill and later frames are counted as dropped (the correct product default, not a capture-agent failure).
One image patch installs redwindow and the agent, then grants TCC by path:
  export BERINGIA_CAPTURE_SINK=1
  scripts/run/experiment.sh --note "capture-agent agent one window" --keep-running \\
    --image-patch 'patch() { m=$1; python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/beringia-capture" --owner redwindow --delay 20 --seconds 60 --fps 60 "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m"; }; patch'
--aqua installs one LaunchAgent in the user session; --agent would install two (LoginWindow and
Aqua) and they can race for the same windows. Ordering: the agent's --delay 20 keeps its single
enumeration after redwindow's window exists. redwindow must be installed with --level 0 (the
selector drops layer != 0). Exit 4 is an ordering failure, not capture/TCC; increase --delay and
rerun (or confirm the window with the agent's --list) instead of scoring capture-agent. First isolate the
transport with no window at all: beringia-capture --synthetic --seconds 60 --fps 60.
Required observations:
  * gpud counters: CAPTURE surfaces=1 dropped=0 (with BERINGIA_CAPTURE_SINK=1).
  * >=55 frames/s for 60 s; the agent log reports sent=/avg_fps=/kicks= and exits 0.
  * The agent's started: line reports pointPixelScale; V1 requires 1.00. Record it.
  * Full-screen T5/T6 counters are unchanged from the P0 baseline (143.5/s and the T5/T6 counts).
  * Restart tccd, rerun, and confirm the path grant still produces surfaces=1 (record both runs).

Product TCC prompt (capture-probe and capture-agent with the product prompt) - PENDING
--------------------------------------------------------------------------------------
capture-probe/capture-agent grant screen capture by path and never exercise the product prompt. Install the agent with
--request in an Aqua LaunchAgent, approve the prompt, confirm preflight=1 and a stream, relaunch
and confirm the saved grant. Not run; see the acceptance note section 4. Do not report this path
as delivered until that run is recorded.

capture-presenter - relay + presenter + full-screen regression (two windows)
----------------------------------------------------------------------------
Build the Windows-side binaries through WSL:
  bash tools/winview/build.sh "$OUT/winview.exe" "$OUT/feed-server" "$OUT/shm-server" \\
      "$OUT/winfeed" "$OUT/vail-relay2" "$OUT/vail-map2.exe" "$OUT/beringia-presenter.exe"
One image patch installs two redwindow instances (two windows) and the agent, then grants TCC:
  scripts/run/experiment.sh --note "capture-presenter two windows" --keep-running \\
    --image-patch 'patch() { m=$1; python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow1 "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow2 "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/beringia-capture" --all --owner redwindow --delay 30 --seconds 300 "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m"; }; patch'
The two redwindows open at the same centre; both are on-screen layer-0 windows (--level 0), so
--all --owner redwindow captures exactly those two processes' windows (surfaces 1 and 2) without
depending on other applications' windows being closed. Move one aside if distinct geometry is
wanted. --delay 30 keeps the agent's one enumeration after both windows exist; if exit 4 still
recurs, relaunch the agent once the windows exist and do not score capture-presenter on that run.
The trial's gpud publishes over viewer-link v2 (no BERINGIA_CAPTURE_SINK) and prints
"viewer link v2 READY path=..."; that is the relay's --link path. Run the relay in the WSLg
SYSTEM distribution (wsl.exe --system, user wslg), not the user distribution: it mounts
/mnt/shared_memory, shares /mnt/wslg with the user distribution, and reaches the user tree under
/mnt/wslg/distro:
  <vail-relay2> --link /mnt/wslg/beringia-vail2.sock --section beringia-vail2 \\
      --mount /mnt/shared_memory --port 47839 --vm <VM-GUID>
The relay prints VAIL2_RELAY_READY file=... path=...; path= is the Windows object
(WSL\\<VM-GUID>\\wslg\\<name>) and is the source of truth for the presenter. On Windows, beside
the existing full-screen process:
  beringia-presenter.exe --section beringia-vail2 --control-port 47839 --vm <VM-GUID> --seconds 240
With --vm and a --section without a backslash, the presenter derives WSL\\<VM-GUID>\\wslg\\<section>
itself; the relay's printed path= may be passed verbatim instead.
Required observations:
  * CAPTURE surfaces=2 (the two redwindows only); each window >=55 frames/s from the presenter's
    per-surface "presenter: surface id=N presented=COUNT" line (and/or the relay's published=),
    not from gpud's aggregate CAPTURE counters alone. Both per-surface counts must grow.
  * unknown=0 is the FULL-SCREEN stats line (display_stats: sent=... unknown=...); the capture path
    has no unknown counter. The window path's counters are gpud's CAPTURE ... dropped=0 and the
    relay's VIEWER_LINK2 ... dropped=/acks=. Bounded drops of NEW frames are allowed only if the
    log proves no OLD frame was overwritten; an unacknowledged slot is never reused.
  * Full-screen T5/T6 counters unchanged and the full-screen rate still ~143.5/s while both windows run.
  * No duplicate/stale/wrong-epoch ACK; presenter RSS is flat.
  * Input observation: click a known point in window A, type a known string, and verify the guest
    focused the expected window; then click a point of A covered by B and confirm B receives it.
    V1 input is global HID routing (no per-surface targeting).
  * capture-agent uses one window (surfaces=1); capture-presenter uses two windows (surfaces=2).

capture-soak - 30 minutes (real gate only; see --soak SECONDS)
--------------------------------------------------------------
Keep the capture-presenter setup running for 1800 s; sample every 60 s and record the run id, commit, commands and
observations in docs/research/2026-12-05-route-c-update.md before the next boot.
"""

SOAK_CHECKLIST = """\
Route C V1 30-minute soak (REAL GATE ONLY; nothing was run)
===========================================================
This mode never executes locally: a fake-producer soak would exercise the presenter test harness,
not the guest, beringia-gpud or the real VAIL section, so it would not be the gate. It prints the
procedure and exits 2.

Setup: the completed capture-presenter configuration (two visible windows, full-screen viewer, relay and window
presenter running beside it). Keep every process up for {seconds} s without a restart.
  * presenter and agent: the capture-presenter commands with --seconds {seconds}
  * relay: the capture-presenter vail-relay2 command, kept running
  * full-screen: the existing viewer/winview process, untouched
Sample every 60 s:
  * presenter RSS and thread/handle counts, and each surface's "presenter: surface id=N presented=";
  * beringia-gpud's CAPTURE lines (surfaces, dropped, partial, stalled, acks) and VIEWER_LINK2 lines;
  * the full-screen stats line's unknown= counter, and T5/T6 counters/frame rate.
Required observations:
  * {seconds} s continuous with no crash, no restart and no process death.
  * Presenter RSS and slot counts bounded and flat (no monotonic growth); no unACKed-slot growth.
  * Both per-surface presented= counts (>=55 frames/s each) and the full-screen rate (~143.5/s) hold;
    the full-screen unknown= stays 0 (the capture path has no unknown counter).
Record the run id, commit, commands and observations in docs/research/2026-12-05-route-c-update.md.
"""


def write_and_say(text, out, name):
    say(text)
    if out is None:
        return
    if inside_repo(out):
        say(f"not writing {name} inside the repository ({REPO})")
        return
    out.mkdir(parents=True, exist_ok=True)
    path = out / name
    path.write_text(text, encoding="utf-8")
    say(f"checklist: {path}")


def print_real(out=None):
    write_and_say(REAL_CHECKLIST, out, "real-run-checklist.txt")
    say("route-c-e2e --real: checklist printed; no boot, no runq, no VM was started.")
    return 0


def print_soak(seconds, out=None):
    write_and_say(SOAK_CHECKLIST.format(seconds=seconds), out, "soak-checklist.txt")
    say(f"route-c-e2e --soak {seconds}: REFUSED locally (real-gate-only mode); no boot, no runq, "
        f"no VM was started.")
    return 2


def self_test(out=None, repo=None):
    """Drive the runner's failure path with one stage pointed at a missing binary."""
    if out is None:
        out = pathlib.Path(tempfile.mkdtemp(prefix="route-c-e2e-self-test-"))
    else:
        out = out / "self-test"
    buffer = io.StringIO()
    with contextlib.redirect_stdout(buffer):
        code = run_local(out, skip_build=True, stages=SELF_TEST_STAGES, repo=repo,
                         skip_artifact_check=True)
    printed = buffer.getvalue()
    log = out / "capture-ring.log"
    log_text = log.read_text(encoding="utf-8", errors="replace") if log.exists() else ""
    provenance_out = out / "provenance-self-test"
    (provenance_out / "winview").mkdir(parents=True, exist_ok=True)
    provenance_ok = False
    try:
        repo_wsl = repo or (to_wsl_path(REPO) if WINDOWS else str(REPO))
        out_arg = to_wsl_path(provenance_out) if WINDOWS else str(provenance_out)
        result = capture_wsl(
            ". scripts/lib/env.sh && python3 -I tools/build/e2e_provenance.py check "
            + shlex.quote(out_arg), 60, repo_wsl)
        provenance_ok = result.returncode == 2 and "STALE" in (result.stderr + result.stdout)
    except (OSError, subprocess.SubprocessError, RunnerError):
        provenance_ok = False
    checks = [
        (code == 1, "exit code 1"),
        ("FAIL capture-ring" in printed, "'FAIL capture-ring' printed"),
        ("No such file or directory" in log_text, "log shows the missing binary"),
        ("No such file or directory" in printed, "failure tail printed"),
        ("result: FAIL (0/1 local stages)" in printed, "summary reports FAIL (0/1)"),
        (provenance_ok, "provenance check rejects a manifest-less out"),
    ]
    for ok, detail in checks:
        say(f"{'PASS' if ok else 'FAIL'} self-test: {detail}")
    ok = all(check[0] for check in checks)
    say(f"route-c-e2e --self-test: {'PASS' if ok else 'FAIL'} (logs under {out})")
    return 0 if ok else 1


def main(argv=None):
    global DISTRO
    parser = argparse.ArgumentParser(
        description="Route C V1 end-to-end runner: local stage suites and the pending real-run gates.")
    parser.add_argument("--out", help="directory for the logs and summary.txt (outside the repository)")
    parser.add_argument("--list", action="store_true", dest="list_stages",
                        help="print the stage names and exit")
    parser.add_argument("--real", action="store_true",
                        help="print the capture-probe/capture-agent/capture-presenter/capture-soak checklist and exit without booting")
    parser.add_argument("--soak", type=int, metavar="SECONDS",
                        help="print the real-run soak checklist and exit nonzero (never runs locally)")
    parser.add_argument("--self-test", action="store_true",
                        help="run one stage at a missing binary and assert FAIL, a printed tail, exit 1")
    parser.add_argument("--skip-build", action="store_true",
                        help="skip the runner's build steps and use existing artifacts "
                             "(a stage may still build its own binaries)")
    parser.add_argument("--distro", default=DISTRO, help="WSL distribution for the Linux stages")
    parser.add_argument("--repo",
                        help="WSL path of the repository root (default: derived from this file; "
                             "under Git Bash prefix the command with MSYS_NO_PATHCONV=1 so a leading "
                             "/ is not rewritten)")
    args = parser.parse_args(argv)

    DISTRO = args.distro
    if args.soak is not None:
        if args.soak <= 0 or args.soak > 86400:
            parser.error("--soak wants a positive number of seconds (<= 86400)")
        return print_soak(args.soak, pathlib.Path(args.out) if args.out else None)
    if args.list_stages:
        for name, _kind, _timeout, _command in STAGES:
            say(name)
        return 0
    if args.real:
        return print_real(pathlib.Path(args.out) if args.out else None)
    if args.self_test:
        return self_test(pathlib.Path(args.out) if args.out else None, repo=args.repo)
    if not args.out:
        parser.error("--out is required for a run (or use --list / --real / --soak / --self-test)")
    try:
        return run_local(pathlib.Path(args.out).resolve(), args.skip_build, repo=args.repo)
    except KeyboardInterrupt:
        say("route-c-e2e: interrupted")
        return 130


if __name__ == "__main__":
    sys.exit(main())
