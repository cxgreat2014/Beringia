# Native Windows 144 Hz display experiment (H1)

`beringia-winview` is the first native Windows endpoint for the high-refresh
branch. It deliberately starts with a local CPU-generated, changing 1080p RGBA
frame: this separates the swapchain/display-rate question from remote Metal and
the guest. It does not contain or use Apple code.

## Build

Install `g++-mingw-w64-x86-64` in Ubuntu, then choose an output outside the
repository:

```sh
tools/winview/build.sh /mnt/c/Users/$USER/AppData/Local/Temp/beringia-winview.exe
```

The executable is statically linked against the MinGW runtime and uses the
Windows D3D11/DXGI/D3DCompiler DLLs already present on Windows 11.

## Measure without changing the display mode

```powershell
.\beringia-winview.exe --seconds 5
```

This is windowed and follows the current monitor refresh. `--sync0` measures
uncapped submission throughput only; it is not evidence of a displayed frame
rate.

## Verify real 144 Hz presentation

```powershell
.\beringia-winview.exe --width 1920 --height 1080 --refresh 144 --fullscreen --seconds 10
```

The tool enumerates the exact mode first. If it is unavailable, it exits without
changing the display. Otherwise it enters exclusive fullscreen, reports the
current Windows mode and presents full-screen changing RGBA frames with sync
interval 1. Press Esc to exit early. Every exit attempts to leave fullscreen and
restore the previous mode.

Acceptance for H1 is not the CPU generator's speed: the final `RESULT` must show
about 144 presents/s with p50/p95 frame intervals near 6.94 ms and the current
Windows mode must be 1920x1080 @ 144 Hz. After this passes, replace the generator
with a gpud frame feed; do not claim end-to-end macOS 144 Hz from this test.

## Hyper-V socket frame feed (current best path)

Build the Windows viewer and both Linux experiment servers:

```sh
tools/winview/build.sh /mnt/c/Users/$USER/AppData/Local/Temp/beringia-winview.exe \
  /home/solar/beringia-work/build/winview/feed-server \
  /home/solar/beringia-work/build/winview/shm-server
```

Start a fake gpud on an AF_VSOCK port, then connect the native viewer from
Windows. The VM GUID is the one in the running `msrdc.exe` command line
(`/v:GUID`); the service GUID is derived from the port by
`HV_GUID_VSOCK_TEMPLATE`, as in WSL's `src/windows/common/hvsocket.cpp`.

```sh
feed-server --vsock --port 18145 --width 1920 --height 1080 --frames 4000
```

```powershell
.\beringia-winview.exe --hvsock 18145 --vm "<VM-GUID>" --refresh 144 --seconds 10
```

The Windows receiver owns a thread that continuously drains the socket into two
buffers. A lock protects the ready/receive pointer swap and the D3D texture
upload. The render thread uploads only the newest complete frame and presents
at sync interval 1, so transport hiccups do not create an unbounded old-frame
queue. Header and pixels are sent in one message; the 64-byte wire header keeps
payload aligned.

Measured on 2026-12-04 with a 1920x1080 desktop / 2560x1440 active signal, both
at 144 Hz, with no display-mode change by the test:

- `1441 presents in 10.003 s = 144.06 fps`; frame interval p50 6.951 ms,
  p95 7.255 ms, p99 7.461 ms; 0/1440 intervals over 1.5 target.
- Hyper-V receive: 261.52 fps / 2.169 GB/s; receive p50 3.517 ms, p95 5.407 ms.
- Texture updates: 1402 / 10.003 s = 140.16 fps, using latest-frame semantics.

For comparison, localhost TCP reached only 95.81 fps with sync interval 1 and
89.03 fps with `--sync0`; it is not the H1 transport. A file-backed NTFS mapping
was also rejected: its writes did not become visible to Windows in real time
(the publisher ran at 160 fps, while Windows saw only the final sequence after
exit). The `--shm` code remains only to reproduce that failed experiment, not as
the proposed display architecture.

