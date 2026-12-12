// SPDX-License-Identifier: GPL-2.0-only
//! The parts of beringia-sound.exe that do not depend on Windows: the stream beringia-audiod sends
//! (tools/audio/beringia-audiod.c, struct audio_hello and the frames after it) and the buffer that takes up the
//! network's jitter between it and the audio device.
pub mod jitter;
pub mod wire;
