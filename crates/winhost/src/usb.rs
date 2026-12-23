// SPDX-License-Identifier: GPL-2.0-only
//! iPhone / iPad and general USB passthrough via `usbipd-win` with Apple VID/PID cross-re-enumeration tracking
//! (`v0.6.0`).
//!
//! When an iPhone or iPad connects to Windows for Xcode development, it frequently disconnects and re-enumerates
//! with a new USB PID or BUSID (Normal `05ac:12a8` <-> Recovery `05ac:1281` <-> DFU `05ac:1227`, or Trust/Unlock
//! re-enumeration). `ReenumTracker` tracks devices by VID/PID family and automatically re-attaches them to WSL2.

use std::collections::BTreeSet;
use std::process::{Command, Stdio};

/// Apple Inc. USB Vendor ID.
pub const APPLE_VID: &str = "05ac";

/// Known Apple iOS/iPadOS PIDs (iPhone, iPad, Recovery, DFU, Apple Mobile Device).
pub const APPLE_MOBILE_PIDS: &[&str] = &["12a8", "12ab", "12a0", "12a2", "1290", "1292", "1294", "1281", "1227"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbDevice {
    pub busid: String,
    pub vid_pid: String,
    pub description: String,
    pub state: String,
}

impl UsbDevice {
    pub fn vendor_id(&self) -> &str {
        self.vid_pid.split(':').next().unwrap_or("")
    }

    pub fn product_id(&self) -> &str {
        self.vid_pid.split(':').nth(1).unwrap_or("")
    }

    pub fn is_apple(&self) -> bool {
        self.vendor_id().eq_ignore_ascii_case(APPLE_VID)
    }

    pub fn is_apple_mobile(&self) -> bool {
        self.is_apple()
            && (APPLE_MOBILE_PIDS
                .iter()
                .any(|p| p.eq_ignore_ascii_case(self.product_id()))
                || self.description.to_ascii_lowercase().contains("iphone")
                || self.description.to_ascii_lowercase().contains("ipad")
                || self.description.to_ascii_lowercase().contains("apple mobile"))
    }

    pub fn is_attached(&self) -> bool {
        self.state.eq_ignore_ascii_case("Attached")
    }

    pub fn is_shared(&self) -> bool {
        let s = self.state.to_ascii_lowercase();
        s.starts_with("shared") || s == "attached"
    }

    /// Minimal JSON object serialization (avoids pulling `serde` into `beringia-winhost`).
    pub fn to_json(&self) -> String {
        fn esc(s: &str) -> String {
            let mut out = String::with_capacity(s.len() + 2);
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        format!(
            "{{\"busid\":{},\"vid_pid\":{},\"description\":{},\"state\":{},\"apple_mobile\":{}}}",
            esc(&self.busid),
            esc(&self.vid_pid),
            esc(&self.description),
            esc(&self.state),
            self.is_apple_mobile()
        )
    }
}

/// Parse the tabular `Connected:` section of `usbipd list` output into structured [`UsbDevice`] records.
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
        // Columns: BUSID  VID:PID  DEVICE ...  STATE (Separated by 2+ spaces)
        let mut tokens = line.split_whitespace();
        let Some(busid) = tokens.next() else { continue };
        let Some(vid_pid) = tokens.next() else { continue };
        if !busid.contains('-') || !vid_pid.contains(':') {
            continue;
        }
        // Locate remainder after vid_pid
        let Some(vp_pos) = line.find(vid_pid) else { continue };
        let rest = line[vp_pos + vid_pid.len()..].trim();
        let (desc, state) = split_desc_and_state(rest);
        out.push(UsbDevice {
            busid: busid.to_string(),
            vid_pid: vid_pid.to_ascii_lowercase(),
            description: desc,
            state,
        });
    }
    out
}

fn split_desc_and_state(rest: &str) -> (String, String) {
    for known in ["Not shared", "Shared (forced)", "Shared", "Attached"] {
        if let Some(prefix) = rest.strip_suffix(known) {
            return (prefix.trim().to_string(), known.to_string());
        }
    }
    if let Some((d, s)) = rest.rsplit_once("  ") {
        (d.trim().to_string(), s.trim().to_string())
    } else {
        (rest.to_string(), "Unknown".to_string())
    }
}

/// Tracks attached USB devices by VID/PID family so that when an iPhone/iPad re-enumerates across
/// pairing/unlock/DFU transitions (changing BUSID or PID), it is automatically re-attached to WSL2.
#[derive(Default, Debug)]
pub struct ReenumTracker {
    /// Watched exact `vid:pid` strings (lowercase).
    pub watched_vid_pids: BTreeSet<String>,
    /// When true, any Apple mobile device (`05ac:*` iPhone/iPad/Recovery/DFU) is re-attached automatically.
    pub track_apple_mobile: bool,
}

impl ReenumTracker {
    pub fn watch_device(&mut self, dev: &UsbDevice) {
        self.watched_vid_pids.insert(dev.vid_pid.to_ascii_lowercase());
        if dev.is_apple_mobile() {
            self.track_apple_mobile = true;
        }
    }

    /// Return BUSIDs of currently connected, non-attached devices that match watched VID/PIDs or Apple mobile rules.
    pub fn pending_reattach(&self, current: &[UsbDevice]) -> Vec<UsbDevice> {
        current
            .iter()
            .filter(|d| !d.is_attached())
            .filter(|d| {
                self.watched_vid_pids.contains(&d.vid_pid.to_ascii_lowercase())
                    || (self.track_apple_mobile && d.is_apple_mobile())
            })
            .cloned()
            .collect()
    }
}

