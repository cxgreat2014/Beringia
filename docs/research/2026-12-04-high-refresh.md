<!-- SPDX-License-Identifier: GPL-2.0-only -->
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
in a private mount namespace. `readdir` was unsupported, while GUID `open`,
page-sized `fallocate` and `mmap` succeeded; the reported `EINVAL` came from
`unlink`. The initial native `OpenFileMappingW` failure was an object-namespace
error, not a failure of VAIL itself; the source-derived NT path and successful
mapping are documented below.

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
viewer-link round-trip test also passed. This run was initially left live for
the user, then stopped and harvested for the network investigation below. It
resolves the reported alternating corruption by withdrawing the unacknowledged
direct-mapping optimization; it does not claim a new FPS result.

## P0: guest Chrome has no network

The macOS guest does not automatically share WSL's network namespace. Its
`BeringiaNet` kext exchanges Ethernet frames with Linux's `beringia0`; only
`tools/net/beringia-net.sh up` assigns 192.168.77.1/24, starts dnsmasq for DHCP
and DNS, and enables the instance's NAT. `chrome-demo.sh` already runs that at
three seconds, but `ws-metal-trial.sh` omitted it. On run `20261204-181141` the
measured state was `beringia0 DOWN`, no dnsmasq and no NAT.

Bringing the existing service up gave the guest lease 192.168.77.42 and working
WSL-to-guest ping; Chrome then loaded external Google results. The trial script
now starts the same service at three seconds by default and cleans it up on exit
or failure, including kept runs. `BERINGIA_TRIAL_NET=0` is an explicit offline
experiment switch. A fresh-run acceptance must show a new DHCP lease without
manually invoking the script, followed by an external page in guest Chrome.

The follow-up report that only Google worked exposed a second, independent
layer. With XNU stopped, WSL's own direct HTTPS requests to Google, kernel.org,
Baidu and YouTube all timed out after 12 seconds although DNS returned answers.
The existing reverse SOCKS tunnel, whose outbound connections leave from
Windows, fetched the same four URLs successfully: Google returned 302 and the
other three returned 200, in 0.148-0.801 seconds. This is the host/TUN behavior
already recorded in `current-issues.md`, not evidence of per-site filtering in
`BeringiaNet` or the guest NAT.

`BERINGIA_TRIAL_PROXY=socks5://192.168.77.1:1080` now adds that proxy only to
the trial's Chrome process; it does not change Windows proxy, firewall or WSL
configuration. The same option installs an extended guest `netprobe.sh` that
compares direct and `socks5h` HTTPS for all four sites. Run job
`20261204-191702-p0-chrome-socks-2074335` exercised automatic DHCP/NAT, the
guest probes, and scripted Chrome navigation; its result is recorded below.

Run `20261204-191706` obtained 192.168.77.42 automatically, installed a default
route through 192.168.77.1, and answered both gateway and 1.1.1.1 pings. Its
guest probe returned **200 for all four direct HTTPS fetches**. The proxied set
returned 200 for Google, kernel.org and YouTube; Baidu's remote DNS resolution
timed out once. Thus neither direct guest networking nor the proxy should be
described as uniformly broken. The scripted `fbshot` images are not Chrome
acceptance evidence: this `present2` variant sends scanout to the display ring,
so the legacy framebuffer still showed the boot logo. The trial's exit 1 was a
separate log-path bug in its Safari check (it read a removed temporary file),
not a network failure; that check now reads the preserved experiment log.

### WSL and mihomo TUN follow-up

The user then asked why WSL itself no longer reliably went through mihomo TUN.
Windows routes, WSL NAT routes, DNS and MTU 1500 were all correct, and mihomo
v1.19.18's logs showed the expected rule matches. Packet-level tests separated
two failures: some SYNs received no SYN-ACK and never appeared in the core log;
other connections completed the TCP handshake but stalled in TLS. The latter is
an upstream/session issue, not evidence that WSL bypassed TUN.

