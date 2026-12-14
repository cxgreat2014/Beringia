// SPDX-License-Identifier: GPL-2.0-only
//! The head of a dyld shared cache file: enough to name the files of a cache found without their names (the OS
//! cryptex's forks, crate::ridiff). Fields and offsets from dyld's `dyld_cache_format.h` (struct dyld_cache_header,
//! dyld_subcache_entry and dyld_subcache_entry_v1): magic at 0x00 ("dyld_v1" and the architecture, 16 bytes),
//! mappingOffset (the header's own size) at 0x10, uuid at 0x58, platform at 0xD8, subCacheArrayOffset and
//! subCacheArrayCount at 0x188 and 0x18C, symbolFileUUID at 0x190; cacheSubType at 0x1C8, whose presence (a header
//! longer than 0x1C8) says the sub-cache entries carry their file suffix (uuid, VM offset, suffix[32]: 56 bytes) rather
//! than only uuid and VM offset (24 bytes, the suffix then being ".1", ".2", …).
use crate::FormatError;

/// `PLATFORM_MACOS` and `PLATFORM_DRIVERKIT` (mach-o/loader.h)
pub const PLATFORM_MACOS: u32 = 1;
pub const PLATFORM_DRIVERKIT: u32 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// e.g. "x86_64h"
    pub arch: String,
    pub uuid: [u8; 16],
    pub platform: u32,
    /// a main cache's sub-caches: (uuid, file suffix such as ".01")
    pub subcaches: Vec<([u8; 16], String)>,
    /// a main cache's .symbols file, when it has one
    pub symbols: Option<[u8; 16]>,
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn uuid_at(b: &[u8], at: usize) -> Option<[u8; 16]> {
    b.get(at..at + 16)?.try_into().ok()
}

/// The head of a cache file from its first bytes (enough of them to hold its sub-cache table), or None when they are
/// not a dyld cache's.
pub fn head(b: &[u8]) -> Result<Option<Head>, FormatError> {
    if !b.starts_with(b"dyld_v1") || b.len() < 0x100 {
        return Ok(None);
    }
    let arch = String::from_utf8_lossy(&b[7..16])
        .trim_matches(|c: char| c == ' ' || c == '\0')
        .to_string();
    let header_size = u32_at(b, 0x10).unwrap_or(0) as usize;
    let uuid = uuid_at(b, 0x58).ok_or(FormatError::truncated("dyld cache header", 0x58))?;
    let platform = u32_at(b, 0xD8).ok_or(FormatError::truncated("dyld cache header", 0xD8))?;
    let mut subcaches = Vec::new();
    let mut symbols = None;
    if header_size > 0x190 {
        let off = u32_at(b, 0x188).unwrap_or(0) as usize;
        let count = u32_at(b, 0x18C).unwrap_or(0) as usize;
        let v2 = header_size > 0x1C8;
        let size = if v2 { 56 } else { 24 };
        if count > 0 {
            if count > 4096 || off.checked_add(count * size).is_none_or(|e| e > b.len()) {
                return Err(FormatError::invalid(
                    "dyld cache header",
                    0x188,
                    format!("{count} sub-caches at {off}"),
                ));
            }
            for i in 0..count {
                let at = off + i * size;
                let id = uuid_at(b, at).expect("in bounds");
                let suffix = if v2 {
                    let raw = &b[at + 24..at + 56];
                    let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                    String::from_utf8_lossy(&raw[..end]).into_owned()
                } else {
                    format!(".{}", i + 1)
                };
                if !suffix.starts_with('.') || suffix.contains('/') {
                    return Err(FormatError::invalid(
                        "dyld sub-cache entry",
                        at as u64,
                        format!("suffix {suffix:?}"),
                    ));
                }
                subcaches.push((id, suffix));
            }
        }
        if header_size >= 0x1A0 {
            symbols = uuid_at(b, 0x190).filter(|u| u.iter().any(|&c| c != 0));
        }
    }
    Ok(Some(Head {
        arch,
        uuid,
        platform,
        subcaches,
        symbols,
    }))
}

/// Where a platform's cache lives on a Mac, relative to the root ("System/Library/dyld" for macOS's).
pub fn platform_dir(platform: u32) -> Option<&'static str> {
    match platform {
        PLATFORM_MACOS => Some("System/Library/dyld"),
        PLATFORM_DRIVERKIT => Some("System/DriverKit/System/Library/dyld"),
        _ => None,
    }
}

