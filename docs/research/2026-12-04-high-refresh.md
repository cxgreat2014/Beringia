# 144 Hz display branch: H1 evidence (2026-12-04)

Branch: `work-144hz`. This is a display-transport experiment, not a claim that
macOS itself already produces 144 frames/s.

## Starting constraints and measurements

- The real macOS drag measurement on main was 16.5 fps = 60.6 ms/frame
  (run `20261204-101316`). `syncToIOSurface` accounts for 8–10 ms; the remaining
  roughly 50 ms has not been assigned to individual functions.
- A fake gpud through the existing viewer-link and WSLg reached 59.5 fps, so the
  current WSLg path is sufficient for 60 Hz but is not the 144 Hz endpoint.
- The monitor is currently configured by the user as a 1920x1080 **desktop mode**
  and a 2560x1440 **active signal mode**, both at 144 Hz. Experiments after this
  setting stayed windowed and did not change display modes.

## What was proven

### Native D3D11 endpoint

An exclusive 2560x1440 @ 144 Hz test, before the user fixed the current desktop
configuration, produced:

```
1439 presents in 10.002 s = 143.88 fps
frame interval p50 6.944 ms, p95 7.008 ms, p99 7.176 ms
21.219 GB of changing RGBA texture uploads in 10 s
```

This proves that the RTX 3060 Ti, D3D11 swapchain and monitor can sustain the
target display rate. A windowed `Present` count alone was not treated as proof;
this run also reported the actual Windows display mode as 2560x1440 @ 144 Hz.

### Transport comparisons, 1920x1080 changing RGBA frames

| Path | Present/result | Receive or source evidence | Conclusion |
|---|---:|---:|---|
| localhost TCP, sequential receive | 95.81 fps | receive p50 8.553 ms; 0.795 GB/s | insufficient |
| localhost TCP, `--sync0` | 89.03 fps | receive p50 9.655 ms; 0.738 GB/s | not a vsync problem |
| NTFS file-backed mmap, publisher | 160.00 fps | 1600 frames in 10 s | producer only |
| NTFS file-backed mmap, Windows | one new frame | only final seq 1600 after publisher exit | no real-time coherence; rejected |
| AF_HYPERV, sequential header+payload | 139.55 fps | receive p50 6.760 ms; 1.157 GB/s | close, still short |
| AF_HYPERV, combined message | 141.82 fps | receive p50 6.496 ms; 1.176 GB/s | better, still short |
| AF_HYPERV, 64-byte aligned header | 139.59 fps | receive p50 6.709 ms | alignment was not the fix |
| **AF_HYPERV, async double-buffered receive** | **144.06 presents/s** | **261.52 received fps / 2.169 GB/s** | **H1 transport passed** |

Final async run:

```
RESULT 1441 presents in 10.003 s = 144.06 fps
frame interval p50 6.951 ms p95 7.255 ms p99 7.461 ms
>1.5 target: 0/1440
Hyper-V received 2616 frames (261.52 fps), uploaded 1402 (140.16 fps)
receive p50 3.517 ms p95 5.407 ms; received payload 2.169 GB/s
```

The receive rate and the texture-update rate are intentionally different:
the receiver drains the transport continuously while the 144 Hz renderer takes
only the latest complete frame. An earlier run exhausted its 2160-frame input in
8.165 s (264.55 fps), so its lower update count was an input-duration artifact,
not a receive cap.

## Source-guided implementation details

- WSLg's `WSLGd/main.cpp` binds an `AF_VSOCK` listener and derives the Windows
  service GUID from the port.
- WSL's `src/windows/common/hvsocket.cpp` supplies the native sequence:
  `AF_HYPERV/HV_PROTOCOL_RAW`, `HVSOCKET_CONNECTED_SUSPEND`, wildcard bind, then
  `HV_GUID_VSOCK_TEMPLATE` with `ServiceId.Data1 = port`.
