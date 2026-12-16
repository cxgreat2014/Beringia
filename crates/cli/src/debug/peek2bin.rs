// SPDX-License-Identifier: GPL-2.0-only
//! `beringia debug peek2bin OUT < LOG` (was tools/debug/peek2bin.py): the "BERINGIA peek:" lines of a kernel log
//! (beringia_xnu.ko dump=peek:PID:ADDR:LEN) as one binary file, and its base address printed, e.g. to disassemble a
//! process's mapped memory at the addresses it runs at:
//!
//! ```text
//! dmesg | beringia debug peek2bin out.bin
//! objdump -D -b binary -m i386:x86-64 --adjust-vma=BASE out.bin
//! ```
//!
//! A line is "BERINGIA peek: 0xADDR" and 8-byte words as 16 hex digits, "-" for one that was not mapped (0xcc bytes).
//! Blocks need not be contiguous: a gap is filled with 0xcc (and said on stderr); a block below the end of the one
//! before stops it.
use std::io::Write;
use std::sync::LazyLock;

use beringia_perf::py;
use regex::Regex;

/// The largest gap filled (1 GiB): a larger one is a wrong address, not memory to keep.
const GAP_MAX: u128 = 1 << 30;

/// (base, bytes) of the peeks in `text`; Err is what stops it. Each gap is told to `gap`.
pub fn assemble(text: &str, gap: &mut dyn FnMut(String)) -> Result<(u128, Vec<u8>), String> {
    static PEEK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"BERINGIA peek: (0x[0-9a-f]+)((?: (?:[0-9a-f]{16}|-))+)[\s\x1c-\x1f]*\z").unwrap()
    });
    let mut base: Option<u128> = None;
    let mut data: Vec<u8> = Vec::new();
    for line in py::lines_keep(text) {
        let Some(m) = PEEK.captures(line) else { continue };
        let digits = m[1][2..].trim_start_matches('0');
        let addr = u128::from_str_radix(if digits.is_empty() { "0" } else { digits }, 16)
            .map_err(|_| format!("address {} is too large", &m[1]))?;
        let b = *base.get_or_insert(addr);
        let end = b + data.len() as u128;
        if addr < end {
            return Err(format!("block at {addr:#x} overlaps the previous one"));
        }
        if addr != end {
            if addr - end > GAP_MAX {
                return Err(format!("a gap of {} bytes before {addr:#x}", addr - end));
            }
            gap(format!("gap {end:#x}-{addr:#x} filled with 0xcc"));
            data.resize(data.len() + (addr - end) as usize, 0xcc);
        }
        for w in m[2].split_whitespace() {
            if w == "-" {
                data.extend_from_slice(&[0xcc; 8]);
            } else {
                data.extend_from_slice(&u64::from_str_radix(w, 16).unwrap().to_le_bytes());
            }
        }
    }
    base.map(|b| (b, data))
        .ok_or_else(|| "no BERINGIA peek lines".to_string())
}

/// `beringia debug peek2bin OUT` on `input` (the log's bytes). As the script took sys.argv[1], arguments after OUT
/// are not looked at.
pub fn main(args: &[String], input: &[u8], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let Some(path) = args.first() else {
        let _ = writeln!(err, "peek2bin: usage: beringia debug peek2bin OUT < LOG");
        return 1;
    };
    // stdin is read as Python reads it on POSIX: split at \n alone, \r kept
    let text = match py::utf8(input) {
        Ok(t) => t,
        Err(e) => {
            let _ = writeln!(err, "peek2bin: {e}");
            return 1;
        }
    };
    let mut say = |line: String| {
        let _ = writeln!(err, "{line}");
    };
    let (base, data) = match assemble(text, &mut say) {
        Ok(x) => x,
        Err(e) => {
            let _ = writeln!(err, "{e}");
            return 1;
        }
    };
    if let Err(e) = std::fs::write(path, &data) {
        let _ = writeln!(err, "peek2bin: {}", py::os_error(&e, path));
        return 1;
    }
    let _ = writeln!(out, "{base:#x} {}", data.len());
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_words_and_gaps() {
        let log = "x\n[ 1.0] BERINGIA peek: 0x1000 0102030405060708 -\n\
                   noise BERINGIA peek: 0x1018 1112131415161718  \n";
        let mut gaps = Vec::new();
        let (base, data) = assemble(log, &mut |g| gaps.push(g)).unwrap();
        assert_eq!(base, 0x1000);
        assert_eq!(&data[..8], &[8, 7, 6, 5, 4, 3, 2, 1]);
        assert_eq!(&data[8..24], &[0xcc; 16]);
        assert_eq!(&data[24..], &[0x18, 0x17, 0x16, 0x15, 0x14, 0x13, 0x12, 0x11]);
        assert_eq!(gaps, ["gap 0x1010-0x1018 filled with 0xcc"]);
    }

    #[test]
    fn overlap_none_and_the_file() {
        let mut no = |_| {};
        assert_eq!(
            assemble("BERINGIA peek: 0x10 0000000000000000\nBERINGIA peek: 0x08 -\n", &mut no).unwrap_err(),
            "block at 0x8 overlaps the previous one"
        );
        assert_eq!(assemble("nothing\n", &mut no).unwrap_err(), "no BERINGIA peek lines");
        // a word not 16 digits is not a peek line
        assert!(assemble("BERINGIA peek: 0x10 00\n", &mut no).is_err());
        let p = std::env::temp_dir().join(format!("beringia-peek-{}", std::process::id()));
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let args = [p.to_str().unwrap().to_string(), "ignored".to_string()];
        assert_eq!(
            main(&args, b"BERINGIA peek: 0x20 00000000000000ff\r\n", &mut out, &mut err),
            0
        );
        assert_eq!(String::from_utf8(out).unwrap(), "0x20 8\n");
        assert_eq!(std::fs::read(&p).unwrap(), [0xff, 0, 0, 0, 0, 0, 0, 0]);
        let _ = std::fs::remove_file(&p);
        let mut err = Vec::new();
        assert_eq!(main(&args, b"none\n", &mut Vec::new(), &mut err), 1);
        assert_eq!(String::from_utf8(err).unwrap(), "no BERINGIA peek lines\n");
    }
}
