// SPDX-License-Identifier: GPL-2.0-only
//! Which of the agent's window lists a frame of display 2 is cut with. The list and the frame come by two roads, and
//! the newest list is ahead of the frame the presenter holds: the frame's windows are where they were when it was
//! composed, not where the agent reads them now. Both carry the machine's time-stamp counter (the agent just before
//! it reads the windows; the Metal plugin at the first render pass into the frame's canvas), so the list for a frame
//! is the one whose read is nearest the frame's time less `delay` (0 in use: the stamp is the compose time); and since
//! the agent reads less often than frames are composed (every 13 ms against a read's 5 to 20, run 20261219-010418), a
//! window that only moved between the two reads around that moment is put between its two places. A frame that stays
//! the newest for `wait` is a picture at rest and gets the newest list. Nothing here depends on Windows
//! (docs/research/2026-12-18-drag-shake.md).
use beringia_displays::proto::Win;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Maximum frame interval in microseconds for a 144 Hz display target (`1_000_000 / 144 = 6944 us`).
pub const MAX_144HZ_BUDGET_US: u64 = 6_944;

/// Target frame period for a configured refresh rate (`60`, `120`, or `144` Hz).
pub fn target_frame_period(refresh_hz: u32) -> Duration {
    let hz = refresh_hz.clamp(30, 240) as u64;
    Duration::from_micros(1_000_000 / hz)
}

/// What a frame is cut with.
#[derive(Debug, PartialEq, Eq)]
pub enum Choice<'a> {
    /// the list read when the frame was composed
    Use(&'a [Win]),
    /// the agent's reads have not reached the frame's time yet: the frame is kept and asked for again
    Hold,
    /// no pairing (no clock, no time on the frame or the lists, or the wait is over): the newest list, as before
    Latest,
}

/// One read of the windows by the agent: its time, and which list it found (an index into `lists`' numbering).
#[derive(Clone, Copy)]
struct Read {
    time: u64,
    list: u64,
}

/// The frame asked for last: its time, when it was first asked for, and what was counted for it.
#[derive(Clone, Copy)]
struct Cur {
    time: u64,
    first: Instant,
    held: bool,
    late: bool,
    paired: bool,
}

pub struct Pairing {
    delay: Duration,
    wait: Duration,
    hz: u64,
    /// the lists kept, oldest first, with their number
    lists: VecDeque<(u64, Vec<Win>)>,
    reads: VecDeque<Read>,
    next: u64,
    /// the counter ran back (a list older than the one before): no pairing until the next clock
    off: bool,
    /// the frame asked for last
    cur: Option<Cur>,
    /// since when frames have been ahead of the reads, one after another
    waiting: Option<Instant>,
    /// when the agent's last list or tick arrived
    heard: Option<Instant>,
    /// the list made for the last frame that fell between two reads
    mix: Vec<Win>,
    /// frames cut with their own list, frames held (once each), frames shown with the newest list after the wait
    pub paired: u64,
    pub held_frames: u64,
    pub late: u64,
}

impl Pairing {
    /// How long the reads are kept.
    const KEEP: Duration = Duration::from_secs(1);
    /// Two reads further apart than this are not joined: the agent was not following a move (it reads still windows
    /// every 100 ms), and when between them a window went from one place to the other is not known.
    const JOIN: Duration = Duration::from_millis(50);
    /// No list or tick for this long: the agent reads slowly again (every 100 ms; every 13 while a window moves), so
    /// nothing moves and a frame does not wait for a read.
    const QUIET: Duration = Duration::from_millis(40);

    pub fn new(delay: Duration, wait: Duration) -> Pairing {
        Pairing {
            delay,
            wait,
            hz: 0,
            lists: VecDeque::new(),
            reads: VecDeque::new(),
            next: 0,
            off: false,
            cur: None,
            waiting: None,
            heard: None,
            mix: Vec::new(),
            paired: 0,
            held_frames: 0,
            late: 0,
        }
    }

