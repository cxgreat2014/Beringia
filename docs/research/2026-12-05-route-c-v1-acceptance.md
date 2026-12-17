<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Route C V1 acceptance and status (2026-12-05)

Status: **every local build and loopback stage PASS; every real gate PENDING.** This note is
the C4 productization record: the per-task acceptance table, the exact pending real-run
commands, the V1 behaviour and limits, and the install/fallback instructions. It records what
was actually run on this machine and nothing more.

No macOS guest was booted for this note, `runq` was not used, no VM was started, and no Apple
binary or pseudocode is included. A local PASS is evidence for the local suite only; it is not
evidence for capture-probe, capture-agent, capture-presenter or the soak. The real gates need the run-queue machine and the user's
authorization, and they must be run there before V1 is called accepted.

Names (2026-12-12): the four gates are `capture-probe`, `capture-agent`, `capture-presenter` and `capture-soak`.
Until that day they were called P1, P2, P3 and Soak, and records and plans from before keep those names. The
capture probe on the GPU display path is the display acceptance test (`tests/acceptance/display-acceptance.sh`,
gate `display-acceptance`, until then `p1-gpu`).

Branch `work-144hz`; C3's work completed at `c6b9efb`, the base for C4. C4's documentation
commit is `0df1e0d`; it adds this note, its machine check (`route-c-docs-check.py`, since the Rust migration's
step 9b `cargo xtask docs route-c`) and the
README/current-issues updates. The review pass that follows updates the same files.

After the final whole-branch review, the fix wave (commit `6f1e8fd`) wired gpud's capture
registry to the real viewer-link v2 server (previously the A3 sink was the only path, so capture-presenter's
socket could not exist), added the integrated `capture-chain` stage, validated each frame's
`total_len == stride * height` before assembly, reduced gpud's capture poll to 1 ms, added the
agent's `--delay`/`--seconds 0` and the product `KeepAlive`, and corrected the capture-presenter
distribution/object-path, product-TCC and input claims below. The 1 ms poll is what drains a
capture ring: gpud does not announce `BGR_WAIT_DATA` for one, so the agent's doorbell kick is
never armed and `kicks=` stays 0 (that plumbing is reserved/defensive, not an active wake-up).
Every local stage was re-run at that commit (6/6); the real capture-probe/capture-agent/capture-presenter/capture-soak gates remain PENDING.

## 1. What V1 delivers

V1 shows guest windows on the Windows desktop beside the unchanged full-screen stream. (Since the Rust migration's
step 3, 2026-12-13: `vail-relay2` is `beringia-relay` (crates/relay) and `beringia-presenter` is `beringia-windows.exe`
(crates/windows), which also shows the full-screen stream, surface 0, in its desktop window, in place of the WSLg
viewer; the input goes up viewer link v2 to gpud. The text below keeps V1's names.)

1. `beringia-capture` (guest) captures each on-screen layer-0 window with the public
   ScreenCaptureKit API and sends whole frames over a dedicated **capture ring** to
   `beringia-gpud`. The capture ring is a separate open flag and never forks the Metal serving
   process.
2. gpud holds each surface in two acknowledged slots, assembles chunked frames (a 1920x1080
   frame is 8.29 MB, larger than the 4 MiB ring), drops an incomplete frame whole, validates that
   `total_len == stride * height` at the frame's first chunk (a malformed frame is dropped whole,
   never copied), and publishes the newest complete frame over **viewer-link v2** to `vail-relay2`.
   gpud prints `viewer link v2 READY path=...` for the relay. For a capture-only test with no
   relay (capture-agent), `BERINGIA_CAPTURE_SINK=1` selects the old A3 sink, which acknowledges each frame at
   once; that is a test/debug mode, not the product path, and a default run without a relay drops
   frames rather than pretending they were shown.
3. `vail-relay2` runs in the WSLg **system distribution**, maps gpud's viewer-link v2 pool and
   writes the frames into a **VAIL v2** multi-surface section; ACKs travel back
   `{surface_id, frame, epoch}` and an unacknowledged slot is never overwritten (the relay's
   500 ms stall policy is the bounded exception).
4. `beringia-presenter` maps the section read-only on Windows and gives each surface one
   borderless, movable, topmost Win32 window with its own D3D11 flip swapchain. It ACKs a frame
   only after Present returns, and forwards mouse/keyboard input to the guest.

Surface 0 is reserved for the existing full-screen display ring. The window path never touches
it: the full-screen B7 state machine and its presenter are unchanged, and the window presenter
is additive. Without the presenter (or without the agent/relay), windows simply do not appear;
the full-screen stream is unaffected.

## 2. Acceptance status per task

`PASS` below means the named local suite ran and passed on this machine. The real-gate column is
deliberately PENDING everywhere; see section 4.

