<!-- SPDX-License-Identifier: GPL-2.0-only -->
# tools/audio: the sound macOS plays, on the Windows machine's speakers

`beringia-audiod` reads the sound the hosted macOS plays from `/dev/beringia-audio` (instance N: `/dev/beringia-audioN`;
`host/audio.c`) and plays it on WSLg's PulseAudio, which plays it on Windows' default output device. The whole path
is in [the sound plan](../../docs/superpowers/plans/2026-12-12-sound.md).

Build it as the tree's owner (needs `libpulse-dev` and `pkg-config`):

    make -C tools/audio

The entries that show the desktop start it with the viewer and `beringia-gpud` (`scripts/lib/display.sh`), as the
tree's owner, once the module's device is there; its log is `audiod-<tag>.log` beside the viewer's. It is not started
when it is not built or when WSLg has no PulseAudio (`/mnt/wslg/PulseServer`), and the boot goes on without sound.

    beringia-audiod [--instance N] [--device PATH] [--tee FILE] [--null] [--latency-ms MS]

- The format is fixed: 48 000 Hz, two 32-bit little-endian floats a frame (`xnu/include/beringia/abi.h`).
- `--latency-ms` (10–300, default 40): the buffer asked of PulseAudio. When more than three times that has piled up,
  the oldest is dropped and that much of the newest kept: the sound catches up with the picture.
- Without PulseAudio, or after it went away, the sound is dropped and a connection tried every 2 s.
- `--null` plays nothing; `--tee FILE` writes what it plays (tests: `tests/tools/test_audiod.py`).
- It exits 0 when the run ends (end of file on the device) or on SIGTERM, 1 when the device cannot be opened (another
  reader holds it).
