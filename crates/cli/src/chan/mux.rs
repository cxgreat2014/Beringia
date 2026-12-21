// SPDX-License-Identifier: GPL-2.0-only
//! `beringia mux`: holds the channel and maps every client's sessions onto it. One per user, instance and channel: its
//! socket is in the instance's state directory, in a directory only that user can enter, and it serves that user only
//! (SO_PEERCRED). A client starts one when none answers.
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::proto::{self, Parser};
use super::Target;

/// The multiplexer stops reading clients while this much waits for the device.
const DEV_TX_HIGH: usize = 1 << 20;
/// A client this far behind does not respect its windows: dropped.
const CLIENT_TX_MAX: usize = 16 << 20;

/// An OS error's text, as strerror gives it.
pub fn errtext(e: &io::Error) -> String {
    let s = e.to_string();
    match s.find(" (os error") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// seconds as Python's %g wrote them: 30, 0.5.
pub fn secs(s: f64) -> String {
    if s.fract() == 0.0 {
        format!("{}", s as i64)
    } else {
        format!("{s}")
    }
}

fn stamp() -> String {
    // SAFETY: localtime_r and strftime with buffers of their own
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        let mut buf = [0u8; 32];
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), c"%Y-%m-%d %H:%M:%S".as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

fn log(msg: &str) {
    eprintln!("{} beringia mux[{}]: {msg}", stamp(), std::process::id());
}

pub fn euid() -> u32 {
    // SAFETY: no arguments, no failure
    unsafe { libc::geteuid() }
}

/// The uid of a Unix socket's other end (its credentials at connect or listen).
pub fn peer_uid(s: &UnixStream) -> io::Result<u32> {
    // SAFETY: getsockopt into a ucred of the size given
    unsafe {
        let mut cred: libc::ucred = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let r = libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        );
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred.uid)
    }
}

/// A directory only its owner, this user or root, can change (nobody else can replace what is in it).
fn unchangeable(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_dir() && (m.uid() == 0 || m.uid() == euid()) && m.mode() & 0o022 == 0)
}

/// path, made if missing, as a directory only this user can enter; anything else there is refused.
fn private_dir(path: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let _ = std::fs::DirBuilder::new().mode(0o700).create(path);
    let m = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {}", path.display(), errtext(&e)))?;
    if !m.is_dir() || m.uid() != euid() || m.mode() & 0o077 != 0 {
        return Err(format!(
            "{} is not a directory only you can enter (uid {}, mode {:03o}): refusing it",
            path.display(),
            m.uid(),
            m.mode() & 0o777
        ));
    }
    Ok(path.to_path_buf())
}

/// os.path.realpath: links resolved where the path exists, . and .. taken out.
fn realpath(p: &str) -> String {
    if let Ok(c) = std::fs::canonicalize(p) {
        return c.display().to_string();
    }
    crate::run::demo::absolute(p).display().to_string()
}

