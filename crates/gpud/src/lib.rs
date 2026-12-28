// SPDX-License-Identifier: GPL-2.0-or-later
//! beringia-gpud, the remote Metal device's daemon (crates/gpud/README.md).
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
pub mod snap;
#[cfg(feature = "server")]
pub mod supervisor;
#[cfg(feature = "server")]
pub mod trace;
pub mod trace_summary;
pub mod vdec;
