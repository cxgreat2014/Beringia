// SPDX-License-Identifier: GPL-2.0-only
//! Multi-GPU enumeration (`beringia gpus`), host IANA timezone detection (`guest.sync_timezone`), and one-click
//! redacted diagnostic bundle export (`beringia diagnostics export [OUTPUT.zip]`, v0.4.0).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct GpuAdapter {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub driver: String,
}

/// Parse `vulkaninfo --summary` text into structured Vulkan GPU adapters (excluding pure CPU/llvmpipe devices).
pub fn parse_vulkaninfo_summary(text: &str) -> Vec<GpuAdapter> {
    let mut out = Vec::new();
    let mut vendor = String::new();
    let mut device = String::new();
    let mut name = String::new();
    let mut kind = String::new();
    let mut driver = String::new();

    let flush = |out: &mut Vec<GpuAdapter>,
                 vendor: &mut String,
                 device: &mut String,
                 name: &mut String,
                 kind: &mut String,
                 driver: &mut String| {
        if !name.is_empty() && !vendor.is_empty() && !device.is_empty() {
            let v = vendor
                .trim_start_matches("0x")
                .trim_start_matches("0X")
                .to_ascii_lowercase();
            let d = device
                .trim_start_matches("0x")
                .trim_start_matches("0X")
                .to_ascii_lowercase();
            let id = format!("{v}:{d}");
            if !out.iter().any(|g| g.id == id && g.name == *name) {
                out.push(GpuAdapter {
                    id,
                    name: name.clone(),
                    kind: if kind.is_empty() { "other".into() } else { kind.clone() },
                    driver: driver.clone(),
                });
            }
        }
        vendor.clear();
        device.clear();
        name.clear();
        kind.clear();
        driver.clear();
    };

    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with("GPU") && line.ends_with(':') {
            flush(&mut out, &mut vendor, &mut device, &mut name, &mut kind, &mut driver);
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let k = k.trim();
        let v = v.trim();
        match k {
            "vendorID" => vendor = v.to_string(),
            "deviceID" => device = v.to_string(),
            "deviceName" => name = v.to_string(),
            "driverName" => driver = v.to_string(),
            "deviceType" => {
                kind = if v.contains("DISCRETE") {
                    "discrete".into()
                } else if v.contains("INTEGRATED") {
                    "integrated".into()
                } else if v.contains("VIRTUAL") {
                    "virtual".into()
                } else if v.contains("CPU") {
                    "cpu".into()
                } else {
                    "other".into()
                };
            }
            _ => {}
        }
    }
    flush(&mut out, &mut vendor, &mut device, &mut name, &mut kind, &mut driver);
    out
}

