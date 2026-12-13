// SPDX-License-Identifier: GPL-2.0-or-later
//! The capture surface registry (src/capture/surface.rs; was gpu/remote/test/capture_surface_test.c) with a fake sink
//! and clock: frames of 8 chunks of 1 KiB, 64x32 BGRA.
use beringia_gpud::capture::checksum;
use beringia_gpud::capture::surface::{Publish, Registry, Sink, Stats, STALL_NS};
use beringia_wire::{bgr_capture_frame, capture_frame_meta, BGR_CAPTURE_FMT_BGRA};

const SURFACE: u32 = 7;
const RING: u32 = 3;
const EPOCH: u64 = 5;
const CHUNKS: usize = 8;
const CHUNK_BYTES: usize = 1024;
const FRAME_BYTES: usize = CHUNKS * CHUNK_BYTES;

#[derive(Default)]
struct Fake {
    ack_inside: bool, // acknowledge in publish, as gpud's capture-only test sink does
    published: Vec<(capture_frame_meta, u64)>,
    unmaps: Vec<(u32, u64)>,
}

impl Sink for Fake {
    fn publish(&mut self, m: &capture_frame_meta, pixels: &[u8]) -> Publish {
        self.published
            .push((*m, checksum(&pixels[..m.stride as usize * m.height as usize])));
        if self.ack_inside {
            Publish::Acked
        } else {
            Publish::Taken
        }
    }
    fn unmap(&mut self, surface_id: u32, epoch: u64) {
        self.unmaps.push((surface_id, epoch));
    }
}

fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

fn fill(seed: u8) -> Vec<u8> {
    (0..FRAME_BYTES).map(|i| (i as u32 * 37 + seed as u32) as u8).collect()
}

/// Which frame a chunk is of: its ring, surface, frame number and epoch.
#[derive(Clone, Copy)]
struct Of(u32, u32, u64, u64);

fn chunk(r: &mut Registry, f: &mut Fake, Of(ring, sid, frame, epoch): Of, src: &[u8], idx: usize) {
    let m = bgr_capture_frame {
        meta: capture_frame_meta {
            surface_id: sid,
            window_id: 11,
            window_x: -7,
            window_y: 19,
            frame,
            epoch,
            display_time: 1_000_000 + frame,
            width: 64,
            height: 32,
            stride: 256,
            format: BGR_CAPTURE_FMT_BGRA,
            dirty_x: 1,
            dirty_y: 2,
            dirty_w: 3,
            dirty_h: 4,
        },
        total_len: FRAME_BYTES as u64,
        offset: (idx * CHUNK_BYTES) as u64,
        len: CHUNK_BYTES as u32,
        flags: 0,
    };
    r.chunk(ring, &m, &src[idx * CHUNK_BYTES..], f).unwrap();
}

/// Every chunk, or all but `skip`.
fn frame_ring(r: &mut Registry, f: &mut Fake, of: Of, src: &[u8], skip: Option<usize>) {
    for i in (0..CHUNKS).filter(|&i| Some(i) != skip) {
        chunk(r, f, of, src, i);
    }
}

fn frame(r: &mut Registry, f: &mut Fake, sid: u32, fr: u64, epoch: u64, src: &[u8]) {
    frame_ring(r, f, Of(RING, sid, fr, epoch), src, None);
}

#[test]
fn one_frame_of_eight_chunks_is_published_as_sent() {
    let (mut r, mut f) = (Registry::default(), Fake::default());
    let src = fill(1);
    frame(&mut r, &mut f, SURFACE, 100, EPOCH, &src);
    assert_eq!(f.published.len(), 1);
    let (m, sum) = f.published[0];
    assert_eq!(
        (m.surface_id, m.window_id, m.window_x, m.window_y, m.frame, m.epoch),
        (SURFACE, 11, -7, 19, 100, EPOCH)
    );
    assert_eq!((m.display_time, m.width, m.height, m.stride), (1_000_100, 64, 32, 256));
    assert_eq!((m.dirty_x, m.dirty_y, m.dirty_w, m.dirty_h), (1, 2, 3, 4));
    assert_eq!(sum, checksum(&src));
    assert_eq!(
        r.stats(),
        Stats {
            surfaces: 1,
            ..Default::default()
        }
    );
}

#[test]
fn a_frame_missing_a_chunk_is_not_published() {
    let (mut r, mut f) = (Registry::default(), Fake::default());
    frame_ring(&mut r, &mut f, Of(RING, SURFACE, 101, EPOCH), &fill(2), Some(3));
    assert!(f.published.is_empty());
    assert_eq!(r.stats().partial, 0);
}

