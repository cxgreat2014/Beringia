<!-- SPDX-License-Identifier: GPL-2.0-only -->
# tools/audio: the sound macOS plays, on the Windows machine's speakers

`beringia-audiod` reads the sound the hosted macOS plays from `/dev/beringia-audio` (instance N: `/dev/beringia-audioN`;
`native/linux/host/audio.c`) and hands it to `beringia-sound.exe`, a player on Windows (`crates/sound`, WASAPI on Windows'
default output device), over an AF_VSOCK socket. It can play on WSLg's PulseAudio instead, but WSLg's sound path
crackles: the same file crackled through it and played clean through Windows itself (2026-12-13). The whole path is
in [the sound plan](../../docs/superpowers/plans/2026-12-12-sound.md).

Build both as the tree's owner (audiod needs `libpulse-dev` and `pkg-config`; the Windows player rustup's
`x86_64-pc-windows-gnu` target and MinGW-w64, `gcc-mingw-w64-x86-64`):

    make -C tools/audio
    tools/audio/build-windows.sh         # $BERINGIA_BUILD/tools/audio/beringia-sound.exe

The entries that show the desktop start them with the viewer and `beringia-gpud` (`scripts/lib/display.sh`), as the
tree's owner, once the module's device is there. With the Windows player built and WSL able to start Windows programs,
audiod listens on AF_VSOCK port 47851 + N and the player is copied to `$BERINGIA_WIN_DIR` and started with the VM's id
(`wslinfo --vm-id`); logs `audiod-<tag>.log` and `sound-<tag>.log`. Otherwise audiod plays on WSLg's PulseAudio; with
neither, or audiod not built, the boot goes on without sound.

    beringia-audiod [--instance N] [--device PATH] [--tee FILE] [--null] [--latency-ms MS]
                    [--listen-vsock PORT | --listen-unix PATH]
    beringia-sound.exe --vm VM-GUID --port PORT [--target-ms 40] [--max-ms 150] [--idle-exit 10]

- The format is fixed: 48 000 Hz, two 32-bit little-endian floats a frame (`native/include/beringia/abi.h`).
- A player's connection starts with 16 bytes (`BRAU`, version 1, channels, rate, bytes a frame), then the frames. One
  player at a time: a new connection replaces the old. audiod never waits on the socket.
- `--latency-ms` (10–300, default 40): the buffer asked of PulseAudio. When more than three times that has piled up
  (in either mode), the oldest is dropped and that much of the newest kept: the sound catches up with the picture.
  Every 10 s of sound it logs what it played and dropped.
- The Windows player buffers `--target-ms` before it plays; when it runs dry it plays silence and waits for the target
  again; over `--max-ms` it drops the oldest. Every 10 s it logs what it received, what it holds, underruns and drops.
  It connects again after a break and exits once audiod has been gone `--idle-exit` seconds.
- Without PulseAudio, or after it went away, the sound is dropped and a connection tried every 2 s.
- `--null` plays nothing; `--tee FILE` writes what it plays (tests: `tests/tools/test_audiod.py`).
- It exits 0 when the run ends (end of file on the device) or on SIGTERM, 1 when the device cannot be opened (another
  reader holds it).

## hal: macOS's end

`hal/` is the sound card inside macOS, `BeringiaAudio.driver`: an AudioServerPlugIn that coreaudiod's driver host
loads once the kernel driver `native/macos/kexts/BeringiaAudio` has registered its service. It publishes one output device,
"Beringia Audio" (48 000 Hz, two 32-bit floats a frame), with a volume and a mute control, and passes the mixed
sound to the driver's user client a page at a time while I/O runs. Its clock is the host's, at exactly 48 000
frames a second. The arithmetic (volume curve, gain, clock) is `hal/halcore.h`, tested on Linux by
`tests/tools/test_audio_hal.py`. Build it with `tools/audio/hal/build.sh` (the macOS SDK, as the CPU Metal plugin):
`$BERINGIA_BUILD/tools/audio/BeringiaAudio.driver`, installed at `/Library/Audio/Plug-Ins/HAL/`.
