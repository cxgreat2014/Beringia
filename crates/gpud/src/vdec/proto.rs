// SPDX-License-Identifier: GPL-2.0-or-later
//! Apple `VideoToolboxParavirtualization` (`'vtpv'`) Atom TLV wire protocol parser & builder.
//!
//! Verified empirically against macOS 26.7.5 (x86_64) `VideoToolbox.framework`:
//! - Header atom (48 bytes): `[u32_be 48]["vtpv"][u32_be msg_type][u32_be flags][uuid: 16B][u64_be reply_id][u64_be 0]`
//! - Parameter atoms: `[u32_be size]["para"][u32_be key][u32_be type_tag][payload...]`
//!   where `type_tag` is one of `=u32`, `=s32`, `=s64`, `=pls` (bplist00), `=dat`, `=uui`, `=ui+`, `=fds`, `=sbf`, `=wxh`, `=tim`.
//! - Flags: `1` = guest request expecting reply, `2` = host request expecting reply, `4` = host reply, `8` = guest reply.

use plist::Value as PlistValue;
use std::io::Cursor;

pub const VTPV_MAGIC: u32 = u32::from_be_bytes(*b"vtpv");
pub const PARA_MAGIC: u32 = u32::from_be_bytes(*b"para");
pub const VTPV_HEADER_LEN: usize = 48;

pub const FLAG_GUEST_REQ: u32 = 1;
pub const FLAG_HOST_REQ: u32 = 2;
pub const FLAG_HOST_REPLY: u32 = 4;
pub const FLAG_GUEST_REPLY: u32 = 8;

pub const TYPE_U32: [u8; 4] = *b"=u32";
pub const TYPE_S32: [u8; 4] = *b"=s32";
pub const TYPE_S64: [u8; 4] = *b"=s64";
pub const TYPE_PLS: [u8; 4] = *b"=pls";
pub const TYPE_DAT: [u8; 4] = *b"=dat";
pub const TYPE_UUI: [u8; 4] = *b"=uui";
pub const TYPE_FDS: [u8; 4] = *b"=fds";
pub const TYPE_SBF: [u8; 4] = *b"=sbf";

#[derive(Clone, Debug)]
pub struct VtpvParam {
    pub key: [u8; 4],
    pub ty: [u8; 4],
    pub data: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct VtpvMsg {
    pub msg_type: [u8; 4],
    pub flags: u32,
    pub uuid: [u8; 16],
    pub reply_id: u64,
    pub params: Vec<VtpvParam>,
}

impl VtpvMsg {
    pub fn parse(raw: &[u8]) -> Result<Self, String> {
        if raw.len() < VTPV_HEADER_LEN {
            return Err(format!("vtpv message too short ({} bytes)", raw.len()));
        }
        let hdr_sz = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
        let magic = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]);
        if magic != VTPV_MAGIC || hdr_sz < VTPV_HEADER_LEN || hdr_sz > raw.len() {
            return Err(format!(
                "invalid vtpv header: magic={magic:#x} hdr_sz={hdr_sz} len={}",
                raw.len()
            ));
        }
        let msg_type = [raw[8], raw[9], raw[10], raw[11]];
        let flags = u32::from_be_bytes([raw[12], raw[13], raw[14], raw[15]]);
        let mut uuid = [0u8; 16];
        uuid.copy_from_slice(&raw[16..32]);
        let reply_id = u64::from_be_bytes(raw[32..40].try_into().unwrap());

