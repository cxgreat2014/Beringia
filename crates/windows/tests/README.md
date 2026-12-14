# beringia-windows' tests

**On Linux** (`cargo test -p beringia-windows`): what does not depend on Windows — the VAIL v2 section's reading
(`src/vail.rs`), the input's mapping (`src/input.rs`: the letterbox at 150 %, keys by position, the held keys released
on a focus loss, the Windows key taken only while focused), the frame-rate line (`src/fps.rs`), the sound stream
(`src/sound`).

**On Windows** (`cargo xtask test-windows`): the same unit tests and these, built for `x86_64-pc-windows-gnu`, copied
with `beringia-windows.exe` and `poke.exe` to `$BERINGIA_WIN_DIR/test-windows` and run there through WSL's interop,
one test at a time. They open windows on the logged-in user's desktop for a few seconds each.

- `section.rs`: a pagefile section the test writes as beringia-relay does, opened by `src/section.rs`; the header and
  slot checks.
- `surfaces.rs`: `beringia-windows.exe --section NAME --control-tcp 127.0.0.1:PORT` against that section and a TCP
  stand-in for the relay's control port: the window surfaces' windows, ACKs, rebuilds, the cap, Alt+F11 and input.
- `desktop.rs`: the desktop window: minimized and restored, closed, poke, the frame dump.

The test process declares itself Per-Monitor V2 DPI aware, as the program does: otherwise Windows scales the sizes it
reads and the mouse coordinates it posts by the display's factor.

## The throughput check without booting macOS (step 3, task 3.6)

Three programs, instance 5 so that nothing real is in the way:

```sh
target/release/examples/link2-feed --instance 5 --fps 60 --seconds 60 &          # the user distribution: a fake gpud
wsl.exe --system -u wslg -- /mnt/wslg/distro$BERINGIA_BUILD/windows/beringia-relay --instance 5 --vm "$(wslinfo --vm-id -n)" &
"$BERINGIA_WIN_DIR"/beringia-windows.exe --instance 5 --vm "$(wslinfo --vm-id -n)" --no-sound --view-only --fps --seconds 66
```

`link2-feed` (crates/gpud/examples) publishes surface 0 at the rate given, 1920x1080, every frame different, with the
daemon's own `Link2Server`. The window logs its new frames each second (`--fps`); the relay's last `VAIL2_RELAY_STATS`
line has each frame's copy into the section (`copy_p50_us`, `copy_p95_us`, `copy_max_us`), its `DONE` line the ACKs it
ignored; the
feed's `DONE` line what it offered, published and dropped. The bar: at 60 fps the window shows at least 57 new
frames a second, the relay's copy p95 is under 8 ms, and no ACK is refused (the relay's `ignored`, the feed's
`ignored_acks`). 144 fps is recorded, not a bar.