/// The multiplexer's socket and lock: in /run/beringiaN/mux-UID (the instance's state directory, which `beringia boot`
/// makes for the tree's owner), whose parent only its owner can change. Nobody else can bind there, and the client
/// still checks who answers. One per instance, channel and user, wherever the command runs from (a login session's
/// XDG_RUNTIME_DIR is not used, or two multiplexers fight for the one device: run 20261214-075607). BERINGIA_MUX_DIR
/// (a 0700 directory of this user's) puts it elsewhere, for tests that run without root. The names are the ones
/// the Python command used until migration step 5, so a multiplexer it started was found.
pub fn mux_paths(instance: u32, chan: &str) -> Result<(PathBuf, PathBuf), String> {
    let spec = if chan.starts_with("unix:") {
        chan.to_string()
    } else {
        realpath(chan)
    };
    let sfx = if instance > 0 {
        instance.to_string()
    } else {
        String::new()
    };
    let hash: String = Sha256::digest(spec.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let name = format!("mux{sfx}-{}", &hash[..16]);
    let xdg = std::env::var("BERINGIA_MUX_DIR").unwrap_or_default();
    let xdg_ok = Path::new(&xdg).is_absolute()
        && unchangeable(Path::new(&xdg))
        && std::fs::symlink_metadata(&xdg).is_ok_and(|m| m.uid() == euid());
    let d = if xdg_ok {
        private_dir(&Path::new(&xdg).join("beringia"))?
    } else {
        let base = PathBuf::from(format!("/run/beringia/{instance}"));
        if euid() == 0 {
            use std::os::unix::fs::DirBuilderExt;
            let _ = std::fs::DirBuilder::new().recursive(true).mode(0o755).create(&base);
        }
        if let Err(e) = std::fs::symlink_metadata(&base) {
            return Err(format!(
                "no private place for the multiplexer's socket ({}: {}): a run makes it (beringia boot); tests: BERINGIA_MUX_DIR",
                base.display(),
                errtext(&e)
            ));
        }
        if !unchangeable(&base) {
            return Err(format!(
                "{} can be changed by others: no place for the multiplexer's socket",
                base.display()
            ));
        }
        private_dir(&base.join(format!("mux-{}", euid())))?
    };
    Ok((d.join(format!("{name}.sock")), d.join(format!("{name}.lock"))))
}

enum Dev {
    File(File),
    Sock(UnixStream),
}

impl Dev {
    fn fd(&self) -> RawFd {
        match self {
            Dev::File(f) => f.as_raw_fd(),
            Dev::Sock(s) => s.as_raw_fd(),
        }
    }
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Dev::File(f) => f.read(b),
            Dev::Sock(s) => s.read(b),
        }
    }
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Dev::File(f) => f.write(b),
            Dev::Sock(s) => s.write(b),
        }
    }
    fn is_sock(&self) -> bool {
        matches!(self, Dev::Sock(_))
    }
}

struct Client {
    sock: UnixStream,
    rx: Parser,
    tx: Vec<u8>,
    /// the client's session id -> ours on the channel
    sess: HashMap<u32, u32>,
    greeted: bool,
}

struct Mux {
    chan: String,
    idle: f64,
    dev: Option<Dev>,
    dev_rx: Parser,
    dev_tx: Vec<u8>,
    /// macOS's daemon answered on this stream
    ready: bool,
    info: String,
    clients: HashMap<RawFd, Client>,
    /// our session id -> (client, its session id)
    gsess: HashMap<u32, (RawFd, u32)>,
    next_gsid: u32,
    idle_since: Instant,
    /// unix:PATH: when to connect again
    retry_at: Option<Instant>,
    /// the only client it serves: the user whose private directory holds its socket
    uid: u32,
    /// set when the channel closed for good: the exit status
    exit: Option<i32>,
}

fn greeting() -> Vec<u8> {
    proto::hello(true, &format!("beringia mux {}", proto::VERSION))
}

