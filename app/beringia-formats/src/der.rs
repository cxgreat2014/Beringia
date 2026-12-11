// SPDX-License-Identifier: GPL-2.0-only
//! As much of DER as Apple's Image4 containers use: one-byte tags, definite lengths.
use crate::FormatError;

pub const OCTET_STRING: u8 = 0x04;
pub const IA5_STRING: u8 = 0x16;
pub const SEQUENCE: u8 = 0x30;

/// One tag-length-value. `offset` is where `content` starts in the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Element<'a> {
    pub tag: u8,
    pub content: &'a [u8],
    pub offset: u64,
}

impl<'a> Element<'a> {
    /// Reads the elements inside this one.
    pub fn reader(&self) -> Reader<'a> {
        Reader::new(self.content, self.offset)
    }
}

/// Reads the elements of `data` one after the other.
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    base: u64,
}

impl<'a> Reader<'a> {
    /// `base` is the offset of `data` in the file, for the errors.
    pub fn new(data: &'a [u8], base: u64) -> Self {
        Reader { data, pos: 0, base }
    }

    pub fn is_empty(&self) -> bool {
        self.pos == self.data.len()
    }

    /// The next element, whatever its tag. `what` names it in an error.
    pub fn element(&mut self, what: &'static str) -> Result<Element<'a>, FormatError> {
        let at = self.base + self.pos as u64;
        let rest = &self.data[self.pos..];
        let [tag, first, after @ ..] = rest else {
            return Err(FormatError::truncated(what, at));
        };
        if tag & 0x1f == 0x1f {
            return Err(FormatError::unsupported(what, at, "a tag of more than one byte"));
        }
        let (len, head) = if *first < 0x80 {
            (u64::from(*first), 2)
        } else {
            let n = usize::from(first & 0x7f);
            if n == 0 {
                return Err(FormatError::invalid(what, at, "indefinite length"));
            }
            if n > 8 {
                return Err(FormatError::invalid(what, at, format!("a length of {n} bytes")));
            }
            if after.len() < n {
                return Err(FormatError::truncated(what, at));
            }
            (after[..n].iter().fold(0u64, |len, &b| len << 8 | u64::from(b)), 2 + n)
        };
        let body = &rest[head..];
        if len > body.len() as u64 {
            return Err(FormatError::truncated(what, at));
        }
        let content = &body[..len as usize];
        self.pos += head + content.len();
        Ok(Element {
            tag: *tag,
            content,
            offset: at + head as u64,
        })
    }

    /// The next element, which has to have this tag.
    pub fn expect(&mut self, tag: u8, what: &'static str) -> Result<Element<'a>, FormatError> {
        let at = self.base + self.pos as u64;
        let e = self.element(what)?;
        if e.tag != tag {
            return Err(FormatError::invalid(
                what,
                at,
                format!("tag {:#04x}, not {tag:#04x}", e.tag),
            ));
        }
        Ok(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beringia_testdata::der;

    #[test]
    fn short_and_long_lengths() {
        for len in [0usize, 1, 127, 128, 255, 256, 70_000] {
            let content = vec![0xa5; len];
            let mut bytes = der(OCTET_STRING, &content);
            bytes.extend(der(IA5_STRING, b"next"));
            let mut r = Reader::new(&bytes, 100);
            let e = r.expect(OCTET_STRING, "blob").unwrap();
            assert_eq!(e.content, &content[..], "length {len}");
            let head = bytes.len() - len - 6;
            assert_eq!(e.offset, 100 + head as u64, "length {len}");
            assert_eq!(r.expect(IA5_STRING, "text").unwrap().content, b"next");
            assert!(r.is_empty());
        }
    }

    #[test]
    fn a_length_longer_than_the_input_is_truncated_not_a_panic() {
        // every cut of a valid element, and lengths that claim far more than there is
        let whole = der(SEQUENCE, &der(OCTET_STRING, &[7; 300]));
        for cut in 0..whole.len() {
            assert!(
                matches!(
                    Reader::new(&whole[..cut], 0).element("x"),
                    Err(FormatError::Truncated { what: "x", offset: 0 })
                ),
                "cut at {cut}"
            );
        }
        let huge = [
            OCTET_STRING,
            0x88,
            0xff,
            0xff,
            0xff,
            0xff,
            0xff,
            0xff,
            0xff,
            0xff,
            1,
            2,
            3,
        ];
        assert!(matches!(
            Reader::new(&huge, 0).element("x"),
            Err(FormatError::Truncated { .. })
        ));
    }

    #[test]
    fn what_der_does_not_allow_or_this_reader_does_not_read() {
        assert!(matches!(
            Reader::new(&[SEQUENCE, 0x80, 0, 0], 5).element("x"),
            Err(FormatError::Invalid { offset: 5, .. })
        ));
        assert!(matches!(
            Reader::new(&[SEQUENCE, 0x89, 0, 0, 0, 0, 0, 0, 0, 0, 0], 0).element("x"),
            Err(FormatError::Invalid { .. })
        ));
        assert!(matches!(
            Reader::new(&[0x1f, 0x81, 0x01, 0], 0).element("x"),
            Err(FormatError::Unsupported { .. })
        ));
        let text = der(IA5_STRING, b"abc");
        assert!(matches!(
            Reader::new(&text, 0).expect(OCTET_STRING, "x"),
            Err(FormatError::Invalid { offset: 0, .. })
        ));
    }

    #[test]
    fn nested_elements_keep_their_offsets() {
        let inner = [der(IA5_STRING, b"ab"), der(OCTET_STRING, b"cdef")].concat();
        let bytes = der(SEQUENCE, &inner);
        let seq = Reader::new(&bytes, 0).expect(SEQUENCE, "seq").unwrap();
        let mut r = seq.reader();
        assert_eq!(r.element("a").unwrap().offset, 4);
        let b = r.element("b").unwrap();
        assert_eq!((b.offset, b.content), (8, &b"cdef"[..]));
    }
}
