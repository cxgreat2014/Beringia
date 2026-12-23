// SPDX-License-Identifier: GPL-2.0-only
//! `beringia-agent`: unified macOS guest agent packaged in `BeringiaAgent.app`.
//!
//! Mirrors VMware Tools' split-privilege `vmtoolsd` (`vmsvc` LaunchDaemon + `vmusr` LaunchAgent) so macOS Login
//! Items & Background Activity stays clean instead of listing five separate unsigned `exec` utilities:
//!   - `beringia-agent --daemon [-u USER] [--drives D1,D2,...] [--no-awake]` (LaunchDaemon, root):
//!     runs `pmset` once to prevent display/system/disk sleep, mounts BeringiaFS Windows drives in a background
//!     thread (cleanly unmounting on SIGTERM), and serves `/dev/beringia-chan` on the main thread.
//!   - `beringia-agent --gui [--no-nosaver]` (LaunchAgent, Aqua user session):
//!     disables screensaver idle timeout once, then runs the virtual-display & window integration agent.
//!   - `beringia-agent --ctl`:
//!     client bridge connecting stdin/stdout to the running `--gui` Unix socket (used by `beringia exec`).
#[cfg(target_os = "macos")]
use std::process::Command;
use std::process::ExitCode;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

const USAGE: &str = "usage: beringia-agent (--daemon [-u USER] [--drives D1,D2,...] [--no-awake] | --gui [--no-nosaver] | --ctl | --apply-mode W H)";

#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Daemon {
        user: String,
        drives: Vec<String>,
        awake: bool,
    },
    Gui {
        nosaver: bool,
    },
    Ctl,
    ApplyDisplay {
        w: u32,
        h: u32,
    },
    Help,
}

fn parse_args<I: Iterator<Item = String>>(mut args: I) -> Result<Mode, String> {
    let Some(first) = args.next() else {
        return Err(USAGE.into());
    };
    match first.as_str() {
        "-h" | "--help" => Ok(Mode::Help),
        "--ctl" => {
            if let Some(extra) = args.next() {
                return Err(format!("unexpected argument {extra:?} after --ctl"));
            }
            Ok(Mode::Ctl)
        }
        "--apply-mode" => {
            let w: u32 = args
                .next()
                .ok_or("--apply-mode requires W H")?
                .parse()
                .map_err(|_| "--apply-mode width must be a positive integer")?;
            let h: u32 = args
                .next()
                .ok_or("--apply-mode requires W H")?
                .parse()
                .map_err(|_| "--apply-mode height must be a positive integer")?;
            Ok(Mode::ApplyDisplay { w, h })
        }
        "--gui" => {
            let mut nosaver = true;
            for a in args.by_ref() {
                match a.as_str() {
                    "--no-nosaver" => nosaver = false,
                    other => return Err(format!("unknown --gui option: {other}")),
                }
            }
            Ok(Mode::Gui { nosaver })
        }
        "--daemon" => {
            let mut user = "root".to_string();
            let mut drives = Vec::new();
            let mut awake = true;
            while let Some(a) = args.next() {
                match a.as_str() {
                    "-u" | "--user" => {
                        user = args.next().ok_or("-u requires a user name")?;
                    }
                    "--drives" => {
                        let list = args.next().ok_or("--drives requires a comma-separated list")?;
                        for d in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            drives.push(d.to_string());
                        }
                    }
                    "--no-awake" => awake = false,
                    other => return Err(format!("unknown --daemon option: {other}")),
                }
            }
            Ok(Mode::Daemon { user, drives, awake })
        }
        other => Err(format!("unknown mode {other:?}\n{USAGE}")),
    }
}

fn apply_awake_once() {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("/usr/bin/pmset")
            .args(["-a", "displaysleep", "0", "sleep", "0", "disksleep", "0"])
            .status();
    }
}

