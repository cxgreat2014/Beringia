<!-- SPDX-License-Identifier: GPL-2.0-only -->
# P1 present root cause: per-command-buffer display readbacks (2026-12-06)

Status: **root cause measured; P1 acceptance unchanged (PENDING).** One instrumented
`p1-gpu` run on a quiet host with a compile-time `XCM PERF` bundle. The guest display
pipeline is capped at 7–10 fps by serialized host-GPU waits plus a full-surface
IOSurface readback at every WindowServer command-buffer completion, 5–9 times per
presented frame; every other stage measured is an order of magnitude faster. This note
does not change the P1 gate row; `tests/gpu/p1_check.py` still reports PENDING on the
rate rule (A 6.80, B 9.05 against 55).

## 1. Run record

| field | value |
|---|---|
| run | `20261206-025613` (runq job `20261206-025613`) |
| conditions | `beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2`, 1280x800, 4 hosted CPUs |
| commit / gate | `9fc4ba7`, `p1-gpu`; standard artifacts `OK 4` at that commit |
| guest bundle | `/Library/GPUBundles/XnuCpuMetal.bundle`, sha256 `5751eae6…` (`BERINGIA_XCM_PERF_DEFAULT=1`, built by `build-remote-client.sh`) |
| TCC | `TCC preflight=1` in both phases; tccd `140306 → 779783`, `tccd_restarted=1` |
| window events | `redwindow.log`: resized / hidden / shown / closed |
| phases | A 09:58:42–09:59:50 guest wall; B 10:00:41–10:01:41 (probe capture windows) |

Two earlier attempts in this session are recorded but are not the measurement basis:
`20261206-023527` used the standard bundle with the runtime `XNU_CPU_METAL_PERF` env,
which demonstrably never reaches WindowServer (the run disk's `com.apple.WindowServer.plist`
carries the key; the decoded unified log, WindowServer pid 139, 3038 records, has zero
`XCM PERF` lines); `20261206-024820` used a mis-assembled perf variant (only
`build-bundle.sh`, missing `libxnu_m2v_local.dylib`), so the guest never registered a
display surface (ring 0: 6584 PRESENTs all UNKNOWN, viewer published nothing). Run
`20261206-025613` is the first run with a correctly assembled instrumented bundle and a
live display ring (2105/2105 shown).

## 2. Stage table (measured)

| stage | source | measured |
|---|---|---|
| app/CA window update | probe `seed_changes` | A 256/60 s = 4.3/s; B 291/60 s = 4.9/s |
| WindowServer CPU vs wait | `sample` (1 ms, 2125 main-thread samples) | **1623 (76.4%) in `__psynch_cvwait`**; mach_msg 235 (11%); not CPU-bound on this thread |
| 2v command completion wait | `XCM PERF wait_async` | A n=3944, mean 15.87 ms, p50≤16.67, p95≤50; B n=2862, mean 16.25 ms, p50≤10, p95≤33.3 |
| display readback | `XCM PERF get_bytes` | A n=3948, mean 9.07 ms, p50≤6.94, p95≤33.3; B n=2863, mean 10.31 ms, p50≤6.94, p95≤33.3 |
| IOSurface flush | `XCM PERF flush_iosurfaces` | A n=3943, mean 9.20 ms; B n=2862, mean 10.41 ms; p95≤33.3 |
| writer wait (nested) | `XCM PERF writer_wait` | A n=3082, mean 20.15 ms; B n=2339, mean 21.02 ms |
| display pipe present cadence | `present_trace` on the console windows | A median 9.6/s, max 17.0; B median 9.9/s, max 12.0 |
| gpud ring processing | `BUDGET display_process` / ring counters | 0.935 ms mean (p99≤2 ms); ring 1: 2105 sent = answers = shown, 0 unknown / 0 dropped / 0 gaps |
| viewer | viewer log | 7.4 fps (2375 frames / 322.9 s); per frame 0.06 ms of copying |

## 3. Per-frame arithmetic

