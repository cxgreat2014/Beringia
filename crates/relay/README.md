# beringia-relay

The link between gpud and the Windows window: it reads viewer link v2 (`native/include/beringia/link2.h`, gpud's
`crates/gpud/src/display/link2.rs`) and writes the VAIL v2 section (`native/include/beringia/vail2.h`) that
`beringia-windows.exe` (crates/windows) maps, and passes the window's ACKs and input back up the link. It runs in
WSLg's **system distribution**: only that distribution has the DAX mount `/mnt/shared_memory` whose files Windows sees
as sections (`WSL\<VM>\wslg\<name>`); `/mnt/wslg`, where gpud's socket is, is shared with the user distribution, and
`/mnt/wslg/distro` reaches the user distribution's files. Built for `x86_64-unknown-linux-musl`, static, by
`cargo xtask windows`; `beringia display (crates/cli/src/desktop/display.rs)` starts it once gpud listens:

```text
wsl.exe --system -u wslg -- /mnt/wslg/distro$BERINGIA_BUILD/windows/beringia-relay --instance N --vm GUID
beringia-relay [--instance N] [--vm GUID] [--link PATH] [--section NAME] [--section-bytes N] [--mount DIR]
               [--port N | --control PATH] [--connect-timeout S] [--stall-ms MS]
```

The defaults come from the instance: the link `/mnt/wslg/beringia-vail2.sock` (`beringia-vail2-N.sock`), the section
`beringia-vail2` (`beringia-vail2-N`) in `/mnt/shared_memory`, the control port 47839 + N (AF_VSOCK; `--control PATH` is
a unix socket for the tests). It prints `VAIL2_RELAY_READY file=... path=...` (path= the Windows object), a
`VAIL2_RELAY_STATS` line every 10 s (with each frame's copy time: `copy_p50_us`, `copy_p95_us`, `copy_max_us`) and
`VAIL2_RELAY_DONE` at the end.

What it does (`src/section.rs`): each surface gets two page-aligned slots of the section; a FRAME is copied into a free
one under the surface record's seqlock, and the window's ACK of that frame frees the slot and goes up to gpud, which
frees its own. A duplicate, late or other-epoch ACK frees nothing and goes nowhere. A frame it cannot write (no free
slot, a surface that does not fit: refused whole, never written in part) goes back up at once; a slot the window has
not ACKed for `--stall-ms` (500, as gpud's STALLED) is released. UNMAP frees the surface's region; STOP freezes the
section. The window's input records (`src/control.rs`) go up the link as INPUT. One relay per section: an abstract
unix socket named after the section's file is its lock, and a second relay says which process has it; the section file
of a relay that died is replaced. gpud gone: it ends with 1; SIGTERM: 0; either way the section file is removed.

Tests: `cargo test -p beringia-relay` (tests/relay.rs, against gpud's own `Link2Server`).
