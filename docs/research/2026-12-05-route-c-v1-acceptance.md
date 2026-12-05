# Route C V1 acceptance and status (2026-12-05)

Status: **every local build and loopback stage PASS; every real gate PENDING.** This note is
the C4 productization record: the per-task acceptance table, the exact pending real-run
commands, the V1 behaviour and limits, and the install/fallback instructions. It records what
was actually run on this machine and nothing more.

No macOS guest was booted for this note, `runq` was not used, no VM was started, and no Apple
binary or pseudocode is included. A local PASS is evidence for the local suite only; it is not
evidence for P1, P2, P3 or the soak. The real gates need the run-queue machine and the user's
authorization, and they must be run there before V1 is called accepted.

Branch `work-144hz`; C3's work completed at `c6b9efb`, the base for C4. C4's documentation
commit is `0df1e0d`; it adds this note, `tests/gpu/route-c-docs-check.py` and the
README/current-issues updates. The review pass that follows updates the same files.

## 1. What V1 delivers

V1 shows guest windows on the Windows desktop beside the unchanged full-screen stream:

1. `beringia-capture` (guest) captures each on-screen layer-0 window with the public
   ScreenCaptureKit API and sends whole frames over a dedicated **capture ring** to
   `beringia-gpud`. The capture ring is a separate open flag and never forks the Metal serving
   process.
2. gpud holds each surface in two acknowledged slots, assembles chunked frames (a 1920x1080
   frame is 8.29 MB, larger than the 4 MiB ring), drops an incomplete frame whole, and publishes
   the newest complete frame over **viewer-link v2**.
3. `vail-relay2` writes the frames into a **VAIL v2** multi-surface section; ACKs travel back
   `{surface_id, frame, epoch}` and an unacknowledged slot is never overwritten.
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
| A2 | capture open path: guest flag, host mask, gpud routing | `6226f08` | `gpu/remote/scripts/test-loopback.sh capture-open` PASS; the kmod case is written but not run here (this WSL has no matching module headers) | PENDING |
| A3 | gpud per-surface two-slot state machine | `6f65378`, `c1a7559`, `59b02a1` | `capture-surface-test` 10/10: assembly, partial drop, epoch, ACK, 500 ms STALLED, per-ring unmap | PENDING |
| A4 | ScreenCaptureKit capture agent | `5c3be36`, `91b92a0` | `tests/gpu/build-agent-check.sh` PASS (cross-build, Mach-O magic, ScreenCaptureKit/IOSurface, usage strings) | PENDING |
| B1 | viewer-link v2 multi-surface pool and ACK | `5090b10`, `7d91808` | `tests/gpu/viewer-link2.sh` PASS (SETUP/FRAME/UNMAP, ACK, reconnect, 25 runs) | PENDING |
| B2 | vail-relay v2 and ACK forwarding | `8fb5e30`, `2522165` | `tools/winview/vail_relay2_test.py` PASS (surfaces, seqlock, ACK forwarding, stall, input records) | PENDING |
| B3 | Windows VAIL v2 mapper and fake producer | `6450c21` | `tools/winview/vail2_present_test.py` mapper phases PASS (missing/corrupt section rejected) | PENDING |
| C1 | multi-surface native presenter | `fff78c0` | `tools/winview/vail2_present_test.py` presenter phases PASS (one HWND per surface, Present-then-ACK, no surface-0 window) | PENDING |
| C0 | guest window origin across every layer | `32a714c` | four suites plus `tests/gpu/build-agent-check.sh` PASS with `BGR_CAPTURE_VERSION 2` | PENDING |
| C2 | window lifecycle and input bridge | `f2f54b8`, `a4d23fd`, `7a14b57`, `2ce547a` | presenter lifecycle/input/eviction phases and the relay input phase PASS; Alt+F11 and bare-F11 repeat sequences covered | PENDING |
| C3 | end-to-end runner and real-run checklists | `9a36f09`, `e7ad559`, `c6b9efb` | `tests/gpu/route-c-e2e.py`: 5/5 local stages PASS; missing-binary failure path, `--list`, `--real`, `--soak` refusal PASS | PENDING |
| C4 | acceptance note, docs check, install/fallback docs | `0df1e0d` (base `c6b9efb`) | `tests/gpu/route-c-docs-check.py` PASS (also with `--work-dir`/`--out-dir`); C3 runner re-run 5/5 (section 3) | PENDING |

