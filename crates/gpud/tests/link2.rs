// SPDX-License-Identifier: GPL-2.0-or-later
//! Viewer link v2's daemon end (src/display/link2.rs) against a relay written from native/include/beringia/link2.h:
//! HELLO -> SETUP with the pool -> FRAME per publish, the pixels at the slot the header names; an ACK frees the slot
//! (and reaches the registry's callback), a duplicate or late one is ignored; never a third frame over two in flight;
//! one relay served, a second denied; a reconnecting relay gets every frame still in flight; UNMAP both ways; the pool
//! growing with a fresh SETUP; BYE and the socket unlinked when the server goes. The desktop is surface 0: its frames
//! are dropped, never waited for, while both its slots are in flight; window surfaces never take its entry. INPUT
//! records are checked and written to the input device. (beringia-relay is the client in crates/relay's tests.)
use beringia_abi::{beringia_input_event, BERINGIA_INPUT_KEEP, BERINGIA_INPUT_KEY, BERINGIA_INPUT_POINTER};
use beringia_gpud::display::link2::{Link2Server, Stats};
use beringia_gpud::seqpacket::{bytes, read, recv, send};
use beringia_wire::{
    bgr_link2_ack, bgr_link2_bye, bgr_link2_frame, bgr_link2_hello, bgr_link2_input, bgr_link2_setup, bgr_link2_shm,
    bgr_link2_unmap, capture_frame_meta, BGR_LINK2_ACK, BGR_LINK2_BYE, BGR_LINK2_BYE_DENIED, BGR_LINK2_BYE_SERVER_EXIT,
    BGR_LINK2_DISPLAY2, BGR_LINK2_FMT_BGRA, BGR_LINK2_FRAME, BGR_LINK2_HDR, BGR_LINK2_HELLO, BGR_LINK2_INPUT,
    BGR_LINK2_MAGIC, BGR_LINK2_MAX_SURFACES, BGR_LINK2_SETUP, BGR_LINK2_UNMAP, BGR_LINK2_VERSION,
};
use std::mem::size_of;
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

fn uid() -> u32 {
    unsafe { libc::getuid() }
}

struct Dir(String);
impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("gpud-link2-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir(&d).unwrap();
        Dir(d.to_string_lossy().into_owned())
    }
    fn sock(&self) -> String {
        format!("{}/viewer2.sock", self.0)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn connect(path: &str) -> RawFd {
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0);
        let mut sa: libc::sockaddr_un = std::mem::zeroed();
        sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (i, b) in path.bytes().enumerate() {
            sa.sun_path[i] = b as libc::c_char;
        }
        assert_eq!(
            libc::connect(
                fd,
                &sa as *const _ as *const libc::sockaddr,
                size_of::<libc::sockaddr_un>() as u32
            ),
            0
        );
        fd
    }
}

fn hello(path: &str) -> RawFd {
    let c = connect(path);
    let h = bgr_link2_hello {
        type_: BGR_LINK2_HELLO,
        version: BGR_LINK2_VERSION,
        flags: 0,
        reserved: 0,
    };
    assert_eq!(send(c, bytes(&h), None), 0);
    c
}

/// The next record (and its fd), turning the server's poll meanwhile; acks go to `acks`.
fn next(c: RawFd, s: &mut Link2Server, acks: &mut Vec<(u32, u64, u64)>) -> (Vec<u8>, Option<RawFd>) {
    let t0 = Instant::now();
    loop {
        s.poll(1, &mut |a, b, e| acks.push((a, b, e)));
        let mut buf = [0u8; 256];
        match beringia_gpud::loopdev::recv_fds(c, &mut buf, 1, libc::MSG_DONTWAIT) {
            Ok((n, fds)) => return (buf[..n].to_vec(), fds.first().copied()),
            Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => {}
            Err(e) => panic!("recv: {e}"),
        }
        assert!(t0.elapsed() < Duration::from_secs(2), "no message");
    }
}

