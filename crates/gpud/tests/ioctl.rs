// SPDX-License-Identifier: GPL-2.0-or-later
//! The ioctl numbers beringia-gpud computes (bindgen cannot evaluate _IO and _IOW) are the C compiler's, from the
//! headers themselves (c/reference.c): /dev/beringia-gpu's (native/include/beringia/gpu_dev.h) and the test module's
//! guest stand-in's (tests/gpu/kmod/gputest.h).
use beringia_gpud::cref;
use beringia_gpud::device::{IOC_CLOSED, IOC_EVENTFD, IOC_KICK};
use beringia_gpud::loopdev::{GputestOpen, GPUTEST_IOC_KICK, GPUTEST_IOC_OPEN};

#[test]
fn ioctl_numbers_are_the_c_compilers() {
    assert_eq!(IOC_KICK, cref::ioc(0));
    assert_eq!(IOC_CLOSED, cref::ioc(1));
    assert_eq!(IOC_EVENTFD, cref::ioc(2));
    assert_eq!(GPUTEST_IOC_OPEN, cref::ioc(3));
    assert_eq!(GPUTEST_IOC_KICK, cref::ioc(4));
    assert_eq!(std::mem::size_of::<GputestOpen>(), cref::sizeof_gputest_open());
}
