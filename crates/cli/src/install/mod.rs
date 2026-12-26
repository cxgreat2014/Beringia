// SPDX-License-Identifier: GPL-2.0-only
//! A new machine and a macOS update: `beringia setup` (the steps from the downloads to the warm golden image),
//! `beringia macos install` (an update over the user's own system), `beringia disk find|status|init|grow` (the user's
//! system disk) and the KDK's import. Moved from tools/beringia/{setup,kdk,macos,disk}.py, migration step 5; the image
//! image chain and the kernel's build are the program's own since step 6 (`beringia image build|cryptexes|warm`,
//! `beringia toolchain setup`, `beringia xnu prepare|fakeroot|build`, `beringia kc full`).
pub mod cryptexes;
pub mod image_build;
pub mod kc;
pub mod kdk;
pub mod prepare;
pub mod reseal;
pub mod setup;
pub mod toolchain;
pub mod update;
pub mod user_disk;
pub mod warm;
pub mod xnu;

use std::io::{BufRead, BufReader};
use std::os::fd::{FromRawFd, OwnedFd};
use std::process::{Command, Stdio};

use serde_json::json;

use crate::desktop::runner::dumps;

/// One progress line of `setup` and `macos install`: {"step", "state", "progress", "message"}.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub step: String,
    pub state: &'static str,
    pub progress: f64,
    pub message: String,
}

impl Event {
    pub fn new(step: &str, state: &'static str, progress: f64, message: impl Into<String>) -> Event {
        Event {
            step: step.to_string(),
            state,
            progress,
            message: message.into(),
        }
    }

    pub fn json(&self) -> String {
        dumps(&[
            ("step", json!(self.step)),
            ("state", json!(self.state)),
            ("progress", json!(self.progress)),
            ("message", json!(self.message)),
        ])
    }
}

/// `sudo -n` keeping the variables named in KEEP and the caller's PATH (sudo's secure_path drops WSL's Windows
/// directories).
pub fn sudo_argv(keep: &str) -> Vec<String> {
    vec![
        "sudo".into(),
        "-n".into(),
        format!("--preserve-env={keep}"),
        "env".into(),
        format!("PATH={}", std::env::var("PATH").unwrap_or_default()),
    ]
}

pub fn euid() -> u32 {
    // SAFETY: no arguments, no failure
    unsafe { libc::geteuid() }
}

/// This program again through sudo, with the same arguments; returns only when that could not start.
pub fn again_as_root(keep: &str) -> String {
    use std::os::unix::process::CommandExt;
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return e.to_string(),
    };
    let mut argv = sudo_argv(keep);
    argv.push(exe.display().to_string());
    argv.extend(std::env::args().skip(1));
    let e = Command::new(&argv[0]).args(&argv[1..]).exec();
    format!("sudo: {e}")
}

/// Runs argv with stdout and stderr in one pipe, each non-empty line (its trailing blanks cut) given to `line`. Fails
/// with the last line, or with the status when there was none.
pub fn run_lines(argv: &[String], env: &[(String, String)], mut line: impl FnMut(&str)) -> Result<(), String> {
    let mut p = [0i32; 2];
    // SAFETY: a pipe into an array of two, each end owned from here
    let (r, w) = unsafe {
        if libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return Err("pipe failed".into());
        }
        (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1]))
    };
    let w2 = w.try_clone().map_err(|e| e.to_string())?;
    let mut child = {
        let mut c = Command::new(&argv[0]);
        c.args(&argv[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::from(w))
            .stderr(Stdio::from(w2));
        for (k, v) in env {
            c.env(k, v);
        }
        c.spawn().map_err(|e| format!("{}: {e}", argv[0]))?
    };
    let mut last = String::new();
    let mut reader = BufReader::new(std::fs::File::from(r));
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&buf);
        let t = text.trim_end();
        if !t.is_empty() {
            last = t.to_string();
            line(t);
        }
    }
    let st = child.wait().map_err(|e| e.to_string())?;
    if st.success() {
        Ok(())
    } else if last.is_empty() {
        Err(format!(
            "command exited with status {}: {}",
            st.code().unwrap_or(-1),
            argv.join(" ")
        ))
    } else {
        Err(last)
    }
}

/// An absolute path for one given on the command line (Python's Path.resolve(): the links resolved where it exists).
pub fn absolute(p: &str) -> String {
    std::fs::canonicalize(p)
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default().join(p))
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn sudo_keeps_the_callers_path_and_the_settings_named() {
        // sudo's secure_path drops WSL's Windows directories, and the desktop's window is a Windows program: setup's
        // image.warm failed with "WSL cannot start Windows programs here" without it
        let a = super::sudo_argv("BERINGIA_CONFIG,BERINGIA_ASSETS");
        assert_eq!(
            a[..4],
            ["sudo", "-n", "--preserve-env=BERINGIA_CONFIG,BERINGIA_ASSETS", "env"]
        );
        assert_eq!(a[4], format!("PATH={}", std::env::var("PATH").unwrap_or_default()));
    }
}
