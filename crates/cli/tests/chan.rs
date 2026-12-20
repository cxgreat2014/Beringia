// SPDX-License-Identifier: GPL-2.0-only
//! The console channel without macOS: beringia-chand built for Linux (crates/guest-chand, unless
//! BERINGIA_TEST_CHAND names one), this program's exec, console, ping and multiplexer. Over a Unix socket by default
//! (any user); with BERINGIA_TEST_CHAN_DEVICE=HOST_DEV,GUEST_DEV the daemon holds GUEST_DEV (beringia_chantest.ko's
//! stand-in for the kext) and the CLI HOST_DEV (native/linux/host/chan.c's device), so the stream crosses the real host
//! code, resets included (tests/chan/run.sh, one test at a time). Moved from tests/chan/loopback.py.
#![cfg(unix)]
#![cfg(unix)]
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_beringia");

fn chand() -> PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            if let Ok(p) = std::env::var("BERINGIA_TEST_CHAND") {
                return PathBuf::from(p);
            }
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("chand-target-{}", std::process::id()));
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let ok = Command::new(cargo)
                .args(["build", "--locked", "-p", "beringia-guest-chand", "--target-dir"])
                .arg(&target)
                .current_dir(&root)
                .status()
                .unwrap()
                .success();
            assert!(ok, "cargo build -p beringia-guest-chand failed");
            target.join("debug/beringia-chand")
        })
        .clone()
}

fn device() -> Option<(String, String)> {
    let v = std::env::var("BERINGIA_TEST_CHAN_DEVICE")
        .ok()
        .filter(|v| !v.is_empty())?;
    let (h, g) = v.split_once(',')?;
    Some((h.to_string(), g.to_string()))
}

struct Out {
    rc: Option<i32>,
    out: Vec<u8>,
    err: Vec<u8>,
}

struct Env {
    chan: String,
    sockdir: Option<PathBuf>,
    xdg: PathBuf,
    work: PathBuf,
    daemon: Option<Child>,
}

fn private(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::remove_dir_all(p);
    std::fs::create_dir_all(p).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
}

impl Env {
    fn new(name: &str) -> Env {
        let id = format!("{}-{name}", std::process::id());
        let work = std::env::temp_dir().join(format!("beringia-chan-{id}"));
        private(&work);
        // a Unix socket's path has at most 107 bytes: the socket goes into a short directory of its own
        let (chan, sockdir) = match device() {
            Some((host, _)) => (host, None),
            None => {
                let d = PathBuf::from(format!("/tmp/bch-{id}"));
                private(&d);
                (format!("unix:{}", d.join("sock").display()), Some(d))
            }
        };
        // the multiplexer's socket goes into a private directory of the test's own
        let xdg = PathBuf::from(format!("/tmp/bxdg-{id}"));
        private(&xdg);
        let mut e = Env {
            chan,
            sockdir,
            xdg,
            work,
            daemon: None,
        };
        e.start_daemon();
        e
    }