/// Polls until nothing more comes for a few rounds.
fn settle(s: &mut Link2Server, acks: &mut Vec<(u32, u64, u64)>) {
    for _ in 0..5 {
        s.poll(2, &mut |a, b, e| acks.push((a, b, e)));
    }
}

fn meta(sid: u32, frame: u64, epoch: u64, w: u32, h: u32) -> capture_frame_meta {
    capture_frame_meta {
        surface_id: sid,
        window_id: 40 + sid,
        window_x: -3,
        window_y: 9,
        frame,
        epoch,
        width: w,
        height: h,
        stride: w * 4,
        format: BGR_LINK2_FMT_BGRA,
        ..Default::default()
    }
}

fn pixels(seed: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn ack(c: RawFd, sid: u32, frame: u64, epoch: u64) {
    let a = bgr_link2_ack {
        type_: BGR_LINK2_ACK,
        surface_id: sid,
        frame,
        epoch,
    };
    assert_eq!(send(c, bytes(&a), None), 0);
}

#[test]
fn a_relay_presents_and_acknowledges_frames() {
    let d = Dir::new("frames");
    let mut s = Link2Server::create(&d.sock(), uid()).unwrap();
    let mut acks = Vec::new();
    let c = hello(&d.sock());
    let (m, fd) = next(c, &mut s, &mut acks);
    let setup: bgr_link2_setup = read(&m);
    assert_eq!(
        (setup.type_, setup.version, setup.nsurfaces, setup.hdr_size),
        (BGR_LINK2_SETUP, BGR_LINK2_VERSION, 0, BGR_LINK2_HDR)
    );
    assert_eq!(setup.map_size, BGR_LINK2_HDR as u64, "a header page before any surface");
    let fd = fd.unwrap();
    let (w, h) = (32u32, 16u32);
    let px = pixels(1, (w * 4 * h) as usize);
    assert_eq!(s.publish(&px, &meta(5, 1, 9, w, h)), 0);
    // the pool grew for the surface's slots: a fresh SETUP before the FRAME
    let (m, _) = next(c, &mut s, &mut acks);
    let setup: bgr_link2_setup = read(&m);
    assert_eq!(setup.type_, BGR_LINK2_SETUP);
    assert_eq!(setup.map_size, BGR_LINK2_HDR as u64 + 2 * 4096);
    let (m, _) = next(c, &mut s, &mut acks);
    let fr: bgr_link2_frame = read(&m);
    assert_eq!(
        (fr.type_, fr.surface_id, fr.frame, fr.epoch),
        (BGR_LINK2_FRAME, 5, 1, 9)
    );
    let base = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            setup.map_size as usize,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            0,
        )
    } as *const u8;
    let hdr: bgr_link2_shm = unsafe { std::ptr::read(base as *const bgr_link2_shm) };
    assert_eq!((hdr.magic, hdr.nsurfaces, hdr.publishes), (BGR_LINK2_MAGIC, 1, 1));
    let e = hdr.surf[0];
    assert_eq!(
        (
            e.id,
            e.width,
            e.height,
            e.window_id,
            e.window_x,
            e.window_y,
            e.latest_frame,
            e.latest_slot
        ),
        (5, w, h, 45, -3, 9, 1, fr.slot)
    );
    let got = unsafe { std::slice::from_raw_parts(base.add(e.slot_off[fr.slot as usize] as usize), px.len()) };
    assert_eq!(got, &px[..], "the frame's pixels in its slot");
    // a second frame takes the other slot; a third would write over one in flight
    assert_eq!(s.publish(&px, &meta(5, 2, 9, w, h)), 0);
    assert_eq!(
        s.publish(&px, &meta(5, 2, 9, w, h)),
        -libc::EALREADY,
        "the same frame twice in flight"
    );
    assert_eq!(s.publish(&px, &meta(5, 3, 9, w, h)), -libc::EAGAIN);
    let (m, _) = next(c, &mut s, &mut acks);
    assert_eq!(read::<bgr_link2_frame>(&m).frame, 2);
    ack(c, 5, 1, 9);
    ack(c, 5, 1, 9); // a duplicate
    ack(c, 5, 2, 8); // another epoch
    settle(&mut s, &mut acks);
    assert_eq!(acks, vec![(5, 1, 9)], "the accepted ACK reaches the registry");
    assert_eq!(
        s.publish(&px, &meta(5, 3, 9, w, h)),
        0,
        "the freed slot takes the next frame"
    );
    let st = s.stats();
    assert_eq!(
        (
            st.clients,
            st.surfaces,
            st.publishes,
            st.dropped,
            st.acks,
            st.ignored_acks
        ),
        (1, 1, 3, 2, 1, 2)
    );
    // the relay withdraws the surface: its region is reused by the next surface
    let u = bgr_link2_unmap {
        type_: BGR_LINK2_UNMAP,
        surface_id: 5,
        epoch: 9,
    };
    assert_eq!(send(c, bytes(&u), None), 0);
    settle(&mut s, &mut acks);
    let (m, _) = next(c, &mut s, &mut acks); // the FRAME of frame 3
    assert_eq!(read::<bgr_link2_frame>(&m).frame, 3);
    let (m, _) = next(c, &mut s, &mut acks);
    let um: bgr_link2_unmap = read(&m);
    assert_eq!(
        (um.type_, um.surface_id, um.epoch),
        (BGR_LINK2_UNMAP, 5, 9),
        "UNMAP to every relay"
    );
    assert_eq!(s.stats().surfaces, 0);
    assert_eq!(s.publish(&px, &meta(6, 1, 1, w, h)), 0);
    assert_eq!(
        s.stats().pool_bytes,
        BGR_LINK2_HDR as u64 + 2 * 4096,
        "the freed region served the next surface"
    );
    drop(s);
    let mut bye = None;
    for _ in 0..4 {
        let mut b = [0u8; 256];
        if let Ok(n) = recv(c, &mut b) {
            if n >= 8 && read::<u32>(&b) == BGR_LINK2_BYE {
                bye = Some(read::<bgr_link2_bye>(&b));
                break;
            }
        }
    }
    assert_eq!(bye.map(|b| b.reason), Some(BGR_LINK2_BYE_SERVER_EXIT));
    assert!(!std::path::Path::new(&d.sock()).exists());
}

