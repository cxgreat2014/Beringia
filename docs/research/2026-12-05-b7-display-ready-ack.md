<!-- SPDX-License-Identifier: GPL-2.0-only -->
# B7: display-ready ACK and pending PRESENT (design)

Status: design contract for the asynchronous display pipeline. T4 measured the
seed relation on the real synchronous path: of 3381 shown PRESENTs, 3379 had an
exactly equal registered seed, 2 had an image seed one behind, and none had an
unknown seed. Exact frame identity with a one-seed allowance is therefore
viable. The daemon-side pending path and its fault injection are implemented;
the guest transaction gate is the next implementation. T3 still runs the
synchronous fused/upload calls and does not publish before their CPU bytes are
complete.

## Why

T3's `fused_total` is 8.343 ms mean (p95 <=20 ms) and `upload_total` is
1.707 ms mean. Both run synchronously in the WindowServer transaction, so the
6.944 ms frame period is already exceeded before the frame reaches the display
ring. The only way to reach 144 new frames/s is to overlap the next frame's
readback/upload with the current frame's display work.

Overlapping is only safe with two guarantees:

1. A PRESENT is never published before the exact CPU-visible pixels of its
   frame are complete in an owned buffer.
2. The guest never reuses the scanout IOSurface (or its staging pixels) before
   the display has consumed that frame.

