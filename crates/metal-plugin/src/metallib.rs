// SPDX-License-Identifier: GPL-2.0-or-later
//! Metallib binary parsing, function bitcode extraction, FNV-1a data keys, and Metal constant sizing.
//! Pure Rust, unit-tested on Linux.

/// Byte size of an `MTLDataType` constant value (matching `xcmConstantBytes`).
pub fn constant_bytes(data_type: u64) -> u64 {
    match data_type {
        3 | 29 | 33 => 4,
        4 | 30 | 34 => 8,
        5 | 31 | 35 => 12,
        6 | 32 | 36 => 16,
        16 | 37 | 41 | 121 => 2,
        17 | 38 | 42 | 122 => 4,
        18 | 39 | 43 | 123 => 6,
        19 | 40 | 44 | 124 => 8,
        45 | 49 | 53 => 1,
        46 | 50 | 54 => 2,
        47 | 51 | 55 => 3,
        48 | 52 | 56 => 4,
        81 | 85 => 8,
        82 | 86 => 16,
        83 | 87 => 24,
        84 | 88 => 32,
        _ => 0,
    }
}

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(b))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

fn read_u64_le(buf: &[u8], off: usize) -> Option<u64> {
    let b: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
    Some(u64::from_le_bytes(b))
}

fn cstr_slice(v: &[u8]) -> &str {
    let len = v.iter().position(|&b| b == 0).unwrap_or(v.len());
    std::str::from_utf8(&v[..len]).unwrap_or("")
}

/// Iterate over entries in an `MTLB` metallib buffer.
/// Calls `visit(name, fn_type)` for each entry; stops early if `visit` returns `false`.
pub fn for_each_metallib_entry<F>(file: &[u8], mut visit: F) -> bool
where
    F: FnMut(&str, i32) -> bool,
{
    if file.len() < 88 || &file[..4] != b"MTLB" {
        return false;
    }
    let Some(list_at_u64) = read_u64_le(file, 24) else {
        return false;
    };
    let list_at = list_at_u64 as usize;
    if list_at > file.len().saturating_sub(4) {
        return false;
    }
    let Some(count) = read_u32_le(file, list_at) else {
        return false;
    };
    let mut at = list_at + 4;
    for _ in 0..count {
        if at > file.len().saturating_sub(4) {
            return false;
        }
        let Some(size_u32) = read_u32_le(file, at) else {
            return false;
        };
        let size = size_u32 as usize;
        if size < 8 || size > file.len() - at {
            return false;
        }
        let end = at + size;
        let mut entry = "";
        let mut ftype: i32 = -1;
        let mut t = at + 4;
        while t + 4 <= end && &file[t..t + 4] != b"ENDT" {
            if t + 6 > end {
                return false;
            }
            let Some(n_u16) = read_u16_le(file, t + 4) else {
                return false;
            };
            let n = n_u16 as usize;
            if n > end - (t + 6) {
                return false;
            }
            let v = &file[t + 6..t + 6 + n];
            if &file[t..t + 4] == b"NAME" {
                entry = cstr_slice(v);
            } else if &file[t..t + 4] == b"TYPE" && !v.is_empty() {
                ftype = v[0] as i32;
            }
            t += 6 + n;
        }
        if !visit(entry, ftype) {
            return true;
        }
        at = end;
    }
    true
}

/// True if this metallib has `file_type == 1` (CoreImage / dynamic kernel library) and contains a type-5 entry `wanted`.
pub fn is_ci_kernel_function(file: &[u8], wanted: &str) -> bool {
    if file.len() < 88 || file[10] != 1 {
        return false;
    }
    let mut found = false;
    for_each_metallib_entry(file, |entry, ftype| {
        if entry != wanted {
            return true;
        }
        if ftype == 5 {
            found = true;
        }
        false
    });
    found
}

