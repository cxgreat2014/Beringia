// SPDX-License-Identifier: GPL-2.0-only
//! The first-run install's own logic, apart from the machine it is done to (backend/install.rs) and the page that
//! shows it (ui/install.rs): which kernel WSL runs, as its runtime package is named for; what `.wslconfig` reserves
//! for macOS now; what a DSMOS key is; whether a drive has room.

/// WSL's kernel as `uname -r` gives it (the runtime package's name carries that form), from `wsl.exe --version`'s
/// text. That prints `6.18.58.1-1` on a line whose label is in Windows' language, so the line is found by its
/// value: the first one of the form N.N.N.N-N after the line's last colon (half or full width).
pub fn kernel_of(wsl_version: &str) -> Option<String> {
    wsl_version.lines().find_map(|l| {
        let value = l.rsplit([':', '：']).next()?.trim();
        let (numbers, build) = value.split_once('-')?;
        let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let parts: Vec<&str> = numbers.split('.').collect();
        (parts.len() == 4 && parts.iter().all(|p| all_digits(p)) && all_digits(build))
            .then(|| format!("{numbers}-microsoft-standard-WSL2"))
    })
}

/// What `.wslconfig` reserves for macOS, in GiB: the `memmap=SIZE$BASE` reservations of its `kernelCommandLine`
/// (wslconfig.rs writes them); 0 when there is none. A commented line reserves nothing.
pub fn reserved_gib(wslconfig: &str) -> u32 {
    let mut bytes: u64 = 0;
    for l in wslconfig.lines() {
        let l = l.trim();
        let Some((k, v)) = l.split_once('=') else { continue };
        if !k.trim().eq_ignore_ascii_case("kernelCommandLine") {
            continue;
        }
        for w in v.split_whitespace() {
            let Some(size) = w.strip_prefix("memmap=").and_then(|m| m.split('$').next()) else {
                continue;
            };
            let (n, unit) = size.split_at(size.len().saturating_sub(1));
            let shift = match unit {
                "G" | "g" => 30,
                "M" | "m" => 20,
                "K" | "k" => 10,
                _ => continue,
            };
            bytes += n.parse::<u64>().unwrap_or(0) << shift;
        }
    }
    (bytes >> 30) as u32
}

/// A DSMOS key: 64 printable ASCII characters (the rule of `beringia setup`'s key.check). It is the user's and
/// Apple's: it is never printed, logged or kept by this program outside the distribution's own key file.
#[derive(Clone, PartialEq, Eq)]
pub struct Key(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyProblem {
    Empty,
    /// this many characters, not 64
    Length(usize),
    /// 64, but not all printable ASCII
    Characters,
}

pub const KEY_LEN: usize = 64;

impl Key {
    /// The key in what was typed or pasted: spaces and line ends anywhere are not part of it.
    pub fn parse(text: &str) -> Result<Key, KeyProblem> {
        // a file saved by Notepad or PowerShell begins with a byte order mark
        let k: String = text
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '\u{feff}')
            .collect();
        let n = k.chars().count();
        if n == 0 {
            Err(KeyProblem::Empty)
        } else if n != KEY_LEN {
            Err(KeyProblem::Length(n))
        } else if !k.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
            Err(KeyProblem::Characters)
        } else {
            Ok(Key(k))
        }
    }

    /// The key itself: only for the one place that writes it into the distribution.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(…)")
    }
}

/// The WSL kernel a runtime package is for, from its file name (supports both v0.2.0+
/// `beringia-wsl-runtime-<ver>-<kver_short>.tar.zst` and legacy v0.1.0 `beringia-runtime-<ver>-wsl<kernel>.tar.zst`).
pub fn package_kernel(file_name: &str) -> Option<String> {
    if let Some(rest) = file_name
        .strip_prefix("beringia-wsl-runtime-")
        .and_then(|s| s.strip_suffix(".tar.zst"))
    {
        for (idx, _) in rest.match_indices('-') {
            let ver = &rest[..idx];
            let k = &rest[idx + 1..];
            if !ver.is_empty() && !k.is_empty() && k.as_bytes()[0].is_ascii_digit() && k.contains('.') {
                let first_part = k.split('-').next().unwrap_or("");
                if first_part.split('.').count() >= 3
                    && first_part
                        .split('.')
                        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                {
                    return Some(if k.contains('-') {
                        k.to_string()
                    } else {
                        format!("{k}-microsoft-standard-WSL2")
                    });
                }
            }
        }
        return None;
    }
    let rest = file_name.strip_prefix("beringia-runtime-")?.strip_suffix(".tar.zst")?;
    let (_, kernel) = rest.split_once("-wsl")?;
    (!kernel.is_empty()).then(|| kernel.to_string())
}

