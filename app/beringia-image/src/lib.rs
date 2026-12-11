// SPDX-License-Identifier: GPL-2.0-only
//! The macOS system image: what Apple's manifest says it holds, what a tree or a volume holds, and the difference.
#[cfg(unix)]
pub mod audit;
pub mod manifest;
