// SPDX-License-Identifier: GPL-2.0-or-later
//! Blocking reads and writes of a stage 1 ring for Linux user space: beringia-gpud on the host's side and the loopback
//! client on the guest's. A side spins for spin_ns when it runs out of work, then sleeps on an eventfd that the other
//! side's doorbell makes readable (on the host's side: /dev/beringia-gpu's BERINGIA_GPU_IOC_EVENTFD, or the loopback
//! device's; on the guest's: the loopback device). Up to two threads sleep at once (one reading, one writing, each
//! holding its own half); whichever sleeps first polls the eventfd and wakes the other on every doorbell.
use crate::ring::{Ring, Rx, Tx, WAIT_DATA, WAIT_SPACE};
use beringia_abi::{BERINGIA_GPU_DEAD, BERINGIA_GPU_OPEN_STATE};
use std::io;
use std::os::fd::RawFd;
use std::sync::atomic::{fence, AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Instant;

/// Which side of the ring this is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Guest,
    Host,
}

/// Rings the other side: 0, or negative when the device says the ring is dead.
pub type Kick = Box<dyn Fn() -> i32 + Send + Sync>;

#[derive(Default)]
struct Counters {
    kicks: AtomicU64,
    sleeps: AtomicU64,
    room_sleeps: AtomicU64,
    data_sleeps: AtomicU64,
    wakeups: AtomicU64,
    idle_wakeups: AtomicU64,
    bytes_in: AtomicU64,
    bytes_out: AtomicU64,
}

pub struct RingIo {
    ring: Ring,
    side: Side,
    bell: RawFd,          // eventfd: readable after the other side rang
    watch: Option<RawFd>, // an fd whose hang-up means the other side is gone (the loopback device)
    kick: Kick,
    spin_ns: AtomicU64,
    gone: AtomicBool, // the ring was found closed, dead or broken: every call fails from now on
    broken: AtomicBool,
    rx: Mutex<Rx>,
    tx: Mutex<Tx>,
    bell_owner: Mutex<bool>,
    bell_cv: Condvar,
    n: Counters,
}

// SAFETY: the Ring's raw pointers are into the shared mapping, which the caller of new() keeps mapped; it is reached
// through atomics, and the byte rings only by the thread that holds rx (reading) or tx (writing).
unsafe impl Send for RingIo {}
unsafe impl Sync for RingIo {}

/// The spin time from BERINGIA_GPU_SPIN_US (default 50 us), read as strtoull reads it.
pub fn spin_ns_from_env() -> u64 {
    match std::env::var("BERINGIA_GPU_SPIN_US") {
        Ok(e) if !e.is_empty() => {
            let digits: String = e.trim_start().chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u64>().unwrap_or(0) * 1000
        }
        _ => 50_000,
    }
}

impl RingIo {
    /// Attaches to the ring mapped at `base`; None if its header is not T1's.
    ///
    /// # Safety
    /// `base` maps `ring_size` bytes shared with the other side for the RingIo's life; `bell` (and `watch`) stay open.
    pub unsafe fn new(
        base: *mut u8,
        ring_size: u64,
        side: Side,
        bell: RawFd,
        watch: Option<RawFd>,
        kick: Kick,
    ) -> Option<RingIo> {
        let (ring, rx, tx) = Ring::attach(base, ring_size, side == Side::Guest)?;
        Some(RingIo {
            ring,
            side,
            bell,
            watch,
            kick,
            spin_ns: AtomicU64::new(spin_ns_from_env()),
            gone: AtomicBool::new(false),
            broken: AtomicBool::new(false),
            rx: Mutex::new(rx),
            tx: Mutex::new(tx),
            bell_owner: Mutex::new(false),
            bell_cv: Condvar::new(),
            n: Counters::default(),
        })
    }

    pub fn set_spin_ns(&self, ns: u64) {
        self.spin_ns.store(ns, Ordering::Relaxed);
    }

    /// How many times a reader slept for data (the serving loop's busy periods end there).
    pub fn data_sleeps(&self) -> u64 {
        self.n.data_sleeps.load(Ordering::Relaxed)
    }

