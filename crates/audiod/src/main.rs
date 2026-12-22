// SPDX-License-Identifier: GPL-2.0-only
//! beringia-audiod: plays the sound macOS plays (/dev/beringia-audio, native/linux/host/audio.c) on the Windows
//! machine's speakers (docs/superpowers/plans/2026-12-12-sound.md): to the desktop's window, which plays it
//! (crates/windows, beringia-windows.exe, WASAPI) over a socket, or on PulseAudio (no --listen-*).
//!
//!   beringia-audiod [--instance N] [--device PATH] [--tee FILE] [--null] [--latency-ms MS]
//!                   [--listen-vsock PORT | --listen-unix PATH]
//!
//! --listen-vsock PORT: the Windows player connects to this AF_VSOCK port with an AF_HYPERV socket. WSLg's PulseAudio
//! crackles (its RDP sink), so the customer entry uses the player. --listen-unix PATH is the same on a Unix socket
//! (tests). One player at a time (socket.rs). The format is fixed (native/include/beringia/abi.h: 48 000 Hz, two 32-bit
//! little-endian floats a frame). --null plays nothing (tests); --tee writes every byte it plays, or would play, to FILE.
//!
//! Latency: PulseAudio is asked for MS of buffer (default 40); what waits here is held to 3 x MS (buffer.rs), each
//! drop counted. PulseAudio is connected when the first sound comes, not before; without it, or after it went away,
//! the device is still read and the sound dropped, and the connection is tried again every 2 s. End of file on the
//! device is the run's end: exit 0, as on SIGTERM or SIGINT; exit 1 when the device cannot be opened; 2 on a usage
//! error. Moved from tools/audio/beringia-audiod.c (migration step 4): the same options, log lines and numbers.
mod buffer;
mod pulse;
mod socket;

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use beringia_abi::{
    BERINGIA_AUDIO_CHANNELS, BERINGIA_AUDIO_FRAME_BYTES, BERINGIA_AUDIO_MIC_STATE_IOCTL, BERINGIA_AUDIO_RATE,
};

const RATE: usize = BERINGIA_AUDIO_RATE as usize;
const FRAME: usize = BERINGIA_AUDIO_FRAME_BYTES as usize;
const BUF_BYTES: usize = RATE * FRAME; // one second
const RETRY: Duration = Duration::from_secs(2);

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

/// One log line: "HH:MM:SS.mmm beringia-audiod: TEXT" on stderr, local time.
pub fn say(text: &str) {
    // SAFETY: clock_gettime and localtime_r into structures we own
    let (tm, ms) = unsafe {
        let mut ts: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts);
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&ts.tv_sec, &mut tm);
        (tm, ts.tv_nsec / 1_000_000)
    };
    eprintln!(
        "{:02}:{:02}:{:02}.{ms:03} beringia-audiod: {text}",
        tm.tm_hour, tm.tm_min, tm.tm_sec
    );
}

fn ms_bytes(ms: u32) -> usize {
    (RATE as u64 * ms as u64 / 1000) as usize * FRAME
}

fn ms_of(bytes: u64) -> u64 {
    bytes / FRAME as u64 * 1000 / RATE as u64
}

fn usage() -> ! {
    eprintln!(
        "usage: beringia-audiod [--instance N] [--device PATH] [--tee FILE] [--null] [--latency-ms MS]\n                       [--listen-vsock PORT | --listen-unix PATH]\n                       [--listen-mic-vsock PORT | --listen-mic-unix PATH] [--mic-on-demand 0|1]"
    );
    std::process::exit(2);
}

/// C's atoi: the leading digits (with a sign), 0 when there are none.
fn atoi(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, d) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let n: i64 = d
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |a, c| a.saturating_mul(10).saturating_add((c - b'0') as i64));
    if neg {
        -n
    } else {
        n
    }
}

/// Where the sound goes.
enum Sink {
    Socket(socket::Out),
    Null,
    Pulse {
        pa: Option<pulse::Pulse>,
        next_try: Instant,
        failures: u64,
        tlength: u32,
    },
}

