<!-- SPDX-License-Identifier: GPL-2.0-only -->
# tools/audio: macOS's sound card

The sound macOS plays reaches the Windows machine's speakers through three parts: the sound card in macOS
(`crates/guest-audio`, below), the host module's `/dev/beringia-audio` (`native/linux/host/audio.c`), and on Linux `beringia-audiod`
([crates/audiod](../../crates/audiod/README.md), which replaced `tools/audio/beringia-audiod.c` in migration step 4),
which hands it to the desktop's window (`crates/windows/src/sound`). The whole path is in
[the sound plan](../../docs/superpowers/plans/2026-12-12-sound.md).

## hal: macOS's end

`crates/guest-audio` is the sound card inside macOS, `BeringiaAudio.driver` (migrated from `tools/audio/hal/` in ADR
0015 step 7): an AudioServerPlugIn that coreaudiod's driver host loads once the kernel driver
`native/macos/kexts/BeringiaAudio` has registered its service. It publishes one output device, "Beringia Audio" (48 000
Hz, two 32-bit floats a frame), with a volume and a mute control, and passes the mixed sound to the driver's user client
a page at a time while I/O runs. Its clock is the host's, at exactly 48 000 frames a second. The arithmetic (volume
curve, gain, clock) is `crates/guest-audio/src/halcore.rs`, tested on Linux by `cargo test -p beringia-guest-audio` and
`xtask/tests/native.rs` (audio_hal). Build it with `cargo xtask macos audio-hal`:
`$BERINGIA_BUILD/tools/audio/BeringiaAudio.driver`, installed at `/Library/Audio/Plug-Ins/HAL/`.
