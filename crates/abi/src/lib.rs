// SPDX-License-Identifier: MIT
//! The host <-> guest ABI: native/include/beringia/abi.h (host calls, the shared pages, the rings) and bfs.h
//! (BeringiaFS's messages), as bindgen makes them (`cargo xtask bindings`). The headers are the definition; this crate
//! is never edited by hand, and a test fails when it no longer matches them (xtask/tests/bindings.rs).
#![no_std]

#[rustfmt::skip]
#[allow(non_camel_case_types, non_upper_case_globals, non_snake_case, dead_code, clippy::all)]
mod generated;

pub use generated::*;
