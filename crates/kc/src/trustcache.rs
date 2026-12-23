// SPDX-License-Identifier: GPL-2.0-only
//! Mach-O `LC_CODE_SIGNATURE` SHA-256 CDHash extractor and Apple Static TrustCache v1 builder (v1.1.0).
//!
//! Computes exact 20-byte CDHashes for Beringia's guest binaries (`XnuCpuMetal.bundle`, `BeringiaAudio.driver`,
//! `BeringiaAgent.app`) and serializes a standard TrustCache v1 module that `beringia_loader.ko` publishes at
//! DeviceTree `chosen/memory-map/TrustCache` for XNU's native `load_static_trust_cache()`.

use sha2::{Digest, Sha256};

use crate::macho::{find_command, thin_x86_64, u32_at, LC_CODE_SIGNATURE};

const CSMAGIC_EMBEDDED_SIGNATURE: u32 = 0xFADE_0CC0;
const CSMAGIC_CODEDIRECTORY: u32 = 0xFADE_0C02;
const CSSLOT_CODEDIRECTORY: u32 = 0;
const CSSLOT_ALTERNATE_CODEDIRECTORIES: u32 = 0x1000;
const CSSLOT_ALTERNATE_CODEDIRECTORY_MAX: u32 = 0x1005;
/// `CS_HASHTYPE_SHA256` (2) in Apple's `cs_blobs.h`.
pub const CS_HASHTYPE_SHA256: u8 = 2;

/// One TrustCache v1 entry (22 bytes packed: 20-byte CDHash + hash_type + flags).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TrustCacheEntry {
    pub cdhash: [u8; 20],
    pub hash_type: u8,
    pub flags: u8,
}

fn be32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

/// Extract the 20-byte SHA-256 CDHash from a signed (including ad-hoc signed) x86_64 Mach-O binary.
pub fn extract_macho_cdhash(raw: &[u8], name: &str) -> Result<[u8; 20], String> {
    let (thin, _) = thin_x86_64(raw, name)?;
    let (cmd_off, cmd_sz) =
        find_command(&thin, LC_CODE_SIGNATURE).ok_or_else(|| format!("{name}: no LC_CODE_SIGNATURE"))?;
    if cmd_sz < 16 || cmd_off + 16 > thin.len() {
        return Err(format!("{name}: truncated LC_CODE_SIGNATURE"));
    }
    let dataoff = u32_at(&thin, cmd_off + 8) as usize;
    let datasize = u32_at(&thin, cmd_off + 12) as usize;
    let sig = thin
        .get(dataoff..dataoff.saturating_add(datasize))
        .ok_or_else(|| format!("{name}: LC_CODE_SIGNATURE range outside binary"))?;

    let magic = be32(sig, 0).ok_or_else(|| format!("{name}: truncated signature header"))?;
    if magic != CSMAGIC_EMBEDDED_SIGNATURE {
        return Err(format!("{name}: unexpected signature magic {magic:#x}"));
    }
    let count = be32(sig, 8).unwrap_or(0) as usize;
    let mut primary: Option<&[u8]> = None;
    let mut sha256_alt: Option<&[u8]> = None;

    for i in 0..count {
        let idx = 12 + i * 8;
        let Some(slot_type) = be32(sig, idx) else { break };
        let Some(blob_off) = be32(sig, idx + 4).map(|v| v as usize) else {
            break;
        };
        let Some(blob_magic) = be32(sig, blob_off) else {
            continue;
        };
        let Some(blob_len) = be32(sig, blob_off + 4).map(|v| v as usize) else {
            continue;
        };
        if blob_magic != CSMAGIC_CODEDIRECTORY || blob_len < 40 {
            continue;
        }
        let Some(cd) = sig.get(blob_off..blob_off + blob_len) else {
            continue;
        };
        // CodeDirectory hashType is byte offset 37.
        let hash_type = cd.get(37).copied().unwrap_or(0);
        if slot_type == CSSLOT_CODEDIRECTORY {
            primary = Some(cd);
            if hash_type == CS_HASHTYPE_SHA256 {
                sha256_alt = Some(cd);
            }
        } else if (CSSLOT_ALTERNATE_CODEDIRECTORIES..CSSLOT_ALTERNATE_CODEDIRECTORY_MAX).contains(&slot_type)
            && hash_type == CS_HASHTYPE_SHA256
        {
            sha256_alt = Some(cd);
        }
    }

    let cd = sha256_alt
        .or(primary)
        .ok_or_else(|| format!("{name}: no CodeDirectory blob in LC_CODE_SIGNATURE"))?;
    let digest = Sha256::digest(cd);
    let mut out = [0u8; 20];
    out.copy_from_slice(&digest[..20]);
    Ok(out)
}

