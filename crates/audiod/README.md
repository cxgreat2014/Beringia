<!-- SPDX-License-Identifier: GPL-2.0-only -->
# crates/audiod: beringia-audiod, the sound macOS plays, to the Windows machine's speakers

`beringia-audiod` reads the sound the hosted macOS plays from `/dev/beringia-audio` (instance N: `/dev/beringia-audioN`;
`native/linux/host/audio.c`) and hands it to the desktop's window, `beringia-windows.exe`, which plays it on Windows'
default output device (`crates/windows/src/sound`, WASAPI), over an AF_VSOCK socket. It can play on PulseAudio instead,
but WSLg's crackles (the same file crackled through it and played clean through Windows itself, 2026-12-13): the entries
use the window. The whole path: [the sound plan](../../docs/superpowers/plans/2026-12-12-sound.md). It replaced
`tools/audio/beringia-audiod.c` in migration step 4 with the same options, log lines and numbers.

    cargo xtask build --release          # $BERINGIA_BUILD/target/release/beringia-audiod ($BERINGIA_AUDIOD)

    beringia-audiod [--instance N] [--device PATH] [--tee FILE] [--null] [--latency-ms MS]
                    [--listen-vsock PORT | --listen-unix PATH]

The entries that show the desktop start it with the window, gpud and the relay (`beringia display (crates/cli/src/desktop/display.rs)`), as the tree's
owner, once the module's device is there: it listens on AF_VSOCK port 47851 + N, and the window connects to it (log
`audiod-<tag>.log`; the window's lines are in `windows-<tag>.log`). Without it built the boot goes on without sound.

- The format is fixed: 48 000 Hz, two 32-bit little-endian floats a frame (`native/include/beringia/abi.h`). A player's
  connection starts with `struct beringia_audio_hello` (`BRAU`, version 1, channels, rate, bytes a frame), then the
  frames. One player at a time: a new connection replaces the old; the socket is never waited on, and a frame it took
  only part of is finished before anything else (`src/socket.rs`).
- `--latency-ms` (10–300, default 40): the buffer asked of PulseAudio. When more than three times that has piled up (in
  either mode), the oldest is dropped and that much of the newest kept, in whole frames: the sound catches up with the
  picture (`src/buffer.rs`). Every 10 s of sound it logs what it played and dropped.
- PulseAudio is `libpulse-simple.so.0`, opened when it is first wanted (`src/pulse.rs`): neither the build nor a machine
  without it needs it. Without it, or without its server, the sound is dropped and a connection tried every 2 s.
  `BERINGIA_LIBPULSE_SIMPLE` names the library where the loader does not find it.
- `--null` plays nothing; `--tee FILE` writes what it plays (the tests, and e2e's `sound-plays`).
- It exits 0 when the run ends (end of file on the device) or on SIGTERM, 1 when the device cannot be opened (another
  reader holds it), 2 on a usage error.

Tests: `cargo test -p beringia-audiod` (the backlog and the socket's units; `tests/audiod.rs` runs the program on a file
or a FIFO for a device). `BERINGIA_TEST_AUDIOD=PROGRAM` runs the same tests on another build of it.
