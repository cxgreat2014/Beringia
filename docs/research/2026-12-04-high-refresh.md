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

## Real guest baseline, later identified as CPU fallback (run 20261204-151037)

**Reclassification after the ring-discovery fix below:** this run and the other
`pipe+present2` runs before `20261204-161518` have no `AGXDISC ... ring N open`
lines. `xr_ring_open` looked for the old `BeringiaMetalAccelerator` class while
T13 publishes the ring device on `BeringiaAccelerator`; every process silently
fell back to local CPU Metal. These are still valid end-to-end display numbers,
but they are not remote-GPU command-path measurements.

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

## Command-wait and iconservicesagent A/B (CPU fallback only)

The persistent histograms in these pre-ringfix runs describe local CPU Metal,
not remote command completion. They showed that WindowServer's 1280x800 `get_bytes` was
only about 0.5–0.6 ms on average, while command waits dominated. One late
15-second sample from `20261204-153512` had `wait_async` mean 16.262 ms (n=498),
`wait_explicit` 15.421 ms (n=506), `writer_wait` 22.298 ms (n=334), versus
`get_bytes` 0.525 ms (n=503). `iconservicesagent` was concurrently issuing
hundreds to a thousand command waits per interval.

An opt-in user-domain disable (`20261204-154342`) raised the relay from 9.96 to
36.13 fps and Windows receive/upload to 33.72 fps, while native Present stayed
144.02 fps. However, the agent later reappeared despite
`disabled.501.plist:com.apple.iconservicesagent=true`. The 36 fps result is
therefore evidence of startup timing and renderer contention, not a clean
full-disable result and not evidence of remote-GPU contention. A subsequent system-domain disable
(`20261204-155153`) produced 14.07 fps and still had agent activity; it is not a
valid clean disable either and must not be summarized as “disabling icons is
slower”.

The process-selective mechanism is useful only after remote-ring discovery is
fixed. `build-remote-client.sh` supports `BERINGIA_CPU_METAL_AGENTS`, a colon-separated
process-name list compiled by the optional switch.c patch. Named processes stay
on local CPU Metal while the rest request the remote ring. The pre-ringfix
`cpuicons` run used only `iconservicesagent`; with every process already on the
CPU renderer, its 34.19 fps relay / 33.24 fps Windows receive result is a local
CPU/startup A/B, not a clean remote-GPU isolation result. Normal builds keep the
default behavior.

The histogram's last bin is open-ended. Reports must render it as `>100 ms`,
not as the numeric value of `UINT64_MAX/1e6`. Snapshots use a two-slot rotation
so percentiles are computed from the bins' own total rather than a concurrently
reset count.

## Remote-ring discovery fix and first true-GPU baseline

The missing ring-open lines were explained by source, not by another timing
experiment. T13's `BeringiaAccelerator` publishes `BeringiaRingDevice=true`,
and `BeringiaGPUUserClient.cpp` documents that either that display accelerator
or the older IOResources `BeringiaMetalAccelerator` serves the ring. But
`gpu/dxg/src/xr_ring.c` still called
`IOServiceGetMatchingService(..., IOServiceMatching("BeringiaMetalAccelerator"))`.
With `beringia_accel=1` that class steps aside, so the lookup failed before
`GPU_OPEN`; `switch.c` then fell back to local CPU Metal and only printed the
reason to stderr, which the harvest did not preserve.

The client now matches `IOAccelerator` plus the shared
`BERINGIA_RING_DEVICE_KEY` property. The property definition lives in the plain
C interface header used by both kext and client. The loopback fake IOKit rejects
the old class-only lookup and accepts only the property match. The complete
ring test passed, including ASan/UBSan and the ENOSYS/ENODEV fallback cases;
the macOS remote-client also rebuilt successfully.

Run `20261204-161518` is the first accepted remote-GPU run in this series. Its
trace directly proves `WindowServer ... ring 0 open` and
`iconservicesagent ... ring 2 open`, plus rings from other processes. The same
20-second drag and 25-second native-display measurement gave:

```
winfeed: 166 frames in 23.456 s = 7.08 fps
send average 2.091 ms, max 3.663 ms
Windows: 166 received/uploaded frames (6.64 fps)
Windows: 3600 presents in 25.001 s = 143.99 fps
frame interval p50 6.941 ms p95 7.656 ms p99 8.546 ms
2/3599 intervals over 1.5 target
```

