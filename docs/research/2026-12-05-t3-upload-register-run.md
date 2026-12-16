<!-- SPDX-License-Identifier: GPL-2.0-only -->
# T3: upload+register on real WindowServer (2026-12-05)

Status: T3 correctness and budget evidence for the mode 2 upload+register path.
T3 keeps T1/T2's exact guest configuration and changes only the macOS bundle and
gpud to the build with `xm2v_texture_display_upload_register`. It does not claim
the 144 new-frame-rate gate.

## Conditions

| item | value |
|---|---|
| runq job | `20261205-065244-t3-144-upload-3647225` (attempt 2 after a WSL VM restart cut attempt 1 off during image preparation) |
| experiment | `20261205-065334` (started 2026-12-05T06:53:41+09:00) |
| branch / commit | `work-144hz` / `f56e2eb` |
| boot variant | `pipe+present2`, identical to T1/T2 |
| guest framebuffer | `BERINGIA_FB=1920x1080` |
| hosted CPUs | 4 (Linux CPUs 1-4) |
| macOS bundle | `/home/solar/beringia-work/build144-b4/remote-client-upload` (built with `BERINGIA_DISPLAY_FUSED_DEFAULT=1 BERINGIA_XCM_PERF_DEFAULT=1`; imports `_xm2v_texture_display_readback` and `_xm2v_texture_display_upload_register`) |
| gpud | `/home/solar/beringia-work/build144-b4/gpud-upload/beringia-gpud` |
| viewer | `beringia-viewer` through WSLg, view-only |
| workload | Chrome on the local `beringia.html` page; no scripted drag |

The guest timebase matched T1/T2: 1920x1080, 7680 bytes per row, 77 lines of
vertical blanking, 346,544,640 Hz pixel clock, 6,944,444 ns grid, and 144 Hz
handlers for `BeringiaAppleParavirtFramebuffer` and `BeringiaDisplayPipe`. VBL 1
to 1024 took 7.171 s (1023 ticks, **142.7 Hz delivered**, late 8, skipped 10).
The run's later VBL samples are demand-driven, as documented for T1.

## Upload+register operation

`syncFromIOSurfaceIfNeeded` now sends the locked IOSurface's CPU rows in mode 2
of op 150. The serving process writes them into the remote texture, copies the
same rows into a host-owned memfd and installs it with the synchronous
registration ACK. Counters are consistent and had no failures:

```text
UPLOAD ack_ok=5894 ack_fail=0
BUDGET upload_total n=5894 mean=1.707 ms p50<=2.000 ms p95<=6.944 ms p99<=20.000 ms max=46.658 ms
BUDGET upload_copy  n=5894 mean=1.461 ms p50<=2.000 ms p95<=6.944 ms p99<=20.000 ms max=46.241 ms
```

`upload_copy` is the 8,294,400-byte row copy into the memfd (about 5.7 GB/s at
the mean); `upload_total - upload_copy` is memfd creation, registration, the
supervisor's map and the ACK, about 0.25 ms mean. The upload ACK count equals
the call count, with zero failures or timeouts.

The legacy registration readback is gone:

```text
BUDGET register_readback n=0
BUDGET register_total    n=0
```

T2 reported `register_readback n=5214 mean=5.692 ms` on the same workload. That
GPU readback no longer appears on the `syncFromIOSurfaceIfNeeded` path.

## Fused readback (unchanged direction)

The `syncToIOSurface` direction still uses the fused mode 0 readback, and its
counters also match exactly:

```text
FUSED ack_ok=8430 ack_fail=0
BUDGET fused_readback n=8430 mean=7.764 ms p50<=6.944 ms p95<=20.000 ms p99<=50.000 ms max=84.481 ms
BUDGET fused_total    n=8430 mean=8.343 ms p50<=10.000 ms p95<=20.000 ms p99<=50.000 ms max=84.874 ms
```

