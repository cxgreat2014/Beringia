# beringia-windows

`beringia-windows.exe`: macOS's desktop in a Windows window, the windows the capture agent streams (Route C) in windows
of their own, the keyboard and pointer back to macOS, and the sound macOS plays. Built for `x86_64-pc-windows-gnu` by
`cargo xtask windows` (into `$BERINGIA_BUILD/windows`, with `poke.exe` and `beringia-relay`); `beringia display (crates/cli/src/desktop/display.rs)`
copies it to `$BERINGIA_WIN_DIR` and starts it, as `beringia desktop` and the display acceptance test do.

```text
beringia-windows.exe --instance N --vm GUID [--view-only] [--fps] [--seconds N] [--title TEXT] [--no-sound]
  tests: [--control-tcp HOST:PORT] [--section NAME] [--window-cap N]
```

`--vm` is `wslinfo --vm-id`. `--view-only`: nothing typed or clicked in its windows goes to macOS, and the desktop's
window opens behind the focused one (a test's run). `--fps`: the desktop's rate each second in the log. It ends when the
desktop's window is closed (0), after `--seconds`, or on an error (1); its last lines are
`beringia-windows: N frames in S s: R fps` (`beringia perf rates` reads it) and a summary.

## The frames

```text
gpud --viewer link v2--> beringia-relay --VAIL v2 section--> beringia-windows.exe
 ^   (surface 0: the desktop;           (WSLg's DAX section             |
 |    1..16: captured windows)           WSL\<VM>\wslg\beringia-vail2)  |
 +---------- ACK, INPUT ----------------<---- ACK, INPUT (AF_HYPERV) ---+
```

gpud publishes the display ring's frames as surface 0 of viewer link v2 (`native/include/beringia/link2.h`) and the
captured windows beside it; the relay (crates/relay) copies each into the VAIL v2 section
(`native/include/beringia/vail2.h`) that this program maps read-only. Each round of its loop (every millisecond: the
section has no doorbell) it reads every live surface's newest frame under its seqlock (`src/vail.rs`), draws it with
Direct3D 11 (`src/render.rs`: a flip-model swap chain per window, presented without waiting for the vertical blank;
DWM composes a window at its next refresh) and ACKs it on the control connection (`src/control.rs`: AF_HYPERV to the
relay's AF_VSOCK port 47839 + N). A frame not yet ACKed is never overwritten; one never ACKed is released by the relay
after 500 ms. If the relay restarts, the section is opened again.

- **The desktop** (`src/desktop.rs`): a window with a Mac's title bar in the place of Windows' caption (`src/chrome.rs`:
  the close, minimize and zoom buttons at the left, the title in the middle; it is moved by the bar, sized by its edges and
  snapped as any window), maximized when it opens; macOS's picture is
  scaled to fit with its aspect kept and centred on black (`src/input.rs`, `letterbox`). Until the first frame it says
  it is waiting for macOS. Its title carries the rate (`Beringia - 59.8 fps`; `Beringia N` for instance N). Minimized,
  it shows and ACKs nothing; restored, it shows the newest frame.
- **The captured windows** (`src/surfaces.rs`): one borderless, topmost window per surface, the surface's size; a new
  epoch or geometry rebuilds it, a surface that leaves the section takes its window. At most 16: past that a closed,
  minimized or hidden window is evicted, else the surface is refused and counted. Alt+drag moves one; Alt+F11 hides
  them all (they go on showing and ACKing) and shows them again; closing one hides it and stops its ACKs until the
  surface leaves the section (macOS keeps the window open).

## Keyboard and pointer

Keys go by their position (the scan code, as on a US keyboard), so macOS applies its own layout: the **Windows key is
Command**, taken by a low-level keyboard hook only while the desktop's window has the focus (so the Start menu does not
open; elsewhere it is Windows'), and **Alt is Option**. Alt+F4 closes the desktop's window. The pointer maps through
the letterbox onto the HID axes 0..32767 (points on the black bars go to the picture's edge), a captured window's
through its origin in macOS's screen; the wheel goes in 120 units a notch. When a window loses the focus, every key
and mouse button still down is released, so macOS never keeps one held. The records go up the relay to gpud, which
checks each and writes it to the instance's input device (`/dev/beringia-input`, `/dev/beringia-inputN`). Input is
global: macOS's focused window gets the keys.

The program declares Per-Monitor V2 DPI awareness: its client coordinates are pixels at any Windows scale.

## The sound

`src/sound` plays what `beringia-audiod` (`crates/audiod`) sends (AF_HYPERV to AF_VSOCK port 47851 + N) on the default
output device with WASAPI, through a jitter buffer (40 ms target, 150 ms at most). It reconnects after a break and
stops 10 s after audiod is gone. `--no-sound` turns it off.

## The frame dump

`BERINGIA_WINDOWS_DUMP=DIR` (a Windows path; `beringia display (crates/cli/src/desktop/display.rs)` passes a WSL one through `WSLENV`) and
`BERINGIA_WINDOWS_DUMP_MS` (default 1000): the desktop's picture every so often as `DIR/cap-<epoch_ms>.png` and its
line in `DIR/frames.tsv` (crates/shots writes it and reads it back; its `src/lib.rs` has the format).

## Which window list a frame of display 2 is cut with

`src/pairing.rs`: the list the agent read when the frame was composed, by the machine's time-stamp counter that both
carry (the agent's `clock`, `windows` and `tick` lines; `Snapshot::time`), a window that moved between two reads put
between its places; a frame ahead of the reads waits up to 100 ms. Without a time on either, the newest list. The
window's log says every 5 s how many frames were cut with their own list, waited, or were shown late.

`BERINGIA_PAIR_LOG=FILE[,ROW[,DELAY_MS]]`, or that as the first line of a file `beringia-windows.pair` beside the
program (it is started from WSL, where its environment is not at hand), writes every list (`l`), unchanged read (`t`),
frame with its time and the first dark pixel of row ROW (`f`), and the places each frame was cut with (`u`) to FILE: a
measuring aid, `docs/research/2026-12-18-drag-shake.md`.

## poke

`poke [--instance N] move X Y | click X Y | key NAME` (examples/poke.rs) posts the desktop's window synthetic input:
the pointer at macOS's pixel (X, Y), through the window's letterbox; it reaches a `--view-only` window too. The display
acceptance test's input check uses it. `poke bar close | minimize | zoom | drag DX DY | top DY | restore | where` is for
the window's own title bar: the window is asked what the part's point is (`WM_NCHITTEST`) and must name the part; a
button then gets its press and release, `drag` and `top` move the window or its top edge themselves (Windows' own
loops follow the real pointer).

## Tests

`cargo test -p beringia-windows` on Linux, `cargo xtask test-windows` on Windows: tests/README.md.