This is still a fake-gpud result. End-to-end macOS 144 Hz requires the real
viewer-link relay and a guest frame-production pipeline whose every stage also
fits the 6.94 ms throughput budget.

## Real viewer-link relay

`winfeed.c` is the separate relay process. It connects to gpud as an ordinary
viewer-link client and forwards each newest complete frame over AF_VSOCK. Only
the relay blocks on a slow Windows client; gpud's supervisor and the existing
WSLg viewer continue independently.

The fourth build output is the relay:

```sh
tools/winview/build.sh /mnt/c/Users/$USER/AppData/Local/Temp/beringia-winview.exe \
  /home/solar/beringia-work/build/winview/feed-server \
  /home/solar/beringia-work/build/winview/shm-server \
  /home/solar/beringia-work/build/winview/winfeed
```

With gpud running, start `winfeed --instance 0 --port 18145`, then use the same
Windows `--hvsock` command. `--link /path/to/viewer.sock` overrides the default
per-instance socket. The relay prints its own frame rate and send average/max;
compare those with the Windows receive/upload/Present lines.

A fake 60 Hz viewer-link daemon validated the complete relay. With a flip-model
swapchain and maximum frame latency 1, Windows reported 144.00 presents/s and
57.20 texture updates/s from a 57.45 fps received source. The older discard
swapchain dropped to about 31 presents/s with the same input, so it has been
replaced. The viewer link's own test passed too (then `viewer-link.sh`; the daemon's end is `crates/gpud/tests/link.rs` now).

## WSLg VAIL sections and the ACK-owned two-slot viewer

Build all VAIL diagnostics, the Linux producer/relay and native reader outside
the source tree. Build `winview-vail.exe` separately with `build.sh` as above:

```sh
tools/winview/build-vail.sh /home/solar/beringia-work/build144-b4/vail
tools/winview/build.sh /home/solar/beringia-work/build144-b4/vail/winview-vail.exe
```

The VAIL pool has a 64-byte global header and two fixed 1920x1080 BGRA slots.
Each 64-byte slot header contains a seqlock, the viewer-link publish counter,
guest display PRESENT seq/VBL and guest publish timestamp. Linux may reuse a
slot only after the exact `{slot, frame}` ACK arrives over AF_VSOCK. Windows
also retires stable older slots superseded before selection, and deduplicates
ACKs shared by its receiver and render threads. That early retirement is limited
to `--vail-no-trigger`; the QPC trigger benchmark instead preserves upload/local-
merge ACK backpressure. A lost ACK causes a stall or bounded merge, never a
timeout overwrite. STOP may leave the final never-read slot busy; that is
reported rather than falsely acknowledged.

WSLg mounts `virtiofs("wslg", ..., "dax")` in the system distribution. The relay
therefore runs there as `wslg` and creates the pool in `/mnt/shared_memory`.
`/mnt/wslg` is shared with the user distribution and carries the viewer-link
Unix socket; `/mnt/wslg/distro` makes the user distribution's relay executable
visible. A native viewer accepts the relay's relative object name
`WSL\\<VM-GUID>\\wslg\\{pool-GUID}` and prepends the current session's
`BaseNamedObjects` path itself.

### Fake viewer-link protocol test