#[test]
fn a_new_frame_discards_the_partial_one() {
    let (mut r, mut f) = (Registry::default(), Fake::default());
    let (a, b) = (fill(3), fill(4));
    for i in 0..4 {
        chunk(&mut r, &mut f, Of(RING, SURFACE, 102, EPOCH), &a, i);
    }
    assert!(f.published.is_empty());
    frame(&mut r, &mut f, SURFACE, 103, EPOCH, &b);
    assert_eq!(f.published.len(), 1);
    assert_eq!((f.published[0].0.frame, f.published[0].1), (103, checksum(&b)));
    for i in 4..CHUNKS {
        chunk(&mut r, &mut f, Of(RING, SURFACE, 102, EPOCH), &a, i); // the rest of the abandoned frame changes nothing
    }
    assert_eq!(f.published.len(), 1);
    assert_eq!(r.stats().partial, 1);
}

#[test]
fn two_surfaces_assemble_independently() {
    let (mut r, mut f) = (Registry::default(), Fake::default());
    let (a, b) = (fill(5), fill(6));
    for i in 0..CHUNKS {
        chunk(&mut r, &mut f, Of(RING, 21, 110, EPOCH), &a, i);
        chunk(&mut r, &mut f, Of(RING, 22, 220, EPOCH), &b, i);
    }
    let got: Vec<_> = f.published.iter().map(|(m, s)| (m.surface_id, m.frame, *s)).collect();
    assert_eq!(got, vec![(21, 110, checksum(&a)), (22, 220, checksum(&b))]);
    assert_eq!(r.stats().surfaces, 2);
}

#[test]
fn a_third_unacknowledged_frame_is_dropped() {
    let (mut r, mut f) = (Registry::default(), Fake::default());
    let a = fill(7);
    frame(&mut r, &mut f, SURFACE, 120, EPOCH, &a);
    frame(&mut r, &mut f, SURFACE, 121, EPOCH, &a);
    assert_eq!(f.published.len(), 2);
    frame(&mut r, &mut f, SURFACE, 122, EPOCH, &a);
    assert_eq!(f.published.len(), 2, "both slots wait for an ACK");
    assert_eq!(r.stats().dropped, 1);
    r.ack(SURFACE, 121, EPOCH);
    assert_eq!(r.stats().acks, 1);
    frame(&mut r, &mut f, SURFACE, 123, EPOCH, &a);
    assert_eq!(f.published[2].0.frame, 123);
}

#[test]
fn a_new_epoch_discards_the_old_one() {
    let (mut r, mut f) = (Registry::default(), Fake::default());
    let (a, b) = (fill(8), fill(9));
    frame(&mut r, &mut f, SURFACE, 130, EPOCH, &a); // in flight
    for i in 0..2 {
        chunk(&mut r, &mut f, Of(RING, SURFACE, 131, EPOCH), &a, i); // a partial of the old epoch
    }
    frame(&mut r, &mut f, SURFACE, 140, EPOCH + 1, &b); // a new stream
    assert_eq!(f.published.len(), 2);
    assert_eq!(
        (f.published[1].0.frame, f.published[1].0.epoch, f.published[1].1),
        (140, EPOCH + 1, checksum(&b))
    );
    let s = r.stats();
    assert!(s.dropped >= 1 && s.partial >= 1, "{s:?}");
    assert_eq!(f.unmaps, vec![(SURFACE, EPOCH)]);
    r.ack(SURFACE, 130, EPOCH); // too late: that epoch is gone
    assert_eq!(r.stats().acks, 0);
}

#[test]
fn an_unmapped_epoch_is_not_published_again() {
    let (mut r, mut f) = (Registry::default(), Fake::default());
    let a = fill(10);
    frame(&mut r, &mut f, SURFACE, 150, EPOCH, &a);
    r.unmap(SURFACE, EPOCH, &mut f);
    assert_eq!(r.stats().surfaces, 0);
    assert_eq!(f.unmaps, vec![(SURFACE, EPOCH)]);
    frame(&mut r, &mut f, SURFACE, 151, EPOCH, &a);
    assert_eq!(f.published.len(), 1);
    assert_eq!(r.stats().surfaces, 0);
}

