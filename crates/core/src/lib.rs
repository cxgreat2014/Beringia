// SPDX-License-Identifier: GPL-2.0-only
//! What every Beringia program shares (docs/adr/0015-rust-first-layout.md): the configuration's rules ([`rules`],
//! from `local.env` ([`localenv`]) and the user's `config.toml` ([`config`])), and their result for a process
//! ([`Env`]).
pub mod config;
pub mod env;
pub mod localenv;
pub mod rules;

pub use env::{Env, EnvError};