With the user's explicit approval, only `tun.stack` was changed from `mixed`
(whose TCP side uses `system`) to `gvisor`, in both the persistent mihomo
configuration and its active generated configuration, after local backups. A
configuration reload preserved the other proxy rules, firewall settings,
`.wslconfig` and display modes. Under gVisor, 12/12 captured Baidu/kernel.org
handshakes received SYN-ACK. Two four-site short-timeout rounds were 23/24: one
kernel.org TLS handshake exceeded the deliberately short 3 s limit, while the
original 12 s test then passed all four sites. Windows' own four-site check also
passed. This supports keeping gVisor for the WSL SYN failure; it does not claim
that the proxy's upstream nodes can never be slow. A later reverse-SOCKS check
also had one Google TLS error while the other three sites succeeded, confirming
that the fallback is not an absolute availability guarantee either.

## 144 Hz budget implementation: G0 and the first B3 numbers

The approved budget work is now implemented as low-overhead gpud histograms,
one sampled guest/host clock anchor per second, display seq integrity counters,
and `tools/perf/frame-budget.py`. `BUDGET` records include their 17 raw bins so
multiple 10-second windows can be aggregated without pretending that the mean
of per-window p95 values is a whole-run p95. The report tool was checked with
synthetic 144-seq/s records and real bench logs; real-guest FRAME/BUDGET
acceptance is a separate gate.

The loopback harness itself had two independent problems: `build.sh` did not
build the `bgr10-ring`/`bgr10-local` binaries that `test-loopback.sh` invoked
(exit 127), and `threads_ns` could fail when a thread exited between the
`/proc/PID/task/*` glob and its `schedstat` read. Both are fixed. Ring, t2/t3,
bench and kill tests then ran; bgr10 still fails because this dzn build lacks
the required A2R10G10B10/A2B10G10R10 color-attachment support. That is not
hidden as a passing test and is not attributed to the budget instrumentation.

The modified bench retains the default 1024x1024, 20-I/O-round behavior and
adds `BENCH_WIDTH`, `BENCH_HEIGHT`, `BENCH_IO_ROUNDS` plus p95. At 1920x1080,
100 rounds per measurement on the RTX 3060 Ti, with no concurrent GPU test:

| Measurement | Local bridge median / p95 / p99 (ms) | Remote ring median / p95 / p99 (ms) |
|---|---:|---:|
| texture readback | 1.220 / 1.541 / 3.343 | 5.148 / 5.947 / 22.049 |
| shared-buffer fill+wait | 2.553 / 2.984 / 6.443 | 7.412 / 8.259 / 23.067 |
| texture upload+ping | 0.711 / 6.162 / 15.329 | 1.718 / 7.279 / 52.835 |

The readback timer surrounds `xm2v_texture_get_bytes` after the clear has
completed; fill+wait includes command creation, commit and completion wait.
Thus the local 1.220 ms readback must not be quoted as the current remote
pipeline's cost. The ring adds about 3.928 ms at the median, and remote
fill+wait alone exceeds the entire 6.944 ms frame budget. These results reject
shipping the present ring serialization/copy path unchanged; they do not yet
prove that a GPU-handle or shared-section design meets 144 Hz.

Run `20261204-213120` is explicitly excluded from guest baseline evidence. The
trial's default `BERINGIA_REMOTE_CLIENT_OUT` selected a 2026-12-01 bundle;
WindowServer repeatedly aborted on missing `newTiledTextureWithDescriptor` and
buffer-to-texture blit selectors. gpud had zero serving processes and display
rings. The earlier validated `build144-family/remote-client` must be specified
until the default artifact is rebuilt, exactly as it was for run
`20261204-191706`.

### B4/B5 source finding: an existing VAIL object-sharing command

Simply sending dzn's `OPAQUE_FD` integer to native Windows would be invalid.
Mesa dzn's non-Windows `GetMemoryFdKHR` transfers ownership of a real Linux fd,
and dxgkrnl documents that fd as representing an NT handle inside the kernel;
an AF_VSOCK byte stream cannot duplicate that fd into a Windows process.

The WSL2 kernel source nevertheless exposes a purpose-built route:
`LX_DXSHAREOBJECTWITHHOST` (`include/uapi/misc/d3dkmthk.h`) takes device and
object handles and returns `object_vail_nt_handle`. `dxgvmb_send_share_object_with_host`
forwards the request synchronously to the host and returns the VAIL handle to
Linux userspace. `/usr/lib/wsl/lib/libdxcore.so` exports
`D3DKMTShareObjectWithHost`; `libd3d12core.so` imports it together with
`D3DKMTShareObjects` and `D3DKMTOpenResourceFromNtHandle`. This is the source-
backed candidate for the native Windows import prototype. The remaining
pre-experiment question is how the D3D12 userspace path supplies the local
device/object handles and how the returned VAIL handle is opened on Windows;
no successful native import is claimed yet.