- Phase A: 3944 wait/readback ops over 68 s = **58.0 ops/s**; 6.80 probes/s → **8.5
  command buffers/frame**; 8.5 × 15.87 ms ≈ **135 ms/frame**; the main thread's wait
  occupancy is 58.0 × 15.87 ms = **920 ms/s (92%)**.
- Phase B: 2862 ops/60 s = **47.7 ops/s**; 9.05 probes/s → **5.2 command buffers/frame**;
  5.2 × 16.25 ms ≈ **85 ms/frame**; wait occupancy **775 ms/s (78%)**.

The two phases split the ops differently but the product (ops/frame × wait) lands at
85–135 ms, matching the measured 6.8–9.1 fps and the independent 76.4% sample.

## 4. Ruled out

- gpud (`display_process` 0.935 ms; ring fully shown) and the viewer (0.06 ms/frame;
  7.4 fps equals the present rate) — both far below the frame period.
- Ring backpressure/drops: 0 unknown, 0 dropped, 0 seq gaps; `no_surface == idle` in B.
- capture-probe itself: its rate tracks the present rate; no separate cap.
- WindowServer main-thread CPU saturation: the thread is blocked 76.4%, not running.

Guest-wide CPU is 93.6% busy (69.0% system), load ~70, 52 tasks stuck, with
`kernel_task` ~0.72, `iconservicesagent` ~0.58 and WindowServer ~0.29 CPU. That
contention amplifies jitter (rare 2–4 s tails) but is not the serial limit of the
present path.

## 5. Source chain of the bottleneck

- `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:2396-2397` marks every touched
  IOSurface texture dirty; `:2566-2575` `waitUntilCompleted` calls `_flushIOSurfacesOnce`
  unconditionally; `:2439-2448` flushes **each** dirty texture via `syncToIOSurface`;
  `:690-729` takes the legacy path `xm2v_texture_get_bytes` (`:727`).
- `/home/solar/xnulinux/gpu/xnu-m2v-remote/client.c:514-533` sends the op and blocks in
  `xr_wait` (`:169-180`, `pthread_cond_wait`) until the daemon answers; for a 4 MB
  surface it uses `OP_GET_BYTES_CHANGED` with page hashes (client-side hash at `:536-542`).
- `/home/solar/xnulinux/gpu/xnu-m2v-remote/server.c:245-263` executes the op **inline on
  the ring's single server thread** (only `wait_until_completed` is offloaded, `:135-145,
  355`) and calls `xm2v_texture_get_bytes`, a full-surface GPU→CPU readback; the daemon
  then diffs pages and returns only changed ones.
- The daemon-side readback timer is the same call measured at 8.343–8.985 ms in the T2/T3
  runs (`docs/research/2026-12-05-t2-fused-display-run.md`, `t3-upload-register-run.md`);
  the metal2vulkan implementation (`texture.rs:7943-8010`) allocates a fresh staging
  buffer per call, submits a copy with ALL_COMMANDS barriers, waits for it, then unpacks
  4 MB on the CPU.

## 6. Verdict and next scope

The guest presents 7–10 fps because each displayed frame pays 5–9 synchronous
host-GPU completions, each followed by a full-surface readback of 8–10 ms inside the
WindowServer transaction; 144 Hz (6.944 ms/frame) is unreachable by count reduction
alone (one readback already exceeds the budget) and requires overlap (double-buffered
IOSurfaces with a display-answer gate) or removal of the guest-side readback
(host→guest direct write with a PRESENT ACK). The zero-copy analysis and the experiment
plan are in `docs/superpowers/plans/2026-12-06-144hz-readback-zerocopy.md`.

## 7. Corroboration decision (Task 5)

`corroboration skipped: WindowServer's main thread is 0.29 CPU (top) and 76.4% blocked
in waits (sample), not near the 4-vCPU cap; the plan's CPU-bound trigger is not met. The
guest-wide 93.6% busy is a contender/amplifier for jitter, not the serial cause, so an
8-vCPU run would not isolate this bottleneck.`