    fn start_daemon(&mut self) {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.work.join("chand.log"))
            .unwrap();
        let mut c = Command::new(chand());
        c.arg("-v");
        match device() {
            Some((_, guest)) => c.arg(guest),
            None => c.arg("-l").arg(self.chan.strip_prefix("unix:").unwrap()),
        };
        self.daemon = Some(
            c.stdin(Stdio::null())
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .unwrap(),
        );
        if let Some(path) = self.chan.strip_prefix("unix:") {
            for _ in 0..50 {
                if Path::new(path).exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    fn stop_daemon(&mut self, sig: i32) {
        if let Some(mut d) = self.daemon.take() {
            // SAFETY: a signal to our own child
            unsafe { libc::kill(d.id() as i32, sig) };
            let end = Instant::now() + Duration::from_secs(5);
            while Instant::now() < end {
                if d.try_wait().unwrap().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = d.kill();
            let _ = d.wait();
        }
    }

    fn cli(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(["--chan", &self.chan, "--wait", "10"])
            .args(args)
            .env("BERINGIA_MUX_LOG", self.work.join("mux.log"))
            .env("BERINGIA_MUX_DIR", &self.xdg)
            .env_remove("BERINGIA_INSTANCE");
        c
    }

    fn run(&self, args: &[&str], stdin: &[u8], secs: u64) -> Out {
        run_cmd(self.cli(args), stdin, secs)
    }
}

fn run_cmd(mut c: Command, stdin: &[u8], secs: u64) -> Out {
    let mut ch = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut i = ch.stdin.take().unwrap();
    let data = stdin.to_vec();
    let w = std::thread::spawn(move || {
        let _ = i.write_all(&data);
    });
    let mut so = ch.stdout.take().unwrap();
    let mut se = ch.stderr.take().unwrap();
    let ro = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = so.read_to_end(&mut v);
        v
    });
    let re = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = se.read_to_end(&mut v);
        v
    });
    let end = Instant::now() + Duration::from_secs(secs);
    let rc = loop {
        if let Some(st) = ch.try_wait().unwrap() {
            break st.code().or_else(|| {
                use std::os::unix::process::ExitStatusExt;
                st.signal().map(|s| 128 + s)
            });
        }
        if Instant::now() > end {
            let _ = ch.kill();
            let _ = ch.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = w.join();
    Out {
        rc,
        out: ro.join().unwrap(),
        err: re.join().unwrap(),
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.stop_daemon(libc::SIGTERM);
        let _ = Command::new("pkill")
            .args(["-f", "--", &format!("--chan {} mux", self.chan)])
            .output();
        if let Some(d) = &self.sockdir {
            let _ = std::fs::remove_dir_all(d);
        }
        let _ = std::fs::remove_dir_all(&self.xdg);
        let _ = std::fs::remove_dir_all(&self.work);
    }
}

fn pgrep(marker: &str) -> bool {
    Command::new("pgrep")
        .args(["-f", marker])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// No process with this command line within secs.
fn gone(marker: &str, secs: f64) -> bool {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        if !pgrep(marker) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

fn appears(marker: &str, secs: f64) -> bool {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        if pgrep(marker) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn s(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn exec_streams_and_returns_the_status() {
    let e = Env::new("exec");
    let o = e.run(&["ping"], b"", 30);
    assert!(
        o.rc == Some(0) && s(&o.out).contains("beringia-chand"),
        "ping: {:?} {}{}",
        o.rc,
        s(&o.out),
        s(&o.err)
    );

    let o = e.run(&["exec", "uname", "-a"], b"", 30);
    assert!(
        o.rc == Some(0) && o.out.starts_with(b"Linux"),
        "uname: {:?} {}",
        o.rc,
        s(&o.out)
    );

    let o = e.run(&["exec", "tr", "a-z", "A-Z"], b"hello from stdin\n", 30);
    assert_eq!((o.rc, s(&o.out)), (Some(0), "HELLO FROM STDIN\n".into()), "stdin");

    let o = e.run(&["exec", "sh", "-c", "echo out; echo err >&2; exit 7"], b"", 30);
    assert_eq!(
        (o.rc, s(&o.out), s(&o.err)),
        (Some(7), "out\n".into(), "err\n".into()),
        "exit status"
    );

    let o = e.run(&["exec", "no-such-command-here"], b"", 30);
    assert!(
        o.rc == Some(127) && s(&o.err).contains("no-such-command-here"),
        "not found: {:?} {}",
        o.rc,
        s(&o.err)
    );

    let o = e.run(&["exec", "-n", "sh", "-c", "kill -TERM $$"], b"", 30);
    assert_eq!(o.rc, Some(128 + libc::SIGTERM), "killed");

    let o = e.run(
        &[
            "exec",
            "-C",
            "/",
            "-e",
            "BERINGIA_T=forty-two",
            "sh",
            "-c",
            "pwd; echo \"$BERINGIA_T\"",
        ],
        b"",
        30,
    );
    assert_eq!((o.rc, s(&o.out)), (Some(0), "/\nforty-two\n".into()), "cwd and env");

    let o = e.run(
        &["exec", "-t", "sh", "-c", "test -t 0 && test -t 1 && echo on-a-tty"],
        b"",
        30,
    );
    assert!(
        o.rc == Some(0) && s(&o.out).contains("on-a-tty"),
        "tty: {:?} {}",
        o.rc,
        s(&o.out)
    );

    // SAFETY: no arguments
    if unsafe { libc::geteuid() } == 0 {
        let o = e.run(&["exec", "-u", "nobody", "id", "-un"], b"", 30);
        assert_eq!(
            (o.rc, s(&o.out).trim().to_string()),
            (Some(0), "nobody".into()),
            "as another user"
        );
    }
    let o = e.run(&["exec", "-u", "no-such-user-here", "true"], b"", 30);
    assert!(
        o.rc == Some(1) && s(&o.err).contains("no user"),
        "unknown user: {:?} {}",
        o.rc,
        s(&o.err)
    );

    let o = e.run(&["exec", "-e", "NOEQUALS", "true"], b"", 30);
    assert!(
        o.rc == Some(2) && s(&o.err).contains("-e wants NAME=VALUE"),
        "bad -e: {:?} {}",
        o.rc,
        s(&o.err)
    );

    let data: Vec<u8> = (0..5u32 << 20)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let t0 = Instant::now();
    let o = e.run(&["exec", "cat"], &data, 120);
    assert!(
        o.rc == Some(0) && o.out == data,
        "5 MiB round trip: {:?}, {} bytes back",
        o.rc,
        o.out.len()
    );
    eprintln!("5 MiB round trip in {:.2} s", t0.elapsed().as_secs_f64());

    let o = e.run(
        &["exec", "-n", "head", "-c", &(32u32 << 20).to_string(), "/dev/zero"],
        b"",
        120,
    );
    assert!(
        o.rc == Some(0) && o.out.len() == 32 << 20,
        "32 MiB out: {:?}, {} bytes",
        o.rc,
        o.out.len()
    );

    // background output keeps its pipe open; the session ends a second after the command does
    let t0 = Instant::now();
    let o = e.run(&["exec", "-n", "sh", "-c", "sleep 37.25 & echo started"], b"", 30);
    let dt = t0.elapsed().as_secs_f64();
    let _ = Command::new("pkill").args(["-f", "^sleep 37.25$"]).output();
    assert!(
        o.rc == Some(0) && o.out == b"started\n" && 0.9 < dt && dt < 5.0,
        "background: {:?} in {dt:.1} s",
        o.rc
    );
}

#[test]
fn one_mux_serves_many_commands() {
    let mut e = Env::new("many");
    // sessions are independent: one whose reader does not read does not hold up another
    let mut stuck = e
        .cli(&["exec", "-n", "sh", "-c", "exec yes stuck-reader-marker"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    let t0 = Instant::now();
    let o = e.run(&["exec", "echo", "beside"], b"", 30);
    let dt = t0.elapsed().as_secs_f64();
    let _ = stuck.kill();
    let _ = stuck.wait();
    assert!(
        o.rc == Some(0) && o.out == b"beside\n" && dt < 5.0,
        "beside a stuck reader: {:?} in {dt:.2} s",
        o.rc
    );
    assert!(
        gone("^yes stuck-reader-marker$", 6.0),
        "the command of a killed client ended"
    );

    // Ctrl-C reaches the command
    let p = e
        .cli(&[
            "exec",
            "-n",
            "sh",
            "-c",
            "trap 'echo got-int; exit 5' INT; while :; do sleep 0.1; done",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    // SAFETY: a signal to our own child
    unsafe { libc::kill(p.id() as i32, libc::SIGINT) };
    let o = p.wait_with_output().unwrap();
    assert!(
        o.status.code() == Some(5) && s(&o.stdout).contains("got-int"),
        "SIGINT: {:?} {}",
        o.status,
        s(&o.stdout)
    );

    // macOS's daemon restarts: the sessions it had end with the channel's error, and the next command works
    let p = e
        .cli(&["exec", "-n", "sh", "-c", "exec sleep 41.75"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let up = appears("^sleep 41.75$", 10.0);
    e.stop_daemon(libc::SIGKILL);
    let o = p.wait_with_output().unwrap();
    let _ = Command::new("pkill").args(["-f", "^sleep 41.75$"]).output();
    e.start_daemon();
    let after = e.run(&["exec", "echo", "after-restart"], b"", 30);
    assert!(
        up && o.status.code() == Some(255) && after.rc == Some(0) && after.out == b"after-restart\n",
        "daemon restart: the session {:?} {}; then {:?} {}",
        o.status,
        s(&o.stderr),
        after.rc,
        s(&after.out)
    );

    // the multiplexer dies: macOS's end drops what it ran, and a new one takes over
    let mut p = e
        .cli(&["exec", "-n", "sh", "-c", "exec sleep 43.5"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let up = appears("^sleep 43.5$", 10.0);
    let _ = Command::new("pkill")
        .args(["-KILL", "-f", "--", &format!("--chan {} mux", e.chan)])
        .output();
    let end = Instant::now() + Duration::from_secs(10);
    while p.try_wait().unwrap().is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = p.kill();
    let _ = p.wait();
    let killed = gone("^sleep 43.5$", 8.0);
    let o = e.run(&["exec", "echo", "new-mux"], b"", 30);
    assert!(
        up && killed && o.rc == Some(0) && o.out == b"new-mux\n",
        "mux restart: ended {killed}; then {:?} {}",
        o.rc,
        s(&o.out)
    );
}

#[test]
fn console_runs_on_a_pty() {
    let e = Env::new("console");
    let (mut master, mut slave) = (0i32, 0i32);
    // SAFETY: openpty into two descriptors of ours
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        },
        0
    );
    let mut c = e.cli(&["console"]);
    c.env("TERM", "dumb");
    let dup = |fd: i32| {
        use std::os::fd::{FromRawFd, OwnedFd};
        // SAFETY: a new descriptor of ours, owned by the Stdio from here
        Stdio::from(unsafe { OwnedFd::from_raw_fd(libc::dup(fd)) })
    };
    c.stdin(dup(slave)).stdout(dup(slave)).stderr(dup(slave));
    // SAFETY: setsid and the controlling terminal, between fork and exec
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            libc::ioctl(0, libc::TIOCSCTTY, 0);
            Ok(())
        });
    }
    let mut ch = c.spawn().unwrap();
    // SAFETY: the parent's copy of the slave end, no longer needed
    unsafe { libc::close(slave) };
    let lines: [&[u8]; 3] = [b"echo marker-$((6*7))\r", b"ls /\r", b"exit 0\r"];
    let mut pending = lines.iter();
    let mut next_at = Instant::now() + Duration::from_millis(1500);
    let end = Instant::now() + Duration::from_secs(20);
    let mut out = Vec::new();
    let mut status = None;
    while Instant::now() < end {
        if Instant::now() >= next_at {
            if let Some(l) = pending.next() {
                // SAFETY: a write of a live slice to our master end
                unsafe { libc::write(master, l.as_ptr().cast(), l.len()) };
                next_at = Instant::now() + Duration::from_millis(700);
            }
        }
        let mut p = libc::pollfd {
            fd: master,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one pollfd
        if unsafe { libc::poll(&mut p, 1, 100) } > 0 {
            let mut buf = [0u8; 65536];
            // SAFETY: a read into a buffer of ours
            let n = unsafe { libc::read(master, buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 {
                out.extend_from_slice(&buf[..n as usize]);
            }
        }
        if let Some(st) = ch.try_wait().unwrap() {
            status = st.code();
            break;
        }
    }
    if status.is_none() {
        let _ = ch.kill();
    }
    let _ = ch.wait();
    // SAFETY: our master end
    unsafe { libc::close(master) };
    let text = s(&out);
    assert!(
        status == Some(0) && text.contains("marker-42") && text.contains("usr"),
        "console: {status:?}, {text}"
    );
}

#[test]
fn the_mux_socket_is_the_callers() {
    let e = Env::new("place");
    // a listener on the abstract name the multiplexer used before: the client never goes there
    let spec = if e.chan.starts_with("unix:") {
        e.chan.clone()
    } else {
        std::fs::canonicalize(&e.chan).unwrap().display().to_string()
    };
    let squat = socket2_abstract(&format!("beringia-mux:{spec}"));
    let o = e.run(&["exec", "echo", "not-for-the-squatter"], b"", 30);
    let mut p = libc::pollfd {
        fd: squat,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one pollfd, then our socket closed
    let got = unsafe { libc::poll(&mut p, 1, 500) } > 0;
    unsafe { libc::close(squat) };
    assert!(
        o.rc == Some(0) && o.out == b"not-for-the-squatter\n" && !got,
        "squatter: {:?} {}; got {got}",
        o.rc,
        s(&o.out)
    );

    // a socket directory others can enter is refused, and nothing is sent
    let xdg = PathBuf::from(format!("/tmp/bxdg-{}-shared", std::process::id()));
    private(&xdg);
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir(xdg.join("beringia")).unwrap();
        std::fs::set_permissions(xdg.join("beringia"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut c = e.cli(&["ping"]);
    c.env("BERINGIA_MUX_DIR", &xdg);
    let o = run_cmd(c, b"", 30);
    let _ = std::fs::remove_dir_all(&xdg);
    assert!(
        o.rc == Some(255) && s(&o.err).contains("only you can enter"),
        "shared dir: {:?} {}",
        o.rc,
        s(&o.err)
    );
}

/// A listening socket on an abstract name (as the old multiplexer bound).
fn socket2_abstract(name: &str) -> i32 {
    // SAFETY: a socket bound to an abstract address of the length given
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let b = name.as_bytes();
        for (i, c) in b.iter().enumerate().take(addr.sun_path.len() - 1) {
            addr.sun_path[i + 1] = *c as libc::c_char;
        }
        let len = (std::mem::size_of::<libc::sa_family_t>() + 1 + b.len()) as libc::socklen_t;
        assert_eq!(libc::bind(fd, (&addr as *const libc::sockaddr_un).cast(), len), 0);
        assert_eq!(libc::listen(fd, 4), 0);
        fd
    }
}

#[test]
fn a_daemon_of_another_uid_is_refused() {
    // SAFETY: no arguments
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("SKIP a_daemon_of_another_uid_is_refused: needs root (a listener of another uid)");
        return;
    }
    use sha2::{Digest, Sha256};
    let e = Env::new("uid");
    let xdg = PathBuf::from(format!("/tmp/bxdg-{}-uid", std::process::id()));
    private(&xdg);
    let spec = if e.chan.starts_with("unix:") {
        e.chan.clone()
    } else {
        std::fs::canonicalize(&e.chan).unwrap().display().to_string()
    };
    let h: String = Sha256::digest(spec.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    std::fs::create_dir(xdg.join("beringia")).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(xdg.join("beringia"), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = xdg.join("beringia").join(format!("mux-{}.sock", &h[..16]));
    // a listener bound as root in root's private directory, listening as uid 65534 (SO_PEERCRED reports the
    // credentials at listen())
    let mut p = [0i32; 2];
    // SAFETY: a pipe, a fork whose child only binds, changes uid, listens and reports
    unsafe {
        libc::pipe(p.as_mut_ptr());
        let (rfd, wfd) = (p[0], p[1]);
        let pid = libc::fork();
        if pid == 0 {
            libc::close(rfd);
            let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
            libc::setgid(65534);
            libc::setuid(65534);
            use std::os::fd::AsRawFd;
            libc::listen(l.as_raw_fd(), 4);
            libc::write(wfd, b"r".as_ptr().cast(), 1);
            let mut got = 0usize;
            let mut pfd = libc::pollfd {
                fd: l.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            if libc::poll(&mut pfd, 1, 15000) > 0 {
                if let Ok((mut c, _)) = l.accept() {
                    let _ = c.set_read_timeout(Some(Duration::from_secs(3)));
                    let mut buf = [0u8; 65536];
                    got = c.read(&mut buf).unwrap_or(0);
                }
            }
            let m = got.to_string();
            libc::write(wfd, m.as_ptr().cast(), m.len());
            libc::_exit(0);
        }
        libc::close(wfd);
        let mut b = [0u8; 1];
        libc::read(rfd, b.as_mut_ptr().cast(), 1);
        let mut c = e.cli(&["exec", "echo", "secret-argv"]);
        c.env("BERINGIA_MUX_DIR", &xdg);
        let o = run_cmd(c, b"", 30);
        let mut st = 0;
        libc::waitpid(pid, &mut st, 0);
        let mut sent = [0u8; 64];
        let n = libc::read(rfd, sent.as_mut_ptr().cast(), sent.len());
        libc::close(rfd);
        let sent = s(&sent[..n.max(0) as usize]);
        let _ = std::fs::remove_dir_all(&xdg);
        assert!(
            o.rc == Some(255) && s(&o.err).contains("answers as uid 65534") && sent == "0",
            "{:?} {}; the listener received {sent} bytes",
            o.rc,
            s(&o.err)
        );
    }
}