impl Mux {
    fn open_dev(&mut self) -> io::Result<()> {
        self.dev = Some(if let Some(path) = self.chan.strip_prefix("unix:") {
            let s = UnixStream::connect(path)?;
            s.set_nonblocking(true)?;
            Dev::Sock(s)
        } else {
            // the host resets the stream on open: the macOS end sees ECONNRESET and starts afresh
            Dev::File(
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&self.chan)?,
            )
        });
        self.dev_rx = Parser::default();
        self.dev_tx = greeting();
        self.ready = false;
        Ok(())
    }

    fn fail_all(&mut self, why: &str) {
        for (_, (cfd, lsid)) in self.gsess.drain() {
            if let Some(c) = self.clients.get_mut(&cfd) {
                c.tx.extend(proto::exit(lsid, proto::FAILED, 255, why));
                c.sess.remove(&lsid);
            }
        }
    }

    /// The macOS end restarted (or we lost framing): every session is gone; greet the new stream.
    fn dev_reset(&mut self, why: &str) {
        if !self.gsess.is_empty() {
            log(&format!("{why}: {} session(s) lost", self.gsess.len()));
        }
        self.fail_all(&format!("the channel to macOS was reset ({why})"));
        self.dev_rx = Parser::default();
        self.dev_tx = greeting();
        self.ready = false;
    }

    /// unix:PATH closed: like a reset, then connect again; the device closed: the end.
    fn dev_lost(&mut self, why: &str) {
        if self.dev.as_ref().is_some_and(Dev::is_sock) {
            self.dev = None;
            self.dev_reset(why);
            self.retry_at = Some(Instant::now());
            return;
        }
        self.fail_all(&format!("the channel to macOS closed ({why})"));
        for c in self.clients.values_mut() {
            flush_client(c);
        }
        log(&format!("the channel closed ({why}): exiting"));
        self.exit = Some(1);
    }

    fn dev_read(&mut self) {
        let mut buf = vec![0u8; 65536];
        let Some(dev) = self.dev.as_mut() else { return };
        let n = match dev.read(&mut buf) {
            Ok(0) => return self.dev_lost("end of file"),
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => return,
            Err(e) if e.raw_os_error() == Some(libc::ECONNRESET) => {
                return if dev.is_sock() {
                    self.dev_lost("connection reset")
                } else {
                    self.dev_reset("the macOS end restarted")
                };
            }
            Err(e) => return self.dev_lost(&errtext(&e)),
        };
        self.dev_rx.feed(&buf[..n]);
        match self.dev_rx.frames() {
            Ok(frames) => {
                for f in frames {
                    self.on_daemon_frame(f);
                }
            }
            Err(e) => {
                // reopening resets both ends of the stream
                log(&format!("{e}: reopening the channel"));
                if self.dev.as_ref().is_some_and(Dev::is_sock) {
                    self.dev_lost(&e);
                } else {
                    self.dev = None;
                    if let Err(err) = self.open_dev() {
                        self.dev_lost(&errtext(&err));
                        return;
                    }
                    self.fail_all("the channel to macOS lost its framing");
                }
            }
        }
    }

    fn dev_write(&mut self) {
        let Some(dev) = self.dev.as_mut() else { return };
        let end = self.dev_tx.len().min(65536);
        match dev.write(&self.dev_tx[..end]) {
            Ok(n) => {
                self.dev_tx.drain(..n);
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(e) if e.raw_os_error() == Some(libc::ECONNRESET) => {
                if dev.is_sock() {
                    self.dev_lost("connection reset")
                } else {
                    self.dev_reset("the macOS end restarted")
                }
            }
            Err(e) => self.dev_lost(&errtext(&e)),
        }
    }

    fn on_daemon_frame(&mut self, f: proto::Frame) {
        if f.kind == proto::HELLO {
            let hflags = proto::u32_at(&f.payload, 4);
            let info = String::from_utf8_lossy(f.payload.get(8..).unwrap_or(&[])).into_owned();
            if hflags & proto::HELLO_REPLY != 0 {
                // macOS's end (re)started its stream: what it ran for us is gone
                if !self.gsess.is_empty() {
                    self.fail_all("macOS's beringia-chand restarted");
                }
                self.dev_tx
                    .extend(proto::hello(false, &format!("beringia mux {}", proto::VERSION)));
            }
            if !self.ready || info != self.info {
                log(&format!("macOS answered: {info}"));
            }
            self.ready = true;
            self.info = info;
            let fds: Vec<RawFd> = self.clients.keys().copied().collect();
            for fd in fds {
                self.greet(fd);
            }
            return;
        }
        // a session its client gave up: nothing to do
        let Some(&(cfd, lsid)) = self.gsess.get(&f.sid) else {
            return;
        };
        if let Some(c) = self.clients.get_mut(&cfd) {
            c.tx.extend(proto::frame(f.kind, lsid, &f.payload, f.flags));
            if f.kind == proto::EXIT {
                c.sess.remove(&lsid);
            }
        }
        if f.kind == proto::EXIT {
            self.gsess.remove(&f.sid);
        }
    }

    fn greet(&mut self, fd: RawFd) {
        let (ready, info) = (self.ready, self.info.clone());
        if let Some(c) = self.clients.get_mut(&fd) {
            if ready && !c.greeted {
                c.tx.extend(proto::hello(false, &info));
                c.greeted = true;
            }
        }
    }

    fn accept(&mut self, l: &UnixListener) {
        let Ok((sock, _)) = l.accept() else { return };
        match peer_uid(&sock) {
            Ok(uid) if uid == self.uid => {}
            Ok(uid) => {
                log(&format!(
                    "refused a client of uid {uid} (this multiplexer serves uid {} only)",
                    self.uid
                ));
                return;
            }
            Err(_) => return,
        }
        if sock.set_nonblocking(true).is_err() {
            return;
        }
        let fd = sock.as_raw_fd();
        self.clients.insert(
            fd,
            Client {
                sock,
                rx: Parser::default(),
                tx: Vec::new(),
                sess: HashMap::new(),
                greeted: false,
            },
        );
        self.greet(fd);
    }

    fn drop_client(&mut self, fd: RawFd) {
        if let Some(c) = self.clients.remove(&fd) {
            for gsid in c.sess.values() {
                self.dev_tx.extend(proto::frame(proto::CLOSE, *gsid, &[], 0));
                self.gsess.remove(gsid);
            }
        }
        if self.clients.is_empty() {
            self.idle_since = Instant::now();
        }
    }

    fn alloc_gsid(&mut self) -> u32 {
        loop {
            let g = self.next_gsid;
            self.next_gsid = self.next_gsid % 0xffff_ffff + 1;
            if !self.gsess.contains_key(&g) {
                return g;
            }
        }
    }

    fn client_read(&mut self, fd: RawFd) {
        let mut buf = vec![0u8; 65536];
        let Some(c) = self.clients.get_mut(&fd) else { return };
        let n = match c.sock.read(&mut buf) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => return,
            Err(_) => 0,
        };
        if n == 0 {
            return self.drop_client(fd);
        }
        c.rx.feed(&buf[..n]);
        let frames = match c.rx.frames() {
            Ok(f) => f,
            Err(e) => {
                log(&format!("client: {e}: dropped"));
                return self.drop_client(fd);
            }
        };
        for f in frames {
            let ready = self.ready;
            if f.kind == proto::HELLO {
                continue;
            }
            if f.kind == proto::OPEN {
                let known = self.clients.get(&fd).is_some_and(|c| c.sess.contains_key(&f.sid));
                if f.sid == 0 || known {
                    continue;
                }
                if !ready {
                    if let Some(c) = self.clients.get_mut(&fd) {
                        c.tx.extend(proto::exit(f.sid, proto::FAILED, 255, "macOS's end has not answered"));
                    }
                    continue;
                }
                let g = self.alloc_gsid();
                if let Some(c) = self.clients.get_mut(&fd) {
                    c.sess.insert(f.sid, g);
                }
                self.gsess.insert(g, (fd, f.sid));
                self.dev_tx.extend(proto::frame(proto::OPEN, g, &f.payload, 0));
                continue;
            }
            let Some(g) = self.clients.get(&fd).and_then(|c| c.sess.get(&f.sid).copied()) else {
                continue;
            };
            self.dev_tx.extend(proto::frame(f.kind, g, &f.payload, f.flags));
            if f.kind == proto::CLOSE {
                if let Some(c) = self.clients.get_mut(&fd) {
                    c.sess.remove(&f.sid);
                }
                self.gsess.remove(&g);
            }
        }
    }

    fn client_write(&mut self, fd: RawFd) {
        let Some(c) = self.clients.get_mut(&fd) else { return };
        let end = c.tx.len().min(262_144);
        match c.sock.write(&c.tx[..end]) {
            Ok(n) => {
                c.tx.drain(..n);
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(_) => self.drop_client(fd),
        }
    }

    fn run(&mut self, l: &UnixListener) -> i32 {
        loop {
            if let Some(code) = self.exit {
                return code;
            }
            let now = Instant::now();
            let idle_for = now.duration_since(self.idle_since).as_secs_f64();
            if self.clients.is_empty() && self.gsess.is_empty() && idle_for >= self.idle {
                return 0;
            }
            if self.dev.is_none() && self.retry_at.is_some_and(|t| now >= t) {
                match self.open_dev() {
                    Ok(()) => self.retry_at = None,
                    Err(_) => self.retry_at = Some(now + Duration::from_millis(500)),
                }
            }
            let mut fds = vec![libc::pollfd {
                fd: l.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            if let Some(d) = &self.dev {
                let mut ev = libc::POLLIN;
                if !self.dev_tx.is_empty() {
                    ev |= libc::POLLOUT;
                }
                fds.push(libc::pollfd {
                    fd: d.fd(),
                    events: ev,
                    revents: 0,
                });
            }
            let reading = self.dev_tx.len() < DEV_TX_HIGH;
            for (fd, c) in &self.clients {
                let mut ev = 0;
                if reading {
                    ev |= libc::POLLIN;
                }
                if !c.tx.is_empty() {
                    ev |= libc::POLLOUT;
                }
                fds.push(libc::pollfd {
                    fd: *fd,
                    events: ev,
                    revents: 0,
                });
            }
            let mut timeout = if self.clients.is_empty() {
                (self.idle - idle_for).max(0.1)
            } else {
                1.0
            };
            if self.dev.is_none() {
                timeout = timeout.min(0.5);
            }
            // SAFETY: a vector of pollfd of the length given
            let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, (timeout * 1000.0) as i32) };
            if r < 0 {
                continue;
            }
            let ready = |fd: RawFd, ev: i16| {
                fds.iter()
                    .any(|p| p.fd == fd && p.revents & (ev | libc::POLLHUP | libc::POLLERR) != 0)
            };
            if ready(l.as_raw_fd(), libc::POLLIN) {
                self.accept(l);
            }
            if let Some(dfd) = self.dev.as_ref().map(Dev::fd) {
                if ready(dfd, libc::POLLIN) {
                    self.dev_read();
                }
            }
            let readable: Vec<RawFd> = self
                .clients
                .keys()
                .copied()
                .filter(|fd| fds.iter().any(|p| p.fd == *fd && p.revents != 0))
                .collect();
            for fd in readable {
                self.client_read(fd);
            }
            if self.dev.is_some() && !self.dev_tx.is_empty() {
                self.dev_write();
            }
            let fds_now: Vec<RawFd> = self.clients.keys().copied().collect();
            for fd in fds_now {
                let behind = self.clients.get(&fd).map_or(0, |c| c.tx.len());
                if behind > CLIENT_TX_MAX {
                    log(&format!("a client is {behind} bytes behind: dropped"));
                    self.drop_client(fd);
                } else if behind > 0 {
                    self.client_write(fd);
                }
            }
        }
    }
}

