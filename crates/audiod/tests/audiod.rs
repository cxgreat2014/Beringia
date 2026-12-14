// SPDX-License-Identifier: GPL-2.0-only
//! beringia-audiod's behaviour (moved from tests/tools/test_audiod.py, migration step 4). The device is stood in for by
//! a regular file (end of file: the run ended) or a FIFO; --null plays nothing and --tee shows what would have been
//! played. The program under test is BERINGIA_TEST_AUDIOD when set (the C daemon, to show the tests moved faithfully),
//! else this crate's.
use std::ffi::CString;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const FRAME: usize = 8;
const RATE: usize = 48000;

fn audiod() -> PathBuf {
    std::env::var_os("BERINGIA_TEST_AUDIOD")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_beringia-audiod")))
}

/// `count` frames whose left sample is its number (first, first + 1, ...) and whose right is 0.5, as f32.
fn frames(first: usize, count: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(count * FRAME);
    for i in 0..count {
        v.extend_from_slice(&((first + i) as f32).to_le_bytes());
        v.extend_from_slice(&0.5f32.to_le_bytes());
    }
    v
}

struct Dir(PathBuf);
impl Dir {
    fn new() -> Dir {
        let base = std::env::temp_dir();
        for n in 0.. {
            let p = base.join(format!("audiod-test-{}-{n}", std::process::id()));
            if fs::create_dir(&p).is_ok() {
                return Dir(p);
            }
        }
        unreachable!()
    }
    fn join(&self, s: &str) -> PathBuf {
        self.0.join(s)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mkfifo(p: &Path) {
    let c = CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

/// The FIFO's writing end, once the daemon has opened its reading end (at most 5 s: a daemon that never does fails
/// the test instead of hanging it).
fn writer(fifo: &Path) -> fs::File {
    use std::os::unix::fs::OpenOptionsExt;
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(fifo)
        {
            Ok(f) => {
                use std::os::fd::AsRawFd;
                // SAFETY: our own descriptor; back to blocking writes
                unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETFL, 0) };
                return f;
            }
            Err(e) if e.raw_os_error() == Some(libc::ENXIO) && Instant::now() < end => sleep(Duration::from_millis(20)),
            Err(e) => panic!("the daemon never opened its device: {e}"),
        }
    }
}

fn stderr_of(mut c: Child) -> (i32, String) {
    let mut err = String::new();
    c.stderr.take().unwrap().read_to_string(&mut err).unwrap();
    (c.wait().unwrap().code().unwrap_or(-1), err)
}

fn sigterm(c: &Child) {
    // SAFETY: a signal to our own child
    unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
}

fn run_on(data: &[u8], args: &[&str]) -> (Output, Vec<u8>) {
    let d = Dir::new();
    let (dev, tee) = (d.join("dev"), d.join("tee"));
    fs::write(&dev, data).unwrap();
    let out = Command::new(audiod())
        .arg("--device")
        .arg(&dev)
        .arg("--null")
        .arg("--tee")
        .arg(&tee)
        .args(args)
        .output()
        .unwrap();
    (out, fs::read(&tee).unwrap_or_default())
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn what_comes_in_is_played_as_it_came() {
    let data = frames(0, 4800); // 100 ms: under the 120 ms it may hold
    let (p, out) = run_on(&data, &[]);
    assert_eq!(p.status.code(), Some(0), "{}", text(&p.stderr));
    assert!(out == data);
    assert!(text(&p.stderr).contains("end of the run"));
}

#[test]
fn a_backlog_is_cut_to_the_newest_40_ms() {
    let data = frames(0, RATE); // one second at once
    let (p, out) = run_on(&data, &[]);
    assert_eq!(p.status.code(), Some(0), "{}", text(&p.stderr));
    assert_eq!(out.len(), 1920 * FRAME); // 40 ms
    assert!(out == data[data.len() - out.len()..]); // the newest, whole frames, channels in place
    assert!(text(&p.stderr).contains("behind: dropped the oldest"));
}

#[test]
fn the_latency_is_an_option() {
    let (_, out) = run_on(&frames(0, RATE), &["--latency-ms", "100"]);
    assert_eq!(out.len(), 4800 * FRAME);
}

#[test]
fn without_pulseaudio_it_waits_and_tries_again_and_stops_on_sigterm() {
    let d = Dir::new();
    let fifo = d.join("dev");
    mkfifo(&fifo);
    let p = Command::new(audiod())
        .arg("--device")
        .arg(&fifo)
        .env("PULSE_SERVER", format!("unix:{}", d.join("no-such-socket").display()))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut w = writer(&fifo); // a writer: the FIFO is no end of file
    w.write_all(&frames(0, 480)).unwrap();
    sleep(Duration::from_millis(2500));
    let mut p = p;
    assert!(p.try_wait().unwrap().is_none(), "it exited without PulseAudio");
    sigterm(&p);
    let (code, err) = stderr_of(p);
    drop(w);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("PulseAudio: ") && err.contains("trying again every 2 s"),
        "{err}"
    );
    assert!(err.contains("stopped"), "{err}");
}

/// audiod on a FIFO device and a Unix socket for the player.
struct OnSocket {
    p: Child,
    w: fs::File,
    sock: PathBuf,
    _d: Dir,
}
impl Drop for OnSocket {
    fn drop(&mut self) {
        let _ = self.p.kill();
        let _ = self.p.wait();
    }
}