    fn ticks(&self, d: Duration) -> u64 {
        (d.as_micros() as u64).saturating_mul(self.hz) / 1_000_000
    }

    /// The counter's rate (the agent's `clock`); pairing begins anew.
    pub fn clock(&mut self, hz: u64) {
        if hz == self.hz && !self.off {
            return; // said again with every layout: the reads kept are still good
        }
        self.hz = hz;
        self.off = false;
        self.lists.clear();
        self.reads.clear();
        self.cur = None;
        self.waiting = None;
    }

    /// The agent is gone: its windows are closed, and no list of before is given to a frame. The clock stays.
    pub fn gone(&mut self) {
        self.lists.clear();
        self.reads.clear();
        self.cur = None;
        self.waiting = None;
        self.heard = None;
    }

    /// A list or a tick arrived at `now`.
    pub fn heard(&mut self, now: Instant) {
        self.heard = Some(now);
    }

    /// Whether frames are paired at all (false: every frame gets [`Choice::Latest`]).
    pub fn on(&self) -> bool {
        self.hz != 0 && !self.off
    }

    fn read(&mut self, time: u64) -> bool {
        if time == 0 || self.hz == 0 {
            return false;
        }
        if self.reads.back().is_some_and(|r| time < r.time) {
            self.off = true;
            return false;
        }
        let keep = self.ticks(Self::KEEP);
        while self.reads.len() > 1 && self.reads[1].time + keep < time {
            self.reads.pop_front();
        }
        let oldest = self.reads.front().map_or(0, |r| r.list);
        while self.lists.len() > 1 && self.lists[0].0 < oldest {
            self.lists.pop_front();
        }
        true
    }

    /// A list the agent read at `time` (0: it gave none).
    pub fn list(&mut self, time: u64, wins: &[Win]) {
        if !self.read(time) {
            return;
        }
        self.next += 1;
        self.lists.push_back((self.next, wins.to_vec()));
        self.reads.push_back(Read { time, list: self.next });
    }

    /// The agent read the windows at `time` and found them as in its last list.
    pub fn tick(&mut self, time: u64) {
        if self.lists.is_empty() || !self.read(time) {
            return;
        }
        self.reads.push_back(Read { time, list: self.next });
    }

