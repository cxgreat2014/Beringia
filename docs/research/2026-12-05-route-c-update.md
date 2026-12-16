<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Route C V1: end-to-end runner and real-run gates (2026-12-05)

Status: **local loopback stages PASS; every real gate is PENDING.** This note records the
executable-on-this-machine part of C3 and the exact P1/P2/P3/soak preconditions and commands.
No macOS guest was booted, `runq` was not used, no VM was started, and no Apple binary or
pseudocode is included. The real gates need the run-queue machine and the user's authorization;
they must not be inferred from the local run.

Branch `work-144hz`; base `2ce547a`. The runner and this note are the C3 deliverables.

## What the local run proves

`tests/gpu/route-c-e2e.py` builds the stage artifacts and runs the six suites that do not need a
guest. It reports PASS/FAIL per stage, writes each log and `summary.txt` under `--out`, and exits 0
only when all six pass. It never reports a real gate as PASS.

The six stages:

| stage | suite | what it covers |
|---|---|---|
| `capture-ring` | `gpu/remote/test/capture_ring_test.c` | capture wire format, chunk send/parse, `-EPIPE`, `-ETIMEDOUT`, the host doorbell, 1080p through a 64 KiB ring |
| `capture-surface` | `gpu/remote/test/capture_surface_test.c` | two-slot registry, partial frames, epoch, ACK, 500 ms STALLED, per-ring unmap, `total_len == stride * height` |
| `capture-chain` | `tests/gpu/route-c-chain.sh` | capture ring -> real gpud loopback -> viewer-link v2 -> fake relay: SETUP/FRAME/UNMAP/ACK, frame checksum, 1080p >=55 fps |
| `viewer-link2` | `tests/gpu/viewer-link2.sh` | viewer-link v2 SETUP/FRAME/UNMAP and ACK/STOP, no guest |
| `vail-relay2` | `tools/winview/vail_relay2_test.py` | relay into a VAIL v2 section: seqlock, slots, ACK forwarding, stall, input records |
| `vail2-present` | `tools/winview/vail2_present_test.py` | native presenter: mapper validation, one window per surface, Present-then-ACK, lifecycle, eviction |

Build steps (skipped with `--skip-build`):

- `gpu/remote/scripts/build.sh` — `capture-ring-test`, `capture-surface-test`,
  `capture-chain-test` and gpud (linked with viewer_link2.c).
- `tests/gpu/build-agent-check.sh` — cross-build and Mach-O/dylib check of `beringia-capture`.
- `tools/winview/build.sh` — `vail-relay2`, `vail-map2.exe`, `beringia-presenter.exe`.

A local cross-distribution check (no guest, no presenter): gpud bound
`/mnt/wslg/beringia-vail2.sock`; a `vail-relay2` started with `wsl.exe --system` in the WSLg system
distribution attached to it and its `VAIL2_RELAY_DONE` line reported `setups=1`. This proves the
shared path and peer credentials only; it is not P3.

## Local evidence

Run from Windows (Git Bash or PowerShell), because `vail2-present` needs real HWNDs; the Linux
stages go through `wsl.exe -d Ubuntu-24.04 --exec bash -lc ...`:

```
python -I //wsl.localhost/Ubuntu-24.04/home/solar/wt/gpu-main/tests/gpu/route-c-e2e.py \
  --out //wsl.localhost/Ubuntu-24.04/home/solar/beringia-work/build/route-c/e2e
```