#[test]
fn one_relay_is_served_and_a_reconnecting_one_gets_the_frames_in_flight() {
    let d = Dir::new("one");
    let mut s = Link2Server::create(&d.sock(), uid()).unwrap();
    let mut acks = Vec::new();
    let a = hello(&d.sock());
    next(a, &mut s, &mut acks); // SETUP
    let b = hello(&d.sock());
    let (m, _) = next(b, &mut s, &mut acks);
    let bye: bgr_link2_bye = read(&m);
    assert_eq!((bye.type_, bye.reason), (BGR_LINK2_BYE, BGR_LINK2_BYE_DENIED));
    assert_eq!(s.stats().denied, 1);
    let px = pixels(2, 16 * 16 * 4);
    assert_eq!(s.publish(&px, &meta(7, 10, 1, 16, 16)), 0);
    assert_eq!(s.publish(&px, &meta(7, 11, 1, 16, 16)), 0);
    unsafe { libc::close(a) }; // the relay goes without acknowledging
    settle(&mut s, &mut acks);
    let c = hello(&d.sock());
    let (m, _) = next(c, &mut s, &mut acks);
    assert_eq!(read::<bgr_link2_setup>(&m).type_, BGR_LINK2_SETUP);
    let mut replayed = Vec::new();
    for _ in 0..2 {
        let (m, _) = next(c, &mut s, &mut acks);
        replayed.push(read::<bgr_link2_frame>(&m).frame);
    }
    replayed.sort();
    assert_eq!(replayed, vec![10, 11], "every frame still in flight, again");
    assert_eq!(
        s.stats(),
        Stats {
            clients: 1,
            surfaces: 1,
            publishes: 2,
            denied: 1,
            doorbells: 4,
            pool_bytes: s.stats().pool_bytes,
            ..Default::default()
        }
    );
}

