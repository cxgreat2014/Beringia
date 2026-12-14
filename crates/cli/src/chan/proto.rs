// SPDX-License-Identifier: GPL-2.0-only
//! Frames: a 12-byte header (u16 magic, u8 type, u8 flags, u32 session, u32 payload length, little-endian) and up to
//! BCH_MAX_PAYLOAD bytes (native/include/beringia/chan.h, through crates/abi).
use beringia_abi as abi;

pub const MAGIC: u16 = abi::BCH_MAGIC as u16;
pub const VERSION: u32 = abi::BCH_VERSION;
pub const HDR: usize = abi::BCH_HDR as usize;
pub const MAX_PAYLOAD: usize = abi::BCH_MAX_PAYLOAD as usize;
pub const HELLO_REPLY: u32 = abi::BCH_HELLO_REPLY;
pub const WINDOW_DEFAULT: u32 = abi::BCH_WINDOW_DEFAULT;

pub const HELLO: u8 = abi::bch_type_BCH_HELLO as u8;
pub const OPEN: u8 = abi::bch_type_BCH_OPEN as u8;
pub const OPENED: u8 = abi::bch_type_BCH_OPENED as u8;
pub const DATA: u8 = abi::bch_type_BCH_DATA as u8;
pub const EOF: u8 = abi::bch_type_BCH_EOF as u8;
pub const WINDOW: u8 = abi::bch_type_BCH_WINDOW as u8;
pub const SIGNAL: u8 = abi::bch_type_BCH_SIGNAL as u8;
pub const RESIZE: u8 = abi::bch_type_BCH_RESIZE as u8;
pub const EXIT: u8 = abi::bch_type_BCH_EXIT as u8;
pub const CLOSE: u8 = abi::bch_type_BCH_CLOSE as u8;

pub const STDIN: u8 = abi::bch_stream_BCH_STDIN as u8;
pub const STDERR: u8 = abi::bch_stream_BCH_STDERR as u8;

pub const T_ARG: u8 = abi::bch_tag_BCH_T_ARG as u8;
pub const T_ENV: u8 = abi::bch_tag_BCH_T_ENV as u8;
pub const T_USER: u8 = abi::bch_tag_BCH_T_USER as u8;
pub const T_CWD: u8 = abi::bch_tag_BCH_T_CWD as u8;
pub const T_PTY: u8 = abi::bch_tag_BCH_T_PTY as u8;
pub const T_WINDOW: u8 = abi::bch_tag_BCH_T_WINDOW as u8;

pub const EXITED: u8 = abi::bch_how_BCH_EXITED as u8;
pub const SIGNALED: u8 = abi::bch_how_BCH_SIGNALED as u8;
pub const FAILED: u8 = abi::bch_how_BCH_FAILED as u8;

/// One frame: type, flags, session, payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub flags: u8,
    pub sid: u32,
    pub payload: Vec<u8>,
}

pub fn frame(kind: u8, sid: u32, payload: &[u8], flags: u8) -> Vec<u8> {
    let mut v = Vec::with_capacity(HDR + payload.len());
    v.extend_from_slice(&MAGIC.to_le_bytes());
    v.push(kind);
    v.push(flags);
    v.extend_from_slice(&sid.to_le_bytes());
    v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    v.extend_from_slice(payload);
    v
}

/// HELLO: u32 version, u32 flags (HELLO_REPLY: answer me), text.
pub fn hello(want_reply: bool, text: &str) -> Vec<u8> {
    let mut p = VERSION.to_le_bytes().to_vec();
    p.extend_from_slice(&(if want_reply { HELLO_REPLY } else { 0 }).to_le_bytes());
    p.extend_from_slice(text.as_bytes());
    frame(HELLO, 0, &p, 0)
}

/// EXIT: u8 how, 3 pad, i32 code, text.
pub fn exit(sid: u32, how: u8, code: i32, text: &str) -> Vec<u8> {
    let mut p = vec![how, 0, 0, 0];
    p.extend_from_slice(&code.to_le_bytes());
    p.extend_from_slice(text.as_bytes());
    frame(EXIT, sid, &p, 0)
}

/// One of OPEN's fields: u8 tag, u32 length, the bytes.
pub fn field(tag: u8, data: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    v.extend_from_slice(&(data.len() as u32).to_le_bytes());
    v.extend_from_slice(data);
    v
}

pub fn u32_at(b: &[u8], off: usize) -> u32 {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .unwrap_or(0)
}

/// Frames out of a byte stream.
#[derive(Default)]
pub struct Parser {
    buf: Vec<u8>,
}

impl Parser {
    pub fn feed(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// The whole frames so far; a header with another magic or a payload over the limit loses the framing.
    pub fn frames(&mut self) -> Result<Vec<Frame>, String> {
        let (mut out, mut off) = (Vec::new(), 0);
        let b = &self.buf;
        while b.len() - off >= HDR {
            let magic = u16::from_le_bytes([b[off], b[off + 1]]);
            let n = u32_at(b, off + 8) as usize;
            if magic != MAGIC || n > MAX_PAYLOAD {
                let hex: String = b[off..off + HDR].iter().map(|x| format!("{x:02x}")).collect();
                return Err(format!("bad frame header {hex}"));
            }
            if b.len() - off - HDR < n {
                break;
            }
            out.push(Frame {
                kind: b[off + 2],
                flags: b[off + 3],
                sid: u32_at(b, off + 4),
                payload: b[off + HDR..off + HDR + n].to_vec(),
            });
            off += HDR + n;
        }
        self.buf.drain(..off);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_in_pieces() {
        let mut bytes = hello(true, "x");
        bytes.extend(frame(DATA, 7, b"abc", STDERR));
        bytes.extend(exit(7, EXITED, 3, ""));
        let mut p = Parser::default();
        let mut got = Vec::new();
        for chunk in bytes.chunks(5) {
            p.feed(chunk);
            got.extend(p.frames().unwrap());
        }
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].kind, HELLO);
        assert_eq!(u32_at(&got[0].payload, 4), HELLO_REPLY);
        assert_eq!(
            got[1],
            Frame {
                kind: DATA,
                flags: STDERR,
                sid: 7,
                payload: b"abc".to_vec()
            }
        );
        assert_eq!(got[2].payload[..8], [EXITED, 0, 0, 0, 3, 0, 0, 0]);
    }

    #[test]
    fn a_bad_header_loses_the_framing() {
        let mut p = Parser::default();
        p.feed(&[0u8; 12]);
        assert!(p.frames().unwrap_err().starts_with("bad frame header 0000"));
        let mut p = Parser::default();
        let mut f = frame(DATA, 1, b"", 0);
        f[8..12].copy_from_slice(&(MAX_PAYLOAD as u32 + 1).to_le_bytes());
        p.feed(&f);
        assert!(p.frames().is_err());
    }
}
