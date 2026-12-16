// SPDX-License-Identifier: GPL-2.0-only
//! `beringia debug vail-probe --log FILE` (was tools/debug/vail_probe.py): the host's VAIL capability bit from what
//! tools/debug/vail-probe.bt printed.
//!
//! dxgkrnl receives `is_vail_supported` in its internal-adapter-info reply but keeps only the LUIDs, the description
//! and `async_msg_enabled` (drivers/hv/dxgkrnl/dxgvmbus.c), so the bit can only be read by vail-probe.bt while the
//! adapter is recreated (tools/debug/vail-capture.sh). The probe prints the first four raw words of the reply next to
//! the bits it extracted:
//!
//! ```text
//! vail_probe: ret=%d size=%u w0=%08x w1=%08x w2=%08x w3=%08x vail_supported=%d va_backed=%d async_msg=%d hw_sch=%d
//! ```
//!
//! The last such line is taken and the bits are derived again from w3 (struct
//! dxgkvmb_command_getinternaladapterinfo_return, byte 12: bit 2 is_vail_supported, bit 3 hw_sch_enabled, bit 5
//! va_backed_vm, bit 6 async_msg_enabled; checked with pahole against the running kernel's BTF). The status:
//!
//! ```text
//! captured      the reply was read and the printed bits agree with w3
//! failed        the call returned ret < 0: the reply buffer is not valid
//! short         result_size < 16: the reply does not cover w3
//! mismatch      a printed bit disagrees with w3 (the probe's format is wrong)
//! no-raw        only an old-style `vail_supported=` line, without raw words
//! not-captured  no capture at all (the probe did not see the reply)
//! ```
//!
//! Only `captured` yields a value. Printed: VAIL_SUPPORTED=0|1|unknown, VAIL_STATUS=<status>, VAIL_W3=0x%08x|none;
//! exit 0 for captured, 2 for mismatch, 1 otherwise.
use std::io::Write;
use std::sync::LazyLock;

use beringia_perf::py::{self, Int};
use regex::Regex;

static VAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"vail_supported=([01])").unwrap());
static CAPTURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"vail_probe: ret=(?P<ret>-?\d+) size=(?P<size>\d+) w0=(?P<w0>[0-9a-fA-F]+) w1=(?P<w1>[0-9a-fA-F]+) w2=(?P<w2>[0-9a-fA-F]+) w3=(?P<w3>[0-9a-fA-F]+) vail_supported=(?P<vail_supported>\d+) va_backed=(?P<va_backed>\d+) async_msg=(?P<async_msg>\d+) hw_sch=(?P<hw_sch>\d+)",
    )
    .unwrap()
});

/// A printed field -> its bit of w3 (byte 12 of the reply).
const W3_BITS: [(&str, u32); 4] = [("vail_supported", 2), ("va_backed", 5), ("async_msg", 6), ("hw_sch", 3)];
/// The reply's bytes that cover w3.
const MIN_SIZE: i128 = 16;

/// What the probe's output says.
#[derive(Debug, PartialEq, Eq)]
pub struct Decoded {
    pub status: &'static str,
    pub vail_supported: Option<u8>,
    /// w3 as hex digits, lower case, without leading zeros ("0" for none).
    pub w3: Option<String>,
}

/// 0 or 1 from the first vail_supported= in a log, else None (the bit alone, as an old-style line gives it).
#[allow(dead_code)]
pub fn extract(text: &str) -> Option<u8> {
    VAIL.captures(text).map(|c| u8::from(&c[1] == "1"))
}

fn int(s: &str) -> Int {
    py::parse_int(s, false)
}

/// The probe's output decoded (the module's description).
pub fn decode(text: &str) -> Decoded {
    let none = |status| Decoded {
        status,
        vail_supported: None,
        w3: None,
    };
    let Some(last) = CAPTURE.captures_iter(text).last() else {
        return none(if VAIL.is_match(text) { "no-raw" } else { "not-captured" });
    };
    let negative = match int(&last["ret"]) {
        Int::Ok(v) => v < 0,
        _ => last["ret"].starts_with('-'),
    };
    if negative {
        return none("failed");
    }
    if matches!(int(&last["size"]), Int::Ok(v) if v < MIN_SIZE) {
        return none("short");
    }
    let digits = last["w3"].trim_start_matches('0').to_ascii_lowercase();
    let w3 = if digits.is_empty() { "0".to_string() } else { digits };
    // the bits wanted are all in the lowest byte
    let low = u8::from_str_radix(&w3[w3.len().saturating_sub(2)..], 16).unwrap_or(0);
    for (name, bit) in W3_BITS {
        if int(&last[name]) != Int::Ok(((low >> bit) & 1) as i128) {
            return Decoded {
                status: "mismatch",
                vail_supported: None,
                w3: Some(w3),
            };
        }
    }
    Decoded {
        status: "captured",
        vail_supported: Some((low >> 2) & 1),
        w3: Some(w3),
    }
}

