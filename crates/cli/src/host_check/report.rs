// SPDX-License-Identifier: GPL-2.0-only
//! `beringia report [--out PATH] [--json]`: a diagnostic archive (.tar.gz) to send with a problem: doctor.json (the
//! checks), config.json (the user's configuration), version.json (the kernel, this tree's commit, this program's
//! version, the time), and run/<id>/<name> (the allowlisted plain-text summaries of the newest run only, at most their
//! last 512 KiB). The DSMOS key's text is replaced wherever it appears; no Apple binary, disk image or other file of
//! the user's goes in.
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::doctor;

/// The plain-text files copied from the newest run's directory.
pub const ALLOWLIST: [&str; 6] = [
    "meta.txt",
    "summary.txt",
    "trace.txt",
    "gpud.log",
    "dmesg-stop.txt",
    "experiment.log",
];
pub const MAX_LOG_BYTES: usize = 512 * 1024;

/// The DSMOS key's text, to be redacted (none when it is not configured or under 16 characters).
fn secret(osk: &str) -> Option<String> {
    let raw = std::fs::read(osk).ok()?;
    let mut r = raw.as_slice();
    while let [rest @ .., b'\r' | b'\n'] = r {
        r = rest;
    }
    let s: String = r.iter().filter(|b| b.is_ascii()).map(|b| *b as char).collect();
    (s.len() >= 16).then_some(s)
}

fn redact(text: &str, secrets: &[String]) -> String {
    secrets
        .iter()
        .fold(text.to_string(), |t, s| t.replace(s.as_str(), "<REDACTED_OSK>"))
}

/// One ustar entry: the header, the bytes, padding to 512.
fn tar_entry(out: &mut Vec<u8>, name: &str, data: &[u8], mtime: u64) {
    let mut h = [0u8; 512];
    h[..name.len().min(100)].copy_from_slice(&name.as_bytes()[..name.len().min(100)]);
    let oct = |h: &mut [u8; 512], at: usize, width: usize, v: u64| {
        let s = format!("{v:0w$o}\0", w = width - 1);
        h[at..at + width].copy_from_slice(s.as_bytes());
    };
    oct(&mut h, 100, 8, 0o644);
    oct(&mut h, 108, 8, 0);
    oct(&mut h, 116, 8, 0);
    oct(&mut h, 124, 12, data.len() as u64);
    oct(&mut h, 136, 12, mtime);
    h[148..156].copy_from_slice(b"        ");
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let sum: u32 = h.iter().map(|b| *b as u32).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    out.extend_from_slice(&h);
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(512) * 512, 0);
}

fn now() -> (u64, String) {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    // SAFETY: gmtime_r and strftime into buffers of their own
    let stamp = unsafe {
        let t = d.as_secs() as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::gmtime_r(&t, &mut tm);
        let mut buf = [0u8; 32];
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), c"%Y-%m-%dT%H:%M:%S".as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    };
    (d.as_secs(), format!("{stamp}.{:06}+00:00", d.subsec_micros()))
}

fn newest_run(runs: &Path) -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = std::fs::read_dir(runs)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir() && e.file_name().to_string_lossy().starts_with('2'))
        .map(|e| e.path())
        .collect();
    c.sort();
    c.pop()
}

