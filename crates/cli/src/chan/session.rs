// SPDX-License-Identifier: GPL-2.0-only
//! One session over the multiplexer: `exec`, `console`, `ping`. Frames to and from it, the local terminal, signals.
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Instant;

use super::mux::{await_hello, connect};
use super::proto::{self, field, frame, u32_at, Parser};
use super::Target;

const CHUNK: usize = 32768;

/// The signal pipe's write end, for the handler.
static SIG_W: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(n: libc::c_int) {
    let fd = SIG_W.load(Ordering::SeqCst);
    if fd >= 0 {
        let b = n as u8;
        // SAFETY: write(2) is async-signal-safe; one byte from the stack
        unsafe { libc::write(fd, (&b as *const u8).cast(), 1) };
    }
}

const HANDLED: [libc::c_int; 5] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT, libc::SIGWINCH];

const SIGNALS: &[(&str, libc::c_int)] = &[
    ("HUP", libc::SIGHUP),
    ("INT", libc::SIGINT),
    ("QUIT", libc::SIGQUIT),
    ("ILL", libc::SIGILL),
    ("TRAP", libc::SIGTRAP),
    ("ABRT", libc::SIGABRT),
    ("BUS", libc::SIGBUS),
    ("FPE", libc::SIGFPE),
    ("KILL", libc::SIGKILL),
    ("USR1", libc::SIGUSR1),
    ("SEGV", libc::SIGSEGV),
    ("USR2", libc::SIGUSR2),
    ("PIPE", libc::SIGPIPE),
    ("ALRM", libc::SIGALRM),
    ("TERM", libc::SIGTERM),
    ("STKFLT", libc::SIGSTKFLT),
    ("CHLD", libc::SIGCHLD),
    ("CONT", libc::SIGCONT),
    ("STOP", libc::SIGSTOP),
    ("TSTP", libc::SIGTSTP),
    ("TTIN", libc::SIGTTIN),
    ("TTOU", libc::SIGTTOU),
    ("URG", libc::SIGURG),
    ("XCPU", libc::SIGXCPU),
    ("XFSZ", libc::SIGXFSZ),
    ("VTALRM", libc::SIGVTALRM),
    ("PROF", libc::SIGPROF),
    ("WINCH", libc::SIGWINCH),
    ("IO", libc::SIGIO),
    ("PWR", libc::SIGPWR),
    ("SYS", libc::SIGSYS),
];

/// macOS's signal, by name, as Linux's exit status: 128 + its number here (255 for one Linux has not).
pub fn linux_signal_status(name: &str) -> i32 {
    SIGNALS.iter().find(|(n, _)| *n == name).map_or(255, |(_, s)| 128 + s)
}

fn signal_name(n: libc::c_int) -> &'static str {
    SIGNALS.iter().find(|(_, s)| *s == n).map_or("TERM", |(name, _)| name)
}

/// The terminal's rows and columns (stdout, stdin, stderr), else 24 by 80.
pub fn terminal_size() -> (u16, u16) {
    for fd in [1, 0, 2] {
        // SAFETY: TIOCGWINSZ into a winsize
        unsafe {
            let mut ws: libc::winsize = std::mem::zeroed();
            if libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_row > 0 {
                return (ws.ws_row, ws.ws_col);
            }
        }
    }
    (24, 80)
}

/// What a session asks for.
pub struct Request<'a> {
    pub argv: &'a [String],
    pub env: &'a [String],
    pub user: Option<&'a str>,
    pub cwd: Option<&'a str>,
    pub pty: bool,
}

