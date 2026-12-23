// SPDX-License-Identifier: GPL-2.0-only
//! beringia-chand: the console channel's macOS daemon (native/include/beringia/chan.h, tools/beringia/README.md).
//!
//! Opens /dev/beringia-chan (or listens on a Unix socket with -l, for tests without macOS) and multiplexes
//! interactive and batch sessions over the framed protocol. A reset on the host side comes back as ECONNRESET from read
//! or write at the exact stream boundary; a new -l connection does the same. Either way every session is abandoned and
//! the daemon greets the new stream with HELLO.
//!
//! One thread and select(): poll() on macOS goes through kqueue, which a kext's character device need not support.
#![allow(non_upper_case_globals)]

use beringia_abi::{
    bch_how_BCH_EXITED, bch_how_BCH_FAILED, bch_how_BCH_SIGNALED, bch_stream_BCH_STDIN, bch_stream_BCH_STDOUT,
    bch_tag_BCH_T_ARG, bch_tag_BCH_T_CWD, bch_tag_BCH_T_ENV, bch_tag_BCH_T_PTY, bch_tag_BCH_T_USER,
    bch_tag_BCH_T_WINDOW, bch_type_BCH_CLOSE, bch_type_BCH_DATA, bch_type_BCH_EOF, bch_type_BCH_EXIT,
    bch_type_BCH_HELLO, bch_type_BCH_OPEN, bch_type_BCH_OPENED, bch_type_BCH_RESIZE, bch_type_BCH_SIGNAL,
    bch_type_BCH_WINDOW, BCH_HDR, BCH_HELLO_REPLY, BCH_MAGIC, BCH_MAX_PAYLOAD, BCH_VERSION, BCH_WINDOW_DEFAULT,
};
use std::collections::VecDeque;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicI32, Ordering};

const CHUNK: usize = 32768;
const TXQ_HIGH: usize = 512 * 1024;
const MAX_SESSIONS: usize = 64;
const MAX_FIELDS: usize = 4096;
const LINGER_MS: u64 = 1000;
const KILL_MS: u64 = 2000;
const REOPEN_MS: u64 = 2000;

const BCH_HDR_LEN: usize = BCH_HDR as usize;
const BCH_MAX_LEN: usize = BCH_MAX_PAYLOAD as usize;
const BCH_MAGIC_U16: u16 = BCH_MAGIC as u16;

static SIGPIPE_WR: AtomicI32 = AtomicI32::new(-1);
static STOP_REQUESTED: AtomicI32 = AtomicI32::new(0);

extern "C" {
    static mut environ: *mut *mut c_char;
}

extern "C" fn on_signal(sig: c_int) {
    // SAFETY: errno, AtomicI32, and write() to a nonblocking pipe are async-signal-safe.
    unsafe {
        let saved = errno_get();
        if sig == libc::SIGTERM || sig == libc::SIGINT {
            STOP_REQUESTED.store(1, Ordering::Relaxed);
        }
        let fd = SIGPIPE_WR.load(Ordering::Relaxed);
        if fd >= 0 {
            let b = sig as u8;
            let _ = libc::write(fd, &b as *const u8 as *const c_void, 1);
        }
        errno_set(saved);
    }
}

#[cfg(target_os = "macos")]
unsafe fn errno_ptr() -> *mut c_int {
    libc::__error()
}

#[cfg(not(target_os = "macos"))]
unsafe fn errno_ptr() -> *mut c_int {
    libc::__errno_location()
}

unsafe fn errno_get() -> c_int {
    *errno_ptr()
}

unsafe fn errno_set(e: c_int) {
    *errno_ptr() = e;
}

fn err_str(e: c_int) -> String {
    std::io::Error::from_raw_os_error(e).to_string()
}

fn now_ms() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: valid timespec pointer.
    unsafe {
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
    }
    (ts.tv_sec as u64) * 1000 + (ts.tv_nsec as u64) / 1_000_000
}