/// The room an install needs on its drive: the downloads (19.5 GB, kept: setup's steps are stamped against them)
/// and the distribution with the toolchain, XNU's build and the system image. An estimate until an install is
/// measured (plan 2026-12-18-first-run-install, Task 7).
pub const NEED_FREE: u64 = 100 << 30;

/// Whether `free` bytes are enough; Err: the bytes missing.
pub fn enough(free: u64) -> Result<(), u64> {
    if free >= NEED_FREE {
        Ok(())
    } else {
        Err(NEED_FREE - free)
    }
}

/// What wsl.exe wrote, as text: UTF-16 (its own messages, unless WSL_UTF8 is set) or UTF-8.
pub fn wsl_text(bytes: &[u8]) -> String {
    let utf16 = bytes.len() >= 2 && bytes.len().is_multiple_of(2) && bytes.iter().skip(1).step_by(2).any(|b| *b == 0);
    if utf16 {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
            .trim_start_matches('\u{feff}')
            .to_string()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Bytes as the whole GB (2^30, as Windows counts a drive) a message names.
pub fn gb(bytes: u64) -> u64 {
    bytes >> 30
}

/// What the program was started to do instead of showing its window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Headless {
    /// `--install --dir <folder> [--key-file <file>] [--package <file>] [--distro <name>] [--log <file>]`: the
    /// first-run install without the window, each line of it as JSON on standard output (and in `log`)
    Install {
        dir: String,
        key_file: Option<String>,
        package: Option<String>,
        distro: Option<String>,
        log: Option<String>,
        /// `--reserve-memory`: .wslconfig may be changed and WSL restarted (the window asks; a script says so)
        reserve: bool,
    },
    /// `--uninstall --distro <name>`: that distribution removed from WSL
    Uninstall { distro: String },
}

/// The program's arguments (without its own name). None: the window. Err: what is wrong with them.
pub fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<Headless>, String> {
    let args: Vec<String> = args.collect();
    let install = args.iter().any(|a| a == "--install");
    let uninstall = args.iter().any(|a| a == "--uninstall");
    if !install && !uninstall {
        return Ok(None);
    }
    if install && uninstall {
        return Err("--install and --uninstall are two commands".into());
    }
    let mut reserve = false;
    let (mut dir, mut key_file, mut package, mut distro, mut log) = (None, None, None, None, None);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--install" | "--uninstall" => continue,
            "--reserve-memory" => {
                reserve = true;
                continue;
            }
            "--dir" => &mut dir,
            "--key-file" => &mut key_file,
            "--package" => &mut package,
            "--distro" => &mut distro,
            "--log" => &mut log,
            _ => return Err(format!("unknown argument {a}")),
        };
        *slot = Some(it.next().ok_or_else(|| format!("{a} needs a value"))?);
    }
    if uninstall {
        return match distro {
            Some(distro) => Ok(Some(Headless::Uninstall { distro })),
            None => Err("--uninstall needs --distro <name>".into()),
        };
    }
    let dir = dir.ok_or("--install needs --dir <folder>")?;
    Ok(Some(Headless::Install {
        dir,
        key_file,
        package,
        distro,
        log,
        reserve,
    }))
}

/// One line of the install as one line of JSON (the shape of `beringia setup --json`'s, with `stage` for `step`).
pub fn line_json(l: &crate::model::install::Line) -> String {
    serde_json::json!({"stage": l.stage, "state": l.state, "progress": l.progress, "message": l.message}).to_string()
}

/// A path as one word of the line `wsl.exe -- …` hands to the distribution's shell: in single quotes, a single quote
/// in it closed, escaped and opened again.
pub fn sh_quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', r"'\''"))
}

/// The file in an install's `wsl` folder that names the distribution this panel imported there.
const MARK: &str = "beringia-install.txt";

/// Record that the distribution `distro` was imported into `dir` by this panel.
pub fn mark(dir: &std::path::Path, distro: &str) -> std::io::Result<()> {
    std::fs::write(dir.join("wsl").join(MARK), distro)
}

/// Whether `distro` is the distribution this panel imported into `dir`: only that one is the panel's to remove.
pub fn made_here(dir: &std::path::Path, distro: &str) -> bool {
    !dir.as_os_str().is_empty() && std::fs::read_to_string(dir.join("wsl").join(MARK)).is_ok_and(|t| t.trim() == distro)
}