/// The archive at out; (the newest run's id, the files in it).
pub fn build(out: &Path, config: Option<&Path>, runs: Option<&Path>) -> Result<(String, Vec<String>), String> {
    let s = doctor::settings(config);
    let cfg_path = config.map_or_else(beringia_core::env::config_path, Path::to_path_buf);
    let loaded = beringia_core::config::load(&cfg_path, beringia_core::env::linux_cpus());
    // the key the configuration file names and the one a run reads (local.env may name another): both redacted
    let mut keys: Vec<String> = Vec::new();
    let named = loaded
        .as_ref()
        .ok()
        .and_then(|c| c.get("paths.osk_file").ok().map(|v| v.to_string()))
        .unwrap_or_default();
    for f in [
        named.as_str(),
        s.vars.get("BERINGIA_OSK_FILE").map_or("", String::as_str),
    ] {
        if let Some(k) = secret(f).filter(|k| !keys.contains(k)) {
            keys.push(k);
        }
    }
    let key = keys.as_slice();
    let items = doctor::run_doctor(&s, &doctor::Probes::default());
    let cfg = loaded
        .map(|c| c.to_json())
        .unwrap_or_else(|e| json!({ "error": e.to_string() }).to_string());
    let rev = std::process::Command::new("git")
        .args(["-C"])
        .arg(&s.repo)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map_or("unknown".to_string(), |o| {
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        });
    let (mtime, stamp) = now();
    let release = {
        // SAFETY: uname into a struct of its own
        unsafe {
            let mut u: libc::utsname = std::mem::zeroed();
            libc::uname(&mut u);
            std::ffi::CStr::from_ptr(u.release.as_ptr())
                .to_string_lossy()
                .into_owned()
        }
    };
    let version = format!(
        "{{\n  \"timestamp_utc\": {},\n  \"git_rev\": {},\n  \"kernel_release\": {},\n  \"beringia_version\": {}\n}}",
        json!(stamp),
        json!(rev),
        json!(release),
        json!(env!("CARGO_PKG_VERSION"))
    );
    let runs = match runs {
        Some(r) => Some(r.to_path_buf()),
        None => beringia_core::Env::load(&s.repo)
            .ok()
            .and_then(|e| e.get("BERINGIA_RUNS_DIR").map(PathBuf::from)),
    };
    let latest = runs.as_deref().and_then(newest_run);
    let mut tar = Vec::new();
    let mut files = Vec::new();
    for (name, text) in [
        ("doctor.json", redact(&doctor::to_json(&items), key)),
        ("config.json", redact(&cfg, key)),
        ("version.json", version),
    ] {
        tar_entry(&mut tar, name, text.as_bytes(), mtime);
        files.push(name.to_string());
    }
    if let Some(run) = &latest {
        let id = run
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for f in ALLOWLIST {
            let p = run.join(f);
            if !std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let Ok(raw) = std::fs::read(&p) else { continue };
            let raw = &raw[raw.len().saturating_sub(MAX_LOG_BYTES)..];
            let text = redact(&String::from_utf8_lossy(raw), key);
            let arc = format!("run/{id}/{f}");
            tar_entry(&mut tar, &arc, text.as_bytes(), mtime);
            files.push(arc);
        }
    }
    tar.extend_from_slice(&[0u8; 1024]);
    if let Some(d) = out.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let f = std::fs::File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut gz = flate2::write::GzEncoder::new(f, flate2::Compression::default());
    gz.write_all(&tar)
        .and_then(|()| gz.finish().map(|_| ()))
        .map_err(|e| format!("{}: {e}", out.display()))?;
    let id = latest
        .and_then(|r| r.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    Ok((id, files))
}

pub fn cmd_report(out: Option<&Path>, config: Option<&Path>, as_json: bool) -> Result<i32, String> {
    let out = match out {
        Some(o) => o.to_path_buf(),
        None => {
            let (_, stamp) = now();
            let s: String = stamp[..19]
                .chars()
                .filter(|c| c.is_ascii_digit() || *c == 'T')
                .collect::<String>()
                .replace('T', "-");
            std::env::current_dir()
                .unwrap_or_default()
                .join(format!("beringia-report-{s}.tar.gz"))
        }
    };
    let (latest, files) = build(&out, config, None)?;
    if as_json {
        let list: Vec<String> = files.iter().map(|f| format!("    {}", json!(f))).collect();
        println!(
            "{{\n  \"archive\": {},\n  \"latest_run\": {},\n  \"files\": [\n{}\n  ]\n}}",
            json!(out.display().to_string()),
            json!(latest),
            list.join(",\n")
        );
    } else {
        println!("diagnostic bundle written: {} ({} files)", out.display(), files.len());
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn the_archive_holds_the_diagnostics_and_never_the_key_or_other_files() {
        let d = std::env::temp_dir().join(format!("beringia-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let run = d.join("runs/20261211-120000");
        std::fs::create_dir_all(&run).unwrap();
        let key = "S3CR3T-KEY-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRS";
        std::fs::write(d.join("key"), format!("{key}\n")).unwrap();
        std::fs::write(run.join("meta.txt"), format!("run_id=20261211-120000\nkey={key}\n")).unwrap();
        std::fs::write(run.join("summary.txt"), "ok\n").unwrap();
        std::fs::write(run.join("system.img"), "APPLE BINARY").unwrap();
        std::fs::write(run.join("private.txt"), "PRIVATE_USER_FILE_CONTENT").unwrap();
        let cfg = d.join("cfg.toml");
        std::fs::write(&cfg, format!("[paths]\nosk_file = \"{}\"\n", d.join("key").display())).unwrap();
        let out = d.join("out/report.tar.gz");
        let (latest, files) = build(&out, Some(&cfg), Some(&d.join("runs"))).unwrap();
        assert_eq!(latest, "20261211-120000");
        for want in [
            "doctor.json",
            "config.json",
            "version.json",
            "run/20261211-120000/meta.txt",
            "run/20261211-120000/summary.txt",
        ] {
            assert!(files.iter().any(|f| f == want), "{want} in {files:?}");
        }
        let mut tar = Vec::new();
        flate2::read::GzDecoder::new(std::fs::File::open(&out).unwrap())
            .read_to_end(&mut tar)
            .unwrap();
        let text = String::from_utf8_lossy(&tar);
        assert!(!text.contains(key), "the key leaked");
        assert!(text.contains("<REDACTED_OSK>"));
        assert!(
            !text.contains("PRIVATE_USER_FILE_CONTENT")
                && !text.contains("APPLE BINARY")
                && !text.contains("system.img")
        );
        // a tar that tar reads
        let listed = std::process::Command::new("tar")
            .arg("-tzf")
            .arg(&out)
            .output()
            .unwrap();
        assert!(listed.status.success());
        assert!(String::from_utf8_lossy(&listed.stdout).contains("run/20261211-120000/meta.txt"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
