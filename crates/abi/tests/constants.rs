// SPDX-License-Identifier: GPL-2.0-only
//! A few of the header's values, as the Rust side sees them.
use beringia_abi::*;

#[test]
fn constants_from_the_header() {
    assert_eq!(BERINGIA_ABI_VERSION, 6);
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

#[test]
fn ctl_structs_and_ioctls_fit_linux_abi() {
    assert_eq!(BERINGIA_CTL_VERSION, 1);
    assert_eq!(BERINGIA_MAX_INSTANCES, 64);
    assert_eq!(core::mem::size_of::<beringia_ctl_info>(), 64);
    assert_eq!(core::mem::size_of::<beringia_ctl_status>(), 72);
    // All ioctl payloads must fit in Linux's 14-bit _IOC_SIZE field (< 16384 bytes).
    assert!(core::mem::size_of::<beringia_ctl_create>() < 16384);
    assert!(core::mem::size_of::<beringia_ctl_list>() < 16384);
    assert_ne!(BERINGIA_CTL_INFO, BERINGIA_CTL_CREATE);
    assert_ne!(BERINGIA_CTL_CREATE, BERINGIA_CTL_DESTROY);
}
