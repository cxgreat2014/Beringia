# Windows display experiments (archived)

The programs that answered, between 2026-12-04 and 2026-12-13, whether a native Windows window can show macOS's
display, and how. They are kept for what they proved and how they measured it; they are **not built, not tested and
not maintained**: no build script, artifact, gate or test of the repository uses them. The product they led to is
`beringia-windows.exe` (crates/windows) with `beringia-relay` (crates/relay), step 3 of the Rust migration
(docs/superpowers/plans/2026-12-13-rust-migration.md); its throughput without a boot is in crates/windows/tests/README.md.

Every file here builds as it was at commit `5bd3a53` (the last before step 3), from its old place: `tools/winview/`
(with `build.sh` and `build-vail.sh`), `tools/perf/link-fps.c` (`make -C tools/perf link-fps`),
`crates/gpud/examples/vail-feed.rs` (`cargo build -p beringia-gpud --example vail-feed`). `link.h`, `viewer_link.c` and
`viewer_link.h` are viewer link v1 (the WSLg viewer's frame link, removed in step 3), which `link-fps.c`, `winfeed.c`
and `vail-feed.rs` speak. Paths in the text below are as they were then.

| Program | What it is | What it showed | Where it is recorded |
| --- | --- | --- | --- |
| `winview.cpp` (`beringia-winview.exe`) | a D3D11 window with a CPU-made 1080p frame, then the receiver of the feeds below | flip-model presents at 144 Hz with p95 frame intervals 7.3 ms (H1) | this file, "Measure..." and "Hyper-V socket frame feed" |
| `feed_server.c`, `feed_protocol.h` | a fake gpud sending frames over AF_VSOCK | Hyper-V sockets carry 261 frames/s, 2.2 GB/s; localhost TCP 96 fps | this file, 2026-12-04 |
| `shm_server.c`, `shm_protocol.h` | the same over a file-backed NTFS mapping | rejected: Windows saw the writes only after the writer exited | this file |
| `winfeed.c` | a relay from viewer link v1 to AF_VSOCK | 57 new frames/s from a 57 fps source, 144 presents/s | this file, "Real viewer-link relay" |
| `vail_relay.c`, `vail_pool.h`, `vail_pool_write.c`, `vail_pool_read.cpp`, `vail_pool_matrix.py`, `vail_present_test.py`, `vail_relay_test.py`, `vail-feed.rs` | VAIL v1: one 1080p two-slot pool in WSLg's DAX section, ACK-owned | the section is visible to Windows in real time; the ACK-owned slots never tear | this file, "WSLg VAIL sections..."; docs/research/2026-12-04-high-refresh.md; docs/research/2026-12-06-vail-recheck.md |
| `vail_share.cpp`, `vail_import.cpp`, `vail_map.cpp`, `vail_map2.cpp`, `vail_open.cpp`, `vail_sections.cpp`, `vail_views.cpp` | probes of how Windows names and maps WSLg's sections | the object is `\Sessions\N\BaseNamedObjects\WSL\<VM>\wslg\<name>`, opened with NtOpenSection | docs/research/2026-12-04-high-refresh.md (the VAIL sections) |
| `dxgi_capture.cpp` | a Desktop Duplication capture of the screen | what a flip-model window really showed (GDI captures of one are black) | docs/research/2026-12-04-high-refresh.md |
| `link-fps.c` | viewer link v1's frame and copy rate | the guest's rates behind the WSLg viewer | docs/research/2026-12-04-06-worklog.md |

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
