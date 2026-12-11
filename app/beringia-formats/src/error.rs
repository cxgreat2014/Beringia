// SPDX-License-Identifier: GPL-2.0-only
//! What a reader says when the bytes are not what the format promises.
use std::fmt;
use std::io;

/// Why a file could not be read. `offset` counts bytes from the start of what the reader was given.
#[derive(Debug)]
pub enum FormatError {
    /// The input ends inside `what`.
    Truncated { what: &'static str, offset: u64 },
    /// The bytes at `offset` are not a `what`.
    Invalid {
        what: &'static str,
        offset: u64,
        detail: String,
    },
    /// A well-formed `what` this reader has no code for.
    Unsupported {
        what: &'static str,
        offset: u64,
        detail: String,
    },
    /// The source failed.
    Io(io::Error),
}

impl FormatError {
    pub fn truncated(what: &'static str, offset: u64) -> Self {
        FormatError::Truncated { what, offset }
    }

    pub fn invalid(what: &'static str, offset: u64, detail: impl Into<String>) -> Self {
        FormatError::Invalid {
            what,
            offset,
            detail: detail.into(),
        }
    }

    pub fn unsupported(what: &'static str, offset: u64, detail: impl Into<String>) -> Self {
        FormatError::Unsupported {
            what,
            offset,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::Truncated { what, offset } => write!(f, "the input ends inside {what} (offset {offset})"),
            FormatError::Invalid { what, offset, detail } => {
                write!(f, "not a valid {what} at offset {offset}: {detail}")
            }
            FormatError::Unsupported { what, offset, detail } => {
                write!(f, "{what} at offset {offset} is not supported: {detail}")
            }
            FormatError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for FormatError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FormatError::Io(e) => Some(e),
            _ => None,
        }
    }
}

/// A reader stacked on another one (an archive inside a compressed stream) gets the inner reader's error through
/// `std::io::Read`: it comes back out as itself, not as an I/O error.
impl From<io::Error> for FormatError {
    fn from(e: io::Error) -> Self {
        if e.get_ref().is_some_and(|inner| inner.is::<FormatError>()) {
            return *e
                .into_inner()
                .expect("checked")
                .downcast::<FormatError>()
                .expect("checked");
        }
        FormatError::Io(e)
    }
}

impl From<FormatError> for io::Error {
    fn from(e: FormatError) -> Self {
        match e {
            FormatError::Io(e) => e,
            other => io::Error::new(io::ErrorKind::InvalidData, other),
        }
    }
}

/// Fills `buf` from `r`. `Ok(false)`: `r` was at its end and gave nothing. An end inside `buf` is `Truncated`.
pub(crate) fn read_or_end<R: io::Read>(
    r: &mut R,
    buf: &mut [u8],
    what: &'static str,
    offset: u64,
) -> Result<bool, FormatError> {
    let mut have = 0;
    while have < buf.len() {
        match r.read(&mut buf[have..]) {
            Ok(0) if have == 0 => return Ok(false),
            Ok(0) => return Err(FormatError::truncated(what, offset)),
            Ok(n) => have += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

/// Fills `buf` from `r`; an end anywhere before that is `Truncated`.
pub(crate) fn read_all<R: io::Read>(
    r: &mut R,
    buf: &mut [u8],
    what: &'static str,
    offset: u64,
) -> Result<(), FormatError> {
    if !buf.is_empty() && !read_or_end(r, buf, what, offset)? {
        return Err(FormatError::truncated(what, offset));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_format_error_survives_a_trip_through_io() {
        let through: io::Error = FormatError::truncated("thing", 7).into();
        assert_eq!(through.kind(), io::ErrorKind::InvalidData);
        match FormatError::from(through) {
            FormatError::Truncated {
                what: "thing",
                offset: 7,
            } => {}
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_end_at_the_start_is_not_an_error_but_one_inside_is() {
        let mut buf = [0u8; 4];
        assert!(!read_or_end(&mut &b""[..], &mut buf, "x", 0).unwrap());
        assert!(read_or_end(&mut &b"abcd"[..], &mut buf, "x", 0).unwrap());
        assert!(matches!(
            read_or_end(&mut &b"ab"[..], &mut buf, "x", 9),
            Err(FormatError::Truncated { what: "x", offset: 9 })
        ));
        assert!(matches!(
            read_all(&mut &b""[..], &mut buf, "x", 3),
            Err(FormatError::Truncated { offset: 3, .. })
        ));
    }
}
