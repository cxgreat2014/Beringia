// SPDX-License-Identifier: GPL-2.0-only
//! beringia.exe, the command on Windows: what runs while WSL is down (crates/winhost).
//!
//!   beringia.exe wsl restart [--reason TEXT] [--force] [--if-down] [--no-archive]
//!       the one way to restart WSL on purpose: shutdown (--force for a wedged VM), the console log rotated between
//!       the shutdown and the start, WSL started, the new log checked, older rotated logs archived (exit 0 done,
//!       1 the VM did not go down, 2 it did not start, 3 no new console log; beringia_winhost::restart);
//!   beringia.exe wsl archive-logs      only the archive of older rotated console logs (runq-service runs it apart);
//!   beringia.exe watchdog install|uninstall|status
//!       the scheduled task that starts beringiad.exe at logon (both programs copied to %USERPROFILE%\xnu-work).
use std::path::PathBuf;
use std::process::ExitCode;

use beringia_winhost::host::{Logger, RealHost};
use beringia_winhost::restart::Restart;
use beringia_winhost::{install, wslconfig};
use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "beringia",
    version = concat!(env!("CARGO_PKG_VERSION"), " (", env!("BERINGIA_COMMIT"), ")"),
    about = "macOS on WSL2, the Windows side: WSL's restart and the watchdog of runs",
    arg_required_else_help = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// WSL itself
    Wsl {
        #[command(subcommand)]
        command: WslCommand,
    },
    /// The watchdog of armed runs (beringiad.exe) and the task that starts it at logon
    Watchdog {
        #[command(subcommand)]
        command: WatchdogCommand,
    },
}

#[derive(Subcommand)]
enum WslCommand {
    /// Restart WSL: shut it down, rotate its console log, start it, check the new log, archive older logs
    Restart(Box<RestartArgs>),
    /// Move the older rotated console logs to the archive (no restart)
    ArchiveLogs(Place),
}

#[derive(Subcommand)]
enum WatchdogCommand {
    /// Install (or update) beringiad.exe and its logon task, and start it
    Install,
    /// End beringiad.exe and delete its task
    Uninstall,
    /// The task and whether beringiad.exe runs
    Status,
}

#[derive(Args)]
struct Place {
    /// The watchdog's state directory (its markers run\armed, runN\armed) [default: %USERPROFILE%\xnu-work]
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// The WSL console log [default: .wslconfig's wsl2.debugConsoleLogFile]
    #[arg(long)]
    console_log: Option<PathBuf>,
    /// Where older rotated logs go (only when its parent exists: a drive that is plugged in)
    #[arg(long, default_value = r"E:\beringia-archive\console-logs")]
    archive_dir: PathBuf,
    /// [default: <state>\wsl-restart.log]
    #[arg(long)]
    log_file: Option<PathBuf>,
    /// While it exists the archive waits; its first line says why [default: <state>\console-archive.hold]
    #[arg(long)]
    hold_file: Option<PathBuf>,
    /// Said in the log
    #[arg(long, default_value = "")]
    reason: String,
    #[arg(long, default_value_t = 600)]
    archive_seconds: u64,
}

#[derive(Args)]
struct RestartArgs {
    #[command(flatten)]
    place: Place,
    /// The distribution started after the shutdown
    #[arg(long, default_value = "Ubuntu-24.04")]
    distro: String,
    /// wsl --shutdown --force at once (a wedged VM)
    #[arg(long)]
    force: bool,
    /// Only when the VM is down: no shutdown, the rotation and the start (nothing while it runs)
    #[arg(long)]
    if_down: bool,
    /// No archive of older rotated logs (so that the restart never waits on E:)
    #[arg(long)]
    no_archive: bool,
    #[arg(long, default_value_t = 90)]
    shutdown_timeout: u64,
    #[arg(long, default_value_t = 60)]
    vm_exit_timeout: u64,
    #[arg(long, default_value_t = 60)]
    watchdog_timeout: u64,
    #[arg(long, default_value_t = 180)]
    start_timeout: u64,
    #[arg(long, default_value_t = 60)]
    new_log_timeout: u64,
    /// How long to wait for a console log another program holds, in seconds
    #[arg(long, default_value_t = 60)]
    rename_wait: u64,
    #[arg(long, default_value = "wsl.exe", hide = true)]
    wsl_exe: PathBuf,
    #[arg(long, default_value = "vmmemWSL", hide = true)]
    vm_process: String,
}

fn restart_of(p: &Place, distro: String) -> Restart {
    let state = p.state_dir.clone().unwrap_or_else(wslconfig::state_dir);
    let console = p
        .console_log
        .clone()
        .or_else(wslconfig::console_log)
        .unwrap_or_default();
    let mut r = Restart::new(state.clone(), console, distro);
    r.archive_dir = p.archive_dir.clone();
    r.log = Logger {
        file: p.log_file.clone().unwrap_or_else(|| state.join("wsl-restart.log")),
    };
    if let Some(h) = &p.hold_file {
        r.hold_file = h.clone();
    }
    r.reason = p.reason.clone();
    r.archive_seconds = p.archive_seconds;
    let _ = std::fs::create_dir_all(&state);
    r
}

pub fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Wsl {
            command: WslCommand::Restart(a),
        } => {
            let mut r = restart_of(&a.place, a.distro.clone());
            r.force = a.force;
            r.if_down = a.if_down;
            r.no_archive = a.no_archive;
            r.shutdown_timeout = a.shutdown_timeout;
            r.vm_exit_timeout = a.vm_exit_timeout;
            r.watchdog_timeout = a.watchdog_timeout;
            r.start_timeout = a.start_timeout;
            r.new_log_timeout = a.new_log_timeout;
            r.rename_wait = a.rename_wait;
            let mut host = RealHost::new(a.wsl_exe, vec![a.vm_process]);
            ExitCode::from(r.restart(&mut host) as u8)
        }
        Command::Wsl {
            command: WslCommand::ArchiveLogs(p),
        } => {
            let r = restart_of(&p, String::new());
            let mut host = RealHost::new("wsl.exe".into(), vec!["vmmemWSL".into()]);
            ExitCode::from(r.archive_only(&mut host) as u8)
        }
        Command::Watchdog { command } => {
            let r = match command {
                WatchdogCommand::Install => install::install(&wslconfig::state_dir()),
                WatchdogCommand::Uninstall => install::uninstall(),
                WatchdogCommand::Status => Ok(install::status()),
            };
            match r {
                Ok(s) => {
                    println!("{s}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("beringia: {e}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}
