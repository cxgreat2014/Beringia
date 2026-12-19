// SPDX-License-Identifier: GPL-2.0-only
//! beringia-relay against beringia-gpud's own viewer link v2 server (Link2Server): the test is gpud (it publishes the
//! desktop and window frames, takes the ACKs and the input) and the Windows reader (32-byte ACK/STOP records and 64-byte
//! input records on the relay's --control socket, the same records as on AF_VSOCK), and reads the VAIL v2 section file
//! the relay writes. The phases of the Python test of the C relay this one replaced (vail_relay2_test.py, removed in
//! the Rust migration's step 3), each have a test here; the instance lock and the input's way up are new.
use beringia_abi::{beringia_input_event, BERINGIA_INPUT_KEY, BERINGIA_INPUT_POINTER, BERINGIA_INPUT_SCROLL};
use beringia_gpud::display::link2::Link2Server;
use beringia_gpud::seqpacket::bytes;
use beringia_wire::{
    capture_frame_meta, vail2_control, vail2_global, vail2_input, vail2_surface, BGR_LINK2_FMT_BGRA, VAIL2_CONTROL_ACK,
    VAIL2_CONTROL_STOP, VAIL2_CTRL_INPUT, VAIL2_DATA_OFF, VAIL2_MAGIC, VAIL2_MAX_SURFACES, VAIL2_SURFACE_LIVE,
    VAIL2_SURFACE_OFF, VAIL2_VERSION,
};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SECTION_BYTES: u64 = 0x10000; // a header page and 60 KiB of slots: room for two small surfaces, not three
const A: u32 = 0x101;
const B: u32 = 0x202;
const C: u32 = 0x303;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("relay-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn meta(sid: u32, frame: u64, epoch: u64, w: u32, h: u32) -> capture_frame_meta {
    capture_frame_meta {
        surface_id: sid,
        window_id: 7000 + sid,
        window_x: sid as i32 % 100 - 20,
        window_y: 40,
        frame,
        epoch,
        display_time: 9000 + frame,
        width: w,
        height: h,
        stride: w * 4,
        format: BGR_LINK2_FMT_BGRA,
        ..Default::default()
    }
}

/// A frame's pixels: every byte depends on the surface, the frame and its place.
fn pixels(sid: u32, frame: u64, w: u32, h: u32) -> Vec<u8> {
    (0..(w * h * 4) as usize)
        .map(|i| (i as u64 * 7 + frame * 31 + sid as u64 * 13) as u8)
        .collect()
}

struct Relay {
    child: Child,
    out: Arc<Mutex<Vec<String>>>,
    err: Arc<Mutex<Vec<String>>>,
}

