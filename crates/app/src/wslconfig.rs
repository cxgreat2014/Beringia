// SPDX-License-Identifier: GPL-2.0-only
//! Giving macOS more memory than WSL's kernel reserves now (G4): the user's `.wslconfig` gets new `memmap=SIZE$BASE`
//! reservations on `kernelCommandLine` and enough `memory=` for them, the rest of the file as it was (other keys,
//! comments, each line's own ending). scripts/lib/env.sh reads the reservations back as BERINGIA_CARVE when local.env
//! does not set it. The user sees the changed lines and agrees first; the old file is kept beside it.
//!
//! The layout is today's (local.env:11, user 2026-12-12): 3 GiB at 0x20000000 below 4 GiB (memory.low_gib), the rest
//! at 0x200000000 (8 GiB physical), and WSL's VM 8 GB larger than macOS's share, for Linux.

/// Where the low reservation starts, and its size in GiB (memory.low_gib's largest).
const LOW_BASE: u64 = 0x2000_0000;
const LOW_GIB: u32 = 3;
/// Where the high reservation starts.
const HIGH_BASE: u64 = 0x2_0000_0000;
/// What WSL's VM keeps for Linux beyond macOS's share, in GB.
pub const LINUX_GB: u32 = 8;

/// The memmap parameters for `gib` GiB of macOS memory.
pub fn memmaps(gib: u32) -> Vec<String> {
    let low = gib.min(LOW_GIB);
    let mut v = vec![format!("memmap={low}G${LOW_BASE:#x}")];
    if gib > low {
        v.push(format!("memmap={}G${HIGH_BASE:#x}", gib - low));
    }
    v
}

/// A size of .wslconfig's (`16GB`, `16384MB`, `8G`) in GB, rounded down.
fn gb(v: &str) -> Option<u32> {
    let v = v.trim().to_ascii_uppercase();
    let (n, unit) = v.split_at(v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len()));
    let n: u64 = n.parse().ok()?;
    Some(match unit.trim_end_matches('B') {
        "" | "G" => n,
        "M" => n / 1024,
        "T" => n * 1024,
        _ => return None,
    } as u32)
}

fn is_reservation(tok: &str) -> bool {
    tok.starts_with("memmap=") && tok.contains('$')
}

/// The file with `gib` GiB reserved for macOS.
pub fn reserve(text: &str, gib: u32) -> String {
    let want_mem = gib + LINUX_GB;
    let mut out = String::new();
    let (mut in_wsl2, mut seen_wsl2, mut seen_cmd, mut seen_mem) = (false, false, false, false);
    let new_cmd = |rest: &str| -> String {
        let mut toks = memmaps(gib);
        toks.extend(
            rest.split_whitespace()
                .filter(|t| !is_reservation(t))
                .map(str::to_string),
        );
        toks.join(" ")
    };
    // what [wsl2] lacked, added at its end
    let missing = |cmd: bool, mem: bool, nl: &str| -> String {
        let mut s = String::new();
        if !mem {
            s += &format!("memory={want_mem}GB{nl}");
        }
        if !cmd {
            s += &format!("kernelCommandLine={}{nl}", new_cmd(""));
        }
        s
    };
    let nl_of = |l: &str| if l.ends_with("\r\n") { "\r\n" } else { "\n" };
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let end = &line[body.len()..];
        let t = body.trim();
        if t.starts_with('[') {
            if in_wsl2 {
                out += &missing(seen_cmd, seen_mem, nl_of(line));
            }
            in_wsl2 = t.eq_ignore_ascii_case("[wsl2]");
            seen_wsl2 |= in_wsl2;
            out += line;
            continue;
        }
        if in_wsl2 {
            if let Some((k, v)) = t.split_once('=') {
                match k.trim() {
                    k if k.eq_ignore_ascii_case("kernelCommandLine") => {
                        seen_cmd = true;
                        out += &format!("{}={}{end}", k, new_cmd(v));
                        continue;
                    }
                    k if k.eq_ignore_ascii_case("memory") => {
                        seen_mem = true;
                        let m = gb(v).unwrap_or(0).max(want_mem);
                        out += &format!("{k}={m}GB{end}");
                        continue;
                    }
                    _ => {}
                }
            }
        }
        out += line;
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if in_wsl2 {
        if !out.is_empty() && !out.ends_with('\n') {
            out += nl;
        }
        out += &missing(seen_cmd, seen_mem, nl);
    } else if !seen_wsl2 {
        if !out.is_empty() && !out.ends_with('\n') {
            out += nl;
        }
        out += &format!("[wsl2]{nl}{}", missing(false, false, nl));
    }
    out
}

