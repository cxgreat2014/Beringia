<!-- SPDX-License-Identifier: APSL-2.0 -->
# BeringiaAudio

The driver end of macOS's sound card ([the sound plan](../../../../docs/superpowers/plans/2026-12-12-sound.md)). The card
itself is a plug-in in user space (`tools/audio/hal`) that coreaudiod's driver host loads once this service is
registered; through the user client `BeringiaAudioUserClient` (the only class the plug-in's sandbox lets it open) it
hands each mixed piece of sound here, and this driver passes it to Linux with host call 48,
`BERINGIA_CALL_AUDIO_WRITE`, from one physically contiguous page. On Linux it comes out of `/dev/beringia-audio`
(`native/linux/host/audio.c`) and `beringia-audiod` (`crates/audiod`) passes it to the desktop window, which plays it.

| Method | In | Out |
|---|---|---|
| 0 write | structure: whole frames (8 bytes each: two 32-bit floats, 48 000 Hz), at most 4096 bytes | scalar: the bytes the host took, all or 0 (Linux's player is behind; the piece is dropped) |
| 1 reset | — | — (what Linux has not played is dropped; closing the client does the same) |

One client at a time. Against a loader without call 48 the probe at start gets `-ENOSYS`, the service is not
registered, and macOS has no sound card, as before.

Built by `native/macos/kexts/BeringiaAudio/build.sh` and linked into the prelinked kernel by `scripts/kc/build-full.sh`.