/// OPEN's fields.
pub fn session_fields(r: &Request) -> Vec<u8> {
    let mut f = Vec::new();
    for a in r.argv {
        f.extend(field(proto::T_ARG, a.as_bytes()));
    }
    for e in r.env {
        f.extend(field(proto::T_ENV, e.as_bytes()));
    }
    if let Some(u) = r.user.filter(|u| !u.is_empty()) {
        f.extend(field(proto::T_USER, u.as_bytes()));
    }
    if let Some(c) = r.cwd.filter(|c| !c.is_empty()) {
        f.extend(field(proto::T_CWD, c.as_bytes()));
    }
    if r.pty {
        let (rows, cols) = terminal_size();
        let term = std::env::var("TERM")
            .ok()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "xterm-256color".into());
        let mut p = rows.to_le_bytes().to_vec();
        p.extend_from_slice(&cols.to_le_bytes());
        p.extend_from_slice(term.as_bytes());
        f.extend(field(proto::T_PTY, &p));
    }
    f.extend(field(proto::T_WINDOW, &proto::WINDOW_DEFAULT.to_le_bytes()));
    f
}

struct Session {
    sock: UnixStream,
    parser: Parser,
    pty: bool,
    stdin_open: bool,
    /// stdin bytes the daemon lets us send (from OPENED)
    in_window: u32,
    opened: bool,
    /// output bytes written here since our last WINDOW
    credit: u32,
    ints: Vec<Instant>,
    saved_tty: Option<libc::termios>,
}