/// The lines that differ, as (before, after), for the sheet (a line only before or only after has "" on the other).
pub fn changed_lines(old: &str, new: &str) -> Vec<(String, String)> {
    let a: Vec<&str> = old.lines().map(|l| l.trim_end_matches('\r')).collect();
    let b: Vec<&str> = new.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        match (a.get(i), b.get(j)) {
            (Some(x), Some(y)) if x == y => {
                i += 1;
                j += 1;
            }
            // reserve() changes lines in place or adds lines: an added one is a line of b not in a's rest
            (Some(x), Some(y)) if a[i..].contains(y) => {
                out.push((x.to_string(), String::new()));
                i += 1;
            }
            (Some(x), Some(y)) if b[j..].contains(x) => {
                out.push((String::new(), y.to_string()));
                j += 1;
            }
            (Some(x), Some(y)) => {
                out.push((x.to_string(), y.to_string()));
                i += 1;
                j += 1;
            }
            (Some(x), None) => {
                out.push((x.to_string(), String::new()));
                i += 1;
            }
            (None, Some(y)) => {
                out.push((String::new(), y.to_string()));
                j += 1;
            }
            (None, None) => break,
        }
    }
    out
}

/// The user's .wslconfig.
#[cfg(windows)]
pub fn path() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join(".wslconfig"))
}

/// Write the reservation for `gib` GiB: the old file kept as `.wslconfig.beringia-<seconds since 1970>`; the kept
/// copy's path. WSL takes it at its next start.
#[cfg(windows)]
pub fn apply(gib: u32) -> Result<std::path::PathBuf, String> {
    let p = path().ok_or("USERPROFILE is not set")?;
    let old = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let kept = p.with_file_name(format!(".wslconfig.beringia-{secs}"));
    std::fs::write(&kept, &old).map_err(|e| format!("{}: {e}", kept.display()))?;
    let tmp = p.with_file_name(".wslconfig.beringia-new");
    std::fs::write(&tmp, reserve(&old, gib)).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The developer machine's file as it is (user 2026-12-12), its mixed line endings kept.
    const TODAY: &str = "[wsl2]\r\nmemory=16GB\nprocessors=20\r\nkernelCommandLine=memmap=3G$0x20000000 memmap=5G$0x200000000 nopti ibt=off nmi_watchdog=0\r\n\r\ndebugConsole=true\r\n\n[experimental]\n# Beringia: give memory Linux frees back to Windows\nautoMemoryReclaim=dropCache\n";

    #[test]
    fn todays_file_unchanged_for_todays_share() {
        assert_eq!(reserve(TODAY, 8), TODAY);
    }

    #[test]
    fn more_memory() {
        let n = reserve(TODAY, 12);
        assert_eq!(
            n,
            TODAY
                .replace("memory=16GB", "memory=20GB")
                .replace("memmap=5G$0x200000000", "memmap=9G$0x200000000")
        );
        assert_eq!(
            changed_lines(TODAY, &n),
            vec![
                ("memory=16GB".into(), "memory=20GB".into()),
                (
                    "kernelCommandLine=memmap=3G$0x20000000 memmap=5G$0x200000000 nopti ibt=off nmi_watchdog=0".into(),
                    "kernelCommandLine=memmap=3G$0x20000000 memmap=9G$0x200000000 nopti ibt=off nmi_watchdog=0".into()
                ),
            ]
        );
    }

    #[test]
    fn a_larger_vm_is_kept() {
        let t = "[wsl2]\nmemory=48GB\n";
        assert_eq!(
            reserve(t, 12),
            "[wsl2]\nmemory=48GB\nkernelCommandLine=memmap=3G$0x20000000 memmap=9G$0x200000000\n"
        );
    }

    #[test]
    fn no_file_or_no_section() {
        assert_eq!(
            reserve("", 6),
            "[wsl2]\nmemory=14GB\nkernelCommandLine=memmap=3G$0x20000000 memmap=3G$0x200000000\n"
        );
        let t = "[experimental]\r\nsparseVhd=true\r\n";
        assert_eq!(
            reserve(t, 4),
            "[experimental]\r\nsparseVhd=true\r\n[wsl2]\r\nmemory=12GB\r\nkernelCommandLine=memmap=3G$0x20000000 memmap=1G$0x200000000\r\n"
        );
    }

    #[test]
    fn other_memmap_kinds_and_units_stay() {
        let t = "[wsl2]\nmemory=16384MB\nkernelCommandLine = memmap=64K#0x1000 memmap=1G$0x20000000,1G$0x40000000 quiet\n[x]\n";
        assert_eq!(
            reserve(t, 8),
            "[wsl2]\nmemory=16GB\nkernelCommandLine=memmap=3G$0x20000000 memmap=5G$0x200000000 memmap=64K#0x1000 quiet\n[x]\n"
        );
    }
}
