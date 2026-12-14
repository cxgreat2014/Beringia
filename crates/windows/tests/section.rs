// SPDX-License-Identifier: GPL-2.0-only
//! Opening the VAIL v2 section on Windows (src/section.rs, src/vail.rs): the test makes a pagefile section in this
//! session's BaseNamedObjects and writes it as beringia-relay does; the checks of vail-map2.exe (the first phase of
//! vail2_present_test.py; both in experiments/windows-display or removed), each with a test. Run by cargo xtask test-windows.
#![cfg(windows)]
mod common;

use beringia_windows::section::Section;
use beringia_wire::vail2_global;
use common::{surface, Producer};

fn header(p: &Producer) -> *mut vail2_global {
    p.base as *mut vail2_global
}

fn err(name: &str) -> String {
    match Section::open(name) {
        Ok(_) => panic!("{name} opened"),
        Err(e) => e,
    }
}

#[test]
fn surfaces_are_listed() {
    let p = Producer::new("list", 0x9000);
    let a = surface(101, 11, 64, 32, (11, -7));
    let b = surface(202, 22, 48, 24, (300, 42));
    p.publish(0, 0x1000, &a, 41);
    p.publish(1, 0x5000, &b, 7);
    let s = Section::open(&p.name).unwrap();
    let v = s.view();
    assert_eq!(v.bytes(), 0x9000);
    assert_eq!(v.live(), vec![(0, 101), (1, 202)]);
    let sa = v.latest(0).unwrap();
    assert_eq!(
        (
            sa.id,
            sa.window_id,
            sa.window_x,
            sa.window_y,
            sa.epoch,
            sa.width,
            sa.height,
            sa.frame,
            sa.slot
        ),
        (101, 7101, 11, -7, 11, 64, 32, 41, 1)
    );
    assert!(v.pixels(&sa).iter().all(|&x| x == 41));
    let sb = v.latest(1).unwrap();
    assert_eq!(
        (sb.id, sb.width, sb.height, sb.frame, sb.window_x, sb.window_y),
        (202, 48, 24, 7, 300, 42)
    );
}

#[test]
fn missing_section() {
    assert!(err(&format!("beringia-test-none-{}", std::process::id())).contains("NtOpenSection"));
}

#[test]
fn bad_magic() {
    let p = Producer::new("magic", 0x9000);
    unsafe { (*header(&p)).magic = 0x1234 };
    assert!(err(&p.name).contains("magic 0x1234"));
}

#[test]
fn bad_version() {
    let p = Producer::new("version", 0x9000);
    unsafe { (*header(&p)).version = 3 };
    assert!(err(&p.name).contains("version 3"));
}

#[test]
fn size_over_256_mib() {
    let p = Producer::new("big", 0x9000);
    unsafe { (*header(&p)).bytes = (256 << 20) + 4096 };
    assert!(err(&p.name).contains("outside"));
}

#[test]
fn size_over_the_mapping() {
    let p = Producer::new("over", 0x9000);
    unsafe { (*header(&p)).bytes = 0x20000 };
    assert!(err(&p.name).contains("the mapping has"));
}

#[test]
fn slot_out_of_bounds() {
    let p = Producer::new("slot", 0x9000);
    p.publish(0, 0x6000, &surface(101, 1, 64, 32, (0, 0)), 2); // slot 0 fits, slot 1 ends past 0x9000
    assert!(err(&p.name).contains("slot outside"));
}
