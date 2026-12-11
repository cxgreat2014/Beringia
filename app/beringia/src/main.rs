// SPDX-License-Identifier: GPL-2.0-only
//! The `beringia` command.
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "beringia",
    version = concat!(env!("CARGO_PKG_VERSION"), " (", env!("BERINGIA_COMMIT"), ")"),
    about = "macOS on WSL2: build its system image, run it, manage it",
    arg_required_else_help = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Build and check the macOS system image
    #[command(arg_required_else_help = true)]
    Image {
        #[command(subcommand)]
        command: Option<ImageCommand>,
    },
}

#[derive(Subcommand)]
enum ImageCommand {}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Image { command } => image(command),
    }
}

fn image(command: Option<ImageCommand>) -> ExitCode {
    match command {
        Some(command) => match command {},
        // clap has printed the group's help and left before this
        None => ExitCode::from(2),
    }
}
