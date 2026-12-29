// SPDX-License-Identifier: GPL-2.0-only
//! beringia.exe, the unified Windows CLI:
//!
//! 1. Windows-native commands (run even when WSL is down, `crates/winhost`):
//!    `beringia.exe wsl restart [--reason TEXT] [--force] [--if-down] [--no-archive]`,
//!    `beringia.exe wsl archive-logs`, `beringia.exe watchdog install|uninstall|status`.
//!
//! 2. Full macOS management CLI (forwarded transparently into the Beringia WSL distribution):
//!    `beringia.exe [--distro NAME] start|stop|status|desktop|config|exec|-- <CMD>|console|logs|stats|doctor|disk|...`.
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

use beringia_winhost::disk as win_disk;
use beringia_winhost::host::{Logger, RealHost};
use beringia_winhost::restart::Restart;
use beringia_winhost::{install, vhdx, wslconfig};
use clap::{Args, Parser, Subcommand};

const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("BERINGIA_COMMIT"), ")");

const USAGE: &str = "\
Beringia CLI for Windows — run and manage macOS on WSL2 from PowerShell or CMD

Usage:
  beringia [--distro <NAME>] <COMMAND> [ARGS...]
  beringia [--distro <NAME>] [-i <N>] -- <CMD> [ARGS...]

macOS management (forwarded to WSL):
  -- <CMD> [ARGS]   Run a command directly inside macOS (WSL-style shorthand for `exec --`)
  start             Start macOS in the background (--json for structured events)
  stop              Shut macOS down cleanly
  status            Show whether macOS is running, starting, or stopped
  desktop           Start macOS attached to this terminal (Ctrl-C to stop)
  config            Inspect or update configuration (get/set/reset)
  exec -- <CMD>     Run a command inside the running macOS guest (supports -u/-C/-e/-t)
  console           Open an interactive shell inside macOS
  logs              Show or follow macOS logs (--last / --follow <RUN_ID>)
  stats             Show live CPU, memory, and GPU figures
  disk              Inspect, grow, compact, or snapshot the macOS disk
  apps              Discover installed macOS .app bundles and export .ico icons
  launch <APP>      Launch a macOS application by name, bundle ID, or .app path
  install-app <P>   Zero-copy install a .dmg, .pkg, or .app into macOS via BeringiaFS
  suspend / resume  Warm-suspend macOS to ~0% host CPU and resume in <2 s
  run --detach --   Run a long-lived macOS command in the background (manage via `jobs`)
  usb               Pass through Windows USB / iPhone / iPad devices via usbipd-win
  gpus              List available host Vulkan GPUs for multi-GPU selection
  diagnostics       Export a redacted diagnostic bundle (.zip) for issue triage
  doctor            Check WSL2, GPU, kernel, and runtime readiness
  -i <N> <CMD>      Target a specific Beringia instance (0, 1, ...)

Windows host commands:
  wsl restart       Restart WSL2 safely with console-log rotation
  wsl archive-logs  Archive older rotated WSL console logs
  watchdog          Manage the beringiad.exe logon watchdog (install|uninstall|status)
  win-disk          Native Windows VHDX operations (default-dir|check|create|attach|detach|info|resize|compact|remove)

Options:
  -d, --distro <NAME>  WSL distribution to forward to [default: Beringia, or BERINGIA_DISTRO]
  -h, --help           Print this help message
  -V, --version        Print version information
";

#[derive(Parser)]
#[command(
    name = "beringia",
    version = VERSION,
    about = "macOS on WSL2, the Windows side: WSL's restart and the watchdog of runs",
    arg_required_else_help = true
)]
struct Cli {
    #[command(subcommand)]
    command: CommandKind,
}

#[derive(Subcommand)]
enum CommandKind {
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
    /// Native Windows VHDX system-disk operations (virtdisk.dll + wsl --mount --vhd --bare)
    WinDisk {
        #[command(subcommand)]
        command: WinDiskCommand,
    },
}

#[derive(Subcommand)]
enum WinDiskCommand {
    /// Print the default Windows NTFS directory for macOS .vhdx disks (%LOCALAPPDATA%\Beringia)
    DefaultDir,
    /// Validate that a Windows directory supports a VHDX (NTFS/ReFS, uncompressed, unencrypted, enough space)
    Check {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long, default_value_t = win_disk::DEFAULT_VHDX_GIB)]
        size_gib: u64,
        #[arg(long)]
        fixed: bool,
        #[arg(long, default_value_t = 37u64 << 30)]
        golden_bytes: u64,
    },
    /// Create a dynamic (or --fixed) Windows VHDX file via virtdisk.dll
    Create {
        path: PathBuf,
        #[arg(long, default_value_t = win_disk::DEFAULT_VHDX_GIB)]
        size_gib: u64,
        #[arg(long)]
        fixed: bool,
        #[arg(long, default_value_t = 37u64 << 30)]
        golden_bytes: u64,
    },
    /// Attach a Windows VHDX to WSL2 as a bare block device (`wsl --mount --vhd PATH --bare`)
    Attach { path: PathBuf },
    /// Detach a Windows VHDX from WSL2 (`wsl --unmount PATH`)
    Detach { path: PathBuf },
    /// Print JSON size/kind info for a VHDX file
    Info { path: PathBuf },
    /// Grow a detached VHDX file's virtual size
    Resize {
        path: PathBuf,
        #[arg(long)]
        size_gib: u64,
    },
    /// Compact a detached sparse VHDX file to reclaim trimmed blocks
    Compact { path: PathBuf },
    /// Detach and delete a Windows VHDX file
    Remove { path: PathBuf },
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