impl Relay {
    fn start(dir: &Path, section: &str, extra: &[&str]) -> Relay {
        let mut args: Vec<String> = vec![
            "--instance".into(),
            "0".into(),
            "--link".into(),
            dir.join("link.sock").to_string_lossy().into(),
            "--mount".into(),
            dir.to_string_lossy().into(),
            "--section".into(),
            section.into(),
            "--control".into(),
            dir.join(format!("{section}.ctl")).to_string_lossy().into(),
            "--section-bytes".into(),
            SECTION_BYTES.to_string(),
            "--connect-timeout".into(),
            "5".into(),
        ];
        args.extend(extra.iter().map(|s| s.to_string()));
        let mut child = Command::new(env!("CARGO_BIN_EXE_beringia-relay"))
            .args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = |r: Box<dyn std::io::Read + Send>| {
            let v = Arc::new(Mutex::new(Vec::new()));
            let w = v.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(r).lines().map_while(Result::ok) {
                    w.lock().unwrap().push(l);
                }
            });
            v
        };
        let out = lines(Box::new(child.stdout.take().unwrap()));
        let err = lines(Box::new(child.stderr.take().unwrap()));
        Relay { child, out, err }
    }

    fn line(&self, prefix: &str) -> Option<String> {
        self.out.lock().unwrap().iter().find(|l| l.starts_with(prefix)).cloned()
    }

    fn wait_line(&self, prefix: &str) -> String {
        let t0 = Instant::now();
        loop {
            if let Some(l) = self.line(prefix) {
                return l;
            }
            assert!(
                t0.elapsed() < Duration::from_secs(10),
                "no {prefix} line: {:?} {:?}",
                self.out.lock().unwrap(),
                self.err.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// SIGTERM, the exit status and the DONE line's fields.
    fn finish(mut self) -> (i32, HashMap<String, String>) {
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        self.wait()
    }

    fn wait(&mut self) -> (i32, HashMap<String, String>) {
        let status = self.child.wait().unwrap();
        let done = self.wait_line("VAIL2_RELAY_DONE");
        (status.code().unwrap_or(-1), fields(&done))
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn fields(line: &str) -> HashMap<String, String> {
    line.split_whitespace()
        .filter_map(|w| w.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// gpud's side: the server, the ACKs it was given, the relay's section, the reader's control socket.
struct Rig {
    dir: PathBuf,
    section: String,
    server: Link2Server,
    acks: Vec<(u32, u64, u64)>,
    relay: Option<Relay>,
    control: Option<UnixStream>,
}

impl Rig {
    fn new(name: &str, extra: &[&str]) -> Rig {
        let dir = temp(name);
        let mut server =
            Link2Server::create(&dir.join("link.sock").to_string_lossy(), unsafe { libc::getuid() }).unwrap();
        server.set_input_device(&dir.join("input").to_string_lossy());
        std::fs::write(dir.join("input"), b"").unwrap();
        let section = format!("vail2-{name}");
        let relay = Relay::start(&dir, &section, extra);
        let mut r = Rig {
            dir,
            section,
            server,
            acks: Vec::new(),
            relay: Some(relay),
            control: None,
        };
        r.relay().wait_line("VAIL2_RELAY_READY");
        r.until("the relay's HELLO", |r| r.server.stats().clients == 1);
        r.connect_control();
        r
    }

    fn relay(&self) -> &Relay {
        self.relay.as_ref().unwrap()
    }

    fn connect_control(&mut self) {
        let path = self.dir.join(format!("{}.ctl", self.section));
        self.control = Some(UnixStream::connect(path).unwrap());
        let n = self.control_connects() + 1;
        self.until("the control connection", |r| r.control_connects() == n);
    }

    fn control_connects(&self) -> usize {
        self.relay()
            .out
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.starts_with("VAIL2_RELAY_CONTROL connected") || l.starts_with("VAIL2_RELAY_CONTROL replaced"))
            .count()
    }

    fn poll(&mut self) {
        let acks = &mut self.acks;
        self.server.poll(1, &mut |s, f, e| acks.push((s, f, e)));
    }

    fn until(&mut self, what: &str, mut f: impl FnMut(&mut Rig) -> bool) {
        let t0 = Instant::now();
        while !f(self) {
            self.poll();
            assert!(t0.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
        }
    }

    /// Polls for `ms` and returns the ACKs that came meanwhile.
    fn acks_within(&mut self, ms: u64) -> Vec<(u32, u64, u64)> {
        let n = self.acks.len();
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(ms) {
            self.poll();
        }
        self.acks[n..].to_vec()
    }

    fn publish(&mut self, sid: u32, frame: u64, epoch: u64, w: u32, h: u32) {
        let px = pixels(sid, frame, w, h);
        assert_eq!(
            self.server.publish(&px, &meta(sid, frame, epoch, w, h)),
            0,
            "publish {sid:#x} {frame}"
        );
    }

    fn control(&mut self, kind: u32, sid: u32, frame: u64, epoch: u64) {
        let m = vail2_control {
            type_: kind,
            surface_id: sid,
            frame,
            epoch,
            ..Default::default()
        };
        self.control.as_mut().unwrap().write_all(bytes(&m)).unwrap();
    }

    fn section_file(&self) -> PathBuf {
        self.dir.join(&self.section)
    }

    fn global(&self) -> vail2_global {
        read_at(&self.section_file(), 0)
    }

    fn surface(&self, sid: u32) -> Option<vail2_surface> {
        (0..VAIL2_MAX_SURFACES as u64)
            .map(|i| read_at::<vail2_surface>(&self.section_file(), VAIL2_SURFACE_OFF as u64 + i * 128))
            .find(|s| s.flags & VAIL2_SURFACE_LIVE != 0 && s.id == sid)
    }

    fn latest(&self, sid: u32) -> u64 {
        self.surface(sid).map(|s| s.latest_frame).unwrap_or(0)
    }

    fn slot_pixels(&self, s: &vail2_surface) -> Vec<u8> {
        let data = std::fs::read(self.section_file()).unwrap();
        let off = s.slot_off[s.latest_slot as usize] as usize;
        data[off..off + (s.stride * s.height) as usize].to_vec()
    }

    fn finish(&mut self) -> (i32, HashMap<String, String>) {
        drop(self.control.take());
        self.relay.take().unwrap().finish()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        drop(self.relay.take());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn read_at<T: Copy + Default>(path: &Path, off: u64) -> T {
    let data = std::fs::read(path).unwrap();
    let mut v = T::default();
    let n = std::mem::size_of::<T>();
    unsafe { std::ptr::copy_nonoverlapping(data[off as usize..].as_ptr(), &mut v as *mut T as *mut u8, n) };
    v
}

fn want(stats: &HashMap<String, String>, pairs: &[(&str, &str)]) {
    for (k, v) in pairs {
        assert_eq!(stats.get(*k).map(String::as_str), Some(*v), "{k} in {stats:?}");
    }
}

#[test]
fn setup_maps_the_pool() {
    let mut r = Rig::new("setup", &[]);
    let g = r.global();
    assert_eq!(
        (g.magic, g.version, g.bytes, g.surfaces),
        (VAIL2_MAGIC, VAIL2_VERSION, SECTION_BYTES, 0)
    );
    // the pool grows as surfaces appear (a SETUP each time): both mappings serve
    r.publish(A, 1, 5, 64, 32);
    r.until("A 1", |r| r.latest(A) == 1);
    r.publish(B, 1, 6, 48, 24);
    r.until("B 1", |r| r.latest(B) == 1);
    for (sid, w, h, epoch) in [(A, 64u32, 32u32, 5u64), (B, 48, 24, 6)] {
        let s = r.surface(sid).unwrap();
        assert_eq!(
            (
                s.width,
                s.height,
                s.stride,
                s.format,
                s.epoch,
                s.window_id,
                s.window_x,
                s.window_y
            ),
            (
                w,
                h,
                w * 4,
                BGR_LINK2_FMT_BGRA,
                epoch,
                7000 + sid,
                sid as i32 % 100 - 20,
                40
            )
        );
        assert_eq!(s.slot_size, ((w * h * 4) as u64).div_ceil(4096) * 4096);
        assert_eq!(s.time, 9001, "the frame's time reaches the section");
        for off in s.slot_off {
            assert!(off >= VAIL2_DATA_OFF as u64 && off % 4096 == 0 && off + s.slot_size <= SECTION_BYTES);
        }
        assert_ne!(s.slot_off[0], s.slot_off[1]);
        assert_eq!(s.publish_seq % 2, 0, "a torn publish");
    }
    assert_eq!(r.global().surfaces, 2);
    let (rc, stats) = r.finish();
    assert_eq!(rc, 0);
    want(&stats, &[("published", "2"), ("surfaces", "2"), ("link_gone", "0")]);
}

#[test]
fn desktop_is_relayed_as_surface_0() {
    let mut r = Rig::new("desktop", &[]);
    let px = pixels(0, 1, 32, 16);
    assert_eq!(r.server.publish_desktop(&px, 32, 16, 128), 0);
    r.until("the desktop", |r| r.latest(0) == 1);
    let s = r.surface(0).unwrap();
    assert_eq!((s.id, s.width, s.height, s.window_x, s.window_y), (0, 32, 16, 0, 0));
    assert_eq!(r.slot_pixels(&s), px);
}

#[test]
fn frame_is_copied_into_a_vail_slot() {
    let mut r = Rig::new("copy", &[]);
    r.publish(A, 1, 5, 64, 32);
    r.until("A 1", |r| r.latest(A) == 1);
    let s1 = r.surface(A).unwrap();
    assert_eq!(r.slot_pixels(&s1), pixels(A, 1, 64, 32));
    r.publish(A, 2, 5, 64, 32);
    r.until("A 2", |r| r.latest(A) == 2);
    let s2 = r.surface(A).unwrap();
    assert_ne!(s2.latest_slot, s1.latest_slot, "frame 2 over frame 1's unACKed slot");
    assert!(s2.publish_seq > s1.publish_seq && s2.publish_seq.is_multiple_of(2));
    assert_eq!(r.slot_pixels(&s2), pixels(A, 2, 64, 32));
}

#[test]
fn ack_frees_and_goes_upstream() {
    let mut r = Rig::new("ack", &[]);
    r.publish(A, 1, 5, 64, 32);
    r.publish(A, 2, 5, 64, 32);
    r.until("A 2", |r| r.latest(A) == 2);
    r.control(VAIL2_CONTROL_ACK, A, 1, 5);
    r.until("the ACK upstream", |r| r.acks == vec![(A, 1, 5)]);
    // gpud's slot and the section's are free: frame 3 goes where frame 1 was
    r.publish(A, 3, 5, 64, 32);
    r.until("A 3", |r| r.latest(A) == 3);
    assert_eq!(r.slot_pixels(&r.surface(A).unwrap()), pixels(A, 3, 64, 32));
    r.control(VAIL2_CONTROL_ACK, A, 2, 5);
    r.until("A 2's ACK", |r| r.acks.len() == 2);
    r.publish(A, 4, 5, 64, 32);
    r.until("A 4", |r| r.latest(A) == 4);
    let (_, stats) = r.finish();
    want(
        &stats,
        &[("published", "4"), ("acks", "2"), ("ignored", "0"), ("dropped", "0")],
    );
}

#[test]
fn duplicate_late_and_wrong_epoch_acks_are_dropped() {
    let mut r = Rig::new("dup", &[]);
    r.publish(A, 1, 5, 64, 32);
    r.publish(A, 2, 5, 64, 32);
    r.until("A 2", |r| r.latest(A) == 2);
    r.control(VAIL2_CONTROL_ACK, A, 1, 5);
    r.until("A 1's ACK", |r| r.acks.len() == 1);
    r.control(VAIL2_CONTROL_ACK, A, 1, 5); // a duplicate
    r.control(VAIL2_CONTROL_ACK, A, 999, 5); // late: never published
    r.control(VAIL2_CONTROL_ACK, A, 2, 1005); // another epoch
    r.control(VAIL2_CONTROL_ACK, 0x999, 1, 5); // an unknown surface
    assert_eq!(r.acks_within(300), vec![], "nothing more upstream");
    let (_, stats) = r.finish();
    want(&stats, &[("acks", "1"), ("ignored", "4")]);
}

#[test]
fn unmap_frees_the_region() {
    let mut r = Rig::new("unmap", &[]);
    r.publish(A, 1, 5, 64, 32);
    r.publish(B, 1, 6, 64, 32);
    r.until("B 1", |r| r.latest(B) == 1);
    let b = r.surface(B).unwrap();
    r.control(VAIL2_CONTROL_ACK, B, 1, 6);
    r.until("B's ACK", |r| r.acks.len() == 1);
    r.server.unmap(B, 6);
    r.until("B withdrawn", |r| r.surface(B).is_none());
    assert_eq!(r.global().surfaces, 1);
    // a stale UNMAP never withdraws a newer epoch
    r.server.unmap(A, 4);
    std::thread::sleep(Duration::from_millis(100));
    assert!(r.surface(A).is_some());
    // B's bytes serve the next surface
    r.publish(C, 1, 7, 64, 32);
    r.until("C 1", |r| r.latest(C) == 1);
    assert_eq!(r.surface(C).unwrap().slot_off, b.slot_off);
    let (_, stats) = r.finish();
    want(&stats, &[("unmaps", "1"), ("surfaces", "2")]);
}

#[test]
fn stop_freezes_the_section() {
    let mut r = Rig::new("stop", &[]);
    r.publish(A, 1, 5, 64, 32);
    r.until("A 1", |r| r.latest(A) == 1);
    r.control(VAIL2_CONTROL_STOP, 0, 0, 0);
    r.until("stop", |r| r.global().stop == 1);
    let frozen = (r.surface(A).unwrap().publish_seq, r.global().publishes);
    r.publish(A, 2, 5, 64, 32);
    r.acks_within(300);
    assert_eq!((r.surface(A).unwrap().publish_seq, r.global().publishes), frozen);
    let (_, stats) = r.finish();
    want(&stats, &[("stopped", "1"), ("stop", "1")]);
}

#[test]
fn stall_releases_after_500_ms() {
    let mut r = Rig::new("stall", &[]); // the default --stall-ms: 500, as gpud's STALLED
    r.publish(A, 1, 5, 64, 32);
    r.publish(A, 2, 5, 64, 32);
    r.until("A 2", |r| r.latest(A) == 2);
    let t0 = Instant::now();
    assert_eq!(r.acks_within(350), vec![], "nothing released before 500 ms");
    r.until("both released", |r| r.acks.len() == 2);
    assert!(t0.elapsed() < Duration::from_millis(1500));
    let mut got = r.acks.clone();
    got.sort();
    assert_eq!(got, vec![(A, 1, 5), (A, 2, 5)]);
    // the freed slots take fresh frames
    r.publish(A, 3, 5, 64, 32);
    r.until("A 3", |r| r.latest(A) == 3);
    let (_, stats) = r.finish();
    want(&stats, &[("stalled", "2"), ("released", "2"), ("published", "3")]);
}

#[test]
fn surface_that_does_not_fit_is_refused_whole() {
    let mut r = Rig::new("refuse", &[]);
    r.publish(A, 1, 5, 64, 32); // 2 slots of 8 KiB
    r.publish(B, 1, 6, 64, 48); // 2 slots of 12 KiB
    r.until("B 1", |r| r.latest(B) == 1);
    let before = r.global();
    r.publish(C, 1, 7, 64, 64); // 2 slots of 16 KiB: 4 + 16 + 24 + 32 > 64 KiB
    r.until("C 1 released upstream", |r| r.acks.contains(&(C, 1, 7)));
    assert!(r.surface(C).is_none(), "written in part");
    assert_eq!(
        (r.global().surfaces, r.global().publishes),
        (before.surfaces, before.publishes)
    );
    // B's region comes free: C's next frame fits
    r.control(VAIL2_CONTROL_ACK, B, 1, 6);
    r.until("B's ACK", |r| r.acks.contains(&(B, 1, 6)));
    r.server.unmap(B, 6);
    r.until("B withdrawn", |r| r.surface(B).is_none());
    r.publish(C, 2, 7, 64, 64);
    r.until("C 2", |r| r.latest(C) == 2);
    assert_eq!(r.slot_pixels(&r.surface(C).unwrap()), pixels(C, 2, 64, 64));
    let (_, stats) = r.finish();
    want(
        &stats,
        &[
            ("refused", "1"),
            ("refused_surfaces", "1"),
            ("released", "1"),
            ("surfaces", "2"),
        ],
    );
}

#[test]
fn input_goes_upstream() {
    let mut r = Rig::new("input", &[]);
    let events = [
        beringia_input_event {
            type_: BERINGIA_INPUT_POINTER,
            x: 320,
            y: 51,
            buttons: 1,
            ..Default::default()
        },
        beringia_input_event {
            type_: BERINGIA_INPUT_KEY,
            code: 0x04,
            down: 1,
            ..Default::default()
        },
        beringia_input_event {
            type_: BERINGIA_INPUT_SCROLL,
            y: 120,
            ..Default::default()
        },
    ];
    let mut expected = Vec::new();
    for ev in events {
        let m = vail2_input {
            control: vail2_control {
                type_: VAIL2_CTRL_INPUT,
                surface_id: 0,
                ..Default::default()
            },
            event: ev,
        };
        r.control.as_mut().unwrap().write_all(bytes(&m)).unwrap();
        expected.extend_from_slice(bytes(&ev));
    }
    let input = r.dir.join("input");
    r.until("the events written by gpud", |r| {
        std::fs::read(r.dir.join("input")).unwrap().len() >= 96
    });
    assert_eq!(
        std::fs::read(input).unwrap(),
        expected,
        "exactly the three events, in order"
    );
    // the control loop goes on: an ACK after the input still goes up
    r.publish(A, 1, 5, 64, 32);
    r.until("A 1", |r| r.latest(A) == 1);
    r.control(VAIL2_CONTROL_ACK, A, 1, 5);
    r.until("the ACK", |r| r.acks.len() == 1);
    assert_eq!(r.server.stats().inputs, 3);
    let (_, stats) = r.finish();
    want(&stats, &[("inputs", "3"), ("input_errors", "0")]);
}

#[test]
fn presenter_reconnects_without_a_restart() {
    let mut r = Rig::new("reconnect", &[]);
    r.publish(A, 1, 5, 64, 32);
    r.until("A 1", |r| r.latest(A) == 1);
    r.connect_control(); // a new reader replaces the old connection
    r.control(VAIL2_CONTROL_ACK, A, 1, 5);
    r.until("the ACK on the new connection", |r| r.acks.len() == 1);
    let (_, stats) = r.finish();
    want(&stats, &[("control_connects", "2")]);
}

#[test]
fn link_death_exits_nonzero_and_removes_the_section() {
    let mut r = Rig::new("death", &[]);
    let file = r.section_file();
    assert!(file.exists());
    // gpud goes: BYE, the socket closed
    let dir = r.dir.clone();
    let server = std::mem::replace(
        &mut r.server,
        Link2Server::create(&dir.join("other.sock").to_string_lossy(), unsafe { libc::getuid() }).unwrap(),
    );
    drop(server);
    let mut relay = r.relay.take().unwrap();
    let (rc, stats) = relay.wait();
    assert_eq!(rc, 1, "a dying daemon is not a clean end");
    want(&stats, &[("link_gone", "1")]);
    assert!(!file.exists(), "the section file left behind");
}

#[test]
fn stale_section_of_a_dead_relay_is_replaced() {
    let dir = temp("stale");
    let section = "vail2-stale";
    std::fs::write(dir.join(section), vec![0x5a; 8192]).unwrap(); // a relay that was killed left its file
    let server = Link2Server::create(&dir.join("link.sock").to_string_lossy(), unsafe { libc::getuid() }).unwrap();
    let relay = Relay::start(&dir, section, &[]);
    relay.wait_line("VAIL2_RELAY_READY");
    let g: vail2_global = read_at(&dir.join(section), 0);
    assert_eq!(
        (g.magic, g.version, g.bytes),
        (VAIL2_MAGIC, VAIL2_VERSION, SECTION_BYTES)
    );
    assert_eq!(std::fs::metadata(dir.join(section)).unwrap().len(), SECTION_BYTES);
    let (rc, _) = relay.finish();
    assert_eq!(rc, 0);
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_reader_still_holding_a_dead_relays_section_sees_the_new_relay() {
    // On WSLg's DAX mount a section file cannot be unlinked (EINVAL) and stays while a Windows reader (the window,
    // the control panel's preview) has it open: the new relay must take that same file over, or it cannot start
    // (O_EXCL: EEXIST, display acceptance run 20261214-093724) and the readers keep the dead one.
    use std::os::unix::fs::{FileExt, MetadataExt};
    let dir = temp("held");
    let section = "vail2-held";
    let mut dead = vec![0u8; SECTION_BYTES as usize];
    let g = vail2_global {
        magic: VAIL2_MAGIC,
        version: VAIL2_VERSION,
        stop: 1,
        bytes: SECTION_BYTES,
        ..Default::default()
    };
    unsafe {
        std::ptr::copy_nonoverlapping(
            &g as *const vail2_global as *const u8,
            dead.as_mut_ptr(),
            std::mem::size_of::<vail2_global>(),
        )
    };
    std::fs::write(dir.join(section), &dead).unwrap(); // a dead relay's section, stopped
    let reader = std::fs::File::open(dir.join(section)).unwrap(); // still held by a reader
    let server = Link2Server::create(&dir.join("link.sock").to_string_lossy(), unsafe { libc::getuid() }).unwrap();
    let relay = Relay::start(&dir, section, &[]);
    relay.wait_line("VAIL2_RELAY_READY");
    assert_eq!(
        std::fs::metadata(dir.join(section)).unwrap().ino(),
        reader.metadata().unwrap().ino(),
        "the same file, taken over"
    );
    let mut head = [0u8; std::mem::size_of::<vail2_global>()];
    reader.read_exact_at(&mut head, 0).unwrap();
    let mut seen = vail2_global::default();
    unsafe { std::ptr::copy_nonoverlapping(head.as_ptr(), &mut seen as *mut vail2_global as *mut u8, head.len()) };
    assert_eq!(
        (seen.magic, seen.version, seen.stop, seen.bytes),
        (VAIL2_MAGIC, VAIL2_VERSION, 0, SECTION_BYTES)
    );
    let (rc, _) = relay.finish();
    assert_eq!(rc, 0);
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn second_relay_for_an_instance_refuses() {
    let dir = temp("second");
    let server = Link2Server::create(&dir.join("link.sock").to_string_lossy(), unsafe { libc::getuid() }).unwrap();
    let first = Relay::start(&dir, "vail2-second", &[]);
    first.wait_line("VAIL2_RELAY_READY");
    let mut second = Relay::start(&dir, "vail2-second", &[]);
    let status = second.child.wait().unwrap();
    assert_ne!(status.code(), Some(0));
    std::thread::sleep(Duration::from_millis(50));
    let err = second.err.lock().unwrap().join("\n");
    assert!(
        err.contains(&format!("pid {}", first.child.id())),
        "names the relay that has it: {err}"
    );
    assert!(second.line("VAIL2_RELAY_READY").is_none());
    // the first one's section is untouched
    let g: vail2_global = read_at(&dir.join("vail2-second"), 0);
    assert_eq!(g.magic, VAIL2_MAGIC);
    let (rc, _) = first.finish();
    assert_eq!(rc, 0);
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}