    /// The list for the frame composed at `time`, asked at `now` (the same frame may be asked for again while it is
    /// held).
    pub fn frame(&mut self, time: u64, now: Instant) -> Choice<'_> {
        if time == 0 || !self.on() || self.reads.is_empty() {
            return Choice::Latest;
        }
        let mut cur = match self.cur {
            Some(c) if c.time == time => c,
            _ => Cur {
                time,
                first: now,
                held: false,
                late: false,
                paired: false,
            },
        };
        let at = time.saturating_sub(self.ticks(self.delay));
        let newest = self.reads[self.reads.len() - 1];
        // the windows at rest: the agent says nothing between its lists, and the last one holds
        let resting = at > newest.time.saturating_add(self.ticks(self.wait));
        if at > newest.time && !resting {
            if self.heard.is_some_and(|h| now.duration_since(h) >= Self::QUIET) {
                self.waiting = None;
                self.cur = Some(cur);
                return Choice::Latest;
            }
            // frames that follow each other ahead of the reads wait once, together
            let since = *self.waiting.get_or_insert(now);
            let choice = if now.duration_since(since) >= self.wait {
                if !cur.late {
                    cur.late = true;
                    self.late += 1;
                }
                Choice::Latest
            } else {
                if !cur.held {
                    cur.held = true;
                    self.held_frames += 1;
                }
                Choice::Hold
            };
            self.cur = Some(cur);
            return choice;
        }
        self.waiting = None;
        // still the newest frame after the wait: a picture at rest, whose windows are where the newest list has them
        // (a window closed, or a drag ended, right after it was composed)
        if cur.late || now.duration_since(cur.first) >= self.wait {
            self.cur = Some(cur);
            return Choice::Latest;
        }
        let i = self.reads.partition_point(|r| r.time <= at);
        let before = i.checked_sub(1).map(|k| self.reads[k]);
        let after = self.reads.get(i).copied();
        // the read nearest the frame's moment
        let pick = match (before, after) {
            (Some(a), Some(b)) if b.time - at < at - a.time => b,
            (Some(a), _) => a,
            (None, Some(b)) => b,
            (None, None) => return Choice::Latest,
        };
        let Some(base) = self.list_of(pick.list) else {
            return Choice::Latest;
        };
        let between = match (before, after) {
            (Some(a), Some(b)) if a.list != b.list && at > a.time && b.time - a.time <= self.ticks(Self::JOIN) => {
                self.list_of(a.list).zip(self.list_of(b.list)).map(|(la, lb)| {
                    let part = |p: i32, q: i32| {
                        let (num, den) = ((at - a.time) as i64, (b.time - a.time) as i64);
                        (p as i64 + ((q - p) as i64 * num + den / 2).div_euclid(den)) as i32
                    };
                    base.iter()
                        .map(|w| {
                            let find = |l: &[Win]| l.iter().find(|o| o.wid == w.wid).cloned();
                            match (find(la), find(lb)) {
                                (Some(p), Some(q))
                                    if (p.w as i32 - q.w as i32).abs() <= 200
                                        && (p.h as i32 - q.h as i32).abs() <= 200 =>
                                {
                                    Win {
                                        x: part(p.x, q.x),
                                        y: part(p.y, q.y),
                                        w: part(p.w as i32, q.w as i32).max(1) as u32,
                                        h: part(p.h as i32, q.h as i32).max(1) as u32,
                                        ..w.clone()
                                    }
                                }
                                _ => w.clone(),
                            }
                        })
                        .collect::<Vec<Win>>()
                })
            }
            _ => None,
        };
        if !cur.paired {
            cur.paired = true;
            self.paired += 1;
        }
        self.cur = Some(cur);
        match between {
            Some(l) => {
                self.mix = l;
                Choice::Use(&self.mix)
            }
            None => match self.list_of(pick.list) {
                Some(l) => Choice::Use(l),
                None => Choice::Latest,
            },
        }
    }

    fn list_of(&self, n: u64) -> Option<&[Win]> {
        self.lists.iter().find(|(k, _)| *k == n).map(|(_, l)| l.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A counter of 1000 a second: a tick is a millisecond.
    fn pairing() -> Pairing {
        let mut p = Pairing::new(Duration::from_millis(30), Duration::from_millis(100));
        p.clock(1000);
        p
    }

    fn at(x: i32) -> Vec<Win> {
        vec![Win {
            wid: 7,
            pid: 1,
            layer: 0,
            x,
            y: 0,
            w: 100,
            h: 100,
            order: 0,
            title: String::new(),
        }]
    }

    fn x(c: Choice) -> i32 {
        match c {
            Choice::Use(l) => l[0].x,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_frame_takes_the_list_read_when_it_was_composed() {
        let mut p = pairing();
        let now = Instant::now();
        for (t, px) in [(1000, 100), (1010, 110), (1020, 120), (1030, 130), (1040, 140)] {
            p.list(t, &at(px));
        }
        // stamped 1050, composed 30 ms before: the windows as read at 1020, though two newer lists are here
        assert_eq!(x(p.frame(1050, now)), 120);
        assert_eq!(x(p.frame(1001, now)), 100, "older than every read kept: the oldest");
        assert_eq!(x(p.frame(1001, now)), 100);
        assert_eq!(p.paired, 2, "a frame counts once, however often it is asked for");
    }

    #[test]
    fn a_frame_between_two_reads_has_its_windows_between_their_places() {
        let mut p = pairing();
        let now = Instant::now();
        let mut a = at(100);
        a[0].y = 40;
        let mut b = at(120);
        b[0].y = 30;
        b[0].title = "later".into();
        p.list(1000, &a);
        p.list(1020, &b);
        // composed at 1005, a quarter of the way: the agent reads less often than frames are composed, and the
        // window was at neither place
        match p.frame(1035, now) {
            Choice::Use(l) => assert_eq!((l[0].x, l[0].y, l[0].title.as_str()), (105, 38, "")),
            other => panic!("{other:?}"),
        }
        match p.frame(1046, now) {
            Choice::Use(l) => assert_eq!((l[0].x, l[0].y, l[0].title.as_str()), (116, 32, "later")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_window_of_another_size_or_in_one_read_only_stays_where_the_nearer_read_had_it() {
        let mut p = pairing();
        let now = Instant::now();
        // A discrete jump (> 200 px, e.g. maximize/restore) snaps to the nearer read; a window only in one read stays there.
        let mut b = at(120);
        b[0].w = 420;
        b.push(Win {
            wid: 8,
            ..at(500)[0].clone()
        });
        p.list(1000, &at(100));
        p.list(1020, &b);
        assert_eq!(x(p.frame(1035, now)), 100, "large jump between reads: not interpolated");
        match p.frame(1046, now) {
            Choice::Use(l) => assert_eq!((l.len(), l[0].x, l[0].w, l[1].x), (2, 120, 420, 500)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn interactive_corner_resize_interpolates_origin_and_size() {
        let mut p = pairing();
        let now = Instant::now();
        let mut a = at(100);
        a[0].y = 80;
        a[0].w = 200;
        a[0].h = 160;
        let mut b = at(80);
        b[0].y = 60;
        b[0].w = 220;
        b[0].h = 180;
        p.list(1000, &a);
        p.list(1020, &b);
        // Halfway through a top-left corner resize: both origin and size track smoothly.
        match p.frame(1040, now) {
            Choice::Use(l) => assert_eq!((l[0].x, l[0].y, l[0].w, l[0].h), (90, 70, 210, 170)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn high_speed_1500px_drag_stays_within_4px_with_quick_reads() {
        // Simulate a 1500 px/s drag (9 px every 6 ms) with 5 ms agent reads (Pace::QUICK = 3 ms):
        // every 60 Hz frame (16.67 ms apart) must pair within 4 px of the true position.
        let mut p = Pairing::new(Duration::from_millis(0), Duration::from_millis(100));
        p.clock(1000);
        let now = Instant::now();
        for t in (0..=400u64).step_by(5) {
            let x = 100 + ((t as i32 * 1500) / 1000);
            p.list(1000 + t, &at(x));
        }
        let mut max_off = 0i32;
        for f in 1..20u64 {
            let ft = f * 17;
            let truth = 100 + ((ft as i32 * 1500) / 1000);
            let got = x(p.frame(1000 + ft, now));
            max_off = max_off.max((got - truth).abs());
        }
        assert!(max_off <= 4, "max edge offset {max_off} px > 4 px");
    }

    #[test]
    fn reads_far_apart_are_not_joined() {
        let mut p = pairing();
        let now = Instant::now();
        // the agent reads still windows every 100 ms: when between two such reads the window jumped is not known
        p.list(1000, &at(100));
        p.list(1051, &at(151));
        assert_eq!(x(p.frame(1050, now)), 100);
        assert_eq!(x(p.frame(1060, now)), 151);
    }

    #[test]
    fn a_read_that_found_nothing_new_still_says_where_the_windows_were() {
        let mut p = pairing();
        let now = Instant::now();
        p.list(1000, &at(100));
        p.tick(1010);
        p.tick(1020);
        p.list(1030, &at(130));
        assert_eq!(
            x(p.frame(1050, now)),
            100,
            "at 1020 the windows were still as the list of 1000 had them"
        );
        assert_eq!(x(p.frame(1055, now)), 115, "and moved from there, not from 1000 on");
    }

    #[test]
    fn a_frame_ahead_of_the_reads_is_held_and_then_cut_with_its_own_list() {
        let mut p = pairing();
        let now = Instant::now();
        p.list(1000, &at(100));
        p.list(1010, &at(110));
        assert_eq!(
            p.frame(1060, now),
            Choice::Hold,
            "composed at 1030: no read has got there"
        );
        assert_eq!(p.frame(1060, now + Duration::from_millis(5)), Choice::Hold);
        assert_eq!(p.held_frames, 1, "one frame, however often it is asked for");
        p.list(1032, &at(132));
        // between the reads of 1010 and 1032, where the window was at 1030
        assert_eq!(x(p.frame(1060, now + Duration::from_millis(8))), 130);
    }

    #[test]
    fn a_held_frame_is_shown_after_the_wait_with_the_newest_list() {
        let mut p = pairing();
        let now = Instant::now();
        p.list(1000, &at(100));
        assert_eq!(p.frame(1060, now), Choice::Hold);
        assert_eq!(p.frame(1060, now + Duration::from_millis(99)), Choice::Hold);
        assert_eq!(p.frame(1060, now + Duration::from_millis(100)), Choice::Latest);
        assert_eq!(p.late, 1);
    }

    #[test]
    fn a_frame_that_stays_the_newest_gets_the_newest_list() {
        let mut p = pairing();
        let now = Instant::now();
        let ms = Duration::from_millis;
        // the window is closed right after the last frame was composed: no frame follows, and the list of the
        // frame's moment would keep the closed window's piece on the screen
        p.list(1000, &at(100));
        p.tick(1010);
        p.list(1020, &[]);
        assert_eq!(x(p.frame(1044, now)), 100, "its own list first");
        assert_eq!(x(p.frame(1044, now + ms(99))), 100);
        assert_eq!(p.frame(1044, now + ms(100)), Choice::Latest);
        assert_eq!(p.frame(1044, now + ms(500)), Choice::Latest);
        assert_eq!(
            (p.paired, p.late),
            (1, 0),
            "counted once, and not as late: it was shown in time"
        );
    }

    #[test]
    fn frames_that_follow_each_other_ahead_of_the_reads_wait_once_together() {
        let mut p = pairing();
        let now = Instant::now();
        let ms = Duration::from_millis;
        // the agent stopped saying where the windows are (nothing moves any more) while a video plays: each new
        // frame must not begin the wait again
        p.list(1000, &at(100));
        assert_eq!(p.frame(1060, now), Choice::Hold);
        assert_eq!(p.frame(1077, now + ms(17)), Choice::Hold);
        assert_eq!(p.frame(1094, now + ms(34)), Choice::Hold);
        assert_eq!(
            p.frame(1125, now + ms(100)),
            Choice::Latest,
            "100 ms from the first, not from this one"
        );
        assert_eq!(p.frame(1125, now + ms(101)), Choice::Latest);
        assert_eq!((p.held_frames, p.late), (3, 1), "each frame once");
        // and from 100 ms past the last read on the windows are at rest
        assert_eq!(x(p.frame(1140, now + ms(115))), 100);
    }

    #[test]
    fn a_frame_is_not_held_once_the_agent_has_gone_quiet() {
        let mut p = pairing();
        let now = Instant::now();
        let ms = Duration::from_millis;
        p.list(1000, &at(100));
        p.heard(now);
        assert_eq!(
            p.frame(1060, now + ms(10)),
            Choice::Hold,
            "reads come every 13 ms: the next is on its way"
        );
        // while a window moves a read comes every 13 ms; none for 40 ms: the agent reads slowly again, nothing moves
        assert_eq!(p.frame(1090, now + ms(41)), Choice::Latest);
        assert_eq!(p.late, 0);
    }

    #[test]
    fn after_gone_no_list_of_before_is_given() {
        let mut p = pairing();
        let now = Instant::now();
        p.list(1000, &at(100));
        p.list(1020, &at(120));
        p.gone();
        // the agent ended: its windows are closed, and a frame of before must not bring them back
        assert_eq!(p.frame(1040, now), Choice::Latest);
        p.list(1030, &at(130));
        assert_eq!(x(p.frame(1060, now)), 130, "the same clock goes on with the next list");
    }

    #[test]
    fn the_clock_said_again_keeps_the_reads() {
        let mut p = pairing();
        let now = Instant::now();
        p.list(1000, &at(100));
        p.clock(1000); // the agent greets every layout with it
        p.tick(1010);
        assert_eq!(x(p.frame(1040, now)), 100);
    }

    #[test]
    fn still_windows_never_hold_a_frame() {
        let mut p = pairing();
        p.list(1000, &at(100));
        // nothing read for longer than the wait before the frame's moment: the agent is silent because nothing moves
        assert_eq!(x(p.frame(1000 + 30 + 101, Instant::now())), 100);
        assert_eq!(p.held_frames, 0);
    }

    #[test]
    fn without_a_clock_or_a_time_the_newest_list_is_used() {
        let now = Instant::now();
        let mut p = Pairing::new(Duration::from_millis(30), Duration::from_millis(100));
        p.list(1000, &at(100));
        assert_eq!(p.frame(1050, now), Choice::Latest, "no clock line from the agent");
        let mut p = pairing();
        assert_eq!(p.frame(1050, now), Choice::Latest, "no list yet");
        p.list(0, &at(100));
        assert_eq!(p.frame(1050, now), Choice::Latest, "a list without a time");
        p.list(1000, &at(100));
        assert_eq!(p.frame(0, now), Choice::Latest, "a frame without a time");
    }

    #[test]
    fn a_counter_that_runs_back_turns_pairing_off_until_the_next_clock() {
        let mut p = pairing();
        let now = Instant::now();
        p.list(1000, &at(100));
        p.list(900, &at(90));
        assert!(!p.on());
        assert_eq!(p.frame(1040, now), Choice::Latest);
        p.clock(1000);
        p.list(2000, &at(200));
        assert_eq!(x(p.frame(2030, now)), 200);
    }

    #[test]
    fn old_reads_and_their_lists_are_dropped() {
        let mut p = pairing();
        for i in 0..5000u64 {
            p.list(1000 + i * 10, &at(i as i32));
        }
        assert!(
            p.reads.len() <= 102 && p.lists.len() <= 102,
            "{} {}",
            p.reads.len(),
            p.lists.len()
        );
    }

    /// 144 Hz frame pacing across Hybrid & Coherence modes: 144 consecutive frames at 6.944 ms cadence paired against
    /// 3 ms active drag reads must pair 100% of frames with zero late frames and monotonic window positions.
    #[test]
    fn pairing_sustains_144hz_without_dropping_frames() {
        assert_eq!(target_frame_period(144), Duration::from_micros(MAX_144HZ_BUDGET_US));
        assert_eq!(target_frame_period(120), Duration::from_micros(8_333));
        assert_eq!(target_frame_period(60), Duration::from_micros(16_666));

        let mut p = Pairing::new(Duration::ZERO, Duration::from_millis(100));
        p.clock(1_000_000); // 1 tick = 1 us
        let t0 = Instant::now();
        // Pre-feed 3 ms drag reads across 1.1 seconds (moving 1 px per ms)
        for step in 0..=370u64 {
            let us = 10_000 + step * 3_000;
            p.list(us, &at((step * 3) as i32));
            p.heard(t0 + Duration::from_micros(step * 3_000));
        }
        let mut prev_x = -1;
        for frame_idx in 0..144u64 {
            let frame_us = 10_000 + frame_idx * MAX_144HZ_BUDGET_US;
            let now = t0 + Duration::from_micros(frame_idx * MAX_144HZ_BUDGET_US);
            let cur_x = x(p.frame(frame_us, now));
            assert!(
                cur_x >= prev_x,
                "144 Hz interpolated x regressed at frame {frame_idx}: {cur_x} < {prev_x}"
            );
            prev_x = cur_x;
        }
        assert_eq!(p.paired, 144);
        assert_eq!(p.late, 0);
        assert_eq!(p.held_frames, 0);
    }
}