fn flush_client(c: &mut Client) {
    let _ = c.sock.set_nonblocking(false);
    let _ = c.sock.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = c.sock.write_all(&c.tx);
}

/// `beringia mux`: take the lock (one multiplexer per user, instance and channel), bind, then open the channel; report
/// "ok", "busy" or "error: ..." to whoever started it, on --ready-fd.
pub fn cmd_mux(t: &Target, ready_fd: Option<i32>) -> Result<i32, String> {
    // SAFETY: the descriptor the starting client passed for this
    let mut ready = ready_fd.map(|fd| unsafe { File::from_raw_fd(fd) });
    let (path, lockpath) = mux_paths(t.instance, &t.chan)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lockpath)
        .map_err(|e| format!("{}: {}", lockpath.display(), errtext(&e)))?;
    // SAFETY: flock on a descriptor this function holds
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        // this user's other multiplexer: the client checks who answers before it talks
        report(&mut ready, "busy");
        return Ok(0);
    }
    // what an earlier multiplexer left (it held the lock while it ran)
    let _ = std::fs::remove_file(&path);
    let l = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            report(
                &mut ready,
                &format!("error: cannot bind {}: {}", path.display(), errtext(&e)),
            );
            return Ok(1);
        }
    };
    let code = serve(t, &l, &mut ready);
    let _ = std::fs::remove_file(&path);
    drop(lock);
    Ok(code)
}