#[test]
fn the_server_side_unmap_ignores_a_stale_epoch() {
    let d = Dir::new("unmap");
    let mut s = Link2Server::create(&d.sock(), uid()).unwrap();
    let px = pixels(3, 8 * 8 * 4);
    assert_eq!(s.publish(&px, &meta(9, 1, 2, 8, 8)), 0);
    s.unmap(9, 1);
    assert_eq!(s.stats().surfaces, 1, "a stale UNMAP never withdraws a newer epoch");
    s.unmap(9, 2);
    assert_eq!(s.stats().surfaces, 0);
    let mut m = meta(9, 1, 3, 8, 8);
    m.format = 0;
    assert_eq!(s.publish(&px, &m), -libc::EINVAL);
}

/// The next FRAME, skipping SETUPs (the pool grows as surfaces appear): the frame and the latest SETUP's size and fd.
fn next_frame(
    c: RawFd,
    s: &mut Link2Server,
    acks: &mut Vec<(u32, u64, u64)>,
    pool: &mut Option<(RawFd, u64)>,
) -> bgr_link2_frame {
    loop {
        let (m, fd) = next(c, s, acks);
        match read::<u32>(&m) {
            BGR_LINK2_SETUP => *pool = Some((fd.unwrap(), read::<bgr_link2_setup>(&m).map_size)),
            BGR_LINK2_FRAME => return read(&m),
            t => panic!("unexpected record {t}"),
        }
    }
}

#[test]
fn desktop_frames_are_surface_0() {
    let d = Dir::new("desktop");
    let mut s = Link2Server::create(&d.sock(), uid()).unwrap();
    let mut acks = Vec::new();
    let c = hello(&d.sock());
    let mut pool = None;
    let (w, h) = (64u32, 40u32);
    let px = pixels(4, (w * 4 * h) as usize);
    assert_eq!(s.publish_desktop(&px, w, h, w * 4), 0);
    let fr = next_frame(c, &mut s, &mut acks, &mut pool);
    assert_eq!((fr.surface_id, fr.frame), (0, 1));
    let (fd, size) = pool.unwrap();
    let base = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            size as usize,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            0,
        )
    } as *const u8;
    let hdr: bgr_link2_shm = unsafe { std::ptr::read(base as *const bgr_link2_shm) };
    let e = hdr.surf.iter().find(|e| e.slots != 0).expect("a live entry");
    assert_eq!(
        (e.id, e.width, e.height, e.stride, e.format, e.window_x, e.window_y),
        (0, w, h, w * 4, BGR_LINK2_FMT_BGRA, 0, 0),
        "the display's geometry"
    );
    let got = unsafe { std::slice::from_raw_parts(base.add(e.slot_off[fr.slot as usize] as usize), px.len()) };
    assert_eq!(got, &px[..]);
    // a resize is a new epoch
    ack(c, 0, fr.frame, fr.epoch);
    settle(&mut s, &mut acks);
    let px2 = pixels(5, (32 * 4 * 20) as usize);
    assert_eq!(s.publish_desktop(&px2, 32, 20, 32 * 4), 0);
    let fr2 = next_frame(c, &mut s, &mut acks, &mut pool);
    assert_eq!((fr2.surface_id, fr2.frame), (0, 2));
    assert_ne!(fr2.epoch, fr.epoch, "a new geometry, a new epoch");
}

