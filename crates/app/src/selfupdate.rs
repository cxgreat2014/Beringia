// SPDX-License-Identifier: GPL-2.0-only
//! Beringia's own updates (G5): its releases on GitHub. A release offers an update when its tag (vX.Y.Z) is newer than
//! this program's version and it carries `beringia-ui.exe` and `SHA256SUMS`. The new program is fetched into the
//! download folder, checked against its line in SHA256SUMS, and put in place of the running one: Windows lets a
//! running program be renamed but not overwritten, so beringia-ui.exe goes to beringia-ui.exe.old and the new file takes its
//! name; it runs from the next start, which removes the .old. What runs in WSL (the modules, beringia-gpud, …) comes
//! with the release's runtime package for this machine's WSL kernel (`cargo xtask release`): /opt/beringia in the
//! Beringia distribution is replaced from it while macOS is off ([`runtime_script`]), then linked again (`beringia
//! setup --only runtime.link`).
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The repository whose releases are Beringia's (README.md's).
pub const REPO: &str = "cxgreat2014/Beringia";

/// Where the newest release is asked for (BERINGIA_RELEASES_URL names another answer of the same form: a mirror).
pub fn latest_url() -> String {
    std::env::var("BERINGIA_RELEASES_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| format!("https://api.github.com/repos/{REPO}/releases/latest"))
}

/// Short kernel version used in v0.2.0+ runtime package names (strips `-microsoft-standard-WSL2`).
pub fn short_kernel(kernel: &str) -> &str {
    kernel.strip_suffix("-microsoft-standard-WSL2").unwrap_or(kernel)
}

/// The Windows GUI executable's file name in a v0.2.0+ release.
pub fn gui_exe_name(version: &str) -> String {
    format!("Beringia-{version}-windows-x64.exe")
}

/// The Windows CLI executable's file name in a v0.2.0+ release.
pub fn cli_exe_name(version: &str) -> String {
    format!("beringia-cli-{version}-windows-x64.exe")
}

/// The runtime package's name in a release (xtask::release::package_name).
pub fn runtime_name(version: &str, kernel: &str) -> String {
    format!("beringia-wsl-runtime-{version}-{}.tar.zst", short_kernel(kernel))
}

/// Legacy v0.1.0 runtime package name.
pub fn legacy_runtime_name(version: &str, kernel: &str) -> String {
    format!("beringia-runtime-{version}-wsl{kernel}.tar.zst")
}

/// The release's runtime package for this WSL kernel: (name, URL, size), or None when it has none for it.
/// Accepts both v0.2.0+ (`beringia-wsl-runtime-<ver>-<kver_short>.tar.zst`) and v0.1.0 legacy names.
pub fn runtime_asset(json: &str, version: &str, kernel: &str) -> Option<(String, String, u64)> {
    let r: Release = serde_json::from_str(json).ok()?;
    let modern = runtime_name(version, kernel);
    let legacy = legacy_runtime_name(version, kernel);
    let a = r.assets.into_iter().find(|a| a.name == modern || a.name == legacy)?;
    Some((a.name, a.browser_download_url, a.size))
}

/// The release's runtime package for this WSL kernel, or if none matches the kernel exactly, any runtime package in
/// the same release (`exact = false`; `beringia setup` builds the kernel headers and `apfs.ko` for the running WSL2
/// kernel in `runtime.link`).
pub fn runtime_asset_or_fallback(json: &str, version: &str, kernel: &str) -> Option<(String, String, u64, bool)> {
    if let Some((n, u, s)) = runtime_asset(json, version, kernel) {
        return Some((n, u, s, true));
    }
    let r: Release = serde_json::from_str(json).ok()?;
    let modern_prefix = format!("beringia-wsl-runtime-{version}-");
    let legacy_prefix = format!("beringia-runtime-{version}-wsl");
    let a = r.assets.into_iter().find(|a| {
        a.name.ends_with(".tar.zst") && (a.name.starts_with(&modern_prefix) || a.name.starts_with(&legacy_prefix))
    })?;
    Some((a.name, a.browser_download_url, a.size, false))
}

/// A release's file by its name: (URL, size), or None when the release has none of that name.
pub fn asset(json: &str, name: &str) -> Option<(String, u64)> {
    let r: Release = serde_json::from_str(json).ok()?;
    let a = r.assets.into_iter().find(|a| a.name == name)?;
    Some((a.browser_download_url, a.size))
}

/// Where the release of this version is asked for (the first-run install takes the runtime that was released with
/// this program, not a newer one's): BERINGIA_RELEASES_URL as for [`latest_url`], else the tag's release.
pub fn release_url(version: &str) -> String {
    std::env::var("BERINGIA_RELEASES_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| format!("https://api.github.com/repos/{REPO}/releases/tags/v{version}"))
}

/// The shell script (as root, in the distribution) that puts a runtime package's /opt/beringia in place of the
/// running one: refused while any macOS instance is active (`inst[0-9]*` under `class_dir`, `/sys/class/beringia`,
/// ADR 0019), unloads idle resident kernel modules in the real distribution, unpacks beside it, checks its RELEASE,
/// then swaps; in the distribution itself (`root` "", a test's directory otherwise) the packages the new runtime lists
/// in PACKAGES and the distribution lacks are installed (no network when none is missing).
pub fn runtime_script(pkg: &str, root: &str, class_dir: &str) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
    let unload = if root.is_empty() {
        "rmmod beringia_xnu 2>/dev/null || true; rmmod beringia_host 2>/dev/null || true\n"
    } else {
        ""
    };
    let packages = if root.is_empty() {
        concat!(
            "if [ -f \"$o/PACKAGES\" ]; then\n",
            "\tmissing=$(while read -r p; do [ -z \"$p\" ] || dpkg-query -W -f='${Status}' \"$p\" 2>/dev/null | ",
            "grep -q 'ok installed' || echo \"$p\"; done < \"$o/PACKAGES\")\n",
            "\tif [ -n \"$missing\" ]; then\n",
            // the services the runtime keeps off (xtask release, MASKED), masked before their packages are installed
            "\t\tif [ -f \"$o/MASKED\" ]; then while read -r u; do [ -z \"$u\" ] || ",
            "ln -sf /dev/null \"/etc/systemd/system/$u.service\"; done < \"$o/MASKED\"; fi\n",
            "\t\texport DEBIAN_FRONTEND=noninteractive\n",
            "\t\tapt-get update -q && apt-get install -y -q --no-install-recommends $missing || ",
            "{ echo \"the runtime is in place; installing $missing failed\" >&2; exit 5; }\n",
            "\tfi\n",
            "fi\n",
        )
    } else {
        ""
    };
    format!(
        "set -e; o={r}/opt/beringia; n=$o.new\n\
         if [ -d {c} ] && ls -d {c}/inst[0-9]* >/dev/null 2>&1; then echo 'macOS is running: shut it down first' >&2; exit 3; fi\n\
         {unload}\
         rm -rf \"$n\" \"$o.old\"; mkdir -p \"$n\"\n\
         tar --zstd -xf {p} -C \"$n\" --strip-components=3 ./opt/beringia\n\
         [ -f \"$n/RELEASE\" ] || {{ echo 'the package has no opt/beringia/RELEASE' >&2; rm -rf \"$n\"; exit 4; }}\n\
         chown \"$(stat -c %u:%g \"$n/RELEASE\")\" \"$n\"\n\
         if [ -e \"$o\" ]; then mv \"$o\" \"$o.old\"; fi; mv \"$n\" \"$o\"; rm -rf \"$o.old\"\n{packages}",
        r = q(root),
        c = q(class_dir),
        unload = unload,
        p = q(pkg),
    )
}

/// Legacy v0.1.0 GUI executable name (v0.2.0+ uses `Beringia-<ver>-windows-x64.exe`), and the digests' file.
pub const EXE: &str = "beringia-ui.exe";
pub const SUMS: &str = "SHA256SUMS";

/// An update this program can take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// X.Y.Z, without the tag's v
    pub version: String,
    /// Actual asset name in the release (`Beringia-<ver>-windows-x64.exe` or legacy `beringia-ui.exe`)
    pub exe_name: String,
    pub exe_url: String,
    pub exe_size: u64,
    /// Optional Windows CLI asset (`beringia-cli-<ver>-windows-x64.exe`) if carried by the release
    pub cli: Option<(String, String)>,
    pub sums_url: String,
    /// the release's page (更新内容)
    pub page: String,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// X.Y.Z of a version or a tag (an optional v); a pre-release (a suffix) or anything else is None.
fn triple(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.strip_prefix('v').unwrap_or(v);
    let mut it = v.split('.');
    let t = (
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    );
    it.next().is_none().then_some(t)
}

/// Whether the release tagged `tag` is newer than `current` (this program's version).
pub fn is_newer(current: &str, tag: &str) -> bool {
    matches!((triple(current), triple(tag)), (Some(c), Some(t)) if t > c)
}

/// What GitHub's answer for /releases/latest offers to a program at `current`: None when it is not newer, lacks the
/// program or its digests, or when no release is published (GitHub's 404 answer, `{"message":"Not Found"}`). An answer
/// that is neither is an error (a proxy's page, a rate limit's message).
pub fn offer(current: &str, json: &str) -> Result<Option<Offer>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("GitHub's answer: {e}"))?;
    if v.get("tag_name").is_none() {
        return match v.get("message").and_then(|m| m.as_str()) {
            Some("Not Found") => Ok(None),
            Some(m) => Err(format!("GitHub: {m}")),
            None => Err("GitHub's answer has no release".into()),
        };
    }
    let r: Release = serde_json::from_value(v).map_err(|e| format!("GitHub's release: {e}"))?;
    if r.draft || r.prerelease || !is_newer(current, &r.tag_name) {
        return Ok(None);
    }
    let version = r.tag_name.trim_start_matches('v').to_string();
    let find = |n: &str| r.assets.iter().find(|a| a.name == n);
    let modern_gui = gui_exe_name(&version);
    let modern_cli = cli_exe_name(&version);
    let exe = find(&modern_gui).or_else(|| find(EXE));
    let (Some(exe), Some(sums)) = (exe, find(SUMS)) else {
        return Ok(None);
    };
    let cli = find(&modern_cli).map(|a| (a.name.clone(), a.browser_download_url.clone()));
    Ok(Some(Offer {
        version,
        exe_name: exe.name.clone(),
        exe_url: exe.browser_download_url.clone(),
        exe_size: exe.size,
        cli,
        sums_url: sums.browser_download_url.clone(),
        page: r.html_url,
    }))
}

