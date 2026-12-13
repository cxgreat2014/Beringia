// SPDX-License-Identifier: MIT
//! The formats between Beringia's processes and the guest's drivers: the remote Metal device's ring (ring.h), the
//! display ring (display.h), the capture ring (capture.h), gpud's frame link to the relay (link2.h), the VAIL v2
//! section between the relay and Windows (vail2.h), the host module's device for gpud (gpu_dev.h) and gpud's loopback
//! device (gpu_loop.h), all under native/include/beringia, as bindgen makes them (`cargo xtask bindings`). The headers
//! are the definition; this crate is never edited by hand, and a test fails when it no longer matches them
//! (xtask/tests/bindings.rs). What the headers take from the ABI is beringia-abi's.
#![no_std]

#[rustfmt::skip]
#[allow(non_camel_case_types, non_upper_case_globals, non_snake_case, dead_code, clippy::all)]
mod generated;

pub use generated::*;
