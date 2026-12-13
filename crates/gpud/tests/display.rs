// SPDX-License-Identifier: GPL-2.0-or-later
//! The display ring's server (src/display): a guest writes PRESENTs (native/include/beringia/display.h) on a ring in a
//! memfd, the supervisor's side drains them and answers each in PRESENT order: SHOWN for a registered image viewer
//! link v2 took (as the desktop's surface 0), UNKNOWN for a surface with no image (or an image older than the PRESENT's seed says), nothing for a
//! malformed message. With BERINGIA_DISPLAY_PENDING's hold, a PRESENT whose exact image is not there yet waits at the
//! ring's head (the messages after it unread) until a registration brings it, a deadline drops it, or a newer image
//! shows it is gone.
use beringia_gpud::display::images::{Reg, Table, BGRA};
use beringia_gpud::display::link2::Link2Server;
use beringia_gpud::display::{Config, Ctx, DisplayRing, FbSource, GuestSurf};
use beringia_gpud::ring::{data_size, init_header, HDR_PAGE};
use beringia_gpud::ringio::{RingIo, Side};
use beringia_wire::{
    bgr_display_ans, bgr_display_hdr, bgr_display_present, bgr_display_presented, BGR_DISPLAY_DROPPED,
    BGR_DISPLAY_PRESENT, BGR_DISPLAY_SHOWN, BGR_DISPLAY_UNKNOWN, BGR_DISPLAY_VERSION,
};
use std::mem::size_of;

const RING: u32 = 2;
const W: u32 = 4;
const H: u32 = 2;
const BPR: u32 = 16;

struct Rig {
    host: DisplayRing,
    guest: RingIo,
    images: Table,
    link: Option<Link2Server>,
    fb: FbSource,
    surf: GuestSurf,
    cfg: Config,
    dir: String,
}

