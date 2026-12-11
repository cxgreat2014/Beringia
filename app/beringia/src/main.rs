// SPDX-License-Identifier: GPL-2.0-only
//! The `beringia` command.
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use beringia_image::manifest;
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
        command: ImageCommand,
    },
}

#[derive(Subcommand)]
enum ImageCommand {
    /// Read Apple's manifest of the system volume
    #[command(arg_required_else_help = true)]
    Manifest {
        #[command(subcommand)]
        command: ManifestCommand,
    },
}

#[derive(Subcommand)]
enum ManifestCommand {
    /// One line per entry: type, inode, path
    List {
        /// The manifest as a full update carries it (*.dmg.aea.x86.mtree)
        file: PathBuf,
    },
}

fn main() -> ExitCode {
    let done = match Cli::parse().command {
        Command::Image { command } => match command {
            ImageCommand::Manifest { command } => match command {
                ManifestCommand::List { file } => manifest_list(&file),
            },
        },
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("beringia: {message}");
            ExitCode::FAILURE
        }
    }
}

/// What `tools/disk/mtree.py list` prints for the same manifest: `type inode path`, `?` and `-` for what an entry
/// does not say, `.` for the root.
fn manifest_list(file: &Path) -> Result<(), String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let records = manifest::records(&bytes).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut out = BufWriter::new(io::stdout().lock());
    let mut line = Vec::new();
    for record in records {
        let record = record.map_err(|e| format!("{}: {e}", file.display()))?;
        line.clear();
        line.extend_from_slice(record.kind.as_ref().map_or("?", |kind| kind.name()).as_bytes());
        line.push(b' ');
        line.extend_from_slice(
            record
                .inode
                .map_or("-".to_string(), |inode| inode.to_string())
                .as_bytes(),
        );
        line.push(b' ');
        line.extend_from_slice(if record.path.is_empty() { b"." } else { &record.path });
        line.push(b'\n');
        match out.write_all(&line) {
            Ok(()) => {}
            // the reader has what it wanted (`| head`)
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
            Err(e) => return Err(format!("writing the list: {e}")),
        }
    }
    match out.flush() {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(format!("writing the list: {e}")),
        _ => Ok(()),
    }
}
