// SPDX-License-Identifier: GPL-2.0-only
//! What every Beringia program shares (docs/adr/0015-rust-first-layout.md): for now the configuration ([`Env`]).
pub mod env;

pub use env::{Env, EnvError};