The task reports under `.superpowers/sdd/2026-12-05-route-c-v1/` hold the full per-task
evidence (RED/GREEN output, review rounds and deferred minors). The deferred minors are not
acceptance failures; the real gates remain the release condition.

## 3. Local verification (repeatable, no guest)

### 3.1 The five stage suites

From Windows (Git Bash or PowerShell), because `vail2-present` needs real HWNDs; the Linux
stages go through `wsl.exe -d Ubuntu-24.04 --exec bash -lc ...`:

```
python -I //wsl.localhost/Ubuntu-24.04/home/solar/wt/gpu-main/tests/gpu/route-c-e2e.py \
  --out //wsl.localhost/Ubuntu-24.04/home/solar/beringia-work/build/route-c/e2e
```

The runner builds `gpu/remote/scripts/build.sh`, `tests/gpu/build-agent-check.sh` and
`tools/winview/build.sh`, then runs:

| Stage | Suite | Covers |
|---|---|---|
| `capture-ring` | `gpu/remote/test/capture_ring_test.c` | chunk send/parse, `-EPIPE`, `-ETIMEDOUT`, 1080p through a 64 KiB ring |
| `capture-surface` | `gpu/remote/test/capture_surface_test.c` | two-slot registry, partial frames, epoch, ACK, 500 ms STALLED |
| `viewer-link2` | `tests/gpu/viewer-link2.sh` | viewer-link v2 SETUP/FRAME/UNMAP and ACK/STOP |
| `vail-relay2` | `tools/winview/vail_relay2_test.py` | relay into VAIL v2, ACK forwarding, stall, input records |
| `vail2-present` | `tools/winview/vail2_present_test.py` | native presenter, one window per surface, Present-then-ACK, lifecycle, eviction |

C3's recorded result was 5/5 at `9a36f09`; the C3 hardening at `e7ad559` and `c6b9efb` changed
the checklists and the runner only. C4 re-ran the same five stages at the C4 commit with 5/5
PASS (logs outside git, under `$BERINGIA_WORK/build/route-c/e2e-c4/`, and again under
`$BERINGIA_WORK/build/route-c/e2e-c4b/` after the review fixes). The runner always reports
P1/P2/P3/soak as PENDING in its summary, whatever the local stages say.

The stage runners can also be invoked one at a time; the plan's per-stage commands are:

```
bash gpu/remote/scripts/build.sh && "$BERINGIA_WORK/gpu/remote/capture-ring-test"
bash tests/gpu/viewer-link2.sh
python -I tools/winview/vail_relay2_test.py --out "$BERINGIA_WORK/build/route-c"
python -I tools/winview/vail2_present_test.py --out "$BERINGIA_WORK/build/route-c"
```

### 3.2 Documentation check

```
python -I tests/gpu/route-c-docs-check.py
```

It parses the fenced commands and backticked paths of this note, `tools/winview/README.md`,
`tools/disk/README.md` and `docs/current-issues.md`, requires every repository-relative path
to exist (a first segment one edit away from a repository root, such as `toolz` for `tools`, is
a failure; an unrecognized prefix is warned), requires both the P1/P2/P3/Soak table and every
per-task "Real gate" cell to stay PENDING, and runs `tests/gpu/route-c-e2e.py --help`, `--list`
and `--real` plus the two Windows-side test runners with `--help`. It never boots, never calls
runq and never runs a stage. A missing path, a gate wrongly marked PASS or a failing probe
exits nonzero.