#[cfg(target_os = "macos")]
fn apply_nosaver_once() {
    let _ = Command::new("/usr/bin/defaults")
        .args([
            "-currentHost",
            "write",
            "com.apple.screensaver",
            "idleTime",
            "-int",
            "0",
        ])
        .status();
}

fn run_daemon(user: String, drives: Vec<String>, awake: bool) -> ExitCode {
    if awake {
        std::thread::spawn(apply_awake_once);
    }
    let mount_stop = Arc::new(AtomicI32::new(0));
    let mount_thread = if !drives.is_empty() {
        let stop = mount_stop.clone();
        let u = user.clone();
        Some(std::thread::spawn(move || {
            beringia_guest_mount::run_with_stop(&u, &drives, &stop);
        }))
    } else {
        None
    };

    let code = beringia_guest_chand::run_args(["-u".to_string(), user].into_iter());
    mount_stop.store(1, Ordering::Relaxed);
    if let Some(t) = mount_thread {
        let _ = t.join();
    }
    ExitCode::from(code as u8)
}

#[cfg(target_os = "macos")]
fn run_gui(nosaver: bool) -> ExitCode {
    if nosaver {
        std::thread::spawn(apply_nosaver_once);
    }
    beringia_displays_agent::mac::run()
}

#[cfg(not(target_os = "macos"))]
fn run_gui(_nosaver: bool) -> ExitCode {
    eprintln!("beringia-agent --gui: runs in macOS");
    ExitCode::from(2)
}

#[cfg(unix)]
fn run_ctl() -> ExitCode {
    let path = std::path::Path::new(beringia_displays_agent::SOCKET);
    match beringia_displays_agent::ctl::run(path, std::io::stdin(), &mut std::io::stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("beringia-agent --ctl: {}: {e}", path.display());
            ExitCode::from(1)
        }
    }
}

#[cfg(not(unix))]
fn run_ctl() -> ExitCode {
    eprintln!("beringia-agent --ctl: unix only");
    ExitCode::from(2)
}

#[cfg(target_os = "macos")]
fn run_apply_mode(w: u32, h: u32) -> ExitCode {
    match beringia_displays_agent::mac::apply_display1_mode(w, h) {
        Ok((nw, nh)) => {
            println!("{nw} {nh}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn run_apply_mode(_w: u32, _h: u32) -> ExitCode {
    eprintln!("beringia-agent --apply-mode: runs in macOS");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    match parse_args(std::env::args().skip(1)) {
        Ok(Mode::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Mode::Daemon { user, drives, awake }) => run_daemon(user, drives, awake),
        Ok(Mode::Gui { nosaver }) => run_gui(nosaver),
        Ok(Mode::Ctl) => run_ctl(),
        Ok(Mode::ApplyDisplay { w, h }) => run_apply_mode(w, h),
        Err(e) => {
            eprintln!("beringia-agent: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> impl Iterator<Item = String> {
        v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>().into_iter()
    }

    #[test]
    fn parses_daemon_gui_and_ctl_modes() {
        assert_eq!(
            parse_args(s(&["--daemon", "-u", "beringia", "--drives", "C,D,E"])).unwrap(),
            Mode::Daemon {
                user: "beringia".into(),
                drives: vec!["C".into(), "D".into(), "E".into()],
                awake: true,
            }
        );
        assert_eq!(
            parse_args(s(&["--daemon", "--no-awake"])).unwrap(),
            Mode::Daemon {
                user: "root".into(),
                drives: vec![],
                awake: false,
            }
        );
        assert_eq!(parse_args(s(&["--gui"])).unwrap(), Mode::Gui { nosaver: true });
        assert_eq!(
            parse_args(s(&["--gui", "--no-nosaver"])).unwrap(),
            Mode::Gui { nosaver: false }
        );
        assert_eq!(parse_args(s(&["--ctl"])).unwrap(), Mode::Ctl);
        assert!(parse_args(s(&[])).is_err());
        assert!(parse_args(s(&["--unknown"])).is_err());
    }
}