        let mut params = Vec::new();
        let mut pos = hdr_sz;
        while pos + 8 <= raw.len() {
            let mut sz = u32::from_be_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]) as usize;
            let tag = u32::from_be_bytes([raw[pos + 4], raw[pos + 5], raw[pos + 6], raw[pos + 7]]);
            let mut body_start = pos + 8;
            if sz == 1 {
                if pos + 16 > raw.len() {
                    break;
                }
                sz = u64::from_be_bytes(raw[pos + 8..pos + 16].try_into().unwrap()) as usize;
                body_start = pos + 16;
            }
            if sz < (body_start - pos) || pos + sz > raw.len() {
                break;
            }
            if tag == PARA_MAGIC && pos + sz >= body_start + 8 {
                let key = [
                    raw[body_start],
                    raw[body_start + 1],
                    raw[body_start + 2],
                    raw[body_start + 3],
                ];
                let ty = [
                    raw[body_start + 4],
                    raw[body_start + 5],
                    raw[body_start + 6],
                    raw[body_start + 7],
                ];
                let data = raw[body_start + 8..pos + sz].to_vec();
                params.push(VtpvParam { key, ty, data });
            }
            pos += sz;
        }

        Ok(Self {
            msg_type,
            flags,
            uuid,
            reply_id,
            params,
        })
    }

    pub fn param(&self, key: &[u8; 4]) -> Option<&VtpvParam> {
        self.params.iter().find(|p| &p.key == key)
    }

    pub fn get_u32(&self, key: &[u8; 4]) -> Option<u32> {
        let p = self.param(key)?;
        if p.data.len() >= 4 {
            Some(u32::from_be_bytes(p.data[..4].try_into().unwrap()))
        } else {
            None
        }
    }

    pub fn get_s32(&self, key: &[u8; 4]) -> Option<i32> {
        let p = self.param(key)?;
        if p.data.len() >= 4 {
            Some(i32::from_be_bytes(p.data[..4].try_into().unwrap()))
        } else {
            None
        }
    }

    pub fn get_s64(&self, key: &[u8; 4]) -> Option<i64> {
        let p = self.param(key)?;
        if p.data.len() >= 8 {
            Some(i64::from_be_bytes(p.data[..8].try_into().unwrap()))
        } else {
            None
        }
    }

    pub fn get_uuid(&self, key: &[u8; 4]) -> Option<[u8; 16]> {
        let p = self.param(key)?;
        if p.data.len() >= 16 {
            let mut u = [0u8; 16];
            u.copy_from_slice(&p.data[..16]);
            Some(u)
        } else {
            None
        }
    }

    pub fn get_plist(&self, key: &[u8; 4]) -> Option<PlistValue> {
        let p = self.param(key)?;
        PlistValue::from_reader(Cursor::new(&p.data)).ok()
    }

    pub fn is_guest_reply(&self) -> bool {
        (self.flags & (FLAG_HOST_REPLY | FLAG_GUEST_REPLY)) != 0
    }
}

/// Builder for host-to-guest `'vtpv'` messages and replies.
pub struct VtpvBuilder {
    buf: Vec<u8>,
}

impl VtpvBuilder {
    pub fn new(msg_type: [u8; 4], flags: u32, uuid: [u8; 16], reply_id: u64) -> Self {
        let mut buf = Vec::with_capacity(256);
        buf.extend_from_slice(&(VTPV_HEADER_LEN as u32).to_be_bytes());
        buf.extend_from_slice(&VTPV_MAGIC.to_be_bytes());
        buf.extend_from_slice(&msg_type);
        buf.extend_from_slice(&flags.to_be_bytes());
        buf.extend_from_slice(&uuid);
        buf.extend_from_slice(&reply_id.to_be_bytes());
        buf.extend_from_slice(&0u64.to_be_bytes());
        Self { buf }
    }

    pub fn reply_to(req: &VtpvMsg) -> Self {
        Self::new(req.msg_type, FLAG_HOST_REPLY, req.uuid, req.reply_id)
    }

    fn push_param(&mut self, key: [u8; 4], ty: [u8; 4], data: &[u8]) {
        let total = 16usize + data.len();
        if total <= u32::MAX as usize {
            self.buf.extend_from_slice(&(total as u32).to_be_bytes());
            self.buf.extend_from_slice(&PARA_MAGIC.to_be_bytes());
        } else {
            self.buf.extend_from_slice(&1u32.to_be_bytes());
            self.buf.extend_from_slice(&PARA_MAGIC.to_be_bytes());
            self.buf.extend_from_slice(&((total + 8) as u64).to_be_bytes());
        }
        self.buf.extend_from_slice(&key);
        self.buf.extend_from_slice(&ty);
        self.buf.extend_from_slice(data);
    }