/// Extract an optional leading `-d`/`--distro <NAME>` (before any `--` command separator) before forwarding to WSL.
fn split_distro_arg(args: &[OsString]) -> (Option<String>, Vec<OsString>) {
    let mut distro = None;
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    let mut after_sep = false;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if !after_sep && s == "--" {
            after_sep = true;
            out.push(args[i].clone());
            i += 1;
            continue;
        }
        if !after_sep && distro.is_none() && (s == "-d" || s == "--distro") && i + 1 < args.len() {
            distro = Some(args[i + 1].to_string_lossy().into_owned());
            i += 2;
            continue;
        }
        if !after_sep && distro.is_none() {
            if let Some(v) = s.strip_prefix("--distro=") {
                distro = Some(v.to_string());
                i += 1;
                continue;
            }
        }
        out.push(args[i].clone());
        i += 1;
    }
    (distro, out)
}

/// Expand WSL-style `beringia [-i N] -- <cmd> [args...]` into `[-i N] exec -- <cmd> [args...]` (ADR 0020).
fn expand_exec_shorthand(args: Vec<OsString>) -> Vec<OsString> {
    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            if i + 1 < args.len() {
                let mut out = Vec::with_capacity(args.len() + 1);
                out.extend_from_slice(&args[..i]);
                out.push(OsString::from("exec"));
                out.extend_from_slice(&args[i..]);
                return out;
            }
            return args;
        }
        if matches!(s.as_ref(), "-i" | "--instance" | "--chan" | "--wait" | "--idle") {
            i += 2;
            continue;
        }
        if s.starts_with("--instance=")
            || s.starts_with("--chan=")
            || s.starts_with("--wait=")
            || s.starts_with("--idle=")
        {
            i += 1;
            continue;
        }
        // Any other token is already a subcommand (e.g. `exec`, `start`, `status`).
        break;
    }
    args
}