Thus the first true-GPU baseline is slower than the earlier CPU-fallback runs,
and the native endpoint remains at 144 Hz. Representative 15-second intervals
around the drag now show WindowServer `wait_async` 6.253–6.731 ms,
`wait_explicit` 4.923–5.389 ms, `writer_wait` 11.688–13.096 ms and `get_bytes`
5.121–6.809 ms. Concurrent iconservicesagent intervals had hundreds of waits,
with `wait_async` commonly 16–21 ms and `get_bytes` commonly 8–20 ms. These are
call-context latencies, not additive per-frame stages (`writer_wait` can nest a
command wait), and they do not by themselves assign the whole 7 fps period.

The next controlled A/B keeps WindowServer on the proven remote ring but keeps
only iconservicesagent on local CPU Metal. Acceptance requires both the
WindowServer ring-open line and the absence of an iconservicesagent ring-open;
otherwise the run is not a valid isolation comparison with this 7.08 fps
baseline.

Run `20261204-161930` met both conditions. It did **not** improve the result:

```
winfeed: 121 frames in 23.898 s = 5.06 fps
send average 2.001 ms, max 2.921 ms
Windows: 121 received/uploaded frames (4.84 fps)
Windows: 3599 presents in 25.006 s = 143.92 fps
2/3598 intervals over 1.5 target
```

WindowServer's waits stayed in the same general range (`wait_async` often
5–7 ms, `writer_wait` about 11–15 ms). The agent's local `get_bytes` fell to
about 0.04–0.1 ms while its CPU-render waits grew, confirming the different
renderer, but this did not translate into a faster WindowServer/display path.
This single A/B does not prove that every form of GPU or CPU contention is
irrelevant; it does reject the earlier claim that isolating iconservicesagent
is the main optimization. No further change is based on that claim.

The gpud operation counters then exposed a different, previously uninstrumented
cost: some 10-second WindowServer intervals contained 2,227–4,108 synchronous
`device_supports_family` answers (5,043 in one isolation-run interval). Source
inspection showed that every `supportsFamily:` called
`xm2v_device_supports_family`, whose generated client waits for a ring answer.
The device is a process singleton and family support is immutable. The plugin
now caches the final answer, including false, in a small mutex-protected cache
keyed by device and family. The next A/B changes only this cache; its acceptance
includes both the frame-rate comparison and a large reduction in the gpud
`device_supports_family` count after warm-up.

Run `20261204-163006` passed both checks. `WindowServer ... ring 0 open` was
present, and family queries no longer dominated the daemon's answer counters:
the startup interval had 340 answers with none of the former roughly 500 family
queries in its operation leaders; later heavy intervals likewise had no family
query storm (12 queries appeared in one quieter interval). The display result
was:

```
winfeed: 477 frames in 23.653 s = 20.17 fps
send average 2.228 ms, max 4.816 ms
Windows: 477 received/uploaded frames (19.08 fps)
Windows: 3597 presents in 25.001 s = 143.87 fps
frame interval p50 6.944 ms p95 7.208 ms p99 7.536 ms
1/3596 intervals over 1.5 target
```

That is 2.85 times the 7.08 fps true-GPU baseline. The kext independently logged
243 and 252 presents in two 10-second windows (24.2 and 24.8/s). In the busy
15-second histogram around the drag, WindowServer had 1,461 `wait_async` calls
(mean 5.149 ms), 1,094 `writer_wait` calls (9.530 ms) and 1,461 `get_bytes`
calls (4.674 ms). Thus removing synchronous capability queries is a confirmed
improvement, but 60/144 Hz is not reached and command/readback work remains.

The display registration path is not doing the second memfd GPU readback in
these runs: all set `BERINGIA_DISPLAY_REG=0`, whose gpud branch registers only
metadata and publishes from the scanout surface's guest RAM. The remaining
`get_bytes` is the guest IOSurface synchronization itself. The daemon bench in
`gpu/remote/README.md` measures a 4 MB readback at 0.8–1.4 ms inside the bridge
but 4–5 ms through the remote protocol. For large textures the client normally
uses `GET_BYTES_CHANGED`: both guest and host fingerprint every 4 KiB page even
when a drag changes most pages. The next source-controlled A/B uses the
client's existing `/var/tmp/xm2v-read-whole` switch to compare whole-frame
readback against those fingerprints, without changing the renderer or display
configuration.

