// SPDX-License-Identifier: GPL-2.0-or-later
//! The stage 1 ring alone (was gpu/remote/test/ringtest.c), both sides in one process on a ring in a memfd, doorbells
//! on eventfds: a stream of messages with answers, round trips, a broken counter; and the Rust host against the C
//! guest (native/include/beringia/ring.h, which the kext and the macOS client run), both ways.
use beringia_gpud::cring::CRing;
use beringia_gpud::ring::{data_size, init_header, HDR_PAGE};
use beringia_gpud::ringio::{RingIo, Side};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

const DEAD: u32 = beringia_abi::BERINGIA_GPU_DEAD;

struct Mem {
    base: *mut u8,
    size: u64,
}
unsafe impl Send for Mem {}
unsafe impl Sync for Mem {}

impl Mem {
    fn new(data: u64) -> Mem {
        let size = HDR_PAGE + 2 * data;
        unsafe {
            let fd = libc::memfd_create(c"ringtest".as_ptr(), 0);
            assert!(fd >= 0 && libc::ftruncate(fd, size as i64) == 0);
            let p = libc::mmap(
                std::ptr::null_mut(),
                size as usize,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            assert!(p != libc::MAP_FAILED);
            libc::close(fd);
            init_header(p as *mut u8, data);
            Mem {
                base: p as *mut u8,
                size,
            }
        }
    }
    fn state(&self) -> u32 {
        unsafe { (*(self.base as *const beringia_abi::beringia_gpu_ring_hdr)).state }
    }
}

fn eventfd() -> i32 {
    let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK) };
    assert!(fd >= 0);
    fd
}

fn ring_bell(fd: i32) -> i32 {
    let one = 1u64;
    if unsafe { libc::write(fd, &one as *const u64 as *const libc::c_void, 8) } == 8 {
        0
    } else {
        -1
    }
}

/// Both sides: (guest, host). Each one's kick rings the other's eventfd.
fn pair(m: &Mem) -> (Arc<RingIo>, Arc<RingIo>) {
    let (gbell, hbell) = (eventfd(), eventfd());
    let g = unsafe {
        RingIo::new(
            m.base,
            m.size,
            Side::Guest,
            gbell,
            None,
            Box::new(move || ring_bell(hbell)),
        )
    }
    .unwrap();
    let h = unsafe {
        RingIo::new(
            m.base,
            m.size,
            Side::Host,
            hbell,
            None,
            Box::new(move || ring_bell(gbell)),
        )
    }
    .unwrap();
    (Arc::new(g), Arc::new(h))
}

fn read_all(io: &RingIo, mut p: &mut [u8]) -> bool {
    while !p.is_empty() {
        let k = io.read(p);
        if k == 0 {
            return false;
        }
        p = &mut p[k..];
    }
    true
}

fn pat(i: u64, k: u64) -> u8 {
    (i.wrapping_mul(131).wrapping_add(k * 7).wrapping_add(k >> 9)) as u8
}