/// Write all of data to fd; EPIPE as an error.
fn write_fd(fd: i32, mut data: &[u8]) -> std::io::Result<()> {
    while !data.is_empty() {
        // SAFETY: a write from a live slice
        let n = unsafe { libc::write(fd, data.as_ptr().cast(), data.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            if e.kind() == std::io::ErrorKind::WouldBlock {
                let mut p = libc::pollfd {
                    fd,
                    events: libc::POLLOUT,
                    revents: 0,
                };
                // SAFETY: one pollfd
                unsafe { libc::poll(&mut p, 1, -1) };
                continue;
            }
            return Err(e);
        }
        data = &data[n as usize..];
    }
    Ok(())
}

impl Session {
    fn send(&mut self, data: &[u8]) -> Result<(), String> {
        self.sock
            .write_all(data)
            .map_err(|_| "the connection to the multiplexer was lost".to_string())
    }

    fn restore_tty(&mut self) {
        if let Some(t) = self.saved_tty.take() {
            // SAFETY: the attributes read from this terminal before
            unsafe { libc::tcsetattr(0, libc::TCSADRAIN, &t) };
        }
    }

    fn run(&mut self, fields: &[u8]) -> Result<i32, String> {
        self.send(&frame(proto::OPEN, 1, fields, 0))?;
        if !self.stdin_open {
            self.send(&frame(proto::EOF, 1, &[], proto::STDIN))?;
        }
        // SAFETY: isatty, tcgetattr, cfmakeraw and tcsetattr on stdin, with termios of our own
        unsafe {
            if self.pty && libc::isatty(0) == 1 {
                let mut t: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(0, &mut t) == 0 {
                    self.saved_tty = Some(t);
                    let mut raw = t;
                    libc::cfmakeraw(&mut raw);
                    libc::tcsetattr(0, libc::TCSAFLUSH, &raw);
                }
            }
        }
        let mut p = [0i32; 2];
        // SAFETY: a pipe into an array of two
        if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            self.restore_tty();
            return Err("pipe failed".into());
        }
        SIG_W.store(p[1], Ordering::SeqCst);
        // SAFETY: a handler that only writes a byte to the pipe
        unsafe {
            for s in HANDLED {
                let mut sa: libc::sigaction = std::mem::zeroed();
                sa.sa_sigaction = on_signal as *const () as usize;
                libc::sigemptyset(&mut sa.sa_mask);
                libc::sigaction(s, &sa, std::ptr::null_mut());
            }
        }
        let r = self.event_loop(p[0]);
        // SAFETY: the default actions back, then the pipe closed
        unsafe {
            for s in HANDLED {
                libc::signal(s, libc::SIG_DFL);
            }
            SIG_W.store(-1, Ordering::SeqCst);
            libc::close(p[0]);
            libc::close(p[1]);
        }
        self.restore_tty();
        r
    }

    fn on_signal(&mut self, n: libc::c_int) -> Result<Option<i32>, String> {
        if n == libc::SIGWINCH {
            if self.pty {
                let (rows, cols) = terminal_size();
                let mut p = rows.to_le_bytes().to_vec();
                p.extend_from_slice(&cols.to_le_bytes());
                self.send(&frame(proto::RESIZE, 1, &p, 0))?;
            }
            return Ok(None);
        }
        self.send(&frame(proto::SIGNAL, 1, signal_name(n).as_bytes(), 0))?;
        if n == libc::SIGTERM || n == libc::SIGHUP {
            self.send(&frame(proto::CLOSE, 1, &[], 0))?;
            return Ok(Some(128 + n));
        }
        if n == libc::SIGINT {
            // a command that ignores SIGINT: the third Ctrl-C within two seconds gives up on it
            let now = Instant::now();
            self.ints.retain(|t| now.duration_since(*t).as_secs_f64() < 2.0);
            self.ints.push(now);
            if self.ints.len() >= 3 {
                self.send(&frame(proto::CLOSE, 1, &[], 0))?;
                let _ = write_fd(2, b"\r\nberingia: session abandoned\r\n");
                return Ok(Some(130));
            }
        }
        Ok(None)
    }

    fn output(&mut self, fd: i32, data: &[u8]) -> Result<Option<i32>, String> {
        if write_fd(fd, data).is_err() {
            self.send(&frame(proto::CLOSE, 1, &[], 0))?;
            return Ok(Some(128 + libc::SIGPIPE));
        }
        self.credit += data.len() as u32;
        if self.credit >= proto::WINDOW_DEFAULT / 2 {
            let c = self.credit;
            self.send(&frame(proto::WINDOW, 1, &c.to_le_bytes(), 0))?;
            self.credit = 0;
        }
        Ok(None)
    }

    fn event_loop(&mut self, sigr: i32) -> Result<i32, String> {
        let mut buf = vec![0u8; 262_144];
        loop {
            let mut fds = vec![
                libc::pollfd {
                    fd: self.sock.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: sigr,
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let stdin = self.stdin_open && self.opened && self.in_window > 0;
            if stdin {
                fds.push(libc::pollfd {
                    fd: 0,
                    events: libc::POLLIN,
                    revents: 0,
                });
            }
            // SAFETY: a vector of pollfd of the length given
            let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
            let got = |i: usize| r > 0 && fds.get(i).is_some_and(|p| p.revents != 0);
            // the signals caught, whether or not poll was interrupted
            let mut sigs = [0u8; 64];
            // SAFETY: a read into a buffer of our own, from a non-blocking pipe
            let n = unsafe { libc::read(sigr, sigs.as_mut_ptr().cast(), sigs.len()) };
            for &s in sigs.iter().take(n.max(0) as usize) {
                if let Some(status) = self.on_signal(s as libc::c_int)? {
                    return Ok(status);
                }
            }
            if stdin && got(2) {
                let want = CHUNK.min(self.in_window as usize);
                // SAFETY: a read into a buffer of at least want bytes
                let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), want) };
                if n > 0 {
                    self.in_window -= n as u32;
                    let data = buf[..n as usize].to_vec();
                    self.send(&frame(proto::DATA, 1, &data, proto::STDIN))?;
                } else if n == 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    self.stdin_open = false;
                    self.send(&frame(proto::EOF, 1, &[], proto::STDIN))?;
                }
            }
            if !got(0) {
                continue;
            }
            let n = match self.sock.read(&mut buf) {
                Ok(0) | Err(_) => return Err("the connection to the multiplexer was lost".into()),
                Ok(n) => n,
            };
            self.parser.feed(&buf[..n]);
            for f in self.parser.frames()? {
                if f.sid != 1 {
                    continue;
                }
                match f.kind {
                    proto::OPENED => {
                        self.in_window = u32_at(&f.payload, 4);
                        self.opened = true;
                    }
                    proto::DATA => {
                        let fd = if f.flags == proto::STDERR { 2 } else { 1 };
                        if let Some(status) = self.output(fd, &f.payload)? {
                            return Ok(status);
                        }
                    }
                    proto::WINDOW => self.in_window = self.in_window.saturating_add(u32_at(&f.payload, 0)),
                    proto::EXIT => {
                        let how = f.payload.first().copied().unwrap_or(proto::FAILED);
                        let code = u32_at(&f.payload, 4) as i32;
                        let text = String::from_utf8_lossy(f.payload.get(8..).unwrap_or(&[])).into_owned();
                        self.restore_tty();
                        return Ok(match how {
                            proto::EXITED => code,
                            proto::SIGNALED => linux_signal_status(&text),
                            _ => {
                                eprintln!("beringia: {text}");
                                if 0 < code && code < 256 {
                                    code
                                } else {
                                    255
                                }
                            }
                        });
                    }
                    _ => {}
                }
            }
        }
    }
}