    pub fn u32(mut self, key: [u8; 4], v: u32) -> Self {
        self.push_param(key, TYPE_U32, &v.to_be_bytes());
        self
    }

    pub fn s32(mut self, key: [u8; 4], v: i32) -> Self {
        self.push_param(key, TYPE_S32, &v.to_be_bytes());
        self
    }

    pub fn s64(mut self, key: [u8; 4], v: i64) -> Self {
        self.push_param(key, TYPE_S64, &v.to_be_bytes());
        self
    }

    pub fn uuid(mut self, key: [u8; 4], v: [u8; 16]) -> Self {
        self.push_param(key, TYPE_UUI, &v);
        self
    }

    pub fn plist(mut self, key: [u8; 4], val: &PlistValue) -> Self {
        let mut bytes = Vec::new();
        if val.to_writer_binary(&mut bytes).is_ok() {
            self.push_param(key, TYPE_PLS, &bytes);
        }
        self
    }

    pub fn finish(self) -> Vec<u8> {
        self.buf
    }
}

/// Parsed video format description extracted from a `'=fds'` parameter.
#[derive(Clone, Debug)]
pub struct VideoFormatDesc {
    pub codec: u32,
    pub width: u32,
    pub height: u32,
    pub avcc: Option<Vec<u8>>,
    pub hvcc: Option<Vec<u8>>,
    pub vpcc: Option<Vec<u8>>,
    pub av1c: Option<Vec<u8>>,
    pub full_range: bool,
    pub is_10bit: bool,
}

