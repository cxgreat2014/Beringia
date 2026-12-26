// SPDX-License-Identifier: GPL-2.0-only
//! The machine's configuration (`beringia config show --json`) and what this PC has to give.
use serde::Deserialize;

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Config {
    pub cpus: u32,
    pub host_cpus: u32,
    pub memory_gb: u32,
    pub host_memory_gb: u32,
    #[serde(default)]
    pub cpu_model: Option<String>,
    pub width: u32,
    pub height: u32,
    /// "default", "larger" or "space"
    pub scale: String,
    pub refresh: u32,
    #[serde(default)]
    pub refresh_options: Vec<u32>,
    /// display.mode: "desktop" (macOS's desktop in its window), "borderless" (and display 2's windows as Windows
    /// windows of their own) or "windows" (no desktop window: every macOS window a Windows window)
    #[serde(default = "desktop_mode")]
    pub mode: String,
    /// display.redock: "full" (default: whole detached window inside desktop) or "explicit" (Alt + drop)
    #[serde(default = "redock_full")]
    pub redock: String,
    /// display.gpu: "auto", "software", or "vendor:device" hex pair (v0.4.0)
    #[serde(default = "gpu_auto")]
    pub gpu: String,
    #[serde(default)]
    pub audio_out: Option<String>,
    #[serde(default)]
    pub audio_in: Option<String>,
    pub mic_on_demand: bool,
    pub win_as_cmd: bool,
    pub natural_scroll: bool,
    /// the wheel in the desktop window: "slow", "medium" or "fast" (×0.5, ×1, ×2; questions.md Q-G4a)
    pub scroll_speed: String,
    /// Single-owner mutually exclusive IME mode (`input.ime_mode`, v1.2.0): `"macos"` (default) or `"windows"`.
    #[serde(default = "ime_macos")]
    pub ime_mode: String,
    pub autostart: bool,
    /// closing the desktop window puts macOS to sleep (else it keeps running)
    pub on_close_sleep: bool,
    /// idle auto-suspend timeout in minutes (`startup.idle_suspend_mins`, 0 = disabled, v0.6.0)
    #[serde(default)]
    pub idle_suspend_mins: u32,
    /// Native BeringiaFS all-drives mount (`share.drives`; /Volumes/C, /Volumes/D... per ADR 0010 & 0020)
    #[serde(default = "default_true")]
    pub share_drives: bool,
    /// Bidirectional Windows and macOS clipboard sync (`share.clipboard`, v0.4.0)
    #[serde(default = "default_true")]
    pub clipboard: bool,
    /// Zero-copy BeringiaFS clipboard file sync (`share.clipboard_files`, v0.4.0)
    #[serde(default = "default_true")]
    pub clipboard_files: bool,
    /// Forward Windows host DNS into macOS (`network.host_dns`, v0.4.0)
    #[serde(default = "default_true")]
    pub host_dns: bool,
    /// Versioned idempotent background service trimming (`guest.trim`, v0.4.0)
    #[serde(default = "default_true")]
    pub guest_trim: bool,
    /// Sync Windows host IANA timezone to macOS (`guest.sync_timezone`, v0.4.0)
    #[serde(default = "default_true")]
    pub sync_timezone: bool,
    /// changes that take effect at the next start (a demo script's; the model counts its own, Model::pending_restart)
    #[serde(default)]
    pub pending_restart: u32,
    /// the memory macOS can have without a change to .wslconfig (`beringia config limits`); 0: not known
    #[serde(default)]
    pub carve_gb: u32,
}

fn desktop_mode() -> String {
    "desktop".into()
}

fn redock_full() -> String {
    "full".into()
}

fn gpu_auto() -> String {
    "auto".into()
}

fn ime_macos() -> String {
    "macos".into()
}

/// The low carve below 4 GiB that memory.low_gib takes first (docs/config.md: 1–3, default 3).
const LOW_GIB: u32 = 3;