The C3 runner writes two separate roots: `gpu/remote/scripts/build.sh` puts the `gpu/remote`
test binaries under `$BERINGIA_WORK`, while `tests/gpu/route-c-e2e.py` puts the `winview`
binaries under its `--out`. The checker takes both explicitly:

```
python -I tests/gpu/route-c-docs-check.py --work-dir "$BERINGIA_WORK" \
  --out-dir "$BERINGIA_WORK/build/route-c/e2e-c4"
```

Either option may be omitted; without both, the artifact check is skipped.

## 4. Real-run gates - ALL PENDING

Nothing below has been run. P1 is the first go/no-go: if it fails, stop and evaluate C2/C3
before building or running P2/P3.

| Gate | Status | What must be observed |
|---|---|---|
| P1 | PENDING | capture-probe: TCC preflight=1, one `redwindow` selected at layer 0, 60 s at >=55 frames/s, IOSurface checksum matches, resize/minimize/close handled |
| P2 | PENDING | agent + gpud: `CAPTURE surfaces=1 dropped=0`, >=55 frames/s for 60 s, full-screen T5/T6 unchanged, path grant survives a tccd restart |
| P3 | PENDING | two windows (the two `redwindow`s the only layer-0 windows): `CAPTURE surfaces=2`, each >=55 frames/s, `unknown=0`, `dropped=0`, full-screen still about 143.5/s, ACKs one-to-one, presenter RSS flat |
| Soak | PENDING | the P3 setup for 1800 s: no crash/restart, RSS and slots bounded and flat, both window rates and the full-screen rate hold |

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

### P1 - capture-probe (first go/no-go)

Build the probe and the window owner:

```
bash tools/macos/build.sh capture-probe redwindow
```

One image patch installs `redwindow` first (a `RunAtLoad` LaunchAgent), installs `capture-probe`
second with `--owner redwindow --delay 30`, then grants TCC by path:

```
scripts/run/experiment.sh --note "P1 capture-probe" --keep-running \
  --image-patch 'patch() { m=$1; python3 -I tools/disk/probe-daemon.py --agent org.beringia.redwindow "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && python3 -I tools/disk/probe-daemon.py --agent org.beringia.capture-probe "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/capture-probe" --owner redwindow --delay 30 --seconds 60 "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe "$m"; }; patch'
```

**Layer 0 is required.** The shared selector (`tools/macos/sck-window.m`) drops every window
whose `windowLayer != 0`; `redwindow` defaults to `NSScreenSaverWindowLevel`, so it must be
launched with `--level 0` or the selector finds nothing and the probe exits 4.

**Enumeration guarantee.** `capture-probe` sleeps `--delay 30` s and then calls
`getShareableContent` exactly once. `redwindow` is installed before it as a `RunAtLoad`
LaunchAgent and its 640x400 layer-0 window must already be on screen when the delay ends; if it
is not, the probe exits 4 (`no matching window`). Exit 4 is an ordering/enumeration failure, not
a TCC failure: increase `--delay` and rerun, and do not record it as a P1 go/no-go result. No
window id is needed because `--owner redwindow` selects the window; for an explicit id, run
`capture-probe --list` once - it prints the enumerated `[i] id=... layer=... owner=...` lines
and returns before `selected id=...`.

Required observations:

- The log shows `capture-probe: TCC preflight=1` before any stream; the grant survives
  `launchctl kickstart -k system/com.apple.tccd` and a second agent start.
- The log shows `selected id=... owner='redwindow'`; one window's SCK stream runs 60 s at
  >=55 frames/s with `--fps 60`.
- The IOSurface checksum matches the guest, seeds are distinct, and dirty rects are non-empty
  while the window changes.
- Resize, minimize and close are handled without a crash or a stalled stream.
- PASS only if all of the above hold; otherwise this is the go/no-go failure to escalate.

### P2 - agent + beringia-gpud (one window)

Build check (executable locally, already PASS):

```
bash tests/gpu/build-agent-check.sh
```

One image patch installs `redwindow` and the agent, then grants TCC by path:

```
scripts/run/experiment.sh --note "P2 agent one window" --keep-running \
  --image-patch 'patch() { m=$1; python3 -I tools/disk/probe-daemon.py --agent org.beringia.redwindow "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && python3 -I tools/disk/probe-daemon.py --agent org.beringia.capture "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/beringia-capture" --owner redwindow --seconds 60 --fps 60 "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m"; }; patch'
```

**Ordering.** Both are `RunAtLoad` LaunchAgents and `beringia-capture` has no `--delay`, so it
can enumerate before `redwindow`'s window exists and exit 4. `redwindow` must be installed with
`--level 0` (the selector drops layer != 0), or no run can succeed. Exit 4 is an ordering
failure, not a capture/TCC failure: rerun the experiment (or confirm the window with the
agent's `--list`) instead of scoring P2. First isolate the transport with no window at all:
`beringia-capture --synthetic --seconds 60 --fps 60`.

Required observations:

- gpud counters `CAPTURE surfaces=1 dropped=0`.
- >=55 frames/s for 60 s; the agent log reports `sent=`/`avg_fps=` and exits 0.
- Full-screen T5/T6 counters unchanged from the P0 baseline (143.5/s and the T5/T6 counts).
- Restart tccd, rerun, and confirm the path grant still produces `surfaces=1`; record both runs
  in `docs/research/2026-12-05-route-c-update.md`.

### P3 - relay + presenter + full-screen regression (two windows)

Build the Windows-side binaries through WSL:

```
bash tools/winview/build.sh "$OUT/winview.exe" "$OUT/feed-server" "$OUT/shm-server" \
    "$OUT/winfeed" "$OUT/vail-relay2" "$OUT/vail-map2.exe" "$OUT/beringia-presenter.exe"
```

One image patch installs two `redwindow` instances (two windows) and the agent, then grants TCC:

```
scripts/run/experiment.sh --note "P3 two windows" --keep-running \
  --image-patch 'patch() { m=$1; python3 -I tools/disk/probe-daemon.py --agent org.beringia.redwindow1 "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && python3 -I tools/disk/probe-daemon.py --agent org.beringia.redwindow2 "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && python3 -I tools/disk/probe-daemon.py --agent org.beringia.capture "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/beringia-capture" --all --seconds 300 "$m" && python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m"; }; patch'
```

The two `redwindow`s open at the same centre; both are on-screen layer-0 windows (`--level 0`),
so `--all` yields surfaces 1 and 2. Move one aside if distinct geometry is wanted. `--all`
captures every on-screen layer-0 window, so `surfaces=2` holds only when the two `redwindow`s
are the only layer-0 windows: close or minimize other applications' windows for the gate, or
read the actual count from `beringia-capture --list` and select exactly two with `--window-id`.
With `--fps` omitted, `--all` gives the focused application's window 120 fps and the rest 60.

**Ordering.** Both `redwindow` instances and `beringia-capture` are `RunAtLoad` LaunchAgents and
`beringia-capture --all` has no `--delay`, so it can enumerate before the two windows exist and
exit 4. `redwindow` must be installed with `--level 0` (the selector drops layer != 0), or no
run can succeed. Exit 4 is an ordering/enumeration failure, not an SCK/TCC failure: rerun the
experiment (or confirm both windows with the agent's `--list`) and do not score P3 on an exit-4
run. `beringia-capture` has no `--delay`; if the ordering recurs, read the window ids with
`--list` and select exactly two with `--window-id`, or relaunch the agent with
`launchctl kickstart -k gui/$(id -u)/org.beringia.capture` once the windows exist.

In the user distribution, with the guest's viewer-link v2 socket:

```
<vail-relay2> --link /mnt/wslg/beringia-vail2.sock --section beringia-vail2 \
    --mount /mnt/shared_memory --port 47839 --vm <VM-GUID>
```

On Windows, beside the existing full-screen process:

```
beringia-presenter.exe --section beringia-vail2 --control-port 47839 --vm <VM-GUID> --seconds 240
```

Required observations:

- `CAPTURE surfaces=2`; each window >=55 frames/s.
- `unknown=0`, `dropped=0`. A bounded drop of NEW frames is allowed only when the log proves no
  OLD frame was overwritten; an unacknowledged slot is never reused.
- Full-screen T5/T6 counters unchanged and the full-screen rate still about 143.5/s while both
  windows run.
- No duplicate, stale or wrong-epoch ACK; presenter RSS flat.
- T-P2 uses one window (`surfaces=1`); T-P3 uses two windows (`surfaces=2`).

### Soak - 30 minutes (real gate only)

`python -I tests/gpu/route-c-e2e.py --soak 1800` prints this procedure and exits 2 locally; it
never runs a fake soak. On the run-queue machine, keep the P3 setup (two windows, full-screen
viewer, relay, presenter) running for 1800 s without a restart, sampling every 60 s:

- presenter RSS and thread/handle counts;
- gpud `CAPTURE` lines (surfaces, dropped, stalled, unknown);
- full-screen T5/T6 counters and frame rate.

Required observations: 1800 s continuous with no crash or restart; RSS and slot counts bounded
and flat (no monotonic growth, no unACKed-slot growth); both window rates and the full-screen
rate hold; `unknown=0` throughout. Record run id, commit, commands and observations in
`docs/research/2026-12-05-route-c-update.md` before the next boot.

## 5. V1 behaviour and limits

| Topic | V1 behaviour |
|---|---|
| Window rate | 60 fps by default; the focused application's window may run at 120 fps (`--all`). Per-window 144 is not in V1. |
| Display assumption | Fixed 1920x1080 guest display with `pointPixelScale == 1` (1:1 point/pixel). Input is scaled to the guest HID's absolute 0..32767 axes as `round(guest_abs * 32767 / 1920 or 1080)`. Non-1080p, Retina/non-1:1 and multi-display are not handled; P2 records the actual scale. |
| Full-screen | Surface 0 is reserved for the display ring. The B7 state machine and the existing full-screen presenter are untouched; window surfaces are separate (1..16) and topmost beside it. |
| Close and eviction | `WM_CLOSE` hides the Windows window and stops presenting/ACKing that surface. V1 cannot stop the guest's SCK stream or close the guest window; the relay's 500 ms stall policy releases the unACKed slots and the guest keeps capturing. At 16 surfaces a hidden/minimized window is evicted first, otherwise the surface is rejected and counted. |
| Modes and input | `Alt+F11` toggles window visibility (capture, Present and ACKs continue; full-screen unaffected). Bare F11 is forwarded to the focused guest window. `Alt+drag` moves a window; without Alt the whole client area is guest input. Keyboard goes only to the focused surface. |
| TCC | The product path installs an Aqua LaunchAgent with `--request`: the first launch calls `CGRequestScreenCaptureAccess` and macOS shows the Screen Recording prompt; later launches find `preflight=1` and rely on the saved grant, which survives reboots. Test images use `probe-daemon.py --agent` (a LoginWindow/Aqua LaunchAgent, not a LaunchDaemon) plus the path-based grant (`tools/disk/tcc-grant.py`), because the login-window session cannot show a user prompt. If capture is not authorized, the agent exits 3 before starting a stream; no half-stream is produced. |
| Not in V1 | C2's `SLContentStream`, C3's in-WindowServer `WSCaptureStream`, per-window 144, multi-display/DPI, menu-bar/Dock windowing, code signing, notarization and an installer (P6). |
| Bounds | At most 16 window surfaces (VAIL v2 table), two slots per surface. The window pool, the link2 pool (256 MiB) and the VAIL section (256 MiB) are bounded; over-cap publishes/rejections are counted, never silently retried into an unbounded queue. |

## 6. Install, run and fallback

### 6.1 Guest capture agent

Product install (recommended): an Aqua LaunchAgent with `--request`. The first launch calls
`CGRequestScreenCaptureAccess`, so macOS shows the Screen Recording prompt for the user; after
approval, later launches find `preflight=1` and rely on the saved grant (it survives reboots).
Omit `--fps` so `--all` keeps the V1 rates (focused application 120 fps, the rest 60); passing
`--fps 60` would cap the focused window at 60:

```
python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture \
  "$BERINGIA_BUILD/tools/macos/beringia-capture" --all --request "$MNT"
```

After the first launch has the grant, the `RunAtLoad` agent starts again at the next login and
finds `preflight=1`. To start it immediately after approving the prompt (or after an exit-3
launch), run `launchctl kickstart -k gui/$(id -u)/org.beringia.capture`.

Test-image install (no prompt): `probe-daemon.py --agent` installs a LoginWindow/Aqua
LaunchAgent, not a LaunchDaemon, plus the path-based grant. The login-window session cannot
show a user prompt, so the run's image is granted by path. This is for test images only and
must not be presented as the product flow:

```
python3 -I tools/disk/probe-daemon.py --agent org.beringia.capture \
  "$BERINGIA_BUILD/tools/macos/beringia-capture" --all "$MNT"
python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture \
  /usr/local/libexec/beringia/beringia-capture "$MNT"
```

The log is `/var/tmp/org.beringia.capture.log`; the agent exits 0 once at least one frame
reached the ring, and exits 3 at preflight when capture is not authorized. `--request` is what
makes the first product launch prompt; later launches rely on the saved grant. `--synthetic`
writes patterned frames without ScreenCaptureKit and exists to separate a ring/agent failure
from an SCK/TCC failure during P2; it is not a product mode.

### 6.2 Relay and window presenter

Build the Windows binaries (through WSL; output outside the repository):

```
bash tools/winview/build.sh "$OUT/winview.exe" "$OUT/feed-server" "$OUT/shm-server" \
    "$OUT/winfeed" "$OUT/vail-relay2" "$OUT/vail-map2.exe" "$OUT/beringia-presenter.exe"
```

In the user distribution, beside the guest's viewer-link v2 socket:

```
vail-relay2 --link /mnt/wslg/beringia-vail2.sock --section beringia-vail2 \
    --mount /mnt/shared_memory --port 47839 --vm <VM-GUID>
```

On Windows, beside the existing full-screen process:

```
beringia-presenter.exe --section beringia-vail2 --control-port 47839 --vm <VM-GUID>
```

`--seconds N` bounds a test run. The presenter's `--control-tcp` is the test-only transport
used by `tools/winview/vail2_present_test.py`; production uses the hvsocket `--vm` path.

### 6.3 Fallback switches

The V1 additions are incremental; leaving them off leaves the full-screen path exactly as it
was:

- Do not start `beringia-presenter`: no window is displayed. Capture, the relay and the
  full-screen viewer are unaffected.
- Do not start `beringia-capture` or `vail-relay2`: no capture surface exists; the full-screen
  stream and B7 are unaffected.
- If an older host or relay rejects the new capture/open or v2 messages, the agent exits and no
  window appears; it does not fall back to a partial stream, and full-screen stays up.
- Keep the boot variant and display settings unchanged; the window path does not alter the
  display ring, the VBL or the existing full-screen presenter.
- `--capture-compat` is only for screenshot capture of a flip/MPO window (GDI/PrintWindow can
  be black otherwise); it is not a display fallback and not a performance path.

## 7. Evidence and references

- `docs/research/2026-12-05-route-c-update.md` - C3's runner, the five local stages and the
  real-gate checklists.
- `docs/research/2026-12-05-route-c-capture-plan.md` and
  `docs/research/2026-12-05-route-c-coverage-audit.md` - the spec and the reverse-engineering
  coverage audit.
- `docs/superpowers/plans/2026-12-05-route-c-v1.md` - the task plan and the review focus.
- `tests/gpu/route-c-e2e.py` - the local stage runner and the pending real-gate checklist.
- `tests/gpu/route-c-docs-check.py` - this note's machine check.
- `.superpowers/sdd/2026-12-05-route-c-v1/` - per-task briefs and reports (local, not part of
  the product documentation).