#[test]
fn a_presenter_silent_for_500_ms_stalls_its_surface_until_an_ack() {
    let (mut r, mut f) = (Registry::default(), Fake::default());
    let a = fill(11);
    let t0 = now_ns();
    frame(&mut r, &mut f, SURFACE, 160, EPOCH, &a);
    r.tick(t0 + STALL_NS - 100_000_000);
    assert_eq!(r.stats().stalled, 0, "under 500 ms");
    frame(&mut r, &mut f, SURFACE, 161, EPOCH, &a);
    assert_eq!(f.published.len(), 2);
    r.tick(t0 + STALL_NS + 1_000_000_000);
    assert_eq!(r.stats().stalled, 1);
    frame(&mut r, &mut f, SURFACE, 162, EPOCH, &a);
    assert_eq!(f.published.len(), 2, "publishing has stopped");
    assert!(r.stats().dropped >= 1);
    r.ack(SURFACE, 160, EPOCH); // the late ACK clears the stall
    assert_eq!(r.stats().acks, 1);
    frame(&mut r, &mut f, SURFACE, 163, EPOCH, &a);
    assert_eq!(f.published[2].0.frame, 163);
}

#[test]
fn a_sink_that_acknowledges_at_once_reuses_the_two_slots() {
    let (mut r, mut f) = (
        Registry::default(),
        Fake {
            ack_inside: true,
            ..Default::default()
        },
    );
    let a = fill(12);
    for fr in 170..173 {
        frame(&mut r, &mut f, SURFACE, fr, EPOCH, &a);
    }
    assert_eq!(f.published.len(), 3);
    assert_eq!(
        r.stats(),
        Stats {
            surfaces: 1,
            acks: 3,
            ..Default::default()
        }
    );
}

#[test]
fn a_closed_ring_takes_its_surfaces_only() {
    let (mut r, mut f) = (
        Registry::default(),
        Fake {
            ack_inside: true,
            ..Default::default()
        },
    );
    let a = fill(13);
    frame_ring(&mut r, &mut f, Of(RING, 31, 180, EPOCH), &a, None);
    frame_ring(&mut r, &mut f, Of(RING + 1, 32, 181, EPOCH), &a, None);
    assert_eq!(r.stats().surfaces, 2);
    r.ring_closed(RING, &mut f);
    assert_eq!(r.stats().surfaces, 1);
    assert_eq!(f.unmaps, vec![(31, EPOCH)]);
    frame_ring(&mut r, &mut f, Of(RING, 31, 182, EPOCH), &a, None);
    assert_eq!(f.published.len(), 2, "the closed ring's surface is not published again");
    frame_ring(&mut r, &mut f, Of(RING + 1, 32, 183, EPOCH), &a, None);
    assert_eq!((f.published[2].0.surface_id, f.published[2].0.frame), (32, 183));
}

#[test]
fn a_frame_whose_geometry_disagrees_is_dropped_whole() {
    let (mut r, mut f) = (Registry::default(), Fake::default());
    let src = fill(14);
    let bad = |r: &mut Registry, f: &mut Fake, frame: u64, w: u32, h: u32, stride: u32, format: u32, total: usize| {
        let m = bgr_capture_frame {
            meta: capture_frame_meta {
                surface_id: SURFACE,
                frame,
                epoch: EPOCH,
                width: w,
                height: h,
                stride,
                format,
                ..Default::default()
            },
            total_len: total as u64,
            offset: 0,
            len: CHUNK_BYTES as u32,
            flags: 0,
        };
        r.chunk(RING, &m, &src, f).unwrap();
    };
    bad(&mut r, &mut f, 200, 64, 32, 256, BGR_CAPTURE_FMT_BGRA, 4096); // total_len is not stride * height
    bad(&mut r, &mut f, 201, 64, 32, 128, BGR_CAPTURE_FMT_BGRA, 4096); // a stride under one BGRA row
    bad(&mut r, &mut f, 202, 64, 32, 256, 0x4247_5240, FRAME_BYTES); // not the one format defined
    bad(&mut r, &mut f, 203, 0, 32, 256, BGR_CAPTURE_FMT_BGRA, FRAME_BYTES); // a zero dimension
    assert!(f.published.is_empty());
    assert_eq!(r.stats().dropped, 4);
    frame(&mut r, &mut f, SURFACE, 204, EPOCH, &src);
    assert_eq!(
        (f.published[0].0.frame, f.published[0].1),
        (204, checksum(&src)),
        "the surface recovers"
    );
}

#[test]
fn a_malformed_descriptor_is_refused() {
    let (mut r, mut f) = (Registry::default(), Fake::default());
    let m = bgr_capture_frame {
        total_len: 100,
        offset: 90,
        len: 20,
        ..Default::default()
    };
    assert_eq!(
        r.chunk(RING, &m, &[0; 20], &mut f),
        Err(libc::EINVAL),
        "a chunk past total_len"
    );
    let m = bgr_capture_frame {
        total_len: 100,
        offset: 0,
        len: 0,
        ..Default::default()
    };
    assert_eq!(r.chunk(RING, &m, &[], &mut f), Err(libc::EINVAL), "an empty chunk");
}
