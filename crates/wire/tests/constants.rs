// SPDX-License-Identifier: MIT
//! The sizes and values the C headers assert, as the Rust side sees them.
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
    assert_eq!(BGR_LINK2_VERSION, 3);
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
