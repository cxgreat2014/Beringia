<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Route C: WindowServer capture stack and implementation plan (2026-12-05)

Status: research note for the dual-mode display work. The full illustrated report
lives outside git at `C:\Users\solar\Documents\Beringia\route-c-20261205\index.html`;
this note records the source findings, the chosen implementation, and the gates so
the branch carries the decision. No Apple binary, pseudocode, or dump is committed.

## Why this note

The product goal is both full-screen 1920x1080 at 144 Hz and WSL-like per-application
windows. The full-screen path (Path B) stays as it is. This note covers the additive
part: where macOS gives us per-window frames, and how those frames reach the native
Windows presenter without putting window traffic on the display ring's B7 pending path.

## Reverse-engineering corpus

Run with six parallel Ghidra JVMs; replayd was split into four shards and merged.
The corpus is symbol-applied Ghidra pseudocode, not Apple source.

| component | functions | source |
|---|---:|---|
| SkyLight | 14,917 | dyld cache, base 0x7ff808e0f000 |
| WindowServer | 24 | x86_64 slice, 47 KB launcher |
| ScreenCaptureKit | 1,278 | dyld cache, base 0x7ffb14885000 |
| replayd | 3,657 | x86_64 Mach-O, four shards merged |
| ReplayKit | 1,247 | dyld cache, base 0x7ffa13092000 |
| ReplayKitMacHelper | 269 | dyld cache, base 0x7ffd03744000 |
| ScreenCaptureKitMetal | 2 | thin x86_64 bundle |

Total: 21,394 functions. One SkyLight debug helper
(`cgdebug::dump_window_to_file_or_plist`, 0x7ff809179f4c) failed because Ghidra saw
overlapping instructions at 0x7ff80917c208; it is not on the product path.

Native query paths:

- `/home/solar/beringia-work/analysis/ghidra-dump/<Component>/index.txt`
- `/home/solar/beringia-work/analysis/ghidra-dump/<Component>/<function>.c`
- Windows archive: `r0/scratchpad/ghidra-dump/full/all/<Component>/`

These directories are outside git. Apple binaries and pseudocode must not be added
to the repository.

## Source findings that decide the design

1. **The WindowServer executable is only a launcher.** The x86_64 slice is 47 KB and
   has 24 functions; its entry calls `_SLXServer`. WindowServer's real behavior
   (window list, capture streams, TCC, display transactions, IOSurface composition)
   is in SkyLight.

2. **Capture is a continuous IOSurface stream, not a per-frame screenshot.**
   SkyLight's `SLContentStream` takes a filter, properties, a queue, and a handler;
   `start`/`stop` control it. Its update object exposes `frameSurface`, `displayTime`,
   `dirtyRects`, `dropCount`, and `status`. The frame surface is an IOSurface that
   can be consumed directly.

3. **WindowServer composes selected windows into an IOSurface.** `CaptureSurfaceSW`
   allocates an IOSurface in `PrepareForPopulation`, wraps it with
   `WSCompositeDestinationCreateWithIOSurface`, and calls
   `WSRedrawWindowsToDestinationAndRegion` to composite the selected window array.
   The one-shot `CGSWindowListCreateImageFromArray` path uses the same server side;
   it is suitable for screenshots, not a 60/120 fps stream.

4. **Public ScreenCaptureKit is a replayd client.** `SCStream` speaks to replayd;
   replayd's `SCCaptureSession`/`SCScreenCaptureSession` creates an `SLContentStream`
   and uses `FigRemoteQueueSender`/`Receiver` to deliver IOSurfaces back to the
   client. This means public SCK is the safe V1, while direct `SLContentStream` is
   the lower-overhead V2.

5. **TCC is a hard gate.** `SLSRequestScreenCaptureAccess`,
   `SLSPreflightScreenCaptureWithWindowList`, and
   `SLSPreflightScreenCaptureWithWindowIDArray` enforce screen-recording permission.
   Only code inside WindowServer has the direct-capture audit token used by
   `WSCallerHasDirectScreenCaptureAllowed`.

6. **Full-screen presentation is independent of window capture.** The display pipe's
   full-screen path goes through `WS::Displays::CDDisplay::present_iosurface`,
   `display_present_handler`, and `register_transaction_complete_callback`. Window
   surfaces must not reuse that ring's single pending slot.

## Chosen implementation

### C1 (V1): public SCK, capture ring, VAIL v2, native window manager

- A guest `beringia-capture` agent enumerates windows and creates one `SCStream` per
  visible normal window (V1), with `SCContentFilter` desktop-independent window,
  BGRA pixel format, `minimumFrameInterval` 1/60 (1/120 for the active window),
  `queueDepth` 2, cursor hidden, aspect preserved.
- The stream output gets `CMSampleBuffer` -> `CVPixelBufferGetIOSurface`; the agent
  reads the IOSurface, assigns a per-surface monotonic `frame`, and publishes a
  `CAPTURE_UPLOAD_REGISTER` / `CAPTURE_PRESENT` message with `surface_id`,
  `window_id`, `frame`, `epoch`, geometry, dirty rect, and display time.
- A new **capture ring** is opened through the existing Beringia GPU user client
  (`BeringiaRingDevice` path). It is separate from the display ring; the display
  ring's B7 state machine is untouched.
- `beringia-gpud` keeps a surface registry and per-surface two-slot state. It writes
  each frame into the multi-surface VAIL v2 section; the Windows presenter maps the
  section, one swapchain per surface, and ACKs `{surface_id, frame, slot, epoch}`
  after `Present` returns.
- The Windows side gets a native presenter plus a window manager: full-screen
  surface 0 uses a borderless 1920x1080 window (no display-mode change); surfaces
  1..N become native Win32/D3D windows.

