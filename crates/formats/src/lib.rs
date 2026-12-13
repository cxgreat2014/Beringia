// SPDX-License-Identifier: GPL-2.0-only
//! Readers for the file formats of Apple's software updates that the image builder works from, and for the free space
//! of the APFS container the system disk holds (`apfs`).
//!
//! Nothing here is specific to Beringia, and nothing here writes: every reader takes bytes the user's own machine
//! fetched from Apple and gives them back as plain Rust values. A reader never trusts a length it reads: what does
//! not fit its input is an error with the offset, not a panic and not an allocation.
pub mod aar;
pub mod apfs;
pub mod der;
mod error;
pub mod im4p;
pub mod mtree;
pub mod pbze;

pub use error::FormatError;
