// SPDX-License-Identifier: GPL-2.0-only
//! Readers for the file formats of Apple's software updates that the image builder works from.
//!
//! Nothing here is specific to Beringia, and nothing here writes: every reader takes bytes the user's own machine
//! fetched from Apple and gives them back as plain Rust values.
