<!-- SPDX-License-Identifier: GPL-2.0-only -->
# T2: fused display readback on real WindowServer (2026-12-05)

Status: T2 correctness and budget evidence. T2 keeps T1's exact guest
configuration and changes only the macOS plugin and gpud to the fused display
readback. It does not claim the 144 new-frame-rate gate.

## Conditions

| item | value |
|---|---|
| runq job | `20261205-063413-t2-144-fused-3619070` |
| experiment | `20261205-063418` (started 2026-12-05T06:34:49+09:00) |
| branch / commit | `work-144hz` / `fde2d2a` |
| boot variant | `pipe+present2`, identical to T1 |
| guest framebuffer | `BERINGIA_FB=1920x1080` |
| hosted CPUs | 4 (Linux CPUs 1-4) |
| macOS bundle | `/home/solar/beringia-work/build144-b4/remote-client-fused-perf` (built with `BERINGIA_DISPLAY_FUSED_DEFAULT=1 BERINGIA_XCM_PERF_DEFAULT=1`; imports `_xm2v_texture_display_readback`) |
| gpud | `/home/solar/beringia-work/build144-b4/gpud-fused3/beringia-gpud` |
| viewer | `beringia-viewer` through WSLg, view-only |
| workload | Chrome on the local `beringia.html` page; no scripted drag in the scheduled actions |

The guest came up on the same timebase as T1:

```text
BeringiaFramebuffer: 1920x1080, 7680 bytes per row ... 77 lines of vertical blanking,
346544640 Hz pixel clock; VBL on, grid from 0 +0, period 6944444
BeringiaFramebuffer: vertical blank at 144 Hz for BeringiaAppleParavirtFramebuffer
BeringiaFramebuffer: vertical blank at 144 Hz for BeringiaDisplayPipe
```

VBL 1 to 1024 delivered 1023 ticks in 7.148 s = 143.12 Hz, with late 3 and
skipped 7. WindowServer again selected `Mode has dimensions 1920x1080`
(`IOFBSetDisplayModeAndDepth`). The demand-driven VBL behavior after boot is the
same as T1.

## Fused operation

The daemon's fused counters are consistent and show no failures:

```text
FUSED ack_ok=6881 ack_fail=0
BUDGET fused_total   n=7564 mean=9.602 ms p50<=10.000 ms p95<=50.000 ms p99<=50.000 ms max=161.718 ms
BUDGET fused_readback n=7564 mean=8.985 ms p50<=6.944 ms p95<=50.000 ms p99<=50.000 ms max=160.975 ms
```

`fused_readback` is the single GPU `get_bytes` inside the fused request;
`fused_total - fused_readback` is the memfd create/ftruncate/mmap, synchronous
registration, supervisor map and ACK: about **0.62 ms** mean. The registration
ACK count equals the fused call count, with zero failures or timeouts.

The plugin's guest-side histogram confirms that the fused call, not the legacy
fallback, served WindowServer:

```text
WindowServer XCM PERF display_fused n=7596 mean=13.922 ms p50<=16.670 ms p95<=33.333 ms p99<=100.000 ms
WindowServer XCM PERF get_bytes     (absent)
```

No `XnuCpuMetal: fused display readback failed` or `fused display registration
... failed` line appears. The fused counter (7564) and the plugin counter (7596)
differ only by the boot/teardown edges.

T2 still uses the legacy registration path from `syncFromIOSurfaceIfNeeded`:

```text
BUDGET register_readback n=5214 mean=5.692 ms p50<=6.944 ms p95<=20.000 ms p99<=50.000 ms max=660.275 ms
```

That path is the next copy to remove; it is not a fused regression.

## Correctness

Every display transaction retired and every PRESENT resolved:

```text
display: presents=3375 submit=3375 validate=3375 perform=0
present-path: daemon
display ring open: 3375 sent, 0 not sent (full), 3375 answers: 3375 shown,
0 unknown surfaces, 0 dropped
```