fn rnd(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

fn hdr(op: u64, len: u64, req: u64) -> [u8; 24] {
    let mut h = [0u8; 24];
    h[..8].copy_from_slice(&op.to_le_bytes());
    h[8..16].copy_from_slice(&len.to_le_bytes());
    h[16..].copy_from_slice(&req.to_le_bytes());
    h
}

fn msgs() -> u64 {
    if std::env::var_os("BERINGIA_RINGTEST_FULL").is_some() {
        20000
    } else {
        2000
    }
}

#[test]
fn data_size_follows_t1() {
    assert_eq!(data_size(HDR_PAGE + 2 * (64 << 10)), 64 << 10);
    assert_eq!(data_size(HDR_PAGE + 2 * (4 << 20)), 4 << 20);
    assert_eq!(data_size(HDR_PAGE + 2 * (32 << 10)), 0); // too small
    assert_eq!(data_size(HDR_PAGE + 2 * (8 << 20)), 0); // too large
    assert_eq!(data_size(HDR_PAGE + 2 * (96 << 10)), 0); // not a power of two
    assert_eq!(data_size(HDR_PAGE + 2 * (64 << 10) + 8), 0);
}

/// ringtest 1: the guest sends messages of 0 to 300000 bytes (most not a multiple of 8, many longer than the 64 KiB
/// ring); the host checks every byte and answers every fourth with 0 to 100000 bytes, which the guest's reader checks.
#[test]
fn stream_both_ways_with_answers() {
    let m = Mem::new(64 << 10);
    let (g, h) = pair(&m);
    let n = msgs();
    let host = {
        let h = h.clone();
        std::thread::spawn(move || {
            let mut s = 99u64;
            let mut buf = vec![0u8; 300_008];
            for i in 0..n {
                let mut mh = [0u8; 24];
                assert!(read_all(&h, &mut mh), "host: the ring ended at message {i}");
                let op = u64::from_le_bytes(mh[..8].try_into().unwrap());
                let len = u64::from_le_bytes(mh[8..16].try_into().unwrap());
                let req = u64::from_le_bytes(mh[16..].try_into().unwrap());
                assert_eq!(op, i);
                assert!(read_all(&h, &mut buf[..len as usize]));
                assert!((0..len).all(|k| buf[k as usize] == pat(i, k)), "host: message {i}");
                if req != 0 {
                    let alen = rnd(&mut s) % 100_001;
                    for k in 0..alen {
                        buf[k as usize] = pat(req + 1_000_000, k);
                    }
                    let mut a = [0u8; 16];
                    a[..8].copy_from_slice(&req.to_le_bytes());
                    a[8..].copy_from_slice(&alen.to_le_bytes());
                    h.write(&a).unwrap(); // as server.c's answer2: header and body apart
                    h.write(&buf[..alen as usize]).unwrap();
                }
            }
        })
    };
    let answers = n.div_ceil(4);
    let reader = {
        let g = g.clone();
        std::thread::spawn(move || {
            let mut b = vec![0u8; 100_008];
            for i in 0..answers {
                let mut a = [0u8; 16];
                assert!(read_all(&g, &mut a), "guest: answer {i}");
                let req = u64::from_le_bytes(a[..8].try_into().unwrap());
                let len = u64::from_le_bytes(a[8..].try_into().unwrap());
                assert!(len <= 100_000 && read_all(&g, &mut b[..len as usize]));
                assert!(
                    (0..len).all(|k| b[k as usize] == pat(req + 1_000_000, k)),
                    "guest: answer {i}"
                );
            }
        })
    };
    let mut s = 7u64;
    let mut buf = vec![0u8; 300_008];
    for i in 0..n {
        let len = rnd(&mut s) % 300_001;
        for k in 0..len {
            buf[k as usize] = pat(i, k);
        }
        let req = if i % 4 == 0 { i + 1 } else { 0 };
        g.write(&hdr(i, len, req)).unwrap();
        g.write(&buf[..len as usize]).unwrap();
    }
    host.join().unwrap();
    reader.join().unwrap();
}

/// ringtest 2: a header-only message and an empty answer, round trips, spinning and not.
#[test]
fn round_trips() {
    for spin in [true, false] {
        let m = Mem::new(64 << 10);
        let (g, h) = pair(&m);
        let ns = if spin { 50_000 } else { 0 };
        g.set_spin_ns(ns);
        h.set_spin_ns(ns);
        let pings = 10_000u64;
        let echo = {
            let h = h.clone();
            std::thread::spawn(move || {
                for _ in 0..pings {
                    let mut mh = [0u8; 24];
                    if !read_all(&h, &mut mh) {
                        return;
                    }
                    let mut a = [0u8; 16];
                    a[..8].copy_from_slice(&mh[16..]);
                    h.write(&a).unwrap();
                }
            })
        };
        let mut t = Vec::with_capacity(pings as usize);
        for i in 0..pings {
            let t0 = Instant::now();
            g.write(&hdr(1, 0, i + 1)).unwrap();
            let mut a = [0u8; 16];
            assert!(read_all(&g, &mut a));
            assert_eq!(u64::from_le_bytes(a[..8].try_into().unwrap()), i + 1);
            t.push(t0.elapsed().as_nanos() as u64);
        }
        echo.join().unwrap();
        t.sort_unstable();
        eprintln!(
            "round trip (spin {spin}): p50 {} us, p99 {} us",
            t[t.len() / 2] / 1000,
            t[t.len() * 99 / 100] / 1000
        );
    }
}

/// ringtest 3: a guest head more than data_size past the host's tail makes the host's read fail and the ring DEAD;
/// the guest then cannot write.
#[test]
fn broken_counter_marks_dead() {
    let data = 64 << 10;
    let m = Mem::new(data);
    let (g, h) = pair(&m);
    unsafe {
        let hd = m.base as *mut beringia_abi::beringia_gpu_ring_hdr;
        (*(std::ptr::addr_of_mut!((*hd).tx_head) as *const AtomicU64)).store(data + 8, Ordering::Release);
    }
    let mut x = [0u8; 8];
    assert_eq!(h.read(&mut x), 0);
    assert_eq!(m.state(), DEAD);
    assert!(g.write(&[0u8; 24]).is_err());
}

/// The plan's review focus 4: one producer and one consumer thread, a million small messages, none lost or reordered.
#[test]
fn ring_concurrent_producer_consumer() {
    let m = Mem::new(64 << 10);
    let (g, h) = pair(&m);
    let n = if std::env::var_os("BERINGIA_RINGTEST_FULL").is_some() {
        1_000_000
    } else {
        200_000
    };
    let consumer = std::thread::spawn(move || {
        for i in 0..n {
            let mut mh = [0u8; 24];
            assert!(read_all(&h, &mut mh));
            let mut body = [0u8; 5];
            assert!(read_all(&h, &mut body));
            assert_eq!(u64::from_le_bytes(mh[..8].try_into().unwrap()), i);
            assert_eq!(body, [(i % 251) as u8; 5]);
        }
    });
    for i in 0..n {
        g.write(&hdr(i, 5, 0)).unwrap();
        g.write(&[(i % 251) as u8; 5]).unwrap();
    }
    consumer.join().unwrap();
}

/// The C guest (ring.h) writes a stream; the Rust host reads and checks it.
#[test]
fn c_guest_to_rust_host() {
    let m = Arc::new(Mem::new(64 << 10));
    let hbell = eventfd();
    let gbell = eventfd();
    let h = unsafe {
        RingIo::new(
            m.base,
            m.size,
            Side::Host,
            hbell,
            None,
            Box::new(move || ring_bell(gbell)),
        )
    }
    .unwrap();
    let n = msgs();
    let done = Arc::new(AtomicU64::new(0));
    let host = {
        let done = done.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 300_008];
            for i in 0..n {
                let mut mh = [0u8; 24];
                assert!(read_all(&h, &mut mh));
                let len = u64::from_le_bytes(mh[8..16].try_into().unwrap());
                assert_eq!(u64::from_le_bytes(mh[..8].try_into().unwrap()), i);
                assert!(read_all(&h, &mut buf[..len as usize]));
                assert!(
                    (0..len).all(|k| buf[k as usize] == pat(i, k)),
                    "host: message {i} from the C guest"
                );
                done.store(i + 1, Ordering::Release);
            }
        })
    };
    let mut c = unsafe { CRing::attach(m.base, m.size, true) }.unwrap();
    let mut s = 7u64;
    let mut buf = vec![0u8; 300_008];
    for i in 0..n {
        let len = rnd(&mut s) % 300_001;
        for k in 0..len {
            buf[k as usize] = pat(i, k);
        }
        let mut msg = hdr(i, len, 0).to_vec();
        msg.extend_from_slice(&buf[..len as usize]);
        let mut off = 0;
        while off < msg.len() || c.pad_pending() {
            off += c.write(&msg[off..]);
            if c.publish() {
                ring_bell(hbell);
            }
            if off < msg.len() || c.pad_pending() {
                std::thread::yield_now();
            }
        }
    }
    host.join().unwrap();
    assert_eq!(done.load(Ordering::Acquire), n);
}