/// `beringia debug vail-probe --log FILE`.
pub fn main(log: &str, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let text = match std::fs::read(log) {
        Ok(b) => py::newlines(&String::from_utf8_lossy(&b)),
        Err(e) => {
            let _ = writeln!(err, "vail-probe: {}", py::os_error(&e, &py::pathlib(log)));
            return 1;
        }
    };
    let d = decode(&text);
    let value = d.vail_supported.map_or("unknown".to_string(), |v| v.to_string());
    let _ = writeln!(out, "VAIL_SUPPORTED={value}");
    let _ = writeln!(out, "VAIL_STATUS={}", d.status);
    let _ = writeln!(
        out,
        "VAIL_W3={}",
        d.w3.map_or("none".to_string(), |w| format!("0x{w:0>8}"))
    );
    match d.status {
        "captured" => 0,
        "mismatch" => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // was tests/tools/test_vail_probe.py; w0=00000c03 is an arbitrary fixture value, not evidence
    fn cap(size: u32, w3: &str, bits: [u8; 4]) -> String {
        format!(
            "vail_probe: ret=0 size={size} w0=00000c03 w1=00000000 w2=00000000 w3={w3} vail_supported={} va_backed={} \
             async_msg={} hw_sch={}\n",
            bits[0], bits[1], bits[2], bits[3]
        )
    }

    fn status(d: &Decoded) -> (&str, Option<u8>) {
        (d.status, d.vail_supported)
    }

    #[test]
    fn extract_takes_the_first_bit() {
        assert_eq!(extract("dxgkrnl: vail_supported=0 va_backed=1\n"), Some(0));
        assert_eq!(extract("vail_supported=1\n"), Some(1));
        assert_eq!(extract("whatever\n"), None);
    }

    #[test]
    fn decode_from_raw_word() {
        // w3=0x64: bits 2, 5, 6
        let d = decode(&format!(
            "vail_probe: armed\n{}vail_probe: done=1\n",
            cap(1028, "00000064", [1, 1, 1, 0])
        ));
        assert_eq!(
            (d.status, d.vail_supported, d.w3.as_deref()),
            ("captured", Some(1), Some("64"))
        );
    }

    #[test]
    fn zero_bit() {
        // w3=0x68: bits 3, 5, 6
        assert_eq!(
            status(&decode(&cap(1028, "00000068", [0, 1, 1, 1]))),
            ("captured", Some(0))
        );
    }

    #[test]
    fn mismatch_flagged() {
        assert_eq!(decode(&cap(1028, "00000060", [1, 1, 1, 0])).status, "mismatch");
    }

    #[test]
    fn failed_call() {
        let d = decode(&cap(1028, "00000064", [1, 1, 1, 0]).replace("ret=0", "ret=-22"));
        assert_eq!(status(&d), ("failed", None));
    }

    #[test]
    fn short_result() {
        assert_eq!(decode(&cap(12, "00000064", [1, 1, 1, 0])).status, "short");
    }

    #[test]
    fn not_captured() {
        assert_eq!(
            status(&decode("vail_probe: armed\nvail_probe: done=0\n")),
            ("not-captured", None)
        );
    }

    #[test]
    fn legacy_line_is_not_evidence() {
        // the b4 doc's line, no raw words
        let d = decode("vail_probe: vail_supported=0 va_backed=1 async_msg=1 hw_sch=1\n");
        assert_eq!(status(&d), ("no-raw", None));
    }

    #[test]
    fn the_last_capture_counts_and_numbers_are_numbers() {
        let two = format!(
            "{}{}",
            cap(1028, "00000060", [1, 1, 1, 0]),
            cap(1028, "00000064", [1, 1, 1, 0])
        );
        assert_eq!(decode(&two).status, "captured");
        // "01" is 1, as int() reads it; -0 is not below 0; a long w3 keeps its low byte
        assert_eq!(
            decode(&cap(1028, "00000064", [1, 1, 1, 0]).replace("hw_sch=0", "hw_sch=00")).status,
            "captured"
        );
        assert_eq!(
            decode(&cap(1028, "00000064", [1, 1, 1, 0]).replace("ret=0", "ret=-0")).status,
            "captured"
        );
        let d = decode(&cap(1028, "1000000000000000000000000000000064", [1, 1, 1, 0]));
        assert_eq!(d.status, "captured");
        assert_eq!(d.w3.as_deref(), Some("1000000000000000000000000000000064"));
    }

    #[test]
    fn exit_status_and_output() {
        let cases = [
            (
                cap(1028, "00000064", [1, 1, 1, 0]),
                0,
                "VAIL_SUPPORTED=1\nVAIL_STATUS=captured\nVAIL_W3=0x00000064\n",
            ),
            (
                cap(1028, "00000060", [1, 1, 1, 0]),
                2,
                "VAIL_SUPPORTED=unknown\nVAIL_STATUS=mismatch\nVAIL_W3=0x00000060\n",
            ),
            (
                "vail_probe: armed\nvail_probe: done=0\n".to_string(),
                1,
                "VAIL_SUPPORTED=unknown\nVAIL_STATUS=not-captured\nVAIL_W3=none\n",
            ),
        ];
        let log = std::env::temp_dir().join(format!("beringia-vail-{}", std::process::id()));
        for (text, code, printed) in cases {
            std::fs::write(&log, text).unwrap();
            let mut out = Vec::new();
            assert_eq!(main(log.to_str().unwrap(), &mut out, &mut Vec::new()), code);
            assert_eq!(String::from_utf8(out).unwrap(), printed);
        }
        let _ = std::fs::remove_file(&log);
        let mut err = Vec::new();
        assert_eq!(main("/nonexistent/log", &mut Vec::new(), &mut err), 1);
        assert!(String::from_utf8(err).unwrap().contains("[Errno 2]"));
    }
}
