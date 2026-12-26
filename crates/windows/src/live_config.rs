// SPDX-License-Identifier: GPL-2.0-only
//! Live configuration hot-reload channel between the Control Panel (`beringia-ui.exe`) and a running desktop window
//! (`beringia-ui.exe --window` / `beringia-windows.exe`).
//!
//! Settings that live on the Windows presentation, input, clipboard, and WASAPI audio layers are pushed over
//! `WM_COPYDATA` (`LIVE_CONFIG_MAGIC`) as UTF-8 `key=value` payloads so changes take effect immediately without
//! restarting macOS or reopening the desktop window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// `COPYDATASTRUCT.dwData` tag identifying a Beringia live-config payload (`"BRGC"`).
pub const LIVE_CONFIG_MAGIC: usize = 0x4252_4743;

/// Maximum encoded payload size accepted over `WM_COPYDATA`.
pub const MAX_PAYLOAD_BYTES: usize = 4096;

/// Configuration keys that can be pushed live to a running desktop window.
pub const LIVE_KEYS: &[&str] = &[
    "display.mode",
    "display.redock",
    "display.menubar",
    "display.refresh",
    "input.win_as_cmd",
    "input.natural_scroll",
    "input.scroll_speed",
    "input.ime_mode",
    "input.ime_passthrough",
    "share.clipboard",
    "share.clipboard_files",
    "sound.output",
    "sound.input",
    "sound.mic_on_demand",
];

/// Returns `true` if `key` is hot-reloadable by a running desktop window.
pub fn is_live_key(key: &str) -> bool {
    LIVE_KEYS.contains(&key)
}

/// Encode a `(key, value)` pair into a UTF-8 `key=value` payload.
pub fn encode(key: &str, value: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(key.len() + 1 + value.len());
    out.extend_from_slice(key.as_bytes());
    out.push(b'=');
    out.extend_from_slice(value.as_bytes());
    out
}

/// Decode a UTF-8 `key=value` payload. Rejects empty keys or oversized payloads.
pub fn decode(bytes: &[u8]) -> Option<(String, String)> {
    if bytes.is_empty() || bytes.len() > MAX_PAYLOAD_BYTES {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let (k, v) = text.split_once('=')?;
    if k.is_empty() {
        return None;
    }
    Some((k.to_string(), v.to_string()))
}

/// Shared hot-swappable WASAPI device selection with monotonic generation counter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveDevice {
    pub name: Option<String>,
    pub generation: u64,
}

/// Thread-safe handle shared between the desktop window main loop and the WASAPI output / mic threads.
#[derive(Clone, Debug)]
pub struct AudioControl {
    output: Arc<Mutex<LiveDevice>>,
    input: Arc<Mutex<LiveDevice>>,
    mic_on_demand: Arc<AtomicBool>,
    mic_generation: Arc<Mutex<u64>>,
}

impl AudioControl {
    pub fn new(output: Option<String>, input: Option<String>, mic_on_demand: bool) -> Self {
        Self {
            output: Arc::new(Mutex::new(LiveDevice {
                name: output.filter(|s| !s.is_empty()),
                generation: 0,
            })),
            input: Arc::new(Mutex::new(LiveDevice {
                name: input.filter(|s| !s.is_empty()),
                generation: 0,
            })),
            mic_on_demand: Arc::new(AtomicBool::new(mic_on_demand)),
            mic_generation: Arc::new(Mutex::new(0)),
        }
    }

    pub fn set_output(&self, name: &str) {
        let next = (!name.is_empty()).then(|| name.to_string());
        if let Ok(mut g) = self.output.lock() {
            if g.name != next {
                g.name = next;
                g.generation = g.generation.wrapping_add(1);
            }
        }
    }

    pub fn set_input(&self, name: &str) {
        let next = (!name.is_empty()).then(|| name.to_string());
        if let Ok(mut g) = self.input.lock() {
            if g.name != next {
                g.name = next;
                g.generation = g.generation.wrapping_add(1);
            }
        }
    }

    pub fn set_mic_on_demand(&self, on: bool) {
        let prev = self.mic_on_demand.swap(on, Ordering::SeqCst);
        if prev != on {
            if let Ok(mut g) = self.mic_generation.lock() {
                *g = g.wrapping_add(1);
            }
        }
    }

    pub fn output_snapshot(&self) -> (Option<String>, u64) {
        self.output
            .lock()
            .map(|g| (g.name.clone(), g.generation))
            .unwrap_or((None, 0))
    }

    pub fn output_generation(&self) -> u64 {
        self.output.lock().map(|g| g.generation).unwrap_or(0)
    }

    pub fn input_snapshot(&self) -> (Option<String>, u64) {
        self.input
            .lock()
            .map(|g| (g.name.clone(), g.generation))
            .unwrap_or((None, 0))
    }

