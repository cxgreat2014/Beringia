// SPDX-License-Identifier: MIT
//! The host <-> guest ABI: native/include/beringia/abi.h (host calls, the shared pages, the rings), bfs.h
//! (BeringiaFS's messages), chan.h (console channel), and ctl.h (/dev/beringia-ctl multi-instance control), as bindgen
//! makes them (`cargo xtask bindings`). The headers are the definition; this crate is never edited by hand (except for
//! ioctl request-number helpers bindgen cannot expand), and a test fails when it no longer matches them
//! (xtask/tests/bindings.rs).
#![no_std]

#[rustfmt::skip]
#[allow(non_camel_case_types, non_upper_case_globals, non_snake_case, dead_code, clippy::all)]
mod generated;

pub use generated::*;

/// Linux x86_64 `_IOC(dir, type, nr, size)` (`asm-generic/ioctl.h`): dir 0 none, 1 write, 2 read, 3 both.
const fn ctl_ioc(dir: u32, nr: u8, size: usize) -> u64 {
    ((dir as u64) << 30) | ((size as u64) << 16) | ((BERINGIA_CTL_MAGIC as u64) << 8) | (nr as u64)
}

pub const BERINGIA_CTL_DEVICE: &str = "/dev/beringia-ctl";
pub const BERINGIA_CTL_INFO: u64 = ctl_ioc(2, 0x01, core::mem::size_of::<beringia_ctl_info>());
pub const BERINGIA_CTL_CREATE: u64 = ctl_ioc(3, 0x02, core::mem::size_of::<beringia_ctl_create>());
pub const BERINGIA_CTL_STATUS: u64 = ctl_ioc(3, 0x03, core::mem::size_of::<beringia_ctl_status>());
pub const BERINGIA_CTL_LIST: u64 = ctl_ioc(3, 0x04, core::mem::size_of::<beringia_ctl_list>());
pub const BERINGIA_CTL_SHUTDOWN: u64 = ctl_ioc(1, 0x05, core::mem::size_of::<beringia_ctl_shutdown>());
pub const BERINGIA_CTL_DUMP: u64 = ctl_ioc(1, 0x06, core::mem::size_of::<beringia_ctl_dump>());
pub const BERINGIA_CTL_DEVICE_EVENT: u64 = ctl_ioc(1, 0x07, core::mem::size_of::<beringia_ctl_event>());
pub const BERINGIA_CTL_DESTROY: u64 = ctl_ioc(1, 0x08, core::mem::size_of::<beringia_ctl_destroy>());
pub const BERINGIA_CTL_SELFTEST: u64 = ctl_ioc(1, 0x09, core::mem::size_of::<beringia_ctl_selftest>());
pub const BERINGIA_CTL_SUSPEND: u64 = ctl_ioc(1, 0x0a, core::mem::size_of::<beringia_ctl_suspend>());
pub const BERINGIA_CTL_RESUME: u64 = ctl_ioc(1, 0x0b, core::mem::size_of::<beringia_ctl_suspend>());
