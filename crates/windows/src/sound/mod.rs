// SPDX-License-Identifier: GPL-2.0-only
//! The sound macOS plays, on the Windows machine's default output device: the stream beringia-audiod sends
//! (tools/audio/beringia-audiod.c's struct audio_hello and the frames after it, [`wire`]), the buffer that takes up the
//! network's jitter ([`jitter`]), and on Windows the AF_HYPERV connection and the WASAPI stream (`win`), run on a
//! thread of beringia-windows.exe (the separate player before 2026-12-13; WSLg's own sound path crackled on the same file).
pub mod jitter;
#[cfg(windows)]
pub mod win;
pub mod wire;