From Windows PowerShell (paths below are this machine's build outputs):

```powershell
python -I '\\wsl.localhost\Ubuntu-24.04\home\solar\wt\gpu-main\tools\winview\vail_relay_test.py' `
  --viewer '\\wsl.localhost\Ubuntu-24.04\home\solar\beringia-work\build144-b4\vail\winview-vail.exe' `
  --relay '/home/solar/beringia-work/build144-b4/vail/vail-relay' `
  --feed '/home/solar/beringia-work/build144-b4/vail/vail-feed' `
  --out '\\wsl.localhost\Ubuntu-24.04\home\solar\beringia-work\build144-b4\vail\relay-new' `
  --vm '<VM-GUID>' --port 47840 --seconds 10 --fps 144
```

The runner starts the fake server in the user distribution, the relay in the
system distribution and the native viewer with `--vail-no-trigger`. It checks
both exit statuses, rejected ACKs and native ACK failures. Free-running Linux
and Windows clocks are not rate-calibrated, so this is a protocol test, not a
144 Hz acceptance run. The older `vail_pool_matrix.py` remains the QPC-triggered
slot-depth and ACK fault-injection benchmark. `vail_present_test.py` runs the
same QPC producer against the native flip presenter:

```powershell
python -I '\\wsl.localhost\Ubuntu-24.04\home\solar\wt\gpu-main\tools\winview\vail_present_test.py' `
  --viewer '\\wsl.localhost\Ubuntu-24.04\home\solar\beringia-work\build144-b4\vail\winview-vail.exe' `
  --writer '/home/solar/beringia-work/build144-b4/vail/vail-pool-write' `
  --out '\\wsl.localhost\Ubuntu-24.04\home\solar\beringia-work\build144-b4\vail\present-new' `
  --vm '<VM-GUID>' --port 47842 --seconds 120
```

Its acceptance checks are >=143.5 new uploads/s and p95 trigger-to-Present age
below two VBLs (13.888 ms), not merely 144 repeated Present calls.

### Real gpud viewer-link

Select a current gpud build and `pipe+present2`; plain `pipe` is copy-only and
older daemons may accept clients without publishing display frames. Export a
shared socket to both the existing live viewer and the VAIL relay:

```sh
BERINGIA_GPUD=/home/solar/beringia-work/build144-b4/gpud/beringia-gpud \
BERINGIA_VIEWER_SOCK=/mnt/wslg/beringia-vail-real.sock \
  gpu/dxg/scripts/ws-metal-trial.sh pipe+present2
```

Then, while that run is active, use the same runner without `--feed`:

```powershell
python -I '\\wsl.localhost\Ubuntu-24.04\home\solar\wt\gpu-main\tools\winview\vail_relay_test.py' `
  --viewer '\\wsl.localhost\Ubuntu-24.04\home\solar\beringia-work\build144-b4\vail\winview-vail.exe' `
  --relay '/home/solar/beringia-work/build144-b4/vail/vail-relay' `
  --real-link '/mnt/wslg/beringia-vail-real.sock' --connect-timeout 600 `
  --out '\\wsl.localhost\Ubuntu-24.04\home\solar\beringia-work\build144-b4\vail\real-new' `
  --vm '<VM-GUID>' --port 47841 --seconds 120
```

Use runq for macOS boots and keep the trial's normal live viewer enabled. The
VAIL viewer is an additional viewer-link client, not a replacement required for
the boot. The existing Windows 1920x1080 desktop / 2560x1440 active-signal mode
at 144 Hz remains unchanged.

For a manual native invocation, the equivalent options are:

```powershell
.\winview-vail.exe --vail 'WSL\<VM-GUID>\wslg\{pool-GUID}' `
  --vail-control 47841 --vm '<VM-GUID>' --vail-no-trigger --seconds 120
```

`--capture-compat` selects `DXGI_SWAP_EFFECT_DISCARD` only for visual capture;
flip/MPO captures through GDI or PrintWindow can otherwise be black even when
the D3D backbuffer is valid. `--check-frame` reads the backbuffer directly.
Performance measurements use the normal flip path. In no-trigger mode,
trigger-age statistics are `n/a`; receive/upload rates use Windows QPC, while
Linux relay spans and copy durations are diagnostic only. Add `--screenshot`
to the Python runner to capture the native client area through
`PrintWindow(PW_RENDERFULLCONTENT)`; `--screenshot-delay N` selects the capture
time in seconds. Use it with `--capture-compat`, not as a flip-path performance
measurement. The PNG and `relay-fake.log` stay in the external output directory.

## Route C v2 presenter: window lifecycle and input

`beringia-presenter` (built from `presenter_v2.cpp`, `window_manager.cpp` and
`input_bridge.cpp`) maps a VAIL v2 section and maintains one borderless, topmost
Win32 window and one D3D11 flip swapchain per live window surface (ids >= 1;
surface 0 is the reserved full-screen ring and gets no window). The manager:

- rebuilds a surface's window and swapchain when its `epoch` or geometry changes,
  dropping the old epoch's frame; the relay's new frame is presented and ACKed
  with the new epoch.
- destroys a surface's window when the surface leaves the section.
- caps the window surfaces at 16 (the VAIL v2 table size). When a new surface
  would exceed the cap, a closed, minimized or hidden window is evicted first;
  otherwise the surface is rejected and counted. A rejected (or evicted) surface
  is not presented or ACKed, so the relay's 500 ms stall policy releases its
  unACKed slots; the guest keeps capturing.
- hides every window in `WM_MODE_FULLSCREEN` (Alt+F11, a thread hotkey so it
  still works once the windows are hidden; bare F11 is not grabbed, so other
  applications keep it and the focused window's both key halves go to the
  guest). Capture, presentation and ACKs continue while hidden. Surface 0 is
  unaffected.
- treats `WM_CLOSE` on a surface window as "hide this Windows window and stop
  presenting/ACKing the surface". V1 cannot stop the guest's capture stream or
  close the guest window; the relay's stall policy bounds the unACKed slots. ESC
  still exits the presenter.

The client area forwards input: mouse moves/buttons and the wheel become
pointer/scroll events, and keyboard messages become HID key events. V1 input is
global HID routing: the relay writes every event to the guest's input device, so
the guest's own focused window receives keys, and clicking an occluded Windows
window hits whatever is on top in the guest (no per-surface targeting). Win32
delivers keyboard messages only to the focused window; the event's surface id is
carried on the wire but not used for routing. Alt+drag moves the borderless
window; without Alt the whole client area is guest input, so the guest's own
title-bar controls remain clickable. Alt+Enter is forwarded to the guest; every
surface HWND has `MakeWindowAssociation(DXGI_MWA_NO_ALT_ENTER)`, so it cannot
take a surface window exclusive-fullscreen. V1 maps a client point to
`guest_abs = surface window origin
(window_x/window_y) + client-local point` in points and then scales it onto the
guest HID's absolute 0..32767 axes for a fixed 1920x1080 display
(`round(guest_abs_x * 32767 / 1920)`, `round(guest_abs_y * 32767 / 1080)`,
clamped). The 32-byte event travels as the payload of a 64-byte
`VAIL2_CTRL_INPUT` record on the presenter's control connection;
`vail-relay2 --input-device PATH` (default `/dev/beringia-input`) validates it
and writes exactly the event's 32 bytes. A non-1920x1080 guest display or a
non-1:1 point/pixel scale (Retina) is not handled in V1; points outside the
display clamp to its edge.

Test from Windows (the fake producer hosts the `--control-tcp` endpoint and
asserts the mapped input records, lifecycle, ACKs, eviction and rejection):

```powershell
python -I '\\wsl.localhost\Ubuntu-24.04\home\solar\wt\gpu-main\tools\winview\vail2_present_test.py' `
  --out '\\wsl.localhost\Ubuntu-24.04\home\solar\beringia-work\c2-vail2'
```

From the user distribution, the relay test adds an input phase that writes
events to a temp file:

```sh
python3 tools/winview/vail_relay2_test.py --out "$HOME/beringia-work/c2-vail2"
```

## Route C V1: run, install and fallback

V1 is the window path beside the unchanged full-screen stream. `beringia-presenter` maps the
VAIL v2 section read-only and gives each captured window surface (ids 1..16) one borderless,
topmost Win32 window. Surface 0 stays with the existing full-screen presenter and the B7 state
machine; the window path never opens, ACKs or displays it.

Build every output (through WSL, outside the repository):

```sh
tools/winview/build.sh /path/outside/repo/winview.exe /path/outside/repo/feed-server \
  /path/outside/repo/shm-server /path/outside/repo/winfeed /path/outside/repo/vail-relay2 \
  /path/outside/repo/vail-map2.exe /path/outside/repo/beringia-presenter.exe
```

gpud prints `viewer link v2 READY path=...` when it starts; that is the relay's `--link` path.
Run the relay in the WSLg **system distribution** (`wsl.exe --system`, user `wslg`), not the user
distribution: the system distribution mounts `/mnt/shared_memory`, shares `/mnt/wslg` with the
user distribution, and reaches the user tree through `/mnt/wslg/distro`:

```sh
<vail-relay2> --link /mnt/wslg/beringia-vail2.sock --section beringia-vail2 \
  --mount /mnt/shared_memory --port 47839 --vm <VM-GUID>
```

The relay prints `VAIL2_RELAY_READY file=... path=...`; `path=` is the Windows section object
(`WSL\<VM-GUID>\wslg\<name>`, opened by the presenter under the session's `BaseNamedObjects`) and
is the source of truth. On Windows, beside the existing full-screen process (no service or
installer in V1; the binaries are plain executables):

```powershell
.\beringia-presenter.exe --section beringia-vail2 --control-port 47839 --vm "<VM-GUID>"
```

With `--vm` and a `--section` that has no backslash, the presenter derives
`WSL\<VM-GUID>\wslg\<section>` itself; the relay's printed `path=` may be passed verbatim instead.
A bare `--section` without `--vm` (or without the `--control-tcp` test transport) opens the wrong
object in the session namespace.

`--seconds N` bounds a test run. `--control-tcp` is the test-only transport used by
`tools/winview/vail2_present_test.py`; production uses the hvsocket `--vm` path.

### V1 limits

- 60 fps per window by default; every window of the frontmost application may run at 120 fps.
  Per-window 144 is not in V1.
- Fixed 1920x1080 guest display at 1:1 point/pixel. Input is scaled to the guest HID's absolute
  0..32767 axes; non-1080p, Retina/non-1:1 and multiple displays are not handled.
- Close or eviction stops presenting and ACKing; it does not stop the guest's capture stream.
  The relay's 500 ms stall policy releases unACKed slots instead. At most 16 surfaces.
- `Alt+F11` hides/shows the windows (capture, Present and ACKs continue; full-screen is
  unaffected); `Alt+drag` moves a window; the whole client area is guest input otherwise, and
  `Alt+Enter` goes to the guest (it cannot take a surface window exclusive-fullscreen).
- Input is global HID routing: the guest's own focused window receives keys, and clicking an
  occluded Windows window hits whatever is on top in the guest. V1 has no per-surface input
  targeting or guest-side window activation. Window placement is a fixed Windows cascade, not the
  guest window's origin; the origin is used only for pointer mapping.
- The relay's 500 ms stall exception means an unACKed VAIL slot can be released without the
  presenter's ACK (a crashed/hung presenter), but it is never presented afterwards.
- Code signing, notarization and an installer are P6, not V1.

### Fallback

- Do not start `beringia-presenter`: window surfaces are simply not displayed; the full-screen
  stream is unaffected.
- Do not start the capture agent or the relay: no capture surface exists; full-screen is
  unaffected.
- If an older host rejects the capture/open flag or the OPEN_FLAGS method, the agent exits 8
  before any frame; no partial window appears and full-screen stays up. A relay that rejects the
  v2 messages or disconnects does not stop the agent: gpud drops/stalls frames (counted) and the
  agent keeps capturing.
- `--capture-compat` is for screenshots of a flip/MPO window only; it is not a display fallback
  and not a performance path.

The real capture-probe/capture-agent/capture-presenter/capture-soak gates are still PENDING; see
`docs/research/2026-12-05-route-c-v1-acceptance.md` for the exact commands and observations.
