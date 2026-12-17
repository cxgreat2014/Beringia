// SPDX-License-Identifier: GPL-2.0-only
//! The desktop window's frame rate: new frames shown a second, logged once a second, and the line at the end that
//! beringia perf rates reads ("beringia-windows: N frames in S s: R fps", the WSLg viewer's line before it).

/// The end line.
pub fn end_line(frames: u64, seconds: f64) -> String {
    let rate = if seconds > 0.0 { frames as f64 / seconds } else { 0.0 };
    format!("beringia-windows: {frames} frames in {seconds:.1} s: {rate:.1} fps")
}

/// The line when the desktop window was minimized, as the display check reads it.
pub const MINIMIZED: &str =
    "beringia-windows: the window is minimized: frames are not shown or acknowledged until it is restored";
/// The line when it is back.
pub const RESTORED: &str = "beringia-windows: the window is restored";

/// The line to log when the window's minimized state changed (`was`: what was said last; a window that starts
/// minimized is said at once, one that starts shown is not).
pub fn minimized_line(was: &mut Option<bool>, now: bool) -> Option<&'static str> {
    let changed = was.unwrap_or(false) != now;
    *was = Some(now);
    changed.then_some(if now { MINIMIZED } else { RESTORED })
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

    /// A minimized window shows and acknowledges nothing, and its log looked like a window that never got a
    /// picture (run 20261217-113955: 107 frames published, none acknowledged, "0 frames in 0.0 s"; reproduced by
    /// minimizing it, desktop logs 20261217-115805). The log says when it is minimized and when it is back.
    #[test]
    fn the_log_says_when_the_window_is_minimized_and_restored() {
        let mut was = None;
        assert_eq!(minimized_line(&mut was, false), None);
        assert_eq!(minimized_line(&mut was, false), None);
        assert_eq!(minimized_line(&mut was, true), Some(MINIMIZED));
        assert_eq!(minimized_line(&mut was, true), None);
        assert_eq!(minimized_line(&mut was, false), Some(RESTORED));
        let mut was = None;
        assert_eq!(minimized_line(&mut was, true), Some(MINIMIZED));
        assert!(MINIMIZED.starts_with("beringia-windows: the window is minimized"));
    }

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
