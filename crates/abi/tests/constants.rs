// SPDX-License-Identifier: GPL-2.0-only
//! A few of the header's values, as the Rust side sees them.
use beringia_abi::*;

#[test]
fn constants_from_the_header() {
    assert_eq!(BERINGIA_ABI_VERSION, 5);
    assert_eq!(BERINGIA_MAX_CPUS, 64);
    assert_eq!(BERINGIA_AUDIO_RATE, 48000);
    assert_eq!(BERINGIA_AUDIO_FRAME_BYTES, 8);
    assert_eq!(BERINGIA_PENDING_DEVICE, 1 << 5);
    assert_eq!(BERINGIA_KERNEL_BASE, 0xffff_ff80_0000_0000);
    assert_eq!(BERINGIA_HOSTCALL_BOOT_ARG, b"beringia_hc\0");
}

#[test]
fn structs_have_the_c_layout() {
    // bindgen's own layout assertions are compile-time; this one only proves the structs are there
    let s = beringia_shared::default();
    let _ = s;
    assert!(core::mem::size_of::<beringia_cpu_shared>() > 0);
}
