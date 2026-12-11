// SPDX-License-Identifier: GPL-2.0-only
//! Image4 payloads (IM4P): the wrapper Apple puts around a boot object or, here, around the system volume's manifest.
//!
//! A DER SEQUENCE of the text "IM4P", a four-letter type, a description and the payload as one OCTET STRING; what may
//! follow (a keybag, the compression's description) is not read.
use crate::der;
use crate::FormatError;

#[derive(Debug, PartialEq, Eq)]
pub struct Im4p<'a> {
    /// The four-letter type, e.g. `xmtr` for the system volume's mtree.
    pub kind: [u8; 4],
    pub description: &'a str,
    pub payload: &'a [u8],
}

pub fn parse(bytes: &[u8]) -> Result<Im4p<'_>, FormatError> {
    let mut fields = der::Reader::new(bytes, 0).expect(der::SEQUENCE, "IM4P")?.reader();
    let magic = fields.expect(der::IA5_STRING, "IM4P's name")?;
    if magic.content != b"IM4P" {
        return Err(FormatError::invalid(
            "IM4P's name",
            magic.offset,
            String::from_utf8_lossy(magic.content),
        ));
    }
    let kind = fields.expect(der::IA5_STRING, "IM4P's type")?;
    let Ok(four) = <[u8; 4]>::try_from(kind.content) else {
        return Err(FormatError::invalid(
            "IM4P's type",
            kind.offset,
            format!("{} bytes, not 4", kind.content.len()),
        ));
    };
    let description = fields.expect(der::IA5_STRING, "IM4P's description")?;
    let Ok(text) = std::str::from_utf8(description.content) else {
        return Err(FormatError::invalid(
            "IM4P's description",
            description.offset,
            "not text",
        ));
    };
    let payload = fields.expect(der::OCTET_STRING, "IM4P's payload")?;
    Ok(Im4p {
        kind: four,
        description: text,
        payload: payload.content,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use beringia_testdata::{der as tlv, im4p};

    #[test]
    fn type_description_and_the_payloads_bounds() {
        let payload: Vec<u8> = (0..1000u32).map(|i| i as u8).collect();
        let mut bytes = im4p(b"xmtr", "0", &payload);
        bytes.extend_from_slice(b"what follows the container is not the payload");
        let got = parse(&bytes).unwrap();
        assert_eq!(
            got,
            Im4p {
                kind: *b"xmtr",
                description: "0",
                payload: &payload
            }
        );
    }

    #[test]
    fn fields_after_the_payload_are_left_alone() {
        let inner = [
            tlv(0x16, b"IM4P"),
            tlv(0x16, b"krnl"),
            tlv(0x16, b"a kernel"),
            tlv(0x04, b"data"),
            tlv(0x04, b"keybag"),
        ];
        let bytes = tlv(0x30, &inner.concat());
        assert_eq!(parse(&bytes).unwrap().payload, b"data");
    }

    #[test]
    fn every_cut_is_an_error_and_none_reads_past_the_end() {
        let bytes = im4p(b"xmtr", "0", &[9; 500]);
        for cut in 0..bytes.len() {
            assert!(
                matches!(parse(&bytes[..cut]), Err(FormatError::Truncated { .. })),
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn other_containers_are_refused() {
        let named = |name: &[u8], kind: &[u8]| {
            tlv(
                0x30,
                &[tlv(0x16, name), tlv(0x16, kind), tlv(0x16, b""), tlv(0x04, b"x")].concat(),
            )
        };
        assert!(matches!(
            parse(&named(b"IM4M", b"xmtr")),
            Err(FormatError::Invalid {
                what: "IM4P's name",
                ..
            })
        ));
        assert!(matches!(
            parse(&named(b"IM4P", b"toolong")),
            Err(FormatError::Invalid {
                what: "IM4P's type",
                ..
            })
        ));
        assert!(matches!(
            parse(&tlv(0x04, b"IM4P")),
            Err(FormatError::Invalid { what: "IM4P", .. })
        ));
    }
}
