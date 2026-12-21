// SPDX-License-Identifier: GPL-2.0-or-later
//! `XnuCpuMetal.bundle`: pure-CPU and remote Metal plugin for hosted macOS (ADR 0015 step 8).
//!
//! Pure-Rust logic (`format`, `metallib`, `perf`) builds and unit-tests on Linux and macOS.
//! Objective-C runtime classes (`XnuCpuMetalDevice`, `XcmBackendDevice`, `Xcm*`) and `IOGPU`
//! shim build on `x86_64-apple-darwin` and are linked into `XnuCpuMetal.bundle` via
//! `cargo xtask metal bundle`.

pub mod format;
pub mod metallib;
pub mod perf;

#[cfg(target_os = "macos")]
pub(crate) mod buffer;
#[cfg(target_os = "macos")]
pub(crate) mod codegen;
#[cfg(target_os = "macos")]
pub(crate) mod command;
#[cfg(target_os = "macos")]
pub mod device;
#[cfg(target_os = "macos")]
pub(crate) mod encoders;
#[cfg(target_os = "macos")]
pub(crate) mod library;
#[cfg(target_os = "macos")]
#[rustfmt::skip]
#[allow(dead_code, non_camel_case_types, non_snake_case, non_upper_case_globals)]
pub(crate) mod m2v;
#[cfg(target_os = "macos")]
pub(crate) mod mtl_types;
#[cfg(target_os = "macos")]
pub(crate) mod object;
#[cfg(target_os = "macos")]
pub(crate) mod oslog;
#[cfg(target_os = "macos")]
pub(crate) mod pipeline;
#[cfg(target_os = "macos")]
pub(crate) mod shim;
#[cfg(target_os = "macos")]
pub(crate) mod sync;
#[cfg(target_os = "macos")]
pub(crate) mod texture;