fn stamp_now() -> String {
    let mut t: libc::time_t = 0;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let mut buf = [0u8; 32];
    unsafe {
        libc::time(&mut t);
        libc::localtime_r(&t, &mut tm);
        let fmt = b"%Y-%m-%d %H:%M:%S\0";
        let n = libc::strftime(
            buf.as_mut_ptr() as *mut c_char,
            buf.len(),
            fmt.as_ptr() as *const c_char,
            &tm,
        );
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

fn log_msg(msg: &str) {
    eprintln!("{} beringia-chand: {msg}", stamp_now());
}

fn set_flags(fd: c_int, nonblock: bool) {
    unsafe {
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        if nonblock {
            let fl = libc::fcntl(fd, libc::F_GETFL);
            if fl >= 0 {
                libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
            }
        }
    }
}

fn close_fd(fd: &mut c_int) {
    if *fd >= 0 {
        unsafe { libc::close(*fd) };
        *fd = -1;
    }
}

const SIGNALS: &[(&str, c_int)] = &[
    ("HUP", libc::SIGHUP),
    ("INT", libc::SIGINT),
    ("QUIT", libc::SIGQUIT),
    ("KILL", libc::SIGKILL),
    ("TERM", libc::SIGTERM),
    ("USR1", libc::SIGUSR1),
    ("USR2", libc::SIGUSR2),
    ("ALRM", libc::SIGALRM),
    ("PIPE", libc::SIGPIPE),
    ("CONT", libc::SIGCONT),
    ("STOP", libc::SIGSTOP),
    ("TSTP", libc::SIGTSTP),
    ("WINCH", libc::SIGWINCH),
    ("ABRT", libc::SIGABRT),
    ("SEGV", libc::SIGSEGV),
    ("BUS", libc::SIGBUS),
    ("ILL", libc::SIGILL),
    ("FPE", libc::SIGFPE),
    ("TRAP", libc::SIGTRAP),
    ("SYS", libc::SIGSYS),
    ("XCPU", libc::SIGXCPU),
    ("XFSZ", libc::SIGXFSZ),
    ("TTIN", libc::SIGTTIN),
    ("TTOU", libc::SIGTTOU),
    ("URG", libc::SIGURG),
    ("PROF", libc::SIGPROF),
    ("VTALRM", libc::SIGVTALRM),
    ("IO", libc::SIGIO),
];

fn sig_number(name: &str) -> Option<c_int> {
    SIGNALS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

fn sig_name(sig: c_int) -> String {
    SIGNALS
        .iter()
        .find(|(_, s)| *s == sig)
        .map(|(n, _)| (*n).to_string())
        .unwrap_or_else(|| format!("SIG{sig}"))
}

#[derive(Default, Debug, PartialEq, Eq)]
struct OpenReq {
    argv: Vec<Vec<u8>>,
    env: Vec<Vec<u8>>,
    user: Option<Vec<u8>>,
    cwd: Option<Vec<u8>>,
    term: Option<Vec<u8>>,
    pty: bool,
    rows: u16,
    cols: u16,
    window: u32,
}

fn parse_open_req(mut p: &[u8]) -> Result<OpenReq, &'static str> {
    let mut r = OpenReq {
        window: BCH_WINDOW_DEFAULT,
        ..Default::default()
    };
    while !p.is_empty() {
        if p.len() < 5 {
            return Err("truncated field");
        }
        let tag = p[0] as u32;
        let n = u32::from_le_bytes(p[1..5].try_into().unwrap()) as usize;
        p = &p[5..];
        if n > p.len() {
            return Err("truncated field");
        }
        let val = &p[..n];
        p = &p[n..];
        let has_nul = |b: &[u8]| b.contains(&0);
        match tag {
            x if x == bch_tag_BCH_T_ARG => {
                if has_nul(val) {
                    return Err("NUL in field");
                }
                if r.argv.len() + r.env.len() >= MAX_FIELDS {
                    return Err("too many arguments");
                }
                r.argv.push(val.to_vec());
            }
            x if x == bch_tag_BCH_T_ENV => {
                if has_nul(val) {
                    return Err("NUL in field");
                }
                if r.argv.len() + r.env.len() >= MAX_FIELDS {
                    return Err("too many environment entries");
                }
                if !val.contains(&b'=') {
                    return Err("environment entry without '='");
                }
                r.env.push(val.to_vec());
            }
            x if x == bch_tag_BCH_T_USER => {
                if has_nul(val) {
                    return Err("NUL in field");
                }
                r.user = Some(val.to_vec());
            }
            x if x == bch_tag_BCH_T_CWD => {
                if has_nul(val) {
                    return Err("NUL in field");
                }
                r.cwd = Some(val.to_vec());
            }
            x if x == bch_tag_BCH_T_PTY => {
                if val.len() < 4 || has_nul(&val[4..]) {
                    return Err("bad pty field");
                }
                r.pty = true;
                r.rows = u16::from_le_bytes(val[0..2].try_into().unwrap());
                r.cols = u16::from_le_bytes(val[2..4].try_into().unwrap());
                r.term = Some(val[4..].to_vec());
            }
            x if x == bch_tag_BCH_T_WINDOW => {
                if val.len() != 4 {
                    return Err("bad window field");
                }
                r.window = u32::from_le_bytes(val.try_into().unwrap());
            }
            _ => {}
        }
    }
    Ok(r)
}

#[derive(Default)]
struct ByteBuf {
    data: Vec<u8>,
    off: usize,
}

impl ByteBuf {
    fn len(&self) -> usize {
        self.data.len() - self.off
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn as_slice(&self) -> &[u8] {
        &self.data[self.off..]
    }

    fn put(&mut self, bytes: &[u8]) {
        if self.off >= 4096 && self.off * 2 >= self.data.len() {
            self.data.drain(..self.off);
            self.off = 0;
        }
        self.data.extend_from_slice(bytes);
    }

    fn drop_front(&mut self, n: usize) {
        self.off += n;
        if self.off == self.data.len() {
            self.data.clear();
            self.off = 0;
        }
    }

    fn clear(&mut self) {
        self.data.clear();
        self.off = 0;
    }
}

struct Session {
    id: u32,
    pid: libc::pid_t,
    reaped: bool,
    status: c_int,
    abandoned: bool,
    killed: bool,
    pty: c_int,
    wfd: c_int,
    rfd: [c_int; 2],
    inq: VecDeque<u8>,
    in_eof: bool,
    in_window: u32,
    in_credit: u32,
    out_window: u64,
    reaped_at: u64,
    last_out: u64,
    hup_at: u64,
}

impl Session {
    fn close_fds(&mut self) {
        if self.pty >= 0 {
            close_fd(&mut self.pty);
            self.wfd = -1;
            self.rfd = [-1, -1];
        } else {
            close_fd(&mut self.wfd);
            close_fd(&mut self.rfd[0]);
            close_fd(&mut self.rfd[1]);
        }
    }

    fn abandon(&mut self, verbose: bool) -> bool {
        if self.abandoned {
            return self.reaped;
        }
        self.abandoned = true;
        self.close_fds();
        if self.reaped {
            return true;
        }
        if verbose {
            log_msg(&format!("session {} (pid {}) abandoned", self.id, self.pid));
        }
        unsafe {
            libc::kill(-self.pid, libc::SIGHUP);
            libc::kill(-self.pid, libc::SIGCONT);
        }
        self.hup_at = now_ms();
        false
    }

    fn stdin_end(&mut self, verbose: bool) {
        if self.wfd < 0 {
            return;
        }
        if self.pty >= 0 {
            let mut eof: u8 = 4;
            unsafe {
                let mut t: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(self.pty, &mut t) == 0 && t.c_cc[libc::VEOF] != libc::_POSIX_VDISABLE {
                    eof = t.c_cc[libc::VEOF];
                }
                if libc::write(self.pty, &eof as *const u8 as *const c_void, 1) < 0 && verbose {
                    log_msg(&format!("session {}: VEOF: {}", self.id, err_str(errno_get())));
                }
            }
            self.wfd = -1;
        } else {
            close_fd(&mut self.wfd);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close_fds();
    }
}

struct Daemon {
    verbose: bool,
    default_user: String,
    chan_path: String,
    listen_path: Option<String>,
    listen_fd: c_int,
    chan: c_int,
    chan_retry_at: u64,
    last_open_errno: c_int,
    rxq: ByteBuf,
    txq: ByteBuf,
    sessions: Vec<Session>,
}

impl Daemon {
    fn new(verbose: bool, default_user: String, chan_path: String, listen_path: Option<String>) -> Self {
        Self {
            verbose,
            default_user,
            chan_path,
            listen_path,
            listen_fd: -1,
            chan: -1,
            chan_retry_at: 0,
            last_open_errno: -1,
            rxq: ByteBuf::default(),
            txq: ByteBuf::default(),
            sessions: Vec::new(),
        }
    }

    fn send_frame(&mut self, ty: u32, flags: u32, sid: u32, payload: &[u8]) {
        let mut h = [0u8; BCH_HDR_LEN];
        h[0..2].copy_from_slice(&BCH_MAGIC_U16.to_le_bytes());
        h[2] = ty as u8;
        h[3] = flags as u8;
        h[4..8].copy_from_slice(&sid.to_le_bytes());
        h[8..12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        self.txq.put(&h);
        if !payload.is_empty() {
            self.txq.put(payload);
        }
    }

    fn send_hello(&mut self, want_reply: bool) {
        let mut u: libc::utsname = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::uname(&mut u) };
        let (sysname, release, nodename) = if rc == 0 {
            let s = |a: &[c_char]| unsafe { CStr::from_ptr(a.as_ptr()) }.to_string_lossy().into_owned();
            (s(&u.sysname), s(&u.release), s(&u.nodename))
        } else {
            (String::new(), String::new(), String::new())
        };
        let mut text = format!("beringia-chand {BCH_VERSION}; {sysname} {release}; {nodename}");
        if text.len() > 199 {
            text.truncate(199);
            while !text.is_char_boundary(text.len()) {
                text.pop();
            }
        }
        let mut p = Vec::with_capacity(8 + text.len());
        p.extend_from_slice(&BCH_VERSION.to_le_bytes());
        p.extend_from_slice(&(if want_reply { BCH_HELLO_REPLY } else { 0 }).to_le_bytes());
        p.extend_from_slice(text.as_bytes());
        self.send_frame(bch_type_BCH_HELLO, 0, 0, &p);
    }

    fn send_window(&mut self, sid: u32, n: u32) {
        self.send_frame(bch_type_BCH_WINDOW, 0, sid, &n.to_le_bytes());
    }

    fn send_exit(&mut self, sid: u32, how: u32, code: i32, text: Option<&[u8]>) {
        let t = text.unwrap_or(&[]);
        let n = t.len().min(256);
        let mut p = Vec::with_capacity(8 + n);
        p.push(how as u8);
        p.extend_from_slice(&[0u8; 3]);
        p.extend_from_slice(&(code as u32).to_le_bytes());
        p.extend_from_slice(&t[..n]);
        self.send_frame(bch_type_BCH_EXIT, 0, sid, &p);
    }

    fn abandon_all(&mut self) {
        let verbose = self.verbose;
        self.sessions.retain_mut(|s| !s.abandon(verbose));
    }

    fn write_stdin(&mut self, idx: usize) {
        let s = &mut self.sessions[idx];
        while s.wfd >= 0 && !s.inq.is_empty() {
            let (slice, _) = s.inq.as_slices();
            let n = unsafe { libc::write(s.wfd, slice.as_ptr() as *const c_void, slice.len()) };
            if n < 0 {
                let e = unsafe { errno_get() };
                if e == libc::EINTR {
                    continue;
                }
                if e == libc::EAGAIN {
                    return;
                }
                s.in_credit += s.inq.len() as u32;
                s.inq.clear();
                if s.pty < 0 {
                    close_fd(&mut s.wfd);
                } else {
                    s.wfd = -1;
                }
                break;
            }
            let n = n as usize;
            s.inq.drain(..n);
            s.in_credit += n as u32;
        }
        let credit = if s.in_credit >= s.in_window / 2 || (s.wfd < 0 && s.in_credit != 0) {
            let c = s.in_credit;
            s.in_credit = 0;
            Some(c)
        } else {
            None
        };
        if s.in_eof && s.inq.is_empty() {
            s.stdin_end(self.verbose);
        }
        let sid = s.id;
        if let Some(c) = credit {
            self.send_window(sid, c);
        }
    }

    fn sess_open(&mut self, sid: u32, payload: &[u8]) {
        if sid == 0 || self.sessions.iter().any(|s| s.id == sid) {
            log_msg(&format!(
                "OPEN for session {sid}, which {}",
                if sid != 0 { "is open already" } else { "is reserved" }
            ));
            return;
        }
        if self.sessions.len() >= MAX_SESSIONS {
            self.send_exit(sid, bch_how_BCH_FAILED, 1, Some(b"too many sessions"));
            return;
        }
        let req = match parse_open_req(payload) {
            Ok(r) => r,
            Err(e) => {
                self.send_exit(sid, bch_how_BCH_FAILED, 1, Some(e.as_bytes()));
                return;
            }
        };

        let target_user_c = match req.user.as_deref() {
            Some(u) if !u.is_empty() => CString::new(u).unwrap(),
            _ => CString::new(self.default_user.as_str()).unwrap(),
        };
        let pw_copy = unsafe {
            let mut pw = libc::getpwnam(target_user_c.as_ptr());
            if pw.is_null() && req.user.as_deref().is_none_or(|u| u.is_empty()) {
                pw = libc::getpwuid(libc::geteuid());
            }
            if pw.is_null() {
                None
            } else {
                let name = CStr::from_ptr((*pw).pw_name).to_owned();
                let dir = CStr::from_ptr((*pw).pw_dir).to_owned();
                let shell = if (*pw).pw_shell.is_null() {
                    CString::new("/bin/sh").unwrap()
                } else {
                    CStr::from_ptr((*pw).pw_shell).to_owned()
                };
                Some((name, (*pw).pw_uid, (*pw).pw_gid, dir, shell))
            }
        };
        let Some((pw_name, pw_uid, pw_gid, pw_dir, pw_shell)) = pw_copy else {
            let msg = format!("no user {}", target_user_c.to_string_lossy());
            self.send_exit(sid, bch_how_BCH_FAILED, 1, Some(msg.as_bytes()));
            return;
        };
        let euid = unsafe { libc::geteuid() };
        if euid != 0 && pw_uid != euid {
            let msg = format!(
                "cannot run as {}: the daemon does not run as root",
                pw_name.to_string_lossy()
            );
            self.send_exit(sid, bch_how_BCH_FAILED, 1, Some(msg.as_bytes()));
            return;
        }

        let mut ep = [-1 as c_int; 2];
        let mut in_p = [-1 as c_int; 2];
        let mut out_p = [-1 as c_int; 2];
        let mut err_p = [-1 as c_int; 2];
        let mut master: c_int = -1;

        let close_pipes =
            |ep: &mut [c_int; 2], in_p: &mut [c_int; 2], out_p: &mut [c_int; 2], err_p: &mut [c_int; 2]| {
                for p in [ep, in_p, out_p, err_p] {
                    close_fd(&mut p[0]);
                    close_fd(&mut p[1]);
                }
            };

        if unsafe { libc::pipe(ep.as_mut_ptr()) } != 0 {
            let msg = format!("cannot start: {}", err_str(unsafe { errno_get() }));
            self.send_exit(sid, bch_how_BCH_FAILED, 1, Some(msg.as_bytes()));
            return;
        }
        set_flags(ep[0], false);
        set_flags(ep[1], false);

        let pid = if req.pty {
            let mut ws = libc::winsize {
                ws_row: if req.rows != 0 { req.rows } else { 24 },
                ws_col: if req.cols != 0 { req.cols } else { 80 },
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            #[allow(clippy::unnecessary_mut_passed)]
            unsafe {
                libc::forkpty(&mut master, ptr::null_mut(), ptr::null_mut(), &mut ws)
            }
        } else {
            let ok = unsafe {
                libc::pipe(in_p.as_mut_ptr()) == 0
                    && libc::pipe(out_p.as_mut_ptr()) == 0
                    && libc::pipe(err_p.as_mut_ptr()) == 0
            };
            if !ok {
                let msg = format!("cannot start: {}", err_str(unsafe { errno_get() }));
                close_pipes(&mut ep, &mut in_p, &mut out_p, &mut err_p);
                self.send_exit(sid, bch_how_BCH_FAILED, 1, Some(msg.as_bytes()));
                return;
            }
            unsafe { libc::fork() }
        };

        if pid < 0 {
            let msg = format!("cannot start: {}", err_str(unsafe { errno_get() }));
            close_pipes(&mut ep, &mut in_p, &mut out_p, &mut err_p);
            self.send_exit(sid, bch_how_BCH_FAILED, 1, Some(msg.as_bytes()));
            return;
        }

        if pid == 0 {
            unsafe {
                libc::close(ep[0]);
                if !req.pty {
                    libc::setsid();
                    if libc::dup2(in_p[0], 0) < 0 || libc::dup2(out_p[1], 1) < 0 || libc::dup2(err_p[1], 2) < 0 {
                        child_fail(ep[1], 126, "dup2", None);
                    }
                    libc::close(in_p[0]);
                    libc::close(in_p[1]);
                    libc::close(out_p[0]);
                    libc::close(out_p[1]);
                    libc::close(err_p[0]);
                    libc::close(err_p[1]);
                }
                child_exec(&req, &pw_name, pw_uid, pw_gid, &pw_dir, &pw_shell, ep[1]);
            }
        }

        close_fd(&mut ep[1]);
        let mut msg = [0u8; 512];
        let mut n: isize;
        loop {
            n = unsafe { libc::read(ep[0], msg.as_mut_ptr() as *mut c_void, msg.len() - 1) };
            if n < 0 && unsafe { errno_get() } == libc::EINTR {
                continue;
            }
            break;
        }
        close_fd(&mut ep[0]);
        if n > 0 {
            let n = n as usize;
            let mut st: c_int = 0;
            while unsafe { libc::waitpid(pid, &mut st, 0) } < 0 && unsafe { errno_get() } == libc::EINTR {}
            close_fd(&mut master);
            close_pipes(&mut ep, &mut in_p, &mut out_p, &mut err_p);
            let code = msg[0] as i32;
            let text = &msg[1..n];
            self.send_exit(sid, bch_how_BCH_FAILED, code, Some(text));
            if self.verbose {
                log_msg(&format!("session {sid}: {}", String::from_utf8_lossy(text)));
            }
            return;
        }

        let (pty_fd, wfd, rfd) = if req.pty {
            set_flags(master, true);
            (master, master, [master, -1])
        } else {
            close_fd(&mut in_p[0]);
            close_fd(&mut out_p[1]);
            close_fd(&mut err_p[1]);
            set_flags(in_p[1], true);
            set_flags(out_p[0], true);
            set_flags(err_p[0], true);
            (-1, in_p[1], [out_p[0], err_p[0]])
        };

        let in_window = BCH_WINDOW_DEFAULT;
        self.sessions.push(Session {
            id: sid,
            pid,
            reaped: false,
            status: 0,
            abandoned: false,
            killed: false,
            pty: pty_fd,
            wfd,
            rfd,
            inq: VecDeque::new(),
            in_eof: false,
            in_window,
            in_credit: 0,
            out_window: req.window as u64,
            reaped_at: 0,
            last_out: now_ms(),
            hup_at: 0,
        });
        let mut opened = [0u8; 8];
        opened[0..4].copy_from_slice(&(pid as u32).to_le_bytes());
        opened[4..8].copy_from_slice(&in_window.to_le_bytes());
        self.send_frame(bch_type_BCH_OPENED, 0, sid, &opened);
        let cmd_desc = req
            .argv
            .first()
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .unwrap_or_else(|| "login shell".to_string());
        log_msg(&format!(
            "session {sid}: pid {pid} as {}{}: {cmd_desc}",
            pw_name.to_string_lossy(),
            if req.pty { " on a pty" } else { "" }
        ));
    }

    fn handle_frame(&mut self, ty: u32, flags: u32, sid: u32, p: &[u8]) {
        if ty == bch_type_BCH_HELLO {
            let hflags = if p.len() >= 8 {
                u32::from_le_bytes(p[4..8].try_into().unwrap())
            } else {
                0
            };
            if p.len() > 8 {
                let text = &p[8..p.len().min(208)];
                log_msg(&format!("peer: {}", String::from_utf8_lossy(text)));
            }
            if hflags & BCH_HELLO_REPLY != 0 {
                self.abandon_all();
                self.send_hello(false);
            }
            return;
        }
        if ty == bch_type_BCH_OPEN {
            self.sess_open(sid, p);
            return;
        }
        let Some(idx) = self.sessions.iter().position(|s| s.id == sid) else {
            return;
        };
        if self.sessions[idx].abandoned {
            return;
        }
        match ty {
            x if x == bch_type_BCH_DATA => {
                if self.sessions[idx].wfd < 0 || self.sessions[idx].in_eof {
                    self.sessions[idx].in_credit += p.len() as u32;
                } else {
                    self.sessions[idx].inq.extend(p);
                }
                self.write_stdin(idx);
            }
            x if x == bch_type_BCH_EOF => {
                if flags == bch_stream_BCH_STDIN && !self.sessions[idx].in_eof {
                    self.sessions[idx].in_eof = true;
                    self.write_stdin(idx);
                }
            }
            x if x == bch_type_BCH_WINDOW => {
                if p.len() >= 4 {
                    let add = u32::from_le_bytes(p[0..4].try_into().unwrap()) as u64;
                    self.sessions[idx].out_window += add;
                }
            }
            x if x == bch_type_BCH_SIGNAL => {
                if p.is_empty() || p.len() >= 16 {
                    return;
                }
                let Ok(name) = std::str::from_utf8(p) else { return };
                let Some(sig) = sig_number(name) else { return };
                let s = &self.sessions[idx];
                if !s.reaped {
                    let mut pg = s.pid;
                    if s.pty >= 0 {
                        let fg = unsafe { libc::tcgetpgrp(s.pty) };
                        if fg > 0 {
                            pg = fg;
                        }
                    }
                    unsafe { libc::kill(-pg, sig) };
                }
            }
            x if x == bch_type_BCH_RESIZE => {
                if p.len() >= 4 && self.sessions[idx].pty >= 0 {
                    let ws = libc::winsize {
                        ws_row: u16::from_le_bytes(p[0..2].try_into().unwrap()),
                        ws_col: u16::from_le_bytes(p[2..4].try_into().unwrap()),
                        ws_xpixel: 0,
                        ws_ypixel: 0,
                    };
                    unsafe { libc::ioctl(self.sessions[idx].pty, libc::TIOCSWINSZ as _, &ws) };
                }
            }
            x if x == bch_type_BCH_CLOSE => {
                let verbose = self.verbose;
                if self.sessions[idx].abandon(verbose) {
                    self.sessions.remove(idx);
                }
            }
            _ => {}
        }
    }

    fn read_output(&mut self, idx: usize, i: usize, now: u64) {
        let (rfd, pty, sid, out_window) = {
            let s = &self.sessions[idx];
            (s.rfd[i], s.pty, s.id, s.out_window)
        };
        let want = (out_window.min(CHUNK as u64)) as usize;
        if want == 0 {
            return;
        }
        let mut data = [0u8; CHUNK];
        let n = unsafe { libc::read(rfd, data.as_mut_ptr() as *mut c_void, want) };
        if n > 0 {
            let n = n as usize;
            let stream = if pty >= 0 {
                bch_stream_BCH_STDOUT
            } else {
                (i + 1) as u32
            };
            self.send_frame(bch_type_BCH_DATA, stream, sid, &data[..n]);
            let s = &mut self.sessions[idx];
            s.out_window -= n as u64;
            s.last_out = now;
            return;
        }
        if n < 0 {
            let e = unsafe { errno_get() };
            if e == libc::EAGAIN || e == libc::EINTR {
                return;
            }
        }
        let stream = if pty >= 0 {
            bch_stream_BCH_STDOUT
        } else {
            (i + 1) as u32
        };
        self.send_frame(bch_type_BCH_EOF, stream, sid, &[]);
        let s = &mut self.sessions[idx];
        if pty >= 0 {
            s.rfd[0] = -1;
            s.wfd = -1;
        } else {
            close_fd(&mut s.rfd[i]);
        }
    }

    fn check_sessions(&mut self, now: u64) {
        let mut i = 0;
        while i < self.sessions.len() {
            let s = &mut self.sessions[i];
            if s.abandoned {
                if s.reaped {
                    self.sessions.remove(i);
                    continue;
                }
                if !s.killed && now.saturating_sub(s.hup_at) >= KILL_MS {
                    unsafe { libc::kill(-s.pid, libc::SIGKILL) };
                    s.killed = true;
                }
                i += 1;
                continue;
            }
            if !s.reaped {
                i += 1;
                continue;
            }
            let open_out = s.rfd[0] >= 0 || s.rfd[1] >= 0;
            let blocked = s.out_window == 0 || self.txq.len() >= TXQ_HIGH;
            if blocked {
                s.last_out = now;
            }
            if open_out && (now.saturating_sub(s.last_out) < LINGER_MS || now.saturating_sub(s.reaped_at) < LINGER_MS) {
                i += 1;
                continue;
            }
            let sid = s.id;
            let pid = s.pid;
            let st = s.status;
            if libc::WIFSIGNALED(st) {
                let sig = libc::WTERMSIG(st);
                let name = sig_name(sig);
                self.send_exit(sid, bch_how_BCH_SIGNALED, sig, Some(name.as_bytes()));
            } else {
                self.send_exit(sid, bch_how_BCH_EXITED, libc::WEXITSTATUS(st), None);
            }
            if self.verbose {
                log_msg(&format!("session {sid}: pid {pid} ended (status {st:#x})"));
            }
            self.sessions.remove(i);
        }
    }

    fn reap(&mut self) {
        loop {
            let mut st: c_int = 0;
            let pid = unsafe { libc::waitpid(-1, &mut st, libc::WNOHANG) };
            if pid <= 0 {
                break;
            }
            for s in &mut self.sessions {
                if s.pid == pid && !s.reaped {
                    s.reaped = true;
                    s.status = st;
                    s.reaped_at = now_ms();
                    break;
                }
            }
        }
    }

    fn chan_reset(&mut self, why: &str) {
        let n = self.sessions.len();
        log_msg(&format!(
            "reset ({why}): {n} session{} abandoned",
            if n == 1 { "" } else { "s" }
        ));
        self.abandon_all();
        self.rxq.clear();
        self.txq.clear();
    }

    fn chan_close(&mut self, why: &str) {
        close_fd(&mut self.chan);
        self.chan_reset(why);
        self.chan_retry_at = now_ms() + if self.listen_path.is_some() { 0 } else { REOPEN_MS };
    }

    fn chan_open(&mut self) {
        if let Some(ref lp) = self.listen_path {
            let fd = unsafe { libc::accept(self.listen_fd, ptr::null_mut(), ptr::null_mut()) };
            if fd < 0 {
                return;
            }
            set_flags(fd, true);
            self.chan = fd;
            log_msg(&format!("connection on {lp}"));
        } else {
            let cpath = CString::new(self.chan_path.as_str()).unwrap();
            let fd = unsafe { libc::open(cpath.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC) };
            if fd < 0 {
                let e = unsafe { errno_get() };
                if e != self.last_open_errno {
                    log_msg(&format!(
                        "cannot open {}: {}; trying every {} s",
                        self.chan_path,
                        err_str(e),
                        REOPEN_MS / 1000
                    ));
                }
                self.last_open_errno = e;
                self.chan_retry_at = now_ms() + REOPEN_MS;
                return;
            }
            self.last_open_errno = -1;
            self.chan = fd;
            log_msg(&format!("opened {}", self.chan_path));
        }
        self.rxq.clear();
        self.txq.clear();
        self.send_hello(true);
    }

    fn chan_read(&mut self) {
        let mut data = [0u8; 65536];
        let n = unsafe { libc::read(self.chan, data.as_mut_ptr() as *mut c_void, data.len()) };
        if n < 0 {
            let e = unsafe { errno_get() };
            if e == libc::EAGAIN || e == libc::EINTR {
                return;
            }
            if e == libc::ECONNRESET && self.listen_path.is_none() {
                self.chan_reset("the Linux end restarted");
                self.send_hello(true);
                return;
            }
            self.chan_close(&err_str(e));
            return;
        }
        if n == 0 {
            let why = if self.listen_path.is_some() {
                "the connection closed"
            } else {
                "end of file"
            };
            self.chan_close(why);
            return;
        }
        self.rxq.put(&data[..n as usize]);
        while self.rxq.len() >= BCH_HDR_LEN && self.chan >= 0 {
            let (magic, ty, flags, sid, plen) = {
                let h = self.rxq.as_slice();
                (
                    u16::from_le_bytes(h[0..2].try_into().unwrap()),
                    h[2] as u32,
                    h[3] as u32,
                    u32::from_le_bytes(h[4..8].try_into().unwrap()),
                    u32::from_le_bytes(h[8..12].try_into().unwrap()) as usize,
                )
            };
            if magic != BCH_MAGIC_U16 || plen > BCH_MAX_LEN {
                self.chan_close("bad frame");
                return;
            }
            if self.rxq.len() < BCH_HDR_LEN + plen {
                break;
            }
            let payload = self.rxq.as_slice()[BCH_HDR_LEN..BCH_HDR_LEN + plen].to_vec();
            self.rxq.drop_front(BCH_HDR_LEN + plen);
            self.handle_frame(ty, flags, sid, &payload);
        }
    }

    fn chan_write(&mut self) {
        let n = {
            let s = self.txq.as_slice();
            unsafe { libc::write(self.chan, s.as_ptr() as *const c_void, s.len()) }
        };
        if n > 0 {
            self.txq.drop_front(n as usize);
            return;
        }
        if n < 0 {
            let e = unsafe { errno_get() };
            if e == libc::EAGAIN || e == libc::EINTR {
                return;
            }
            if e == libc::ECONNRESET && self.listen_path.is_none() {
                self.chan_reset("the Linux end restarted");
                self.send_hello(true);
                return;
            }
            self.chan_close(&err_str(e));
            return;
        }
        self.chan_close("short write");
    }
}

fn build_env(req: &OpenReq, pw_name: &CStr, pw_dir: &CStr, pw_shell: &CStr, darwin_tmp: Option<&[u8]>) -> Vec<CString> {
    let mut env: Vec<Vec<u8>> = Vec::with_capacity(16 + req.env.len());
    let mut push = |k: &str, v: &[u8]| {
        let mut entry = Vec::with_capacity(k.len() + 1 + v.len());
        entry.extend_from_slice(k.as_bytes());
        entry.push(b'=');
        entry.extend_from_slice(v);
        env.push(entry);
    };
    push("HOME", pw_dir.to_bytes());
    push("USER", pw_name.to_bytes());
    push("LOGNAME", pw_name.to_bytes());
    let shell = if pw_shell.to_bytes().is_empty() {
        b"/bin/sh"
    } else {
        pw_shell.to_bytes()
    };
    push("SHELL", shell);
    #[cfg(target_os = "macos")]
    push(
        "PATH",
        b"/usr/local/bin:/System/Cryptexes/App/usr/bin:/usr/bin:/bin:/usr/sbin:/sbin",
    );
    #[cfg(not(target_os = "macos"))]
    push("PATH", b"/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin");
    if let Some(t) = darwin_tmp {
        if !t.is_empty() {
            push("TMPDIR", t);
        }
    }
    push("LANG", b"en_US.UTF-8");
    if req.pty {
        let term = match req.term.as_deref() {
            Some(t) if !t.is_empty() => t,
            _ => b"xterm-256color",
        };
        push("TERM", term);
    }
    for entry in &req.env {
        if let Some(eq) = entry.iter().position(|&b| b == b'=') {
            let k = &entry[..=eq];
            if let Some(pos) = env.iter().position(|e| e.starts_with(k)) {
                env[pos] = entry.clone();
            } else {
                env.push(entry.clone());
            }
        }
    }
    env.into_iter().filter_map(|e| CString::new(e).ok()).collect()
}

unsafe fn child_fail(errfd: c_int, code: u8, what: &str, arg: Option<&[u8]>) -> ! {
    let e = err_str(errno_get());
    let mut msg = Vec::with_capacity(512);
    msg.push(code);
    msg.extend_from_slice(what.as_bytes());
    if let Some(a) = arg {
        msg.push(b' ');
        msg.extend_from_slice(a);
    }
    msg.extend_from_slice(b": ");
    msg.extend_from_slice(e.as_bytes());
    let n = msg.len().min(511);
    let _ = libc::write(errfd, msg.as_ptr() as *const c_void, n);
    libc::_exit(code as c_int);
}

#[cfg(target_os = "macos")]
fn darwin_user_temp_dir() -> Option<Vec<u8>> {
    const CS_DARWIN_USER_TEMP_DIR: c_int = 65537;
    let mut buf = [0u8; libc::PATH_MAX as usize];
    let n = unsafe { libc::confstr(CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr() as *mut c_char, buf.len()) };
    if n > 1 && (n as usize) <= buf.len() {
        Some(buf[..n - 1].to_vec())
    } else {
        None
    }
}

#[cfg(not(target_os = "macos"))]
fn darwin_user_temp_dir() -> Option<Vec<u8>> {
    None
}

unsafe fn child_exec(
    req: &OpenReq,
    pw_name: &CStr,
    pw_uid: libc::uid_t,
    pw_gid: libc::gid_t,
    pw_dir: &CStr,
    pw_shell: &CStr,
    errfd: c_int,
) -> ! {
    libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    libc::signal(libc::SIGCHLD, libc::SIG_DFL);
    libc::signal(libc::SIGTERM, libc::SIG_DFL);
    libc::signal(libc::SIGHUP, libc::SIG_DFL);
    let mut none: libc::sigset_t = std::mem::zeroed();
    libc::sigemptyset(&mut none);
    libc::sigprocmask(libc::SIG_SETMASK, &none, ptr::null_mut());
    if libc::geteuid() == 0 {
        if libc::initgroups(pw_name.as_ptr(), pw_gid as _) != 0 {
            child_fail(errfd, 126, "initgroups", Some(pw_name.to_bytes()));
        }
        if libc::setgid(pw_gid) != 0 || libc::setuid(pw_uid) != 0 {
            child_fail(errfd, 126, "cannot become", Some(pw_name.to_bytes()));
        }
    }
    let tmp = darwin_user_temp_dir();
    let env = build_env(req, pw_name, pw_dir, pw_shell, tmp.as_deref());
    let mut envp: Vec<*mut c_char> = env.iter().map(|s| s.as_ptr() as *mut c_char).collect();
    envp.push(ptr::null_mut());
    let dir = match req.cwd.as_deref() {
        Some(c) if !c.is_empty() => CString::new(c).unwrap(),
        _ => pw_dir.to_owned(),
    };
    if libc::chdir(dir.as_ptr()) != 0 {
        if req.cwd.as_deref().is_some_and(|c| !c.is_empty()) {
            child_fail(errfd, 126, "cannot change to", Some(dir.as_bytes()));
        }
        let root = CString::new("/").unwrap();
        if libc::chdir(root.as_ptr()) != 0 {
            child_fail(errfd, 126, "cannot change to", Some(b"/"));
        }
    }
    environ = envp.as_mut_ptr();
    if !req.argv.is_empty() {
        let args: Vec<CString> = req.argv.iter().map(|a| CString::new(a.as_slice()).unwrap()).collect();
        let mut argv: Vec<*const c_char> = args.iter().map(|s| s.as_ptr()).collect();
        argv.push(ptr::null());
        libc::execvp(argv[0], argv.as_ptr());
        let code = if errno_get() == libc::ENOENT { 127 } else { 126 };
        child_fail(errfd, code, "cannot run", Some(args[0].as_bytes()));
    }
    let shell = if pw_shell.to_bytes().is_empty() {
        CString::new("/bin/sh").unwrap()
    } else {
        pw_shell.to_owned()
    };
    let sb = shell.to_bytes();
    let base = match sb.iter().rposition(|&b| b == b'/') {
        Some(p) => &sb[p + 1..],
        None => sb,
    };
    let mut argv0_bytes = Vec::with_capacity(1 + base.len());
    argv0_bytes.push(b'-');
    argv0_bytes.extend_from_slice(base);
    let argv0 = CString::new(argv0_bytes).unwrap();
    let argv: [*const c_char; 2] = [argv0.as_ptr(), ptr::null()];
    libc::execv(shell.as_ptr(), argv.as_ptr());
    child_fail(errfd, 126, "cannot run", Some(shell.as_bytes()));
}

fn listen_on(path: &str) -> Result<c_int, String> {
    let mut sa: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    sa.sun_family = libc::AF_UNIX as _;
    let bytes = path.as_bytes();
    if bytes.len() >= sa.sun_path.len() || bytes.contains(&0) {
        return Err(format!("socket path too long: {path}"));
    }
    for (dst, &src) in sa.sun_path.iter_mut().zip(bytes.iter()) {
        *dst = src as c_char;
    }
    let cpath = CString::new(path).unwrap();
    unsafe {
        libc::unlink(cpath.as_ptr());
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
        if fd < 0
            || libc::bind(
                fd,
                &sa as *const libc::sockaddr_un as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_un>() as _,
            ) != 0
            || libc::listen(fd, 4) != 0
        {
            let e = err_str(errno_get());
            if fd >= 0 {
                libc::close(fd);
            }
            return Err(format!("cannot listen on {path}: {e}"));
        }
        set_flags(fd, true);
        Ok(fd)
    }
}

struct CliOpts {
    verbose: bool,
    user: String,
    listen: Option<String>,
    device: String,
}

fn parse_args<I: Iterator<Item = String>>(mut args: I) -> Result<CliOpts, ()> {
    let mut opts = CliOpts {
        verbose: false,
        user: "beringia".into(),
        listen: None,
        device: "/dev/beringia-chan".into(),
    };
    let mut pos = Vec::new();
    while let Some(a) = args.next() {
        if a == "--" {
            pos.extend(args);
            break;
        }
        if a.starts_with('-') && a.len() > 1 {
            let rest = &a[1..];
            for (idx, ch) in rest.char_indices() {
                match ch {
                    'v' => opts.verbose = true,
                    'u' => {
                        let tail = &rest[idx + 1..];
                        opts.user = if !tail.is_empty() {
                            tail.to_string()
                        } else {
                            args.next().ok_or(())?
                        };
                        break;
                    }
                    'l' => {
                        let tail = &rest[idx + 1..];
                        opts.listen = Some(if !tail.is_empty() {
                            tail.to_string()
                        } else {
                            args.next().ok_or(())?
                        });
                        break;
                    }
                    _ => return Err(()),
                }
            }
        } else {
            pos.push(a);
        }
    }
    if pos.len() > 1 {
        return Err(());
    }
    if let Some(d) = pos.into_iter().next() {
        opts.device = d;
    }
    Ok(opts)
}

pub fn run_args<I: Iterator<Item = String>>(args: I) -> i32 {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: beringia-chand [-v] [-u USER] [-l SOCKET | DEVICE]");
            return 2;
        }
    };
    STOP_REQUESTED.store(0, Ordering::Relaxed);
    let mut sigpipe = [-1 as c_int; 2];
    if unsafe { libc::pipe(sigpipe.as_mut_ptr()) } != 0 {
        log_msg(&format!("pipe: {}", err_str(unsafe { errno_get() })));
        return 1;
    }
    set_flags(sigpipe[0], true);
    set_flags(sigpipe[1], true);
    SIGPIPE_WR.store(sigpipe[1], Ordering::Relaxed);

    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGCHLD, &sa, ptr::null_mut());
        libc::sigaction(libc::SIGTERM, &sa, ptr::null_mut());
        libc::sigaction(libc::SIGINT, &sa, ptr::null_mut());
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }

    let mut d = Daemon::new(opts.verbose, opts.user, opts.device, opts.listen);
    if let Some(ref lp) = d.listen_path {
        d.listen_fd = match listen_on(lp) {
            Ok(fd) => fd,
            Err(e) => {
                log_msg(&e);
                return 2;
            }
        };
    }

    let target_desc = match d.listen_path.as_deref() {
        Some(lp) => format!("socket {lp}"),
        None => d.chan_path.clone(),
    };
    log_msg(&format!(
        "started (pid {}, uid {}), default user {}, on {target_desc}",
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        d.default_user
    ));

    while STOP_REQUESTED.load(Ordering::Relaxed) == 0 {
        let mut rd: libc::fd_set = unsafe { std::mem::zeroed() };
        let mut wr: libc::fd_set = unsafe { std::mem::zeroed() };
        unsafe {
            libc::FD_ZERO(&mut rd);
            libc::FD_ZERO(&mut wr);
        }
        let mut maxfd = sigpipe[0];
        watch(sigpipe[0], &mut rd, &mut maxfd);
        let mut now = now_ms();
        let mut timed = false;

        if d.chan >= 0 {
            watch(d.chan, &mut rd, &mut maxfd);
            if !d.txq.is_empty() {
                watch(d.chan, &mut wr, &mut maxfd);
            }
        } else if d.listen_path.is_some() {
            watch(d.listen_fd, &mut rd, &mut maxfd);
        } else {
            if now >= d.chan_retry_at {
                d.chan_open();
            }
            timed = d.chan < 0;
            if d.chan >= 0 {
                watch(d.chan, &mut rd, &mut maxfd);
                watch(d.chan, &mut wr, &mut maxfd);
            }
        }

        for s in &d.sessions {
            if !s.abandoned && s.out_window != 0 && d.txq.len() < TXQ_HIGH {
                for &rfd in &s.rfd {
                    watch(rfd, &mut rd, &mut maxfd);
                }
            }
            if s.wfd >= 0 && !s.inq.is_empty() {
                watch(s.wfd, &mut wr, &mut maxfd);
            }
            if s.reaped || s.abandoned {
                timed = true;
            }
        }

        let mut tv = libc::timeval {
            tv_sec: 0,
            tv_usec: 100_000,
        };
        let tvp = if timed {
            &mut tv as *mut libc::timeval
        } else {
            ptr::null_mut()
        };
        let sel = unsafe { libc::select(maxfd + 1, &mut rd, &mut wr, ptr::null_mut(), tvp) };
        if sel < 0 {
            let e = unsafe { errno_get() };
            if e == libc::EINTR {
                continue;
            }
            log_msg(&format!("select: {}", err_str(e)));
            std::process::exit(1);
        }
        now = now_ms();

        if unsafe { libc::FD_ISSET(sigpipe[0], &rd) } {
            let mut drain = [0u8; 64];
            while unsafe { libc::read(sigpipe[0], drain.as_mut_ptr() as *mut c_void, drain.len()) } > 0 {}
            d.reap();
        }
        if d.listen_path.is_some() && d.chan < 0 && unsafe { libc::FD_ISSET(d.listen_fd, &rd) } {
            d.chan_open();
        } else if d.chan >= 0 && unsafe { libc::FD_ISSET(d.chan, &rd) } {
            d.chan_read();
        }

        let mut idx = 0;
        while idx < d.sessions.len() {
            let sid = d.sessions[idx].id;
            for i in 0..2 {
                if idx >= d.sessions.len() || d.sessions[idx].id != sid {
                    break;
                }
                let rfd = d.sessions[idx].rfd[i];
                if rfd >= 0
                    && !d.sessions[idx].abandoned
                    && unsafe { libc::FD_ISSET(rfd, &rd) }
                    && d.txq.len() < TXQ_HIGH
                {
                    d.read_output(idx, i, now);
                }
            }
            if idx < d.sessions.len() && d.sessions[idx].id == sid {
                let wfd = d.sessions[idx].wfd;
                if wfd >= 0 && !d.sessions[idx].inq.is_empty() && unsafe { libc::FD_ISSET(wfd, &wr) } {
                    d.write_stdin(idx);
                }
            }
            if idx < d.sessions.len() && d.sessions[idx].id == sid {
                idx += 1;
            }
        }
        d.check_sessions(now);
        if d.chan >= 0 && !d.txq.is_empty() {
            d.chan_write();
        }
    }

    let n = d.sessions.len();
    log_msg(&format!(
        "stopping: {n} session{} abandoned",
        if n == 1 { "" } else { "s" }
    ));
    for s in &d.sessions {
        if !s.reaped {
            unsafe { libc::kill(-s.pid, libc::SIGHUP) };
        }
    }
    close_fd(&mut sigpipe[0]);
    close_fd(&mut sigpipe[1]);
    SIGPIPE_WR.store(-1, Ordering::Relaxed);
    0
}

fn watch(fd: c_int, set: &mut libc::fd_set, maxfd: &mut c_int) {
    if fd >= 0 && (fd as usize) < libc::FD_SETSIZE {
        unsafe { libc::FD_SET(fd, set) };
        if fd > *maxfd {
            *maxfd = fd;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(tag: u32, data: &[u8]) -> Vec<u8> {
        let mut out = vec![tag as u8];
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn open_req_parses_fields_and_rejects_bad_ones() {
        let mut p = Vec::new();
        p.extend_from_slice(&field(bch_tag_BCH_T_ARG, b"/bin/echo"));
        p.extend_from_slice(&field(bch_tag_BCH_T_ARG, b"hi"));
        p.extend_from_slice(&field(bch_tag_BCH_T_ENV, b"FOO=bar"));
        p.extend_from_slice(&field(bch_tag_BCH_T_USER, b"alice"));
        p.extend_from_slice(&field(bch_tag_BCH_T_CWD, b"/tmp"));
        let mut pty = Vec::new();
        pty.extend_from_slice(&40u16.to_le_bytes());
        pty.extend_from_slice(&120u16.to_le_bytes());
        pty.extend_from_slice(b"xterm-256color");
        p.extend_from_slice(&field(bch_tag_BCH_T_PTY, &pty));
        p.extend_from_slice(&field(bch_tag_BCH_T_WINDOW, &65536u32.to_le_bytes()));

        let req = parse_open_req(&p).unwrap();
        assert_eq!(req.argv, vec![b"/bin/echo".to_vec(), b"hi".to_vec()]);
        assert_eq!(req.env, vec![b"FOO=bar".to_vec()]);
        assert_eq!(req.user.as_deref(), Some(b"alice".as_slice()));
        assert_eq!(req.cwd.as_deref(), Some(b"/tmp".as_slice()));
        assert!(req.pty);
        assert_eq!((req.rows, req.cols), (40, 120));
        assert_eq!(req.term.as_deref(), Some(b"xterm-256color".as_slice()));
        assert_eq!(req.window, 65536);

        assert_eq!(parse_open_req(&[1, 5, 0, 0, 0, b'a']), Err("truncated field"));
        assert_eq!(
            parse_open_req(&field(bch_tag_BCH_T_ENV, b"NO_EQ")),
            Err("environment entry without '='")
        );
        assert_eq!(parse_open_req(&field(bch_tag_BCH_T_ARG, b"a\0b")), Err("NUL in field"));
    }

    #[test]
    fn signals_round_trip_and_cli_args_parse() {
        assert_eq!(sig_number("USR1"), Some(libc::SIGUSR1));
        assert_eq!(sig_number("NOPE"), None);
        assert_eq!(sig_name(libc::SIGTERM), "TERM");

        let opts = parse_args(["-v", "-u", "alice", "-l", "/tmp/s"].into_iter().map(String::from)).unwrap();
        assert!(opts.verbose);
        assert_eq!(opts.user, "alice");
        assert_eq!(opts.listen.as_deref(), Some("/tmp/s"));
        assert!(parse_args(["a", "b"].into_iter().map(String::from)).is_err());
    }

    #[test]
    fn build_env_overrides_defaults() {
        let req = OpenReq {
            env: vec![b"LANG=C".to_vec(), b"CUSTOM=1".to_vec()],
            pty: true,
            term: Some(b"vt100".to_vec()),
            ..Default::default()
        };
        let n = CString::new("bob").unwrap();
        let d = CString::new("/Users/bob").unwrap();
        let s = CString::new("/bin/zsh").unwrap();
        let e = build_env(&req, &n, &d, &s, Some(b"/var/folders/x"));
        let strs: Vec<_> = e.iter().map(|c| c.to_str().unwrap()).collect();
        assert!(strs.contains(&"USER=bob"));
        assert!(strs.contains(&"HOME=/Users/bob"));
        assert!(strs.contains(&"TMPDIR=/var/folders/x"));
        assert!(strs.contains(&"LANG=C"));
        assert!(!strs.contains(&"LANG=en_US.UTF-8"));
        assert!(strs.contains(&"TERM=vt100"));
        assert!(strs.contains(&"CUSTOM=1"));
    }
}