impl Config {
    /// The configuration from `beringia config show --json` and `beringia config limits`, with the host's memory
    /// (Windows' total, beringia-ui.exe reads it) — None when the text is not the configuration.
    pub fn from_cli(show: &str, limits: Option<&str>, host_memory_gb: u32) -> Option<Config> {
        let v: serde_json::Value = serde_json::from_str(show.trim()).ok()?;
        let l: Option<serde_json::Value> = limits.and_then(|l| serde_json::from_str(l.trim()).ok());
        let n = |v: &serde_json::Value| v.as_u64().map(|x| x as u32);
        let b = |v: &serde_json::Value, d: bool| v.as_bool().unwrap_or(d);
        let st = |v: &serde_json::Value, d: &str| v.as_str().unwrap_or(d).to_string();
        let opt = |v: &serde_json::Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
        // macOS's memory is what WSL reserves now: a run takes all of the carve (scripts/lib/env.sh), and no boot
        // reads memory.low_gib/high_gib; they are the configuration's record of it, used only where the reservation
        // is unknown
        let carve = l.as_ref().and_then(|l| n(&l["carve_gib"])).unwrap_or(0);
        let mem = match carve {
            0 => n(&v["memory"]["low_gib"])? + n(&v["memory"]["high_gib"])?,
            c => c,
        };
        Some(Config {
            cpus: n(&v["cpus"])?,
            host_cpus: l.as_ref().and_then(|l| n(&l["linux_cpus"])).unwrap_or(0),
            memory_gb: mem,
            host_memory_gb,
            cpu_model: None,
            width: n(&v["display"]["width"])?,
            height: n(&v["display"]["height"])?,
            scale: st(&v["display"]["scale"], "default"),
            refresh: n(&v["display"]["refresh"]).unwrap_or(60),
            refresh_options: vec![60, 120, 144],
            mode: st(&v["display"]["mode"], "desktop"),
            redock: st(&v["display"]["redock"], "full"),
            gpu: st(&v["display"]["gpu"], "auto"),
            audio_out: opt(&v["sound"]["output"]),
            audio_in: opt(&v["sound"]["input"]),
            mic_on_demand: b(&v["sound"]["mic_on_demand"], true),
            win_as_cmd: b(&v["input"]["win_as_cmd"], true),
            natural_scroll: b(&v["input"]["natural_scroll"], true),
            scroll_speed: st(&v["input"]["scroll_speed"], "medium"),
            ime_mode: match v["input"]["ime_mode"].as_str() {
                Some("windows") => "windows".into(),
                _ => "macos".into(),
            },
            autostart: b(&v["startup"]["autostart"], false),
            on_close_sleep: v["startup"]["on_close"].as_str() == Some("sleep"),
            idle_suspend_mins: n(&v["startup"]["idle_suspend_mins"]).unwrap_or(0),
            share_drives: v["share"]["drives"].as_bool().unwrap_or(true),
            clipboard: b(&v["share"]["clipboard"], true),
            clipboard_files: b(&v["share"]["clipboard_files"], true),
            host_dns: b(&v["network"]["host_dns"], true),
            guest_trim: b(&v["guest"]["trim"], true),
            sync_timezone: b(&v["guest"]["sync_timezone"], true),
            pending_restart: 0,
            carve_gb: carve,
        })
    }

