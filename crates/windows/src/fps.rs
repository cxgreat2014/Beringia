// SPDX-License-Identifier: GPL-2.0-only
//! The desktop window's frame rate: new frames shown a second, logged once a second, and the line at the end that
//! tools/debug/rates.py reads ("beringia-windows: N frames in S s: R fps", the WSLg viewer's line before it).

/// The end line.
pub fn end_line(frames: u64, seconds: f64) -> String {
    let rate = if seconds > 0.0 { frames as f64 / seconds } else { 0.0 };
    format!("beringia-windows: {frames} frames in {seconds:.1} s: {rate:.1} fps")
}

/// New frames counted against a clock in seconds: `tick` gives the rate of the second that ended, once a second.
#[derive(Default)]
pub struct Meter {
    pub frames: u64,
    start: f64,
    mark: f64,
    at_mark: u64,
    started: bool,
}

impl Meter {
    pub fn frame(&mut self, now: f64) {
        if !self.started {
            self.started = true;
            self.start = now;
            self.mark = now;
        }
        self.frames += 1;
    }

    /// The last second's rate, when a second has passed since the last report.
    pub fn tick(&mut self, now: f64) -> Option<f64> {
        if !self.started || now - self.mark < 1.0 {
            return None;
        }
        let r = (self.frames - self.at_mark) as f64 / (now - self.mark);
        self.mark = now;
        self.at_mark = self.frames;
        Some(r)
    }

    /// Seconds since the first frame.
    pub fn seconds(&self, now: f64) -> f64 {
        if self.started {
            now - self.start
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meter_counts_new_frames() {
        let mut m = Meter::default();
        assert_eq!(m.tick(0.5), None);
        for i in 0..30 {
            m.frame(10.0 + i as f64 / 30.0);
        }
        assert_eq!(m.tick(10.5), None);
        let r = m.tick(11.0).unwrap();
        assert!((r - 30.0).abs() < 0.01, "{r}");
        assert_eq!(
            end_line(m.frames, m.seconds(12.0)),
            "beringia-windows: 30 frames in 2.0 s: 15.0 fps"
        );
    }
}
