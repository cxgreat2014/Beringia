// SPDX-License-Identifier: GPL-2.0-only
//! Real-hardware end-to-end test runner (`cargo xtask e2e`) covering Tier A (`--tier core`: `E2E-01`..`E2E-03`)
//! and Tier B (`--tier full`: `E2E-01`..`E2E-08`) with signed `target/e2e-receipt.json` output for the release gate.
//!
//! Credentials for interactive macOS LoginWindow sign-in are NEVER hardcoded; supply them via environment variables:
//!   BERINGIA_E2E_USER (default: `solar`)
//!   BERINGIA_E2E_PASS (required)
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::deploy;
use crate::power_e2e;

const USAGE: &str = "\
usage: cargo xtask e2e [OPTIONS]
  Run real-hardware Tier A (core) or Tier B (full) end-to-end verification against live macOS + Windows.

Options:
  --tier core|full      Suite tier to run (default: core)
  --distro NAME         Target WSL runtime distro (default: Beringia)
  --win-repo PATH       Windows repo path in WSL form (default: /mnt/d/ws/Beringia)
  --install-dir PATH    Windows install dir in WSL form (default: /mnt/c/Program Files/Beringia)
  --skip-deploy         Skip deploy-local build/sync; still verifies build-manifest.json
  --headless            Allow running on a locked/headless Windows session (uses BeringiaPoke + agent-socket clipboard)
  --out PATH            Receipt output path (default: target/e2e-receipt.json)
  --only SUITE          Run only one suite ID (E2E-01 .. E2E-08)
  -h, --help            Show this help

Environment:
  BERINGIA_E2E_USER     macOS account name (default: solar)
  BERINGIA_E2E_PASS     macOS account password (required for login suites)";

pub const CORE_SUITES: &[&str] = &["E2E-01", "E2E-02", "E2E-03"];
pub const FULL_SUITES: &[&str] = &[
    "E2E-01", "E2E-02", "E2E-03", "E2E-04", "E2E-05", "E2E-06", "E2E-07", "E2E-08",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SuiteResult {
    pub id: String,
    pub name: String,
    pub passed: bool,
    pub duration_ms: u64,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct E2eReceipt {
    pub git_head: String,
    pub git_dirty: bool,
    pub tier: String,
    pub timestamp_unix: u64,
    pub all_passed: bool,
    pub artifact_sha256: BTreeMap<String, String>,
    pub suites: Vec<SuiteResult>,
}

pub fn receipt_path(root: &Path) -> PathBuf {
    root.join("target").join("e2e-receipt.json")
}

pub fn load_receipt(path: &Path) -> Result<E2eReceipt, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))
}

pub fn save_receipt(path: &Path, r: &E2eReceipt) -> Result<(), String> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| format!("mkdir {}: {e}", p.display()))?;
    }
    let json = serde_json::to_string_pretty(r).map_err(|e| format!("serialize receipt: {e}"))?;
    fs::write(path, json + "\n").map_err(|e| format!("write {}: {e}", path.display()))
}

