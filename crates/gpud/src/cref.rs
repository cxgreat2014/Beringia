// SPDX-License-Identifier: GPL-2.0-or-later
//! The C side's definitions, for the tests (c/reference.c): the guest's ring as the kext and the macOS client run it
//! (native/include/beringia/ring.h's inline functions), against which the Rust ring ([`crate::ring`]) is checked both
//! ways (tests/ring.rs), and the values the C compiler makes of macros bindgen cannot evaluate (the ioctl numbers,
//! tests/ioctl.rs). Not used by the daemon.
use std::ffi::{c_int, c_void};

extern "C" {
    fn bgr_c_attach(base: *mut c_void, size: u64, guest: c_int) -> *mut c_void;
    fn bgr_c_read(r: *mut c_void, dst: *mut c_void, n: usize) -> usize;
    fn bgr_c_consumed(r: *mut c_void) -> c_int;
    fn bgr_c_write(r: *mut c_void, src: *const c_void, n: usize) -> usize;
    fn bgr_c_publish(r: *mut c_void) -> c_int;
    fn bgr_c_pad_pending(r: *mut c_void) -> c_int;
    fn bgr_c_free(r: *mut c_void);
    fn bgr_c_ioc(which: c_int) -> std::ffi::c_ulong;
    fn bgr_c_sizeof_gputest_open() -> usize;
}

/// The C compiler's ioctl numbers: 0 BERINGIA_GPU_IOC_KICK, 1 _CLOSED, 2 _EVENTFD, 3 GPUTEST_IOC_OPEN, 4
/// GPUTEST_IOC_KICK.
pub fn ioc(which: i32) -> std::ffi::c_ulong {
    // SAFETY: a pure function of its argument
    unsafe { bgr_c_ioc(which) }
}

/// sizeof(struct gputest_open), as the C compiler lays it out.
pub fn sizeof_gputest_open() -> usize {
    // SAFETY: a constant
    unsafe { bgr_c_sizeof_gputest_open() }
}

pub struct CRing(*mut c_void);

impl CRing {
    /// ring.h's bgr_attach.
    ///
    /// # Safety
    /// `base` maps `size` bytes for the CRing's life.
    pub unsafe fn attach(base: *mut u8, size: u64, guest: bool) -> Option<CRing> {
        let r = bgr_c_attach(base as *mut c_void, size, guest as c_int);
        (!r.is_null()).then_some(CRing(r))
    }

    pub fn read(&mut self, dst: &mut [u8]) -> usize {
        // SAFETY: self.0 is a bgr from bgr_c_attach; dst holds dst.len() bytes
        unsafe { bgr_c_read(self.0, dst.as_mut_ptr() as *mut c_void, dst.len()) }
    }

    pub fn consumed(&mut self) -> bool {
        // SAFETY: as read
        unsafe { bgr_c_consumed(self.0) != 0 }
    }

    pub fn write(&mut self, src: &[u8]) -> usize {
        // SAFETY: as read
        unsafe { bgr_c_write(self.0, src.as_ptr() as *const c_void, src.len()) }
    }

    pub fn publish(&mut self) -> bool {
        // SAFETY: as read
        unsafe { bgr_c_publish(self.0) != 0 }
    }

    pub fn pad_pending(&self) -> bool {
        // SAFETY: as read
        unsafe { bgr_c_pad_pending(self.0) != 0 }
    }
}

impl Drop for CRing {
    fn drop(&mut self) {
        // SAFETY: from bgr_c_attach, freed once
        unsafe { bgr_c_free(self.0) }
    }
}
