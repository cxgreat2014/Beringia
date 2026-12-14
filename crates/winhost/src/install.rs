// SPDX-License-Identifier: GPL-2.0-only
//! `beringia.exe watchdog install|uninstall|status`: the scheduled task that starts beringiad.exe at logon, as the
//! user. The programs are copied to the state directory first (%USERPROFILE%\xnu-work: a Windows disk, so they run
//! while WSL is down). beringiad.exe is a program without a console (the Windows subsystem): no window opens at logon,
//! and closing a terminal cannot stop it (2026-12-07: four such windows after a logon, when a console program was
//! started by the task and Windows Terminal hosted it).
use std::path::Path;

/// The task's name (the PowerShell watchdog's, so that installing replaces it).
pub const TASK: &str = "BeringiaWSLWatchdog";

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The task: at this user's logon, beringiad.exe; one instance; no time limit; on batteries too; started again up to
/// three times a minute apart when it fails.
pub fn task_xml(exe: &Path, user: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Beringia: watches armed runs, keeps their WSL console log and restarts a hung WSL (beringiad.exe; beringia.exe watchdog install)</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
    </Exec>
  </Actions>
</Task>
"#,
        user = xml_escape(user),
        exe = xml_escape(&exe.display().to_string())
    )
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn schtasks(args: &[&str]) -> Result<String, String> {
        use std::os::windows::process::CommandExt;
        let out = Command::new("schtasks.exe")
            .args(args)
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|e| format!("schtasks: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        if out.status.success() {
            Ok(text)
        } else {
            Err(format!("schtasks {}: {}", args.join(" "), text.trim()))
        }
    }

    /// Ends every running beringiad.exe (an installed one is replaced; the task is single-instance, so a new start
    /// would otherwise be ignored).
    fn end_daemons() -> usize {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        };
        let ids = crate::sys::process_ids(&["beringiad"]);
        let mut n = 0;
        for id in ids.split(',').filter_map(|s| s.parse::<u32>().ok()) {
            unsafe {
                if let Ok(h) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, id) {
                    if TerminateProcess(h, 1).is_ok() {
                        let _ = WaitForSingleObject(h, 5000);
                        n += 1;
                    }
                    let _ = CloseHandle(h);
                }
            }
        }
        n
    }

    fn copy_retrying(from: &Path, to: &Path) -> Result<(), String> {
        if from == to {
            return Ok(());
        }
        let mut last = String::new();
        for _ in 0..10 {
            match std::fs::copy(from, to) {
                Ok(_) => return Ok(()),
                Err(e) => last = e.to_string(),
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        Err(format!("{} -> {}: {last}", from.display(), to.display()))
    }

    /// Installs (or updates) and starts the task; what it did.
    pub fn install(state_dir: &Path) -> Result<String, String> {
        let here = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = here.parent().map(Path::to_path_buf).unwrap_or_default();
        let daemon = dir.join("beringiad.exe");
        if !daemon.is_file() {
            return Err(format!(
                "{} is not there (it comes with beringia.exe: cargo xtask windows)",
                daemon.display()
            ));
        }
        for d in ["run", "logs"] {
            std::fs::create_dir_all(state_dir.join(d)).map_err(|e| format!("{}: {e}", state_dir.display()))?;
        }
        let _ = schtasks(&["/End", "/TN", TASK]);
        let ended = end_daemons();
        let dest_cli = state_dir.join("beringia.exe");
        let dest_daemon = state_dir.join("beringiad.exe");
        copy_retrying(&here, &dest_cli)?;
        copy_retrying(&daemon, &dest_daemon)?;
        let user = format!(
            "{}\\{}",
            std::env::var("USERDOMAIN").unwrap_or_default(),
            std::env::var("USERNAME").unwrap_or_default()
        );
        let xml_path: PathBuf = std::env::temp_dir().join(format!("beringia-watchdog-task-{}.xml", std::process::id()));
        let mut bytes = vec![0xFF, 0xFE];
        for u in task_xml(&dest_daemon, &user).encode_utf16() {
            bytes.extend(u.to_le_bytes());
        }
        std::fs::write(&xml_path, bytes).map_err(|e| format!("{}: {e}", xml_path.display()))?;
        let r = schtasks(&["/Create", "/TN", TASK, "/XML", &xml_path.display().to_string(), "/F"]);
        let _ = std::fs::remove_file(&xml_path);
        r?;
        schtasks(&["/Run", "/TN", TASK])?;
        Ok(format!(
            "{TASK} registered and started: {} at logon, as {user}{}; {} for the restart (beringia.exe wsl restart)",
            dest_daemon.display(),
            if ended > 0 {
                format!(" ({ended} running beringiad.exe ended first)")
            } else {
                String::new()
            },
            dest_cli.display()
        ))
    }

    pub fn uninstall() -> Result<String, String> {
        let _ = schtasks(&["/End", "/TN", TASK]);
        let ended = end_daemons();
        schtasks(&["/Delete", "/TN", TASK, "/F"])?;
        Ok(format!("{TASK} deleted; {ended} beringiad.exe ended"))
    }

    pub fn status() -> String {
        let task = schtasks(&["/Query", "/TN", TASK, "/FO", "LIST", "/V"])
            .map(|t| {
                t.lines()
                    .filter(|l| {
                        let l = l.trim_start();
                        [
                            "TaskName:",
                            "Status:",
                            "Last Run Time:",
                            "Last Result:",
                            "Task To Run:",
                            "Run As User:",
                        ]
                        .iter()
                        .any(|k| l.starts_with(k))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_else(|e| e);
        let ids = crate::sys::process_ids(&["beringiad"]);
        format!(
            "{task}\nberingiad.exe: {}",
            if ids.is_empty() {
                "not running".to_string()
            } else {
                format!("running (pid {ids})")
            }
        )
    }
}

#[cfg(windows)]
pub use imp::{install, status, uninstall};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_starts_the_daemon_at_the_users_logon_once_without_a_time_limit() {
        let x = task_xml(Path::new(r"C:\Users\a&b\xnu-work\beringiad.exe"), r"PC\a&b");
        assert!(x.contains(r"<Command>C:\Users\a&amp;b\xnu-work\beringiad.exe</Command>"));
        assert!(x.contains(r"<LogonTrigger>") && x.contains(r"<UserId>PC\a&amp;b</UserId>"));
        assert!(x.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        assert!(x.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(x.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(x.contains("<LogonType>InteractiveToken</LogonType>"));
        // no console host in between: beringiad.exe has no console of its own
        assert!(!x.contains("conhost") && !x.contains("powershell"));
    }
}