The fused call remains the guest's synchronous gate: its mean is above the
6.944 ms frame period even though its p50 is inside it. Upload removed the
second readback; it did not make the first one asynchronous.

## Correctness

Every display transaction retired and every PRESENT resolved:

```text
display: presents=3769 submit=3769 validate=3769 perform=0
present-path: daemon
display ring open: 3769 sent, 0 not sent (full), 3769 answers: 3769 shown,
0 unknown surfaces, 0 dropped
```

`frame-budget.py` reports ring 1 with 268 anchors over 345.929 s:
**10.881 display seq/s**, 3764 shown, 0 unknown, 0 dropped, 0 bad, 0 seq gaps,
0 repeats, 0 out-of-order. The per-10 s pipe windows all say `0 copied`,
`0 not sent (full)`, `shown == sent`, `unknown == 0`, `dropped == 0`.

The daemon logged **0** `display lookup miss` lines. It sampled 472 registered
images and none had an all-zero first pixel (`first B,G,R,A`), so the memfd
contents were not zero pages.

The viewer ran for the whole trial:

```text
beringia-viewer: 4112 frames in 369.5 s: 11.1 fps;
per look 0.28 ms (0.1% of the tiles changed), per frame 0.02 ms of copying
```

No live `PrintWindow` capture was taken during T3, so this run does not include
a screenshot of the viewer window. The framebuffer `fbshot` images are the boot
logo for the same `beringia_present=2` reason as T1/T2 and are not desktop
evidence. The next run must repeat the T1/T2 screenshot procedure.

The experiment ended with `experiment.sh exit 0`, `kernel: clean`, and
`crash reports: 0`.

## Throughput comparison

| metric | T1 legacy | T2 fused | T3 upload | T3 vs T2 |
|---|---:|---:|---:|---:|
| display PRESENTs, whole run | 3019 | 3375 | 3769 | +11.7% |
| display seq rate | 8.975/s | 10.152/s | 10.881/s | +7.2% |
| viewer final rate | 9.4 fps | 10.4 fps | 11.1 fps | +6.7% |
| GPU readbacks per display PRESENT | 6.28 | 3.79 | 2.24 | -41% |
| registration readbacks | 11,750 | 5,214 | 0 | -100% |

The static page and app start times differ between boots, so these are
consistent positive signals, not a dedicated A/B. They remain far below 144
new frames/s.

## Budget interpretation

The two remaining costs are now explicit:

1. `fused_total` (one GPU readback plus its registration) is 8.343 ms mean,
   p95 <=20 ms. It is synchronous in the WindowServer transaction and is the
   first stage outside the 6.944 ms frame period.
2. `upload_total` is 1.707 ms mean and has no GPU readback, but it is still
   synchronous in the same thread, so it adds to the transaction time.

P4's next step is therefore the B7 display-ready/pending-PRESENT work: an
asynchronous pipeline is only allowed once a PRESENT cannot be published
before its exact CPU-visible image is registered, and the guest cannot reuse
the IOSurface before the display acknowledges that frame.

## Verdict

T3 passes the upload correctness gate:

- the upload+register call replaced every legacy `syncFromIOSurfaceIfNeeded`
  registration readback (`register_readback n=0`);
- 5894/5894 upload ACKs succeeded with zero failures;
- 3769/3769 PRESENTs were SHOWN with no UNKNOWN, dropped, full-ring, seq gap,
  repeat, out-of-order or lookup miss;
- the viewer stayed live for 369.5 s at 11.1 fps and no sampled image was zero;
- display seq rose from 10.152/s to 10.881/s and GPU readbacks per PRESENT fell
  from 3.79 to 2.24 under the same static workload.

The frame budget is not met: the synchronous fused readback is 8.343 ms mean.
T3 selects B7 (display-ready/pending PRESENT) and then a bounded asynchronous
pipeline; it does not justify further copy removal on the upload path.
