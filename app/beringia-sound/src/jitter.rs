// SPDX-License-Identifier: GPL-2.0-only
//! The buffer between the network and the audio device. Frames come from beringia-audiod in bursts (macOS's I/O
//! cycle is 512 frames, 10.67 ms; the socket adds its own jitter); the device takes them at its own pace. Playing
//! starts once `target` is buffered. When the buffer runs dry, what is missing is silence, it counts an underrun and
//! waits for `target` again, so that one late burst is one gap, not a stream of clicks. When more than `max` waits
//! (the device's clock runs slower than macOS's, or the device stalled), the oldest is dropped down to `target`, so
//! that the sound does not trail the picture.
use std::collections::VecDeque;

pub struct Jitter {
    q: VecDeque<f32>,
    channels: usize,
    target: usize,
    max: usize,
    primed: bool,
    pub received_frames: u64,
    pub dropped_frames: u64,
    pub underruns: u64,
}

impl Jitter {
    pub fn new(channels: u16, rate: u32, target_ms: u32, max_ms: u32) -> Self {
        let frames = |ms: u32| (rate as u64 * ms as u64 / 1000) as usize;
        let target = frames(target_ms).max(1);
        Jitter {
            q: VecDeque::new(),
            channels: channels as usize,
            target,
            max: frames(max_ms).max(target * 2),
            primed: false,
            received_frames: 0,
            dropped_frames: 0,
            underruns: 0,
        }
    }

    pub fn frames(&self) -> usize {
        self.q.len() / self.channels
    }

    /// Whole frames of interleaved samples.
    pub fn push(&mut self, samples: &[f32]) {
        self.received_frames += (samples.len() / self.channels) as u64;
        self.q.extend(samples);
        if self.frames() > self.max {
            let drop = self.frames() - self.target;
            self.q.drain(..drop * self.channels);
            self.dropped_frames += drop as u64;
        }
    }

    /// Fills `out` (whole frames, interleaved) with what is due, silence for what is not there.
    pub fn pull(&mut self, out: &mut [f32]) {
        let want = out.len() / self.channels;
        if !self.primed {
            if self.frames() < self.target {
                out.fill(0.0);
                return;
            }
            self.primed = true;
        }
        let n = want.min(self.frames());
        for (o, s) in out.iter_mut().zip(self.q.drain(..n * self.channels)) {
            *o = s;
        }
        if n < want {
            out[n * self.channels..].fill(0.0);
            self.underruns += 1;
            self.primed = false;
        }
    }

    /// The connection ended: what was buffered belongs to it.
    pub fn reset(&mut self) {
        self.q.clear();
        self.primed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(first: usize, frames: usize) -> Vec<f32> {
        (first..first + frames).flat_map(|i| [i as f32, -(i as f32)]).collect()
    }

    #[test]
    fn it_waits_for_the_target_then_plays_in_order() {
        let mut j = Jitter::new(2, 48000, 10, 100); // target 480 frames
        j.push(&ramp(0, 400));
        let mut out = vec![1.0; 2 * 256];
        j.pull(&mut out);
        assert!(out.iter().all(|&s| s == 0.0), "it played before the target was there");
        j.push(&ramp(400, 400));
        j.pull(&mut out);
        assert_eq!(out, ramp(0, 256));
        j.pull(&mut out);
        assert_eq!(out, ramp(256, 256));
        assert_eq!(j.underruns, 0);
    }

    #[test]
    fn a_dry_buffer_is_one_gap_of_silence_then_it_waits_for_the_target_again() {
        let mut j = Jitter::new(2, 48000, 10, 100);
        j.push(&ramp(0, 500));
        let mut out = vec![0.0; 2 * 400];
        j.pull(&mut out);
        j.pull(&mut out);
        assert_eq!(&out[..200], &ramp(400, 100)[..]);
        assert!(out[200..].iter().all(|&s| s == 0.0));
        assert_eq!(j.underruns, 1);
        j.push(&ramp(500, 100)); // under the target: still silence, no second underrun
        j.pull(&mut out);
        assert!(out.iter().all(|&s| s == 0.0));
        assert_eq!(j.underruns, 1);
    }

    #[test]
    fn a_backlog_over_max_drops_the_oldest_down_to_the_target() {
        let mut j = Jitter::new(2, 48000, 10, 100); // target 480, max 4800
        j.push(&ramp(0, 6000));
        assert_eq!(j.frames(), 480);
        assert_eq!(j.dropped_frames, 6000 - 480);
        let mut out = vec![0.0; 2 * 4];
        j.pull(&mut out);
        assert_eq!(out, ramp(6000 - 480, 4)); // the newest are kept, channels in place
    }
}