    /// The `beringia config set` pairs that turn `self` into `new` (docs/config.md's keys).
    pub fn changes(&self, new: &Config) -> Vec<(String, String)> {
        let mut out: Vec<(&str, String)> = Vec::new();
        let mut put = |changed: bool, key: &'static str, val: String| {
            if changed {
                out.push((key, val));
            }
        };
        put(self.cpus != new.cpus, "cpus", new.cpus.to_string());
        if self.memory_gb != new.memory_gb {
            let low = LOW_GIB.min(new.memory_gb);
            put(true, "memory.low_gib", low.to_string());
            put(true, "memory.high_gib", (new.memory_gb - low).to_string());
        }
        put(self.width != new.width, "display.width", new.width.to_string());
        put(self.height != new.height, "display.height", new.height.to_string());
        put(self.scale != new.scale, "display.scale", new.scale.clone());
        put(self.refresh != new.refresh, "display.refresh", new.refresh.to_string());
        put(self.mode != new.mode, "display.mode", new.mode.clone());
        put(self.redock != new.redock, "display.redock", new.redock.clone());
        put(self.gpu != new.gpu, "display.gpu", new.gpu.clone());
        put(
            self.audio_out != new.audio_out,
            "sound.output",
            new.audio_out.clone().unwrap_or_default(),
        );
        put(
            self.audio_in != new.audio_in,
            "sound.input",
            new.audio_in.clone().unwrap_or_default(),
        );
        put(
            self.mic_on_demand != new.mic_on_demand,
            "sound.mic_on_demand",
            new.mic_on_demand.to_string(),
        );
        put(
            self.win_as_cmd != new.win_as_cmd,
            "input.win_as_cmd",
            new.win_as_cmd.to_string(),
        );
        put(
            self.natural_scroll != new.natural_scroll,
            "input.natural_scroll",
            new.natural_scroll.to_string(),
        );
        put(
            self.scroll_speed != new.scroll_speed,
            "input.scroll_speed",
            new.scroll_speed.clone(),
        );
        put(self.ime_mode != new.ime_mode, "input.ime_mode", new.ime_mode.clone());
        put(
            self.autostart != new.autostart,
            "startup.autostart",
            new.autostart.to_string(),
        );
        put(
            self.on_close_sleep != new.on_close_sleep,
            "startup.on_close",
            if new.on_close_sleep { "sleep" } else { "keep" }.into(),
        );
        put(
            self.idle_suspend_mins != new.idle_suspend_mins,
            "startup.idle_suspend_mins",
            new.idle_suspend_mins.to_string(),
        );
        put(
            self.share_drives != new.share_drives,
            "share.drives",
            new.share_drives.to_string(),
        );
        put(
            self.clipboard != new.clipboard,
            "share.clipboard",
            new.clipboard.to_string(),
        );
        put(
            self.clipboard_files != new.clipboard_files,
            "share.clipboard_files",
            new.clipboard_files.to_string(),
        );
        put(
            self.host_dns != new.host_dns,
            "network.host_dns",
            new.host_dns.to_string(),
        );
        put(
            self.guest_trim != new.guest_trim,
            "guest.trim",
            new.guest_trim.to_string(),
        );
        put(
            self.sync_timezone != new.sync_timezone,
            "guest.sync_timezone",
            new.sync_timezone.to_string(),
        );
        out.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    /// The desktop window's flags for these settings (crates/windows/src/app.rs `options`).
    pub fn desktop_args(&self) -> Vec<String> {
        let mut out: Vec<String> = [
            "--win-key",
            if self.win_as_cmd { "command" } else { "windows" },
            "--scroll",
            if self.natural_scroll { "natural" } else { "reverse" },
            "--scroll-speed",
            match self.scroll_speed.as_str() {
                "slow" | "fast" => self.scroll_speed.as_str(),
                _ => "medium",
            },
            "--redock",
            if self.redock == "explicit" { "explicit" } else { "full" },
        ]
        .iter()
        .map(|s| s.to_string())
        .chain(
            self.audio_out
                .iter()
                .flat_map(|d| ["--sound-output".to_string(), d.clone()]),
        )
        .chain(
            self.audio_in
                .iter()
                .flat_map(|d| ["--sound-input".to_string(), d.clone()]),
        )
        .collect();
        if !self.mic_on_demand {
            out.push("--no-mic-on-demand".into());
        }
        if matches!(self.refresh, 120 | 144) {
            out.push("--refresh".into());
            out.push(self.refresh.to_string());
        }
        if !self.clipboard {
            out.push("--no-clipboard".into());
        }
        if !self.clipboard_files {
            out.push("--no-clipboard-files".into());
        }
        out.push("--ime-mode".into());
        out.push(if self.ime_mode == "windows" { "windows" } else { "macos" }.into());
        out
    }

    /// How many of the settings a running macOS booted with differ from these: they wait for the next start.
    /// (display.mode is live hot-switched without restarting macOS.)
    pub fn restart_changes(&self, booted: &Config) -> u32 {
        [
            self.cpus != booted.cpus,
            self.memory_gb != booted.memory_gb,
            (self.width, self.height) != (booted.width, booted.height),
            self.scale != booted.scale,
            self.refresh != booted.refresh,
            self.gpu != booted.gpu,
            self.share_drives != booted.share_drives,
            self.host_dns != booted.host_dns,
            self.guest_trim != booted.guest_trim,
            self.sync_timezone != booted.sync_timezone,
        ]
        .iter()
        .filter(|x| **x)
        .count() as u32
    }
}
