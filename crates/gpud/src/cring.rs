// SPDX-License-Identifier: GPL-2.0-or-later
//! The guest's ring as the kext and the macOS client run it (native/include/beringia/ring.h's inline functions,
//! through c/ring_c.c), for the tests: the Rust side ([`crate::ring`]) is checked against it, both ways
//! (tests/ring.rs). Not used by the daemon.
use std::ffi::{c_int, c_void};

extern "C" {
    fn bgr_c_attach(base: *mut c_void, size: u64, guest: c_int) -> *mut c_void;
    fn bgr_c_read(r: *mut c_void, dst: *mut c_void, n: usize) -> usize;
    fn bgr_c_consumed(r: *mut c_void) -> c_int;
    fn bgr_c_write(r: *mut c_void, src: *const c_void, n: usize) -> usize;
    fn bgr_c_publish(r: *mut c_void) -> c_int;
    fn bgr_c_pad_pending(r: *mut c_void) -> c_int;
    fn bgr_c_free(r: *mut c_void);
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
