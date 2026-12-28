// SPDX-License-Identifier: GPL-2.0-only
//! The agent's socket: any number of clients (the presenter through `--ctl`, a test), each read on a thread of its own;
//! the platform's work stays on the caller's thread (macOS wants CoreGraphics and AX on the main thread, whose run
//! loop `pump` turns).
use crate::agent::{Agent, Platform};
use beringia_displays::proto::{format, Msg, Reader};
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// The trace's switch: the file at the agent's start.
pub const TRACE_FILE: &str = "/var/tmp/beringia-displays.trace";
static TRACE: AtomicBool = AtomicBool::new(false);

/// Seconds since the epoch, to the millisecond, for the trace.
fn now() -> String {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}.{:03}", d.as_secs(), d.subsec_millis())
}

fn trace(what: &str) {
    if TRACE.load(Ordering::Relaxed) {
        eprintln!("beringia-displays-agent: {} {what}", now());
    }
}

enum Ev {
    New(u64, UnixStream),
    Msg(Msg),
    Bad(u64, String),
    Closed(u64),
}

pub struct Server {
    rx: Receiver<Ev>,
    pending: VecDeque<Ev>,
    clients: HashMap<u64, UnixStream>,
    /// what happened to the clients, for the log
    notes: Vec<String>,
    /// a client sent a message that may move a window ([`stirs`]) since [`Server::take_stirred`]
    stirred: bool,
}

/// Coalesce bursty idempotent messages in `queue` without reordering clicks or actions:
/// - Consecutive `Msg::Pointer` with identical `buttons` collapse to the newest `(x, y)` (so a 1000 Hz mouse
///   moving during a display resize never creates a 5-10 s `CGEventPost` backlog).
/// - Consecutive `Msg::Resize` or `Msg::Layout` collapse to the newest one.
fn push_coalesced(queue: &mut VecDeque<Ev>, ev: Ev) {
    if let (Some(Ev::Msg(prev)), Ev::Msg(next)) = (queue.back_mut(), &ev) {
        let replace = match (prev, next) {
            (Msg::Pointer { buttons: b1, .. }, Msg::Pointer { buttons: b2, .. }) => b1 == b2,
            (Msg::Resize { .. }, Msg::Resize { .. }) => true,
            (Msg::Layout { .. }, Msg::Layout { .. }) => true,
            _ => false,
        };
        if replace {
            *queue.back_mut().unwrap() = ev;
            return;
        }
    }
    queue.push_back(ev);
}

/// Whether the presenter's message may move, reorder or remove a window: a button held on one (a drag begins with
/// it), a move, a carry, a raise, a close, a minimize. The windows are then read at once and at every turn
/// ([`Pace::stir`]), so that the list keeps up with the picture from the first frame of the move: with the read 100 ms
/// off, the first frames of a move were cut where the window had been (run 20261219-011553).
pub fn stirs(m: &Msg) -> bool {
    match m {
        Msg::Pointer { buttons, .. } => *buttons != 0,
        Msg::Move { .. } | Msg::Carry { .. } | Msg::Raise(_) | Msg::Close(_) | Msg::Minimize(_) => true,
        _ => false,
    }
}

fn read_client(id: u64, s: UnixStream, tx: Sender<Ev>) {
    let mut r = Reader::new();
    for line in BufReader::new(s).lines() {
        let Ok(line) = line else { break };
        trace(&format!("client {id} sent: {line}"));
        let ev = match r.push(&line) {
            Ok(Some(m)) => Ev::Msg(m),
            Ok(None) => continue,
            Err(e) => Ev::Bad(id, e.to_string()),
        };
        if tx.send(ev).is_err() {
            return;
        }
    }
    let _ = tx.send(Ev::Closed(id));
}

/// Listen on `path` (a stale socket is replaced), owner only.
pub fn listen(path: &Path) -> io::Result<Server> {
    TRACE.store(Path::new(TRACE_FILE).exists(), Ordering::Relaxed);
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let (tx, rx) = channel();
    thread::spawn(move || {
        for (id, s) in l.incoming().flatten().enumerate() {
            let id = id as u64;
            let Ok(r) = s.try_clone() else { continue };
            let t = tx.clone();
            thread::spawn(move || read_client(id, r, t));
            if tx.send(Ev::New(id, s)).is_err() {
                return;
            }
        }
    });
    Ok(Server {
        rx,
        pending: VecDeque::new(),
        clients: HashMap::new(),
        notes: Vec::new(),
        stirred: false,
    })
}