/// A line to whoever started the multiplexer.
fn report(ready: &mut Option<File>, msg: &str) {
    if let Some(r) = ready.as_mut() {
        let _ = writeln!(r, "{msg}");
    }
}

fn serve(t: &Target, l: &UnixListener, ready: &mut Option<File>) -> i32 {
    let _ = l.set_nonblocking(true);
    let mut m = Mux {
        chan: t.chan.clone(),
        idle: t.idle,
        dev: None,
        dev_rx: Parser::default(),
        dev_tx: Vec::new(),
        ready: false,
        info: String::new(),
        clients: HashMap::new(),
        gsess: HashMap::new(),
        next_gsid: 1,
        idle_since: Instant::now(),
        retry_at: None,
        uid: euid(),
        exit: None,
    };
    if let Err(e) = m.open_dev() {
        let hint = match e.raw_os_error() {
            Some(libc::EBUSY) => format!(" (another process holds it: fuser -v {})", t.chan),
            Some(libc::ENOENT) => " (no run, or a host module without the channel)".to_string(),
            _ => String::new(),
        };
        report(ready, &format!("error: cannot open {}: {}{hint}", t.chan, errtext(&e)));
        return 1;
    }
    report(ready, "ok");
    *ready = None;
    // SAFETY: back to the default action for SIGINT; SIGPIPE is ignored (Rust's start-up already does)
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    log(&format!("holding {}", t.chan));
    let code = m.run(l);
    if code == 0 {
        log(&format!("idle for {} s: exiting", secs(t.idle)));
    }
    code
}

