// SPDX-License-Identifier: GPL-2.0-or-later
//! beringia-gpud's loopback device (src/device.rs, `loop:PATH`) with the guest's side of it (src/loopdev.rs): what the
//! daemon sees is what /dev/beringia-gpu gives it (records, mappings, doorbells), and the host's rules hold (an unknown
//! flag is refused, a closed ring is CLOSED, a hang-up is a CLOSE).
use beringia_abi::{BERINGIA_GPU_CLOSED, BERINGIA_GPU_OPEN_DISPLAY};
use beringia_gpud::device::{Device, Rec};
use beringia_gpud::loopdev::open_loop;
use beringia_wire::{
    beringia_gpu_rec_type_BERINGIA_GPU_REC_CLOSE as CLOSE, beringia_gpu_rec_type_BERINGIA_GPU_REC_OPEN as OPEN,
};
use std::time::{Duration, Instant};

fn sock(name: &str) -> String {
    let d = std::env::temp_dir().join(format!("gpud-dev-{}-{name}", std::process::id()));
    d.to_str().unwrap().to_string()
}

/// The device's next record, polling for up to 5 s.
fn next(d: &mut Device) -> Option<Rec> {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) {
        if let Some(r) = d.next_record().unwrap() {
            return Some(r);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    None
}

#[test]
fn an_open_is_a_record_and_a_mapping() {
    let p = sock("open");
    let mut d = Device::open(&format!("loop:{p}")).unwrap();
    let client = {
        let p = p.clone();
        std::thread::spawn(move || open_loop(&p, 64 << 10, BERINGIA_GPU_OPEN_DISPLAY))
    };
    let rec = next(&mut d).expect("an OPEN record");
    assert_eq!(
        (rec.type_, rec.ring_size, rec.flags),
        (OPEN, 4096 + 2 * (64 << 10), BERINGIA_GPU_OPEN_DISPLAY)
    );
    let ring = client.join().unwrap().expect("the client's ring");
    assert!(d.map(rec.id, 4096).is_some());
    assert!(d.bell(rec.id).is_some());
    // the daemon lets go of it: the host marks it CLOSED
    assert_eq!(d.closed(rec.id), 0);
    assert_eq!(ring.io.state(), BERINGIA_GPU_CLOSED);
}

#[test]
fn an_unknown_flag_is_refused() {
    let p = sock("flag");
    let mut d = Device::open(&format!("loop:{p}")).unwrap();
    let client = {
        let p = p.clone();
        std::thread::spawn(move || open_loop(&p, 64 << 10, 4))
    };
    let t0 = Instant::now();
    while !client.is_finished() && t0.elapsed() < Duration::from_secs(5) {
        assert!(d.next_record().unwrap().is_none(), "no record for a refused open");
        std::thread::sleep(Duration::from_millis(1));
    }
    let err = client.join().unwrap().err().expect("refused");
    assert_eq!(err.raw_os_error(), Some(libc::EINVAL));
}

#[test]
fn a_hang_up_is_a_close() {
    let p = sock("hangup");
    let mut d = Device::open(&format!("loop:{p}")).unwrap();
    let client = {
        let p = p.clone();
        std::thread::spawn(move || open_loop(&p, 64 << 10, 0))
    };
    let rec = next(&mut d).expect("an OPEN record");
    drop(client.join().unwrap().unwrap()); // the client's process went: its socket hangs up
    let rec2 = next(&mut d).expect("a CLOSE record");
    assert_eq!((rec2.type_, rec2.id), (CLOSE, rec.id));
}

#[test]
fn a_ring_of_a_size_t1_does_not_allow_is_not_made() {
    let p = sock("size");
    let _d = Device::open(&format!("loop:{p}")).unwrap();
    let err = open_loop(&p, 96 << 10, 0).err().expect("refused");
    assert_eq!(err.raw_os_error(), Some(libc::EINVAL));
}