/// Build the `usbipd` command arguments to bind (if needed) and attach a device to a WSL distribution.
pub fn attach_args(busid: &str, distro: Option<&str>, auto_attach: bool) -> Vec<String> {
    let mut args = vec!["attach".into(), "--wsl".into()];
    if let Some(d) = distro.filter(|s| !s.is_empty()) {
        args.push(d.into());
    }
    if auto_attach {
        args.push("--auto-attach".into());
    }
    args.push("--busid".into());
    args.push(busid.into());
    args
}

/// Query `usbipd.exe list` on the host.
pub fn list_devices() -> Result<Vec<UsbDevice>, String> {
    let out = Command::new("usbipd.exe")
        .arg("list")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("usbipd.exe not found (install usbipd-win via `winget install usbipd`): {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "usbipd list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(parse_usbipd_list(&String::from_utf8_lossy(&out.stdout)))
}

/// Resolve a user selector (BUSID like `1-4` or VID:PID like `05ac:12a8` or `"iphone"`) to a [`UsbDevice`].
pub fn resolve_selector<'a>(devices: &'a [UsbDevice], selector: &str) -> Option<&'a UsbDevice> {
    let sel = selector.trim().to_ascii_lowercase();
    devices.iter().find(|d| {
        d.busid.eq_ignore_ascii_case(&sel)
            || d.vid_pid.eq_ignore_ascii_case(&sel)
            || (sel == "iphone" && d.is_apple_mobile())
            || (sel == "ipad" && d.is_apple_mobile())
    })
}

/// Bind (if not shared) and attach a USB device to WSL2 via `usbipd.exe`.
pub fn attach_device(selector: &str, distro: Option<&str>, auto_attach: bool) -> Result<UsbDevice, String> {
    let devices = list_devices()?;
    let dev = resolve_selector(&devices, selector)
        .cloned()
        .ok_or_else(|| format!("USB device {selector:?} not found in `usbipd list`"))?;
    if !dev.is_shared() {
        let bind = Command::new("usbipd.exe")
            .args(["bind", "--busid", &dev.busid])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("usbipd bind: {e}"))?;
        if !bind.status.success() {
            return Err(format!(
                "usbipd bind --busid {} failed (run once in an Administrator terminal): {}",
                dev.busid,
                String::from_utf8_lossy(&bind.stderr).trim()
            ));
        }
    }
    let args = attach_args(&dev.busid, distro, auto_attach);
    let st = Command::new("usbipd.exe")
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("usbipd attach: {e}"))?;
    if !st.status.success() {
        return Err(format!(
            "usbipd attach failed: {}",
            String::from_utf8_lossy(&st.stderr).trim()
        ));
    }
    Ok(dev)
}

/// Detach a USB device from WSL2 via `usbipd.exe detach --busid <BUSID>`.
pub fn detach_device(busid: &str) -> Result<(), String> {
    let st = Command::new("usbipd.exe")
        .args(["detach", "--busid", busid])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("usbipd detach: {e}"))?;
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

    const SAMPLE_LIST: &str = "\
Connected:
BUSID  VID:PID    DEVICE                                                        STATE
1-4    05ac:12a8  Apple Mobile Device USB Driver, Apple iPhone                  Not shared
2-1    046d:c52b  USB Input Device                                              Shared
3-2    05ac:1281  Apple Recovery (iBoot) USB Composite Device                   Shared

Persisted:
GUID                                  DEVICE
11111111-2222-3333-4444-555555555555  Old Device
";

    #[test]
    fn parses_usbipd_list_and_detects_apple_mobile_devices() {
        let devs = parse_usbipd_list(SAMPLE_LIST);
        assert_eq!(devs.len(), 3);
        assert_eq!(devs[0].busid, "1-4");
        assert_eq!(devs[0].vid_pid, "05ac:12a8");
        assert_eq!(devs[0].state, "Not shared");
        assert!(devs[0].is_apple_mobile());
        assert!(!devs[1].is_apple());
        assert!(devs[2].is_apple_mobile());
        assert_eq!(resolve_selector(&devs, "iphone").unwrap().busid, "1-4");
    }

    #[test]
    fn reenum_tracker_follows_iphone_across_pid_and_busid_changes() {
        let initial = parse_usbipd_list(SAMPLE_LIST);
        let mut tracker = ReenumTracker::default();
        tracker.watch_device(&initial[0]); // watched Normal mode iPhone 05ac:12a8 on 1-4

        // iPhone re-enumerates into Recovery mode 05ac:1281 on new busid 1-9
        let after_reenum = vec![
            UsbDevice {
                busid: "1-9".into(),
                vid_pid: "05ac:1281".into(),
                description: "Apple Recovery (iBoot) USB Composite Device".into(),
                state: "Shared".into(),
            },
            UsbDevice {
                busid: "2-1".into(),
                vid_pid: "046d:c52b".into(),
                description: "USB Input Device".into(),
                state: "Shared".into(),
            },
        ];
        let pending = tracker.pending_reattach(&after_reenum);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].busid, "1-9");
        assert_eq!(
            attach_args("1-9", Some("Beringia"), true),
            ["attach", "--wsl", "Beringia", "--auto-attach", "--busid", "1-9"]
        );
    }
}