Run `20261204-164529` selected that file through an opt-in
`BERINGIA_TRIAL_READ_WHOLE=1` image probe. Whole-frame readback was worse:

```
winfeed: 343 frames in 23.469 s = 14.61 fps
send average 2.115 ms, max 4.016 ms
Windows: 343 received/uploaded frames (13.72 fps)
Windows: 3594 presents in 25.004 s = 143.74 fps
9/3593 intervals over 1.5 target
```

The daemon's WindowServer ring carried about 340 MB out in its startup interval,
versus about 71 MB with changed-page responses. Whole readback therefore both
lost performance and transferred much more data; the proposed adaptive
whole-frame optimization is rejected.

More importantly, the user reported alternating corruption and normal output
while this run remained live. A six-frame capture sequence showed two normal
frames followed by severe horizontal coloured noise. The run was stopped and
harvested. There were no `syncToIOSurface failed`, display lookup miss, ring
failure or WindowServer crash messages. The screenshot sequence is local
experiment evidence, not a repository artifact. This makes the whole-readback
run invalid as a performance-only result and makes correctness the next gate.

Source inspection found that completion waits used one global **concurrent**
queue. `gIOSurfaceLastWriter` orders a texture read against its previous writer,
but it does not order completion-time writes back to an IOSurface. An older
command buffer can therefore flush after a newer command buffer has already
written the same surface. A per-`XcmQueue` serial wait queue now preserves
completion/flush order within each Metal queue without serializing unrelated
queues. The next A/B keeps whole-readback fixed and changes only this ordering;
its acceptance includes clean successive viewer captures as well as the 14.61
fps comparison. The cause is not considered proven until that visual check
passes.

That check failed. Run `20261204-170030` still alternated between normal frames
and the same horizontal noise, and its relay rate fell to 11.65 fps (Windows
11.20 fps, Present 144.06 fps). The per-queue serial completion change was
therefore reverted; it is not retained as a fix. A changed-page control using
the earlier family-cache build is the next visual comparison, to separate a
whole-readback-specific defect from a shared display-path defect.

Run `20261204-170424` supplied that control with `build144-family`, no
whole-readback switch, a live WSLg viewer and a direct WindowServer ring-open
line. Eight foreground captures 300 ms apart contained three normal frames and
five full-screen horizontal-noise frames, in the same alternating pattern. The
run was stopped and harvested. Thus the corruption is **not whole-readback
specific**: it belongs to the shared scanout/display path (or to a common guest
synchronization path), and no further performance experiment is valid before
this correctness gate passes.

Source review then narrowed the next diagnostic to the direct guest-RAM path.
`display_guest_image()` bypasses `display_lookup_image()`'s BGRA check and keeps
its host mapping keyed only by page-list PA and length, while the kext counts a
surface-id change on every present. The kext's `SurfacePages` comment says the
surface descriptor stays prepared/wired, but its current structure stores no
descriptor and the fill calls `complete()` immediately. These are not yet proven
to be the cause. The next run changes no display behavior: gpud logs the first
512 PRESENTs' surface id, pixel format, page-list PA and remap decision, with an
explicit `ALIAS` marker when a different surface reuses the current mapping.
The acceptance evidence is the actual id/format/PA sequence; a mapping alias or
unexpected format must be demonstrated before changing the lifetime code.

Run `20261204-172748` still alternated between normal and noise frames, but the
first 463 traced PRESENTs were all 1280x800 BGRA with 5120-byte rows. They
alternated between two distinct page-list PAs and **every one remapped**; there
were zero `ALIAS` markers and zero `remap=0` entries. This rejects the suspected
format bypass and same-PA mapping alias for the observed interval. The run was
stopped and harvested without changing the mapping code.

The next controlled visual A/B leaves the same family-cache guest and kext in
place but sets `BERINGIA_DISPLAY_GUEST=0` and `BERINGIA_DISPLAY_REG=1`: gpud then
uses the pre-existing registered readback image instead of the scanout's direct
guest-RAM mapping. Its acceptance is a sustained sequence of clean foreground
captures with successful image-table lookup. Clean output would isolate the
defect to the direct mapping/lifetime path; continued noise would instead point
to the common guest synchronization/readback path. This is a correctness control,
not a performance candidate.