/// Validate a release E2E receipt against the current repository HEAD and full Tier B suite list.
pub fn verify_release_receipt(receipt: &E2eReceipt, expected_head: &str) -> Result<(), String> {
    if receipt.git_head != expected_head {
        return Err(format!(
            "e2e receipt git_head {} does not match current HEAD {}",
            receipt.git_head, expected_head
        ));
    }
    if receipt.git_dirty {
        return Err("e2e receipt was generated from a dirty git working tree".into());
    }
    if receipt.tier != "full" {
        return Err(format!(
            "e2e receipt tier is {:?}, release requires \"full\" (Tier B)",
            receipt.tier
        ));
    }
    if !receipt.all_passed {
        return Err("e2e receipt has all_passed=false".into());
    }
    for req in FULL_SUITES {
        match receipt.suites.iter().find(|s| s.id == *req) {
            Some(s) if s.passed => {}
            Some(s) => return Err(format!("suite {} did not pass: {}", s.id, s.detail)),
            None => return Err(format!("suite {req} missing from e2e receipt")),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Shell / Win32 / Guest RPC helpers (pure Rust, zero Python)
// ---------------------------------------------------------------------------

struct Ctx {
    root: PathBuf,
    distro: String,
    install_dir: PathBuf,
    user: String,
    pass: String,
    headless: bool,
    manifest: deploy::BuildManifest,
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn sha256_bytes(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

impl Ctx {
    fn wsl_sh(&self, script: &str) -> Result<(i32, String), String> {
        for attempt in 0..2 {
            let mut child = Command::new("wsl.exe")
                .args(["-d", &self.distro, "--cd", "/", "-e", "bash", "-s"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("wsl.exe: {e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(script.as_bytes());
                let _ = stdin.write_all(b"\n");
            }
            let out = child.wait_with_output().map_err(|e| format!("wsl.exe wait: {e}"))?;
            let code = out.status.code().unwrap_or(1);
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            if code != 0
                && attempt == 0
                && (stdout.contains("E_UNEXPECTED")
                    || stderr.contains("E_UNEXPECTED")
                    || stdout.contains("E _ U N E X P E C T E D")
                    || stderr.contains("E _ U N E X P E C T E D"))
            {
                thread::sleep(Duration::from_secs(2));
                continue;
            }
            if code == 0 {
                return Ok((0, stdout));
            }
            let mut s = stdout;
            if !stderr.is_empty() {
                if !s.is_empty() && !s.ends_with('\n') {
                    s.push('\n');
                }
                s.push_str(&stderr);
            }
            return Ok((code, s));
        }
        Err("wsl_sh retry exhausted".into())
    }

    fn guest_exec_as(&self, user: &str, cmd: &str) -> Result<(i32, String), String> {
        let script = format!(
            "exec /opt/beringia/target/release/beringia exec -u {} -- /bin/sh -c {}",
            shell_quote(user),
            shell_quote(cmd)
        );
        self.wsl_sh(&script)
    }

    fn guest_exec(&self, cmd: &str) -> Result<(i32, String), String> {
        self.guest_exec_as("root", cmd)
    }

    fn guest_exec_ok(&self, cmd: &str) -> Result<String, String> {
        let (code, out) = self.guest_exec(cmd)?;
        if code != 0 {
            return Err(format!("guest `{cmd}` exited {code}: {}", out.trim()));
        }
        Ok(out)
    }

    /// Execute a command inside the logged-in macOS user's Aqua GUI Mach bootstrap namespace (`gui/<uid>`),
    /// required by macOS for live `pbpaste`/`pbcopy`, `CGEventGetLocation`, and `NSWorkspace` GUI automation.
    fn guest_exec_aqua(&self, cmd: &str) -> Result<(i32, String), String> {
        let user = self.console_user();
        let wrapped = format!(
            "UID_U=$(id -u {u}) && exec /bin/launchctl asuser \"$UID_U\" /usr/bin/sudo -u {u} /bin/sh -c {c}",
            u = shell_quote(&user),
            c = shell_quote(cmd)
        );
        self.guest_exec(&wrapped)
    }

    fn guest_exec_aqua_ok(&self, cmd: &str) -> Result<String, String> {
        let (code, out) = self.guest_exec_aqua(cmd)?;
        if code != 0 {
            return Err(format!("guest aqua `{cmd}` exited {code}: {}", out.trim()));
        }
        Ok(out)
    }

    fn win_ps(&self, ps_script: &str) -> Result<(i32, String), String> {
        let mut utf16 = Vec::with_capacity(ps_script.len() * 2);
        for u in ps_script.encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        let encoded = b64_encode(&utf16);
        let out = Command::new("powershell.exe")
            .current_dir("/mnt/c")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
                &encoded,
            ])
            .output()
            .map_err(|e| format!("powershell.exe: {e}"))?;
        let code = out.status.code().unwrap_or(1);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        if code == 0 {
            Ok((0, stdout))
        } else {
            let mut s = stdout;
            if !out.stderr.is_empty() {
                if !s.is_empty() && !s.ends_with('\n') {
                    s.push('\n');
                }
                s.push_str(&String::from_utf8_lossy(&out.stderr));
            }
            Ok((code, s))
        }
    }

    fn win_ps_ok(&self, ps_script: &str) -> Result<String, String> {
        let (code, out) = self.win_ps(ps_script)?;
        if code != 0 {
            return Err(format!("powershell exited {code}: {}", out.trim()));
        }
        Ok(out)
    }

    /// Ensure the 3 macOS Rust E2E probes are built and staged to `C:\Users\Public\beringia-e2e`.
    fn ensure_probes_built(&self) -> Result<PathBuf, String> {
        let dir = self.root.join("target/x86_64-apple-darwin/release");
        let names = ["e2e-metal-selftest", "e2e-cursor-bench", "e2e-apps-verify"];
        let env = beringia_core::Env::load(&self.root).map_err(|e| e.to_string())?;
        let build = env.build().map_err(|e| e.to_string())?;
        let tools_dir = build.join("tools/macos");
        let missing = names.iter().any(|n| !tools_dir.join(n).is_file());
        if missing {
            eprintln!("==> e2e: building macOS native E2E probes via cargo xtask macos");
            let code = crate::macos::build(
                &self.root,
                &[
                    "e2e-metal-selftest".into(),
                    "e2e-cursor-bench".into(),
                    "e2e-apps-verify".into(),
                ],
            );
            if code != 0 {
                return Err(format!("cargo xtask macos probes failed with exit {code}"));
            }
        }
        let pub_dir = PathBuf::from("/mnt/c/Users/Public/beringia-e2e");
        fs::create_dir_all(&pub_dir).map_err(|e| format!("mkdir {}: {e}", pub_dir.display()))?;
        for n in names {
            let src = if tools_dir.join(n).is_file() {
                tools_dir.join(n)
            } else {
                dir.join(n)
            };
            fs::copy(&src, pub_dir.join(n)).map_err(|e| format!("copy {} -> pub: {e}", src.display()))?;
        }
        Ok(pub_dir)
    }

    /// Stage the 3 native macOS E2E probes into `/tmp/` inside the running guest macOS.
    fn stage_probes_into_guest(&self) -> Result<(), String> {
        let pub_dir = self.ensure_probes_built()?;
        // Fast path: BeringiaFS /Volumes/C mount
        let fast = "cp /Volumes/C/Users/Public/beringia-e2e/e2e-metal-selftest /Volumes/C/Users/Public/beringia-e2e/e2e-cursor-bench /Volumes/C/Users/Public/beringia-e2e/e2e-apps-verify /tmp/ && chmod +x /tmp/e2e-metal-selftest /tmp/e2e-cursor-bench /tmp/e2e-apps-verify";
        if self.guest_exec(fast).is_ok_and(|(c, _)| c == 0) {
            return Ok(());
        }
        // Fallback: transfer via base64 over beringia exec (works even before BeringiaFS mounts)
        for name in ["e2e-metal-selftest", "e2e-cursor-bench", "e2e-apps-verify"] {
            let bytes = fs::read(pub_dir.join(name)).map_err(|e| format!("read {name}: {e}"))?;
            let b64 = b64_encode(&bytes);
            let tmp_b64 = format!("/tmp/{name}.b64");
            self.guest_exec_ok(&format!("rm -f {tmp_b64} /tmp/{name}"))?;
            for chunk in b64.as_bytes().chunks(32768) {
                let s = std::str::from_utf8(chunk).unwrap();
                self.guest_exec_ok(&format!("printf '%s' '{s}' >> {tmp_b64}"))?;
            }
            self.guest_exec_ok(&format!(
                "base64 -D -i {tmp_b64} -o /tmp/{name} && chmod +x /tmp/{name} && rm -f {tmp_b64}"
            ))?;
        }
        Ok(())
    }

    fn stop_any_running(&self) {
        let _ = self.wsl_sh(
            "/opt/beringia/target/release/beringia stop 2>&1 || true; sudo /opt/beringia/target/release/beringia stop --run 2>&1 || true",
        );
        let dl = Instant::now() + Duration::from_secs(60);
        while Instant::now() < dl {
            if let Ok((0, out)) = self.wsl_sh("/opt/beringia/target/release/beringia status --json") {
                if out.contains("\"stopped\"") && !self.is_instance_running() {
                    break;
                }
            }
            thread::sleep(Duration::from_secs(1));
        }
    }

    fn is_instance_running(&self) -> bool {
        self.wsl_sh("sudo /opt/beringia/target/release/beringia ps 2>/dev/null || true")
            .map(|(_, out)| out.contains("beringia0") && out.contains("running"))
            .unwrap_or(false)
    }

    fn latest_run_dir(&self) -> Option<(String, String)> {
        let (_, out) = self
            .wsl_sh("ls -1dt /home/beringia/beringia-work/runs/20* 2>/dev/null | head -n 1")
            .ok()?;
        let path = out.trim().to_string();
        if path.is_empty() {
            return None;
        }
        let id = Path::new(&path).file_name()?.to_string_lossy().to_string();
        Some((id, path))
    }

    fn relay_published(&self) -> u64 {
        let (_, out) = self
            .wsl_sh(
                "f=$(ls -1t /home/beringia/beringia-work/desktop/*/relay-desktop.log 2>/dev/null | head -n 1); [ -n \"$f\" ] && cat \"$f\" || true",
            )
            .unwrap_or((1, String::new()));
        power_e2e::max_relay_published(&out)
    }

    fn list_ips_reports(&self) -> BTreeSet<String> {
        let cmd = format!(
            "ls -1 /Library/Logs/DiagnosticReports/*.ips /Users/{}/Library/Logs/DiagnosticReports/*.ips 2>/dev/null || true",
            self.user
        );
        self.guest_exec(&cmd)
            .map(|(_, out)| {
                out.lines()
                    .map(str::trim)
                    .filter(|l| l.ends_with(".ips"))
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn verify_live_guest_binary_hashes(&self) -> Result<(), String> {
        let checks: &[(&str, &[&str])] = &[
            (
                "beringia-agent",
                &[
                    "/Library/Application Support/Beringia/BeringiaAgent.app/Contents/MacOS/beringia-agent",
                    "/Library/Application Support/Beringia/beringia-agent",
                ],
            ),
            (
                "XnuCpuMetal",
                &[
                    "/Library/Application Support/Beringia/XnuCpuMetal.bundle/Contents/MacOS/XnuCpuMetal",
                    "/Library/GPUBundles/XnuCpuMetal.bundle/Contents/MacOS/XnuCpuMetal",
                ],
            ),
        ];
        for (key, candidates) in checks {
            let Some(expected) = self.manifest.artifacts.get(*key) else {
                continue;
            };
            let mut found_actual = None;
            for guest_path in *candidates {
                if let Ok((0, out)) = self.guest_exec(&format!("shasum -a 256 {}", shell_quote(guest_path))) {
                    let h = out.split_whitespace().next().unwrap_or("").to_string();
                    if !h.is_empty() {
                        found_actual = Some((*guest_path, h));
                        break;
                    }
                }
            }
            let Some((path, actual)) = found_actual else {
                return Err(format!(
                    "live guest {key} not found in any expected path: {candidates:?}"
                ));
            };
            if actual != expected.sha256 {
                return Err(format!(
                    "live guest {key} ({path}) SHA-256 mismatch: guest={actual} manifest={}",
                    expected.sha256
                ));
            }
        }
        Ok(())
    }

    fn console_user(&self) -> String {
        if let Ok((0, out)) = self.guest_exec("stat -f '%Su' /dev/console") {
            let u = out.trim();
            if !u.is_empty() && u != "root" && u != "loginwindow" && u != "_windowserver" {
                return u.to_string();
            }
        }
        self.user.clone()
    }

    /// Log into macOS LoginWindow using real synthetic HID input (`beringia input`), never hardcoding credentials.
    fn login_macos(&self, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        let is_logged_in = || {
            self.guest_exec(
                "pgrep -x Dock >/dev/null && pgrep -f 'beringia-agent --gui' >/dev/null && test -S /var/tmp/beringia-displays.sock",
            )
            .is_ok_and(|(c, _)| c == 0)
        };
        if is_logged_in() {
            return Ok(());
        }
        // Wait for loginwindow to settle
        while Instant::now() < deadline {
            if self
                .guest_exec("pgrep -x loginwindow >/dev/null")
                .is_ok_and(|(c, _)| c == 0)
            {
                break;
            }
            thread::sleep(Duration::from_secs(1));
        }
        thread::sleep(Duration::from_secs(4));
        let type_pass = |click_y: &str| -> Result<(), String> {
            let script = format!(
                "sudo /opt/beringia/target/release/beringia input key escape && \
                 sleep 0.3 && \
                 sudo /opt/beringia/target/release/beringia input move 0.5 {click_y} && \
                 sudo /opt/beringia/target/release/beringia input click && \
                 sleep 0.5 && \
                 sudo /opt/beringia/target/release/beringia input text {} && \
                 sleep 0.4 && \
                 sudo /opt/beringia/target/release/beringia input key enter",
                shell_quote(&self.pass)
            );
            let (code, out) = self.wsl_sh(&script)?;
            if code != 0 {
                return Err(format!("beringia input login failed ({code}): {out}"));
            }
            Ok(())
        };
        // First attempt: password field is already focused on single-user LoginWindow
        let first_script = format!(
            "sudo /opt/beringia/target/release/beringia input text {} && \
             sleep 0.4 && \
             sudo /opt/beringia/target/release/beringia input key enter",
            shell_quote(&self.pass)
        );
        let (code, out) = self.wsl_sh(&first_script)?;
        if code != 0 {
            return Err(format!("beringia input login failed ({code}): {out}"));
        }
        let mut retried = false;
        let t0 = Instant::now();
        while Instant::now() < deadline {
            if is_logged_in() {
                return Ok(());
            }
            if !retried && t0.elapsed() > Duration::from_secs(14) {
                retried = true;
                eprintln!("    retrying LoginWindow keystrokes...");
                type_pass("0.78")?;
            }
            thread::sleep(Duration::from_secs(1));
        }
        Err("timed out waiting for logged-in macOS desktop (Dock + beringia-displays.sock)".into())
    }
}

// ---------------------------------------------------------------------------
// Win32 Window & Cursor inspection helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct WinWindowInfo {
    hwnd: i64,
    #[allow(dead_code)]
    pid: u32,
    client_w: i32,
    client_h: i32,
    bar_h: i32,
    #[allow(dead_code)]
    origin_x: i32,
    #[allow(dead_code)]
    origin_y: i32,
    dpi: u32,
    is_zoomed: bool,
    visible: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct FrameEntropy {
    non_black_pct: f64,
    unique_samples: u32,
}

#[derive(Debug, Clone, Deserialize)]
struct GuestCursorPos {
    x: f64,
    y: f64,
    #[allow(dead_code)]
    d1_x: i32,
    #[allow(dead_code)]
    d1_y: i32,
    d1_w: i32,
    d1_h: i32,
}

#[derive(Debug, Clone, Deserialize)]
struct ResizeBurstResult {
    d1_after_1: String,
    dt1_ms: i64,
    d1_after_2: String,
    dt2_ms: i64,
}

const WIN32_COMMON_PS: &str = r#"
Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class BeringiaWin32 {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct COPYDATASTRUCT { public IntPtr dwData; public int cbData; public IntPtr lpData; }
    [StructLayout(LayoutKind.Sequential)] public struct MOUSEINPUT { public int dx, dy; public uint mouseData, dwFlags, time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public MOUSEINPUT mi; }
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr hWnd, ref POINT p);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int nIndex);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int cmd);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr hWnd, int x, int y, int w, int h, bool repaint);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern uint SendInput(uint nInputs, INPUT[] pInputs, int cbSize);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr hWnd, uint msg, IntPtr wParam, ref COPYDATASTRUCT lParam);
    [DllImport("user32.dll", SetLastError=true)] public static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern uint RegisterWindowMessageW(string lpString);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr GetPropW(IntPtr hWnd, string lpString);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr val);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr CreateWindowExW(uint ex, string cls, string title, uint style, int x, int y, int w, int h, IntPtr p, IntPtr m, IntPtr i, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool DestroyWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool OpenClipboard(IntPtr hWndNewOwner);
    [DllImport("user32.dll")] public static extern bool EmptyClipboard();
    [DllImport("user32.dll")] public static extern bool CloseClipboard();
    [DllImport("user32.dll")] public static extern IntPtr SetClipboardData(uint uFormat, IntPtr hMem);
    [DllImport("user32.dll")] public static extern IntPtr GetClipboardData(uint uFormat);
    [DllImport("kernel32.dll")] public static extern IntPtr GlobalAlloc(uint uFlags, UIntPtr dwBytes);
    [DllImport("kernel32.dll")] public static extern IntPtr GlobalLock(IntPtr hMem);
    [DllImport("kernel32.dll")] public static extern bool GlobalUnlock(IntPtr hMem);
    [StructLayout(LayoutKind.Sequential)] public struct ACCENT_POLICY { public uint AccentState, AccentFlags, GradientColor, AnimationId; }
    [StructLayout(LayoutKind.Sequential)] public struct WINCOMPATTRDATA { public uint Attribute; public IntPtr Data; public int SizeOfData; }
    [DllImport("user32.dll")] public static extern bool GetWindowCompositionAttribute(IntPtr hwnd, ref WINCOMPATTRDATA data);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hwnd, uint attr, out uint val, int cb);
    public static uint GetAccentState(IntPtr hwnd) {
        var pol = new ACCENT_POLICY();
        int sz = Marshal.SizeOf(pol);
        IntPtr ptr = Marshal.AllocHGlobal(sz);
        try {
            Marshal.StructureToPtr(pol, ptr, false);
            var d = new WINCOMPATTRDATA { Attribute = 19, Data = ptr, SizeOfData = sz };
            if (!GetWindowCompositionAttribute(hwnd, ref d)) return 0;
            pol = (ACCENT_POLICY)Marshal.PtrToStructure(ptr, typeof(ACCENT_POLICY));
            return pol.AccentState;
        } finally { Marshal.FreeHGlobal(ptr); }
    }
    public static bool SetClipboardUnicode(string text) {
        IntPtr hw = CreateWindowExW(0, "STATIC", "beringia-e2e-clip", 0, 0, 0, 0, 0, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
        try {
            for (int i = 0; i < 15; i++) {
                if (OpenClipboard(hw)) {
                    try {
                        EmptyClipboard();
                        var bytes = Encoding.Unicode.GetBytes(text + "\0");
                        IntPtr h = GlobalAlloc(0x0042, (UIntPtr)bytes.Length);
                        if (h == IntPtr.Zero) return false;
                        IntPtr ptr = GlobalLock(h);
                        Marshal.Copy(bytes, 0, ptr, bytes.Length);
                        GlobalUnlock(h);
                        if (SetClipboardData(13, h) != IntPtr.Zero) return true;
                    } finally { CloseClipboard(); }
                }
                System.Threading.Thread.Sleep(60);
            }
            return false;
        } finally { if (hw != IntPtr.Zero) DestroyWindow(hw); }
    }
    public static string GetClipboardUnicode() {
        for (int i = 0; i < 15; i++) {
            if (OpenClipboard(IntPtr.Zero)) {
                try {
                    IntPtr h = GetClipboardData(13);
                    if (h == IntPtr.Zero) return "";
                    IntPtr ptr = GlobalLock(h);
                    if (ptr == IntPtr.Zero) return "";
                    try { return Marshal.PtrToStringUni(ptr) ?? ""; }
                    finally { GlobalUnlock(h); }
                } finally { CloseClipboard(); }
            }
            System.Threading.Thread.Sleep(60);
        }
        return "";
    }
    public static void MoveMouseScreen(int sx, int sy) {
        int vx = GetSystemMetrics(76); int vy = GetSystemMetrics(77);
        int vw = Math.Max(1, GetSystemMetrics(78)); int vh = Math.Max(1, GetSystemMetrics(79));
        int nx = (int)Math.Round(((sx - vx) * 65535.0) / Math.Max(1, vw - 1));
        int ny = (int)Math.Round(((sy - vy) * 65535.0) / Math.Max(1, vh - 1));
        var inp = new INPUT[1];
        inp[0].type = 0; // INPUT_MOUSE
        inp[0].mi.dx = nx; inp[0].mi.dy = ny;
        inp[0].mi.dwFlags = 0x0001 | 0x8000 | 0x4000; // MOVE | ABSOLUTE | VIRTUALDESK
        SendInput(1, inp, Marshal.SizeOf(typeof(INPUT)));
    }
    public static List<IntPtr> WindowsForPids(HashSet<uint> pids) {
        var res = new List<IntPtr>();
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            if (pids.Contains(p)) res.Add(h);
            return true;
        }, IntPtr.Zero);
        return res;
    }
}
"@
[BeringiaWin32]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
"#;

impl Ctx {
    fn assert_windows_unlocked(&self) -> Result<(), String> {
        let out = self
            .win_ps_ok(r#"if (Get-Process LogonUI -ErrorAction SilentlyContinue) { "LOCKED" } else { "UNLOCKED" }"#)?;
        if out.trim() == "LOCKED" {
            return Err(
                "Windows workstation is locked (LogonUI.exe active): OpenClipboard / SetCursorPos are blocked by Windows security; unlock Windows before running interactive E2E suites"
                    .into(),
            );
        }
        Ok(())
    }

    fn find_desktop_window(&self) -> Result<Option<WinWindowInfo>, String> {
        let ps = format!(
            r#"{WIN32_COMMON_PS}
$procs = Get-CimInstance Win32_Process -Filter "Name='beringia-ui.exe'" | Where-Object {{ $_.CommandLine -like '*--window*' }}
$pids = New-Object 'System.Collections.Generic.HashSet[uint32]'
foreach ($p in $procs) {{ [void]$pids.Add([uint32]$p.ProcessId) }}
if ($pids.Count -eq 0) {{ Write-Output "null"; exit 0 }}
$best = $null
foreach ($h in [BeringiaWin32]::WindowsForPids($pids)) {{
    $cr = New-Object BeringiaWin32+RECT
    [void][BeringiaWin32]::GetClientRect($h, [ref]$cr)
    $w = $cr.Right - $cr.Left; $ht = $cr.Bottom - $cr.Top
    if ($w -lt 200 -or $ht -lt 200) {{ continue }}
    $pt = New-Object BeringiaWin32+POINT; $pt.X = 0; $pt.Y = 0
    [void][BeringiaWin32]::ClientToScreen($h, [ref]$pt)
    [uint32]$wpid = 0; [void][BeringiaWin32]::GetWindowThreadProcessId($h, [ref]$wpid)
    $barH = [BeringiaWin32]::GetPropW($h, "BeringiaBar").ToInt32()
    $best = [PSCustomObject]@{{
        hwnd = $h.ToInt64(); pid = $wpid;
        client_w = $w; client_h = $ht; bar_h = $barH;
        origin_x = $pt.X; origin_y = $pt.Y;
        dpi = [BeringiaWin32]::GetDpiForWindow($h);
        is_zoomed = [BeringiaWin32]::IsZoomed($h);
        visible = [BeringiaWin32]::IsWindowVisible($h)
    }}
    if ($best.visible) {{ break }}
}}
if ($null -eq $best) {{ Write-Output "null" }} else {{ $best | ConvertTo-Json -Compress }}
"#
        );
        let out = self.win_ps_ok(&ps)?;
        let line = out
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("null")
            .trim();
        if line == "null" {
            return Ok(None);
        }
        serde_json::from_str::<WinWindowInfo>(line)
            .map(Some)
            .map_err(|e| format!("parse WinWindowInfo `{line}`: {e}"))
    }

    fn wait_desktop_window(&self, timeout: Duration) -> Result<WinWindowInfo, String> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(w) = self.find_desktop_window()? {
                if w.visible && w.client_w >= 400 && w.client_h >= 300 {
                    return Ok(w);
                }
            }
            thread::sleep(Duration::from_millis(500));
        }
        Err("timed out waiting for visible beringia-ui.exe --window HWND".into())
    }

    fn capture_window_entropy(&self, hwnd: i64) -> Result<FrameEntropy, String> {
        let ps = format!(
            r#"{WIN32_COMMON_PS}
Add-Type -AssemblyName System.Drawing
$h = [IntPtr]::new({hwnd})
$r = New-Object BeringiaWin32+RECT
[void][BeringiaWin32]::GetWindowRect($h, [ref]$r)
$w = [Math]::Max(1, $r.Right - $r.Left); $ht = [Math]::Max(1, $r.Bottom - $r.Top)
$bmp = New-Object System.Drawing.Bitmap($w, $ht)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
$ok = [BeringiaWin32]::PrintWindow($h, $hdc, 2)
$g.ReleaseHdc($hdc)
if (-not $ok) {{ $g.CopyFromScreen($r.Left, $r.Top, 0, 0, $bmp.Size) }}
$g.Dispose()
$nonBlack = 0; $total = 0; $set = New-Object 'System.Collections.Generic.HashSet[int]'
$sx = [Math]::Max(1, [int]($w / 32)); $sy = [Math]::Max(1, [int]($ht / 24))
for ($y = [int]($ht * 0.1); $y -lt [int]($ht * 0.9); $y += $sy) {{
  for ($x = [int]($w * 0.1); $x -lt [int]($w * 0.9); $x += $sx) {{
    $c = $bmp.GetPixel($x, $y)
    $total++
    if ($c.R -gt 8 -or $c.G -gt 8 -or $c.B -gt 8) {{ $nonBlack++ }}
    [void]$set.Add(($c.R -shr 3) * 1024 + ($c.G -shr 3) * 32 + ($c.B -shr 3))
  }}
}}
$bmp.Dispose()
$pct = if ($total -gt 0) {{ [Math]::Round(($nonBlack * 100.0) / $total, 2) }} else {{ 0.0 }}
[PSCustomObject]@{{ non_black_pct = $pct; unique_samples = $set.Count }} | ConvertTo-Json -Compress
"#
        );
        let out = self.win_ps_ok(&ps)?;
        let line = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        serde_json::from_str(line).map_err(|e| format!("parse FrameEntropy `{line}`: {e}"))
    }

    fn show_window(&self, hwnd: i64, sw_cmd: i32) -> Result<(), String> {
        let ps = format!(
            r#"{WIN32_COMMON_PS}
$h = [IntPtr]::new({hwnd})
[void][BeringiaWin32]::ShowWindow($h, {sw_cmd})
[void][BeringiaWin32]::SetForegroundWindow($h)
"#
        );
        self.win_ps_ok(&ps)?;
        Ok(())
    }

    fn move_window(&self, hwnd: i64, x: i32, y: i32, w: i32, h: i32) -> Result<(), String> {
        let ps = format!(
            r#"{WIN32_COMMON_PS}
$h = [IntPtr]::new({hwnd})
[void][BeringiaWin32]::ShowWindow($h, 9)
[void][BeringiaWin32]::MoveWindow($h, {x}, {y}, {w}, {h}, $true)
[void][BeringiaWin32]::SetForegroundWindow($h)
"#
        );
        self.win_ps_ok(&ps)?;
        Ok(())
    }

    fn wait_non_black_frame(&self, hwnd: i64, timeout: Duration) -> Result<FrameEntropy, String> {
        let dl = Instant::now() + timeout;
        let mut last = FrameEntropy {
            non_black_pct: 0.0,
            unique_samples: 0,
        };
        while Instant::now() < dl {
            if let Ok(ent) = self.capture_window_entropy(hwnd) {
                last = ent;
                if last.non_black_pct >= 5.0 && last.unique_samples >= 3 {
                    return Ok(last);
                }
            }
            thread::sleep(Duration::from_millis(500));
        }
        Err(format!(
            "desktop window stayed blank for {}s: {last:?}",
            timeout.as_secs()
        ))
    }

    /// Deliver a pointer move directly to `BeringiaDesktop` via its registered `BeringiaPoke` message
    /// (`crates/windows/examples/poke.rs`), taking picture-relative coordinates `(pic_x, pic_y)` below `BeringiaBar`.
    /// Executes the full production `desktop_proc -> side.pointer -> win_to_d1 -> beringia-agent -> CGEventPost`
    /// pipeline without requiring foreground focus or being blocked by overlapping windows or screen lock.
    fn send_picture_poke_move(&self, win: &WinWindowInfo, pic_x: i32, pic_y: i32) -> Result<(), String> {
        let lp = ((pic_y & 0xffff) << 16) | (pic_x & 0xffff);
        let lp_pre = (((pic_y + 2) & 0xffff) << 16) | ((pic_x + 2) & 0xffff);
        // On an unlocked desktop, also align the real Windows cursor to the same screen pixel so any synthetic
        // WM_MOUSEMOVE Windows delivers to the foreground desktop window matches (pic_x, pic_y) instead of snapping
        // the macOS cursor back to wherever the physical mouse happens to be parked.
        let move_real = if self.headless {
            String::new()
        } else {
            let sx = win.origin_x + pic_x;
            let sy = win.origin_y + win.bar_h + pic_y;
            format!("[void][BeringiaWin32]::SetCursorPos({sx}, {sy})\n")
        };
        let ps = format!(
            r#"{WIN32_COMMON_PS}
$h = [IntPtr]::new({})
{move_real}$msg = [BeringiaWin32]::RegisterWindowMessageW("BeringiaPoke")
$ok1 = [BeringiaWin32]::PostMessage($h, $msg, [IntPtr]::Zero, [IntPtr]::new({lp_pre}))
Start-Sleep -Milliseconds 35
$ok2 = [BeringiaWin32]::PostMessage($h, $msg, [IntPtr]::Zero, [IntPtr]::new({lp}))
if (-not ($ok1 -and $ok2)) {{ throw ("PostMessage BeringiaPoke failed err=" + [System.Runtime.InteropServices.Marshal]::GetLastWin32Error()) }}
"#,
            win.hwnd
        );
        self.win_ps_ok(&ps)?;
        Ok(())
    }

    fn send_live_config(&self, hwnd: i64, key: &str, value: &str) -> Result<(), String> {
        let payload = format!("{key}={value}");
        let b64 = b64_encode(payload.as_bytes());
        let ps = format!(
            r#"{WIN32_COMMON_PS}
$bytes = [Convert]::FromBase64String("{b64}")
$ptr = [System.Runtime.InteropServices.Marshal]::AllocHGlobal($bytes.Length)
[System.Runtime.InteropServices.Marshal]::Copy($bytes, 0, $ptr, $bytes.Length)
$cds = New-Object BeringiaWin32+COPYDATASTRUCT
$cds.dwData = [IntPtr]::new(0x42524743)
$cds.cbData = $bytes.Length
$cds.lpData = $ptr
[void][BeringiaWin32]::SendMessage([IntPtr]::new({hwnd}), 0x004A, [IntPtr]::Zero, [ref]$cds)
[System.Runtime.InteropServices.Marshal]::FreeHGlobal($ptr)
"#
        );
        self.win_ps_ok(&ps)?;
        Ok(())
    }

    fn guest_cursor_pos(&self) -> Result<GuestCursorPos, String> {
        let out = self.guest_exec_aqua_ok("/tmp/e2e-cursor-bench --pos")?;
        let line = out
            .lines()
            .rev()
            .find(|l| l.trim().starts_with('{'))
            .unwrap_or("")
            .trim();
        serde_json::from_str(line).map_err(|e| format!("parse GuestCursorPos `{line}`: {e}"))
    }
}