Result on 2026-12-05 for the tested content: commit `9a36f09` on base `2ce547a` (logs kept outside
git under `/home/solar/beringia-work/build/route-c/e2e/`; this was before the `capture-chain`
stage existed, so the total is five). The final review's fix wave re-ran all six stages at
`6f1e8fd` with 6/6 PASS (the runner's `--out` stayed outside the repository); `capture-chain`
measured 100.5 fps on its 1080p case.

```
PASS build/gpu-remote 5.5s
PASS build/agent-check 1.4s
PASS build/winview 6.3s
PASS capture-ring 0.2s
PASS capture-surface 0.1s
PASS viewer-link2 0.7s
PASS vail-relay2 3.2s
PASS vail2-present 26.1s
result: PASS (5/5 local stages)
```

A deliberately missing `capture-ring-test` produced `FAIL capture-ring`, printed the failing tail,
still ran the other stages, reported `FAIL (4/5 local stages)` and exited 1; the artifact was
restored afterwards. `--list` prints the six stage names and exits 0. `--real` prints the checklist
below and exits 0 without booting.

## Real-run gates — ALL PENDING

Every gate below is unrun. P1 is the first go/no-go: if it fails, stop and evaluate C2/C3 before
building or running P2/P3.

### Preconditions for every gate

- Run on the run-queue machine with the user's authorization. `runq` only; never headless.
- Keep the trial's normal live viewer on. `scripts/run/experiment.sh --keep-running` keeps it live;
  `gpu/dxg/scripts/ws-metal-trial.sh` starts the view-only `beringia-viewer`.
- Boot variant `pipe+present2`:
  `beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2`.
- Full-screen stays on the existing viewer/winview process; the window presenter runs beside it.
- Windows display settings are unchanged (1920x1080 / 2560x1440 active signal as they are).
- Image edits are made on the per-run disk copy by `experiment.sh --image-patch`; never on the
  golden image. TCC for offline probes is granted by path with `tools/disk/tcc-grant.py`, and for
  an Aqua agent also with `--user`: the golden image has neither a GUI account nor a user TCC
  database, so every GUI patch runs `tools/disk/gui-user.py` first. The product path is the system
  prompt. `experiment.sh` runs one patch shell line from the repository root and appends the mount
  point as its **last argument**; the strings below consume it once through a shell function
  (`patch() { m=$1; ...; }; patch`) and do not pass `"$MNT"` to `experiment.sh` itself.
- The probe paths below are this tree's build directory
  (`$BERINGIA_WORK/wt/gpu-main/build/tools/macos`, `BERINGIA_BUILD` in `local.env`); substitute it
  if the run uses another build.

### P1 — capture-probe (first go/no-go)

Build and check the artifacts first:

```
. scripts/lib/env.sh
export BERINGIA_GATE=p1
scripts/build/artifacts.sh --gate p1
python3 -I tools/build/check_artifacts.py --gate p1
```

The pipe+present2 variant uses `BERINGIA_GATE=p1-gpu` and the same commands with
`--gate p1-gpu`.

The gate build above already produced `capture-probe`, `redwindow` and `beringia-capture` in
`$BERINGIA_BUILD/tools/macos`; do not rebuild them after the manifest is written.

One image patch applies the hosted settings (`hosted-settings.py`: the virtual keyboard as ANSI, no sleep or
screen saver; without it the first login shows the Keyboard Setup Assistant), creates the GUI
account (`gui-user.py`; the golden image has none), installs
`redwindow` (a `RunAtLoad` LaunchAgent), a second `redwindow` behind `wait-go.sh` for the window
events, and `capture-probe` with `--owner redwindow --delay 30 --fps 120 --verbose`, grants ScreenCapture by
path in the system and user TCC databases (`tcc-grant.py` and `--user`), and enables sshd:

```
scripts/run/experiment.sh --note "P1 capture-probe" --keep-running --shots 60,120,180 \
  --do "3:tools/net/beringia-net.sh up" \
  --image-patch 'patch() { m=$1; python3 -I tools/disk/hosted-settings.py "$m" && python3 -I tools/disk/gui-user.py "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 --animate 120 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow2 "tools/macos/wait-go.sh" /var/tmp/redwindow2-go --level 0 --seconds 120 --animate 120 --resize 45 --hide 55 --show 60 --close 85 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture-probe "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/capture-probe" --owner redwindow --delay 30 --seconds 60 --fps 120 --verbose "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe "$m" && python3 -I tools/disk/tcc-grant.py --user kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe "$m" && python3 -I tools/disk/remote-login.py "$m"; }; patch'
```

**Why both TCC databases and the account.** An Aqua LaunchAgent's ScreenCapture request is a
user-context request; the row that covers root daemons is in the system database only. `--user`
writes the same row into the user database, creating it from the system one (the golden image has
no account and no user database until `gui-user.py` runs). The phase-B checks then go over ssh
(password `beringia`, address from `/run/beringia/dnsmasq.leases`): kickstart
`system/com.apple.tccd`, create `/var/tmp/redwindow2-go`, and kickstart the probe agent; the
wrapper ends the steady window and runs the second `redwindow` with `--resize 45 --hide 55 --show
60 --close 85`, timed inside the probe's second stream by its `--delay 30`. Hide/show is order
out/front (the minimize equivalent for a borderless window). The second run's `preflight=1` is
the grant-survival observation.

**One session.** `--aqua` installs the program in the user's Aqua session only. `--agent` would
install it in both LoginWindow and Aqua, and two instances of the probe/agent can race for the same
windows and surfaces; the gates use `--aqua`.

**Layer 0 is required.** The shared selector (`tools/macos/sck-window.m`) drops every window whose
`windowLayer != 0`; `redwindow` defaults to `NSScreenSaverWindowLevel`, so it must be launched with
`--level 0` or the selector finds nothing and the probe exits 4. `--level` was added to
`redwindow.m` for exactly this; the default is unchanged for the bring-up uses.

**Enumeration guarantee.** `capture-probe` sleeps `--delay 30` s and then calls
`getShareableContent` exactly once. `redwindow` is installed before it as a `RunAtLoad` LaunchAgent
and its 640x400 layer-0 window must already be on screen when the delay ends; if it is not, the
probe exits 4 (`no matching window`). Exit 4 is an ordering/enumeration failure, not a TCC failure:
increase `--delay` and rerun, and do not record it as a P1 go/no-go result. No window id is needed
because `--owner redwindow` selects the window; for an explicit id, run `capture-probe --list` once
— it prints the enumerated `[i] id=... layer=... owner=...` lines and returns before
`selected id=...`, so read the id from those lines in `/var/tmp/org.beringia.capture-probe.log`.

**A capture-rate test needs an animating window.** ScreenCaptureKit delivers a real frame only
when the window's content changes; a static window gives one frame with an IOSurface and then idle
callbacks without one (the first real run: 3,447 callbacks, one with a surface). `redwindow
--animate 120` moves a layer square with Core Animation, composited by WindowServer's display link
at the 144 Hz guest mode, so the SUMMARY frame counts and the seed/dirty counters measure real
captured frames. The probe runs at `--fps 120` (V1's active-window rate); the 60 fps stream
measured a 56-58 fps plateau, testing the stream cap rather than the capture path. The gate is
>=55 frames with a surface per second, not the idle callback rate.

Required observations:

- The log shows `capture-probe: TCC preflight=1` before any stream; the grant survives
  `launchctl kickstart -k system/com.apple.tccd` and a second agent start.
- The log shows `selected id=... owner='redwindow'`; one window's SCK stream runs 60 s at
  >=55 frames with a surface per second (SUMMARY frames minus idle) with `--fps 120` and
  `--animate 120`.
- The IOSurface checksum matches the guest, seeds are distinct, and dirty rects are non-empty while
  the window changes.
- Resize, hide/show (the minimize equivalent) and close are handled without a crash or a stalled
  stream.
- PASS only if all of the above hold; otherwise this is the go/no-go failure to escalate.

### P2 — agent + `beringia-gpud` (one window)

Build and check the artifacts first:

```
. scripts/lib/env.sh
export BERINGIA_GATE=p2
scripts/build/artifacts.sh --gate p2
python3 -I tools/build/check_artifacts.py --gate p2
```

Build check (executable locally, already PASS):

```
bash tests/gpu/build-agent-check.sh
```

One image patch installs `redwindow` and the agent, then grants TCC by path. P2 has no relay, so
export `BERINGIA_CAPTURE_SINK=1` for the trial's gpud: the A3 sink acknowledges each frame at once.
Without it gpud publishes over viewer-link v2 and, with no relay, both slots fill and later frames
are counted as dropped. The agent's `--delay 20` is the ordering guarantee:

```
export BERINGIA_CAPTURE_SINK=1
scripts/run/experiment.sh --note "P2 agent one window" --keep-running \
  --do "3:tools/net/beringia-net.sh up" \
  --image-patch 'patch() { m=$1; python3 -I tools/disk/hosted-settings.py "$m" && python3 -I tools/disk/gui-user.py "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 --animate 60 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/beringia-capture" --owner redwindow --delay 20 --seconds 60 --fps 60 "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m" && python3 -I tools/disk/tcc-grant.py --user kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m" && python3 -I tools/disk/remote-login.py "$m"; }; patch'
```

**Ordering.** Both are `RunAtLoad` LaunchAgents; the agent's `--delay 20` keeps its single
enumeration after `redwindow`'s window exists. `redwindow` must be installed with `--level 0` (the
selector drops layer != 0), or no run can succeed. Exit 4 is an ordering failure, not a
capture/TCC failure: increase `--delay` and rerun (or confirm the window with the agent's
`--list`) instead of scoring P2. First isolate the transport with no window at all:
`beringia-capture --synthetic --seconds 60 --fps 60`.

Required observations:

- gpud counters `CAPTURE surfaces=1 dropped=0` (with `BERINGIA_CAPTURE_SINK=1`).
- >=55 frames/s for 60 s; the agent log reports `sent=`/`avg_fps=`/`kicks=` and exits 0.
- The agent's `started:` line reports `pointPixelScale`; V1 requires 1.00. Record it.
- Full-screen T5/T6 counters unchanged from the P0 baseline (143.5/s and the T5/T6 counts).
- Restart tccd over ssh (the patch enables sshd; the address is in `/run/beringia/dnsmasq.leases`),
  rerun, and confirm the path grant still produces `surfaces=1`; record both runs here.

### Product TCC prompt — PENDING

P1 and P2 grant screen capture by path (`tools/disk/tcc-grant.py`); they do not exercise the
product prompt (`--request` from an Aqua LaunchAgent). That path is **PENDING** until the P1b/P2b
run in `docs/research/2026-12-05-route-c-v1-acceptance.md` section 4 is recorded: first launch
prompts, approval yields `preflight=1` and a stream, and a relaunch finds the saved grant.

### P3 — relay + presenter + full-screen regression (two windows)

Build and check the artifacts first:

```
. scripts/lib/env.sh
export BERINGIA_GATE=p3
scripts/build/artifacts.sh --gate p3
python3 -I tools/build/check_artifacts.py --gate p3
```

The gate build above already produced the winview binaries; use the registered directory:

```
OUT="$BERINGIA_BUILD/tools/winview"
```

One image patch installs two `redwindow` instances (two windows) and the agent, then grants TCC:

```
scripts/run/experiment.sh --note "P3 two windows" --keep-running \
  --do "3:tools/net/beringia-net.sh up" \
  --image-patch 'patch() { m=$1; python3 -I tools/disk/hosted-settings.py "$m" && python3 -I tools/disk/gui-user.py "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow1 "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 --animate 60 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow2 "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 --animate 60 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/beringia-capture" --all --owner redwindow --delay 30 --seconds 300 "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m" && python3 -I tools/disk/tcc-grant.py --user kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m" && python3 -I tools/disk/remote-login.py "$m"; }; patch'
```

The two `redwindow`s open at the same centre; both are on-screen layer-0 windows (`--level 0`), so
`--all --owner redwindow` captures exactly those two processes' windows (surfaces 1 and 2) without
depending on other applications' windows being closed. Move one aside if distinct geometry is
wanted. `--delay 30` keeps the agent's one enumeration after both windows exist; if exit 4 still
recurs, relaunch the agent once the windows exist (see the ordering note in the P2 section) and do
not score P3 on that run.

The trial's gpud publishes over viewer-link v2 (no `BERINGIA_CAPTURE_SINK`). It prints
`viewer link v2 READY path=...`; that is the relay's `--link` path. Run the relay in the WSLg
**system distribution** (`wsl.exe --system`, user `wslg`), which mounts `/mnt/shared_memory` and
shares `/mnt/wslg` with the user distribution (the user tree is at `/mnt/wslg/distro`):

```
<vail-relay2> --link /mnt/wslg/beringia-vail2.sock --section beringia-vail2 \
    --mount /mnt/shared_memory --port 47839 --vm <VM-GUID>
```

The relay prints `VAIL2_RELAY_READY file=... path=...`; `path=` is the Windows object
(`WSL\<VM-GUID>\wslg\<name>`) and is the source of truth for the presenter. On Windows, beside the
existing full-screen process:

```
beringia-presenter.exe --section beringia-vail2 --control-port 47839 --vm <VM-GUID> --seconds 240
```

With `--vm` and a `--section` without a backslash, the presenter derives
`WSL\<VM-GUID>\wslg\<section>` itself; the relay's printed `path=` can be passed verbatim instead.

Required observations:

- `CAPTURE surfaces=2`; each window >=55 frames/s from the presenter's per-surface
  `presenter: surface id=N presented=COUNT` line (and/or the relay's `published=`), not from gpud's
  aggregate `CAPTURE` counters alone. Both per-surface counts must grow.
- `unknown=0` is the **full-screen** stats line (`display_stats`: `sent=... unknown=...`); the
  capture path has no unknown counter. The window path's counters are gpud's `CAPTURE ... dropped=0`
  and the relay's `VIEWER_LINK2 ... dropped=`/`acks=`. A bounded drop of NEW frames is allowed only
  when the log proves no OLD frame was overwritten; an unacknowledged slot is never reused.
- Full-screen T5/T6 counters unchanged and the full-screen rate still about 143.5/s while both
  windows run.
- No duplicate, stale or wrong-epoch ACK; presenter RSS flat.
- Input observation: click a known point in window A, type a known string, and verify the guest
  focused the expected window; then click a point of A covered by B and confirm B receives it.
  V1 input is global HID routing (no per-surface targeting).
- T-P2 uses one window (`surfaces=1`); T-P3 uses two windows (`surfaces=2`).

### Soak — 30 minutes (real gate only)

`python -I tests/gpu/route-c-e2e.py --soak 1800` prints this procedure and exits 2 locally; it never
runs a fake soak. On the run-queue machine, keep the P3 setup (two windows, full-screen viewer,
relay, presenter) running for 1800 s without a restart, sampling every 60 s:

- presenter RSS and thread/handle counts, and each surface's `presenter: surface id=N presented=`;
- gpud's `CAPTURE` lines (surfaces, dropped, partial, stalled, acks) and `VIEWER_LINK2` lines;
- the full-screen stats line's `unknown=` counter and T5/T6 counters/frame rate.

Required observations: 1800 s continuous with no crash or restart; RSS and slot counts bounded and
flat (no monotonic growth, no unACKed-slot growth); both window per-surface `presented=` counts and
the full-screen rate hold; the full-screen `unknown=` stays 0 throughout. Record run id, commit,
commands and observations here before the next boot.

## Runner behaviour and limits

- `--list` prints the six stage names and exits 0. `--real` prints this checklist (and writes
  `real-run-checklist.txt` when `--out` is given) and exits 0; it never boots, never calls `runq`
  and never starts a VM.
- `--soak SECONDS` is a real-gate-only mode: it prints the soak procedure (and `soak-checklist.txt`
  when `--out` is given) and exits 2. It does not fake a local soak, because a fake-producer soak
  would not exercise the guest, gpud or the real VAIL section.
- `--self-test` runs one stage pointed at a nonexistent binary and asserts that the runner prints
  `FAIL capture-ring`, prints the failure tail, writes the missing-binary message to the log, and
  exits 1. It is committed so the failure path stays covered.
- Default mode builds, then runs the six stages in order; `--skip-build` skips the runner's build
  steps (a stage may still build its own binaries). A build failure prints the failing step, marks
  the stages not run and exits 1.
- `--out` must be outside the repository; the runner refuses (exit 2) rather than write logs into
  the tree. Logs and `summary.txt` go under `--out`; a failing stage's last 40 lines are printed,
  so a failure is never hidden.
- `--distro` selects the WSL distribution and `--repo` the WSL repository path; both are forwarded
  to `vail2_present_test.py` when it has to build the Windows binaries.
- On timeout the child is started in its own session/process group and the group is killed
  (`taskkill /T` on Windows). A Linux process already running under WSL may outlive a killed
  `wsl.exe`; the stage is still reported FAIL with its log, so the timeout is visible.
- The full runner must be started from Windows (Git Bash or PowerShell): `vail2-present` opens real
  windows. From a WSL shell stages 1-4 run natively and stage 5 reports that it needs Windows.

## References

- `docs/research/2026-12-05-route-c-capture-plan.md`
- `docs/superpowers/plans/2026-12-05-route-c-v1.md`
- `tools/winview/README.md`
- `tools/disk/README.md`