## G0 real-guest result (run 20261204-214144)

This run used the known-good family-cache bundle and the new gpud. WindowServer
opened the real remote ring. The guest remained **1280x800**, so these figures
are a stable-guest baseline, not a 1920x1080 acceptance run.

- 2,253 PRESENTs: 2,253 SHOWN, zero UNKNOWN/dropped/bad and zero seq gaps,
  repeats or out-of-order messages. The 288 sampled clock anchors span 454.480
  seconds and count 4.949 display seq/s.
- The daemon's second registration readback (8,165 calls) had mean 7.291 ms;
  whole-run histogram upper bounds were p50 <= 6.944 ms, p95 <= 20 ms and
  p99 <= 50 ms. Registration total had mean 7.425 ms.
- Display processing had mean 0.952 ms and p95 <= 2 ms; viewer publish had mean
  0.944 ms and p95 <= 2 ms. The current overrun is therefore not centered on
  the final viewer publish.
- Guest call-context histograms (not additive stages) had: get_bytes n=10,595,
  mean 13.098 ms; flush_iosurfaces n=15,553, mean 9.010 ms; wait_async n=15,558,
  mean 26.210 ms; writer_wait n=3,827, mean 37.701 ms. The old guest log lacked
  raw bins, so no whole-run guest percentile is inferred. New guest records emit
  all 16 bins and an explicit >100 ms open-ended label.

`trial/frame-budget.md` is the combined report, with replayable JSON and sampled
FRAME CSV beside it. It parses the original unified-log JSONL rather than the
number-normalized `ws.txt`. The run ended with no macOS crash report, but gpud
received SIGBUS during teardown after the measurements; this teardown defect
is recorded rather than described as a clean daemon exit.

## B4 host rejection and the successful B5 VAIL data plane

### B4 is still blocked by the host, not by an untested importer

`tools/winview/vail_share.cpp` now creates a real D3D12 device on the DXCore
hardware adapter (a default null-adapter device failed), then a 16 MiB heap with
`D3D12_HEAP_FLAG_SHARED | D3D12_HEAP_FLAG_SHARED_CROSS_ADAPTER` and a 1920x1080
BGRA row-major, copy-only placed texture. Both resource creation and a separate
shared-fence creation succeed. `ID3D12VirtualizationGuestDevice::ShareWithHost`
nevertheless fails for **both** objects. The complete ioctl trace contains
`LX_DXSHAREOBJECTWITHHOST`, and dxgkrnl reports:

```
dxgvmb_send_share_object_with_host:
Host failed to share object with host: -22 c0000001
```

Thus no valid VAIL NT handle has been produced and `vail-import.exe` has not
performed a successful native import. Further flag changes without a source-
backed host support condition would be blind experimentation. B5 is therefore
the active data-plane candidate; this is not a claim that B4 can never work on a
different host implementation.

### The actual VAIL object namespace

The working Weston (`7fbf69314f8a74450c265650232f66f59a4e0630`) and FreeRDP
(`f31f15e7cc3dd3c84916ca5241f67fcb74c915cb`) sources show the complete sequence:
`rdp_allocate_shared_memory` creates `{GUID}` with `open(O_EXCL)`, page-sized
`fallocate` and `mmap`; `rdprail.c` then sends `GFXREDIR_OPEN_POOL`,
`CREATE_BUFFER`, and `PRESENT_BUFFER`. `OPEN_POOL` registers a pool for **msrdc
presentation**; it is not required merely for another native Windows process to
map the section directly.

WSL's `HcsVirtualMachineBackend::AddSharedMemory` constructs
`WSL\<VM-GUID>\wslg`. `GuestDeviceManager::CreateSectionObjectRoot` supplies the
missing namespace root. On this session the full name is:

```
\Sessions\1\BaseNamedObjects\WSL\E35A61F0-0610-4B4D-B96A-406021BD7968\wslg\{pool-GUID}
```