/// The Rust host writes answers; the C guest (ring.h) reads and checks them.
#[test]
fn rust_host_to_c_guest() {
    let m = Arc::new(Mem::new(64 << 10));
    let (hbell, gbell) = (eventfd(), eventfd());
    let h = Arc::new(
        unsafe {
            RingIo::new(
                m.base,
                m.size,
                Side::Host,
                hbell,
                None,
                Box::new(move || ring_bell(gbell)),
            )
        }
        .unwrap(),
    );
    let n = msgs();
    let writer = {
        let h = h.clone();
        std::thread::spawn(move || {
            let mut s = 99u64;
            let mut buf = vec![0u8; 100_008];
            for i in 0..n {
                let len = rnd(&mut s) % 100_001;
                for k in 0..len {
                    buf[k as usize] = pat(i + 1_000_000, k);
                }
                let mut a = [0u8; 16];
                a[..8].copy_from_slice(&(i + 1).to_le_bytes());
                a[8..].copy_from_slice(&len.to_le_bytes());
                h.write(&a).unwrap();
                h.write(&buf[..len as usize]).unwrap();
            }
        })
    };
    let mut c = unsafe { CRing::attach(m.base, m.size, true) }.unwrap();
    let mut stream: Vec<u8> = Vec::new();
    let mut tmp = vec![0u8; 1 << 16];
    for i in 0..n {
        let need = |stream: &Vec<u8>| -> Option<usize> {
            if stream.len() < 16 {
                return None;
            }
            let len = u64::from_le_bytes(stream[8..16].try_into().unwrap()) as usize;
            (stream.len() >= 16 + len).then_some(16 + len)
        };
        while need(&stream).is_none() {
            let k = c.read(&mut tmp);
            stream.extend_from_slice(&tmp[..k]);
            if c.consumed() {
                ring_bell(hbell);
            }
            if k == 0 {
                std::thread::yield_now();
            }
        }
        let end = need(&stream).unwrap();
        assert_eq!(u64::from_le_bytes(stream[..8].try_into().unwrap()), i + 1);
        assert!(
            stream[16..end]
                .iter()
                .enumerate()
                .all(|(k, &b)| b == pat(i + 1_000_000, k as u64)),
            "C guest: answer {i}"
        );
        stream.drain(..end);
    }
    writer.join().unwrap();
}

#[test]
fn stats_line_as_the_c_gpud_printed_it() {
    let m = Mem::new(64 << 10);
    let (g, _h) = pair(&m);
    g.write(&hdr(1, 0, 0)).unwrap();
    let s = g.stats();
    assert!(s.starts_with("ring guest: 0 bytes in, 24 out, "), "{s}");
    assert!(
        s.contains(" doorbells rung, ") && s.contains(" sleeps (") && s.contains(" for room), "),
        "{s}"
    );
    assert!(
        s.contains(" wake-ups (") && s.contains(" with nothing to do), spin "),
        "{s}"
    );
    assert!(s.ends_with(" us"), "{s}");
}