/// Extract raw LLVM bitcode slice for `wanted` from an `MTLB` metallib buffer.
pub fn extract_function_bitcode<'a>(file: &'a [u8], wanted: &str) -> Option<&'a [u8]> {
    if file.len() < 88 || &file[..4] != b"MTLB" {
        return None;
    }
    let list_at = read_u64_le(file, 24)? as usize;
    let bitcode_at = read_u64_le(file, 72)? as usize;
    let bitcode_size = read_u64_le(file, 80)? as usize;
    if list_at > file.len().saturating_sub(4) || bitcode_at > file.len() || bitcode_size > file.len() - bitcode_at {
        return None;
    }
    let count = read_u32_le(file, list_at)?;
    let mut at = list_at + 4;
    for _ in 0..count {
        if at > file.len().saturating_sub(4) {
            return None;
        }
        let size = read_u32_le(file, at)? as usize;
        if size < 8 || size > file.len() - at {
            return None;
        }
        let end = at + size;
        let mut name = "";
        let mut bytes: u64 = 0;
        let mut offset: u64 = 0;
        let mut sized = false;
        let mut placed = false;
        let mut t = at + 4;
        while t + 4 <= end && &file[t..t + 4] != b"ENDT" {
            if t + 6 > end {
                return None;
            }
            let n = read_u16_le(file, t + 4)? as usize;
            if n > end - (t + 6) {
                return None;
            }
            let v = &file[t + 6..t + 6 + n];
            if &file[t..t + 4] == b"NAME" {
                name = cstr_slice(v);
            } else if &file[t..t + 4] == b"MDSZ" && n >= 8 {
                bytes = read_u64_le(v, 0)?;
                sized = true;
            } else if &file[t..t + 4] == b"OFFT" && n >= 24 {
                offset = read_u64_le(v, 16)?;
                placed = true;
            }
            t += 6 + n;
        }
        if name == wanted {
            if !sized || !placed || offset as usize > bitcode_size || bytes as usize > bitcode_size - offset as usize {
                return None;
            }
            let start = bitcode_at + offset as usize;
            return Some(&file[start..start + bytes as usize]);
        }
        at = end;
    }
    None
}

/// Length + FNV-1a 64-bit hash key used to share missing-function caches across libraries built from the same metallib.
pub fn fnv1a_data_key(data: &[u8]) -> String {
    if data.is_empty() {
        return String::new();
    }
    let mut h: u64 = 1_469_598_103_934_665_603;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(1_099_511_628_211);
    }
    format!("{}:{h:016x}", data.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_metallib(file_type: u8, name: &str, ftype: u8, bitcode: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; 88];
        buf[0..4].copy_from_slice(b"MTLB");
        buf[10] = file_type;
        let list_at = 88u64;
        buf[24..32].copy_from_slice(&list_at.to_le_bytes());

        // Build one function entry
        let mut entry = Vec::new();
        entry.extend_from_slice(&0u32.to_le_bytes()); // placeholder for size
                                                      // NAME
        entry.extend_from_slice(b"NAME");
        let name_bytes = format!("{name}\0");
        entry.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        entry.extend_from_slice(name_bytes.as_bytes());
        // TYPE
        entry.extend_from_slice(b"TYPE");
        entry.extend_from_slice(&1u16.to_le_bytes());
        entry.push(ftype);
        // MDSZ
        entry.extend_from_slice(b"MDSZ");
        entry.extend_from_slice(&8u16.to_le_bytes());
        entry.extend_from_slice(&(bitcode.len() as u64).to_le_bytes());
        // OFFT (24 bytes; offset at +16 = 0)
        entry.extend_from_slice(b"OFFT");
        entry.extend_from_slice(&24u16.to_le_bytes());
        entry.extend_from_slice(&[0u8; 24]);
        // ENDT
        entry.extend_from_slice(b"ENDT");
        let entry_len = entry.len() as u32;
        entry[0..4].copy_from_slice(&entry_len.to_le_bytes());

        // Count = 1
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&entry);

        let bc_at = buf.len() as u64;
        let bc_sz = bitcode.len() as u64;
        buf[72..80].copy_from_slice(&bc_at.to_le_bytes());
        buf[80..88].copy_from_slice(&bc_sz.to_le_bytes());
        buf.extend_from_slice(bitcode);
        buf
    }

    #[test]
    fn parses_entries_and_extracts_bitcode() {
        let bc = b"BC\xc0\xdehello";
        let lib = make_test_metallib(1, "ci_blur", 5, bc);
        let mut seen = Vec::new();
        assert!(for_each_metallib_entry(&lib, |n, t| {
            seen.push((n.to_string(), t));
            true
        }));
        assert_eq!(seen, vec![("ci_blur".to_string(), 5)]);
        assert!(is_ci_kernel_function(&lib, "ci_blur"));
        assert!(!is_ci_kernel_function(&lib, "other"));
        assert_eq!(extract_function_bitcode(&lib, "ci_blur"), Some(bc.as_slice()));
        assert_eq!(extract_function_bitcode(&lib, "missing"), None);
    }

    #[test]
    fn fnv1a_key_and_constant_sizes() {
        assert_eq!(fnv1a_data_key(b""), "");
        assert_eq!(fnv1a_data_key(b"MTLB"), "4:e82d2f13652da6c0");
        assert_eq!(constant_bytes(3), 4);
        assert_eq!(constant_bytes(53), 1);
        assert_eq!(constant_bytes(84), 32);
        assert_eq!(constant_bytes(999), 0);
    }
}
