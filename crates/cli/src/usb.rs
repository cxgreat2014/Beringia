// SPDX-License-Identifier: GPL-2.0-only
//! WSL2-side USB passthrough CLI (`beringia usb list|attach|detach`, v0.6.0):
//! drives Windows `usbipd.exe` over WSL interop with Apple iPhone/iPad VID/PID (`05ac:*`) detection and
//! cross-re-enumeration auto-attach support for Xcode development.

use std::process::{Command, Stdio};

use serde::Serialize;

const APPLE_VID: &str = "05ac";
const APPLE_MOBILE_PIDS: &[&str] = &["12a8", "12ab", "12a0", "12a2", "1290", "1292", "1294", "1281", "1227"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UsbDevice {
    pub busid: String,
    pub vid_pid: String,
    pub description: String,
    pub state: String,
    pub apple_mobile: bool,
}

fn is_apple_mobile(vid_pid: &str, desc: &str) -> bool {
    let mut parts = vid_pid.split(':');
    let vid = parts.next().unwrap_or("");
    let pid = parts.next().unwrap_or("");
    if !vid.eq_ignore_ascii_case(APPLE_VID) {
        return false;
    }
    APPLE_MOBILE_PIDS.iter().any(|p| p.eq_ignore_ascii_case(pid))
        || desc.to_ascii_lowercase().contains("iphone")
        || desc.to_ascii_lowercase().contains("ipad")
        || desc.to_ascii_lowercase().contains("apple mobile")
}

/// Parse `usbipd.exe list` output into structured USB devices.
pub fn parse_usbipd_list(output: &str) -> Vec<UsbDevice> {
    let mut out = Vec::new();
    let mut in_connected = false;
    for raw in output.lines() {
        let line = raw.trim();
        if line.eq_ignore_ascii_case("Connected:") {
            in_connected = true;
            continue;
        }
        if line.eq_ignore_ascii_case("Persisted:") {
            break;
        }
        if !in_connected || line.is_empty() || line.starts_with("BUSID") {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let Some(busid) = tokens.next() else { continue };
        let Some(vid_pid) = tokens.next() else { continue };
        if !busid.contains('-') || !vid_pid.contains(':') {
            continue;
        }
        let Some(vp_pos) = line.find(vid_pid) else { continue };
        let rest = line[vp_pos + vid_pid.len()..].trim();
        let (desc, state) = ["Not shared", "Shared (forced)", "Shared", "Attached"]
            .iter()
            .find_map(|s| rest.strip_suffix(s).map(|d| (d.trim().to_string(), (*s).to_string())))
            .unwrap_or_else(|| match rest.rsplit_once("  ") {
                Some((d, s)) => (d.trim().to_string(), s.trim().to_string()),
                None => (rest.to_string(), "Unknown".to_string()),
            });
        let vp = vid_pid.to_ascii_lowercase();
        out.push(UsbDevice {
            busid: busid.to_string(),
            apple_mobile: is_apple_mobile(&vp, &desc),
            vid_pid: vp,
            description: desc,
            state,
        });
    }
    out
}

pub fn list_devices() -> Result<Vec<UsbDevice>, String> {
    let out = Command::new("usbipd.exe")
        .arg("list")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("usbipd.exe unavailable (install usbipd-win via `winget install usbipd`): {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "usbipd.exe list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(parse_usbipd_list(&String::from_utf8_lossy(&out.stdout)))
}

pub fn attach_device(selector: &str, distro: Option<&str>, auto_attach: bool) -> Result<UsbDevice, String> {
    let devs = list_devices()?;
    let sel = selector.trim().to_ascii_lowercase();
    let dev = devs
        .into_iter()
        .find(|d| {
            d.busid.eq_ignore_ascii_case(&sel)
                || d.vid_pid.eq_ignore_ascii_case(&sel)
                || ((sel == "iphone" || sel == "ipad") && d.apple_mobile)
        })
        .ok_or_else(|| format!("USB device {selector:?} not found in `usbipd.exe list`"))?;

    let shared = dev.state.to_ascii_lowercase().starts_with("shared") || dev.state.eq_ignore_ascii_case("attached");
    if !shared {
        let bind = Command::new("usbipd.exe")
            .args(["bind", "--busid", &dev.busid])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("usbipd.exe bind: {e}"))?;
        if !bind.status.success() {
            return Err(format!(
                "usbipd bind --busid {} failed (run once as Administrator): {}",
                dev.busid,
                String::from_utf8_lossy(&bind.stderr).trim()
            ));
        }
    }
    let mut cmd = Command::new("usbipd.exe");
    cmd.args(["attach", "--wsl"]);
    if let Some(d) = distro.filter(|s| !s.is_empty()) {
        cmd.arg(d);
    }
    if auto_attach {
        cmd.arg("--auto-attach");
    }
    cmd.args(["--busid", &dev.busid]).stdin(Stdio::null());
    let st = cmd.output().map_err(|e| format!("usbipd.exe attach: {e}"))?;
    if !st.status.success() {
        return Err(format!(
            "usbipd attach failed: {}",
            String::from_utf8_lossy(&st.stderr).trim()
        ));
    }
    Ok(dev)
}

pub fn detach_device(busid: &str) -> Result<(), String> {
    let st = Command::new("usbipd.exe")
        .args(["detach", "--busid", busid])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("usbipd.exe detach: {e}"))?;
    if !st.status.success() {
        return Err(format!(
            "usbipd detach failed: {}",
            String::from_utf8_lossy(&st.stderr).trim()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_apple_iphone_from_usbipd_list() {
        let sample = "Connected:\nBUSID  VID:PID    DEVICE                 STATE\n1-4    05ac:12a8  Apple iPhone           Shared\n2-2    046d:c52b  Logitech Receiver      Not shared\n";
        let devs = parse_usbipd_list(sample);
        assert_eq!(devs.len(), 2);
        assert!(devs[0].apple_mobile);
        assert_eq!(devs[0].busid, "1-4");
        assert!(!devs[1].apple_mobile);
    }
}
