// SPDX-License-Identifier: GPL-2.0-or-later
//! beringia-gpud (gpu/remote/README.md; crates/gpud/README.md from task 2.8).
pub mod budget;
pub mod capture;
pub mod cli;
#[doc(hidden)]
pub mod cref;
pub mod device;
pub mod display;
#[cfg(feature = "server")]
pub mod hooks;
pub mod loopdev;
#[rustfmt::skip]
#[allow(non_camel_case_types, non_upper_case_globals, non_snake_case, dead_code, clippy::all)]
pub mod m2v;
pub mod metrics;
pub mod present_dump;
#[cfg(feature = "server")]
pub mod revoke;
pub mod ring;
pub mod ringio;
pub mod seqpacket;
#[cfg(feature = "server")]
pub mod serving;
pub mod shots;
#[cfg(feature = "server")]
pub mod supervisor;
#[cfg(feature = "server")]
pub mod trace;