A normal `OpenFileMappingW("{pool-GUID}")` searches the wrong directory. Using
`NtOpenSection` on the source-derived full path succeeded on a live Weston pool:
the native view was exactly 8,294,400 bytes and the controlled first pixel
changed from `0x424242ff` to `0x464646ff` in 50 ms. The earlier inference that VAIL
mapping itself had failed is withdrawn. `vail-open.exe` reproduces this mapping;
`vail-sections.exe` and `vail-views.exe` are read-only diagnostics. The handle
enumerator also now grows its buffer on `STATUS_INFO_LENGTH_MISMATCH` and takes
its temporary Section handle **before** the system-handle snapshot.

A separate directionality probe found that a Windows write to the mapped control
word was readable back on Windows but was still zero in the WSLg system distro
five seconds later. Host→guest writes through this mapping are therefore not an
accepted ACK/clock channel. The benchmark and the future slot-ownership protocol
use AF_VSOCK for control; guest→host pixel visibility uses the VAIL section.
This negative result is just as important as the successful pixel mapping.

### Fixed-slot, single-clock B5 result

`vail-pool-write.c` creates a page-rounded three-slot VAIL pool. Every slot has a
seqlock, a monotonically increasing frame number and a full 1920x1080 payload in
which every 32-bit word depends on that frame and slot. `vail-pool-read.cpp` maps
the pool read-only, selects the newest stable slot from the lightweight headers,
and validates every payload word of that display candidate. All slots are
covered as publication rotates. A stable seqlock with a bad payload, a zero page,
or an old sequence is a hard failure; seeing an odd/changing seqlock only causes
a retry and is never counted as a torn frame.

Windows sends each frame number over AF_VSOCK at 144 Hz and records its QPC send
time. Linux writes that frame immediately. Windows measures the same QPC at the
point where the complete payload has been read and verified. This avoids all
wall-clock and guest/QPC offset assumptions. Earlier wall-clock, one-point and
two-point guest-clock calibrations produced impossible negative ages and were
rejected rather than published as latency evidence.

| Run | New frames | Gaps / old / stable-bad / zero | Trigger→fully visible p50 / p95 / p99 (ms) | Maximum |
|---|---:|---:|---:|---:|
| 10 s | 1440/1440 (144.000/s) | 0 / 0 / 0 / 0 | 2.836 / 5.070 / 5.162 | 5.287 ms |
| 60 s | 8640/8640 (144.000/s) | 0 / 0 / 0 / 0 | 3.804 / 5.433 / 6.128 | 20.224 ms |

The 60-second trigger rate was 143.997/s. Only the single 20.224 ms tail exceeds
the 6.944 ms frame period; p95 and p99 remain inside it. This passes the B5
**microbenchmark** gate and rejects the earlier claim that shared sections lack
real-time visibility. It does not claim that macOS produces 144 new frames/s,
that Windows D3D upload/Present is already connected to this pool, or that the
slot ownership protocol is finished.

### B6 slot depth and backpressure

The matrix runner is `tools/winview/vail_pool_matrix.py`; its eight complete logs
and `summary.txt` are outside the repository in
`build144-b4/vail/matrix-20261205-001/`. A dedicated Windows sender thread kept
144.001–144.003 triggers/s while the reader slept for the injected endpoint
delay. All eight cases completed with zero stable-bad, zero-page, old-seq or
control errors.

| Slots | Delay | New frames/s | Seq gaps | Age p95 / p99 (ms) | Seqlock retries |
|---:|---:|---:|---:|---:|---:|
| 1 | 0 ms | 144.0 | 0 | 3.503 / 3.891 | 9,934,418 |
| 2 | 0 ms | 144.0 | 0 | 5.954 / 6.571 | 23,630 |
| 3 | 0 ms | 144.0 | 0 | 6.032 / 7.031 | 46,229 |
| 4 | 0 ms | 144.0 | 0 | 6.052 / 6.657 | 35,608 |
| 1 | 5 ms | 63.5 | 805 | 20.483 / 21.308 | 3,839,363 |
| 2 | 5 ms | 63.6 | 804 | 23.662 / 24.263 | 36,187 |
| 3 | 5 ms | 63.8 | 802 | 23.233 / 23.813 | 56,101 |
| 4 | 5 ms | 64.2 | 798 | 22.989 / 23.627 | 21,952 |

