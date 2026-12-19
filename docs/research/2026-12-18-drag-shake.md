<!-- SPDX-License-Identifier: GPL-2.0-only -->
# A carried window shakes and flashes while it is dragged: the list and the picture disagree

2026-12-18. The user's report from the borderless mode: a macOS window outside the desktop window shakes and
flashes while it is dragged. macOS 26.5.1 (25F80), distribution `BeringiaFirstRun`. Evidence: run `20261218-161409`,
the recording `r0/scratchpad/sdd/2026-12-18-video2/take-b2/` on the PC (every window of beringia-windows every
70 ms, with its place: `index.tsv`).

## What the recording shows

Calculator on display 2 is moved in steps by the agent's `move`. In 168 of the 172 pictures where its Windows window
had not moved since the picture before, the calculator fills the window (1 pixel of margin at the left and right).
In 30 of the 41 pictures where the window had just moved, it does not: the calculator stands up to 60 pixels off in
its window, cut at one edge, with display 2's wallpaper in the gap at the other.

## Why

The presenter cuts each window's piece out of display 2's picture where the agent's last `windows` list says the
window is, and puts the piece's Windows window at the matching place of the Windows screen
(`crates/windows/src/borderless.rs`, `pieces`). The picture is always at its right place on the screen; the list
only says where its edges are. The agent read the windows every 100 ms (`crates/displays-agent/src/mac.rs`,
`server::run`'s `every`), and display 2's picture comes 45 to 60 times a second. So for up to six frames the window
in the picture moves on while the piece's edges stay: the front edge is cut off, the wallpaper shows at the back
edge, and at the next list the Windows window jumps. That was the first reading of the shake and the flash; the
next section has what it explains and what it does not.

## What was changed, and what it did

`server::run` reads the windows at every turn of its loop (8 ms) from a read that found them changed until 500 ms
after the last such read, and every 100 ms otherwise (`Pace`, `crates/displays-agent/src/server.rs`). Checked with
the agent built from it in the guest (run `20261218-162549`, recording `take-b3`, the same scripted move): the
Windows window now moves in more and smaller steps (56 steps of 15 pixels at the median, from 41 of 25), but the
piece is still off its picture in as many pictures: 39 of 56 that followed a move, the largest 53 pixels. So the
100 ms list was one cause of the jumps and not the cause of the flash.

Which of the two is the newer when they disagree was read from the pictures (the calculator ahead of its window in
the direction of the move: the frame is newer): with the 100 ms list the frame in 14 pictures and the list in 8;
with the quick list the frame in 11 and the list in 22. The list and the picture come by two roads with no common
clock (the list as text through `beringia exec` and `wsl.exe`, the frame through beringia-gpud, the relay and the
shared section), and either can be a frame or more ahead.

## Tried and not kept

A presenter that keeps the last places the lists gave a moving window and cuts each frame where the frame has what
the piece showed last, and keeps a frame out of a piece when it has the window at none of them (runs
`20261218-163609` and `20261218-163943`, recordings `take-b5`, `take-b7`): 27 and 31 of about 55 pictures were still
off, the largest unchanged, and the presenter's own count had the window at none of the known places 160 to 410
times in 5 seconds, each a frame not drawn. Why the frame so often has the window at a place no list gave was not
found. It was not committed.

## 2026-12-19: the two causes, and what closed them

Measured with one clock on both roads (plan `docs/superpowers/plans/2026-12-18-drag-shake-one-clock.md`): the agent
stamps each `windows` list with the machine's time-stamp counter read just before it reads the windows
(`crates/displays-agent/src/agent.rs`, `current`), each frame of display 2 carries the same counter
(`bgr_link2_surface.time`, `vail2_surface.time`), and beringia-windows writes both, with the place of the
calculator's left edge in the frame, to a log (`BERINGIA_PAIR_LOG`, `crates/windows/README.md`). The logs and the
scripts that read them are on the PC in `r0/scratchpad/sdd/2026-12-18-drag-clock/` (`pair-*.log`, `use.py`,
`fit.py`); the runs are on `BeringiaFirstRun`.

**A stale picture before every real one (the flash).** WindowServer renders one frame of display 2 with two command
buffers on the same canvas (two canvases take turns): the first has one render pass and is committed while the
second, with the frame's other passes, is still being encoded. The Metal plugin took a frame of display 2 wherever
it copied the canvas into its IOSurface, so the first command buffer's copy went out as a frame of its own, with
the canvas's picture of two frames back: a moving window stood at 504, 492, 516, 504, ... in successive frames
(run `20261219-000847`; the marks in pairs on one surface, run `20261219-001654`; the two command buffers' times,
run `20261219-002754`). This is the place "no list gave" above. Now the first command buffer leaves the copy of
display 2's canvas to a later one that draws into the same texture and has not copied yet
(`native/macos/metal-plugin/XnuCpuMetalPlugin.mm`, `_flushIOSurfacesOnce:`, `xcmLaterWriterCopies`); a command
buffer that is never committed makes the copies left to it when it is released. After it the frames come in order,
one per composed frame (run `20261219-003221`: 52 frames, the only turns the script's own).

**The list and the frame are of different moments (the shake).** Each frame is now cut with the windows where they
were when it was composed, not where the newest list has them. The frame's time is the counter at the first render
pass into its canvas (the plugin, `composedAt`; it goes to beringia-gpud as the fourth argument of
`xm2v_texture_display2_frame`). A stamp taken where the copy ends was tried first and was too loose: from the
window's place to that stamp took 20 to 71 ms (5th to 95th percentile, run `20261219-004308`), because the copy
takes 10 to 20 ms and waits for the second command buffer. beringia-windows keeps the agent's reads of the last
second and gives each frame the list read nearest its time; a window that only moved between the two reads around
that time is put between its two places, because the agent reads every 13 ms at the median while a frame is
composed every 17 (`crates/windows/src/pairing.rs`). A frame composed after the newest read waits for the next one
(frames that follow each other wait at most 100 ms together, then they are shown with the newest list; none waits
once the agent has said nothing for 40 ms), and a frame that stays the newest for 100 ms gets the newest list: a
picture at rest. The agent says when a read found the windows as they were
(`tick`), reads at once when the presenter presses or moves a window instead of up to 100 ms later, and a run of
messages that take long no longer keeps it from reading (`crates/displays-agent/src/server.rs`: `stirs`,
`Pace::stir`, `Server::step`).

### The numbers after

The same scripted move (the agent's `move`, a step every 6 ms). "Off" is the distance between the calculator's edge
in the frame and the place the frame was cut with, in every frame shown while the window moved (`use.py`).

| Take | Run | Moving frames | Mean off | 90 % within | Largest | Over 4 px |
| --- | --- | --- | --- | --- | --- | --- |
| borderless, 500 px/s (3 px steps) | `20261219-015758` | 278 | 1.2 px | 3 px | 4 px | 0 |
| borderless, 1500 px/s (9 px steps) | `20261219-015758` | 164 | 3.9 px | 8 px | 18 px | 61 |
| borderless, two windows, 500 px/s each | `20261219-015758` | 312 | 2.2 px | 4 px | 8 px | 19 |
| windows mode, 500 px/s | `20261219-014032` | 248 | 1.3 px | 3 px | 12 px | 2 |

Before, the piece was off in 25 to 39 of about 50 pictures after a move, by up to 60 px, and every second frame was
the stale one. Moving frames are 16.9 ms apart at the median in all four takes; of 798 frames of the borderless run
13 waited for their list and none was shown late. The windows-mode take is from before the last change to the
pairing (the rules for a picture at rest); the borderless ones are from after it, and the take before it measured
the same (run `20261219-012829`: 0.9, 3.7 and 2.3 px). In one run between them the whole guest ran at half its
rate (frames 33 ms apart, the agent's reads 32; run `20261219-015334`, the PC's load not examined): 58 of 316
frames were then cut with the newest list and the mean was 1.5 px. What is left is about one step of the script: the place between
two reads cannot know a step. The best constant between a frame's time and its list's is 0 (`fit.py`: -1 to 0 ms),
which is what `PAIR_DELAY` is.

One frame of the windows-mode take was still a stale one (561, 555, 567). In the run before the last agent change
the agent read nothing for 704 ms at the start of a move while the script's messages queued (run
`20261219-012321`); `Server::step` now returns after 8 ms.

## A window across the desktop window's edge (2026-12-19)

The user's own try of the borderless mode (run `20261219-021450`): the drag outside the desktop window was smooth, but
a window dragged over the desktop window's left edge lost the part beyond it, and one dragged over the right edge had
that part at the Windows screen's left, both until the pointer itself left the desktop window. Display 2 is right of
display 1 in macOS (`crates/displays/src/layout.rs`, `arrange`), so what is beyond display 1's right edge is on
display 2's left columns, which stand for the Windows screen's left; nothing of macOS is beyond the other edges. The
window was carried to display 2 only when the pointer left the desktop window (`Pointer::event` in
`crates/windows/src/borderless.rs`).

Now the agent carries the window when its edge leaves display 1 during a drag (`carry_at_the_edge` in
`crates/displays-agent/src/agent.rs`), and puts it back on display 1 when it is let go wholly inside. The press that
goes on with the drag on display 2 is at the point of the window it was grabbed at: in the first try (run
`20261219-024637`) it was at the pointer's place, 30 points further along the title bar than the window had come, on
a button, and the carried window stood still.

Checked with a scripted pointer drag of Calculator (run `20261219-025541`, the desktop window at 32,32): dragged right
with the pointer still inside, it is one Windows window of its own at 1408,443, 287 x 510, the whole window; dragged
back and let go inside, it is on display 1 again at 485,301; dragged over the left edge, it is a Windows window at
the Windows screen's left edge (0,444). Not checked: the top and bottom edges, a drag by the user's own pointer.

## Open

Not measured: a drag by the user's own pointer (every take moves the window with the agent's `move`); a window
resized by its corner (the agent has no message for it, and a window whose size differs between two reads is not
placed between them); display 1's menus in the windows mode after this change (its road was not touched). The
measure reads the frame as beringia-windows receives it, not the screen.