impl Sink {
    /// Connected (or --null): true; not now: false.
    fn ready(&mut self) -> bool {
        match self {
            Sink::Socket(o) => o.accept_new(),
            Sink::Null => true,
            Sink::Pulse {
                pa,
                next_try,
                failures,
                tlength,
            } => {
                if pa.is_some() {
                    return true;
                }
                if Instant::now() < *next_try {
                    return false;
                }
                match pulse::Pulse::open(RATE as u32, BERINGIA_AUDIO_CHANNELS as u8, *tlength) {
                    Ok(p) => {
                        *pa = Some(p);
                        say(&format!(
                            "PulseAudio: playing ({RATE} Hz, {BERINGIA_AUDIO_CHANNELS} channels, {} ms buffer)",
                            *tlength as usize / FRAME * 1000 / RATE
                        ));
                        *failures = 0;
                        true
                    }
                    Err(e) => {
                        if *failures % 30 == 0 {
                            // once a minute while it stays away
                            say(&format!(
                                "PulseAudio: {e}; trying again every 2 s, the sound is dropped until then"
                            ));
                        }
                        *failures += 1;
                        *next_try = Instant::now() + RETRY;
                        false
                    }
                }
            }
        }
    }

    /// Play `b`: the bytes taken (PulseAudio takes them all, waiting for room), or None after the connection broke.
    fn play(&mut self, b: &[u8]) -> Option<usize> {
        match self {
            Sink::Socket(o) => o.play(b),
            Sink::Null => Some(b.len()),
            Sink::Pulse { pa, next_try, .. } => {
                let p = pa.as_mut()?;
                match p.write(b) {
                    Ok(()) => Some(b.len()),
                    Err(e) => {
                        say(&format!("PulseAudio: {e}; connecting again"));
                        *pa = None;
                        *next_try = Instant::now() + RETRY;
                        None
                    }
                }
            }
        }
    }

    fn latency_ms(&self) -> i64 {
        match self {
            Sink::Pulse { pa: Some(p), .. } => p.latency_ms().map_or(-1, |v| v as i64),
            _ => -1,
        }
    }

    fn close(&mut self) {
        match self {
            Sink::Socket(o) => o.drop_client("the run ended"),
            Sink::Pulse { pa, .. } => {
                if let Some(mut p) = pa.take() {
                    p.drain();
                }
            }
            Sink::Null => {}
        }
    }
}