One slot is correct under the seqlock but spends millions of spins per second
and is therefore not a practical choice. Two slots remove about 99.76% of those
retries and are the minimum practical depth in this test; three and four do not
improve baseline throughput or p95. A synchronous 5 ms endpoint delay reduces
every depth to about 64 new frames/s and beyond two VBLs of p95 latency. More
slots cannot hide a synchronous upload/Present endpoint. G1 therefore selects
the B5 VAIL data plane with **two slots as the initial depth**, an asynchronous
Windows upload/Present consumer, and bounded latest-frame merging rather than a
larger or unbounded queue. The next implementation gate is slot ownership and
ACK over the independent control channel, then native D3D presentation and real
macOS integration—not a claim that the 144 Hz product goal is already met.

### G2 exact ACK ownership and fault injection

The two-slot producer now records the exact frame owned by every slot. It reuses
a slot only after receiving an ACK containing both that slot index and that frame
number. A duplicate, stale or otherwise unmatched ACK is rejected. If an ACK is
lost, the producer stalls or merges its newest pending frame; it never times out
and overwrites a still-owned slot. Logs are in
`build144-b4/vail/g2-20261205-002/`.

The first asynchronous version exposed an old-frame selection bug: while the
newest slot was odd, the other slot could temporarily look like the best
candidate. The reader now rejects every candidate `<= last_frame`; a retry is
not a tear and never licenses displaying an older frame. The final matrix has
`old_seq=0`, `stable_bad=0` and `zero=0` in every mode.

| ACK mode | Published | Accepted ACKs | Rejected ACKs | Merged | Final state |
|---|---:|---:|---:|---:|---|
| normal | 720 | 720 | 0 | 0 | all 720 new frames read |
| reorder | 720 | 720 | 0 | 0 | old_seq=0 |
| duplicate | 720 | 720 | 720 | 0 | duplicate releases rejected |
| drop | 6 | 4 | 0 | 714 | safe stall, busy_mask=0x3 |
| stale | 6 | 4 | 2 | 714 | safe stall, busy_mask=0x3 |
| timeout | 261 | 261 | 0 | 459 | bounded merging, old_seq=0 |

G2 therefore passes its ownership/fault-injection gate. STOP is different from a
timeout: the consumer may stop while the newest never-read slot is still owned.
That final busy slot is reported, not falsely ACKed or forcibly reused.

### G3 native asynchronous presenter and visual validation

`winview.cpp` now has an independent VAIL receiver and two native Windows pixel
buffers. The receiver continuously copies the newest stable VAIL frame; the
render thread uploads only the newest complete local copy and uses a D3D11 flip
swapchain at sync interval 1. Source slots are released with exact ACKs after
their local copy is no longer needed. The receiver also retires stable older
source slots that were superseded before selection, with pool-wide ACK dedup.
Without that rule, an asynchronous producer could leave an old unselected slot
busy forever and silently degrade two slots to one.

The final 120-second synthetic-producer result was:

```
17280 presents in 120.007 s = 143.99 fps
frame interval p50 6.944 ms, p95 7.125 ms, p99 7.578 ms
VAIL triggers 17280, uploaded 17273 new frames (143.93 fps)
last seq 17280, gaps 7, merged 7, ACK failures 0
upload age p50 7.915 ms, p95 8.669 ms
present age p50 14.111 ms, p95 14.719 ms
producer published=17280, ack_ok=17280, ack_rejected=0, merged=0, busy_mask=0
```

A separate 30-second run uploaded 4316/4320 new frames (143.83/s). Thus the G3
throughput target is met by the synthetic transport/presenter. The tail-latency
target is **not** met: p95 present age 14.719 ms exceeds two 144 Hz VBLs
(13.888 ms) by 0.831 ms. At that point this remained an open optimization item
rather than a full G3 pass. The follow-up aligned-copy and ownership changes are
measured below.

Flip/MPO capture through GDI, PrintWindow and an initially empty Desktop
Duplication frame produced black images for both the generator and VAIL input.
A direct backbuffer readback instead found 2,073,600/2,073,600 nonzero pixels,
2,073,599 RGB-nonzero pixels and 2,072,878 bright pixels. Desktop Duplication
was then fixed to skip `AccumulatedFrames=0`, and `--capture-compat` selected a
`DXGI_SWAP_EFFECT_DISCARD` visual-control path that showed the full colour
image. That compatibility mode is only for screenshots; performance numbers
continue to come from the flip path. No Windows display mode was changed.