The WSL/WSLg source states the same rule
(`docs/research/2026-12-04-high-refresh.md`, "Rejected guest-page ACK
shortcut"):

```text
GPU work -> synchronous CPU readback into the owned destination
         -> publish -> consumer ACK -> reuse that destination
```

The withdrawn guest-page experiment (`20261205-035330`) failed because it
treated a seed/registration match as proof that the CPU readback was complete.
B7 must not repeat that mistake: the acknowledgement is about **CPU-visible
completion**, not about aliasing guest pages.

## Current mechanisms and their gaps

| mechanism | code | what it guarantees | gap |
|---|---|---|---|
| fused display readback (mode 0/1) | `XnuCpuMetalPlugin.mm` `syncToIOSurface`; `gpud_display_acquire` | `get_bytes` completed and the image is installed before the RPC returns | host-internal ACK only; the WindowServer transaction blocks for the whole call |
| fused upload+register (mode 2) | `syncFromIOSurfaceIfNeeded`; `gpud_display_upload` | the caller's locked CPU rows are uploaded and installed before the RPC returns | same synchronous block |
| display registration ACK | `bgr_gpud_image_register_sync` | the supervisor mapped the memfd before the serving process replies | not visible to the kext; no frame identity |
| display ring answers | `display_answer`, kext `displayDrain` | `SHOWN`/`UNKNOWN`/`DROPPED` per PRESENT, in order | the kext only counts them; `isTransactionComplete` (BeringiaAccelerator.cpp:334) completes at the next VBL or frame time, not on the answer |
| lookup guard | `display_lookup_image` (gpud.c:1069) | rejects an image **newer** than the PRESENT seed | accepts an image **older** than the PRESENT seed, which is exactly the async stale-frame case |
| `isTransactionComplete` | BeringiaAccelerator.cpp:334 | a transaction retires after a VBL or one frame time | no dependency on the frame's display answer |

The display protocol requires answers in PRESENT order (`display.h`). B7 keeps
that property; it does not introduce out-of-order answer matching.

## Frame identity

A PRESENT already carries `(ring, surface_id, seed, width, height,
pixel_format, bytes_per_row)`. The registered image carries the same identity
plus the memfd pixels.

Two candidate identity rules:

- **exact seed**: publish only when the registered image's seed equals the
  PRESENT seed;
- **bounded seed delta**: allow the PRESENT seed to be the registered seed
  plus a small lock-bump delta.

T4 (`20261205-070339`, same build as T3 plus the seed counters) measured the
real synchronous path. The display ring's final counters were:

```text
ring 1 (display): 3381 sent, 3381 answers, 3381 shown, 0 unknown, 0 dropped,
0 bad, 0 seq_gaps, 0 repeats, 0 out-of-order,
seed_eq 3379, seed_lt 2 (max 1), seed_none 0
```

So 3379/3381 accepted frames had an exactly equal registered seed, 2 had an
image seed one behind, and none had an unknown seed. B7 defaults to **exact
seed equality** and treats the two delta-1 cases as not-yet-matching: they wait
for the exact image or the deadline, then answer `DROPPED`. That is a 0.06%
drop risk in exchange for never publishing an image that is not proven to be
the frame. A `BERINGIA_DISPLAY_PENDING_SEED_DELTA` override (0..2, default 0)
lets T5 measure the alternative without changing the default.

The decision is recorded; the pending implementation uses the same relation
for the hold and the resolution, so a frame can never be shown from a seed
outside the allowed delta.

## Pending PRESENT

When a PRESENT reaches the head of a display ring and its exact image is not
yet installed, the daemon must not publish an older image and must not answer
out of order. It holds that PRESENT:

- The payload is copied into a bounded per-ring pending slot; at most one
  pending PRESENT exists per ring (head-of-line). Later PRESENTs stay in the
  ring buffer unread.
- The daemon answers nothing yet. The ring's answers remain in order.
- Resolution happens when:
  - the matching image is installed (registration commit) -> publish the
    image, answer `SHOWN`;
  - the installed image is newer than the held frame -> answer `DROPPED`, do
    not publish;
  - the deadline expires -> answer `DROPPED`, do not publish. The previous
    complete image stays on screen.
- Default deadline: 2 frame periods = 13.888 ms (the G3 latency bound); an
  environment override keeps it in 1..50 ms.
- The pending slot is not a queue: no unbounded accumulation, no repeated
  frames, no presenting a frame twice.

`display_drain` stops after a pending PRESENT (`display_present_one` returns
"held"), so the parser never consumes a later message. On resolution the
supervisor drains again. This preserves the single-order answer contract and
bounds memory by the existing 64 KiB ring.

## In-flight registration hint

A registration arrives only after its CPU readback/upload completes. Without a
hint, the daemon cannot distinguish "the image is coming" from "this surface is
CPU-drawn and will never register". B7 adds a small host-internal record on the
existing image channel (the same socketpair that carries
`display_image_reg`):

```c
struct display_image_pending {
    uint32_t ring;
    uint32_t surface_id;
    uint64_t seed;
    uint64_t sequence;      /* nonzero, matched by the commit */
};
```

The serving process sends it before starting the GPU readback/upload and the
commit follows with the existing `display_image_reg`. The supervisor records
`(ring, surface_id, seed)` with a timestamp and a bounded timeout. A PRESENT
whose surface has an in-flight registration becomes pending; one without it
keeps today's immediate `UNKNOWN`/framebuffer path. The hint is host-local:
the guest protocol does not change.

For fault injection before the plugin becomes asynchronous, the daemon can
instead hide a freshly installed image from lookup for a configured interval
(`BERINGIA_DISPLAY_PENDING_HOLD_MS`). This reproduces the async ordering on the
current synchronous guest: the fused/upload RPC returns, PRESENT arrives while
the image is hidden, and the pending path must resolve it without ever showing
an older image.

## Guest transaction completion

Today `submitTransaction` returns 0 and `isTransactionComplete` retires the
transaction at the next VBL. B7 extends this:

- `beringiaGPUDisplayPresent` returns the PRESENT sequence it sent (the
  display ring header's `seq`).
- `displayDrain` exposes the last answered sequence and its status.
- `isTransactionComplete` for the live transaction returns true only when the
  answer for its sequence has been drained, or the same 13.888 ms deadline
  expired. On deadline it counts a stall and retires the transaction; a late
  answer is ignored as stale.
- This is what prevents WindowServer from reusing the IOSurface before the
  display consumed the frame. It is a required part of the asynchronous cut,
  not an optional optimization.

## Fault injection matrix

| mode | injection | required result |
|---|---|---|
| normal | image visible before PRESENT | `SHOWN`, no pending |
| hold N ms, N < deadline | hide the installed image for N ms | PRESENT held, then `SHOWN`; 0 UNKNOWN; no older frame published |
| hold > deadline | hide past the pending deadline | `DROPPED` at the deadline; previous frame remains; 0 stale publishes |
| never visible | hide forever / drop the commit hint | `DROPPED`; pending slot cleared; no leak |
| newer image arrives | commit a newer seed while held | held frame `DROPPED`; newer frame follows |
| stale commit | commit an older seed while held | held frame not published; `DROPPED` or continue waiting |
| duplicate answer | write the same answer twice | second answer ignored; sequence accounting unchanged |
| out-of-order answer | answer a later sequence first | protocol error; must not be produced; daemon keeps in-order writes |
| serving process EOF/kill | close the image channel while pending | pending dropped at deadline or immediately; ring dead as today |
| hint timeout | reserve without commit | pending expires at the deadline; no stale image |

Every mode must report `unknown`, `dropped`, `pending` counters and leave the
viewer free of old, torn, zero or repeated frames.

## Acceptance and non-goals

B7 is complete when:

1. the pending path is implemented with the bounded slot and deadline;
2. the fault matrix passes in loopback, and at least the hold-before/after
   deadline modes pass in a real visible run;
3. the guest transaction gate is implemented and a real run shows no scanout
   reuse before the answer;
4. `kernel: clean`, 0 crash reports, 0 zero/old/torn frames in screenshots.

Non-goals: guest physical-page aliasing (withdrawn), unbounded queues, more
than one pending frame per ring, out-of-order answers, or changing the display
mode/refresh.