- `tools/winview/winview.cpp` uses the same mechanism. Its receiver owns the
  socket; only two pointers are swapped under a mutex. D3D uploads occur under
  that mutex so a publisher can never replace a buffer during upload. No frame
  pixels are copied between the two Windows receive buffers.
- Build products go outside the repository. No WSL networking, proxy, firewall,
  `.wslconfig` or display settings are changed by the current windowed tests.

## Failed route retained only for reproduction

`--shm` and `shm_server.c` reproduce the NTFS-mapped-file experiment. They are
not the architecture: a small `flush()+close()` probe initially looked coherent,
but the sustained three-slot test showed that updates were not visible to
Windows until the publisher ended. The WSLg virtiofs/DAX share was also probed
in a private mount namespace. `readdir` was unsupported and the initial file
creation/truncation returned `EINVAL`; no performance claim was made from that
incomplete probe.

## Next gate: real gpud relay

`tools/winview/winfeed.c` now implements the separate Linux relay from the
existing viewer-link client protocol to AF_VSOCK. Blocking sends belong in this
relay, not in gpud's supervisor loop. When the Windows client is slow or
disconnects, gpud continues publishing to other clients and the relay resumes
from the newest complete link frame.

A fake 60 Hz link daemon verified HELLO/SETUP, relay and native presentation.
The relay sent 59.15 fps. With a flip-model swapchain and frame latency 1,
Windows reported 144.00 presents/s and 57.20 texture updates/s from a 57.45 fps
source, with p50 6.936 ms and no slow frames. The earlier discard swapchain gave
31.56 presents/s with similar input and was therefore replaced; low source rates
must not throttle the native Present loop.

For a real guest, use `runq` and show the existing live WSLg viewer as a control,
then record separately:

The first attempted real run, `20261204-145631`, was rejected and stopped: its
summary was `FAILLINE: display: no presents`. Inspection showed that the trial
had started a gpud from 2026-12-02, while its Linux bridge, macOS bridge and
remote-client were from 2026-12-01. That binary had no viewer-link support and
could not exercise the current display ABI. The complete bridge → CPU bundle →
remote-client → gpud chain is therefore rebuilt from the same `xnu_m2v.h` before
any real-guest performance claim. `winfeed` also now retries the viewer-link
connection for a bounded period so a stale socket from an earlier run does not
win the race against the new gpud.

1. gpud PRESENT production rate;
2. relay receive/send rate and send blocking time;
3. Windows receive, texture-update and actual Present rates;
4. stale/duplicate frame counts and input correctness.

Only after those numbers are available should the guest command-wait/readback
pipeline be changed for 144 Hz.

## Real guest baseline (run 20261204-151037)

The rebuilt run completed its trial with no failure line. Its desktop is
1280x800, so its byte rates are not directly comparable with the earlier
1920x1080 runs. The existing WSLg viewer stayed live and the new native Windows
viewer ran in parallel.

Idle for 15 s: 17 received/uploaded frames (1.13 fps), while Windows produced
2162 presents in 15.004 s = 144.10 fps, p50 6.943 ms and no slow frames.

A 25 s window covering a 20 s, 120 Hz-input drag plus idle time gave:

```
winfeed: 240 frames in 24.102 s = 9.96 fps
send average 2.010 ms, max 3.980 ms
Windows: 240 received/uploaded frames (9.60 fps)
Windows: 3601 presents in 25.000 s = 144.04 fps
frame interval p50 6.945 ms p95 7.288 ms p99 8.043 ms
0/3600 intervals over 1.5 target
```

The relay and native endpoint are therefore not the real-guest limit. gpud's
PRESENT production remains the limit. `fbperf` reported zero framebuffer frames
as expected under present2 (its framebuffer is stale); its 2399/2400 input
records, not that stale-frame counter, are the drag evidence.

The first instrumented run, `20261204-152126`, loaded the correct new Mach-O
UUID but archived no `XCM PERF` entries: macOS did not persist the experiment's
`os_log_info` calls. The summary was changed to `os_log_error` so the next run's
histogram survives `harvest.sh`; the run itself was not used as latency evidence.