impl Server {
    fn send(&mut self, id: u64, m: &Msg) {
        let text = format(m);
        if let Some(s) = self.clients.get_mut(&id) {
            if let Err(e) = s.write_all(text.as_bytes()) {
                self.notes.push(format!("client {id}: write: {e}"));
                self.clients.remove(&id);
            }
        }
    }

    pub fn broadcast(&mut self, m: &Msg) {
        let ids: Vec<u64> = self.clients.keys().copied().collect();
        for id in ids {
            self.send(id, m);
        }
    }

    /// Whether a client's message since the last call may have moved a window.
    pub fn take_stirred(&mut self) -> bool {
        std::mem::take(&mut self.stirred)
    }

    /// Whether there are still queued client events waiting for the next turn.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    fn drain_rx(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            push_coalesced(&mut self.pending, ev);
        }
    }

    /// What the clients sent since the last call, for at most [`Pace::QUICK`] (the rest at the next call: messages
    /// that take long, one after another, must not keep the loop from reading the windows); problems for the log.
    pub fn step<P: Platform>(&mut self, agent: &mut Agent<P>, log: &mut impl FnMut(&str)) {
        self.drain_rx();
        let begun = Instant::now();
        while begun.elapsed() < Pace::QUICK {
            let Some(ev) = self.pending.pop_front() else { break };
            match ev {
                Ev::New(id, s) => {
                    log(&format!("client {id}: in"));
                    self.clients.insert(id, s);
                    for m in agent.hello() {
                        self.send(id, &m);
                    }
                }
                Ev::Msg(m) => {
                    trace(&format!("handling {}", format(&m).trim_end()));
                    self.stirred |= stirs(&m);
                    for r in agent.handle(m) {
                        self.broadcast(&r);
                    }
                }
                Ev::Bad(id, e) => log(&format!("client {id}: {e}")),
                Ev::Closed(id) => {
                    log(&format!("client {id}: out"));
                    if let Some(s) = self.clients.remove(&id) {
                        let _ = s.shutdown(std::net::Shutdown::Both);
                    }
                    if self.clients.is_empty() {
                        agent.on_idle();
                    }
                }
            }
            for e in agent.errors.drain(..).chain(self.notes.drain(..)) {
                log(&e);
            }
            self.drain_rx();
        }
    }
}

/// When the windows are read: every `every` while nothing moves, and at every turn of the loop ([`Pace::QUICK`]) from a
/// read that found them changed until [`Pace::HOLD`] after the last such read. A window that is dragged moves in every
/// frame of the display's picture; the presenter puts its piece's Windows window where the last list says the window
/// is, so with a list 100 ms old that window moves in ten jumps a second. With this it moves in steps a frame apart
/// (the piece can still be off its picture by a frame: docs/research/2026-12-18-drag-shake.md).
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    every: Duration,
    polled: Instant,
    changed: Option<Instant>,
}

impl Pace {
    pub const QUICK: Duration = Duration::from_millis(3);
    pub const HOLD: Duration = Duration::from_millis(500);
    const IDLE: Duration = Duration::from_millis(20);

    pub fn new(every: Duration, now: Instant) -> Pace {
        Pace {
            every,
            polled: now,
            changed: None,
        }
    }

    fn moving(&self, now: Instant) -> bool {
        self.changed.is_some_and(|c| now.duration_since(c) < Self::HOLD)
    }

    /// How long the loop turns the run loop before it looks again.
    pub fn pump(&self, now: Instant) -> Duration {
        if self.moving(now) {
            Self::QUICK
        } else {
            Self::IDLE
        }
    }

    /// Whether the windows are read now.
    pub fn due(&self, now: Instant) -> bool {
        self.moving(now) || now.duration_since(self.polled) >= self.every
    }

    /// The presenter did something at `now` that may move a window: quick reads from now, as after a changed read.
    pub fn stir(&mut self, now: Instant) {
        self.changed = Some(now);
    }

    /// The windows were read at `now`; `changed`: the list was another than the last one sent.
    pub fn polled(&mut self, now: Instant, changed: bool) {
        self.polled = now;
        if changed {
            self.changed = Some(now);
        }
    }
}

