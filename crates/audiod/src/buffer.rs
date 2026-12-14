// SPDX-License-Identifier: GPL-2.0-only
//! What waits in beringia-audiod: at most one second, held to `max` (3 x the latency): when more has come, the oldest
//! is dropped and `keep` (the latency) of the newest kept, in whole frames, so the sound catches up with the picture.

pub struct Backlog {
    buf: Vec<u8>,
    len: usize,
    keep: usize,
    max: usize,
    frame: usize,
}

impl Backlog {
    /// `cap` bytes at most (whole frames of `frame` bytes); over `max`, cut to the newest `keep`.
    pub fn new(cap: usize, keep: usize, max: usize, frame: usize) -> Backlog {
        Backlog {
            buf: vec![0; cap],
            len: 0,
            keep,
            max,
            frame,
        }
    }

    /// Room to read into.
    pub fn spare(&mut self) -> &mut [u8] {
        &mut self.buf[self.len..]
    }

    /// `n` bytes were read into `spare`; the bytes dropped to stay under `max` (0 when none).
    pub fn commit(&mut self, n: usize) -> usize {
        self.len += n;
        if self.len <= self.max {
            return 0;
        }
        let mut drop = self.len - self.keep;
        drop -= drop % self.frame;
        self.buf.copy_within(drop..self.len, 0);
        self.len -= drop;
        drop
    }

    /// Appends `data` (as a read would) and returns the bytes dropped; the tests' way in.
    #[cfg(test)]
    pub fn push(&mut self, data: &[u8]) -> usize {
        self.spare()[..data.len()].copy_from_slice(data);
        self.commit(data.len())
    }

    pub fn is_full(&self) -> bool {
        self.len == self.buf.len()
    }

    pub fn held(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// The first `n` bytes were played or dropped.
    pub fn consume(&mut self, n: usize) {
        self.buf.copy_within(n..self.len, 0);
        self.len -= n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(first: u32, count: u32) -> Vec<u8> {
        (first..first + count)
            .flat_map(|i| [i.to_le_bytes(), [9; 4]].concat())
            .collect()
    }

    #[test]
    fn a_backlog_over_three_times_keeps_the_newest_ms() {
        // 40 ms at 48 kHz: keep 1920 frames, hold at most 5760
        let mut b = Backlog::new(48000 * 8, 1920 * 8, 3 * 1920 * 8, 8);
        assert_eq!(b.push(&frames(0, 5760)), 0, "at the limit nothing goes");
        let dropped = b.push(&frames(5760, 1));
        assert_eq!(dropped, (5761 - 1920) * 8);
        assert_eq!(b.held(), &frames(5761 - 1920, 1920)[..], "the newest 40 ms, in order");
    }

    #[test]
    fn drops_are_whole_frames() {
        let mut b = Backlog::new(4096, 64, 192, 8);
        b.push(&[1; 190]);
        let dropped = b.push(&[2; 7]); // 197 held: 133 over keep, 128 of it whole frames
        assert_eq!(dropped % 8, 0);
        assert_eq!(dropped, 128);
        assert_eq!(b.held().len(), 197 - 128);
    }
}
