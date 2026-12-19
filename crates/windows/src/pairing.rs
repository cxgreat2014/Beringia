// SPDX-License-Identifier: GPL-2.0-only
//! Which of the agent's window lists a frame of display 2 is cut with. The list and the frame come by two roads, and
//! the newest list is ahead of the frame the presenter holds: the frame was composed `delay` before the time gpud
//! stamped it with, and its windows are where the agent read them at that moment, not where it reads them now. Both
//! carry the machine's time-stamp counter (the agent just before it reads the windows; gpud when it is told of the
//! frame), so the list for a frame is the one whose read is nearest the frame's time less the delay; and since the
//! agent reads less often than frames are composed (every 13 ms against a read's 5 to 20, run 20261219-010418), a
//! window that only moved between the two reads around that moment is put between its two places. Nothing here
//! depends on Windows (docs/research/2026-12-18-drag-shake.md).
use beringia_displays::proto::Win;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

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
    /// the frame held now (its time) and since when
    held: Option<(u64, Instant)>,
    /// the list made for the last frame that fell between two reads
    mix: Vec<Win>,
    /// the last frame counted in `paired`
    counted: u64,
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

    pub fn new(delay: Duration, wait: Duration) -> Pairing {
        Pairing {
            delay,
            wait,
            hz: 0,
            lists: VecDeque::new(),
            reads: VecDeque::new(),
            next: 0,
            off: false,
            held: None,
            mix: Vec::new(),
            counted: 0,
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
        self.hz = hz;
        self.off = false;
        self.lists.clear();
        self.reads.clear();
        self.held = None;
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

    /// The list for the frame gpud stamped `time`, asked at `now` (the same frame may be asked for again while it is
    /// held).
    pub fn frame(&mut self, time: u64, now: Instant) -> Choice<'_> {
        if time == 0 || !self.on() || self.reads.is_empty() {
            return Choice::Latest;
        }
        let at = time.saturating_sub(self.ticks(self.delay));
        let newest = self.reads[self.reads.len() - 1];
        // the windows at rest: the agent says nothing between its lists, and the last one holds
        let resting = at > newest.time + self.ticks(self.wait);
        if at > newest.time && !resting {
            return match self.held {
                Some((t, since)) if t == time && now.duration_since(since) >= self.wait => {
                    self.held = None;
                    self.late += 1;
                    Choice::Latest
                }
                Some((t, _)) if t == time => Choice::Hold,
                _ => {
                    self.held = Some((time, now));
                    self.held_frames += 1;
                    Choice::Hold
                }
            };
        }
        self.held = None;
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
                            let same =
                                |l: &[Win]| l.iter().find(|o| o.wid == w.wid && (o.w, o.h) == (w.w, w.h)).cloned();
                            match (same(la), same(lb)) {
                                (Some(p), Some(q)) => Win {
                                    x: part(p.x, q.x),
                                    y: part(p.y, q.y),
                                    ..w.clone()
                                },
                                _ => w.clone(),
                            }
                        })
                        .collect::<Vec<Win>>()
                })
            }
            _ => None,
        };
        if self.counted != time {
            self.counted = time;
            self.paired += 1;
        }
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
        let mut b = at(120);
        b[0].w = 140;
        b.push(Win {
            wid: 8,
            ..at(500)[0].clone()
        });
        p.list(1000, &at(100));
        p.list(1020, &b);
        assert_eq!(x(p.frame(1035, now)), 100, "resized between the reads: not a move");
        match p.frame(1046, now) {
            Choice::Use(l) => assert_eq!((l.len(), l[0].x, l[0].w, l[1].x), (2, 120, 140, 500)),
            other => panic!("{other:?}"),
        }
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
}