/// Start this user's multiplexer and wait (up to 10 s) for its report.
fn start_mux(t: &Target) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let mut p = [0i32; 2];
    // SAFETY: a pipe into an array of two
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(format!("pipe: {}", errtext(&io::Error::last_os_error())));
    }
    let (r, w) = (p[0], p[1]);
    let err = match std::env::var("BERINGIA_MUX_LOG") {
        Ok(f) if !f.is_empty() => OpenOptions::new()
            .create(true)
            .append(true)
            .open(f)
            .map(std::process::Stdio::from)
            .unwrap_or(std::process::Stdio::null()),
        _ => std::process::Stdio::null(),
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args([
        "-i",
        &t.instance.to_string(),
        "--chan",
        &t.chan,
        "mux",
        "--ready-fd",
        &w.to_string(),
    ])
    .args(["--idle", &secs(t.idle)])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(err);
    // SAFETY: async-signal-safe calls only, between fork and exec
    unsafe {
        cmd.pre_exec(move || {
            libc::setsid();
            let flags = libc::fcntl(w, libc::F_GETFD);
            libc::fcntl(w, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
            Ok(())
        });
    }
    let spawned = cmd.spawn();
    // SAFETY: the write end is the child's now
    unsafe { libc::close(w) };
    // SAFETY: the read end, owned from here
    let mut rf = unsafe { File::from_raw_fd(r) };
    let mut child = spawned.map_err(|e| format!("the multiplexer did not start ({})", errtext(&e)))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut out = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut pfd = libc::pollfd {
            fd: rf.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one pollfd
        if unsafe { libc::poll(&mut pfd, 1, left.as_millis() as i32) } <= 0 {
            break;
        }
        let mut buf = [0u8; 4096];
        match rf.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
        }
    }
    // the multiplexer runs on in its own session; reap it if it has already ended
    let _ = child.try_wait();
    let msg = String::from_utf8_lossy(&out).trim().to_string();
    if msg == "ok" || msg == "busy" {
        return Ok(());
    }
    Err(match msg.strip_prefix("error: ") {
        Some(m) => m.to_string(),
        None => format!(
            "the multiplexer did not start ({})",
            if msg.is_empty() { "no answer" } else { &msg }
        ),
    })
}