/// Names for cache files known only by their heads: each main cache (one no other lists) is
/// `<platform dir>/dyld_shared_cache_<arch>`, each of its sub-caches that name plus its suffix, its symbols file that
/// name plus ".symbols". Returns (index into `heads`, path); a file no main cache claims is an error.
pub fn names(heads: &[Head]) -> Result<Vec<(usize, String)>, String> {
    let mut out = Vec::new();
    let mut claimed = vec![false; heads.len()];
    let listed: Vec<[u8; 16]> = heads
        .iter()
        .flat_map(|h| h.subcaches.iter().map(|s| s.0).chain(h.symbols))
        .collect();
    for (i, h) in heads.iter().enumerate() {
        if listed.contains(&h.uuid) {
            continue;
        }
        let dir = platform_dir(h.platform).ok_or(format!("a cache for platform {}", h.platform))?;
        let base = format!("{dir}/dyld_shared_cache_{}", h.arch);
        if out.iter().any(|(_, n)| n == &base) {
            return Err(format!("two main caches for {base}"));
        }
        claimed[i] = true;
        out.push((i, base.clone()));
        for (id, suffix) in h
            .subcaches
            .iter()
            .cloned()
            .chain(h.symbols.map(|s| (s, ".symbols".to_string())))
        {
            let j = heads
                .iter()
                .position(|o| o.uuid == id)
                .ok_or(format!("{base}{suffix}: not among the files"))?;
            claimed[j] = true;
            out.push((j, format!("{base}{suffix}")));
        }
    }
    if let Some(j) = claimed.iter().position(|c| !c) {
        return Err(format!(
            "a cache file no main cache lists (uuid {:02x?})",
            heads[j].uuid
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn header(arch: &str, uuid: u8, platform: u32, subs: &[(u8, &str)], symbols: Option<u8>) -> Vec<u8> {
        let mut b = vec![0u8; 0x400];
        let magic = format!("dyld_v1{:>9}", arch);
        b[..16].copy_from_slice(magic.as_bytes());
        b[0x10..0x14].copy_from_slice(&0x200u32.to_le_bytes());
        b[0x58..0x68].copy_from_slice(&[uuid; 16]);
        b[0xD8..0xDC].copy_from_slice(&platform.to_le_bytes());
        b[0x188..0x18C].copy_from_slice(&0x200u32.to_le_bytes());
        b[0x18C..0x190].copy_from_slice(&(subs.len() as u32).to_le_bytes());
        if let Some(s) = symbols {
            b[0x190..0x1A0].copy_from_slice(&[s; 16]);
        }
        for (i, (id, suffix)) in subs.iter().enumerate() {
            let at = 0x200 + 56 * i;
            b[at..at + 16].copy_from_slice(&[*id; 16]);
            b[at + 24..at + 24 + suffix.len()].copy_from_slice(suffix.as_bytes());
        }
        b
    }

    #[test]
    fn a_main_cache_names_its_sub_caches() {
        let main = head(&header("x86_64h", 1, 1, &[(2, ".01"), (3, ".02")], Some(4)))
            .unwrap()
            .unwrap();
        assert_eq!(main.arch, "x86_64h");
        assert_eq!(main.subcaches, vec![([2; 16], ".01".into()), ([3; 16], ".02".into())]);
        let subs: Vec<Head> = [2u8, 3, 4]
            .iter()
            .map(|&u| head(&header("x86_64h", u, 1, &[], None)).unwrap().unwrap())
            .collect();
        let mut all = subs.clone();
        all.insert(1, main);
        let mut n = names(&all).unwrap();
        n.sort_by_key(|x| x.0);
        assert_eq!(
            n.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(),
            [
                "System/Library/dyld/dyld_shared_cache_x86_64h.01",
                "System/Library/dyld/dyld_shared_cache_x86_64h",
                "System/Library/dyld/dyld_shared_cache_x86_64h.02",
                "System/Library/dyld/dyld_shared_cache_x86_64h.symbols",
            ]
        );
    }

    #[test]
    fn driverkits_cache_goes_to_its_own_directory() {
        let h = vec![head(&header("x86_64h", 9, 10, &[], None)).unwrap().unwrap()];
        assert_eq!(
            names(&h).unwrap()[0].1,
            "System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64h"
        );
    }

    #[test]
    fn what_is_not_a_cache_or_not_claimed_is_said() {
        assert_eq!(head(b"\xcf\xfa\xed\xfe not a cache").unwrap(), None);
        let orphan = head(&header("x86_64h", 7, 1, &[], None)).unwrap().unwrap();
        let main = head(&header("x86_64h", 1, 1, &[(2, ".01")], None)).unwrap().unwrap();
        assert!(
            names(std::slice::from_ref(&main)).is_err(),
            "a listed sub-cache missing"
        );
        let sub = head(&header("x86_64h", 2, 1, &[], None)).unwrap().unwrap();
        assert!(
            names(&[main.clone(), sub.clone(), orphan.clone(), main]).is_err(),
            "two main caches"
        );
        let mut bad = header("x86_64h", 1, 1, &[(2, "/etc")], None);
        bad[0x200 + 24] = b'/';
        assert!(head(&bad).is_err());
    }
}
