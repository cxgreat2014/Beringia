// SPDX-License-Identifier: MIT
//! The sizes and values the C headers assert, as the Rust side sees them.
use beringia_abi::beringia_input_event;
use beringia_wire::*;
use core::mem::size_of;

#[test]
fn sizes_the_headers_assert() {
    assert_eq!(size_of::<bgr_display_hdr>(), 24);
    assert_eq!(size_of::<bgr_display_present>(), 88);
    assert_eq!(size_of::<bgr_display_ans>(), 16);
    assert_eq!(size_of::<bgr_display_presented>(), 24);
    assert_eq!(size_of::<bgr_link_hello>(), 16);
    assert_eq!(size_of::<bgr_link_setup>(), 64);
    assert_eq!(size_of::<bgr_link_frame>(), 16);
    assert_eq!(size_of::<bgr_link_bye>(), 8);
    assert_eq!(size_of::<bgr_link2_surface>(), 88);
    assert_eq!(size_of::<bgr_link2_setup>(), 48);
    assert_eq!(size_of::<bgr_link2_frame>(), 32);
    assert_eq!(size_of::<bgr_link2_ack>(), 24);
    assert!(size_of::<bgr_link2_shm>() <= BGR_LINK2_HDR as usize);
}

#[test]
fn values_the_two_sides_share() {
    assert_eq!(BGR_LINK2_VERSION, 4);
    assert_eq!(VAIL2_VERSION, 4);
    // surface 0 is the desktop, 1..16 the captured windows
    assert_eq!(BGR_LINK2_MAX_SURFACES, 17);
    assert_eq!(VAIL2_MAX_SURFACES, 17);
    assert_eq!(BGR_LINK_MAGIC, 0x4b4c_4742);
    // gpud hands PRESENT.flags straight to the viewer link (was gpud.c's static assertion)
    assert_eq!(BGR_LINK_F_IN_FB, BGR_DISPLAY_IN_FB);
}

#[test]
fn the_host_modules_device() {
    assert_eq!(BERINGIA_GPU_MAX_RINGS, 64);
    assert_eq!(BERINGIA_GPU_RING_STRIDE, 16 << 20);
    assert_eq!(size_of::<beringia_gpu_rec>(), 16);
    assert_eq!(size_of::<beringia_gpu_eventfd>(), 8);
    assert_eq!(beringia_gpu_rec_type_BERINGIA_GPU_REC_OPEN, 1);
    assert_eq!(beringia_gpu_rec_type_BERINGIA_GPU_REC_CLOSE, 2);
}

#[test]
fn vail2_header_fits_its_page() {
    assert_eq!(size_of::<vail2_global>(), VAIL2_GLOBAL_BYTES as usize);
    assert_eq!(size_of::<vail2_surface>(), VAIL2_SURFACE_BYTES as usize);
    assert_eq!(size_of::<vail2_control>(), 32);
    assert_eq!(size_of::<vail2_input>(), 64);
    const { assert!(VAIL2_SURFACE_OFF + VAIL2_MAX_SURFACES * VAIL2_SURFACE_BYTES <= VAIL2_DATA_OFF) };
}

#[test]
fn link2_header_fits_its_page() {
    assert!(size_of::<bgr_link2_shm>() <= BGR_LINK2_HDR as usize);
    assert_eq!(size_of::<bgr_link2_input>(), 48);
    assert_eq!(BGR_LINK2_INPUT, 7);
}

/// The record tools/input/inject.py packs as "<IIiiIIQ": type, code, x, y, buttons, down, timestamp.
#[test]
fn input_record_is_32_bytes() {
    assert_eq!(size_of::<beringia_input_event>(), 32);
    let e = beringia_input_event::default();
    let base = &e as *const _ as usize;
    let offsets = [
        &e.type_ as *const _ as usize,
        &e.code as *const _ as usize,
        &e.x as *const _ as usize,
        &e.y as *const _ as usize,
        &e.buttons as *const _ as usize,
        &e.down as *const _ as usize,
        &e.timestamp as *const _ as usize,
    ]
    .map(|a| a - base);
    assert_eq!(offsets, [0, 4, 8, 12, 16, 20, 24]);
    // the link's and the section's input records carry it whole, after their 16- and 32-byte heads
    let l = bgr_link2_input::default();
    assert_eq!(&l.event as *const _ as usize - &l as *const _ as usize, 16);
    let v = vail2_input::default();
    assert_eq!(&v.event as *const _ as usize - &v as *const _ as usize, 32);
}
