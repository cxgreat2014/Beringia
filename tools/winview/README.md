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
replaced. `tests/gpu/viewer-link.sh` also passes.
