// SPDX-License-Identifier: GPL-2.0-only
//! The stream: one thread reads requests, the workers carry them out, replies are written whole under a lock. A new
//! stream (ECONNRESET from the device, a new connection on the socket, a bad request) waits for the workers, then
//! forgets every node and handle; a reply of an older stream is dropped.
use std::collections::VecDeque;
use std::mem::size_of;
use std::os::fd::RawFd;
use std::sync::{Condvar, Mutex};

use beringia_abi::{bfs_in_header, BFS_MAX_IO};

use crate::log::{errno, log, strerror};
use crate::ops::{Reply, State};

/// The largest request: a WRITE.
pub const MAX_MSG: usize = BFS_MAX_IO as usize + 4096;
const IN_HDR: usize = size_of::<bfs_in_header>();

/// How a stream ended.
#[derive(Debug, PartialEq)]
pub enum End {
    /// end of file (the socket closed, the device closed)
    Closed,
    /// the device says a new stream begins (ECONNRESET)
    Reset,
    /// a request that makes no sense: the stream is lost
    Lost,
}

struct Chan {
    fd: Option<RawFd>,
    socket: bool,
    gen: u64,
}

struct Req {
    gen: u64,
    msg: Vec<u8>,
}

#[derive(Default)]
struct Queue {
    q: VecDeque<Req>,
    /// requests queued or being carried out
    busy: u32,
}

pub struct Stream {
    pub state: &'static State,
    chan: Mutex<Chan>,
    queue: Mutex<Queue>,
    work: Condvar,
    idle: Condvar,
}

impl Stream {
    pub fn new(state: &'static State, socket: bool) -> Stream {
        Stream {
            state,
            chan: Mutex::new(Chan {
                fd: None,
                socket,
                gen: 0,
            }),
            queue: Mutex::default(),
            work: Condvar::new(),
            idle: Condvar::new(),
        }
    }

    /// The device or the socket connection replies go to (None: nowhere).
    pub fn set_chan(&self, fd: Option<RawFd>) {
        self.chan.lock().unwrap().fd = fd;
    }

    fn enqueue(&self, msg: &[u8]) {
        let gen = self.chan.lock().unwrap().gen;
        let mut q = self.queue.lock().unwrap();
        q.q.push_back(Req { gen, msg: msg.to_vec() });
        q.busy += 1;
        self.work.notify_one();
    }

    /// A worker: forever, the next request, its reply.
    pub fn worker(&self) {
        let mut r = Reply::new();
        loop {
            let req = {
                let mut q = self.queue.lock().unwrap();
                loop {
                    if let Some(r) = q.q.pop_front() {
                        break r;
                    }
                    q = self.work.wait(q).unwrap();
                }
            };
            let unique = u64::from_le_bytes(req.msg[8..16].try_into().unwrap());
            self.state.handle_request(&req.msg, &mut r);
            if !r.none {
                self.send_reply(req.gen, unique, &mut r);
            }
            let mut q = self.queue.lock().unwrap();
            q.busy -= 1;
            if q.busy == 0 {
                self.idle.notify_all();
            }
        }
    }

    /// The reply, whole, if its stream is still the current one.
    pub fn send_reply(&self, gen: u64, unique: u64, r: &mut Reply) {
        // the header in the room at the buffer's front, then padding: one buffer, sent as it is
        let total = r.buf.len();
        let padded = (total + 7) & !7;
        r.buf[0..4].copy_from_slice(&(total as u32).to_le_bytes());
        r.buf[4..8].copy_from_slice(&r.error.to_le_bytes());
        r.buf[8..16].copy_from_slice(&unique.to_le_bytes());
        r.buf.resize(padded, 0);
        let out = &r.buf;
        let c = self.chan.lock().unwrap();
        let Some(fd) = c.fd.filter(|_| gen == c.gen) else {
            return;
        };
        let mut off = 0;
        while off < padded {
            let b = &out[off..];
            // SAFETY: send/write from our buffer to the stream's descriptor
            let n = unsafe {
                if c.socket {
                    libc::send(fd, b.as_ptr().cast(), b.len(), libc::MSG_NOSIGNAL)
                } else {
                    libc::write(fd, b.as_ptr().cast(), b.len())
                }
            };
            if n < 0 && errno() == libc::EINTR {
                continue;
            }
            if n <= 0 {
                break; // the stream ended or was reset: the reader sees it
            }
            off += n as usize;
        }
    }