/// Decode `wsl.exe -l -q` UTF-16LE (or UTF-8) output into installed distribution names.
fn parse_wsl_list(bytes: &[u8]) -> Vec<String> {
    let text = if bytes.len() >= 2 && bytes.len().is_multiple_of(2) && bytes[1] == 0 {
        let u16s: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\0' || c == '\u{feff}'))
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

fn pick_distro(explicit: Option<String>) -> String {
    if let Some(d) = explicit.filter(|s| !s.trim().is_empty()) {
        return d;
    }
    if let Ok(d) = std::env::var("BERINGIA_DISTRO") {
        if !d.trim().is_empty() {
            return d;
        }
    }
    if let Ok(out) = Command::new("wsl.exe")
        .args(["-l", "-q"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            let list = parse_wsl_list(&out.stdout);
            for pref in ["Beringia", "Ubuntu-24.04"] {
                if let Some(found) = list.iter().find(|d| d.eq_ignore_ascii_case(pref)) {
                    return found.clone();
                }
            }
        }
    }
    "Beringia".to_string()
}

fn run_win_disk(command: WinDiskCommand) -> Result<String, String> {
    match command {
        WinDiskCommand::DefaultDir => {
            let dir = win_disk::default_vhdx_dir()?;
            Ok(dir.display().to_string())
        }
        WinDiskCommand::Check {
            dir,
            size_gib,
            fixed,
            golden_bytes,
        } => {
            let size = size_gib
                .checked_shl(30)
                .ok_or_else(|| format!("size_gib {size_gib} overflows"))?;
            let loc = win_disk::location(&dir)?;
            win_disk::check_location(&loc, size, !fixed, golden_bytes).map_err(|p| p.to_string())?;
            Ok(serde_json::json!({
                "ok": true,
                "fs": loc.fs,
                "free": loc.free,
                "compressed": loc.compressed,
                "encrypted": loc.encrypted,
            })
            .to_string())
        }
        WinDiskCommand::Create {
            path,
            size_gib,
            fixed,
            golden_bytes,
        } => {
            let size = size_gib
                .checked_shl(30)
                .ok_or_else(|| format!("size_gib {size_gib} overflows"))?;
            if path.exists() {
                return Err(format!("{} already exists", path.display()));
            }
            let dir = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
            let loc = win_disk::location(dir)?;
            win_disk::check_location(&loc, size, !fixed, golden_bytes).map_err(|p| p.to_string())?;
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let kind = if fixed { vhdx::Kind::Fixed } else { vhdx::Kind::Dynamic };
            vhdx::create(&path, size, kind, &mut |_, _| {})?;
            Ok(path.display().to_string())
        }
        WinDiskCommand::Attach { path } => {
            win_disk::attach(&path)?;
            Ok(String::new())
        }
        WinDiskCommand::Detach { path } => {
            win_disk::detach(&path)?;
            Ok(String::new())
        }
        WinDiskCommand::Info { path } => {
            let info = vhdx::info(&path)?;
            Ok(serde_json::json!({
                "kind": info.kind.as_str(),
                "virtual_size": info.virtual_size,
                "physical_size": info.physical_size,
            })
            .to_string())
        }
        WinDiskCommand::Resize { path, size_gib } => {
            let size = size_gib
                .checked_shl(30)
                .ok_or_else(|| format!("size_gib {size_gib} overflows"))?;
            let _ = win_disk::detach(&path);
            vhdx::resize(&path, size)?;
            Ok(String::new())
        }
        WinDiskCommand::Compact { path } => {
            let _ = win_disk::detach(&path);
            vhdx::compact(&path, &mut |_, _| {})?;
            Ok(String::new())
        }
        WinDiskCommand::Remove { path } => {
            let _ = win_disk::detach(&path);
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(String::new()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
                Err(e) => Err(format!("remove {}: {e}", path.display())),
            }
        }
    }
}

fn forward_to_wsl(distro: &str, args: &[OsString]) -> ExitCode {
    let mut cmd = Command::new("wsl.exe");
    cmd.arg("-d").arg(distro).arg("--").arg("beringia").args(args);
    match cmd.status() {
        Ok(st) => match st.code() {
            Some(c) => ExitCode::from((c & 0xff) as u8),
            None => ExitCode::FAILURE,
        },
        Err(e) => {
            eprintln!("beringia: failed to invoke wsl.exe -d {distro}: {e}");
            ExitCode::FAILURE
        }
    }
}

pub fn main() -> ExitCode {
    let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
    if raw.is_empty() {
        print!("{USAGE}");
        return ExitCode::from(2);
    }
    let first = raw[0].to_string_lossy();
    if raw.len() == 1 && matches!(first.as_ref(), "-h" | "--help" | "help") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if raw.len() == 1 && matches!(first.as_ref(), "-V" | "--version") {
        println!("beringia {VERSION}");
        return ExitCode::SUCCESS;
    }
    if matches!(first.as_ref(), "wsl" | "watchdog" | "win-disk") {
        let cli = Cli::parse();
        return match cli.command {
            CommandKind::Wsl {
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
            CommandKind::Wsl {
                command: WslCommand::ArchiveLogs(p),
            } => {
                let r = restart_of(&p, String::new());
                let mut host = RealHost::new("wsl.exe".into(), vec!["vmmemWSL".into()]);
                ExitCode::from(r.archive_only(&mut host) as u8)
            }
            CommandKind::Watchdog { command } => {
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
            CommandKind::WinDisk { command } => match run_win_disk(command) {
                Ok(out) => {
                    if !out.is_empty() {
                        println!("{out}");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("beringia win-disk: {e}");
                    ExitCode::FAILURE
                }
            },
        };
    }
    let (explicit, rest) = split_distro_arg(&raw);
    let rest = expand_exec_shorthand(rest);
    if rest.is_empty() || (rest.len() == 1 && rest[0] == "--") {
        print!("{USAGE}");
        return ExitCode::from(2);
    }
    let distro = pick_distro(explicit);
    forward_to_wsl(&distro, &rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_distro_extracts_flag_and_keeps_rest() {
        let args: Vec<OsString> = ["--distro", "Beringia", "status", "--json"]
            .into_iter()
            .map(OsString::from)
            .collect();
        let (d, rest) = split_distro_arg(&args);
        assert_eq!(d.as_deref(), Some("Beringia"));
        assert_eq!(rest, [OsString::from("status"), OsString::from("--json")]);
    }

    #[test]
    fn parse_wsl_list_handles_utf16le() {
        let utf16: Vec<u8> = "Beringia\r\nUbuntu-24.04\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(parse_wsl_list(&utf16), ["Beringia", "Ubuntu-24.04"]);
    }

    #[test]
    fn shorthand_double_dash_expands_to_exec_and_preserves_guest_flags() {
        let args: Vec<OsString> = ["-d", "Beringia", "-i", "1", "--", "ls", "-d", "/Volumes/C"]
            .into_iter()
            .map(OsString::from)
            .collect();
        let (d, rest) = split_distro_arg(&args);
        assert_eq!(d.as_deref(), Some("Beringia"));
        let expanded = expand_exec_shorthand(rest);
        let got: Vec<&str> = expanded.iter().map(|s| s.to_str().unwrap()).collect();
        assert_eq!(got, ["-i", "1", "exec", "--", "ls", "-d", "/Volumes/C"]);
    }

    #[test]
    fn shorthand_does_not_touch_explicit_subcommand() {
        let args: Vec<OsString> = ["exec", "--", "uname", "-a"].into_iter().map(OsString::from).collect();
        let expanded = expand_exec_shorthand(args.clone());
        assert_eq!(expanded, args);
    }
}