fn session(t: &Target, r: &Request, forward_stdin: bool) -> Result<i32, String> {
    let mut sock = connect(t)?;
    let (_, parser) = await_hello(&mut sock, t.wait)?;
    let mut s = Session {
        sock,
        parser,
        pty: r.pty,
        stdin_open: forward_stdin,
        in_window: 0,
        opened: false,
        credit: 0,
        ints: Vec::new(),
        saved_tty: None,
    };
    s.run(&session_fields(r))
}

/// The status to exit with: a command's, or 255 with the message when the channel failed.
pub fn status(r: Result<i32, String>) -> Result<u8, (u8, String)> {
    match r {
        Ok(code) => Ok((code & 0xff) as u8),
        Err(e) => Err((255, e)),
    }
}

/// `exec`: a command, its status.
pub fn cmd_exec(
    t: &Target,
    command: &[String],
    env: &[String],
    user: Option<&str>,
    cwd: Option<&str>,
    tty: bool,
    no_stdin: bool,
) -> Result<u8, (u8, String)> {
    let argv = match command.first() {
        Some(a) if a == "--" => &command[1..],
        _ => command,
    };
    if argv.is_empty() {
        return Err((2, "exec needs a command".into()));
    }
    if let Some(e) = env.iter().find(|e| !e.contains('=')) {
        return Err((2, format!("-e wants NAME=VALUE, not '{e}'")));
    }
    status(session(
        t,
        &Request {
            argv,
            env,
            user,
            cwd,
            pty: tty,
        },
        !no_stdin,
    ))
}

/// `console`: the user's login shell on a pty.
pub fn cmd_console(t: &Target, user: Option<&str>, cwd: Option<&str>) -> Result<u8, (u8, String)> {
    status(session(
        t,
        &Request {
            argv: &[],
            env: &[],
            user,
            cwd,
            pty: true,
        },
        true,
    ))
}

/// `ping`: what answered on macOS's end, and how long it took.
pub fn cmd_ping(t: &Target) -> Result<u8, (u8, String)> {
    let mut sock = connect(t).map_err(|e| (255, e))?;
    let t0 = Instant::now();
    let (info, _) = await_hello(&mut sock, t.wait).map_err(|e| (255, e))?;
    println!("{info} ({:.0} ms)", t0.elapsed().as_secs_f64() * 1000.0);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_signals_become_linux_statuses() {
        assert_eq!(linux_signal_status("TERM"), 143);
        assert_eq!(linux_signal_status("KILL"), 137);
        assert_eq!(linux_signal_status("INFO"), 255);
    }

    #[test]
    fn open_carries_argv_env_user_cwd_and_window() {
        let argv = ["a".to_string(), "b c".to_string()];
        let env = ["X=1".to_string()];
        let f = session_fields(&Request {
            argv: &argv,
            env: &env,
            user: Some("u"),
            cwd: Some("/"),
            pty: false,
        });
        let mut want = field(proto::T_ARG, b"a");
        want.extend(field(proto::T_ARG, b"b c"));
        want.extend(field(proto::T_ENV, b"X=1"));
        want.extend(field(proto::T_USER, b"u"));
        want.extend(field(proto::T_CWD, b"/"));
        want.extend(field(proto::T_WINDOW, &proto::WINDOW_DEFAULT.to_le_bytes()));
        assert_eq!(f, want);
    }
}