### Real viewer-link relay, B0 correlation and current-gpud result

`vail_relay.c` replaces the Windows test trigger in the real path. It copies
`bgr_link_client_frame()` directly into a free VAIL slot, publishes the seqlock
only after a complete copy, and otherwise leaves the slot unchanged. The VAIL
`frame_seq` is the viewer-link publish counter used for ownership. Previously
reserved header fields now also carry the guest display-ring PRESENT seq and
VBL, so link ownership, display production and Windows upload can be correlated
without pretending they are the same number. `--vail-no-trigger` makes the
native viewer receive/ACK only; the trigger mode remains for fault injection.

WSL source corrected an initial mount assumption. `WSLGd/main.cpp` mounts
`virtiofs("wslg", ..., "dax")` in the **system** distribution, while the user
distribution does not inherit the shared-memory OB environment. The relay
therefore runs as `wslg` in the system distribution and uses its existing
`/mnt/shared_memory`. WSL creates `/wslg` as a shared tmpfs before starting the
user distribution; a viewer-link Unix socket under `/mnt/wslg` is visible from
both, and `/mnt/wslg/distro` exposes the user distribution's executable. A
minimal fake-server test proved that two cross-distribution relay clients can
both attach. No additional persistent mount is required.

The fake relay also exposed the stale-slot ownership issue described above:
one run retained `busy=20,1459` until only one slot remained usable. Exact stale
slot retirement plus ACK dedup removed the stuck slot; a later 30-second fake
run completed 4056/4056 ACKs with no rejection. Fake free-running frame rates
are not acceptance data: in a five-second Windows run, Linux `CLOCK_MONOTONIC`
advanced only 4.728 s before the native STOP. Cross-VM clock-rate disagreement
is still real, so relay Linux spans are labelled non-QPC diagnostics and native
QPC remains the transport timebase.

Two real-run prerequisites were isolated from logs and source rather than more
viewer retries. Plain `pipe` is copy-only (`N copied, 0 sent`), so its viewer is
on the framebuffer fallback and gpud has no pool to send. `pipe+present2` sends
first and produced `N sent, 0 copied`. The old `remote-bgr10` daemon accepted
both clients but still reported `0 published` despite those PRESENTs. A fresh
gpud was therefore built from `gpu-main` into `build144-b4/gpud`; the next run
explicitly selected that binary.

Run `20261205-031300` met the required real-source conditions: the existing
live viewer printed `viewer link: frames from beringia-gpud (1920x1080)`, and
the kext reported nonzero sent/shown with zero framebuffer copies. Native VAIL
log `build144-b4/vail/real-relay-20261205-005/` recorded:

```
149 real viewer-link frames received; 148 uploaded
active receive 119.264 s = 1.24 fps; upload 119.263 s = 1.23 fps
last link seq 151, link gaps 0; display last seq 151, display gaps 0, VBL 151
relay published=149, ack_ok=149, ack_rejected=0, stop=1
native merged 1 (source 1), ACK failures 0
receive p50 4.838 ms, p95 5.486 ms
17213 presents in 120.002 s = 143.44 fps (mostly repeated source frames)
relay copy average 1.714 ms, maximum 3.030 ms (Linux-duration diagnostic)
```

This is the first complete real `guest PRESENT -> current gpud -> viewer-link ->
two-slot VAIL -> native upload/Present` result with display-seq correlation and
exact ownership. It is not a 144 Hz result: the guest supplied only about 1.24
new frames/s. The Windows receive copy alone consumed a 4.838 ms median, about
70% of the 6.944 ms frame budget. Guest production (B1/B2/B3), that receive copy,
and the G3 tail remain open. The run also reproduced the known gpud teardown
SIGBUS, which is still a separate unfixed lifecycle defect.

### Native copy optimization and active-production budget

