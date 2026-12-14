// SPDX-License-Identifier: GPL-2.0-only
//! The stream from beringia-audiod: 16 bytes of struct beringia_audio_hello (abi.h) ("BRAU", version 1, channels, rate, bytes a
//! frame, little-endian), then frames of 32-bit little-endian floats, channel after channel.

/// struct beringia_audio_hello (native/include/beringia/abi.h)
pub const HELLO_LEN: usize = core::mem::size_of::<beringia_abi::beringia_audio_hello>();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hello {
    pub channels: u16,
    pub rate: u32,
}

pub fn parse_hello(b: &[u8; HELLO_LEN]) -> Result<Hello, String> {
    if &b[0..4] != b"BRAU" {
        return Err("not beringia-audiod (no BRAU)".into());
    }
    let version = u16::from_le_bytes([b[4], b[5]]);
    let channels = u16::from_le_bytes([b[6], b[7]]);
    let rate = u32::from_le_bytes([b[8], b[9], b[10], b[11]]);
    let frame_bytes = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
    if version as u32 != beringia_abi::BERINGIA_AUDIO_HELLO_VERSION {
        return Err(format!(
            "version {version}, not {}",
            beringia_abi::BERINGIA_AUDIO_HELLO_VERSION
        ));
    }
    if channels == 0 || channels > 8 || frame_bytes != 4 * channels as u32 || !(8000..=192_000).contains(&rate) {
        return Err(format!(
            "{channels} channels, {frame_bytes} bytes a frame, {rate} Hz: not 32-bit float frames"
        ));
    }
    Ok(Hello { channels, rate })
}

/// Turns the bytes after the hello, however the network cut them, into samples; whole frames only.
pub struct Decoder {
    frame_bytes: usize,
    partial: Vec<u8>,
}

impl Decoder {
    pub fn new(channels: u16) -> Self {
        Decoder {
            frame_bytes: 4 * channels as usize,
            partial: Vec::new(),
        }
    }

    /// Appends the samples of every frame `bytes` completes to `out`; a frame's beginning waits for its end.
    pub fn feed(&mut self, mut bytes: &[u8], out: &mut Vec<f32>) {
        if !self.partial.is_empty() {
            let need = self.frame_bytes - self.partial.len();
            let take = need.min(bytes.len());
            self.partial.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.partial.len() < self.frame_bytes {
                return;
            }
            let frame = std::mem::take(&mut self.partial);
            push_samples(&frame, out);
        }
        let whole = bytes.len() - bytes.len() % self.frame_bytes;
        push_samples(&bytes[..whole], out);
        self.partial.extend_from_slice(&bytes[whole..]);
    }
}

fn push_samples(bytes: &[u8], out: &mut Vec<f32>) {
    out.extend(bytes.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello(channels: u16, rate: u32, frame_bytes: u32) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[0..4].copy_from_slice(b"BRAU");
        b[4..6].copy_from_slice(&1u16.to_le_bytes());
        b[6..8].copy_from_slice(&channels.to_le_bytes());
        b[8..12].copy_from_slice(&rate.to_le_bytes());
        b[12..16].copy_from_slice(&frame_bytes.to_le_bytes());
        b
    }

    #[test]
    fn the_hello_of_audiod_is_two_channels_at_48000() {
        assert_eq!(
            parse_hello(&hello(2, 48000, 8)),
            Ok(Hello {
                channels: 2,
                rate: 48000
            })
        );
    }

    #[test]
    fn anything_else_is_refused() {
        let mut bad = hello(2, 48000, 8);
        bad[0] = b'X';
        assert!(parse_hello(&bad).is_err());
        assert!(parse_hello(&hello(2, 48000, 4)).is_err()); // 16-bit frames: not what this plays
        let mut v2 = hello(2, 48000, 8);
        v2[4] = 2;
        assert!(parse_hello(&v2).is_err());
    }

    #[test]
    fn frames_cut_anywhere_come_out_whole_and_in_order() {
        let samples: Vec<f32> = (0..64).map(|i| i as f32).collect();
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        for cut in [1usize, 3, 7, 8, 9, 13, 100] {
            let mut d = Decoder::new(2);
            let mut out = Vec::new();
            for piece in bytes.chunks(cut) {
                d.feed(piece, &mut out);
                assert_eq!(out.len() % 2, 0, "half a frame came out (cut {cut})");
            }
            assert_eq!(out, samples, "cut {cut}");
        }
    }
}
