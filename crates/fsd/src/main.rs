// SPDX-License-Identifier: GPL-2.0-only
//! beringia-fsd: the Linux end of BeringiaFS (docs/adr/0010-host-filesystem.md). It serves Windows drives (drvfs
//! mounts such as /mnt/c), or folders on them, to the hosted macOS: requests come from the kext's ring through
//! /dev/beringia-fs (native/linux/host/fs.c) as a byte stream of FUSE messages (native/include/beringia/bfs.h), and each
//! is carried out on the drive with this process's credentials, those of the drive's owner, never root's.
//!
//!   beringia-fsd [-v] [-j THREADS] [-u USER] [-d NAME=PATH[:ro]]... [-l SOCKET | DEVICE]
//!
//! -d serves PATH as drive NAME (/Volumes/NAME in macOS), read-only with :ro; without -d, every drvfs mount in
//! /proc/mounts (drives.rs). DEVICE defaults to /dev/beringia-fs. -l serves one connection at a time on a Unix socket
//! instead (the tests). Started as root, it opens the device and the drives, then becomes USER (default: the owner of
//! the first drive's folder). Confinement: confine.rs; nodes: nodes.rs; threads: stream.rs. Moved from
//! tools/fs/beringia-fsd.c (migration step 4): the same options, log lines, numbers and behaviour.
mod confine;
mod drives;
mod handles;
mod log;
mod nodes;
mod ops;
mod stream;

use std::ffi::CString;
use std::os::fd::AsRawFd;

use log::{errno, log, strerror};

fn usage() -> ! {
    eprintln!(
        "usage: beringia-fsd [-v] [-i INSTANCE] [-j THREADS] [-u USER] [-d NAME=PATH[:ro]]... [-l SOCKET | DEVICE]"
    );
    std::process::exit(2);
}

/// The first drive's owner, or nobody.
fn owner_uid(d: &[drives::Drive]) -> u32 {
    d.first()
        .and_then(|d| drives::fstat(d.root.as_raw_fd()).ok())
        .map_or(65534, |st| st.st_uid)
}

fn drop_privileges(d: &[drives::Drive], user: Option<&str>) {
    let mut uid = owner_uid(d);
    let mut gid = uid;
    // SAFETY: getpwnam/getpwuid in a single-threaded start; the record is read at once
    let pw = unsafe {
        match user {
            Some(u) => {
                let c = CString::new(u).unwrap_or_else(|_| usage());
                libc::getpwnam(c.as_ptr())
            }
            None => libc::getpwuid(uid),
        }
    };
    if let (Some(u), true) = (user, pw.is_null()) {
        log(&format!("no user {u}"));
        std::process::exit(2);
    }
    let name = (!pw.is_null()).then(|| {
        // SAFETY: a record getpw* returned
        unsafe {
            uid = (*pw).pw_uid;
            gid = (*pw).pw_gid;
            CString::from(std::ffi::CStr::from_ptr((*pw).pw_name))
        }
    });
    if uid == 0 {
        log("the drives belong to root: refusing to serve them as root (-u USER)");
        std::process::exit(2);
    }
    // SAFETY: the credential calls, in this order, before any thread exists
    let failed = unsafe {
        (match &name {
            Some(n) => libc::initgroups(n.as_ptr(), gid),
            None => libc::setgroups(0, std::ptr::null()),
        }) != 0
            || libc::setgid(gid) != 0
            || libc::setuid(uid) != 0
    };
    if failed {
        log(&format!("cannot become uid {uid}: {}", strerror(errno())));
        std::process::exit(2);
    }
    // a process that changed its uid is not dumpable, and its /proc/self/fd would be root's: SETATTR's chmod and
    // utimes name their confined descriptor there
    // SAFETY: prctl with integer arguments
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 1, 0, 0, 0) };
    log(&format!("serving as uid {uid}"));
}

fn open_device(path: &str) -> Result<i32, i32> {
    let c = CString::new(path).map_err(|_| libc::EINVAL)?;
    // SAFETY: open with a valid path
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if fd < 0 {
        Err(errno())
    } else {
        Ok(fd)
    }
}