The native VAIL reader originally copied all 8,294,400 bytes through a volatile
byte loop. Because each slot payload is 64-byte aligned, it now uses aligned
64-bit volatile loads and ordinary stores, followed by the same seqlock
validation. No read-modify-write instruction touches the read-only VAIL view.
A three-second fake comparison reduced receive p50 from 1.629 to 0.624 ms and
p95 from 2.843 to 1.478 ms. The real-gpud run
`real-relay-20261205-006/` reduced receive p50/p95 from the earlier real
4.838/5.486 ms to 2.106/3.317 ms, with 83/83 exact ACKs. This is a measured
copy improvement, not a claim of end-to-end 144 Hz.

Early stale-slot retirement was initially enabled in both modes. That was correct
for the asynchronous real relay but removed the synthetic producer's upload
backpressure: one 30-second trigger run merged 1650 source frames and uploaded
only 127.33/s. Stale-source retirement is now limited to `--vail-no-trigger`;
trigger mode retains upload/local-merge ACK pacing, while pool-wide dedup stays
in both modes. `vail_present_test.py` reproduces the isolated flip-presenter
measurement. The resulting 120-second run
`build144-b4/vail/present-20261205-003/` reported:

```
17280 triggers, 17263 uploaded new frames (143.86 fps), gaps 16, merged 17
receive p50 0.612 ms, p95 1.275 ms
upload age p50 3.686 ms, p95 4.412 ms
present age p50 10.043 ms, p95 10.604 ms
producer published=17280, ack_ok=17280, ack_rejected=0, busy_mask=0
17278 presents in 120.002 s = 143.98 fps
```

Thus G3 now passes both the >=143.5 new-upload/s target and the two-VBL p95
present-age target (10.604 < 13.888 ms). This remains a synthetic Windows/VAIL
acceptance result; the real guest production pipeline is addressed separately.


Run `20261205-033955` then supplied a 30-second, 144 Hz-input drag. Native
10-second windows peaked at only 9.49 new display seq/s (other active windows
were commonly 6.7–9.5/s), with link/display gaps zero. Across that run,
`display_process` averaged 1.549 ms and `viewer_publish` 1.542 ms, but
`register_readback` averaged **8.479 ms** and `register_total` 8.649 ms. Thus
the second GPU readback is the first measured production stage outside the
6.944 ms budget; VAIL did not discard the missing frames. Native per-window
QPC lines now report upload, link/display seq deltas and gaps so an active
window cannot be hidden inside a long idle average.

### Rejected guest-page ACK shortcut and the WSL CPU-sync rule

A following experiment (`20261205-035330`) tried to treat the display
registration after `syncToIOSurface` as sufficient acknowledgement for direct
mapping of the scanout guest pages. It required an exact ring/surface/geometry/
seed match and had a stable fallback. This did remove the second readback
(`register_readback n=0`, `register_total` mean 0.025 ms), and active upload
windows briefly reached 13.1/s. Those performance numbers are invalid because
correctness failed:

- 447 SHOWN versus 1078 UNKNOWN in the sampled run;
- 562 display-seq gaps in the native 180-second observation;
- the 110-second real screenshot still showed severe horizontal coloured noise.

Exact registration/seed matching therefore does **not** prove that the guest
physical pages are safe to publish. The ACK-gated code has been withdrawn and
the stable registered-readback gpud rebuilt; `BERINGIA_DISPLAY_GUEST` remains
off by default. No latency or throughput number from this failed mode is a
product result.

The WSL source shows the required ordering explicitly. In
`weston/libweston/backend-rdp/rdprail.c:2737-2748`,
`weston_surface_copy_content()` first writes the CPU shared-memory target;
only afterwards does `rdprail.c:2763-2795` send `PresentBuffer` and set
`isUpdatePending`. In the GL implementation,
`renderer-gl/gl-renderer.c:2817-2834` issues the draw and then calls
`glReadPixels` into the CPU target before returning. Finally,
`gfxredir_client_present_buffer_ack` at `rdprail.c:1305-1329` clears the pending
state only after the client's ACK. The relevant rule is therefore:

```
GPU work -> synchronous CPU readback into the owned destination
         -> publish -> consumer ACK -> reuse that destination
```

It is not "a registration arrived, therefore an alias of guest RAM is ready".
Future single-readback work must preserve that CPU-visible completion and
buffer-ownership rule. Removing the second copy cannot be used as a reason to
bypass it; any proposed direct destination must be an owned, synchronized CPU
buffer like WSLg's, not an unproven physical-page alias.
