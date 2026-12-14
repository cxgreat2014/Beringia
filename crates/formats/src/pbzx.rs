// SPDX-License-Identifier: GPL-2.0-only
//! `pbzx`: a stream cut into chunks, each compressed with xz by itself (the payloads of Apple's packages and of the
//! update's `payloadv2/payload.NNN`).
//!
//! Layout, big-endian: the four bytes `pbzx`, the chunk size (8 bytes), then for each chunk two 8-byte fields (flags
//! and the stored length) and the stored bytes. A chunk that does not start with xz's magic is stored as it is.
//! The chunks are independent: [`Reader`] decodes them on several threads ([`default_threads`]) and gives them out
//! in order.
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::sync::{mpsc, Arc, Mutex};

use crate::error::{read_all, read_or_end};
use crate::FormatError;

/// A stored chunk past this is refused: the reader holds a few chunks in memory.
const MAX_CHUNK: u64 = 256 << 20;
const XZ_MAGIC: &[u8] = b"\xfd7zXZ\0";

/// How many threads decode a stream's xz chunks: BERINGIA_PBZX_THREADS, else the CPUs (at most 16). The chunks are
/// independent (each its own xz stream), so they decode in parallel and come out in order; one thread on 25F80's 19 GB
/// payload kept one CPU of twenty busy for the whole image build.
pub fn default_threads() -> usize {
    std::env::var("BERINGIA_PBZX_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&n: &usize| n > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(16)))
}

type Decoded = Result<Vec<u8>, FormatError>;

/// The threads that decode xz chunks: (sequence, offset, stored bytes) in, (sequence, decoded) out.
struct Pool {
    jobs: Option<mpsc::Sender<(u64, u64, Vec<u8>)>>,
    done: mpsc::Receiver<(u64, Decoded)>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Pool {
    fn new(n: usize) -> Pool {
        let (jobs, rx) = mpsc::channel::<(u64, u64, Vec<u8>)>();
        let rx = Arc::new(Mutex::new(rx));
        let (tx, done) = mpsc::channel();
        let threads = (0..n)
            .map(|_| {
                let (rx, tx) = (Arc::clone(&rx), tx.clone());
                std::thread::spawn(move || loop {
                    let job = rx.lock().map(|r| r.recv());
                    let Ok(Ok((seq, at, stored))) = job else { return };
                    if tx.send((seq, decode(&stored, at))).is_err() {
                        return;
                    }
                })
            })
            .collect();
        Pool {
            jobs: Some(jobs),
            done,
            threads,
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.jobs.take();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn decode(stored: &[u8], at: u64) -> Decoded {
    let mut out = Vec::new();
    let mut input = io::BufReader::new(stored);
    lzma_rs::xz_decompress(&mut input, &mut out)
        .map_err(|e| FormatError::invalid("pbzx chunk", at, format!("xz: {e:?}")))?;
    Ok(out)
}

pub struct Reader<R> {
    inner: R,
    chunk: Vec<u8>,
    pos: usize,
    offset: u64,
    /// the next chunk read from `inner`, the next one handed out
    read_seq: u64,
    want_seq: u64,
    eof: bool,
    /// decoded (or stored, or failed) chunks waiting for their turn
    ready: BTreeMap<u64, Decoded>,
    in_flight: usize,
    ahead: usize,
    pool: Option<Pool>,
}

impl<R: Read> Reader<R> {
    pub fn new(inner: R) -> Result<Self, FormatError> {
        Self::with_threads(inner, default_threads())
    }

    /// A reader whose xz chunks decode on `threads` threads (1: on the caller's, one after the other).
    pub fn with_threads(mut inner: R, threads: usize) -> Result<Self, FormatError> {
        let mut head = [0u8; 12];
        read_all(&mut inner, &mut head, "pbzx header", 0)?;
        if &head[..4] != b"pbzx" {
            return Err(FormatError::invalid(
                "pbzx header",
                0,
                format!("starts with {:02x?}", &head[..4]),
            ));
        }
        let threads = threads.max(1);
        Ok(Reader {
            inner,
            chunk: Vec::new(),
            pos: 0,
            offset: 12,
            read_seq: 0,
            want_seq: 0,
            eof: false,
            ready: BTreeMap::new(),
            in_flight: 0,
            ahead: if threads > 1 { 2 * threads } else { 1 },
            pool: (threads > 1).then(|| Pool::new(threads)),
        })
    }

    /// Reads the next chunk's stored bytes from `inner` and starts its decoding; false at the stream's end.
    fn read_ahead(&mut self) -> Result<bool, FormatError> {
        let at = self.offset;
        let mut head = [0u8; 16];
        if !read_or_end(&mut self.inner, &mut head, "pbzx chunk header", at)? {
            return Ok(false);
        }
        let stored = u64::from_be_bytes(head[8..].try_into().expect("8 bytes"));
        if stored == 0 || stored > MAX_CHUNK {
            return Err(FormatError::invalid(
                "pbzx chunk header",
                at,
                format!("{stored} bytes stored"),
            ));
        }
        let data_at = at + 16;
        let mut bytes = vec![0u8; stored as usize];
        read_all(&mut self.inner, &mut bytes, "pbzx chunk", data_at)?;
        self.offset = data_at + stored;
        let seq = self.read_seq;
        self.read_seq += 1;
        if !bytes.starts_with(XZ_MAGIC) {
            self.ready.insert(seq, Ok(bytes));
        } else if let Some(jobs) = self.pool.as_ref().and_then(|p| p.jobs.as_ref()) {
            jobs.send((seq, data_at, bytes))
                .map_err(|_| FormatError::invalid("pbzx chunk", data_at, "the decoding threads are gone"))?;
            self.in_flight += 1;
        } else {
            self.ready.insert(seq, decode(&bytes, data_at));
        }
        Ok(true)
    }

    fn next_chunk(&mut self) -> Result<bool, FormatError> {
        // keep the threads busy: read ahead while the stream has chunks and fewer than `ahead` wait
        while !self.eof && (self.read_seq - self.want_seq) < self.ahead as u64 {
            match self.read_ahead() {
                Ok(true) => {}
                Ok(false) => self.eof = true,
                Err(e) => {
                    // an error reading the stream comes after the chunks before it
                    self.eof = true;
                    self.ready.insert(self.read_seq, Err(e));
                    self.read_seq += 1;
                }
            }
        }
        loop {
            if let Some(d) = self.ready.remove(&self.want_seq) {
                self.want_seq += 1;
                self.chunk = d?;
                self.pos = 0;
                return Ok(true);
            }
            if self.want_seq >= self.read_seq {
                return Ok(false);
            }
            let pool = self.pool.as_ref().expect("a chunk in flight has a pool");
            let (seq, d) = pool
                .done
                .recv()
                .map_err(|_| FormatError::invalid("pbzx chunk", self.offset, "the decoding threads are gone"))?;
            self.in_flight -= 1;
            self.ready.insert(seq, d);
        }
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.pos == self.chunk.len() {
            if !self.next_chunk()? {
                return Ok(0);
            }
        }
        let n = buf.len().min(self.chunk.len() - self.pos);
        buf[..n].copy_from_slice(&self.chunk[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A pbzx stream of these chunks, each xz-compressed or stored.
    pub(crate) fn build(chunks: &[(&[u8], bool)]) -> Vec<u8> {
        let mut out = b"pbzx".to_vec();
        out.extend((16u64 << 20).to_be_bytes());
        for (bytes, xz) in chunks {
            let stored = if *xz {
                let mut v = Vec::new();
                lzma_rs::xz_compress(&mut &bytes[..], &mut v).unwrap();
                v
            } else {
                bytes.to_vec()
            };
            out.extend((1u64 << 24).to_be_bytes());
            out.extend((stored.len() as u64).to_be_bytes());
            out.extend(stored);
        }
        out
    }

    fn unpack(b: &[u8]) -> Result<Vec<u8>, FormatError> {
        let mut v = Vec::new();
        Reader::new(b)?.read_to_end(&mut v)?;
        Ok(v)
    }

    #[test]
    fn xz_and_stored_chunks_come_out_in_order() {
        let a = b"hello ".repeat(1000);
        let b = b"stored".to_vec();
        let got = unpack(&build(&[(&a, true), (&b, false), (b"!", true)])).unwrap();
        assert_eq!(got, [a, b, b"!".to_vec()].concat());
        assert_eq!(unpack(&build(&[])).unwrap(), b"");
    }

    /// Many xz chunks decoded on several threads still come out in their order, whatever order the threads finish
    /// in; a broken chunk among them is the error at its own offset, after the chunks before it.
    #[test]
    fn chunks_decoded_on_threads_come_out_in_order() {
        let parts: Vec<Vec<u8>> = (0..60u32)
            .map(|i| format!("chunk {i} ").repeat(200 + (i as usize * 37) % 900).into_bytes())
            .collect();
        let chunks: Vec<(&[u8], bool)> = parts.iter().map(|p| (&p[..], p.len() % 3 != 0)).collect();
        let s = build(&chunks);
        for threads in [1, 2, 5, 16] {
            let mut v = Vec::new();
            Reader::with_threads(&s[..], threads)
                .unwrap()
                .read_to_end(&mut v)
                .unwrap();
            assert_eq!(v, parts.concat(), "{threads} threads");
        }
        let mut chunks2 = chunks.clone();
        chunks2[30] = (b"\xfd7zXZ\0 broken", false);
        let s2 = build(&chunks2);
        let at = 12
            + chunks2[..30]
                .iter()
                .map(|(b, xz)| 16 + stored_len(b, *xz))
                .sum::<usize>() as u64
            + 16;
        let mut r = Reader::with_threads(&s2[..], 8).unwrap();
        let mut v = Vec::new();
        let e = r.read_to_end(&mut v).unwrap_err();
        assert!(e.to_string().contains(&format!("{at}")), "{e} (the chunk at {at})");
        assert_eq!(v, parts[..30].concat(), "what came before the broken chunk");
    }

    fn stored_len(b: &[u8], xz: bool) -> usize {
        if !xz {
            return b.len();
        }
        let mut v = Vec::new();
        lzma_rs::xz_compress(&mut &b[..], &mut v).unwrap();
        v.len()
    }

    #[test]
    fn broken_streams_are_errors_with_offsets() {
        assert!(matches!(
            unpack(b"pbze\0\0\0\0\0\0\0\0"),
            Err(FormatError::Invalid {
                what: "pbzx header",
                ..
            })
        ));
        let mut s = build(&[(b"abc", false)]);
        s.truncate(s.len() - 1);
        assert!(matches!(
            unpack(&s),
            Err(FormatError::Truncated {
                what: "pbzx chunk",
                offset: 28
            })
        ));
        let mut s = b"pbzx".to_vec();
        s.extend(0u64.to_be_bytes());
        s.extend(0u64.to_be_bytes());
        s.extend(u64::MAX.to_be_bytes());
        assert!(matches!(
            unpack(&s),
            Err(FormatError::Invalid {
                what: "pbzx chunk header",
                offset: 12,
                ..
            })
        ));
        // a chunk that starts with xz's magic but is not xz
        let s = build(&[(b"\xfd7zXZ\0 not really xz", false)]);
        assert!(matches!(
            unpack(&s),
            Err(FormatError::Invalid { what: "pbzx chunk", .. })
        ));
    }
}