Run `20261204-173329` passed that control: all eight foreground captures were
clean, while the daemon reported every display PRESENT as SHOWN and no image
lookup miss. The same guest's registered GPU-readback pixels are therefore good;
the alternating corruption is isolated to the direct scanout guest-RAM mapping,
not to whole/changed readback, WindowServer's renderer or the Windows endpoint.

A follow-up diagnostic keeps both sources enabled and compares the direct mapping
with the registered image for every PRESENT, one 4 KiB page at a time. It logs the
surface id, seed, page-list PA, number and first offset of differing pages while
still publishing the direct source. This should distinguish a wrong backing-page
list from a same-bytes/lifetime race without inferring either from the screenshot.

Run `20261204-174020` supplied that comparison. Early PRESENTs included two frames
whose direct mapping differed in **1000/1000 pages**, with zero direct bytes while
the registered image already contained nonzero pixels; later frames mostly
matched, with smaller transient differences around changing content. This proved
that the direct surface was not always CPU-synchronized at PRESENT time.

The IOAF2 source explained the ordering defect. `transaction_queue_gated`
(0x4d20a) stores `submitTransaction()`'s result at transaction +0x58 and queues a
fence with the display machine. `event_interrupt_gated` (0x4c9c2) uses the pending
sentinel to wait for the machine's readiness check and only then calls
`performTransaction`. Beringia instead copied/published in `submitTransaction`
and returned zero, bypassing that readiness path. Its handwritten declaration
also made `performTransaction` return `void`, although the event loop consumes its
IOReturn. A test implementation returned the base pending result from `submit`, performed
the same copy/PRESENT work in `performTransaction`, and declared/returned
IOReturn at that slot. Run `20261204-175404` did reach `performTransaction`, but
its direct mapping still alternated normal frames and horizontal noise, so that
fence-only change was reverted. GPU transaction readiness does not include the
plugin's subsequent CPU readback/flush.

The next change is therefore at the actual notification boundary. A GPU-encoded
shared-event signal can make CoreDisplay submit its transaction before the
command buffer's asynchronous `_flushIOSurfacesOnce` has run. For a command
buffer that already has dirty IOSurface textures, `encodeSignalEvent` now records
shared-event values instead of encoding an early GPU signal. After the GPU wait
and CPU IOSurface flush, the plugin sets those values through the existing
`xm2v_shared_event_set_signaled_value` bridge, before completion handlers run.
Non-IOSurface command buffers and scheduled-event calls keep their old path.
The next visual acceptance again uses the original kext and direct guest RAM;
the event deferral must be validated by clean consecutive frames and normal
continued presentation, not just by reaching a higher FPS.

That experiment also failed. Run `20261204-180248` produced eight noise frames
out of eight and presentation nearly stopped, so the event deferral was reverted.
The runtime's `event.rs` explains why the CPU setter cannot replace the encoded
signal: a host set is a floor for waits and listeners and never signals the
Vulkan semaphore observed by the transaction fence.

The immediate correctness resolution is to disable the direct guest-RAM path by
default. It remains available only as `BERINGIA_DISPLAY_GUEST=1` for a future
protocol that explicitly acknowledges the plugin's CPU flush. With the switch
unset, gpud uses the registered readback image, which was the clean control in
run `20261204-173329`. This restores the second readback and is intentionally a
correctness fallback, not a performance optimization. Re-enabling single-readback
requires a real GPU-complete → CPU-flush → display-present acknowledgement;
neither an IOAF2 fence nor the current shared-event host setter supplies it.

Run `20261204-181141` validates the stable default with the original kext, the
family-cache changed-page guest, no `BERINGIA_DISPLAY_REG` override and no
whole-readback switch. Twelve Finder captures were clean; after Chrome started,
another **12/12** foreground captures were clean while the page's running-time
counter advanced from 60 to 63 seconds. At an intermediate sample the display
ring had 214/214 SHOWN answers and zero UNKNOWN/dropped/bad entries. The
viewer-link round-trip test also passed. This run is intentionally left live for
the user. It resolves the reported alternating corruption by withdrawing the
unacknowledged direct-mapping optimization; it does not claim a new FPS result.