/// Parse Apple's serialized `CMFormatDescription` (`'=fds'`).
///
/// Apple serializes `CMFormatDescription` as a binary plist (`bplist00`) or sub-atoms containing a `bplist00`
/// dictionary with `MediaSubType`, `Width`/`Height` (or `Dimensions`), and `Extensions` ->
/// `SampleDescriptionExtensionAtoms` (`avcC`, `hvcC`, `vpcC`, `av1C`).
pub fn parse_format_desc(raw: &[u8], fallback_codec: u32) -> Result<VideoFormatDesc, String> {
    // Locate embedded bplist00 (either at offset 0 or inside a child atom)
    let pl_val = find_embedded_bplist(raw);
    let mut codec = fallback_codec;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut avcc = None;
    let mut hvcc = None;
    let mut vpcc = None;
    let mut av1c = None;
    let mut full_range = false;
    let mut is_10bit = false;

    if let Some(PlistValue::Dictionary(dict)) = pl_val {
        if let Some(sub) = dict.get("MediaSubType").and_then(|v| v.as_unsigned_integer()) {
            codec = sub as u32;
        }
        if let Some(w) = dict.get("Width").and_then(|v| v.as_unsigned_integer()) {
            width = w as u32;
        }
        if let Some(h) = dict.get("Height").and_then(|v| v.as_unsigned_integer()) {
            height = h as u32;
        }
        // Check Extensions dictionary
        let ext = dict.get("Extensions").and_then(|v| v.as_dictionary()).unwrap_or(&dict);
        if let Some(fr) = ext.get("FullRangeVideo").and_then(|v| v.as_boolean()) {
            full_range = fr;
        }
        if let Some(bits) = ext.get("BitsPerComponent").and_then(|v| v.as_unsigned_integer()) {
            if bits >= 10 {
                is_10bit = true;
            }
        }
        if let Some(atoms) = ext
            .get("SampleDescriptionExtensionAtoms")
            .and_then(|v| v.as_dictionary())
        {
            if let Some(d) = atoms.get("avcC").and_then(|v| v.as_data()) {
                avcc = Some(d.to_vec());
            }
            if let Some(d) = atoms.get("hvcC").and_then(|v| v.as_data()) {
                // In hvcC: byte 17 bits [2..0] = bitDepthLumaMinus8
                if d.len() > 17 && (d[17] & 0x07) >= 2 {
                    is_10bit = true;
                }
                hvcc = Some(d.to_vec());
            }
            if let Some(d) = atoms.get("vpcC").and_then(|v| v.as_data()) {
                if d.len() > 6 && ((d[6] >> 4) & 0x0f) >= 10 {
                    is_10bit = true;
                }
                vpcc = Some(d.to_vec());
            }
            if let Some(d) = atoms.get("av1C").and_then(|v| v.as_data()) {
                if d.len() > 2 && (d[2] & 0x40) != 0 {
                    is_10bit = true;
                }
                av1c = Some(d.to_vec());
            }
        }
    }

    // Also scan for raw MP4/QuickTime sub-atoms ('avcC', 'hvcC', 'vpcC', 'av1C', dimensions) if not in bplist
    if avcc.is_none() {
        avcc = find_atom_payload(raw, *b"avcC");
    }
    if hvcc.is_none() {
        hvcc = find_atom_payload(raw, *b"hvcC");
        if let Some(ref d) = hvcc {
            if d.len() > 17 && (d[17] & 0x07) >= 2 {
                is_10bit = true;
            }
        }
    }
    if vpcc.is_none() {
        vpcc = find_atom_payload(raw, *b"vpcC");
    }
    if av1c.is_none() {
        av1c = find_atom_payload(raw, *b"av1C");
    }

    // Extract width/height from QuickTime ImageDescription / stsd header if still 0
    if (width == 0 || height == 0) && raw.len() >= 36 {
        // Check if raw starts with a QuickTime ImageDescription atom or has 'dims'/'wxh ' sub-atom
        if let Some(dims) = find_atom_payload(raw, *b"dims") {
            if dims.len() >= 8 {
                width = u32::from_be_bytes(dims[0..4].try_into().unwrap());
                height = u32::from_be_bytes(dims[4..8].try_into().unwrap());
            }
        }
        if width == 0 || height == 0 {
            // Check raw[0..4] size + raw[4..8] codec 4CC (standard ImageDescription: width u16 @ 32, height u16 @ 34)
            let maybe_codec = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]);
            if matches!(
                &maybe_codec.to_be_bytes(),
                b"avc1" | b"hvc1" | b"hev1" | b"vp09" | b"av01"
            ) {
                codec = maybe_codec;
                width = u16::from_be_bytes([raw[32], raw[33]]) as u32;
                height = u16::from_be_bytes([raw[34], raw[35]]) as u32;
            }
        }
    }

    Ok(VideoFormatDesc {
        codec,
        width,
        height,
        avcc,
        hvcc,
        vpcc,
        av1c,
        full_range,
        is_10bit,
    })
}

/// Extract compressed sample bitstream bytes from a serialized `CMSampleBuffer` (`'=sbf'`).
///
/// Apple's `CoreMedia` serializes a `CMSampleBuffer` inside a `'sbuf'` container atom holding child atoms
/// such as `'opts'`, `'stia'`, `'ssza'`, `'satt'`, `'fdes'`, and the bitstream payload in `'sdat'` / `'mdat'` /
/// `'data'` / `'bbuf'`.
pub fn extract_sample_data(raw: &[u8]) -> Option<&[u8]> {
    extract_sample_data_depth(raw, 0)
}

fn extract_sample_data_depth(raw: &[u8], depth: usize) -> Option<&[u8]> {
    if depth > 4 {
        return None;
    }
    let mut pos = 0usize;
    let mut best_blob: Option<&[u8]> = None;
    while pos + 8 <= raw.len() {
        let mut sz = u32::from_be_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]) as usize;
        let tag = [raw[pos + 4], raw[pos + 5], raw[pos + 6], raw[pos + 7]];
        let mut body = pos + 8;
        if sz == 1 {
            if pos + 16 > raw.len() {
                break;
            }
            sz = u64::from_be_bytes(raw[pos + 8..pos + 16].try_into().unwrap()) as usize;
            body = pos + 16;
        }
        if sz < (body - pos) || pos + sz > raw.len() {
            break;
        }
        let payload = &raw[body..pos + sz];
        if &tag == b"sbuf" {
            if let Some(inner) = extract_sample_data_depth(payload, depth + 1) {
                return Some(inner);
            }
        } else if matches!(&tag, b"sdat" | b"mdat" | b"data" | b"dtab") {
            return Some(payload);
        } else if &tag == b"bbuf" {
            // 'bbuf' may either contain child atoms (e.g. 'data') or be raw bytes
            if let Some(inner) = extract_sample_data_depth(payload, depth + 1) {
                return Some(inner);
            }
            return Some(payload);
        } else if &tag == b"para" && payload.len() >= 8 && &payload[4..8] == b"=dat" {
            let d = &payload[8..];
            if best_blob.is_none_or(|prev| d.len() > prev.len()) {
                best_blob = Some(d);
            }
        }
        pos += sz;
    }
    best_blob
}