/// One read of the windows: what to tell the clients, and whether anything changed. While the windows move
/// (`moving`), a read that found display 2's as they were says so with its time (`tick`): the presenter then knows
/// the last list still held at that time.
pub fn read<P: Platform>(agent: &mut Agent<P>, moving: bool) -> (Vec<Msg>, bool) {
    let (d2, d1) = (agent.poll(), agent.poll_display1());
    let changed = d2.is_some() || d1.is_some();
    let mut out = Vec::new();
    if d2.is_none() && agent.read != 0 && moving {
        out.push(Msg::Tick { time: agent.read });
    }
    if let Some(Msg::Windows { ref list, .. }) = d2 {
        out.extend(agent.take_missing_icons(list));
    }
    out.extend(d2.into_iter().chain(d1));
    (out, changed)
}

/// Serve until `stop`: `pump` turns the platform's run loop for up to the time given; display 2's windows are read
/// every `every`; at the end every client gets `gone`.
pub fn run<P: Platform>(
    srv: &mut Server,
    agent: &mut Agent<P>,
    stop: &AtomicBool,
    every: Duration,
    mut pump: impl FnMut(Duration),
    mut log: impl FnMut(&str),
) {
    let mut pace = Pace::new(every, Instant::now());
    let mut last_clip = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        let wait = if srv.has_pending() {
            Pace::QUICK
        } else {
            pace.pump(Instant::now())
        };
        pump(wait);
        srv.step(agent, &mut log);
        let now = Instant::now();
        if srv.take_stirred() {
            pace.stir(now);
        }
        if pace.due(now) {
            let (out, changed) = read(agent, pace.moving(now));
            for m in &out {
                srv.broadcast(m);
            }
            pace.polled(now, changed);
        }
        if !srv.clients.is_empty() && now.duration_since(last_clip) >= Duration::from_millis(250) {
            last_clip = now;
            agent.p.enforce_ime_lock();
            if let Some(cm) = agent.p.poll_clipboard() {
                srv.broadcast(&cm);
            }
        }
    }
    srv.broadcast(&Msg::Gone);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{layout, textedit, Fake};
    use std::sync::Arc;

    #[test]
    fn the_windows_are_read_at_every_turn_while_they_move_and_slowly_again_after() {
        let ms = Duration::from_millis;
        let t0 = Instant::now();
        let mut p = Pace::new(ms(100), t0);
        // nothing moves: a read every 100 ms, the loop turns every 20 ms
        assert!(!p.due(t0 + ms(50)));
        assert_eq!(p.pump(t0 + ms(50)), ms(20));
        assert!(p.due(t0 + ms(100)));
        p.polled(t0 + ms(100), false);
        assert!(!p.due(t0 + ms(150)));
        // a read finds the list changed: from then on a read at every turn, and the turns are short
        p.polled(t0 + ms(200), true);
        assert!(p.due(t0 + ms(208)));
        assert_eq!(p.pump(t0 + ms(208)), Pace::QUICK);
        // each changed read holds the pace; reads that find nothing new do not
        p.polled(t0 + ms(400), true);
        p.polled(t0 + ms(600), false);
        assert!(p.due(t0 + ms(880)));
        // 500 ms after the last change: slow again
        p.polled(t0 + ms(900), false);
        assert!(!p.due(t0 + ms(950)));
        assert_eq!(p.pump(t0 + ms(950)), ms(20));
        assert!(p.due(t0 + ms(1000)));
    }

    #[test]
    fn a_press_or_a_move_from_the_presenter_starts_the_quick_reads_before_a_window_has_moved() {
        let ms = Duration::from_millis;
        let t0 = Instant::now();
        let mut p = Pace::new(ms(100), t0);
        p.polled(t0 + ms(100), false);
        // the button goes down on a window: the next read is at once, not up to 100 ms on, and the reads that find
        // the windows still say so (the presenter then knows what a frame composed now shows)
        p.stir(t0 + ms(110));
        assert!(p.due(t0 + ms(111)));
        assert_eq!(p.pump(t0 + ms(111)), Pace::QUICK);
        assert!(p.due(t0 + ms(600)));
        p.polled(t0 + ms(605), false);
        assert!(!p.due(t0 + ms(611)), "500 ms after the last one: slow again");

        let pointer = |buttons| Msg::Pointer {
            x: 1.0,
            y: 1.0,
            buttons,
        };
        assert!(stirs(&pointer(1)) && stirs(&pointer(4)));
        assert!(!stirs(&pointer(0)), "the pointer over a window moves nothing");
        assert!(stirs(&Msg::Move { wid: 7, x: 1.0, y: 1.0 }));
        assert!(stirs(&Msg::Carry { x: 1.0, y: 1.0 }));
        assert!(stirs(&Msg::Raise(7)) && stirs(&Msg::Close(7)) && stirs(&Msg::Minimize(7)));
        assert!(!stirs(&Msg::Scroll { dx: 0, dy: 1 }) && !stirs(&Msg::Menubar(true)) && !stirs(&layout()));
    }

    #[test]
    fn a_message_that_may_move_a_window_is_noted_for_the_pace() {
        let dir = std::env::temp_dir().join(format!("beringia-displays-stir-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let mut srv = listen(&path).unwrap();
        let mut a = Agent::new(Fake {
            wins: vec![textedit(1500.0)],
            ..Default::default()
        });
        let mut c = UnixStream::connect(&path).unwrap();
        let until = |srv: &mut Server, a: &mut Agent<Fake>, what: &dyn Fn(&mut Server, &Agent<Fake>) -> bool| {
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                srv.step(a, &mut |_| {});
                if what(srv, a) {
                    return true;
                }
                if Instant::now() > end {
                    return false;
                }
                thread::sleep(Duration::from_millis(2));
            }
        };
        c.write_all(format(&layout()).as_bytes()).unwrap();
        assert!(until(&mut srv, &mut a, &|_, a| a.arranged()));
        assert!(!srv.take_stirred(), "a layout moves no window");
        c.write_all(
            format(&Msg::Pointer {
                x: 1.0,
                y: 1.0,
                buttons: 1,
            })
            .as_bytes(),
        )
        .unwrap();
        assert!(until(&mut srv, &mut a, &|srv, _| srv.take_stirred()));
        assert!(!srv.take_stirred(), "once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_of_slow_messages_does_not_keep_the_windows_from_being_read() {
        let dir = std::env::temp_dir().join(format!("beringia-displays-slow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let mut srv = listen(&path).unwrap();
        let mut a = Agent::new(Fake {
            wins: vec![textedit(1500.0)],
            slow: Duration::from_millis(10),
            ..Default::default()
        });
        let mut c = UnixStream::connect(&path).unwrap();
        c.write_all(format(&layout()).as_bytes()).unwrap();
        for i in 0..12 {
            let m = Msg::Move {
                wid: 37,
                x: 1500.0 + i as f64,
                y: 300.0,
            };
            c.write_all(format(&m).as_bytes()).unwrap();
        }
        thread::sleep(Duration::from_millis(300));
        // twelve moves of 10 ms each are waiting: a turn takes a few and goes back to the loop, where the windows
        // are read (the agent read nothing for 700 ms while a scripted move's messages queued, run 20261219-012321)
        srv.step(&mut a, &mut |_| {});
        assert!((1..12).contains(&a.p.acts.len()), "{}", a.p.acts.len());
        for _ in 0..12 {
            srv.step(&mut a, &mut |_| {});
        }
        assert_eq!(a.p.acts.len(), 12, "none is lost");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_read_that_finds_the_windows_as_they_were_says_so_while_they_move() {
        let mut a = Agent::new(Fake {
            wins: vec![textedit(1500.0)],
            ..Default::default()
        });
        a.handle(layout());
        assert_eq!(read(&mut a, false), (vec![], false), "at rest: nothing is sent");
        assert_eq!(read(&mut a, true), (vec![Msg::Tick { time: 30 }], false));
        a.p.wins = vec![textedit(1600.0)];
        let (out, changed) = read(&mut a, true);
        assert!(changed && matches!(out[..], [Msg::Windows { time: 40, .. }]), "{out:?}");
    }

    #[test]
    fn a_client_gets_display_2_its_windows_and_gone_at_the_end() {
        let dir = std::env::temp_dir().join(format!("beringia-displays-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let mut srv = listen(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let t = thread::spawn(move || {
            let mut a = Agent::new(Fake {
                wins: vec![textedit(1500.0)],
                ..Default::default()
            });
            run(&mut srv, &mut a, &st, Duration::from_millis(30), thread::sleep, |_| {});
        });
        let mut c = UnixStream::connect(&path).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(format(&layout()).as_bytes()).unwrap();
        let mut lines = BufReader::new(c.try_clone().unwrap()).lines();
        assert_eq!(lines.next().unwrap().unwrap(), "display 2560 1440 1280 0 4128833");
        assert_eq!(lines.next().unwrap().unwrap(), "windows 1 1 10");
        assert_eq!(lines.next().unwrap().unwrap(), "w 37 527 0 220 300 603 505 0 Untitled");
        stop.store(true, Ordering::SeqCst);
        assert_eq!(lines.next().unwrap().unwrap(), "gone");
        t.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn large_clipboard_payload_survives_server_and_ctl_relay() {
        // Guardrail: multi-kilobyte UTF-8 clipboard text (>1 KiB, e.g. crash reports) must survive
        // Server::broadcast -> Unix socket -> ctl::run -> proto::Reader intact.
        let big_text = "WindowServer 报告 100%\nline with spaces\tand tabs\n".repeat(1200);
        assert!(big_text.len() > 50 * 1024);
        let expected = big_text.clone();

        let dir = std::env::temp_dir().join(format!("beringia-displays-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let mut srv = listen(&path).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let srv_thread = thread::spawn(move || {
            let mut a = Agent::new(Fake {
                pending_clip: Some(Msg::ClipText(big_text)),
                ..Default::default()
            });
            run(&mut srv, &mut a, &st, Duration::from_millis(20), thread::sleep, |_| {});
        });

        let p2 = path.clone();
        let stop2 = stop.clone();
        let mut out = Vec::new();
        // Keep ctl's stdin open until stop2 triggers (empty() closes write-half immediately, causing Server to drop the client).
        struct HoldOpen(Arc<AtomicBool>);
        impl std::io::Read for HoldOpen {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                while !self.0.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(10));
                }
                Ok(0)
            }
        }
        let stopper = thread::spawn(move || {
            thread::sleep(Duration::from_millis(450));
            stop2.store(true, Ordering::SeqCst);
        });
        crate::ctl::run(&p2, HoldOpen(stop.clone()), &mut out).unwrap();
        stopper.join().unwrap();
        srv_thread.join().unwrap();

        let wire = String::from_utf8(out).unwrap();
        let mut r = Reader::new();
        let msgs: Vec<Msg> = wire.lines().filter_map(|l| r.push(l).unwrap()).collect();
        assert!(
            msgs.iter().any(|m| m == &Msg::ClipText(expected.clone())),
            "expected >50 KiB ClipText in {msgs:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mac_cfstring_reader_never_uses_fixed_1024_byte_stack_buffer() {
        // Guardrail against the v1.1.1 bug where mac.rs::string() used `[0 as c_char; 1024]`,
        // silently dropping all clipboard text >= 1 KiB and all PNG images >= 768 B.
        let src = include_str!("mac.rs");
        assert!(
            !src.contains("[0 as c_char; 1024]"),
            "mac.rs must dynamically size CFString UTF-8 buffers (CFStringGetBytes)"
        );
        assert!(
            src.contains("CFStringGetBytes"),
            "mac.rs must use CFStringGetBytes for arbitrary-length clipboard strings"
        );
    }

    #[test]
    fn pointer_bursts_coalesce_without_dropping_clicks_or_drags() {
        let mut q = VecDeque::new();
        // 500 hover moves (buttons=0) collapse to the latest coordinate
        for i in 0..500 {
            push_coalesced(
                &mut q,
                Ev::Msg(Msg::Pointer {
                    x: i as f64,
                    y: 10.0,
                    buttons: 0,
                }),
            );
        }
        // Left press (buttons=1), 100 drag moves (buttons=1), then release (buttons=0)
        for i in 0..100 {
            push_coalesced(
                &mut q,
                Ev::Msg(Msg::Pointer {
                    x: 500.0 + i as f64,
                    y: 20.0,
                    buttons: 1,
                }),
            );
        }
        push_coalesced(
            &mut q,
            Ev::Msg(Msg::Pointer {
                x: 600.0,
                y: 20.0,
                buttons: 0,
            }),
        );
        // Multiple resizes collapse to the latest one
        push_coalesced(&mut q, Ev::Msg(Msg::Resize { w: 1280, h: 800 }));
        push_coalesced(&mut q, Ev::Msg(Msg::Resize { w: 2048, h: 1076 }));

        assert_eq!(q.len(), 4);
        assert!(matches!(
            q[0],
            Ev::Msg(Msg::Pointer {
                x,
                y: 10.0,
                buttons: 0
            }) if (x - 499.0).abs() < 0.01
        ));
        assert!(matches!(
            q[1],
            Ev::Msg(Msg::Pointer {
                x,
                y: 20.0,
                buttons: 1
            }) if (x - 599.0).abs() < 0.01
        ));
        assert!(matches!(
            q[2],
            Ev::Msg(Msg::Pointer {
                x: 600.0,
                y: 20.0,
                buttons: 0
            })
        ));
        assert!(matches!(q[3], Ev::Msg(Msg::Resize { w: 2048, h: 1076 })));
    }
}