/// Enumerate available Vulkan adapters on the WSL2 host (using `vulkaninfo --summary` with the dzn ICD when present).
pub fn list_gpus(dzn_icd: Option<&Path>) -> Vec<GpuAdapter> {
    let mut cmd = Command::new("vulkaninfo");
    cmd.arg("--summary").stdin(Stdio::null()).stderr(Stdio::null());
    if let Some(icd) = dzn_icd.filter(|p| p.is_file()) {
        cmd.env("VK_ICD_FILENAMES", icd);
        cmd.env("VK_DRIVER_FILES", icd);
    }
    if let Ok(o) = cmd.output() {
        if o.status.success() {
            let parsed = parse_vulkaninfo_summary(&String::from_utf8_lossy(&o.stdout));
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }
    // Fallback: report /dev/dxg availability when vulkaninfo is not installed.
    if Path::new("/dev/dxg").exists() {
        vec![GpuAdapter {
            id: "auto".into(),
            name: "WSL2 D3D12 GPU (/dev/dxg)".into(),
            kind: "virtual".into(),
            driver: "dzn".into(),
        }]
    } else {
        vec![]
    }
}

/// Detect the host's IANA timezone name inside WSL (e.g. `Asia/Shanghai`, `America/New_York`).
pub fn detect_host_timezone() -> Option<String> {
    if let Ok(link) = fs::read_link("/etc/localtime") {
        let s = link.to_string_lossy();
        if let Some((_, tz)) = s.split_once("zoneinfo/") {
            let tz = tz.trim();
            if !tz.is_empty() && !tz.contains("..") {
                return Some(tz.to_string());
            }
        }
    }
    if let Ok(text) = fs::read_to_string("/etc/timezone") {
        let tz = text.trim();
        if !tz.is_empty() && !tz.contains("..") && !tz.starts_with('/') {
            return Some(tz.to_string());
        }
    }
    None
}

/// Redact sensitive paths or tokens in configuration text before placing it inside a shareable diagnostic archive.
pub fn redact_config_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.lines() {
        if line.trim_start().starts_with("osk_file") {
            out.push_str("osk_file = \"<redacted>\"\n");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Read at most the last `max_bytes` of a text log file cleanly on UTF-8 boundaries.
fn tail_file(path: &Path, max_bytes: usize) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let slice = if bytes.len() > max_bytes {
        &bytes[bytes.len() - max_bytes..]
    } else {
        &bytes[..]
    };
    Some(String::from_utf8_lossy(slice).into_owned())
}

/// Export a self-contained, redacted diagnostic `.zip` bundle for issue triage (v0.4.0).
pub fn export_bundle(work: &Path, config_path: &Path, output: Option<&Path>) -> Result<PathBuf, String> {
    let stamp = Command::new("date")
        .arg("+%Y%m%d-%H%M%S")
        .output()
        .ok()
        .and_then(|o| {
            o.status
                .success()
                .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "now".into());
    let dest = output
        .map(PathBuf::from)
        .unwrap_or_else(|| work.join(format!("beringia-diag-{stamp}.zip")));
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }

    let file = fs::File::create(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let mut add = |name: &str, body: &str| -> Result<(), String> {
        zip.start_file(name, opts).map_err(|e| format!("zip {name}: {e}"))?;
        zip.write_all(body.as_bytes()).map_err(|e| format!("zip {name}: {e}"))
    };

    // 1. System & GPU summary
    let kernel = fs::read_to_string("/proc/version").unwrap_or_default();
    let dzn_icd = work.join("gpu/dzn/dzn_icd.json");
    let gpus = list_gpus(dzn_icd.is_file().then_some(dzn_icd.as_path()));
    let tz = detect_host_timezone().unwrap_or_else(|| "unknown".into());
    let summary = format!(
        "version: {}\nkernel: {}timezone: {}\ndxg_present: {}\ngpus: {}\n",
        env!("CARGO_PKG_VERSION"),
        kernel,
        tz,
        Path::new("/dev/dxg").exists(),
        serde_json::to_string_pretty(&gpus).unwrap_or_default()
    );
    add("summary.txt", &summary)?;

    // 2. Redacted user config
    if let Ok(cfg) = fs::read_to_string(config_path) {
        add("config.toml", &redact_config_text(&cfg))?;
    }

    // 3. Latest desktop & run logs (capped at 256 KiB per file)
    for sub in ["desktop", "runs"] {
        let dir = work.join(sub);
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        if let Some(latest) = dirs.last() {
            if let Ok(files) = fs::read_dir(latest) {
                for f in files.flatten() {
                    let p = f.path();
                    let name = f.file_name().to_string_lossy().to_string();
                    if p.is_file() && (name.ends_with(".log") || name.ends_with(".txt") || name.ends_with(".json")) {
                        if let Some(body) = tail_file(&p, 256 * 1024) {
                            let _ = add(&format!("{sub}/{name}"), &body);
                        }
                    }
                }
            }
        }
    }

    zip.finish().map_err(|e| format!("zip finish: {e}"))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vulkaninfo_summary_multi_gpu() {
        let sample = r#"
Devices:
========
GPU0:
	apiVersion         = 1.3.280
	vendorID           = 0x10de
	deviceID           = 0x28a0
	deviceType         = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU
	deviceName         = NVIDIA GeForce RTX 4060 Laptop GPU
	driverName         = dzn
GPU1:
	apiVersion         = 1.3.280
	vendorID           = 0x1002
	deviceID           = 0x15bf
	deviceType         = PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU
	deviceName         = AMD Radeon 780M
	driverName         = dzn
"#;
        let gpus = parse_vulkaninfo_summary(sample);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].id, "10de:28a0");
        assert_eq!(gpus[0].kind, "discrete");
        assert_eq!(gpus[1].id, "1002:15bf");
        assert_eq!(gpus[1].kind, "integrated");
    }

    #[test]
    fn redacts_osk_file_and_exports_valid_zip() {
        let dir = std::env::temp_dir().join(format!("beringia-diag-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("desktop/20261223-120000")).unwrap();
        fs::write(dir.join("desktop/20261223-120000/windows-desktop.log"), "hello log\n").unwrap();
        let cfg = dir.join("config.toml");
        fs::write(&cfg, "cpus = 8\nosk_file = \"/secret/dsmos-osk.txt\"\n").unwrap();

        let out = dir.join("out.zip");
        let made = export_bundle(&dir, &cfg, Some(&out)).unwrap();
        assert_eq!(made, out);
        let zf = fs::File::open(&out).unwrap();
        let mut arc = zip::ZipArchive::new(zf).unwrap();
        let mut names: Vec<String> = (0..arc.len())
            .map(|i| arc.by_index(i).unwrap().name().to_string())
            .collect();
        names.sort();
        assert!(names.contains(&"summary.txt".to_string()));
        assert!(names.contains(&"config.toml".to_string()));
        assert!(names.contains(&"desktop/windows-desktop.log".to_string()));

        let mut cfg_entry = arc.by_name("config.toml").unwrap();
        let mut cfg_txt = String::new();
        std::io::Read::read_to_string(&mut cfg_entry, &mut cfg_txt).unwrap();
        assert!(cfg_txt.contains("<redacted>"));
        assert!(!cfg_txt.contains("dsmos-osk.txt"));

        let _ = fs::remove_dir_all(&dir);
    }
}