fn start_on_socket() -> OnSocket {
    let d = Dir::new();
    let (fifo, sock) = (d.join("dev"), d.join("player"));
    mkfifo(&fifo);
    let p = Command::new(audiod())
        .arg("--device")
        .arg(&fifo)
        .arg("--listen-unix")
        .arg(&sock)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let w = writer(&fifo);
    let end = Instant::now() + Duration::from_secs(5);
    while !sock.exists() && Instant::now() < end {
        sleep(Duration::from_millis(50));
    }
    OnSocket { p, w, sock, _d: d }
}

fn player(path: &Path, rcvbuf: Option<i32>) -> UnixStream {
    let c = UnixStream::connect(path).unwrap();
    if let Some(n) = rcvbuf {
        use std::os::fd::AsRawFd;
        // SAFETY: a valid socket and an int option
        unsafe {
            libc::setsockopt(
                c.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVBUF,
                &n as *const i32 as *const libc::c_void,
                4,
            )
        };
    }
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    c
}

fn recv_exactly(c: &mut UnixStream, n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    let mut got = 0;
    while got < n {
        match c.read(&mut out[got..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => got += k,
        }
    }
    out.truncate(got);
    out
}

#[test]
fn a_player_on_a_socket_gets_the_format_then_the_frames_as_they_came() {
    let mut s = start_on_socket();
    let mut c = player(&s.sock, None);
    let hello = recv_exactly(&mut c, 16);
    assert_eq!(&hello[0..4], b"BRAU");
    let u16_at = |i: usize| u16::from_le_bytes([hello[i], hello[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes(hello[i..i + 4].try_into().unwrap());
    assert_eq!(
        (u16_at(4), u16_at(6), u32_at(8), u32_at(12)),
        (1, 2, RATE as u32, FRAME as u32)
    );
    let data = frames(0, 4800); // 100 ms
    s.w.write_all(&data).unwrap();
    assert!(recv_exactly(&mut c, data.len()) == data);
    sigterm(&s.p);
    assert_eq!(s.p.wait().unwrap().code(), Some(0));
}

#[test]
fn a_new_player_replaces_the_old_one() {
    let mut s = start_on_socket();
    let mut a = player(&s.sock, None);
    assert_eq!(recv_exactly(&mut a, 16).len(), 16);
    let mut b = player(&s.sock, None);
    assert_eq!(recv_exactly(&mut b, 16).len(), 16);
    let data = frames(0, 480);
    s.w.write_all(&data).unwrap();
    assert!(recv_exactly(&mut b, data.len()) == data);
    let mut buf = [0u8; 16];
    assert_eq!(a.read(&mut buf).unwrap_or(1), 0, "the old one was closed");
}

#[test]
fn a_player_that_does_not_keep_up_gets_whole_frames_in_order() {
    let mut s = start_on_socket();
    let mut c = player(&s.sock, Some(4096));
    recv_exactly(&mut c, 16);
    for i in 0..50 {
        // one second, in pieces, while the player reads nothing
        s.w.write_all(&frames(i * 960, 960)).unwrap();
        sleep(Duration::from_millis(2));
    }
    sleep(Duration::from_millis(300));
    s.w.write_all(&frames(50 * 960, 960)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let mut got = Vec::new();
    let mut buf = vec![0u8; 65536];
    while let Ok(k) = c.read(&mut buf) {
        if k == 0 {
            break;
        }
        got.extend_from_slice(&buf[..k]);
    }
    assert_eq!(got.len() % FRAME, 0);
    let f32_at = |i: usize| f32::from_le_bytes(got[i..i + 4].try_into().unwrap());
    let left: Vec<f32> = (0..got.len()).step_by(FRAME).map(f32_at).collect();
    let right_ok = (0..got.len()).step_by(FRAME).all(|i| f32_at(i + 4) == 0.5);
    assert!(right_ok, "never a frame shifted by part of one");
    assert!(
        left.windows(2).all(|w| w[0] <= w[1]),
        "in order: the oldest dropped, never reordered"
    );
    assert_eq!(*left.last().unwrap(), (51 * 960 - 1) as f32, "the newest arrived");
    assert!(left.len() < 51 * 960, "and some of the backlog was dropped");
}

/// No libpulse-simple on the machine is no PulseAudio: the sound is dropped, the run's end still ends it with 0.
#[test]
fn without_libpulse_it_is_no_pulseaudio() {
    let d = Dir::new();
    let dev = d.join("dev");
    fs::write(&dev, frames(0, 480)).unwrap();
    let p = Command::new(audiod())
        .arg("--device")
        .arg(&dev)
        .env("BERINGIA_LIBPULSE_SIMPLE", d.join("no-libpulse-simple.so.0"))
        .env("PULSE_SERVER", format!("unix:{}", d.join("no-such-socket").display()))
        .output()
        .unwrap();
    let err = text(&p.stderr);
    assert_eq!(p.status.code(), Some(0), "{err}");
    assert!(
        err.contains("PulseAudio: ") && err.contains("trying again every 2 s"),
        "{err}"
    );
    assert!(err.contains("end of the run"), "{err}");
}

#[test]
fn a_device_that_cannot_be_opened_is_an_error() {
    let p = Command::new(audiod())
        .args(["--device", "/nonexistent/beringia-audio", "--null"])
        .output()
        .unwrap();
    assert_eq!(p.status.code(), Some(1));
}