#[test]
fn unacked_desktop_frames_are_dropped_not_blocking() {
    let d = Dir::new("unacked");
    let mut s = Link2Server::create(&d.sock(), uid()).unwrap();
    let mut acks = Vec::new();
    let c = hello(&d.sock());
    next(c, &mut s, &mut acks); // SETUP
    let (w, h) = (1920u32, 1080u32);
    let px = pixels(6, (w * 4 * h) as usize);
    for i in 0..10 {
        let t0 = Instant::now();
        let r = s.publish_desktop(&px, w, h, w * 4);
        // the first two copy 8 MB into a slot never touched before (its pages faulted in: a few ms, more under load);
        // the rest are dropped at once
        assert!(
            t0.elapsed() < Duration::from_millis(if i < 2 { 50 } else { 5 }),
            "publish {i} waited"
        );
        assert_eq!(r, if i < 2 { 0 } else { -libc::EAGAIN });
    }
    assert_eq!(s.stats().desktop_dropped, 8);
    // an ACK frees a slot: the next frame is published
    let mut pool = None;
    let fr = next_frame(c, &mut s, &mut acks, &mut pool);
    ack(c, 0, fr.frame, fr.epoch);
    settle(&mut s, &mut acks);
    assert_eq!(s.publish_desktop(&px, w, h, w * 4), 0);
    assert_eq!(s.stats().desktop_dropped, 8);
}

#[test]
fn window_surfaces_never_take_the_desktops_entry() {
    let d = Dir::new("cap");
    let mut s = Link2Server::create(&d.sock(), uid()).unwrap();
    let px = pixels(7, 8 * 8 * 4);
    assert_eq!(
        s.publish(&px, &meta(0, 1, 1, 8, 8)),
        -libc::EINVAL,
        "id 0 is the desktop's"
    );
    for id in 1..BGR_LINK2_MAX_SURFACES {
        assert_eq!(s.publish(&px, &meta(id, 1, 1, 8, 8)), 0, "window {id}");
    }
    assert_eq!(
        s.publish(&px, &meta(99, 1, 1, 8, 8)),
        -libc::ENOSPC,
        "16 windows at most"
    );
    assert_eq!(s.publish_desktop(&px, 8, 8, 32), 0, "the desktop still has its entry");
}

fn input(c: RawFd, ev: beringia_input_event) {
    let m = bgr_link2_input {
        type_: BGR_LINK2_INPUT,
        surface_id: 0,
        reserved: 0,
        event: ev,
    };
    assert_eq!(send(c, bytes(&m), None), 0);
}

#[test]
fn input_record_is_written_to_the_device() {
    let d = Dir::new("input");
    let dev = format!("{}/input", d.0);
    std::fs::write(&dev, b"").unwrap();
    let mut s = Link2Server::create(&d.sock(), uid()).unwrap();
    s.set_input_device(&dev);
    let mut acks = Vec::new();
    let c = hello(&d.sock());
    next(c, &mut s, &mut acks); // SETUP
    let ev = beringia_input_event {
        type_: BERINGIA_INPUT_POINTER,
        code: 0,
        x: 1234,
        y: 32767,
        buttons: 1,
        down: 0,
        timestamp: 0x0102_0304_0506_0708,
    };
    input(c, ev);
    settle(&mut s, &mut acks);
    let got = std::fs::read(&dev).unwrap();
    assert_eq!(got, bytes(&ev), "exactly the event's 32 bytes");
    let st = s.stats();
    assert_eq!((st.inputs, st.input_invalid, st.input_errors), (1, 0, 0));
}

