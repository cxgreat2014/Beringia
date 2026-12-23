// SPDX-License-Identifier: GPL-2.0-only
//! A run of the hosted macOS on Linux, as root (moved from scripts/run, migration step 5): `beringia boot`,
//! `beringia stop --run`, `beringia disk copy|attach`, `beringia selftest`, `beringia console-check`.
pub mod boot;
pub mod common;
pub mod console_check;
pub mod ctl;
pub mod demo;
pub mod disk;
pub mod experiment;
pub mod fb;
pub mod harvest;
pub mod host_settings;
pub mod lock;
pub mod machine;
pub mod mount;
pub mod net;
pub mod ota;
pub mod preflight;
pub mod selftest;
pub mod stop;
pub mod summary;
pub mod sys;
