<!-- SPDX-License-Identifier: GPL-2.0-only -->
# A carried window shakes and flashes while it is dragged: the window list is 100 ms old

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
edge, and at the next list the Windows window jumps. That is the shake and the flash.

## The change

`server::run` reads the windows at every turn of its loop (8 ms) from a read that found them changed until 500 ms
after the last such read, and every 100 ms otherwise (`Pace`, `crates/displays-agent/src/server.rs`). The list is
then at most a frame old while a window moves.

What stays: the list and the picture come by two roads with no common clock, so a piece can still be a frame behind
or ahead of its picture (a few pixels at a drag's speed). Closing that needs the list and the frame stamped by one
clock in macOS and paired in the presenter.
