// SPDX-License-Identifier: GPL-2.0-only
//! The macOS system image: what Apple's manifest says it holds, what a tree or a volume holds, and the difference;
//! and the per-run changes the entries make to a mounted image (`patch`).
#[cfg(unix)]
pub mod account;
pub mod apfs;
#[cfg(unix)]
pub mod apfs_write;
pub mod audit;
#[cfg(unix)]
pub mod build;
#[cfg(unix)]
pub mod cryptex;
#[cfg(unix)]
pub mod extract;
#[cfg(unix)]
pub mod jobs;
pub mod manifest;
#[cfg(unix)]
pub mod patch;
#[cfg(unix)]
pub mod pkg;
#[cfg(unix)]
pub mod settings;
#[cfg(unix)]
pub mod sqlite;