fn main() {
    let mut verbose = false;
    let mut workers = 8usize;
    let mut instance: u32 = std::env::var("BERINGIA_INSTANCE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let (mut user, mut listen) = (None::<String>, None::<String>);
    let mut ds: Vec<drives::Drive> = Vec::new();
    let mut positional: Vec<String> = Vec::new();
    // getopt("vj:u:d:l:"), GNU style: options and operands in any order, "--" ends the options
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    let mut opts_done = false;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if opts_done || !a.starts_with('-') || a == "-" {
            positional.push(a.clone());
            continue;
        }
        if a == "--" {
            opts_done = true;
            continue;
        }
        for (k, c) in a[1..].char_indices() {
            let mut value = || {
                let rest = &a[1 + k + 1..];
                if !rest.is_empty() {
                    rest.to_string()
                } else if i < args.len() {
                    i += 1;
                    args[i - 1].clone()
                } else {
                    usage()
                }
            };
            match c {
                'v' => {
                    verbose = true;
                    continue;
                }
                'i' => {
                    let n: i64 = value().trim().parse().unwrap_or(-1);
                    if !(0..64).contains(&n) {
                        usage();
                    }
                    instance = n as u32;
                }
                'j' => {
                    let n: i64 = value().trim().parse().unwrap_or(0);
                    if !(1..=64).contains(&n) {
                        usage();
                    }
                    workers = n as usize;
                }
                'u' => user = Some(value()),
                'l' => listen = Some(value()),
                'd' => {
                    let v = value();
                    let Some((name, rest)) = v.split_once('=') else { usage() };
                    let (path, ro) = match rest.rfind(':') {
                        Some(k) if &rest[k..] == ":ro" => (&rest[..k], true),
                        _ => (rest, false),
                    };
                    if drives::add(&mut ds, name, path, ro).is_err() {
                        std::process::exit(2);
                    }
                }
                _ => usage(),
            }
            break; // an option with a value takes the rest of the word
        }
    }
    if positional.len() > 1 {
        usage();
    }
    let device = positional
        .pop()
        .unwrap_or_else(|| format!("/dev/beringia/{instance}/fs"));
    // SAFETY: ignoring SIGPIPE (sends use MSG_NOSIGNAL too)
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    if ds.is_empty() {
        drives::find_drvfs(&mut ds);
    }
    if ds.is_empty() {
        log("no drives (-d NAME=PATH, or drvfs mounts in /proc/mounts)");
        std::process::exit(2);
    }
    // one descriptor per open file and per operation in flight: as many as the system lets this process have
    // SAFETY: getrlimit/setrlimit into a structure we own
    unsafe {
        let mut rl: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut rl) == 0 {
            rl.rlim_cur = rl.rlim_max;
            libc::setrlimit(libc::RLIMIT_NOFILE, &rl);
        }
    }
    let listener = listen.as_ref().map(|p| {
        if p.len() >= 108 {
            usage();
        }
        let _ = std::fs::remove_file(p);
        std::os::unix::net::UnixListener::bind(p).unwrap_or_else(|e| {
            log(&format!(
                "cannot listen on {p}: {}",
                e.raw_os_error().map_or(e.to_string(), strerror)
            ));
            std::process::exit(2);
        })
    });
    let mut chan = if listener.is_none() {
        open_device(&device).unwrap_or_else(|e| {
            log(&format!("cannot open {device}: {}", strerror(e)));
            std::process::exit(2);
        })
    } else {
        -1
    };
    // SAFETY: geteuid has no arguments
    if unsafe { libc::geteuid() } == 0 {
        drop_privileges(&ds, user.as_deref());
    }
    let nodes: &'static nodes::Table = Box::leak(Box::new(nodes::Table::new()));
    for (k, d) in ds.iter().enumerate() {
        if let Ok(st) = drives::fstat(d.root.as_raw_fd()) {
            nodes.add_root(k, st.st_dev, st.st_ino);
        }
    }
    let n = ds.len();
    let state: &'static ops::State = Box::leak(Box::new(ops::State {
        drives: ds,
        nodes,
        handles: handles::Table::default(),
        verbose,
    }));
    let s: &'static stream::Stream = Box::leak(Box::new(stream::Stream::new(state, listener.is_some())));
    for _ in 0..workers {
        if let Err(e) = std::thread::Builder::new().spawn(move || s.worker()) {
            log(&format!("pthread_create: {e}"));
            std::process::exit(1);
        }
    }
    log(&format!(
        "serving {n} drive{} on {} with {workers} workers",
        if n == 1 { "" } else { "s" },
        listen.as_deref().unwrap_or(&device)
    ));
    loop {
        if let Some(l) = &listener {
            let c = match l.accept() {
                Ok((c, _)) => c,
                Err(e) if e.raw_os_error() == Some(libc::EINTR) => continue,
                Err(e) => {
                    log(&format!("accept: {}", e.raw_os_error().map_or(e.to_string(), strerror)));
                    std::process::exit(1);
                }
            };
            s.set_chan(Some(c.as_raw_fd()));
            s.read(c.as_raw_fd());
            s.new_stream("the connection closed");
            s.set_chan(None);
            drop(c);
        } else {
            s.set_chan(Some(chan));
            match s.read(chan) {
                stream::End::Reset => s.new_stream("the guest's ring was opened again"),
                stream::End::Closed => {
                    log("the device closed: exiting");
                    std::process::exit(0);
                }
                stream::End::Lost => {
                    // lost framing: letting go of the device makes the host forget the ring; the kext then fails
                    // what was in flight and opens a new one, which this server serves from its start
                    s.set_chan(None);
                    // SAFETY: our device descriptor, closed once
                    unsafe { libc::close(chan) };
                    chan = open_device(&device).unwrap_or_else(|e| {
                        log(&format!("cannot open {device} again: {}", strerror(e)));
                        std::process::exit(1);
                    });
                    s.new_stream("a bad request: the device was opened again");
                }
            }
        }
    }
}