    pub fn input_generation(&self) -> u64 {
        self.input.lock().map(|g| g.generation).unwrap_or(0)
    }

    pub fn mic_on_demand(&self) -> bool {
        self.mic_on_demand.load(Ordering::SeqCst)
    }

    pub fn mic_policy_generation(&self) -> u64 {
        self.mic_generation.lock().map(|g| *g).unwrap_or(0)
    }
}

/// Push a live `(key, value)` setting update to the running `BeringiaDesktop` window of `instance` via `WM_COPYDATA`.
/// Returns `true` if at least one matching window accepted the message.
#[cfg(windows)]
pub fn send(instance: u32, key: &str, value: &str) -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetPropW, SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_COPYDATA,
    };
    let payload = encode(key, value);
    if payload.len() > MAX_PAYLOAD_BYTES {
        return false;
    }
    let cds = COPYDATASTRUCT {
        dwData: LIVE_CONFIG_MAGIC,
        cbData: payload.len() as u32,
        lpData: payload.as_ptr() as *mut _,
    };
    let mut delivered = false;
    // SAFETY: enumerate top-level BeringiaDesktop windows and send bounded-timeout WM_COPYDATA
    unsafe {
        let mut prev = None;
        while let Ok(h) = FindWindowExW(None, prev, w!("BeringiaDesktop"), None) {
            if h.0.is_null() {
                break;
            }
            let prop = GetPropW(h, w!("BeringiaInstance")).0 as usize;
            if prop == instance as usize + 1 {
                let mut result = 0usize;
                let ok = SendMessageTimeoutW(
                    h,
                    WM_COPYDATA,
                    WPARAM(0),
                    LPARAM(&cds as *const COPYDATASTRUCT as isize),
                    SMTO_ABORTIFHUNG,
                    500,
                    Some(&mut result),
                );
                if ok.0 != 0 && result != 0 {
                    delivered = true;
                }
            }
            prev = Some(h);
        }
    }
    delivered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_decode_round_trips_utf8_device_names_and_empty_values() {
        let p = encode("sound.output", "扬声器 (Realtek(R) Audio)");
        assert_eq!(
            decode(&p),
            Some(("sound.output".into(), "扬声器 (Realtek(R) Audio)".into()))
        );
        let empty_val = encode("sound.output", "");
        assert_eq!(decode(&empty_val), Some(("sound.output".into(), String::new())));
        let with_eq = encode("sound.input", "Mic=USB=1");
        assert_eq!(decode(&with_eq), Some(("sound.input".into(), "Mic=USB=1".into())));
        assert_eq!(decode(b"=no-key"), None);
        assert_eq!(decode(b"no-equals"), None);
        assert_eq!(decode(b""), None);
    }

    #[test]
    fn live_keys_cover_all_window_layer_settings() {
        for k in [
            "display.mode",
            "display.redock",
            "display.menubar",
            "display.refresh",
            "input.win_as_cmd",
            "input.natural_scroll",
            "input.scroll_speed",
            "input.ime_mode",
            "input.ime_passthrough",
            "share.clipboard",
            "share.clipboard_files",
            "sound.output",
            "sound.input",
            "sound.mic_on_demand",
        ] {
            assert!(is_live_key(k), "{k} should be live-reloadable");
        }
        assert!(!is_live_key("cpus"));
        assert!(!is_live_key("memory.high_gib"));
    }

    #[test]
    fn audio_control_tracks_device_and_policy_generations() {
        let ctrl = AudioControl::new(Some("Speakers".into()), None, true);
        assert_eq!(ctrl.output_snapshot(), (Some("Speakers".into()), 0));
        assert_eq!(ctrl.input_snapshot(), (None, 0));
        assert!(ctrl.mic_on_demand());

        // No-op update keeps generation steady
        ctrl.set_output("Speakers");
        assert_eq!(ctrl.output_generation(), 0);

        // Switching to a new output bumps generation
        ctrl.set_output("Headphones");
        assert_eq!(ctrl.output_snapshot(), (Some("Headphones".into()), 1));

        // Resetting to default (empty string) clears to None and bumps generation
        ctrl.set_output("");
        assert_eq!(ctrl.output_snapshot(), (None, 2));

        // Input device & mic_on_demand toggling
        ctrl.set_input("USB Mic");
        assert_eq!(ctrl.input_snapshot(), (Some("USB Mic".into()), 1));
        assert_eq!(ctrl.mic_policy_generation(), 0);
        ctrl.set_mic_on_demand(false);
        assert!(!ctrl.mic_on_demand());
        assert_eq!(ctrl.mic_policy_generation(), 1);
    }
}
