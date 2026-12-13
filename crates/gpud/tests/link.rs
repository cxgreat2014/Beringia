// SPDX-License-Identifier: GPL-2.0-or-later
//! The viewer link's daemon end (src/display/link.rs) against a viewer written from native/include/beringia/link.h:
//! HELLO -> SETUP with the pool's memfd -> FRAME doorbells, the pixels read from the slot the header names; a new
//! geometry's new pool and SETUP; a viewer of another version refused; a live socket not taken over, a stale one
//! replaced; BYE and the socket unlinked when the server goes. (tools/viewer's C client is exercised against it by the
//! boot's end-to-end check.)
use beringia_gpud::display::link::LinkServer;
use beringia_gpud::loopdev::{recv_fds, send_fds};
use beringia_wire::{
    bgr_link_bye, bgr_link_frame, bgr_link_hello, bgr_link_setup, bgr_link_shm, BGR_LINK_BYE, BGR_LINK_BYE_SERVER_EXIT,
    BGR_LINK_BYE_VERSION, BGR_LINK_FMT_XRGB8888, BGR_LINK_FRAME, BGR_LINK_HDR, BGR_LINK_HELLO, BGR_LINK_MAGIC,
    BGR_LINK_SETUP, BGR_LINK_SLOTS, BGR_LINK_VERSION,
};
use std::mem::size_of;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

fn uid() -> u32 {
    // SAFETY: getuid
    unsafe { libc::getuid() }
}

fn tmpdir(name: &str) -> String {
    let d = std::env::temp_dir().join(format!("gpud-link-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir(&d).unwrap();
    d.to_string_lossy().into_owned()
}

fn bytes<T>(v: &T) -> &[u8] {
    // SAFETY: a repr(C) message viewed as bytes
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, size_of::<T>()) }
}

fn connect(path: &str) -> RawFd {
    // SAFETY: a socket connected to path
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0);
        let mut sa: libc::sockaddr_un = std::mem::zeroed();
        sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (i, b) in path.bytes().enumerate() {
            sa.sun_path[i] = b as libc::c_char;
        }
        let r = libc::connect(
            fd,
            &sa as *const _ as *const libc::sockaddr,
            size_of::<libc::sockaddr_un>() as u32,
        );
        assert_eq!(r, 0, "connect {path}: {}", std::io::Error::last_os_error());
        fd
    }
}

fn hello(fd: RawFd, version: u32) {
    let h = bgr_link_hello {
        type_: BGR_LINK_HELLO,
        version,
        flags: 0,
        reserved: 0,
    };
    send_fds(fd, bytes(&h), &[], libc::MSG_NOSIGNAL).unwrap();
}