/// Summarize child atom `(tag, len)` pairs inside a `'sbuf'` container for diagnostic logging.
pub fn summarize_sbuf_atoms(raw: &[u8]) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let slice = if raw.len() >= 8 && &raw[4..8] == b"sbuf" {
        let sz = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
        if sz >= 8 && sz <= raw.len() {
            &raw[8..sz]
        } else {
            raw
        }
    } else {
        raw
    };
    let mut pos = 0usize;
    while pos + 8 <= slice.len() {
        let mut sz = u32::from_be_bytes([slice[pos], slice[pos + 1], slice[pos + 2], slice[pos + 3]]) as usize;
        let tag = [slice[pos + 4], slice[pos + 5], slice[pos + 6], slice[pos + 7]];
        let mut body = pos + 8;
        if sz == 1 {
            if pos + 16 > slice.len() {
                break;
            }
            sz = u64::from_be_bytes(slice[pos + 8..pos + 16].try_into().unwrap()) as usize;
            body = pos + 16;
        }
        if sz < (body - pos) || pos + sz > slice.len() {
            break;
        }
        let s: String = tag
            .iter()
            .map(|&c| if c.is_ascii_graphic() { c as char } else { '.' })
            .collect();
        out.push((s, sz - (body - pos)));
        pos += sz;
    }
    out
}

fn find_embedded_bplist(raw: &[u8]) -> Option<PlistValue> {
    if raw.starts_with(b"bplist00") {
        return PlistValue::from_reader(Cursor::new(raw)).ok();
    }
    for i in 0..raw.len().saturating_sub(8) {
        if &raw[i..i + 8] == b"bplist00" {
            if let Ok(v) = PlistValue::from_reader(Cursor::new(&raw[i..])) {
                return Some(v);
            }
        }
    }
    None
}

fn find_atom_payload(raw: &[u8], needle: [u8; 4]) -> Option<Vec<u8>> {
    for i in 4..raw.len().saturating_sub(4) {
        if raw[i..i + 4] == needle {
            let sz = u32::from_be_bytes([raw[i - 4], raw[i - 3], raw[i - 2], raw[i - 1]]) as usize;
            if sz >= 8 && (i - 4) + sz <= raw.len() {
                return Some(raw[i + 4..(i - 4) + sz].to_vec());
            }
        }
    }
    None
}

/// Convert H.264 `avcC` configuration record into Annex-B SPS/PPS byte stream and return `(annex_b_extradata, nal_len_size)`.
pub fn avcc_to_annexb(avcc: &[u8]) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    if avcc.len() < 7 {
        return (out, 4);
    }
    let nal_len_size = ((avcc[4] & 0x03) as usize) + 1;
    let num_sps = (avcc[5] & 0x1f) as usize;
    let mut pos = 6usize;
    for _ in 0..num_sps {
        if pos + 2 > avcc.len() {
            return (out, nal_len_size);
        }
        let len = u16::from_be_bytes([avcc[pos], avcc[pos + 1]]) as usize;
        pos += 2;
        if pos + len > avcc.len() {
            return (out, nal_len_size);
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&avcc[pos..pos + len]);
        pos += len;
    }
    if pos >= avcc.len() {
        return (out, nal_len_size);
    }
    let num_pps = avcc[pos] as usize;
    pos += 1;
    for _ in 0..num_pps {
        if pos + 2 > avcc.len() {
            break;
        }
        let len = u16::from_be_bytes([avcc[pos], avcc[pos + 1]]) as usize;
        pos += 2;
        if pos + len > avcc.len() {
            break;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&avcc[pos..pos + len]);
        pos += len;
    }
    (out, nal_len_size)
}