/// Build an Apple Static TrustCache v1 module (24-byte header + sorted deduplicated 22-byte entries).
///
/// Layout matches `TrustCacheModule1_t` expected by `amfi->TrustCache.loadModule(kTCTypeStatic, ...)`.
pub fn build_v1_module(entries: &[TrustCacheEntry]) -> Vec<u8> {
    let mut sorted = entries.to_vec();
    sorted.sort();
    sorted.dedup_by_key(|e| e.cdhash);

    // Deterministic RFC-4122-style UUID derived from the sorted CDHash set.
    let mut hasher = Sha256::new();
    hasher.update(b"beringia-static-trustcache-v1");
    for e in &sorted {
        hasher.update(e.cdhash);
        hasher.update([e.hash_type, e.flags]);
    }
    let digest = hasher.finalize();
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&digest[..16]);
    uuid[6] = (uuid[6] & 0x0f) | 0x40;
    uuid[8] = (uuid[8] & 0x3f) | 0x80;

    let mut out = Vec::with_capacity(24 + sorted.len() * 22);
    out.extend_from_slice(&1u32.to_le_bytes()); // version = 1
    out.extend_from_slice(&uuid);
    out.extend_from_slice(&(sorted.len() as u32).to_le_bytes());
    for e in &sorted {
        out.extend_from_slice(&e.cdhash);
        out.push(e.hash_type);
        out.push(e.flags);
    }
    out
}

/// Wrap a TrustCache v1 module with `trust_cache_offsets_t` (`{ num_caches: 1, offsets: [8] }`) as expected by
/// XNU's `load_static_trust_cache()` at `chosen/memory-map/TrustCache`.
pub fn build_dt_segment(entries: &[TrustCacheEntry]) -> Vec<u8> {
    let module = build_v1_module(entries);
    let mut seg = Vec::with_capacity(8 + module.len());
    seg.extend_from_slice(&1u32.to_le_bytes()); // num_caches = 1
    seg.extend_from_slice(&8u32.to_le_bytes()); // offsets[0] = 8
    seg.extend_from_slice(&module);
    seg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macho::{put_u32, CPU_TYPE_X86_64, MH_EXECUTE, MH_MAGIC_64};

    fn signed_macho_with_cd(cd: &[u8]) -> Vec<u8> {
        let mut sig = Vec::new();
        let cd_off = 20u32;
        let total = cd_off + cd.len() as u32;
        sig.extend_from_slice(&CSMAGIC_EMBEDDED_SIGNATURE.to_be_bytes());
        sig.extend_from_slice(&total.to_be_bytes());
        sig.extend_from_slice(&1u32.to_be_bytes()); // count = 1
        sig.extend_from_slice(&CSSLOT_CODEDIRECTORY.to_be_bytes());
        sig.extend_from_slice(&cd_off.to_be_bytes());
        sig.extend_from_slice(cd);

        let mut bin = vec![0u8; 0x100 + sig.len()];
        put_u32(&mut bin, 0, MH_MAGIC_64);
        put_u32(&mut bin, 4, CPU_TYPE_X86_64);
        put_u32(&mut bin, 12, MH_EXECUTE);
        put_u32(&mut bin, 16, 1); // ncmds
        put_u32(&mut bin, 20, 16); // sizeofcmds
        put_u32(&mut bin, 32, LC_CODE_SIGNATURE);
        put_u32(&mut bin, 36, 16);
        put_u32(&mut bin, 40, 0x100);
        put_u32(&mut bin, 44, sig.len() as u32);
        bin[0x100..].copy_from_slice(&sig);
        bin
    }

    #[test]
    fn extracts_sha256_cdhash_and_builds_sorted_dt_trust_cache() {
        let mut cd = vec![0u8; 48];
        cd[0..4].copy_from_slice(&CSMAGIC_CODEDIRECTORY.to_be_bytes());
        cd[4..8].copy_from_slice(&(48u32).to_be_bytes());
        cd[37] = CS_HASHTYPE_SHA256;
        let bin = signed_macho_with_cd(&cd);
        let got = extract_macho_cdhash(&bin, "agent").unwrap();
        let expected = Sha256::digest(&cd);
        assert_eq!(&got[..], &expected[..20]);

        let e_hi = TrustCacheEntry {
            cdhash: [0xbb; 20],
            hash_type: CS_HASHTYPE_SHA256,
            flags: 0,
        };
        let e_lo = TrustCacheEntry {
            cdhash: [0x11; 20],
            hash_type: CS_HASHTYPE_SHA256,
            flags: 0,
        };
        let seg = build_dt_segment(&[e_hi, e_lo, e_hi]);
        assert_eq!(u32_at(&seg, 0), 1); // num_caches
        assert_eq!(u32_at(&seg, 4), 8); // offset[0]
        assert_eq!(u32_at(&seg, 8), 1); // version 1
        assert_eq!(u32_at(&seg, 28), 2); // 2 deduplicated entries
        assert_eq!(&seg[32..52], &[0x11; 20]); // sorted ascending
        assert_eq!(&seg[54..74], &[0xbb; 20]);
    }
}
