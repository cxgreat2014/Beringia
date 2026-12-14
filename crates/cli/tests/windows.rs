// SPDX-License-Identifier: GPL-2.0-only
//! beringia.exe on Windows, run as runq-service and agents run it: `wsl restart` with a stand-in wsl.exe (a .cmd) and
//! no VM process rotates the console log and checks the new one; `wsl archive-logs` archives the older rotated log and
//! runs no wsl.exe (was the last part of tests/run/wsl-restart.ps1). Runs through `cargo xtask test-windows`.
#![cfg(windows)]
use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// The program under test: cargo's, or (copied to a Windows disk by `cargo xtask test-windows`) the one beside this
/// test.
fn program() -> PathBuf {
    let built = PathBuf::from(env!("CARGO_BIN_EXE_beringia"));
    if built.is_file() {
        return built;
    }
    std::env::current_exe().unwrap().parent().unwrap().join("beringia.exe")
}

#[test]
fn wsl_restart_and_archive_logs_as_programs() {
    let tmp = std::env::temp_dir().join(format!("beringia-cli-restart-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let (logs, state, adir) = (
        tmp.join("logs"),
        tmp.join("state"),
        tmp.join("archive-root").join("console-logs"),
    );
    for d in [&logs, &state, &tmp.join("archive-root")] {
        fs::create_dir_all(d).unwrap();
    }
    let log = logs.join("wsl-console.log");
    let old = "old console line\n".repeat(2000);
    fs::write(&log, &old).unwrap();
    let fake = tmp.join("fake-wsl.cmd");
    fs::write(
        &fake,
        "@echo off\r\necho %*>> \"%~dp0wsl-calls.txt\"\r\nif \"%1\"==\"-d\" echo boot of a new VM>> \"%BERINGIA_FAKE_LOG%\"\r\nexit /b 0\r\n",
    )
    .unwrap();
    let common = |c: &mut Command| {
        c.arg("--console-log")
            .arg(&log)
            .arg("--archive-dir")
            .arg(&adir)
            .arg("--state-dir")
            .arg(&state);
    };
    let mut c = Command::new(program());
    c.args([
        "wsl",
        "restart",
        "--distro",
        "Fake",
        "--new-log-timeout",
        "5",
        "--vm-process",
        "beringia-no-such-process",
    ]);
    c.arg("--wsl-exe").arg(&fake).env("BERINGIA_FAKE_LOG", &log);
    common(&mut c);
    let st = c.status().unwrap();
    assert_eq!(st.code(), Some(0));
    let rotated: Vec<PathBuf> = fs::read_dir(&logs)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("wsl-console-"))
        .collect();
    assert_eq!(rotated.len(), 1);
    assert_eq!(fs::read_to_string(&rotated[0]).unwrap(), old);
    assert!(fs::read_to_string(&log).unwrap().starts_with("boot of a new VM"));
    let calls: Vec<String> = fs::read_to_string(tmp.join("wsl-calls.txt"))
        .unwrap()
        .lines()
        .map(|l| l.trim().to_string())
        .collect();
    assert_eq!(calls, vec!["--shutdown", "-d Fake -- true"]);

    let older = logs.join("wsl-console-20260101-000000.log");
    fs::write(&older, "an older one\n").unwrap();
    let mut c = Command::new(program());
    c.args(["wsl", "archive-logs"]);
    common(&mut c);
    assert_eq!(c.status().unwrap().code(), Some(0));
    assert_eq!(
        fs::read_to_string(adir.join("wsl-console-20260101-000000.log")).unwrap(),
        "an older one\n"
    );
    assert!(!older.exists());
    assert_eq!(
        fs::read_to_string(tmp.join("wsl-calls.txt")).unwrap().lines().count(),
        2,
        "no wsl.exe"
    );
    let rlog = fs::read_to_string(state.join("wsl-restart.log")).unwrap();
    assert!(
        rlog.contains("renamed") && rlog.contains("archived wsl-console-20260101-000000.log"),
        "{rlog}"
    );
    fs::remove_dir_all(&tmp).unwrap();
}
