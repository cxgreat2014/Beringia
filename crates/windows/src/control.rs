// SPDX-License-Identifier: GPL-2.0-only
//! The control connection to beringia-relay: 32-byte struct vail2_control ACKs (and STOP) and 64-byte struct
//! vail2_input records (native/include/beringia/vail2.h), over AF_HYPERV to the relay's AF_VSOCK port (47839 + the
//! instance). --control-tcp HOST:PORT carries the same records over TCP for the tests, which have no VM. A thread
//! connects, and connects again whenever the connection is lost (the relay starts after this program, or restarts):
//! a record sent while there is no connection is dropped and counted, never waited for.
use crate::hvsock;
use beringia_abi::beringia_input_event;
use beringia_wire::{vail2_control, vail2_input, VAIL2_CONTROL_ACK, VAIL2_CTRL_INPUT};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::GUID;
use windows::Win32::Networking::WinSock::{closesocket, send, SEND_RECV_FLAGS, SOCKET};

#[derive(Clone)]
pub enum Target {
    Hv { vm: GUID, port: u32 },
    Tcp(String),
}

enum Conn {
    Hv(SOCKET),
    Tcp(TcpStream),
}

impl Conn {
    fn send_all(&mut self, b: &[u8]) -> bool {
        match self {
            Conn::Tcp(t) => t.write_all(b).is_ok(),
            Conn::Hv(s) => {
                let mut b = b;
                while !b.is_empty() {
                    // SAFETY: send on the connected socket
                    let n = unsafe { send(*s, b, SEND_RECV_FLAGS(0)) };
                    if n <= 0 {
                        return false;
                    }
                    b = &b[n as usize..];
                }
                true
            }
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        if let Conn::Hv(s) = self {
            // SAFETY: the socket
            unsafe { closesocket(*s) };
        }
    }
}

fn connect(t: &Target) -> Option<Conn> {
    match t {
        Target::Hv { vm, port } => hvsock::connect_port(*vm, *port, 1000).map(Conn::Hv),
        Target::Tcp(hp) => {
            let addr = hp.to_socket_addrs().ok()?.next()?;
            let s = TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok()?;
            let _ = s.set_nodelay(true);
            Some(Conn::Tcp(s))
        }
    }
}

fn bytes<T>(v: &T) -> &[u8] {
    // SAFETY: a repr(C) record of integers as its bytes
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }
}

pub struct Control {
    conn: Arc<Mutex<Option<Conn>>>,
    quit: Arc<AtomicBool>,
    pub connects: Arc<AtomicU64>,
    pub acks: u64,
    pub inputs: u64,
    pub dropped: u64,
}

impl Control {
    /// Starts the connecting thread.
    pub fn start(target: Target) -> Control {
        let conn = Arc::new(Mutex::new(None));
        let quit = Arc::new(AtomicBool::new(false));
        let connects = Arc::new(AtomicU64::new(0));
        {
            let (conn, quit, connects) = (conn.clone(), quit.clone(), connects.clone());
            std::thread::spawn(move || {
                while !quit.load(Ordering::Relaxed) {
                    if conn.lock().unwrap().is_none() {
                        if let Some(c) = connect(&target) {
                            *conn.lock().unwrap() = Some(c);
                            let n = connects.fetch_add(1, Ordering::Relaxed) + 1;
                            println!("beringia-windows: control connected ({n})");
                            continue;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
        }
        Control {
            conn,
            quit,
            connects,
            acks: 0,
            inputs: 0,
            dropped: 0,
        }
    }

    pub fn connected(&self) -> bool {
        self.conn.lock().unwrap().is_some()
    }

    fn send(&mut self, b: &[u8]) -> bool {
        let mut g = self.conn.lock().unwrap();
        let Some(c) = g.as_mut() else {
            self.dropped += 1;
            return false;
        };
        if c.send_all(b) {
            return true;
        }
        *g = None; // lost: the thread connects again
        println!("beringia-windows: control lost");
        self.dropped += 1;
        false
    }

    /// The window showed {surface, frame, epoch}: its slot may be reused.
    pub fn ack(&mut self, surface_id: u32, frame: u64, epoch: u64) -> bool {
        let m = vail2_control {
            type_: VAIL2_CONTROL_ACK,
            surface_id,
            frame,
            epoch,
            ..Default::default()
        };
        let ok = self.send(bytes(&m));
        self.acks += ok as u64;
        ok
    }

    pub fn input(&mut self, surface_id: u32, event: beringia_input_event) -> bool {
        let m = vail2_input {
            control: vail2_control {
                type_: VAIL2_CTRL_INPUT,
                surface_id,
                ..Default::default()
            },
            event,
        };
        let ok = self.send(bytes(&m));
        self.inputs += ok as u64;
        ok
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
    }
}