    /// The ring was found closed, dead or broken.
    pub fn gone(&self) -> bool {
        self.gone.load(Ordering::Acquire)
    }

    /// The ring's state word.
    pub fn state(&self) -> u32 {
        self.ring.state()
    }

    fn wake_own(&self) {
        let one = 1u64;
        // SAFETY: an 8-byte write to the eventfd
        let r = unsafe { libc::write(self.bell, &one as *const u64 as *const libc::c_void, 8) };
        if r < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EAGAIN) {
            eprintln!("ring: waking the sleepers: {}", io::Error::last_os_error());
        }
    }

    /// Marks the ring unusable (and, on the host's side, DEAD: T1 makes a broken ring the host's to mark) and wakes the
    /// sleepers.
    pub fn fail(&self, why: Option<&str>) {
        if let Some(why) = why {
            if !self.gone() {
                eprintln!("[{}] ring: {why}", std::process::id());
            }
        }
        self.gone.store(true, Ordering::Release);
        if self.side == Side::Host {
            self.ring.set_state(BERINGIA_GPU_DEAD);
            fence(Ordering::SeqCst);
            (self.kick)();
        }
        self.wake_own();
    }

    /// Whether the ring may still be used: open, not broken, not found gone.
    fn usable(&self) -> bool {
        if self.gone() {
            return false;
        }
        if self.broken.load(Ordering::Relaxed) {
            self.fail(Some("the other side's counter is out of range: the ring is broken"));
            return false;
        }
        if self.ring.state() != BERINGIA_GPU_OPEN_STATE {
            self.gone.store(true, Ordering::Release);
            self.wake_own();
            return false;
        }
        true
    }

    fn do_kick(&self) {
        self.n.kicks.fetch_add(1, Ordering::Relaxed);
        if (self.kick)() < 0 {
            // the device says the ring is dead
            self.gone.store(true, Ordering::Release);
            self.wake_own();
        }
    }

    /// `pos`: the caller's in_pos (WAIT_DATA) or out_pos (WAIT_SPACE).
    fn ready(&self, what: u32, pos: u64) -> bool {
        if what == WAIT_DATA {
            self.ring.peek_data(pos)
        } else {
            self.ring.peek_room(pos)
        }
    }

    /// Spins for spin_ns: true as soon as there is something to do (or the ring changed state).
    fn spin(&self, what: u32, pos: u64) -> bool {
        let ns = self.spin_ns.load(Ordering::Relaxed);
        if ns == 0 {
            return false;
        }
        let t0 = Instant::now();
        loop {
            for _ in 0..64 {
                if self.ready(what, pos) {
                    return true;
                }
                std::hint::spin_loop();
            }
            if self.gone() || self.ring.state() != BERINGIA_GPU_OPEN_STATE {
                return true;
            }
            if t0.elapsed().as_nanos() as u64 >= ns {
                return false;
            }
        }
    }

    /// Sleeps until `what` is ready or the ring is unusable. The first sleeper polls the eventfd (and the watched fd)
    /// and wakes the other after each doorbell, so that neither misses one the other's poll took.
    fn sleep_for(&self, what: u32, pos: u64) {
        let mut owner = self.bell_owner.lock().unwrap();
        self.ring.sleep_begin(what);
        self.n.sleeps.fetch_add(1, Ordering::Relaxed);
        if what == WAIT_SPACE {
            // a writer that filled the ring: the other side has not taken what is there
            self.n.room_sleeps.fetch_add(1, Ordering::Relaxed);
        } else {
            self.n.data_sleeps.fetch_add(1, Ordering::Relaxed);
        }
        while self.usable() && !self.ready(what, pos) {
            if *owner {
                owner = self.bell_cv.wait(owner).unwrap();
                continue;
            }
            *owner = true;
            drop(owner);
            let mut pf = [
                libc::pollfd {
                    fd: self.bell,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: self.watch.unwrap_or(-1),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let nfds = if self.watch.is_some() { 2 } else { 1 };
            // SAFETY: pf holds nfds pollfds
            let n = unsafe { libc::poll(pf.as_mut_ptr(), nfds, -1) };
            if n > 0 && pf[0].revents != 0 {
                let mut v = 0u64;
                // SAFETY: an 8-byte read from the eventfd
                let r = unsafe { libc::read(self.bell, &mut v as *mut u64 as *mut libc::c_void, 8) };
                if r < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EAGAIN) {
                    eprintln!("ring: reading the doorbell: {}", io::Error::last_os_error());
                }
            }
            if n > 0 && self.watch.is_some() && pf[1].revents != 0 {
                // the loopback device hung up: its daemon is gone, which the host would mark on the ring
                if self.side == Side::Guest {
                    self.ring.set_state(BERINGIA_GPU_DEAD);
                }
                self.gone.store(true, Ordering::Release);
            }
            self.n.wakeups.fetch_add(1, Ordering::Relaxed);
            owner = self.bell_owner.lock().unwrap();
            *owner = false;
            self.bell_cv.notify_all();
            if !self.gone() && !self.ready(what, pos) {
                self.n.idle_wakeups.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.ring.sleep_end(what);
    }

    /// At least one byte of the message stream (at most buf.len()), waiting as long as it takes; 0 once the ring is
    /// closed, dead or broken.
    pub fn read(&self, buf: &mut [u8]) -> usize {
        let mut rx = self.rx.lock().unwrap();
        let mut got = 0;
        while self.usable() {
            let k = self.ring.read(&mut rx, buf, &self.broken);
            if self.ring.consumed(&mut rx) {
                self.do_kick();
            }
            if k != 0 {
                got = k;
                break;
            }
            if self.broken.load(Ordering::Relaxed) || self.spin(WAIT_DATA, rx.pos) {
                continue;
            }
            self.sleep_for(WAIT_DATA, rx.pos);
        }
        self.n.bytes_in.fetch_add(got as u64, Ordering::Relaxed);
        got
    }

    /// All of `buf`, waiting for room as long as it takes; published once the stream is between two messages (or the
    /// ring is full). Err (EPIPE) once the ring is closed, dead or broken.
    pub fn write(&self, buf: &[u8]) -> io::Result<usize> {
        let mut tx = self.tx.lock().unwrap();
        let mut done = 0;
        let mut ok = true;
        loop {
            if !self.usable() {
                ok = false;
                break;
            }
            done += self.ring.write(&mut tx, &buf[done..], &self.broken);
            if done == buf.len() && !tx.pad_pending() {
                break;
            }
            if self.broken.load(Ordering::Relaxed) {
                continue;
            }
            if self.ring.publish(&mut tx) {
                // full: what is there goes now, so that the other side can take it
                self.do_kick();
            }
            if self.spin(WAIT_SPACE, tx.pos) {
                continue;
            }
            self.sleep_for(WAIT_SPACE, tx.pos);
        }
        if ok && tx.boundary() && self.ring.publish(&mut tx) {
            self.do_kick();
        }
        if !ok {
            return Err(io::Error::from_raw_os_error(libc::EPIPE));
        }
        self.n.bytes_out.fetch_add(buf.len() as u64, Ordering::Relaxed);
        Ok(buf.len())
    }

    /// One line of counters, as the C gpud printed it.
    pub fn stats(&self) -> String {
        let l = |c: &AtomicU64| c.load(Ordering::Relaxed);
        format!(
            "ring {}: {} bytes in, {} out, {} doorbells rung, {} sleeps ({} for room), {} wake-ups ({} with nothing to do), spin {} us",
            if self.side == Side::Guest { "guest" } else { "host" },
            l(&self.n.bytes_in),
            l(&self.n.bytes_out),
            l(&self.n.kicks),
            l(&self.n.sleeps),
            l(&self.n.room_sleeps),
            l(&self.n.wakeups),
            l(&self.n.idle_wakeups),
            self.spin_ns.load(Ordering::Relaxed) / 1000
        )
    }
}
