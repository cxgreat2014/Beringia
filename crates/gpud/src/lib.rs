// SPDX-License-Identifier: GPL-2.0-or-later
//! beringia-gpud (gpu/remote/README.md; crates/gpud/README.md from task 2.8).
pub mod cli;
#[doc(hidden)]
pub mod cref;
pub mod device;
pub mod hooks;
pub mod loopdev;
pub mod ring;
pub mod ringio;
#[cfg(feature = "server")]
pub mod serving;
#[cfg(feature = "server")]
pub mod supervisor;