/// Convert HEVC `hvcC` configuration record into Annex-B VPS/SPS/PPS byte stream and return `(annex_b_extradata, nal_len_size)`.
pub fn hvcc_to_annexb(hvcc: &[u8]) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    if hvcc.len() < 23 {
        return (out, 4);
    }
    let nal_len_size = ((hvcc[21] & 0x03) as usize) + 1;
    let num_arrays = hvcc[22] as usize;
    let mut pos = 23usize;
    for _ in 0..num_arrays {
        if pos + 3 > hvcc.len() {
            break;
        }
        let num_nalus = u16::from_be_bytes([hvcc[pos + 1], hvcc[pos + 2]]) as usize;
        pos += 3;
        for _ in 0..num_nalus {
            if pos + 2 > hvcc.len() {
                return (out, nal_len_size);
            }
            let len = u16::from_be_bytes([hvcc[pos], hvcc[pos + 1]]) as usize;
            pos += 2;
            if pos + len > hvcc.len() {
                return (out, nal_len_size);
            }
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&hvcc[pos..pos + len]);
            pos += len;
        }
    }
    (out, nal_len_size)
}

/// Convert length-prefixed MP4/AVCC/HVCC NAL units into Annex-B (`00 00 00 01`) byte stream.
pub fn length_prefixed_to_annexb(sample: &[u8], nal_len_size: usize, out: &mut Vec<u8>) {
    let mut pos = 0usize;
    while pos + nal_len_size <= sample.len() {
        let mut nal_len = 0usize;
        for i in 0..nal_len_size {
            nal_len = (nal_len << 8) | (sample[pos + i] as usize);
        }
        pos += nal_len_size;
        if nal_len == 0 || pos + nal_len > sample.len() {
            break;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&sample[pos..pos + nal_len]);
        pos += nal_len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_captured_macos_decs_request() {
        let raw: [u8; 68] = [
            0x00, 0x00, 0x00, 0x30, 0x76, 0x74, 0x70, 0x76, 0x64, 0x65, 0x63, 0x73, 0x00, 0x00, 0x00, 0x01, 0x58, 0xa6,
            0xd2, 0x06, 0x02, 0x13, 0x4d, 0x47, 0xb2, 0x4c, 0xb0, 0x8a, 0x59, 0x08, 0x6a, 0x76, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x64, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x14, 0x70, 0x61,
            0x72, 0x61, 0x2c, 0x76, 0x65, 0x72, 0x3d, 0x75, 0x33, 0x32, 0x00, 0x00, 0x00, 0x06,
        ];
        let msg = VtpvMsg::parse(&raw).expect("valid decs msg");
        assert_eq!(&msg.msg_type, b"decs");
        assert_eq!(msg.flags, FLAG_GUEST_REQ);
        assert_eq!(msg.reply_id, 0x64);
        assert_eq!(msg.get_u32(b",ver"), Some(6));

        let mut d = plist::Dictionary::new();
        d.insert("DecoderID".into(), PlistValue::String("org.beringia.hw.avc".into()));
        let reply = VtpvBuilder::reply_to(&msg)
            .u32(*b",ver", 6)
            .plist(*b",dec", &PlistValue::Array(vec![PlistValue::Dictionary(d)]))
            .finish();
        let parsed = VtpvMsg::parse(&reply).expect("valid reply");
        assert_eq!(&parsed.msg_type, b"decs");
        assert_eq!(parsed.flags, FLAG_HOST_REPLY);
        assert_eq!(parsed.reply_id, 0x64);
        assert_eq!(parsed.get_u32(b",ver"), Some(6));
        assert!(parsed.get_plist(b",dec").is_some());
    }
}
