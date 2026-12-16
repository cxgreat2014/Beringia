<!-- SPDX-License-Identifier: GPL-2.0-only -->
# T5/T6: pending PRESENT and deadline fault on real WindowServer (2026-12-05)

Status: real-run evidence for B7's daemon-side pending PRESENT. T5 hides each
new display image for 5 ms, inside the 14 ms deadline, and expects the held
PRESENT to resolve SHOWN. T6 hides it for 30 ms, past the deadline, and expects
DROPPED without ever publishing an older image. Both runs use the T3 upload
bundle and the same guest configuration as T1-T3.

## Conditions

| item | T5 | T6 |
|---|---|---|
| runq job | `20261205-071112-t5-144-pending5-28171` | `20261205-072115-t6-144-pending30-42308` |
| experiment | `20261205-071117` | `20261205-072116` |
| boot variant | `pipe+present2` | `pipe+present2` |
| bundle | `remote-client-upload` (T3) | same |
| gpud | `build144-b4/gpud-pending/beringia-gpud` | same |
| pending env | `BERINGIA_DISPLAY_PENDING=1 HOLD_MS=5 PENDING_MS=14` | `HOLD_MS=30 PENDING_MS=14` |
| workload | Chrome on `beringia.html` | same |

The pending implementation holds one PRESENT at the head of the display ring,
stops reading later messages so answers remain in PRESENT order, and resolves
at the registration commit or the 14 ms deadline. A held frame is published
only when its registered image is visible and its seed matches exactly
(`BERINGIA_DISPLAY_PENDING_SEED_DELTA` defaults to 0); otherwise it answers
DROPPED. The 5 ms/30 ms hold hides a freshly installed image from lookup without
delaying the upload/registration ACK, reproducing the async PRESENT-before-image
order on the current synchronous guest.

## T5: hold inside the deadline

Final display-ring counters (ring 1):

```text
3346 sent, 3346 answers, 3323 shown, 0 unknown, 0 dropped, 0 bad,
0 seq_gaps, 0 seq_gap_events, 0 seq_repeats, 0 seq_out_of_order,
seed_eq 107, seed_lt 0 (max 0), seed_none 0,
pending_held 3239, pending_shown 3216, pending_dropped 23
```

3239 PRESENTs were held, 3216 resolved SHOWN before the deadline, and 23 were
DROPPED. The 23 drops are not deadline expiries: the hold window let a newer
registered image arrive for the same surface, and `display_pending_resolve`
answers DROPPED for a held frame whose image is newer (it never publishes the
older one). `unknown` and the ring-full `dropped` counters stayed 0, and every
sequence was answered in order.

The viewer ran at 10.1 fps for 362.6 s:

```text
beringia-viewer: 3665 frames in 362.6 s: 10.1 fps;
per look 0.33 ms (0.1% of the tiles changed), per frame 0.03 ms of copying
```

## T6: hold past the deadline

Final display-ring counters (ring 1):

```text
3472 sent, 3472 answers, 30 shown, 0 unknown, 0 dropped, 0 bad,
0 seq_gaps, 0 seq_gap_events, 0 seq_repeats, 0 seq_out_of_order,
seed_eq 18, seed_lt 0 (max 0), seed_none 0,
pending_held 3454, pending_shown 12, pending_dropped 3442
```

3454 PRESENTs were held; 3442 expired at the deadline and were answered
DROPPED; 12 were SHOWN (startup frames and the few whose exact image was
visible). 18 more were shown through the normal exact-visible lookup, for 30
SHOWN in total. `unknown=0`, `dropped=0`, and all sequence counters are 0. No
older image was published; the display ring answered every PRESENT.

The viewer reported **1.1 fps** over 362.5 s (413 frames): with every new image
hidden past the deadline, the held PRESENTs are dropped and the viewer stays on
the previous complete frame. That is the intended fault behavior: a stalled
display, not a stale or torn one.

## Visual evidence limitation

T4's 07:05:37 capture (`t4-viewer.png`) is a valid live viewer frame: 1920x1080
desktop, menu bar, Chrome notifications and the FPS overlay, no noise. The
T5/T6 PrintWindow loop matched any window whose title contained "Beringia",
which included this report's browser tab; its later images capture the report,
not the viewer. T5/T6 therefore have no valid screenshot, and this document does
not claim one. Their correctness evidence is the display-ring counters and the
viewer frame count above. The capture script now matches the viewer title
prefix `Beringia 1920x1080`.

## Verdict

The daemon-side B7 pending path passes both fault modes:

- a held PRESENT is answered only after its exact image is visible, or DROPPED
  at the deadline; it is never answered by publishing an older image;
- T5 resolved 3216/3239 held frames SHOWN with 0 unknown and 0 out-of-order;
- T6 expired 3442/3454 held frames DROPPED with 0 unknown and the viewer frozen
  on its previous complete frame;
- the answer stream stayed in PRESENT order in both runs.

The guest transaction gate (the kext must not reuse the IOSurface until the
answer or deadline) is the next B7 implementation; these runs validate the
daemon half it will depend on.