| Task | Delivered | Commit(s) | Local evidence (this machine) | Real gate |
|---|---|---|---|---|
| A1 | capture wire format and chunked ring parser | `795a40b` | `capture-ring-test`: 8.29 MB through a 64 KiB ring, checksum, `-EINVAL`/`-EPIPE`/`-ETIMEDOUT`; final sizes are meta 72 B / frame 96 B after C0 | PENDING |
| A2 | capture open path: guest flag, host mask, gpud routing | `6226f08` | `test-loopback.sh capture-open` PASS (the script was in gpu's remote directory then; `crates/gpud/scripts/test-loopback.sh` since the Rust migration's step 2); the kmod case is written but not run here (this WSL has no matching module headers) | PENDING |
| A3 | gpud per-surface two-slot state machine | `6f65378`, `c1a7559`, `59b02a1` | `capture-surface-test` 11/11: assembly, partial drop, epoch, ACK, 500 ms STALLED, per-ring unmap, `total_len == stride * height` and geometry validation (bad frames dropped whole) | PENDING |
| A4 | ScreenCaptureKit capture agent | `5c3be36`, `91b92a0` | `tests/gpu/build-agent-check.sh` PASS (cross-build, Mach-O magic, ScreenCaptureKit/IOSurface, usage strings) | PENDING |
| B1 | viewer-link v2 multi-surface pool and ACK | `5090b10`, `7d91808` | `viewer-link2.sh` PASS (SETUP/FRAME/UNMAP, ACK, reconnect, 25 runs; its C server half is now `crates/gpud/src/display/link2.rs`, tested by `crates/gpud/tests/link2.rs`) | PENDING |
| B2 | vail-relay v2 and ACK forwarding | `8fb5e30`, `2522165` | `vail_relay2_test.py` PASS (surfaces, seqlock, ACK forwarding, stall, input records; the relay is `crates/relay` since the Rust migration's step 3, tested by `crates/relay/tests/relay.rs`) | PENDING |
| B3 | Windows VAIL v2 mapper and fake producer | `6450c21` | `vail2_present_test.py` mapper phases PASS (missing/corrupt section rejected; `crates/windows/tests/section.rs` since step 3) | PENDING |
| C1 | multi-surface native presenter | `fff78c0` | `vail2_present_test.py` presenter phases PASS (one HWND per surface, Present-then-ACK, no surface-0 window; `crates/windows` since step 3, `crates/windows/tests/surfaces.rs`) | PENDING |
| C0 | guest window origin across every layer | `32a714c` | four suites plus `tests/gpu/build-agent-check.sh` PASS with `BGR_CAPTURE_VERSION 2` | PENDING |
| C2 | window lifecycle and input bridge | `f2f54b8`, `a4d23fd`, `7a14b57`, `2ce547a` | presenter lifecycle/input/eviction phases and the relay input phase PASS; Alt+F11 and bare-F11 repeat sequences covered | PENDING |
| C3 | end-to-end runner and real-run checklists | `9a36f09`, `e7ad559`, `c6b9efb` | `route-c-e2e.py`: 6/6 local stages PASS (including the new `capture-chain`); missing-binary failure path, `--list`, `--real`, `--soak` refusal PASS (the runner is `cargo xtask route-c-e2e` since the Rust migration's step 9b, `xtask/src/route_c_e2e.rs`) | PENDING |
| C4 | acceptance note, docs check, install/fallback docs | `0df1e0d` (base `c6b9efb`) | `route-c-docs-check.py` PASS (also with its build-root options; `cargo xtask docs route-c` since step 9b, `xtask/src/route_c_docs.rs`); C3 runner re-run (section 3) | PENDING |

The task reports under `.superpowers/sdd/2026-12-05-route-c-v1/` hold the full per-task
evidence (RED/GREEN output, review rounds and deferred minors). The deferred minors are not
acceptance failures; the real gates remain the release condition.

## 3. Local verification (repeatable, no guest)

### 3.1 The six stage suites

In WSL, in the repository; the `windows` stage reaches real HWNDs through WSL's interop. (Until the Rust
migration's step 9b the runner was `route-c-e2e.py`, started from Windows, which ran the Linux stages through
`wsl.exe -d Ubuntu-24.04 --exec bash -lc ...`.)

```
cargo xtask route-c-e2e --out "$BERINGIA_WORK/build/route-c/e2e"
```

The runner builds with `cargo xtask gpud`, `tests/gpu/build-agent-check.sh` and
`cargo xtask windows` (before the Rust migration's step 3, the C/C++ relay and presenter's `build.sh`), then runs:

| Stage | Suite | Covers |
|---|---|---|
| `capture-ring` | `tools/macos/test/capture_ring_test.c` | chunk send/parse, `-EPIPE`, `-ETIMEDOUT`, the kick callback (unit-level; gpud does not arm it for capture rings), 1080p through a 64 KiB ring |
| `capture-surface` | `crates/gpud/tests/capture_surface.rs` | two-slot registry, partial frames, epoch, ACK, 500 ms STALLED, `total_len == stride * height` and geometry validation |
| `capture-chain` | `tests/gpu/route-c-chain.sh` | capture ring -> real gpud loopback -> real viewer-link v2 -> fake relay: SETUP/FRAME/UNMAP/ACK, frame-1 checksum, 1080p >=55 fps end to end |
| `viewer-link2` | `crates/gpud/tests/link2.rs` | viewer-link v2's daemon end: SETUP/FRAME/UNMAP, ACK, one relay, the reconnect replay |
| `relay` | `crates/relay/tests/relay.rs` | relay into VAIL v2, ACK forwarding, stall, input up the link, the instance lock |
| `windows` | `cargo xtask test-windows` (`crates/windows/tests`) | the window, one window per surface, Present-then-ACK, lifecycle, eviction, the desktop window |

The final whole-branch fix added `capture-chain`: before it, gpud's capture path stopped at the
A3 sink and no code created the v2 server, so capture-presenter's socket could not exist. The chain stage starts
the real `beringia-gpud` on its loopback device, publishes 1080p frames through the real capture
ring and registry, and has a fake relay assert SETUP, FRAME pixels, ACK, and both UNMAP paths
(explicit UNMAP, epoch change and ring close). Its measured rate is printed; the floor is 55 frames/s.

The v2 socket path was checked across distributions without a guest: gpud bound
`/mnt/wslg/beringia-vail2.sock`, a `vail-relay2` started with `wsl.exe --system` (the WSLg system
distribution) attached to it, and its `VAIL2_RELAY_DONE` line reported `setups=1`. That proves the
path and the peer credentials; it is not capture-presenter (no guest frames and no presenter).

C3's recorded result was 5/5 at `9a36f09`; the C3 hardening at `e7ad559` and `c6b9efb` changed
the checklists and the runner only. C4 re-ran those five stages at the C4 commit with 5/5
PASS (logs outside git, under `$BERINGIA_WORK/build/route-c/e2e-c4/`, and again under
`$BERINGIA_WORK/build/route-c/e2e-c4b/` after the review fixes). The final fix wave re-ran all
six stages at `6f1e8fd` with 6/6 PASS; `capture-chain` printed
`frame 1 sum=045cd43a38f45383; 65 frames, 100.5 fps, kicks=0 over the 1080p rate case`, and
gpud's `capture check ... frame=1 ... sum=045cd43a38f45383` matched it. `kicks=0` is the expected
value: the 1 ms drain, not the doorbell, moves capture frames. The runner always
reports capture-probe/capture-agent/capture-presenter/capture-soak as PENDING in its summary, whatever the local stages say.

The stage runners can also be invoked one at a time; the plan's per-stage commands are:

```
cargo xtask gpud && "$BERINGIA_GPUD_OUT/capture-ring-test"
cargo test -p beringia-gpud --test capture_surface
bash tests/gpu/route-c-chain.sh
cargo test -p beringia-gpud --test link2
cargo test -p beringia-relay
cargo xtask test-windows
```

### 3.2 Documentation check

```
cargo xtask docs route-c
```

It parses the fenced commands and backticked paths of this note, `crates/windows/README.md`, `crates/relay/README.md`,
`tools/disk/README.md` and `docs/current-issues.md`, requires every repository-relative path
to exist (a first segment one edit away from a repository root, such as `toolz` for `tools`, is
a failure; an unrecognized prefix is warned), requires both the capture-probe/capture-agent/capture-presenter/capture-soak table and every
per-task "Real gate" cell to stay PENDING, and runs `cargo xtask route-c-e2e --help`, `--list`
and `--real` (in its own process). It never boots, never calls
runq and never runs a stage. A missing path, a gate wrongly marked PASS or a failing probe
exits nonzero.

The C3 runner's builds write two separate roots: `cargo xtask gpud` puts the capture test binaries in
`$BERINGIA_GPUD_OUT`, and `cargo xtask windows` the Windows side in `$BERINGIA_BUILD/windows` (until the
Rust migration's step 3 the runner put the `winview` binaries under its `--out`). The checker takes both
explicitly:

```
cargo xtask docs route-c --gpud-dir "$BERINGIA_GPUD_OUT" --windows-dir "$BERINGIA_BUILD/windows"
```

Either option may be omitted; without both, the artifact check is skipped.

## 4. Real-run gates - ALL PENDING

Nothing below has been run. capture-probe is the first go/no-go: if it fails, stop and evaluate C2/C3
before building or running capture-agent/capture-presenter.

| Gate | Status | What must be observed |
|---|---|---|
| capture-probe | PENDING | capture-probe: TCC preflight=1, one `redwindow` selected at layer 0, 60 s at >=55 frames/s, IOSurface checksum matches, resize/minimize/close handled |
| capture-agent | PENDING | agent + gpud: `CAPTURE surfaces=1 dropped=0`, >=55 frames/s for 60 s, full-screen T5/T6 unchanged, path grant survives a tccd restart |
| capture-presenter | PENDING | two windows (the `--all --owner redwindow` pair): `CAPTURE surfaces=2`, each >=55 frames/s from the presenter's per-surface `presented=` and/or the relay's `published=`, full-screen stats `unknown=0`, capture `dropped=0`, full-screen still about 143.5/s, ACKs one-to-one, presenter RSS flat, the input observation in section 4 |
| capture-soak | PENDING | the capture-presenter setup for 1800 s: no crash/restart, RSS and slots bounded and flat, both window rates and the full-screen rate hold |
| Product TCC (capture-probe and capture-agent with the product prompt) | PENDING | install with `--request`; approve the prompt; confirm `preflight=1` and a stream; relaunch and confirm the saved grant (section 4) |

### Preconditions for every gate

- Run on the run-queue machine with the user's authorization. `runq` only; never headless.
- Keep the trial's normal live viewer on: `scripts/run/experiment.sh --keep-running`, or
  `gpu/dxg/scripts/ws-metal-trial.sh` with its view-only viewer.
- Boot variant `pipe+present2`:
  `beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2`.
- Full-screen stays on the existing viewer/winview process; the window presenter runs beside it.
- Windows display settings are unchanged (1920x1080 / 2560x1440 active signal as they are).
- Image edits are made on the per-run disk copy by `experiment.sh --image-patch`, never on the
  golden image. `experiment.sh` runs one patch shell line from the repository root and appends
  the mount point as its **last argument**; the strings below consume it once through a shell
  function (`patch() { m=$1; ...; }; patch`) and never pass `"$MNT"` to `experiment.sh` itself.
- The probe paths below are this tree's build directory
  (`$BERINGIA_WORK/wt/gpu-main/build/tools/macos`, `BERINGIA_BUILD` in `local.env`); substitute
  it if the run uses another build.

### capture-probe (first go/no-go)

Build and check the artifacts first; the run's preflight repeats the check before boot:

```
. scripts/lib/env.sh
export BERINGIA_GATE=capture-probe
scripts/build/artifacts.sh --gate capture-probe
python3 -I tools/build/check_artifacts.py --gate capture-probe
```

The pipe+present2 variant uses `BERINGIA_GATE=display-acceptance` with the same two commands and
`--gate display-acceptance`; it also requires the four GPU boot tokens and `system.cryptex.img`.

The gate build above already produced `capture-probe`, `redwindow` and `beringia-capture` in
`$BERINGIA_BUILD/tools/macos`; do not rebuild them after the manifest is written.

One image patch applies the hosted settings (`hosted-settings.py`: the virtual keyboard as ANSI, no sleep,
no screen saver), creates the GUI account (`gui-user.py`), installs `redwindow` (a `RunAtLoad`
LaunchAgent), a second `redwindow` behind `wait-go.sh` for the window events, and `capture-probe`
with `--owner redwindow --delay 30 --fps 120 --verbose`, grants ScreenCapture by path in the system and the
user TCC database (`tcc-grant.py`, then `--user`), and enables sshd (`remote-login.py`):

```
scripts/run/experiment.sh --note "capture-probe" --keep-running --shots 60,120,180 \
  --do "3:tools/net/beringia-net.sh up" \
  --image-patch 'patch() { m=$1; python3 -I tools/disk/hosted-settings.py "$m" && python3 -I tools/disk/gui-user.py "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 --animate 120 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow2 "tools/macos/wait-go.sh" /var/tmp/redwindow2-go --level 0 --seconds 120 --animate 120 --resize 45 --hide 55 --show 60 --close 85 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture-probe "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/capture-probe" --owner redwindow --delay 30 --seconds 60 --fps 120 --verbose "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe "$m" && python3 -I tools/disk/tcc-grant.py --user kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe "$m" && python3 -I tools/disk/remote-login.py "$m"; }; patch'
```

**The GUI account and the user TCC database are per-run.** The golden image carries neither the
account nor a user TCC database, so `gui-user.py` (uid 501, automatic login) must run in every GUI
patch; without it no Aqua LaunchAgent starts. Without `hosted-settings.py` the first login also
shows the Keyboard Setup Assistant (the virtual keyboard is unidentified): the 2026-12-05 capture-probe
attempt sat on that pane. An Aqua agent's ScreenCapture request is a
user-context request, which a row in the system database does not cover, hence the second
`tcc-grant.py --user` (it creates the user database from the system one). `remote-login.py` leaves
password logins on for the test account (`beringia`), and the `beringia-net.sh up` action is the
guest's address source (`/run/beringia/dnsmasq.leases`); both are for the phase-B checks, not the
product.

`--aqua` installs one LaunchAgent in the user's Aqua session only. `--agent` would install the same
program in both the LoginWindow and Aqua sessions, and the two instances would race for the same
window/surfaces; the gates use `--aqua`.

**Layer 0 is required.** The shared selector (`tools/macos/sck-window.m`) drops every window
whose `windowLayer != 0`; `redwindow` defaults to `NSScreenSaverWindowLevel`, so it must be
launched with `--level 0` or the selector finds nothing and the probe exits 4.

**Enumeration guarantee.** `capture-probe` sleeps `--delay 30` s and then calls
`getShareableContent` exactly once. `redwindow` is installed before it as a `RunAtLoad`
LaunchAgent and its 640x400 layer-0 window must already be on screen when the delay ends; if it
is not, the probe exits 4 (`no matching window`). Exit 4 is an ordering/enumeration failure, not
a TCC failure: increase `--delay` and rerun, and do not record it as a capture-probe go/no-go result. No
window id is needed because `--owner redwindow` selects the window; for an explicit id, run
`capture-probe --list` once - it prints the enumerated `[i] id=... layer=... owner=...` lines
and returns before `selected id=...`.

**Cold-start retry.** The probe's first `startCapture` can time out while the login session is
still settling. It starts with `--start-timeout` 45 s and `--start-attempts` 2 (Task 4), so a
first attempt may time out and a second may start. A log that reaches
`start attempt 2/2: started` records the retry; `start attempt 1/2: started` did not need one.
The 2026-12-06 run started on attempt 1/2 in both phases; the 2026-12-05 phase-A timeout under
the old 10 s window did not recur.

**Second start and window events (phase B).** After the first run, over ssh to the guest's lease
address as `beringia` (password `beringia`): restart tccd by process (`pkill -x tccd`; launchd
relaunches it), confirming the pid changed, then `touch /var/tmp/redwindow2-go` and
`launchctl kickstart -k gui/501/org.beringia.capture-probe`.
`wait-go.sh` then ends the steady `redwindow` and starts the second one with `--resize 45
--hide 55 --show 60 --close 85`; the probe's `--delay 30` puts those events inside its second
stream. `--hide`/`--show` are order out/front (a borderless window cannot be miniaturized), the
minimize-equivalent check. The second run's `preflight=1` is the grant-survival observation.
`--verbose` makes every frame log its `rows=` checksum and `dirty=` count, so a steady run can be
checked against the redwindow's known top-left red and middle-row green.

**tccd restart by process (2026-12-06 run).** The 2026-12-06 controlled run's
`launchctl kickstart -k system/com.apple.tccd` answered
`Could not find service "com.apple.tccd" in domain for system`, so the daemon never restarted; the
service label/domain is not assumed again. `display-acceptance.sh` now restarts tccd by process: `pgrep -x
tccd` before, `sudo pkill -x tccd`, and `pgrep -x tccd` 2 s later; it writes `before=... after=...`
to `tccd-restart.log` and `tccd_restarted=1` to `summary.txt` only when both pids exist and differ.
`tests/acceptance/display_check.py` requires the marker when it is present and falls back to the
`tccd-restart.log` heuristic for older evidence, so a rerun has to show a clean restart before the
capture-probe gate row can change.

**A capture-rate test needs an animating window.** ScreenCaptureKit delivers a real frame only
when the window's content changes: a static window gives one frame with an IOSurface and then
`status=idle` callbacks without one (the first real run: 3,447 callbacks, one with a surface).
`redwindow --animate 120` moves a layer square with Core Animation (composited by
WindowServer's display link at the 144 Hz guest mode, as a real window animates), so the SUMMARY's
frame counts, `seed_changes=` and `dirty=` measure real captured frames. The probe runs at
`--fps 120` (V1's active-window rate): the 60 fps stream measured a 56-58 fps plateau, i.e. it was
testing the stream cap, not the capture path. The gate is >=55 frames with a surface per second,
not the idle callback rate.

Required observations:

- The log shows `capture-probe: TCC preflight=1` before any stream; the grant survives a tccd
  process restart (`pkill -x tccd`, launchd relaunches it; `tccd_restarted=1`) and a second agent
  start.
- The log shows `selected id=... owner='redwindow'`; one window's SCK stream runs 60 s at
  >=55 frames with a surface per second (SUMMARY frames minus idle, `avg_fps`) with `--fps 120`
  and `--animate 120` on the window.
- The IOSurface checksum matches the guest, seeds are distinct, and dirty rects are non-empty
  while the window changes.
- Resize, hide/show (the minimize equivalent) and close are handled without a crash or a stalled
  stream.
- PASS only if all of the above hold; otherwise this is the go/no-go failure to escalate.

**Evidence and checkers.** `display-acceptance.sh` leaves one evidence directory per run under
`$BERINGIA_WORK/acceptance/display-*`. Judge it with both tools:

```
python3 -I tools/debug/rates.py EVIDENCE_DIR
python3 -I tests/acceptance/display_check.py --evidence EVIDENCE_DIR
```

`rates.py` prints the probe A/B rates, seed changes per second, guest presents per second (with
its basis), viewer fps and gpud `display_process`. `display_check.py` prints `PENDING` with one reason
per line (exit 2) or a passing exit 0, and now covers the tccd-restart and window-hide rules, not
only the rate. A `PENDING` from `display_check.py` (or a `rates.py` parse that cannot produce the three
rates) leaves the capture-probe gate row PENDING.

### capture-agent - agent + beringia-gpud (one window)

Build and check the artifacts first:

```
. scripts/lib/env.sh
export BERINGIA_GATE=capture-agent
scripts/build/artifacts.sh --gate capture-agent
python3 -I tools/build/check_artifacts.py --gate capture-agent
```

Build check (executable locally, already PASS):

```
bash tests/gpu/build-agent-check.sh
```

One image patch installs `redwindow` and the agent, then grants TCC by path. The agent gets a
`--delay 20` so its single enumeration happens after `redwindow`'s window exists:

```
export BERINGIA_CAPTURE_SINK=1      # capture-agent has no relay: the A3 test sink acknowledges each frame
scripts/run/experiment.sh --note "capture-agent agent one window" --keep-running \
  --do "3:tools/net/beringia-net.sh up" \
  --image-patch 'patch() { m=$1; python3 -I tools/disk/hosted-settings.py "$m" && python3 -I tools/disk/gui-user.py "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 --animate 60 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/beringia-capture" --owner redwindow --delay 20 --seconds 60 --fps 60 "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m" && python3 -I tools/disk/tcc-grant.py --user kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m" && python3 -I tools/disk/remote-login.py "$m"; }; patch'
```

`BERINGIA_CAPTURE_SINK=1` is inherited by the trial's `beringia-gpud` and selects the A3 sink:
the frame reaches the registry and is acknowledged at once, exactly as A3/capture-agent measured before
viewer-link v2 existed. It is a capture-only test mode. Without it gpud publishes over
viewer-link v2 and, with no relay connected, both slots fill and later frames are counted as
dropped (`CAPTURE dropped=`), which is the correct product default and not a capture-agent failure.

**Ordering.** Both are `RunAtLoad` LaunchAgents; the agent's `--delay 20` is what keeps capture-agent from
racing its own window. `redwindow` must be installed with `--level 0` (the selector drops
layer != 0), or no run can succeed. Exit 4 is an ordering/enumeration failure, not a capture/TCC
failure: increase `--delay` and rerun (or confirm the window with the agent's `--list`) instead of
scoring capture-agent. First isolate the transport with no window at all:
`beringia-capture --synthetic --seconds 60 --fps 60`.

Required observations:

- gpud counters `CAPTURE surfaces=1 dropped=0` (with `BERINGIA_CAPTURE_SINK=1`).
- >=55 frames/s for 60 s; the agent log reports `sent=`/`avg_fps=` and exits 0 (`kicks=` stays 0:
  the capture doorbell is not armed, gpud drains at 1 ms).
- The agent's started lines report the real `pointPixelScale`; V1 requires 1.00. Record it.
- Full-screen T5/T6 counters unchanged from the P0 baseline (143.5/s and the T5/T6 counts).
- Restart tccd over ssh (the patch enables sshd; the address is in `/run/beringia/dnsmasq.leases`),
  rerun, and confirm the path grant still produces `surfaces=1`; record both runs
  in `docs/research/2026-12-05-route-c-update.md`.

### capture-presenter - relay + presenter + full-screen regression (two windows)

Build and check the artifacts first:

```
. scripts/lib/env.sh
export BERINGIA_GATE=capture-presenter
scripts/build/artifacts.sh --gate capture-presenter
python3 -I tools/build/check_artifacts.py --gate capture-presenter
```

The gate build above already produced the Windows side (`cargo xtask windows`); use the registered directory:

```
OUT="$BERINGIA_BUILD/windows"
```

One image patch installs two `redwindow` instances (two windows) and the agent, then grants TCC:

```
scripts/run/experiment.sh --note "capture-presenter two windows" --keep-running \
  --do "3:tools/net/beringia-net.sh up" \
  --image-patch 'patch() { m=$1; python3 -I tools/disk/hosted-settings.py "$m" && python3 -I tools/disk/gui-user.py "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow1 "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 --animate 60 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow2 "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 --animate 60 "$m" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/beringia-capture" --all --owner redwindow --delay 30 --seconds 300 "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m" && python3 -I tools/disk/tcc-grant.py --user kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m" && python3 -I tools/disk/remote-login.py "$m"; }; patch'
```

The two `redwindow`s open at the same centre; both are on-screen layer-0 windows (`--level 0`),
so `--all --owner redwindow` captures exactly those two processes' windows (surfaces 1 and 2)
without depending on every other layer-0 window being closed. Move one aside if distinct geometry
is wanted. `--all` with no `--fps` gives the frontmost application's windows 120 fps and the
others 60. `--delay 30` keeps the agent's one enumeration after both windows exist.

**Ordering.** Both `redwindow` instances and `beringia-capture` are `RunAtLoad` LaunchAgents. The
agent's `--delay 30` is the ordering guarantee; if exit 4 still recurs (enumeration before the
windows), rerun the experiment or relaunch the agent with
`launchctl kickstart -k gui/$(id -u)/org.beringia.capture` once the windows exist, and do not
score capture-presenter on an exit-4 run. `redwindow` must be installed with `--level 0` (the selector drops
layer != 0), or no run can succeed.

gpud prints `viewer link v2 READY path=...` when it starts: that is the relay's `--link` path
(the default on a WSLg machine is `/mnt/wslg/beringia-vail2.sock`, which both WSL distributions
see). Run the relay in the WSLg **system distribution**, not the user distribution: it is that
distribution which mounts `/mnt/shared_memory` and where `/mnt/wslg` carries the socket
(`wsl.exe --system`; the user distribution's binaries are visible under `/mnt/wslg/distro`):

```
wsl.exe --system -u wslg -- /mnt/wslg/distro$OUT/beringia-relay --instance 0 --vm <VM-GUID>
```

The relay prints `VAIL2_RELAY_READY file=... path=...`. `path=` is the Windows section object
(`WSL\<VM-GUID>\wslg\<name>` under the current session's `BaseNamedObjects`), which
`beringia-windows.exe --instance 0 --vm <VM-GUID>` opens itself: it shows the desktop (surface 0)
in its window and the captured windows beside it. `scripts/lib/display.sh` starts both as the desktop
entry does.

Required observations:

- `CAPTURE surfaces=2`; each window >=55 frames/s.
- `unknown=0` refers to the **full-screen** stats line (`display_stats`: `sent=... unknown=...`);
  the capture path has no `unknown` counter. The window path's equivalents are gpud's
  `CAPTURE ... dropped=0` line and the relay's `VIEWER_LINK2 ... dropped=0` / `acks=` lines. A
  bounded drop of NEW frames is allowed only when the log proves no OLD frame was overwritten;
  an unacknowledged slot is never reused.
- Per-window rate comes from the presenter's per-surface line
  `presenter: surface id=N presented=COUNT` (its `presented=` counter is the number of frames
  that reached the screen), and/or the relay's `published=` growth; gpud's `CAPTURE` counters are
  aggregate and only prove capture. Both per-surface `presented=` counts (one per surface) must
  grow over the run.
- Full-screen T5/T6 counters unchanged and the full-screen rate still about 143.5/s while both
  windows run.
- No duplicate, stale or wrong-epoch ACK; presenter RSS flat.
- Input observation: click a known point in window A, type a known string, and verify the guest
  focused the expected window (e.g. the redwindow or a terminal brought forward). Then click a
  point of window A that is covered by window B: the click reaches B, the window on top. Record
  both, because V1 input is global HID routing (see section 5).
- capture-agent uses one window (`surfaces=1`); capture-presenter uses two windows (`surfaces=2`).

### capture-soak - 30 minutes (real gate only)

`cargo xtask route-c-e2e --soak 1800` prints this procedure and exits 2 locally; it
never runs a fake soak. On the run-queue machine, keep the capture-presenter setup (two windows, full-screen
viewer, relay, presenter) running for 1800 s without a restart, sampling every 60 s:

- presenter RSS and thread/handle counts;
- gpud `CAPTURE` lines (surfaces, dropped, partial, stalled, acks) and `VIEWER_LINK2` lines;
- full-screen T5/T6 counters and frame rate.

Required observations: 1800 s continuous with no crash or restart; RSS and slot counts bounded
and flat (no monotonic growth, no unACKed-slot growth); both window rates (presenter per-surface
`presented=`, not only gpud's aggregate `CAPTURE` line) and the full-screen rate hold; the
full-screen stats line keeps `unknown=0` throughout, and gpud's `CAPTURE` and `VIEWER_LINK2`
lines keep `dropped=` bounded/flat. Record run id, commit, commands and observations in
`docs/research/2026-12-05-route-c-update.md` before the next boot.

### Product TCC prompt (capture-probe and capture-agent with the product prompt) - PENDING

The capture-probe/capture-agent runs above grant screen capture **by path** (`tools/disk/tcc-grant.py`); they never
exercise `CGRequestScreenCaptureAccess` from an Aqua LaunchAgent, which is the product path.
This is not delivered or verified yet: it is PENDING until the following run is recorded.

1. Install the agent as the product LaunchAgent, with the prompt requested on its first launch
   and no time limit (it runs until stopped; `KeepAlive` restarts it after a crash). The same
   per-run patch creates the GUI account first (`tools/disk/gui-user.py "$MNT"`); no tcc-grant row
   is used (the prompt is the path under test):

   ```
   python3 -I tools/disk/probe-daemon.py --aqua --keepalive org.beringia.capture \
     "$BERINGIA_BUILD/tools/macos/beringia-capture" --all --owner redwindow --delay 20 \
     --seconds 0 --request "$MNT"
   ```

2. Boot the run; approve the Screen Recording prompt for `beringia-capture`. Confirm
   `/var/tmp/org.beringia.capture.log` shows `TCC preflight=0 request=1` on the first launch
   and then `preflight=1`, and that a stream starts (`started:` lines and `sent=` growth).
3. Relaunch (`launchctl kickstart -k gui/$(id -u)/org.beringia.capture`) and confirm the saved
   grant: `preflight=1` with no prompt, and frames again. Also confirm it survives a
   `launchctl kickstart -k system/com.apple.tccd`.
4. Record run id, commands and observations in `docs/research/2026-12-05-route-c-update.md`.
   Until then the product TCC row in section 5 says PENDING.

## 5. V1 behaviour and limits

| Topic | V1 behaviour |
|---|---|
| Window rate | 60 fps by default; every window of the frontmost application may run at 120 fps (`--all`, no `--fps`). Per-window 144 is not in V1. |
| Display assumption | Fixed 1920x1080 guest display with `pointPixelScale == 1` (1:1 point/pixel). Input is scaled to the guest HID's absolute 0..32767 axes as `round(guest_abs * 32767 / 1920 or 1080)`. Non-1080p, Retina/non-1:1 and multi-display are not handled; capture-agent records the actual scale. |
| Full-screen | Surface 0 is reserved for the display ring. The B7 state machine and the existing full-screen presenter are untouched; window surfaces are separate (1..16) and topmost beside it. |
| Close and eviction | `WM_CLOSE` hides the Windows window and stops presenting/ACKing that surface. V1 cannot stop the guest's SCK stream or close the guest window; the relay's 500 ms stall policy releases the unACKed slots and the guest keeps capturing. At 16 surfaces a hidden/minimized window is evicted first, otherwise the surface is rejected and counted. |
| Modes and input | `Alt+F11` toggles window visibility (capture, Present and ACKs continue; full-screen unaffected). `Alt+drag` moves a window; without Alt the whole client area is guest input, and **Alt+Enter is forwarded to the guest**, not taken as exclusive fullscreen (every surface HWND has `MakeWindowAssociation(DXGI_MWA_NO_ALT_ENTER)`). Input is **global HID routing**: the relay writes each event to the guest's `/dev/beringia-input`, so the guest's own focused window receives keys; clicking an occluded Windows window hits whatever window is on top in the guest. V1 has no per-surface targeting or guest-side window activation; the capture-presenter gate records this observation. Window placement is a fixed cascade in Windows, not the guest window's screen origin; the guest origin is used only to map pointer coordinates. |
| TCC | **Product prompt path: PENDING** (capture-probe and capture-agent with the product prompt in section 4; not yet run). It installs an Aqua LaunchAgent with `--request`, so the first launch calls `CGRequestScreenCaptureAccess` and macOS shows the Screen Recording prompt; later launches should find `preflight=1` and rely on the saved grant. capture-probe/capture-agent use path-based grants (`probe-daemon.py --aqua` plus `tools/disk/tcc-grant.py`), which do **not** exercise the prompt. `--agent` would install the program in both the LoginWindow and Aqua sessions; the gates install one Aqua session instead. If capture is not authorized, the agent exits 3 before starting a stream; no half-stream is produced. |
| Not in V1 | C2's `SLContentStream`, C3's in-WindowServer `WSCaptureStream`, per-window 144, multi-display/DPI, menu-bar/Dock windowing, code signing, notarization and an installer (P6). |
| Bounds | At most 16 window surfaces (VAIL v2 table), two slots per surface. The window pool, the link2 pool (256 MiB) and the VAIL section (256 MiB) are bounded; over-cap publishes/rejections are counted, never silently retried into an unbounded queue. |

## 6. Install, run and fallback

### 6.1 Guest capture agent

Product install (recommended): an Aqua LaunchAgent with `--request` and `KeepAlive`. The first
launch calls `CGRequestScreenCaptureAccess`, so macOS shows the Screen Recording prompt for the
user; after approval, later launches find `preflight=1` and rely on the saved grant (it survives
reboots). `--seconds 0` keeps it running until SIGINT/SIGTERM, `--delay 20` waits for the login
session's windows before enumerating, and `--keepalive` makes launchd restart it after a crash
(a signal); an ordinary exit (exit 3/8 or a deliberate stop) is not restarted. Omit `--fps` so
`--all` keeps the V1 rates (the frontmost application's windows 120 fps, the rest 60); passing
`--fps 60` would cap them at 60:

```
python3 -I tools/disk/probe-daemon.py --aqua --keepalive org.beringia.capture \
  "$BERINGIA_BUILD/tools/macos/beringia-capture" --all --delay 20 --seconds 0 --request "$MNT"
```

`--request` is what makes the first product launch prompt; this path is PENDING (section 4,
capture-probe and capture-agent with the product prompt) until a run records it. To start the agent immediately after approving the prompt (or
after an exit-3 launch), run `launchctl kickstart -k gui/$(id -u)/org.beringia.capture`.

`--fps` outside 1..240 and `--seconds` outside 0..3600 are silently clamped to the defaults
(fps 60, seconds 60); only `--seconds 0` means "until a signal". `--delay` outside 0..600 is
ignored. `--all`'s 120 fps applies to every window of the frontmost application, not only its
key window.

Test-image install (no prompt): `probe-daemon.py --aqua` installs one Aqua LaunchAgent (not a
LaunchDaemon, not the two-session `--agent`), plus the path-based grant. The login-window session
cannot show a user prompt, so the run's image is granted by path. This is for test images only and
must not be presented as the product flow:

```
python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture \
  "$BERINGIA_BUILD/tools/macos/beringia-capture" --all --owner redwindow --delay 20 "$MNT"
python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture \
  /usr/local/libexec/beringia/beringia-capture "$MNT"
```

The log is `/var/tmp/org.beringia.capture.log`; the agent exits 0 once at least one frame
reached the ring, and exits 3 at preflight when capture is not authorized. `--request` is what
makes the first product launch prompt; later launches rely on the saved grant. `--synthetic`
writes patterned frames without ScreenCaptureKit and exists to separate a ring/agent failure
from an SCK/TCC failure during capture-agent; it is not a product mode.

### 6.2 Relay and window presenter

The gate build (`scripts/build/artifacts.sh --gate capture-presenter` or `capture-soak`) already produced the Windows
side (`cargo xtask windows`); use the registered directory:

```
OUT="$BERINGIA_BUILD/windows"
```

In the WSLg **system distribution** (`wsl.exe --system`, user `wslg`; the user distribution's
tree is visible under `/mnt/wslg/distro`), use the viewer-link v2 path gpud printed in its
`viewer link v2 READY path=...` line:

```
wsl.exe --system -u wslg -- /mnt/wslg/distro$OUT/beringia-relay --instance 0 --vm <VM-GUID>
```

On Windows (it derives `WSL\<VM-GUID>\wslg\beringia-vail2` from `--instance` and `--vm`):

```
beringia-windows.exe --instance 0 --vm <VM-GUID>
```

`--seconds N` bounds a test run. `--control-tcp` and `--section` are the test transport of
`crates/windows/tests`; production uses the hvsocket `--vm` path.

### 6.3 Fallback switches

The V1 additions are incremental; leaving them off leaves the full-screen path exactly as it
was:

- Hide the window surfaces (Alt+F11 in `beringia-windows.exe`): no captured window is displayed.
  Capture, the relay and the desktop window are unaffected.
- Do not start `beringia-capture` or `vail-relay2`: no capture surface exists; the full-screen
  stream and B7 are unaffected.
- If an older host rejects the capture/open flag or the OPEN_FLAGS method, the agent exits 8
  (`capture ring did not open`) before any frame and no window appears; it does not fall back to
  a partial stream, and full-screen stays up. A relay that refuses the v2 messages, disconnects
  or never starts does **not** stop the agent: gpud refuses/drops frames (counted) and a surface
  with no ACK turns STALLED after 500 ms; the agent keeps capturing until its `--seconds` or a
  signal.
- Keep the boot variant and display settings unchanged; the window path does not alter the
  display ring, the VBL or the existing full-screen presenter.
- `--capture-compat` is only for screenshot capture of a flip/MPO window (GDI/PrintWindow can
  be black otherwise); it is not a display fallback and not a performance path.

## 7. Evidence and references

- `docs/research/2026-12-05-route-c-update.md` - C3's runner, the six local stages and the
  real-gate checklists.
- `docs/research/2026-12-05-route-c-capture-plan.md` and
  `docs/research/2026-12-05-route-c-coverage-audit.md` - the spec and the reverse-engineering
  coverage audit.
- `docs/superpowers/plans/2026-12-05-route-c-v1.md` - the task plan and the review focus.
- `xtask/src/route_c_e2e.rs` (`cargo xtask route-c-e2e`, until the Rust migration's step 9b
  `route-c-e2e.py`) - the local stage runner and the pending real-gate checklist.
- `xtask/src/route_c_docs.rs` (`cargo xtask docs route-c`, until step 9b `route-c-docs-check.py`) - this
  note's machine check.
- `.superpowers/sdd/2026-12-05-route-c-v1/` - per-task briefs and reports (local, not part of
  the product documentation).
