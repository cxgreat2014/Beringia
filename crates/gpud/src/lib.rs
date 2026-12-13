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
pub mod metrics;
#[cfg(feature = "server")]
pub mod revoke;
pub mod ring;
pub mod ringio;
pub mod seqpacket;
#[cfg(feature = "server")]
pub mod serving;
#[cfg(feature = "server")]
pub mod supervisor;
