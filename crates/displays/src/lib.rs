// SPDX-License-Identifier: GPL-2.0-only
//! The borderless and windows-only modes' logic that both ends share: [`layout`] places macOS's second, virtual display
//! (display 2) over the whole Windows screen and converts points between the two; [`proto`] is the line protocol
//! between the macOS agent and beringia-windows.
pub mod layout;

pub mod proto;
