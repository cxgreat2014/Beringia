<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Zero-copy direct write (Z1): protocol and acceptance gate (2026-12-06)

Status: **protocol and gate only; no product code.** This is the experiment protocol for the
"host writes the frame into the guest IOSurface pages, PRESENT's answer is the reuse ACK"
path. It is gated on the measurements from E1–E3 of
`docs/superpowers/plans/2026-12-06-144hz-readback-zerocopy.md`; if those show the fixed
readback cost is small and the per-frame flush count cannot be coalesced, do not start it.

## 1. Trigger conditions

Start the prototype only if both hold:

- E1/E2: the daemon readback's fixed cost (staging allocation + submission) or the page-hash
  cost is at least ~2 ms of the 8–9 ms call, so moving the copy off the guest's synchronous
  path is worth it; and
- E3: the per-frame flush trace shows the same display surface flushed by more than one
  command buffer per presented frame (a coalescing or ACK window exists).

If both fail, the remaining lever is asynchronous overlap only (B7) and this protocol is
deferred.

## 2. Data flow

```
guest WindowServer renders frame N (remote texture)
  -> plugin skips syncToIOSurface for the display surface (no guest readback)
  -> kext PRESENT(N) carries surface_id + pagelist_pa/pagelist_pages (gpu/remote/display.h)
  -> daemon (off the m2v server's single thread) reads texture N back
     and writes the pixels into those guest pages
  -> daemon answers PRESENTED (this answer is the ACK: "the pages hold frame N")
  -> guest may reuse that IOSurface only after the answer is observed
  -> two IOSurfaces alternate: while N's write/ACK is in flight, N+1 renders into the other
  -> the display pipe scans out only surfaces whose write was ACKed
```

The B7 guest transaction gate is mandatory: the kext must not let WindowServer reuse an
IOSurface (or scan it out) until the answer for that PRESENT has arrived, and it must never
answer an old frame by displaying a stale surface. The daemon's `pending` machinery already
exists (T5/T6); this path reuses it.

## 3. Failure injection (must pass before any product claim)

- **Delayed write 50 ms:** the next frame waits or merges; no stale frame is displayed.
- **Delayed write 500 ms:** the surface is not reused; the frame is **dropped**. The pipeline
  must never show a stale or torn surface. Keeping the previous already-complete frame on
  screen is acceptable only while no surface was reused for it; a reused surface that shows
  older content is a failure.
- **Killed daemon mid-write:** the guest observes the ring close and falls back to the
  CPU copy (the `beringia_present=2` fallback), with no noise.

## 4. Acceptance gate

The normal run: `python3 -I tests/gpu/display_write_check.py --evidence DIR [--min-fps 11.1]`
must PASS — 0 unknown, 0 dropped, 0 seq gaps, `pending_shown > 0` (the ACK path was used),
viewer fps at least 1.5× the measured 7.4 fps baseline (≥ 11.1 fps), and no
`noise.txt`/`stale.txt` marker (the operator records a visual failure there).

An injection run is judged with `--injected`: it must show a dropped frame (`dropped > 0` or
`pending_dropped > 0`) and no marker; the viewer-rate and `pending_shown` rules do not apply,
because a stalled pipeline is the point of that run. The normal gate's `dropped == 0` rule
never applies to an injected run.

## 5. Explicitly out of scope

- Do **not** re-enable the old `BERINGIA_DISPLAY_GUEST` "daemon reads guest pages" path: its
  correctness failure is recorded (447 SHOWN / 1078 UNKNOWN, 562 display gaps, full-screen
  coloured noise; `docs/research/2026-12-04-high-refresh.md:906-924`). The direction here is
  the opposite: the host writes, the guest consumes, and an ACK gates reuse.
- No product implementation, no build flag, no standard artifact change until the gate above
  passes with the experiment build.