impl Rig {
    fn new(name: &str, link: bool, cfg: Config) -> Rig {
        std::env::set_var("BERINGIA_VIEWER_LINK_FB", "0"); // no host framebuffer in a test
        let data = 64 * 1024;
        let size = HDR_PAGE + 2 * data;
        assert_eq!(data_size(size), data);
        // SAFETY: one memfd mapped twice, the host's mapping owned by the DisplayRing
        let (hbase, gbase) = unsafe {
            let fd = libc::memfd_create(c"display".as_ptr(), 0);
            assert!(fd >= 0 && libc::ftruncate(fd, size as i64) == 0);
            let map = || {
                libc::mmap(
                    std::ptr::null_mut(),
                    size as usize,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    0,
                )
            };
            let (h, g) = (map(), map());
            assert!(h != libc::MAP_FAILED && g != libc::MAP_FAILED);
            libc::close(fd);
            init_header(h as *mut u8, data);
            (h as *mut u8, g as *mut u8)
        };
        // SAFETY: eventfds as the two doorbells
        let (hbell, gbell) = unsafe {
            (
                libc::eventfd(0, libc::EFD_NONBLOCK),
                libc::eventfd(0, libc::EFD_NONBLOCK),
            )
        };
        // SAFETY: hbase maps size bytes, the DisplayRing's from here
        let host = unsafe { DisplayRing::attach(RING, hbase, size, hbell) }.unwrap();
        // SAFETY: gbase maps size bytes for the test's life
        let guest = unsafe { RingIo::new(gbase, size, Side::Guest, gbell, None, Box::new(|| 0)) }.unwrap();
        let dir = std::env::temp_dir().join(format!("gpud-display-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let dir = dir.to_string_lossy().into_owned();
        // SAFETY: getuid
        let link =
            link.then(|| Link2Server::create(&format!("{dir}/viewer2.sock"), unsafe { libc::getuid() }).unwrap());
        Rig {
            host,
            guest,
            images: Table::default(),
            link,
            fb: FbSource::default(),
            surf: GuestSurf::default(),
            cfg,
            dir,
        }
    }

    fn ctx(&mut self) -> (&mut DisplayRing, Ctx<'_>) {
        let ctx = Ctx {
            images: &self.images,
            link: self.link.as_mut(),
            fb: &mut self.fb,
            guest: &mut self.surf,
            dev: None,
            instance: 0,
            cfg: &self.cfg,
            dump: None,
        };
        (&mut self.host, ctx)
    }

    fn drain(&mut self) -> bool {
        let (d, mut ctx) = self.ctx();
        d.drain(&mut ctx)
    }

    fn resolve(&mut self, commit: bool) -> bool {
        let (d, mut ctx) = self.ctx();
        d.pending_resolve(&mut ctx, commit)
    }

    fn present(&self, seq: u64, sid: u32, seed: u32) {
        self.message(seq, BGR_DISPLAY_VERSION, sid, seed);
    }

    fn message(&self, seq: u64, version: u32, sid: u32, seed: u32) {
        let h = bgr_display_hdr {
            op: BGR_DISPLAY_PRESENT,
            version,
            len: size_of::<bgr_display_present>() as u64,
            seq,
        };
        let p = bgr_display_present {
            surface_id: sid,
            ring: RING,
            width: W,
            height: H,
            pixel_format: BGRA,
            bytes_per_row: BPR,
            seed,
            guest_ns: seq * 1000,
            ..Default::default()
        };
        let mut b = Vec::new();
        // SAFETY: two repr(C) structs as their bytes
        unsafe {
            b.extend_from_slice(std::slice::from_raw_parts(
                &h as *const _ as *const u8,
                size_of::<bgr_display_hdr>(),
            ));
            b.extend_from_slice(std::slice::from_raw_parts(
                &p as *const _ as *const u8,
                size_of::<bgr_display_present>(),
            ));
        }
        assert_eq!(b.len() % 8, 0, "display.h's messages need no padding");
        assert_eq!(self.guest.write(&b).unwrap(), b.len());
    }

    fn image(&mut self, sid: u32, seed: u64, fill: u8) {
        // SAFETY: a memfd holding the image
        let fd = unsafe {
            let fd = libc::memfd_create(c"img".as_ptr(), libc::MFD_CLOEXEC);
            let px = vec![fill; (BPR * H) as usize];
            assert_eq!(
                libc::write(fd, px.as_ptr() as *const libc::c_void, px.len()),
                px.len() as isize
            );
            fd
        };
        let reg = Reg {
            ring: RING,
            surface_id: sid,
            width: W,
            height: H,
            pixel_format: BGRA,
            bytes_per_row: BPR,
            seed,
            ..Default::default()
        };
        assert!(self.images.put(&reg, fd, 0));
    }

    /// The next answer: (seq, status, host_ns, surface id).
    fn answer(&self) -> (u64, u32, u64, u32) {
        let mut b = [0u8; 40];
        let mut got = 0;
        while got < b.len() {
            got += self.guest.read(&mut b[got..]);
        }
        // SAFETY: the answer's two repr(C) parts
        let (a, p): (bgr_display_ans, bgr_display_presented) = unsafe {
            (
                std::ptr::read_unaligned(b.as_ptr() as *const _),
                std::ptr::read_unaligned(b.as_ptr().add(16) as *const _),
            )
        };
        assert_eq!(
            (a.op, a.len),
            (BGR_DISPLAY_PRESENT, size_of::<bgr_display_presented>() as u64)
        );
        assert_eq!(
            a.status,
            if p.host_ns != 0 { BGR_DISPLAY_SHOWN } else { a.status },
            "host_ns only when shown"
        );
        (p.seq, a.status, p.host_ns, p.surface_id)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn each_present_is_answered_in_order() {
    let mut r = Rig::new("order", true, Config::default());
    r.image(5, 3, 0xab);
    r.present(1, 5, 3); // the registered image: SHOWN
    r.present(2, 6, 1); // a surface with no image: UNKNOWN
    r.message(3, BGR_DISPLAY_VERSION + 1, 5, 3); // malformed: counted, not answered
    r.present(4, 5, 4); // the display's lock after the plugin's unlock: the same contents, SHOWN
    r.present(5, 5, 2); // older than the registered image: the surface moved on, UNKNOWN
    assert!(r.drain());
    let a: Vec<_> = (0..4).map(|_| r.answer()).collect();
    assert_eq!(
        a.iter().map(|x| (x.0, x.1, x.3)).collect::<Vec<_>>(),
        vec![
            (1, BGR_DISPLAY_SHOWN, 5),
            (2, BGR_DISPLAY_UNKNOWN, 6),
            (4, BGR_DISPLAY_SHOWN, 5),
            (5, BGR_DISPLAY_UNKNOWN, 5)
        ]
    );
    assert!(a[0].2 != 0 && a[1].2 == 0, "host_ns is the time shown, 0 when not");
    let s = r.host.stats();
    assert!(
        s.starts_with("ring 2 (display): 4 sent, 4 answers, 2 shown, 2 unknown, 0 dropped, 1 bad, 1 seq_gaps, 1 seq_gap_events, 0 seq_repeats, 0 seq_out_of_order, seed_eq 1, seed_lt 1 (max 1), seed_none 0"),
        "{s}"
    );
    assert!(
        r.link.as_ref().unwrap().stats().publishes == 2,
        "the two SHOWN frames went to viewer link v2"
    );
}

#[test]
fn without_a_viewer_link_nothing_is_shown() {
    let mut r = Rig::new("nolink", false, Config::default());
    r.image(5, 3, 1);
    r.present(1, 5, 3);
    r.drain();
    assert_eq!(
        r.answer().1,
        BGR_DISPLAY_UNKNOWN,
        "SHOWN means the viewer took the frame"
    );
}

#[test]
fn a_held_present_waits_for_its_image() {
    let mut r = Rig::new(
        "pending",
        true,
        Config {
            pending: true,
            ..Config::default()
        },
    );
    r.image(5, 3, 1);
    r.present(1, 5, 4); // its image (seed 4) is not registered yet: held
    r.present(2, 5, 4);
    r.drain();
    assert!(r.host.has_pending());
    assert!(!r.drain(), "the ring's head is held: the next message stays unread");
    assert!(!r.resolve(true), "still the older image");
    r.image(5, 4, 2);
    assert!(r.resolve(true), "the registration brings the exact image");
    r.drain();
    assert_eq!((r.answer().0, r.answer().0), (1, 2));
    // a deadline drops a frame whose image never comes; a newer image drops it at once
    r.present(3, 5, 9);
    r.drain();
    assert!(r.host.has_pending());
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert!(r.resolve(false));
    let a = r.answer();
    assert_eq!((a.0, a.1), (3, BGR_DISPLAY_DROPPED));
    r.present(4, 5, 2);
    r.drain();
    let a = r.answer();
    assert_eq!((a.0, a.1), (4, BGR_DISPLAY_DROPPED));
    let s = r.host.stats();
    assert!(
        s.ends_with("pending_held 2, pending_shown 1, pending_dropped 2, link_full 0"),
        "{s}"
    );
}

#[test]
fn the_drop_fault_ignores_the_registration_pass() {
    let mut r = Rig::new(
        "fault",
        true,
        Config {
            pending: true,
            fault_drop: true,
            ..Config::default()
        },
    );
    r.image(5, 3, 1);
    r.present(1, 5, 4);
    r.drain();
    r.image(5, 4, 2);
    assert!(
        !r.resolve(true),
        "BERINGIA_DISPLAY_PENDING_FAULT=drop: a registration resolves nothing"
    );
    assert!(
        r.resolve(false),
        "the deadline pass still shows it, the image being there"
    );
    assert_eq!(r.answer().1, BGR_DISPLAY_SHOWN);
}

#[test]
fn frames_the_window_has_no_slot_for_are_dropped_not_unknown() {
    // viewer link v2 holds two of the desktop's frames until the relay ACKs them: with nobody ACKing, the third
    // registered image cannot be placed, and that is a frame dropped, not a surface without a GPU image
    let mut r = Rig::new("full", true, Config::default());
    r.image(5, 3, 0xab);
    for seq in 1..=3 {
        r.present(seq, 5, 3);
    }
    assert!(r.drain());
    let a: Vec<_> = (0..3).map(|_| r.answer()).collect();
    assert_eq!(
        a.iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(),
        vec![(1, BGR_DISPLAY_SHOWN), (2, BGR_DISPLAY_SHOWN), (3, BGR_DISPLAY_DROPPED)]
    );
    let s = r.host.stats();
    assert!(s.contains(" 0 unknown,") && s.ends_with(", link_full 1"), "{s}");
    assert_eq!(r.link.as_ref().unwrap().stats().desktop_dropped, 1);
}