`frame-budget.py` reports ring 1 with 260 anchors over 332.4 s: **10.152 display
seq/s**, 3375 shown, 0 unknown, 0 dropped, 0 bad, 0 seq gaps, 0 repeats,
0 out-of-order. Every 10 s pipe window says `0 copied`, `0 not sent (full)`,
`shown == sent`, `unknown == 0`, `dropped == 0`.

The live viewer stayed clean and visible. `PrintWindow` captures at 240 s and
360 s show the 1920x1080 desktop, menu bar, Dock, wallpaper, Chrome window,
notifications and the viewer's `FPS` overlay, with no horizontal noise, no old
frame and no zero page. The scheduled `fbshot` images again show the boot logo
because `beringia_present=2` does not copy into `/dev/beringia-fb` when the
display-ring send succeeds; they are not desktop evidence.

The experiment ended with `experiment.sh exit 0`, `kernel: clean`, and
`crash reports: 0`; the runq marker is `rc=0`, `cleanup=none`. The gpud process
received SIGBUS when the module was unloaded at teardown, the same known
teardown issue as T1, after the run had stopped.

## Throughput comparison (same static workload)

| metric | T1 legacy | T2 fused | change |
|---|---:|---:|---:|
| display PRESENTs, whole run | 3019 | 3375 | +11.8% |
| display seq rate | 8.975/s | 10.152/s | +13.1% |
| viewer final rate | 9.4 fps (3360/358.1 s) | 10.4 fps (3711/357.3 s) | +10.6% |
| display process p50 / p95 | 1.335 / 2.107 ms | 1.154 / 2.045 ms | slightly lower |
| viewer_publish mean | 1.386 ms | 1.241 ms | slightly lower |

Matched by guest uptime, T2 has 3160 PRESENTs by 360.1 s; T1 had 2801 by
360.7 s (+12.8%). The static page and app start times differ between the two
boots, so this is a consistent positive signal, not a dedicated performance
A/B. It is also not a 144 FPS result.

## Budget interpretation and the P4 decision

Per presented frame, the number of GPU readbacks fell:

| path | T1 legacy | T2 fused |
|---|---:|---:|
| guest sync readback | `get_bytes` 7217 | `display_fused` 7596 (includes registration) |
| registration readback | 11750 | 5214 (residual `syncFrom`) |
| readbacks per display PRESENT | 6.28 | 3.79 |

The fused call removes one of the two readbacks from the WindowServer sync
path, but it also moves the registration readback onto the guest's synchronous
path. Whole-run `display_fused` is 13.922 ms mean; steady-state (the last
minute, 21:39:00-21:40:10) is n=2447, mean 10.366 ms, p50 <=10.000 ms,
p95 <=33.333 ms, p99 <=50.000 ms. Boot dominates the whole-run p95.

The measured allocation/mapping/ACK overhead is only about 0.62 ms, so a
persistent memfd slot (R1) cannot bring a ~10 ms fused call under the 6.944 ms
frame budget. `viewer_publish` is 1.24 ms mean, p95 2 ms; a direct viewer-pool
write (R2) would save CPU copy but is not the guest critical path. The
synchronous fused readback is the gate, and the residual `syncFrom` readbacks
are a second, smaller copy. P4 should therefore:

1. remove the remaining `syncFromIOSurfaceIfNeeded` readback (a fused
   upload/register path), and
2. design and fault-inject the B7 display-ready/pending-PRESENT ACK before any
   bounded asynchronous pipeline.

R1 and R2 are not justified by this data.

## Verdict

T2 passes the fused correctness gate:

- one fused request produces one GPU readback and one registration ACK;
- 6881/6881 ACKs succeeded, with zero fallbacks or failures;
- 3375/3375 PRESENTs were SHOWN with no UNKNOWN, dropped, full-ring, seq gap,
  repeat or out-of-order event;
- the live viewer stayed visible, clean and at 10.4 fps;
- display seq rose from 8.975/s to 10.152/s under the same static workload,
  and readbacks per PRESENT fell from 6.28 to 3.79.

The frame budget is not met: steady-state fused calls are ~10 ms p50 with
p95 <=33 ms, above the 6.944 ms period. That is P4's problem, and this run
selects the async/B7 path rather than more persistent-slot or viewer-pool work.