The protocol is deliberately additive:

- New capture messages carry their own version; existing display ops 147-151 and
  the fused display ABI stay unchanged.
- A capture C entry point is excluded from automatic opcode generation via the
  existing `ALIASES` mechanism, so the display opcode numbers cannot shift.
- Slots are not reused until ACK. If both slots are busy, the producer drops the
  new frame rather than overwriting an unacknowledged one. A stalled presenter
  moves the surface to STALLED; it never silently reuses a stale slot.
- A resize increments `epoch`; all frames from the old epoch are dropped.

### C2: direct `SLContentStream`

Once C1 measures capture latency and copies, replace replayd/XPC/FigRemoteQueue with
SkyLight's `SLContentStream` from the agent. The frame path and VAIL side stay the
same. This still needs TCC and private dictionary keys, so it is a performance step,
not the first integration.

### C3: in-WindowServer `WSCaptureStream`

Only if C2 cannot meet the budget or TCC cannot be granted. The plugin already lives
in WindowServer and has the direct-capture audit token; `CGXHWCaptureStreamCreate`
and `WSCaptureStreamStart` can deliver IOSurfaces without replayd. The risk is
reentrancy with WindowServer transactions and plugin lifecycle, so this is not V1.

## Non-goals

- Cropping a full-screen stream into fake windows. It has no window identity,
  per-window damage, or occlusion semantics.
- WSLg/msrdc as the product path. It is roughly 60 Hz and has no exact frame ACK.
- Per-window 144 Hz by default. A 1080p window at 144 Hz costs the same bandwidth
  as full-screen; V1 uses 60/120 and only experiments with 144 for small windows.
- Putting Apple dumps or pseudocode in git.

## Plan and gates

| phase | work | gate |
|---|---|---|
| P0 | Freeze capture ABI; keep full-screen Path B; finish B7 guest transaction gate | Full-screen 143.5/s and T5/T6 unchanged |
| P1 | `tools/macos/capture-probe`: one-window SCK capture, TCC, IOSurface, resize/minimize/close | One window at 60 fps for 60 s; TCC grant survives restart; no crash |
| P2 | Capture ring, gpud surface registry, two slots, epoch, ACK, fault injection | No stale/out-of-order/unacked reuse; full-screen regression clean |
| P3 | VAIL v2 section, native presenter, full-screen + one window | Full-screen 143.5/s unchanged; one window 60/120; two windows |
| P4 | Window manager, focus, input mapping, mode switch | Multi-app usable; focus/coordinates correct; no leaks |
| P5 | 3x60 s and 30 min soak, multi-app, visible captures, statistics | Full-screen target and window targets met; bounded queues/memory |
| P6 | Signing, launchd, TCC onboarding, installer, fallback | Installable product with full-screen fallback |

The P1 TCC/SCK result is the first go/no-go. If it fails, evaluate C2 and C3 before
building the transport or window manager.

### C3 status (2026-12-05)

`tests/gpu/route-c-e2e.py` now builds and runs the five guest-free stage suites
(`capture-ring`, `capture-surface`, `viewer-link2`, `vail-relay2`, `vail2-present`);
all five pass locally and the runner exits 0 only when they do. That is a protocol
and binary check, not a real gate.

**P1, P2, P3 and the 30-minute soak remain PENDING.** They need `runq`, a visible
viewer and the user's authorization, and this branch has not booted macOS. The exact
commands and required observations (TCC preflight, `CAPTURE surfaces=1/2`,
`dropped=0`, >=55 frames/s per window, T5/T6 unchanged, 30 min soak) are recorded in
`docs/research/2026-12-05-route-c-update.md` and printed by
`python -I tests/gpu/route-c-e2e.py --real`. No gate may be marked PASS from the
local loopback run. P1 stays the first go/no-go.

## Budget notes

- Full-screen 1920x1080: 8.29 MB per frame; 144 fps is 1.194 GB/s per copy.
- Window 1280x720: 3.69 MB per frame; 60 fps is 221 MB/s per copy.
- Window 1920x1080: 8.29 MB per frame; 60 fps is 497 MB/s per copy.
- V1 may use four to five copies across capture, remote texture, gpud image, VAIL,
  and D3D upload. Measure first; C2 aims for two.
- VAIL v2 cap: 256 MB; two slots per surface; default cap 16 window surfaces; the
  full-screen surface is always retained.

## Baseline evidence

- T1: VBL 143.66 Hz; 3019/3019 PRESENT SHOWN.
- T3: fused upload 5894/5894 ACKs; register readback 0; static display 10.881/s.
- T4: seed equality 3379, seed_lt 2 (max 1), none 0.
- T5/T6: pending SHOWN 3216/3239; deadline run DROPPED 3442/3454, SHOWN 12;
  unknown 0.
- G3: 143.86 synthetic new frames/s; Present age p95 10.604 ms.
- B4/B5: host ShareWithHost rejected (c0000001); named section + AF_VSOCK works.
- Path A: viewer publish 1.213 ms; WSLg about 60 Hz, debug only.

## Open decisions

- Per-window target: 60 default, 120 active, 144 only for small windows.
- Menu bar/Dock: full-screen only for V1; a desktop surface is later.
- Close semantics: hide and stop capture in V1; do not kill the guest app.
- Window cap: 16 by default; evict hidden/minimized windows first.
- Multi-display/DPI: V1 main display only; V2 later.

## References

- `docs/research/2026-12-05-b7-display-ready-ack.md`
- `docs/research/2026-12-05-t5-t6-pending-present.md`
- `docs/research/2026-12-05-fused-display-readback.md`
- Full report: `C:\Users\solar\Documents\Beringia\route-c-20261205\index.html`