#[test]
fn invalid_input_is_counted_not_written() {
    let d = Dir::new("badinput");
    let dev = format!("{}/input", d.0);
    std::fs::write(&dev, b"").unwrap();
    let mut s = Link2Server::create(&d.sock(), uid()).unwrap();
    s.set_input_device(&dev);
    let mut acks = Vec::new();
    let c = hello(&d.sock());
    next(c, &mut s, &mut acks); // SETUP
    let bad = [
        beringia_input_event {
            type_: 9,
            ..Default::default()
        },
        // a key: a usage past the keyboard's report, a down that is not 0 or 1, a pointer field set
        beringia_input_event {
            type_: BERINGIA_INPUT_KEY,
            code: 0xe8,
            down: 1,
            ..Default::default()
        },
        beringia_input_event {
            type_: BERINGIA_INPUT_KEY,
            code: 4,
            down: 2,
            ..Default::default()
        },
        beringia_input_event {
            type_: BERINGIA_INPUT_KEY,
            code: 4,
            x: 1,
            ..Default::default()
        },
        // a pointer: off the axes, a button past the third, a down
        beringia_input_event {
            type_: BERINGIA_INPUT_POINTER,
            x: 32768,
            ..Default::default()
        },
        beringia_input_event {
            type_: BERINGIA_INPUT_POINTER,
            buttons: 8,
            ..Default::default()
        },
        beringia_input_event {
            type_: BERINGIA_INPUT_POINTER,
            down: 1,
            ..Default::default()
        },
    ];
    for ev in bad {
        input(c, ev);
    }
    // the edges that are valid: keep the axis and the buttons
    input(
        c,
        beringia_input_event {
            type_: BERINGIA_INPUT_POINTER,
            x: -1,
            y: -1,
            buttons: BERINGIA_INPUT_KEEP,
            ..Default::default()
        },
    );
    settle(&mut s, &mut acks);
    assert_eq!(std::fs::read(&dev).unwrap().len(), 32, "only the valid record");
    let st = s.stats();
    assert_eq!((st.inputs, st.input_invalid), (1, bad.len() as u64));
}

#[test]
fn display_2s_frames_are_a_surface_of_their_own() {
    let d = Dir::new("display2");
    let mut s = Link2Server::create(&d.sock(), uid()).unwrap();
    let mut acks = Vec::new();
    let c = hello(&d.sock());
    let mut pool = None;
    let (w, h) = (64u32, 40u32);
    let px = pixels(6, (w * 4 * h) as usize);
    assert_eq!(s.publish_display2(&px, w, h, w * 4, 99), 0);
    let fr = next_frame(c, &mut s, &mut acks, &mut pool);
    assert_eq!((fr.surface_id, fr.frame, fr.epoch), (BGR_LINK2_DISPLAY2, 1, 1));
    let (fd, size) = pool.expect("the pool came with SETUP");
    // SAFETY: the pool's header page, read-only, unmapped below
    let hdr: bgr_link2_shm = unsafe {
        let base = libc::mmap(
            std::ptr::null_mut(),
            size as usize,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            0,
        );
        let h = std::ptr::read(base as *const bgr_link2_shm);
        libc::munmap(base, size as usize);
        h
    };
    let e = hdr
        .surf
        .iter()
        .find(|e| e.id == BGR_LINK2_DISPLAY2)
        .expect("display 2's entry");
    assert_eq!(e.time, 99, "the frame carries the time gpud was told of it");
    ack(c, BGR_LINK2_DISPLAY2, fr.frame, fr.epoch);
    settle(&mut s, &mut acks);
    assert_eq!(
        s.publish_desktop(&px, w, h, w * 4),
        0,
        "the desktop is surface 0 beside it"
    );
    let fr = next_frame(c, &mut s, &mut acks, &mut pool);
    assert_eq!((fr.surface_id, fr.frame), (0, 1));
    let px2 = pixels(7, (32 * 4 * 20) as usize);
    assert_eq!(
        s.publish_display2(&px2, 32, 20, 32 * 4, 0),
        0,
        "a new size of display 2"
    );
    let fr = next_frame(c, &mut s, &mut acks, &mut pool);
    assert_eq!((fr.surface_id, fr.frame, fr.epoch), (BGR_LINK2_DISPLAY2, 2, 2));
}