    /// Reads the stream from `fd` until it ends, queueing each request.
    pub fn read(&self, fd: RawFd) -> End {
        let mut buf = vec![0u8; 2 * MAX_MSG];
        let mut have = 0;
        loop {
            // SAFETY: read into our buffer's free room
            let n = unsafe { libc::read(fd, buf[have..].as_mut_ptr().cast(), buf.len() - have) };
            if n < 0 {
                let e = errno();
                if e == libc::EINTR {
                    continue;
                }
                if e == libc::ECONNRESET {
                    return End::Reset;
                }
                log(&format!("read: {}", strerror(e)));
                return End::Closed;
            }
            if n == 0 {
                return End::Closed;
            }
            have += n as usize;
            let mut off = 0;
            while have - off >= IN_HDR {
                let len = u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
                if !(IN_HDR..=MAX_MSG).contains(&len) {
                    log(&format!("bad request length {len}: the stream is lost"));
                    return End::Lost;
                }
                let step = (len + 7) & !7;
                if have - off < step {
                    break;
                }
                self.enqueue(&buf[off..off + len]);
                off += step;
            }
            buf.copy_within(off..have, 0);
            have -= off;
        }
    }

    /// A new stream: let the workers finish (their replies are dropped), then forget everything.
    pub fn new_stream(&self, why: &str) {
        self.chan.lock().unwrap().gen += 1;
        let mut q = self.queue.lock().unwrap();
        while q.busy > 0 {
            q = self.idle.wait(q).unwrap();
        }
        drop(q);
        self.state.handles.forget_all();
        self.state.nodes.forget_all();
        log(&format!("new stream ({why})"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handles;
    use crate::nodes;
    use crate::ops::OUT_HDR;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    fn state() -> &'static State {
        Box::leak(Box::new(State {
            drives: Vec::new(),
            nodes: Box::leak(Box::new(nodes::Table::new())),
            handles: handles::Table::default(),
            verbose: false,
        }))
    }

    #[test]
    fn a_frame_longer_than_max_msg_loses_the_stream() {
        let s = Stream::new(state(), true);
        let (mut a, b) = UnixStream::pair().unwrap();
        let mut bad = vec![0u8; 40];
        bad[..4].copy_from_slice(&((MAX_MSG + 8) as u32).to_le_bytes());
        a.write_all(&bad).unwrap();
        assert_eq!(s.read(b.as_raw_fd()), End::Lost);
        let mut short = vec![0u8; 40];
        short[..4].copy_from_slice(&8u32.to_le_bytes());
        a.write_all(&short).unwrap();
        assert_eq!(s.read(b.as_raw_fd()), End::Lost, "shorter than a header too");
        drop(a);
        assert_eq!(s.read(b.as_raw_fd()), End::Closed);
    }

    #[test]
    fn replies_of_an_old_stream_are_dropped() {
        let s = Stream::new(state(), true);
        let (a, mut b) = UnixStream::pair().unwrap();
        s.set_chan(Some(a.as_raw_fd()));
        let mut r = Reply::new();
        r.buf.extend_from_slice(&[1, 2, 3]);
        s.send_reply(0, 7, &mut r);
        let mut got = [0u8; 24];
        b.read_exact(&mut got).unwrap();
        assert_eq!(u32::from_le_bytes(got[..4].try_into().unwrap()), 19);
        assert_eq!(u64::from_le_bytes(got[8..16].try_into().unwrap()), 7);
        s.new_stream("a test");
        r.buf.truncate(OUT_HDR + 3);
        s.send_reply(0, 8, &mut r); // generation 0 is the old stream now
        b.set_nonblocking(true).unwrap();
        assert!(b.read(&mut got).is_err(), "nothing was written");
    }
}
