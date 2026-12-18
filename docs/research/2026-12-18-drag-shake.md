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

## Open

The flash stays (`docs/current-issues.md`). What would close it is one clock: the list stamped with macOS's time when
it is read, each frame with the time it was presented, and the presenter pairing them. The frame's record has no
such time today (`crates/windows/src/vail.rs`, `Snapshot`).

Not measured: a drag by the user's own pointer (the recordings move the window with the agent's `move`, 25 steps a
second); the measure is from pictures taken every 70 ms with `PrintWindow`, which was not checked against a camera.