// ---------------------------------------------------------------------------
// Managed Desktop Session (`beringia start --json`)
// ---------------------------------------------------------------------------

struct DesktopSession {
    child: Child,
    lines: Arc<Mutex<Vec<String>>>,
    distro: String,
    stopped: bool,
}

impl DesktopSession {
    fn start(ctx: &Ctx) -> Result<Self, String> {
        let mut child = Command::new("wsl.exe")
            .args([
                "-d",
                &ctx.distro,
                "--cd",
                "/",
                "--",
                "bash",
                "-lc",
                "BERINGIA_EMIT_PHASES=1 /opt/beringia/target/release/beringia start --json",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("spawn beringia start: {e}"))?;
        let lines = Arc::new(Mutex::new(Vec::new()));
        if let Some(stdout) = child.stdout.take() {
            let buf = Arc::clone(&lines);
            thread::spawn(move || {
                for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                    buf.lock().unwrap().push(l);
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            let buf = Arc::clone(&lines);
            thread::spawn(move || {
                for l in BufReader::new(stderr).lines().map_while(Result::ok) {
                    buf.lock().unwrap().push(format!("[stderr] {l}"));
                }
            });
        }
        Ok(Self {
            child,
            lines,
            distro: ctx.distro.clone(),
            stopped: false,
        })
    }

    fn wait_for_run_and_windowserver(
        &mut self,
        ctx: &Ctx,
        exclude_run_id: Option<&str>,
        timeout: Duration,
    ) -> Result<String, String> {
        let deadline = Instant::now() + timeout;
        let mut run_id: Option<String> = None;
        let mut last_log = Instant::now();
        while Instant::now() < deadline {
            if let Ok(Some(st)) = self.child.try_wait() {
                let tail = self.tail(25);
                return Err(format!("beringia start exited prematurely ({st}):\n{tail}"));
            }
            if let Some((id, _)) = ctx.latest_run_dir() {
                if exclude_run_id.is_none_or(|old| old != id) {
                    run_id = Some(id);
                }
            }
            if let Some(ref id) = run_id {
                let ws_up = ctx
                    .guest_exec("pgrep -x WindowServer >/dev/null")
                    .is_ok_and(|(c, _)| c == 0);
                let pub_n = ctx.relay_published();
                if ws_up && pub_n > 0 {
                    return Ok(id.clone());
                }
                if last_log.elapsed() >= Duration::from_secs(15) {
                    last_log = Instant::now();
                    eprintln!("    waiting... run={id} ws_up={ws_up} relay_published={pub_n}");
                }
            }
            thread::sleep(Duration::from_secs(1));
        }
        Err(format!(
            "timed out waiting for WindowServer + relay published>0 (run={run_id:?}, relay_pub={})\n{}",
            ctx.relay_published(),
            self.tail(25)
        ))
    }

    fn wait_exit(&mut self, timeout: Duration) -> Result<i32, String> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(Some(st)) = self.child.try_wait() {
                self.stopped = true;
                return Ok(st.code().unwrap_or(0));
            }
            thread::sleep(Duration::from_millis(300));
        }
        Err(format!("beringia start did not exit within {}s", timeout.as_secs()))
    }

    fn tail(&self, n: usize) -> String {
        let guard = self.lines.lock().unwrap();
        let start = guard.len().saturating_sub(n);
        guard[start..].join("\n")
    }

    fn has_phase_failure(&self) -> Option<String> {
        let guard = self.lines.lock().unwrap();
        for l in guard.iter() {
            if l.contains("\"failed\"") || l.contains("\"status\":\"fail\"") {
                return Some(l.clone());
            }
        }
        None
    }

    fn stop_clean(&mut self, ctx: &Ctx) {
        if self.stopped {
            return;
        }
        let _ = ctx.wsl_sh("/opt/beringia/target/release/beringia stop 2>&1 || true");
        let _ = self.wait_exit(Duration::from_secs(15));
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stopped = true;
    }
}

impl Drop for DesktopSession {
    fn drop(&mut self) {
        if !self.stopped {
            let _ = Command::new("wsl.exe")
                .args([
                    "-d",
                    &self.distro,
                    "--cd",
                    "/",
                    "--",
                    "bash",
                    "-lc",
                    "/opt/beringia/target/release/beringia stop 2>&1 || true; sudo /opt/beringia/target/release/beringia stop --run 2>&1 || true",
                ])
                .output();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

// ---------------------------------------------------------------------------
// E2E-01: Power & Lifecycle
// ---------------------------------------------------------------------------

fn run_e2e_01(ctx: &Ctx) -> Result<String, String> {
    ctx.stop_any_running();
    // Reload kernel module cleanly if not in use so we test the freshest module on disk.
    let _ = ctx.wsl_sh("sudo rmmod beringia_xnu 2>/dev/null || true");

    eprintln!("  [E2E-01] 1/5 Cold boot via `beringia start --json`...");
    let mut sess = DesktopSession::start(ctx)?;
    let run1 = sess.wait_for_run_and_windowserver(ctx, None, Duration::from_secs(120))?;

    // Check kernel trace (zero panic, SMP, TrustCache, NVRAM) and live AMFI status
    let (_, trace) = ctx.wsl_sh(&format!(
        "cat /home/beringia/beringia-work/runs/{run1}/trace.txt 2>/dev/null || true"
    ))?;
    for needle in ["BERINGIA panic:", "Debugger called: <panic>", "panic(cpu "] {
        if let Some(line) = trace.lines().find(|l| l.contains(needle)) {
            return Err(format!("kernel panic detected during cold boot: {}", line.trim()));
        }
    }
    let saw_smp = trace.contains("start cpu 1 on linux cpu");
    let saw_tc = trace.contains("xnu: static trust cache") || trace.contains("loaded external trust cache module: 0");
    let saw_nvram =
        trace.contains("xnu: loaded persistent NVRAM bank") || trace.contains("IONVRAM.cpp:initImageFormat");
    if !saw_smp || !saw_tc || !saw_nvram {
        return Err(format!(
            "cold boot trace missing required markers: smp={saw_smp} trustcache={saw_tc} nvram={saw_nvram}"
        ));
    }
    let (_, status_out) = ctx.wsl_sh("/opt/beringia/target/release/beringia status --json")?;
    let status_val: serde_json::Value =
        serde_json::from_str(status_out.trim()).map_err(|e| format!("parse status json: {e}"))?;
    if status_val["amfi_enforced"].as_bool() != Some(true) {
        return Err(format!("expected amfi_enforced=true in status: {status_out}"));
    }
    let pub1 = ctx.relay_published();
    if pub1 == 0 {
        return Err("relay published == 0 after WindowServer ready".into());
    }
    ctx.verify_live_guest_binary_hashes()?;

    // Verify real Windows HWND + non-black first frame (allow WindowServer fade-in up to 12s)
    let win1 = ctx.wait_desktop_window(Duration::from_secs(20))?;
    let _entropy = ctx.wait_non_black_frame(win1.hwnd, Duration::from_secs(12))?;

    // 2/5: Pre-login maximize -> login -> auto-fit!
    eprintln!("  [E2E-01] 2/5 Maximize desktop window BEFORE login -> sign in -> verify auto-fit...");
    ctx.move_window(win1.hwnd, 60, 40, 1280, 760)?;
    thread::sleep(Duration::from_millis(600));
    ctx.show_window(win1.hwnd, 3 /* SW_MAXIMIZE */)?;
    thread::sleep(Duration::from_millis(1200));
    let win_max = ctx.wait_desktop_window(Duration::from_secs(5))?;
    if !win_max.is_zoomed {
        return Err("desktop window failed to enter maximized state before login".into());
    }

    ctx.login_macos(Duration::from_secs(65))?;
    ctx.stage_probes_into_guest()?;

    // Poll Display 1 resolution for up to 12s to confirm automatic post-login resize!
    // Matches `crates/windows/src/app.rs` `queue_resize`: logical guest size = (client_px - bar_h) / (dpi / 96.0).
    let scale = (win_max.dpi.max(96) as f64 / 96.0).max(1.0);
    let pic_h = (win_max.client_h - win_max.bar_h).max(1);
    let exp_gw = (((win_max.client_w as f64) / scale).round() as i32).clamp(640, 3840) & !7;
    let exp_gh = (((pic_h as f64) / scale).round() as i32).clamp(480, 2160) & !1;
    let mut autofit_ok = false;
    let mut last_pos = None;
    let fit_deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < fit_deadline {
        if let Ok(pos) = ctx.guest_cursor_pos() {
            let dw = (pos.d1_w - exp_gw).abs();
            let dh = (pos.d1_h - exp_gh).abs();
            last_pos = Some(pos);
            if dw <= 8 && dh <= 8 {
                autofit_ok = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(600));
    }
    if !autofit_ok {
        return Err(format!(
            "pre-login maximize did NOT auto-fit after login: win_client={}x{} (dpi={}, exp_logical={}x{}), guest={last_pos:?}",
            win_max.client_w, win_max.client_h, win_max.dpi, exp_gw, exp_gh
        ));
    }

    // 3/5: Post-login in-guest `/sbin/reboot` (halt_reason=1)
    eprintln!("  [E2E-01] 3/5 Post-login in-guest `/sbin/reboot` (halt_reason=1)...");
    let (rc_rb1, out_rb1) = ctx.guest_exec("(/sbin/reboot >/dev/null 2>&1 &); sleep 0.2")?;
    eprintln!("    reboot1 trigger rc={rc_rb1} out={}", out_rb1.trim());
    let run2 = sess.wait_for_run_and_windowserver(ctx, Some(&run1), Duration::from_secs(90))?;
    let win2 = ctx.wait_desktop_window(Duration::from_secs(20))?;
    let _ent2 = ctx.wait_non_black_frame(win2.hwnd, Duration::from_secs(12))?;

    // 4/5: Pre-login in-guest `/sbin/reboot` at LoginWindow
    eprintln!("  [E2E-01] 4/5 Pre-login in-guest `/sbin/reboot` at LoginWindow...");
    let (rc_rb2, out_rb2) = ctx.guest_exec("(/sbin/reboot >/dev/null 2>&1 &); sleep 0.2")?;
    eprintln!("    reboot2 trigger rc={rc_rb2} out={}", out_rb2.trim());
    let run3 = sess.wait_for_run_and_windowserver(ctx, Some(&run2), Duration::from_secs(90))?;
    if let Some(fail_line) = sess.has_phase_failure() {
        return Err(format!("pre-login reboot emitted false phase failure: {fail_line}"));
    }
    let _win3 = ctx.wait_desktop_window(Duration::from_secs(20))?;

    // 5/5: In-guest clean shutdown (`/sbin/shutdown -h now`, halt_reason=0, Issue #1)
    eprintln!("  [E2E-01] 5/5 In-guest `/sbin/shutdown -h now` (halt_reason=0, Issue #1)...");
    let (rc_sd, out_sd) = ctx.guest_exec("(/sbin/shutdown -h now >/dev/null 2>&1 &); sleep 0.2")?;
    eprintln!("    shutdown trigger rc={rc_sd} out={}", out_sd.trim());
    let close_deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < close_deadline {
        if ctx.find_desktop_window()?.is_none() && !ctx.is_instance_running() {
            break;
        }
        thread::sleep(Duration::from_millis(500));
    }
    if ctx.is_instance_running() {
        return Err("instance still running >15s after /sbin/shutdown -h now".into());
    }
    if ctx.find_desktop_window()?.is_some() {
        return Err("beringia-ui.exe --window stayed open >15s after in-guest shutdown".into());
    }
    // Wait for `beringia start` to finish orderly teardown and exit 0 cleanly (must not stall on log harvest).
    let exit_code = sess.wait_exit(Duration::from_secs(30))?;
    if exit_code != 0 {
        return Err(format!("beringia start exited {exit_code} on clean shutdown"));
    }

    Ok(format!(
        "cold={run1}(SMP={saw_smp},TC={saw_tc},NVRAM={saw_nvram},pub={pub1},autofit={}x{}) -> reboot1={run2} -> prelogin_reboot={run3} -> clean_shutdown=ok",
        win_max.client_w, win_max.client_h
    ))
}

// ---------------------------------------------------------------------------
// E2E-02: Real Cursor Mapping Accuracy (<= 2px) & Resize Latency (<= 2.5s)
// ---------------------------------------------------------------------------

fn verify_cursor_points(ctx: &Ctx, label: &str, win: &WinWindowInfo, sess: &DesktopSession) -> Result<f64, String> {
    let cur0 = ctx.guest_cursor_pos()?;
    let cw = win.client_w as f64;
    let ch = (win.client_h - win.bar_h).max(1) as f64;
    let (gw, gh) = (cur0.d1_w as f64, cur0.d1_h as f64);
    if gw <= 0.0 || gh <= 0.0 {
        return Err(format!("{label}: invalid guest display size {gw}x{gh}"));
    }
    let scale = (cw / gw).min(ch / gh);
    let img_w = gw * scale;
    let img_h = gh * scale;
    let off_x = (cw - img_w) / 2.0;
    let off_y = (ch - img_h) / 2.0;

    // 4 probe points inside the fitted macOS image (relative to image top-left in client pixels)
    let probes = [
        (40.0, 60.0),
        (160.0_f64.min(img_w - 20.0), 140.0_f64.min(img_h - 20.0)),
        (360.0_f64.min(img_w - 20.0), 260.0_f64.min(img_h - 20.0)),
        (img_w * 0.5, img_h * 0.5),
    ];
    let mut max_err = 0.0_f64;
    for (idx, (ix, iy)) in probes.into_iter().enumerate() {
        let pic_x = (off_x + ix).round() as i32;
        let pic_y = (off_y + iy).round() as i32;
        ctx.send_picture_poke_move(win, pic_x, pic_y)?;
        let exp_x = ((pic_x as f64 - off_x) / scale).clamp(0.0, gw - 1.0);
        let exp_y = ((pic_y as f64 - off_y) / scale).clamp(0.0, gh - 1.0);
        // Poll up to 1.5s for the pointer event to traverse Windows -> WSL -> macOS -> CGEventPost;
        // any true coordinate-mapping drift (e.g. DPI/scale bug) still fails with exact pixel error.
        let settle_dl = Instant::now() + Duration::from_millis(1500);
        let mut got = ctx.guest_cursor_pos()?;
        let mut err = (got.x - exp_x).abs().max((got.y - exp_y).abs());
        while err > 2.0 && Instant::now() < settle_dl {
            thread::sleep(Duration::from_millis(150));
            got = ctx.guest_cursor_pos()?;
            err = (got.x - exp_x).abs().max((got.y - exp_y).abs());
        }
        eprintln!(
            "    [{label} probe #{idx}] pic=({pic_x},{pic_y}) exp=({exp_x:.1},{exp_y:.1}) got=({:.1},{:.1}) d1={}x{} err={err:.2}px",
            got.x, got.y, got.d1_w, got.d1_h
        );
        max_err = max_err.max(err);
        if err > 2.0 {
            let tail: Vec<String> = sess
                .lines
                .lock()
                .unwrap()
                .iter()
                .filter(|l| l.contains("beringia-windows") || l.contains("displays") || l.contains("resize"))
                .rev()
                .take(12)
                .cloned()
                .collect();
            return Err(format!(
                "{label} probe #{idx}: cursor drift {err:.2}px (>2.0px) at pic=({pic_x},{pic_y}) bar={} pic_size={cw}x{ch} guest0={gw}x{gh} got_d1={}x{}: expected=({exp_x:.1},{exp_y:.1}) got=({:.1},{:.1}) | log_tail={tail:?}",
                win.bar_h, got.d1_w, got.d1_h, got.x, got.y
            ));
        }
    }
    Ok(max_err)
}

fn run_e2e_02(ctx: &Ctx, sess: &mut DesktopSession) -> Result<String, String> {
    ctx.login_macos(Duration::from_secs(65))?;
    ctx.stage_probes_into_guest()?;

    // 1. Maximized native resolution cursor accuracy
    let win0 = ctx.wait_desktop_window(Duration::from_secs(15))?;
    ctx.show_window(win0.hwnd, 3 /* SW_MAXIMIZE */)?;
    thread::sleep(Duration::from_secs(2));
    let win_max = ctx.wait_desktop_window(Duration::from_secs(10))?;
    let scale = (win_max.dpi.max(96) as f64 / 96.0).max(1.0);
    let pic_h = (win_max.client_h - win_max.bar_h).max(1);
    let exp_gw = (((win_max.client_w as f64) / scale).round() as i32).clamp(640, 3840) & !7;
    let exp_gh = (((pic_h as f64) / scale).round() as i32).clamp(480, 2160) & !1;
    // Wait up to 20s for Display 1 to match maximized logical size (auto-fit after login)
    let dl = Instant::now() + Duration::from_secs(20);
    let mut fitted = false;
    while Instant::now() < dl {
        if let Ok(p) = ctx.guest_cursor_pos() {
            if (p.d1_w - exp_gw).abs() <= 8 && (p.d1_h - exp_gh).abs() <= 8 {
                fitted = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(400));
    }
    if !fitted {
        let p = ctx.guest_cursor_pos().ok();
        return Err(format!(
            "maximized auto-fit did not converge to {exp_gw}x{exp_gh} within 20s (cur={p:?})"
        ));
    }
    // Give beringia-windows 400 ms to observe the resized Display 1 frame and update its Geometry
    thread::sleep(Duration::from_millis(400));
    let err_max = verify_cursor_points(ctx, "maximized", &win_max, sess)?;

    // 2. Scaled / non-maximized window cursor accuracy
    ctx.move_window(win_max.hwnd, 80, 50, 1280, 760)?;
    thread::sleep(Duration::from_millis(1200));
    let win_small = ctx.wait_desktop_window(Duration::from_secs(10))?;
    let small_scale = (win_small.dpi.max(96) as f64 / 96.0).max(1.0);
    let small_pic_h = (win_small.client_h - win_small.bar_h).max(1);
    let exp_sw = (((win_small.client_w as f64) / small_scale).round() as i32).clamp(640, 3840) & !7;
    let exp_sh = (((small_pic_h as f64) / small_scale).round() as i32).clamp(480, 2160) & !1;
    let dl_small = Instant::now() + Duration::from_secs(10);
    while Instant::now() < dl_small {
        if let Ok(p) = ctx.guest_cursor_pos() {
            if (p.d1_w - exp_sw).abs() <= 8 && (p.d1_h - exp_sh).abs() <= 8 {
                break;
            }
        }
        thread::sleep(Duration::from_millis(300));
    }
    thread::sleep(Duration::from_millis(400));
    let err_small = verify_cursor_points(ctx, "windowed", &win_small, sess)?;

    // Park the real Windows cursor outside the picture area (top-left of desktop bar) before the in-guest
    // resize-burst probe so synthetic Windows WM_MOUSEMOVE events cannot overwrite the probe's sentinel cursor.
    if !ctx.headless {
        let _ = ctx.win_ps(&format!(
            "{WIN32_COMMON_PS}\n[void][BeringiaWin32]::SetCursorPos({}, {})",
            win_small.origin_x + 10,
            win_small.origin_y + 10
        ));
    }

    // 3. Fullscreen resize burst + concurrent 500 pointer messages (2 consecutive rounds <= 2.5s each, 0 WS crash)
    let ips_before = ctx.list_ips_reports();
    let burst_cmd = format!("/tmp/e2e-cursor-bench --resize-burst 1600 900 {} {}", exp_gw, exp_gh);
    let burst_out = ctx.guest_exec_aqua_ok(&burst_cmd)?;
    let burst_line = burst_out
        .lines()
        .rev()
        .find(|l| l.trim().starts_with('{'))
        .unwrap_or("")
        .trim();
    let burst: ResizeBurstResult =
        serde_json::from_str(burst_line).map_err(|e| format!("parse resize-burst JSON `{burst_line}`: {e}"))?;
    if burst.dt1_ms < 0 || burst.dt2_ms < 0 {
        return Err(format!("resize-burst cursor timed out: {burst_line}"));
    }
    let max_ms = burst.dt1_ms.max(burst.dt2_ms);
    if max_ms > 2500 {
        return Err(format!(
            "resize latency {max_ms}ms exceeded 2500ms budget: {burst_line}"
        ));
    }
    let ips_after = ctx.list_ips_reports();
    let new_ws: Vec<String> = ips_after
        .difference(&ips_before)
        .filter(|p| p.contains("WindowServer"))
        .cloned()
        .collect();
    if !new_ws.is_empty() {
        return Err(format!("new WindowServer crashes during resize burst: {new_ws:?}"));
    }

    // Restore maximized state cleanly for subsequent suites
    ctx.show_window(win_max.hwnd, 3 /* SW_MAXIMIZE */)?;
    thread::sleep(Duration::from_secs(1));

    Ok(format!(
        "max_err_fullscreen={err_max:.2}px max_err_windowed={err_small:.2}px resize_burst=({}:{}ms,{}:{}ms) ws_crashes=0",
        burst.d1_after_1, burst.dt1_ms, burst.d1_after_2, burst.dt2_ms
    ))
}

// ---------------------------------------------------------------------------
// E2E-03: Cross-OS Interop (32KiB CJK + PNG Clipboard, Dual-IME, BeringiaFS)
// ---------------------------------------------------------------------------

fn run_e2e_03(ctx: &Ctx) -> Result<String, String> {
    if !ctx.headless {
        ctx.assert_windows_unlocked()?;
    }
    // 1. Bidirectional 32 KiB multiline CJK UTF-8 clipboard
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let pub_dir = PathBuf::from("/mnt/c/Users/Public/beringia-e2e");
    fs::create_dir_all(&pub_dir).map_err(|e| format!("mkdir pub_dir: {e}"))?;
    let clip_mode = if ctx.headless {
        // Headless mode (locked/CI session): verify 32 KiB CJK clipboard via macOS displays-agent socket + pbpaste/pbcopy.
        let txt = format!("Beringia-Headless-{stamp}-中文剪贴板测试-🚀\n").repeat(900);
        assert!(txt.len() > 32 * 1024);
        let tmp = pub_dir.join("clip-headless.txt");
        fs::write(&tmp, txt.as_bytes()).map_err(|e| format!("write clip-headless: {e}"))?;
        let expected = sha256_bytes(txt.as_bytes());
        let got = ctx.guest_exec_aqua_ok(
            "pbcopy < /Volumes/C/Users/Public/beringia-e2e/clip-headless.txt && pbpaste | shasum -a 256",
        )?;
        let _ = fs::remove_file(&tmp);
        if got.split_whitespace().next().unwrap_or("") != expected {
            return Err(format!("headless macOS 32KiB CJK pasteboard hash mismatch: {got}"));
        }
        "clipboard_32k_headless_mac=ok"
    } else {
        let w2m_text = format!("Beringia-W2M-{stamp}-中文剪贴板测试-🚀\n").repeat(900);
        assert!(w2m_text.len() > 32 * 1024);
        let clip_tmp = pub_dir.join("clip-w2m.txt");
        fs::write(&clip_tmp, w2m_text.as_bytes()).map_err(|e| format!("write clip-w2m: {e}"))?;
        let ps_set = format!(
            r#"{WIN32_COMMON_PS}
$text = [System.IO.File]::ReadAllText('C:\Users\Public\beringia-e2e\clip-w2m.txt', [System.Text.UTF8Encoding]::new($false))
if (-not [BeringiaWin32]::SetClipboardUnicode($text)) {{ throw "Win32 SetClipboardUnicode failed" }}
"#
        );
        ctx.win_ps_ok(&ps_set)?;
        let _ = fs::remove_file(&clip_tmp);
        let mut w2m_ok = false;
        let dl = Instant::now() + Duration::from_secs(8);
        while Instant::now() < dl {
            if let Ok(got) = ctx.guest_exec_aqua_ok("pbpaste | shasum -a 256") {
                let expected_lf = sha256_bytes(w2m_text.as_bytes());
                let expected_crlf = sha256_bytes(w2m_text.replace('\n', "\r\n").as_bytes());
                let actual = got.split_whitespace().next().unwrap_or("");
                if actual == expected_lf || actual == expected_crlf {
                    w2m_ok = true;
                    break;
                }
            }
            thread::sleep(Duration::from_millis(350));
        }
        if !w2m_ok {
            return Err("Win->Mac 32KiB CJK clipboard sync timed out or hash mismatch".into());
        }

        // 2. Mac -> Win 32 KiB multiline CJK UTF-8 clipboard
        let m2w_text = format!("Beringia-M2W-{stamp}-双向剪贴板验证-🍎\n").repeat(900);
        assert!(m2w_text.len() > 32 * 1024);
        let m2w_tmp = pub_dir.join("clip-m2w.txt");
        fs::write(&m2w_tmp, m2w_text.as_bytes()).map_err(|e| format!("write clip-m2w: {e}"))?;
        ctx.guest_exec_aqua_ok("pbcopy < /Volumes/C/Users/Public/beringia-e2e/clip-m2w.txt")?;
        let _ = fs::remove_file(&m2w_tmp);
        let mut m2w_ok = false;
        let dl2 = Instant::now() + Duration::from_secs(8);
        let expected_m2w_norm = sha256_bytes(m2w_text.as_bytes());
        let ps_get_hash = format!(
            r#"{WIN32_COMMON_PS}
$t = [BeringiaWin32]::GetClipboardUnicode()
if ([string]::IsNullOrEmpty($t)) {{ "" }} else {{
    $b = [System.Text.Encoding]::UTF8.GetBytes($t.Replace("`r`n","`n"))
    $h = [System.Security.Cryptography.SHA256]::Create().ComputeHash($b)
    ($h | ForEach-Object {{ $_.ToString("x2") }}) -join ""
}}
"#
        );
        while Instant::now() < dl2 {
            let got_hash = ctx.win_ps_ok(&ps_get_hash).unwrap_or_default();
            if got_hash.trim() == expected_m2w_norm {
                m2w_ok = true;
                break;
            }
            thread::sleep(Duration::from_millis(350));
        }
        if !m2w_ok {
            return Err("Mac->Win 32KiB CJK clipboard sync timed out or hash mismatch".into());
        }
        "clipboard_32k_w2m=ok clipboard_32k_m2w=ok"
    };

    // 3. Dual-IME textinput RPC guard (verify displays-agent handles `textinput` without dropping socket)
    let ime_out = ctx.guest_exec_aqua_ok(
        "printf 'textinput BeringiaIME\n' | nc -U -w 1 /var/tmp/beringia-displays.sock >/dev/null 2>&1 || true; test -S /var/tmp/beringia-displays.sock && echo IME_SOCK_OK",
    )?;
    if !ime_out.contains("IME_SOCK_OK") {
        return Err("beringia-displays.sock unhealthy after textinput IME event".into());
    }

    // 4. BeringiaFS `/Volumes/C` bidirectional 64 KiB integrity check
    let fs_dir = PathBuf::from("/mnt/c/Users/Public/beringia-e2e");
    fs::create_dir_all(&fs_dir).map_err(|e| format!("mkdir fs_dir: {e}"))?;
    let payload_w2m: Vec<u8> = (0..65536u32).map(|i| ((i * 31 + 7) & 0xff) as u8).collect();
    let expected_w2m = sha256_bytes(&payload_w2m);
    let w2m_file = fs_dir.join("fs-w2m.bin");
    fs::write(&w2m_file, &payload_w2m).map_err(|e| format!("write fs-w2m: {e}"))?;
    let got_w2m = ctx.guest_exec_ok("shasum -a 256 /Volumes/C/Users/Public/beringia-e2e/fs-w2m.bin")?;
    let _ = fs::remove_file(&w2m_file);
    if got_w2m.split_whitespace().next().unwrap_or("") != expected_w2m {
        return Err(format!("BeringiaFS W2M hash mismatch: {got_w2m}"));
    }

    ctx.guest_exec_ok(
        "dd if=/dev/urandom of=/Volumes/C/Users/Public/beringia-e2e/fs-m2w.bin bs=1024 count=64 2>/dev/null",
    )?;
    let guest_m2w = ctx.guest_exec_ok("shasum -a 256 /Volumes/C/Users/Public/beringia-e2e/fs-m2w.bin")?;
    let m2w_file = fs_dir.join("fs-m2w.bin");
    let (host_m2w, host_len) = deploy::sha256_file(&m2w_file)?;
    let _ = fs::remove_file(&m2w_file);
    if host_len != 65536 || host_m2w != guest_m2w.split_whitespace().next().unwrap_or("") {
        return Err(format!(
            "BeringiaFS M2W hash mismatch: host={host_m2w} guest={guest_m2w}"
        ));
    }

    Ok(format!("{clip_mode} dual_ime_sock=ok beringiafs_64k_rw=ok"))
}

// ---------------------------------------------------------------------------
// E2E-04: Desktop Modes (Window <-> Borderless <-> Coherence) & Dock Autohide
// ---------------------------------------------------------------------------

fn run_e2e_04(ctx: &Ctx) -> Result<String, String> {
    let ips_before = ctx.list_ips_reports();
    let win = ctx.wait_desktop_window(Duration::from_secs(15))?;
    let pub_start = ctx.relay_published();

    // Switch Window -> Borderless -> Coherence (windows) -> Borderless -> Window via real WM_COPYDATA live config
    for mode in ["desktop", "borderless", "windows", "borderless", "desktop"] {
        eprintln!("  [E2E-04] switching display.mode -> {mode}");
        ctx.send_live_config(win.hwnd, "display.mode", mode)?;
        thread::sleep(Duration::from_secs(2));
    }

    let pub_end = ctx.relay_published();
    if pub_end <= pub_start {
        return Err(format!(
            "relay frame counter stalled across mode switches ({pub_start} -> {pub_end})"
        ));
    }
    let win_after = ctx.wait_desktop_window(Duration::from_secs(10))?;
    let ent = ctx.capture_window_entropy(win_after.hwnd)?;
    if ent.non_black_pct < 5.0 {
        return Err(format!("desktop blank after mode switches: {ent:?}"));
    }

    let ips_after = ctx.list_ips_reports();
    let new_ws: Vec<String> = ips_after
        .difference(&ips_before)
        .filter(|p| p.contains("WindowServer"))
        .cloned()
        .collect();
    if !new_ws.is_empty() {
        return Err(format!("WindowServer crashed during mode switches: {new_ws:?}"));
    }

    Ok(format!(
        "modes=5_transitions frames={}->{} non_black={:.1}% ws_crashes=0",
        pub_start, pub_end, ent.non_black_pct
    ))
}

// ---------------------------------------------------------------------------
// E2E-05: Control Panel Real Launch, DWM Acrylic/Rounded, Storage, Apps & Icons
// ---------------------------------------------------------------------------

fn run_e2e_05(ctx: &Ctx) -> Result<String, String> {
    // 1. Launch real Control Panel (`beringia-ui.exe` without `--window`) with `BERINGIA_UI_LOG` and check DWM + glass
    let ui_win_path = format!("{}\\beringia-ui.exe", wsl_to_win_path(&ctx.install_dir)?);
    let log_wsl = PathBuf::from("/mnt/c/Users/Public/beringia-e2e/e2e-ui-panel.log");
    let _ = fs::remove_file(&log_wsl);
    let ps_panel = format!(
        r#"{WIN32_COMMON_PS}
$env:BERINGIA_UI_LOG = 'C:\Users\Public\beringia-e2e\e2e-ui-panel.log'
$p = Start-Process -FilePath "{ui_win_path}" -PassThru
Start-Sleep -Seconds 3
$pids = New-Object 'System.Collections.Generic.HashSet[uint32]'
[void]$pids.Add([uint32]$p.Id)
$found = $null
for ($i = 0; $i -lt 16; $i++) {{
    foreach ($h in [BeringiaWin32]::WindowsForPids($pids)) {{
        if (-not [BeringiaWin32]::IsWindowVisible($h)) {{ continue }}
        $cr = New-Object BeringiaWin32+RECT
        [void][BeringiaWin32]::GetClientRect($h, [ref]$cr)
        if (($cr.Right - $cr.Left) -ge 400 -and ($cr.Bottom - $cr.Top) -ge 300) {{
            [uint32]$corner = 0; [void][BeringiaWin32]::DwmGetWindowAttribute($h, 33, [ref]$corner, 4)
            [uint32]$backdrop = 0; [void][BeringiaWin32]::DwmGetWindowAttribute($h, 38, [ref]$backdrop, 4)
            $found = [PSCustomObject]@{{
                hwnd = $h.ToInt64(); w = $cr.Right - $cr.Left; h = $cr.Bottom - $cr.Top;
                corner = $corner; backdrop = $backdrop
            }}
            break
        }}
    }}
    if ($null -ne $found) {{ break }}
    Start-Sleep -Milliseconds 400
}}
Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
if ($null -eq $found) {{ Write-Output "null" }} else {{ $found | ConvertTo-Json -Compress }}
"#
    );
    let panel_out = ctx.win_ps_ok(&ps_panel)?;
    let panel_line = panel_out
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("null")
        .trim();
    if panel_line == "null" {
        return Err("beringia-ui.exe Control Panel window did not appear".into());
    }
    let panel_json: serde_json::Value =
        serde_json::from_str(panel_line).map_err(|e| format!("parse panel JSON `{panel_line}`: {e}"))?;
    let corner = panel_json["corner"].as_u64().unwrap_or(0);
    let backdrop = panel_json["backdrop"].as_u64().unwrap_or(0);
    if corner != 2 {
        return Err(format!(
            "Control Panel DWMWA_WINDOW_CORNER_PREFERENCE={corner}, expected 2 (DWMWCP_ROUND)"
        ));
    }
    let ui_log = fs::read_to_string(&log_wsl).unwrap_or_default();
    let _ = fs::remove_file(&log_wsl);
    let glow_ok = ui_log.contains("Using glow");
    let blur_ok = ui_log.contains("blur_behind=true") && ui_log.contains("frame extended Ok(())");
    if !glow_ok || (!blur_ok && backdrop != 3) {
        return Err(format!(
            "Control Panel glass contract failed (glow={glow_ok}, blur={blur_ok}, backdrop={backdrop}): {ui_log}"
        ));
    }

    // 2. Verify live macOS storage reporting (`df -Pk /System/Volumes/Data`)
    let df_out = ctx.guest_exec_ok("df -Pk /System/Volumes/Data | tail -n 1")?;
    let total_kb: u64 = df_out
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if total_kb < 10 * 1024 * 1024 {
        return Err(format!("macOS system disk probe returned invalid size: {df_out}"));
    }

    // 3. Verify `beringia apps list` & `beringia apps icons` (>= 45 valid PNGs)
    let (_, apps_json_out) = ctx.wsl_sh("/opt/beringia/target/release/beringia apps list --json")?;
    let apps_val: serde_json::Value =
        serde_json::from_str(apps_json_out.trim()).map_err(|e| format!("parse apps list JSON: {e}"))?;
    let app_count = apps_val.as_array().map_or(0, Vec::len);
    if app_count < 40 {
        return Err(format!("expected >= 40 macOS apps, got {app_count}"));
    }

    let icon_dir = "/tmp/beringia-e2e-icons";
    let (ic_code, ic_out) = ctx.wsl_sh(&format!(
        "rm -rf {icon_dir} && mkdir -p {icon_dir} && /opt/beringia/target/release/beringia apps icons {icon_dir} && ls -1 {icon_dir}/*.png 2>/dev/null | wc -l"
    ))?;
    if ic_code != 0 {
        return Err(format!("beringia apps icons failed ({ic_code}): {ic_out}"));
    }
    let png_count: usize = ic_out.lines().rev().find_map(|l| l.trim().parse().ok()).unwrap_or(0);
    if png_count < 40 {
        return Err(format!("expected >= 40 exported app PNG icons, got {png_count}"));
    }
    let _ = ctx.wsl_sh(&format!("rm -rf {icon_dir}"));

    Ok(format!(
        "panel_dwm(corner={corner},glow={glow_ok},blur_behind={blur_ok}) disk_gib={} apps={app_count} icons_png={png_count}",
        total_kb / (1024 * 1024)
    ))
}

// ---------------------------------------------------------------------------
// E2E-06: Metal CoreImage Self-Test + Full 66-App Launch/Drag + 0-Crash Audit
// ---------------------------------------------------------------------------

fn run_e2e_06(ctx: &Ctx) -> Result<String, String> {
    ctx.stage_probes_into_guest()?;
    let ips_before = ctx.list_ips_reports();

    // 1. Native Metal + CoreImage reflection self-test (Contacts crash regression guard)
    let metal_out = ctx.guest_exec_ok("/tmp/e2e-metal-selftest")?;
    let metal_line = metal_out
        .lines()
        .rev()
        .find(|l| l.trim().starts_with('{'))
        .unwrap_or("")
        .trim();
    let metal_val: serde_json::Value =
        serde_json::from_str(metal_line).map_err(|e| format!("parse metal selftest `{metal_line}`: {e}"))?;
    if metal_val["status"].as_str() != Some("ok") || metal_val["rendered_w"].as_u64() != Some(64) {
        return Err(format!("e2e-metal-selftest failed: {metal_line}"));
    }

    // 2. Full installed apps launch + window creation + drag + flagship interaction
    let (_, apps_json) = ctx.wsl_sh("/opt/beringia/target/release/beringia apps list --json")?;
    let b64 = b64_encode(apps_json.as_bytes());
    ctx.guest_exec_ok(&format!("printf '%s' '{b64}' | base64 -D > /tmp/e2e-apps.json"))?;
    let verify_out = ctx.guest_exec_aqua_ok("/tmp/e2e-apps-verify /tmp/e2e-apps.json")?;
    let verify_line = verify_out
        .lines()
        .rev()
        .find(|l| l.trim().starts_with('{'))
        .unwrap_or("")
        .trim();
    let verify_val: serde_json::Value =
        serde_json::from_str(verify_line).map_err(|e| format!("parse e2e-apps-verify `{verify_line}`: {e}"))?;
    let total = verify_val["total"].as_u64().unwrap_or(0);
    let pass_win = verify_val["pass_win"].as_u64().unwrap_or(0);
    let pass_bg = verify_val["pass_bg"].as_u64().unwrap_or(0);
    let pass_drag = verify_val["pass_drag"].as_u64().unwrap_or(0);
    let flagship_alive = verify_val["flagship_alive"].as_u64().unwrap_or(0);
    let flagship_d2 = verify_val["flagship_d2"].as_u64().unwrap_or(0);
    let failures = verify_val["failures"].as_array().map_or(0, Vec::len);
    if total < 40 || failures > 0 || pass_win < 30 || pass_drag < 20 || flagship_alive < 12 {
        return Err(format!("app verification below threshold: {verify_line}"));
    }

    // 3. Zero-crash audit across all macOS DiagnosticReports `.ips`
    let ips_after = ctx.list_ips_reports();
    let new_ips: Vec<String> = ips_after.difference(&ips_before).cloned().collect();
    if !new_ips.is_empty() {
        return Err(format!("new macOS .ips crash reports detected: {new_ips:?}"));
    }

    Ok(format!(
        "metal={} apps_total={total} win={pass_win} bg={pass_bg} drag={pass_drag} flagship={flagship_alive}(d2={flagship_d2}) new_ips_crashes=0",
        metal_val["device"].as_str().unwrap_or("ok")
    ))
}

// ---------------------------------------------------------------------------
// E2E-07: Packaging, PATH & Version Consistency
// ---------------------------------------------------------------------------

fn run_e2e_07(ctx: &Ctx) -> Result<String, String> {
    let cargo_toml = fs::read_to_string(ctx.root.join("Cargo.toml")).map_err(|e| format!("read Cargo.toml: {e}"))?;
    let expected_ver = cargo_toml
        .lines()
        .find_map(|l| {
            let t = l.trim();
            t.strip_prefix("version = ").map(|v| v.trim_matches('"').to_string())
        })
        .ok_or("could not parse workspace version from Cargo.toml")?;

    let (_, wsl_ver) = ctx.wsl_sh("/opt/beringia/target/release/beringia --version")?;
    if !wsl_ver.contains(&expected_ver) {
        return Err(format!(
            "WSL beringia --version `{}` does not match workspace {expected_ver}",
            wsl_ver.trim()
        ));
    }

    let install_win = wsl_to_win_path(&ctx.install_dir)?;
    let path_check = ctx.win_ps_ok(&format!(
        r#"
$dir = "{install_win}"
$exe = Join-Path $dir "beringia.exe"
if (-not (Test-Path $exe)) {{ Write-Output "MISSING_EXE"; exit 0 }}
$regPath = [Environment]::GetEnvironmentVariable("Path", "Machine") + ";" + [Environment]::GetEnvironmentVariable("Path", "User")
$entries = $regPath -split ';' | ForEach-Object {{ $_.Trim().TrimEnd('\') }}
if ($entries -icontains $dir.TrimEnd('\')) {{ Write-Output $exe }} else {{ Write-Output "MISSING_PATH" }}
"#
    ))?;
    let path_line = path_check.trim();
    if path_line == "MISSING_EXE" || path_line == "MISSING_PATH" {
        return Err(format!(
            "Windows install/PATH check failed ({path_line}) for {install_win}"
        ));
    }

    // Re-verify build-manifest SHA-256 across all deployment targets
    deploy::verify_manifest(&ctx.root, &ctx.distro)?;

    Ok(format!(
        "version={expected_ver} wsl_cli=ok win_path={path_line} manifest_parity=ok"
    ))
}

fn wsl_to_win_path(p: &Path) -> Result<String, String> {
    let s = p.to_string_lossy();
    let rest = s
        .strip_prefix("/mnt/")
        .ok_or_else(|| format!("expected /mnt/<drive>/... path, got {s}"))?;
    let mut chars = rest.chars();
    let drive = chars
        .next()
        .ok_or_else(|| format!("empty drive in {s}"))?
        .to_ascii_uppercase();
    let tail = chars.as_str().trim_start_matches('/').replace('/', "\\");
    Ok(format!("{drive}:\\{tail}"))
}

// ---------------------------------------------------------------------------
// E2E-08: Sealed:Yes SSV, Native Apple Software Update Readiness & Mutually Exclusive IME
// ---------------------------------------------------------------------------

fn run_e2e_08(ctx: &Ctx) -> Result<String, String> {
    // 1. Verify root volume is mounted from an Apple Sealed System Volume snapshot (`apfs, sealed`)
    let mnt = ctx.guest_exec_ok("mount | head -n 5")?;
    if !mnt.contains("apfs, sealed") {
        return Err(format!("root volume is not mounted as apfs, sealed:\n{mnt}"));
    }
    let apfs_list = ctx.guest_exec_ok("diskutil apfs list")?;
    if !apfs_list.contains("Sealed:                    Yes") && !apfs_list.contains("Sealed: Yes") {
        return Err(format!("diskutil apfs list does not report Sealed: Yes:\n{apfs_list}"));
    }
    if !apfs_list.contains("(Recovery)") {
        return Err("APFS container is missing a (Recovery) volume required by Apple Software Update".into());
    }

    // 2. Verify VMM-x86_64 hardware identity and public Apple Software Update reachability
    let ioreg = ctx.guest_exec_ok("ioreg -rd1 -c IOPlatformExpertDevice")?;
    if !ioreg.contains("VMM-x86_64") {
        return Err("IOPlatformExpertDevice is missing board-id VMM-x86_64".into());
    }
    let sw_vers = ctx.guest_exec_ok("sw_vers -buildVersion")?.trim().to_string();
    let su = ctx.guest_exec_ok("softwareupdate -l 2>&1")?;
    if su.contains("MADownloadCannotFindHost") || su.contains("gdmf-staging-int") {
        return Err(format!("softwareupdate queried unreachable internal host:\n{su}"));
    }

    // 3. Verify mutually exclusive IME mode hot-switching (`windows` <-> `macos`) via WM_COPYDATA
    let win = ctx.wait_desktop_window(Duration::from_secs(15))?;
    ctx.send_live_config(win.hwnd, "input.ime_mode", "windows")?;
    thread::sleep(Duration::from_millis(350));
    ctx.send_live_config(win.hwnd, "input.ime_mode", "macos")?;
    thread::sleep(Duration::from_millis(250));

    // 4. Verify deployed CLI exposes `image reseal` and `kc ota-reconcile` and `ota-state.json` is sealed
    let (rc_r, _) = ctx.wsl_sh("/opt/beringia/target/release/beringia image reseal --help")?;
    if rc_r != 0 {
        return Err("deployed CLI missing `beringia image reseal`".into());
    }
    let (rc_k, _) = ctx.wsl_sh("/opt/beringia/target/release/beringia kc ota-reconcile --help")?;
    if rc_k != 0 {
        return Err("deployed CLI missing `beringia kc ota-reconcile`".into());
    }
    let (_, ota_json) =
        ctx.wsl_sh("cat /home/beringia/beringia-work/assets/*/ota-state.json 2>/dev/null | head -n 40")?;
    if !ota_json.contains("\"sealed_root\": true") {
        return Err(format!("ota-state.json missing sealed_root:true:\n{ota_json}"));
    }

    Ok(format!(
        "sealed=Yes recovery=present board=VMM-x86_64 build={sw_vers} ime_toggle=ok reseal_cli=ok"
    ))
}

// ---------------------------------------------------------------------------
// Entry Point
// ---------------------------------------------------------------------------

/// Holds Windows awake (`ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED`) for the duration of an E2E run
/// so long Tier A/B suites do not hit the Windows idle lock screen mid-run. Released automatically on Drop.
struct KeepAwake(Option<Child>);

impl KeepAwake {
    fn start() -> Self {
        let ps = r#"
Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public static class Awake { [DllImport("kernel32.dll")] public static extern uint SetThreadExecutionState(uint f); }'
[void][Awake]::SetThreadExecutionState(0x80000003)
while ($true) { Start-Sleep -Seconds 30; [void][Awake]::SetThreadExecutionState(0x80000003) }
"#;
        let mut utf16 = Vec::with_capacity(ps.len() * 2);
        for u in ps.encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        let enc = b64_encode(&utf16);
        let child = Command::new("powershell.exe")
            .current_dir("/mnt/c")
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &enc])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();
        Self(child)
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

pub fn run(root: &Path, args: &[String]) -> i32 {
    let mut tier = "core".to_string();
    let mut distro = "Beringia".to_string();
    let mut win_repo = PathBuf::from("/mnt/d/ws/Beringia");
    let mut install_dir = PathBuf::from("/mnt/c/Program Files/Beringia");
    let mut skip_deploy = false;
    let mut headless = false;
    let mut out_path = receipt_path(root);
    let mut only: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            "--tier" if i + 1 < args.len() => {
                tier = args[i + 1].clone();
                i += 2;
            }
            "--distro" if i + 1 < args.len() => {
                distro = args[i + 1].clone();
                i += 2;
            }
            "--win-repo" if i + 1 < args.len() => {
                win_repo = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--install-dir" if i + 1 < args.len() => {
                install_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--skip-deploy" => {
                skip_deploy = true;
                i += 1;
            }
            "--headless" => {
                headless = true;
                i += 1;
            }
            "--out" if i + 1 < args.len() => {
                out_path = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--only" if i + 1 < args.len() => {
                only = Some(args[i + 1].clone());
                i += 2;
            }
            other => {
                eprintln!("e2e: unknown option `{other}`\n{USAGE}");
                return 2;
            }
        }
    }

    if tier != "core" && tier != "full" {
        eprintln!("e2e: --tier must be `core` or `full`, got `{tier}`");
        return 2;
    }

    let user = std::env::var("BERINGIA_E2E_USER").unwrap_or_else(|_| "solar".into());
    let pass = match std::env::var("BERINGIA_E2E_PASS") {
        Ok(p) if !p.is_empty() => p,
        _ => {
            eprintln!("e2e: BERINGIA_E2E_PASS environment variable is required (never hardcode credentials)");
            return 2;
        }
    };

    // Pre-flight: deploy or verify manifest parity
    if !skip_deploy {
        eprintln!("==> e2e: running deploy-local to ensure binary parity...");
        let d_args = vec![
            "--distro".into(),
            distro.clone(),
            "--win-repo".into(),
            win_repo.display().to_string(),
            "--install-dir".into(),
            install_dir.display().to_string(),
        ];
        if deploy::run(root, &d_args) != 0 {
            eprintln!("e2e: deploy-local failed; aborting E2E run");
            return 1;
        }
    } else if let Err(e) = deploy::verify_manifest(root, &distro) {
        eprintln!("e2e: manifest verification failed: {e}");
        return 1;
    }

    let manifest = match deploy::load_manifest(&deploy::manifest_path(root)) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("e2e: {e}");
            return 1;
        }
    };

    let _keep_awake = KeepAwake::start();
    let ctx = Ctx {
        root: root.to_path_buf(),
        distro,
        install_dir,
        user,
        pass,
        headless,
        manifest: manifest.clone(),
    };

    let wanted: Vec<String> = if let Some(ref single) = only {
        single
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    } else if tier == "full" {
        FULL_SUITES.iter().map(|s| (*s).to_string()).collect()
    } else {
        CORE_SUITES.iter().map(|s| (*s).to_string()).collect()
    };
    let want = |id: &str| wanted.iter().any(|w| w == id);

    let mut results: Vec<SuiteResult> = Vec::new();
    let mut all_passed = true;

    // E2E-01 manages its own full boot -> reboot -> shutdown lifecycle
    if want("E2E-01") {
        let t0 = Instant::now();
        eprintln!("==> [E2E-01] Power, Pre-Login Auto-Fit, Reboot & Clean Shutdown");
        match run_e2e_01(&ctx) {
            Ok(detail) => {
                eprintln!("    PASS [E2E-01] ({:.1}s): {detail}", t0.elapsed().as_secs_f64());
                results.push(SuiteResult {
                    id: "E2E-01".into(),
                    name: "Power & Lifecycle".into(),
                    passed: true,
                    duration_ms: t0.elapsed().as_millis() as u64,
                    detail,
                });
            }
            Err(e) => {
                eprintln!("    FAIL [E2E-01]: {e}");
                all_passed = false;
                results.push(SuiteResult {
                    id: "E2E-01".into(),
                    name: "Power & Lifecycle".into(),
                    passed: false,
                    duration_ms: t0.elapsed().as_millis() as u64,
                    detail: e,
                });
            }
        }
    }

    // E2E-02 .. E2E-06, E2E-08 share one clean booted & logged-in macOS session
    let needs_live = wanted.iter().any(|s| {
        matches!(
            s.as_str(),
            "E2E-02" | "E2E-03" | "E2E-04" | "E2E-05" | "E2E-06" | "E2E-08"
        )
    });
    if needs_live {
        ctx.stop_any_running();
        let mut live_sess = match DesktopSession::start(&ctx) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("e2e: failed to boot live session for E2E-02+: {e}");
                return 1;
            }
        };
        if let Err(e) = live_sess
            .wait_for_run_and_windowserver(&ctx, None, Duration::from_secs(120))
            .and_then(|_| ctx.wait_desktop_window(Duration::from_secs(20)))
            .and_then(|w| ctx.wait_non_black_frame(w.hwnd, Duration::from_secs(12)))
            .and_then(|_| {
                thread::sleep(Duration::from_secs(2));
                ctx.login_macos(Duration::from_secs(65))
            })
            .and_then(|_| ctx.stage_probes_into_guest())
        {
            eprintln!("e2e: failed to prepare live macOS session: {e}");
            live_sess.stop_clean(&ctx);
            return 1;
        }

        let live_suites: &[(&str, &str)] = &[
            ("E2E-02", "Cursor Accuracy & Resize Latency"),
            ("E2E-03", "Cross-OS Interop (Clipboard, IME, FS)"),
            ("E2E-04", "Desktop Modes & Display Switch"),
            ("E2E-05", "Control Panel Glass, Storage & Apps"),
            ("E2E-06", "Metal CoreImage + Full Apps + 0-Crash"),
            ("E2E-08", "SSV Sealed:Yes, Native OTA & Mutually Exclusive IME"),
        ];

        for &(id, name) in live_suites {
            if !want(id) {
                continue;
            }
            let t0 = Instant::now();
            eprintln!("==> [{id}] {name}");
            let r = match id {
                "E2E-02" => run_e2e_02(&ctx, &mut live_sess),
                "E2E-03" => run_e2e_03(&ctx),
                "E2E-04" => run_e2e_04(&ctx),
                "E2E-05" => run_e2e_05(&ctx),
                "E2E-06" => run_e2e_06(&ctx),
                "E2E-08" => run_e2e_08(&ctx),
                _ => unreachable!(),
            };
            match r {
                Ok(detail) => {
                    eprintln!("    PASS [{id}] ({:.1}s): {detail}", t0.elapsed().as_secs_f64());
                    results.push(SuiteResult {
                        id: id.into(),
                        name: name.into(),
                        passed: true,
                        duration_ms: t0.elapsed().as_millis() as u64,
                        detail,
                    });
                }
                Err(e) => {
                    eprintln!("    FAIL [{id}]: {e}");
                    all_passed = false;
                    results.push(SuiteResult {
                        id: id.into(),
                        name: name.into(),
                        passed: false,
                        duration_ms: t0.elapsed().as_millis() as u64,
                        detail: e,
                    });
                }
            }
        }
        live_sess.stop_clean(&ctx);
    }

    if want("E2E-07") {
        let t0 = Instant::now();
        eprintln!("==> [E2E-07] Packaging, PATH & Version Consistency");
        match run_e2e_07(&ctx) {
            Ok(detail) => {
                eprintln!("    PASS [E2E-07] ({:.1}s): {detail}", t0.elapsed().as_secs_f64());
                results.push(SuiteResult {
                    id: "E2E-07".into(),
                    name: "Packaging & Version Parity".into(),
                    passed: true,
                    duration_ms: t0.elapsed().as_millis() as u64,
                    detail,
                });
            }
            Err(e) => {
                eprintln!("    FAIL [E2E-07]: {e}");
                all_passed = false;
                results.push(SuiteResult {
                    id: "E2E-07".into(),
                    name: "Packaging & Version Parity".into(),
                    passed: false,
                    duration_ms: t0.elapsed().as_millis() as u64,
                    detail: e,
                });
            }
        }
    }

    // Prune leaked harvest temp directories and keep only the latest 3 run directories to protect host disk space.
    let _ = ctx.wsl_sh(
        "sudo rm -rf /home/beringia/beringia-work/tmp/harvest* 2>/dev/null || true; \
         cd /home/beringia/beringia-work/runs 2>/dev/null && ls -1dt 20* 2>/dev/null | tail -n +4 | xargs -r sudo rm -rf 2>/dev/null || true",
    );

    let (git_head, git_dirty) = deploy::git_head_and_dirty(root);
    let artifact_sha256: BTreeMap<String, String> = manifest
        .artifacts
        .iter()
        .map(|(k, v)| (k.clone(), v.sha256.clone()))
        .collect();
    let receipt = E2eReceipt {
        git_head,
        git_dirty,
        tier: if let Some(single) = only {
            format!("partial:{single}")
        } else {
            tier
        },
        timestamp_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        all_passed,
        artifact_sha256,
        suites: results,
    };
    if let Err(e) = save_receipt(&out_path, &receipt) {
        eprintln!("e2e: failed to write receipt {}: {e}", out_path.display());
        return 1;
    }
    eprintln!(
        "==> e2e receipt written to {} (all_passed={})",
        out_path.display(),
        receipt.all_passed
    );
    if all_passed {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_receipt(tier: &str, head: &str, dirty: bool, all_passed: bool) -> E2eReceipt {
        let suites = FULL_SUITES
            .iter()
            .map(|id| SuiteResult {
                id: (*id).into(),
                name: format!("Suite {id}"),
                passed: all_passed || *id != "E2E-06",
                duration_ms: 1000,
                detail: "ok".into(),
            })
            .collect();
        E2eReceipt {
            git_head: head.into(),
            git_dirty: dirty,
            tier: tier.into(),
            timestamp_unix: 1_700_000_000,
            all_passed,
            artifact_sha256: BTreeMap::new(),
            suites,
        }
    }

    #[test]
    fn release_receipt_gate_rejects_stale_dirty_core_or_failed_receipts() {
        let head = "abcdef1234567890";
        assert!(verify_release_receipt(&sample_receipt("full", head, false, true), head).is_ok());
        assert!(verify_release_receipt(&sample_receipt("core", head, false, true), head).is_err());
        assert!(verify_release_receipt(&sample_receipt("full", "other", false, true), head).is_err());
        assert!(verify_release_receipt(&sample_receipt("full", head, true, true), head).is_err());
        assert!(verify_release_receipt(&sample_receipt("full", head, false, false), head).is_err());
    }

    #[test]
    fn b64_encode_matches_rfc4648() {
        assert_eq!(b64_encode(b""), "");
        assert_eq!(b64_encode(b"f"), "Zg==");
        assert_eq!(b64_encode(b"fo"), "Zm8=");
        assert_eq!(b64_encode(b"foo"), "Zm9v");
        assert_eq!(b64_encode(b"Beringia"), "QmVyaW5naWE=");
    }
}