/// A connection to this user's multiplexer, started if none answers; nothing is said before the other end is known to
/// be this user's own.
pub fn connect(t: &Target) -> Result<UnixStream, String> {
    let (path, _) = mux_paths(t.instance, &t.chan)?;
    for attempt in 0..30 {
        match UnixStream::connect(&path) {
            Ok(s) => {
                let uid = peer_uid(&s).map_err(|e| errtext(&e))?;
                if uid != euid() {
                    return Err(format!(
                        "{} answers as uid {uid}, not as you (uid {}): refusing it",
                        path.display(),
                        euid()
                    ));
                }
                return Ok(s);
            }
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::NotFound) => {
                if attempt == 0 {
                    start_mux(t)?;
                } else {
                    // a multiplexer that answered "busy" may not have bound its socket yet
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            Err(e) => return Err(format!("{}: {}", path.display(), errtext(&e))),
        }
    }
    Err(format!("cannot reach the multiplexer of {}", t.chan))
}

/// The HELLO macOS's end sent through the multiplexer: its text, and the parser with what came after it.
pub fn await_hello(s: &mut UnixStream, wait: f64) -> Result<(String, Parser), String> {
    let mut parser = Parser::default();
    let deadline = Instant::now() + Duration::from_secs_f64(wait.max(0.0));
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!(
                "macOS's end of the channel did not answer in {} s (is the run up and beringia-chand running? --wait SECS waits longer)",
                secs(wait)
            ));
        }
        let mut pfd = libc::pollfd {
            fd: s.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one pollfd
        if unsafe { libc::poll(&mut pfd, 1, left.as_millis().max(1) as i32) } <= 0 {
            continue;
        }
        let mut buf = vec![0u8; 65536];
        let n = s
            .read(&mut buf)
            .map_err(|_| "the multiplexer closed the connection".to_string())?;
        if n == 0 {
            return Err("the multiplexer closed the connection".into());
        }
        parser.feed(&buf[..n]);
        for f in parser.frames()? {
            if f.kind == proto::HELLO {
                return Ok((
                    String::from_utf8_lossy(f.payload.get(8..).unwrap_or(&[])).into_owned(),
                    parser,
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mux_socket_is_named_as_the_python_cli_named_it() {
        // the Python command's mux_paths (until migration step 5) for unix:/tmp/x, instance 0 and 1 (sha256("unix:/tmp/x")[:16])
        let dir = std::env::temp_dir().join(format!("bmux-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_var("BERINGIA_MUX_DIR", &dir);
        let h: String = Sha256::digest(b"unix:/tmp/x")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let (s0, l0) = mux_paths(0, "unix:/tmp/x").unwrap();
        assert_eq!(s0, dir.join("beringia").join(format!("mux-{}.sock", &h[..16])));
        assert_eq!(l0, dir.join("beringia").join(format!("mux-{}.lock", &h[..16])));
        let (s1, _) = mux_paths(1, "unix:/tmp/x").unwrap();
        assert_eq!(
            s1.file_name().unwrap().to_string_lossy(),
            format!("mux1-{}.sock", &h[..16])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seconds_print_as_python_printed_them() {
        assert_eq!(secs(30.0), "30");
        assert_eq!(secs(0.5), "0.5");
    }
}