/// The SHA-256 (lower-case hex) SHA256SUMS gives for `name` (sha256sum's lines: digest, two spaces or " *", name).
pub fn sum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (d, n) = l.trim_end().split_once(char::is_whitespace)?;
        (n.trim_start().trim_start_matches('*') == name).then(|| d.to_ascii_lowercase())
    })
}

/// Whether the file is the one SHA256SUMS names.
pub fn check(path: &Path, sha256: &str) -> Result<(), String> {
    let got = crate::download::digest(path, "sha256", &mut |_| {}).map_err(|e| format!("{}: {e}", path.display()))?;
    let got = got.trim_start_matches("sha256:");
    if got != sha256.to_ascii_lowercase() {
        return Err(format!("{}: SHA-256 {got}, the release says {sha256}", path.display()));
    }
    Ok(())
}

fn old(exe: &Path) -> PathBuf {
    let mut o = exe.as_os_str().to_owned();
    o.push(".old");
    PathBuf::from(o)
}

/// The checked `new` file in place of `exe` (the running program, renamed aside to exe.old first).
pub fn swap(exe: &Path, new: &Path) -> std::io::Result<()> {
    let o = old(exe);
    let _ = std::fs::remove_file(&o);
    std::fs::rename(exe, &o)?;
    if let Err(e) = std::fs::rename(new, exe) {
        // put the running one back
        let _ = std::fs::rename(&o, exe);
        return Err(e);
    }
    Ok(())
}

/// At start: the program an update replaced goes (it ran until the update's restart).
pub fn clean_old(exe: &Path) {
    let _ = std::fs::remove_file(old(exe));
}