/// The next message (and its fd), waiting at most 2 s while `serve` turns the server's loop.
fn next(fd: RawFd, serve: &mut dyn FnMut()) -> (Vec<u8>, Option<RawFd>) {
    let t0 = Instant::now();
    loop {
        serve();
        let mut buf = [0u8; 256];
        match recv_fds(fd, &mut buf, 1, libc::MSG_DONTWAIT) {
            Ok((n, fds)) => return (buf[..n].to_vec(), fds.first().copied()),
            Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => {}
            Err(e) => panic!("recv: {e}"),
        }
        assert!(t0.elapsed() < Duration::from_secs(2), "no message");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn read<T: Copy>(b: &[u8]) -> T {
    assert!(b.len() >= size_of::<T>(), "a short message: {} bytes", b.len());
    // SAFETY: at least size_of::<T>() bytes of a repr(C) message
    unsafe { std::ptr::read_unaligned(b.as_ptr() as *const T) }
}

fn pattern(frame: u32, w: u32, h: u32, stride: u32) -> Vec<u8> {
    let mut v = vec![0u8; (stride * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let px = 0xff00_0000u32 | ((frame & 0xff) << 16) | ((y & 0xff) << 8) | (x & 0xff);
            let o = (y * stride + x * 4) as usize;
            v[o..o + 4].copy_from_slice(&px.to_le_bytes());
        }
    }
    v
}

fn serve(s: &mut LinkServer) {
    let mut pf = s.pollfds();
    // SAFETY: poll over pf
    unsafe { libc::poll(pf.as_mut_ptr(), pf.len() as libc::nfds_t, 1) };
    s.polled(&pf);
}

/// The pixels of the frame the pool's header names, as a viewer copies them (the seqlock: slot, then frame).
fn frame_pixels(base: *const u8, w: u32, h: u32) -> (u64, Vec<u8>) {
    let hdr = base as *const bgr_link_shm;
    // SAFETY: the pool's header and slots, mapped read-only
    unsafe {
        let frame = (*(std::ptr::addr_of!((*hdr).frame) as *const AtomicU64)).load(Ordering::Acquire);
        let slot = (*(std::ptr::addr_of!((*hdr).slot) as *const AtomicU32)).load(Ordering::Acquire);
        let stride = (*hdr).stride;
        let off = (*hdr).offset[slot as usize] as usize;
        let mut out = vec![0u8; (w * 4 * h) as usize];
        for y in 0..h as usize {
            std::ptr::copy_nonoverlapping(
                base.add(off + y * stride as usize),
                out.as_mut_ptr().add(y * w as usize * 4),
                w as usize * 4,
            );
        }
        (frame, out)
    }
}

#[test]
fn a_viewer_gets_the_pool_and_each_frame() {
    let dir = tmpdir("frames");
    let path = format!("{dir}/viewer.sock");
    let mut s = LinkServer::create(&path, uid()).unwrap();
    let (w, h, stride) = (128u32, 64u32, 128u32 * 4 + 64);
    // a pool before any viewer: the viewer's SETUP comes with HELLO
    assert_eq!(
        s.publish(&pattern(1, w, h, stride), w, h, stride, BGR_LINK_FMT_XRGB8888, 7, 70, 0),
        0
    );
    let c = connect(&path);
    hello(c, BGR_LINK_VERSION);
    let (m, fd) = next(c, &mut || serve(&mut s));
    let setup: bgr_link_setup = read(&m);
    assert_eq!((setup.type_, setup.version), (BGR_LINK_SETUP, BGR_LINK_VERSION));
    assert_eq!(
        (setup.width, setup.height, setup.stride, setup.format),
        (w, h, stride, BGR_LINK_FMT_XRGB8888)
    );
    assert_eq!(
        (setup.nslots, setup.hdr_size, setup.frame, setup.seq),
        (BGR_LINK_SLOTS, BGR_LINK_HDR, 1, 7)
    );
    let slot = ((stride * h) as u64).div_ceil(4096) * 4096;
    assert_eq!(
        (setup.slot_size, setup.map_size),
        (slot, BGR_LINK_HDR as u64 + BGR_LINK_SLOTS as u64 * slot)
    );
    let fd = fd.expect("SETUP carries the pool's fd");
    // SAFETY: the pool, mapped read-only as the viewer does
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
    assert_ne!(base as *mut libc::c_void, libc::MAP_FAILED);
    // SAFETY: the header
    let hdr: bgr_link_shm = unsafe { std::ptr::read(base as *const bgr_link_shm) };
    assert_eq!(
        (hdr.magic, hdr.version, hdr.vbl, hdr.publishes),
        (BGR_LINK_MAGIC, BGR_LINK_VERSION, 70, 1)
    );
    let (frame, px) = frame_pixels(base, w, h);
    assert_eq!(frame, 1);
    assert_eq!(px, pattern(1, w, h, w * 4), "the first frame's pixels, row by row");
    for f in 2..=4u32 {
        assert_eq!(
            s.publish(
                &pattern(f, w, h, stride),
                w,
                h,
                stride,
                BGR_LINK_FMT_XRGB8888,
                f as u64,
                0,
                0
            ),
            0
        );
        let (m, _) = next(c, &mut || serve(&mut s));
        let fr: bgr_link_frame = read(&m);
        assert_eq!((fr.type_, fr.frame), (BGR_LINK_FRAME, f as u64));
        let (frame, px) = frame_pixels(base, w, h);
        assert_eq!(frame, f as u64);
        assert_eq!(px, pattern(f, w, h, w * 4), "frame {f}'s pixels");
    }
    assert!(
        s.stats()
            .starts_with("link: 1 client, 4 published, 3 doorbells, 0 dropped"),
        "{}",
        s.stats()
    );
    // another geometry: a new pool and a new SETUP before its doorbell
    let (w2, h2) = (64u32, 32u32);
    assert_eq!(
        s.publish(
            &pattern(9, w2, h2, w2 * 4),
            w2,
            h2,
            w2 * 4,
            BGR_LINK_FMT_XRGB8888,
            9,
            0,
            0
        ),
        0
    );
    let (m, fd2) = next(c, &mut || serve(&mut s));
    let setup2: bgr_link_setup = read(&m);
    assert_eq!(
        (setup2.type_, setup2.width, setup2.height, setup2.frame),
        (BGR_LINK_SETUP, w2, h2, 0)
    );
    assert!(fd2.is_some());
    let (m, _) = next(c, &mut || serve(&mut s));
    assert_eq!(read::<bgr_link_frame>(&m).frame, 1, "the new pool's first frame");
    // a format the pool has not got is refused, not published
    assert_eq!(
        s.publish(&pattern(1, w2, h2, w2 * 4), w2, h2, w2 * 4, 99, 10, 0, 0),
        -libc::EINVAL
    );
    drop(s);
    let (m, _) = next(c, &mut || {});
    let bye: bgr_link_bye = read(&m);
    assert_eq!((bye.type_, bye.reason), (BGR_LINK_BYE, BGR_LINK_BYE_SERVER_EXIT));
    assert!(!std::path::Path::new(&path).exists(), "the socket goes with the server");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_viewer_of_another_version_is_refused() {
    let dir = tmpdir("version");
    let path = format!("{dir}/viewer.sock");
    let mut s = LinkServer::create(&path, uid()).unwrap();
    let c = connect(&path);
    hello(c, BGR_LINK_VERSION + 1);
    let (m, _) = next(c, &mut || serve(&mut s));
    let bye: bgr_link_bye = read(&m);
    assert_eq!((bye.type_, bye.reason), (BGR_LINK_BYE, BGR_LINK_BYE_VERSION));
    assert!(s.stats().starts_with("link: 0 clients"), "{}", s.stats());
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_live_socket_is_not_taken_over_and_a_stale_one_is() {
    let dir = tmpdir("stale");
    let path = format!("{dir}/viewer.sock");
    let s = LinkServer::create(&path, uid()).unwrap();
    let e = LinkServer::create(&path, uid())
        .err()
        .expect("a second daemon on a live socket");
    assert!(e.contains("another daemon serves it"), "{e}");
    // a socket left by a daemon that died: bound, never listened on, nobody answers
    drop(s);
    // SAFETY: a socket bound at path and closed without unlinking it
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET, 0);
        let mut sa: libc::sockaddr_un = std::mem::zeroed();
        sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (i, b) in path.bytes().enumerate() {
            sa.sun_path[i] = b as libc::c_char;
        }
        assert_eq!(
            libc::bind(
                fd,
                &sa as *const _ as *const libc::sockaddr,
                size_of::<libc::sockaddr_un>() as u32
            ),
            0
        );
        libc::close(fd);
    }
    assert!(std::path::Path::new(&path).exists());
    let s = LinkServer::create(&path, uid()).expect("a stale socket is replaced");
    drop(s);
    std::fs::write(&path, b"not a socket").unwrap();
    let e = LinkServer::create(&path, uid()).err().unwrap();
    assert!(e.contains("is not a socket"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}