fn open(path: &str, flags: libc::c_int, mode: libc::mode_t) -> std::io::Result<OwnedFd> {
    let c = std::ffi::CString::new(path).map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: open with a valid path
    let fd = unsafe { libc::open(c.as_ptr(), flags | libc::O_CLOEXEC, mode as libc::c_uint) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: open gave us this descriptor
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn query_mic_active(fd: libc::c_int) -> Option<bool> {
    let mut active: libc::c_int = 0;
    // SAFETY: valid device fd and out pointer for _IOR('B', 0x41, int)
    let r = unsafe { libc::ioctl(fd, BERINGIA_AUDIO_MIC_STATE_IOCTL as libc::c_ulong, &mut active) };
    (r == 0).then_some(active != 0)
}

fn main() {
    let (mut instance, mut device, mut tee_path, mut listen_unix, mut listen_mic_unix) =
        (0i64, None::<String>, None::<String>, None::<String>, None::<String>);
    let (mut null, mut latency, mut vsock, mut mic_vsock, mut mic_on_demand) = (false, 40i64, -1i64, -1i64, true);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let val = || args.get(i + 1).cloned().unwrap_or_else(|| usage());
        match args[i].as_str() {
            "--instance" => instance = atoi(&val()),
            "--device" => device = Some(val()),
            "--tee" => tee_path = Some(val()),
            "--null" => {
                null = true;
                i += 1;
                continue;
            }
            "--latency-ms" => latency = atoi(&val()),
            "--listen-vsock" => vsock = atoi(&val()),
            "--listen-unix" => listen_unix = Some(val()),
            "--listen-mic-vsock" => mic_vsock = atoi(&val()),
            "--listen-mic-unix" => listen_mic_unix = Some(val()),
            "--mic-on-demand" => mic_on_demand = atoi(&val()) != 0,
            _ => usage(),
        }
        i += 2;
    }
    if !(0..beringia_abi::BERINGIA_MAX_INSTANCES as i64).contains(&instance)
        || !(10..=300).contains(&latency)
        || (listen_unix.is_some() && vsock >= 0)
        || vsock > 0xffff_ffff
        || (listen_mic_unix.is_some() && mic_vsock >= 0)
        || mic_vsock > 0xffff_ffff
    {
        usage();
    }
    let device = device.unwrap_or_else(|| format!("/dev/beringia/{instance}/audio"));
    let keep = ms_bytes(latency as u32);

    // SAFETY: handlers that only store to an atomic; SIGPIPE ignored (sends use MSG_NOSIGNAL too)
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as *const () as usize;
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }

    let (fd, writable) = match open(&device, libc::O_RDWR | libc::O_NONBLOCK, 0) {
        Ok(f) => (f, true),
        Err(_) => (
            open(&device, libc::O_RDONLY | libc::O_NONBLOCK, 0).unwrap_or_else(|e| {
                say(&format!("{device}: {}", socket::os_text(&e)));
                std::process::exit(1);
            }),
            false,
        ),
    };
    let tee = tee_path.map(|p| {
        open(&p, libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC, 0o644).unwrap_or_else(|e| {
            say(&format!("{p}: {}", socket::os_text(&e)));
            std::process::exit(1);
        })
    });
    let mut sink = if vsock >= 0 {
        let o = socket::Out::vsock(vsock as u32).unwrap_or_else(|e| {
            say(&format!("AF_VSOCK port {vsock}: {}", socket::os_text(&e)));
            std::process::exit(1);
        });
        say(&format!("waiting for the Windows player on AF_VSOCK port {vsock}"));
        Sink::Socket(o)
    } else if let Some(p) = &listen_unix {
        if p.len() >= 108 {
            usage();
        }
        let o = socket::Out::unix(std::path::Path::new(p)).unwrap_or_else(|e| {
            say(&format!("{p}: {}", socket::os_text(&e)));
            std::process::exit(1);
        });
        say(&format!("waiting for the player on {p}"));
        Sink::Socket(o)
    } else if null {
        Sink::Null
    } else {
        Sink::Pulse {
            pa: None,
            next_try: Instant::now(),
            failures: 0,
            tlength: keep as u32,
        }
    };
    let mut mic = if mic_vsock >= 0 {
        let m = socket::MicIn::vsock(mic_vsock as u32).unwrap_or_else(|e| {
            say(&format!("AF_VSOCK mic port {mic_vsock}: {}", socket::os_text(&e)));
            std::process::exit(1);
        });
        say(&format!("waiting for Windows mic on AF_VSOCK port {mic_vsock}"));
        Some(m)
    } else if let Some(p) = &listen_mic_unix {
        if p.len() >= 108 {
            usage();
        }
        let m = socket::MicIn::unix(std::path::Path::new(p)).unwrap_or_else(|e| {
            say(&format!("{p}: {}", socket::os_text(&e)));
            std::process::exit(1);
        });
        say(&format!("waiting for mic on {p}"));
        Some(m)
    } else {
        None
    };
    if let Some(m) = mic.as_mut() {
        let active = if mic_on_demand {
            query_mic_active(fd.as_raw_fd()).unwrap_or(false)
        } else {
            true
        };
        m.set_active(active);
    }
    say(&format!("reading {device}"));

    let mut b = buffer::Backlog::new(BUF_BYTES, keep, 3 * keep, FRAME);
    let mut mic_buf = Vec::new();
    let (mut played, mut dropped, mut drops, mut recorded) = (0u64, 0u64, 0u64, 0u64);
    let mut next_report = Instant::now();
    let mut eof = false;
    while !STOP.load(Ordering::SeqCst) && !eof {
        let (listen, client) = match &sink {
            Sink::Socket(o) => (o.listen_fd(), o.client_fd()),
            _ => (-1, None),
        };
        let (mic_listen, mic_client) = match &mic {
            Some(m) => (m.listen_fd(), m.client_fd()),
            None => (-1, None),
        };
        let mut p = [
            libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN | libc::POLLPRI,
                revents: 0,
            },
            libc::pollfd {
                fd: listen,
                events: if listen >= 0 { libc::POLLIN } else { 0 },
                revents: 0,
            },
            libc::pollfd {
                fd: client.unwrap_or(-1),
                events: if client.is_some() && !b.held().is_empty() {
                    libc::POLLOUT
                } else {
                    0
                },
                revents: 0,
            },
            libc::pollfd {
                fd: mic_listen,
                events: if mic_listen >= 0 { libc::POLLIN } else { 0 },
                revents: 0,
            },
            libc::pollfd {
                fd: mic_client.unwrap_or(-1),
                events: if mic_client.is_some() { libc::POLLIN } else { 0 },
                revents: 0,
            },
        ];
        // SAFETY: poll on our own array (fds < 0 are ignored by poll(2))
        if unsafe { libc::poll(p.as_mut_ptr(), p.len() as libc::nfds_t, 1000) } < 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::EINTR) {
                say(&format!("poll: {}", socket::os_text(&e)));
                break;
            }
        }
        if let Some(m) = mic.as_mut() {
            if p[0].revents & libc::POLLPRI != 0 {
                let active = if mic_on_demand {
                    query_mic_active(fd.as_raw_fd()).unwrap_or(false)
                } else {
                    true
                };
                m.set_active(active);
            }
            m.accept_new();
            if mic_client.is_some() && m.client_fd() == mic_client && p[4].revents & libc::POLLIN != 0 {
                m.recv_frames(&mut mic_buf);
                if writable && !mic_buf.is_empty() {
                    // SAFETY: write whole PCM frames into /dev/beringia/<N>/audio
                    let w = unsafe { libc::write(fd.as_raw_fd(), mic_buf.as_ptr().cast(), mic_buf.len()) };
                    if w > 0 {
                        recorded += w as u64;
                    }
                }
            }
            if mic_client.is_some()
                && m.client_fd() == mic_client
                && p[4].revents & (libc::POLLHUP | libc::POLLERR) != 0
            {
                m.drop_client("went away");
            }
        }
        // take everything that is there, holding at most 3 x MS of it
        loop {
            let room = b.spare();
            // SAFETY: read into our buffer's spare room
            let r = unsafe { libc::read(fd.as_raw_fd(), room.as_mut_ptr().cast(), room.len()) };
            if r == 0 {
                eof = true;
                break;
            }
            if r < 0 {
                let e = std::io::Error::last_os_error();
                if !matches!(e.raw_os_error(), Some(libc::EAGAIN) | Some(libc::EINTR)) {
                    say(&format!("read: {}", socket::os_text(&e)));
                }
                break;
            }
            let d = b.commit(r as usize);
            if d > 0 {
                dropped += d as u64;
                if drops % 100 == 0 {
                    say(&format!(
                        "behind: dropped the oldest {} ms ({} drops so far)",
                        d / FRAME * 1000 / RATE,
                        drops + 1
                    ));
                }
                drops += 1;
            }
            if b.is_full() {
                break;
            }
        }
        if let Sink::Socket(o) = &mut sink {
            o.accept_new(); // a player may connect while macOS is silent
                            // the player polled went away (not one that replaced it since)
            if client.is_some() && o.client_fd() == client && p[2].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                o.drop_client("went away");
            }
        }
        if b.held().is_empty() {
            continue;
        }
        if !sink.ready() {
            // connected at the first sound, not while macOS is silent; nobody to play it to: what plays later is current
            dropped += b.held().len() as u64;
            let all = b.held().len();
            b.consume(all);
            continue;
        }
        let took = match sink.play(b.held()) {
            Some(k) => {
                played += k as u64;
                k
            }
            None => {
                dropped += b.held().len() as u64;
                b.held().len()
            }
        };
        if let Some(t) = &tee {
            if took > 0 {
                // SAFETY: write from our buffer
                let w = unsafe { libc::write(t.as_raw_fd(), b.held().as_ptr().cast(), took) };
                if w != took as isize {
                    say(&format!("tee: {}", socket::os_text(&std::io::Error::last_os_error())));
                }
            }
        }
        b.consume(took);
        // every 10 s of sound: what was played, what was dropped, and PulseAudio's own latency
        if Instant::now() >= next_report {
            say(&format!(
                "played {} ms, dropped {} ms in {drops} drops; PulseAudio latency {} ms",
                ms_of(played),
                ms_of(dropped),
                sink.latency_ms()
            ));
            next_report = Instant::now() + Duration::from_secs(10);
        }
    }
    sink.close();
    if let Some(m) = mic.as_mut() {
        m.drop_client("the run ended");
    }
    say(&format!(
        "{}; played {} ms, dropped {} ms, recorded {} ms",
        if eof { "end of the run" } else { "stopped" },
        ms_of(played),
        ms_of(dropped),
        ms_of(recorded)
    ));
}
