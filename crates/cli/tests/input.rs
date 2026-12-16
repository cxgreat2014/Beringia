// SPDX-License-Identifier: GPL-2.0-only
//! `beringia input` (was tools/input/inject.py) as a script calls it: the records each command writes, to a device
//! that is a raw pseudo-terminal (a character device whose other end gives back the bytes) or printed with -n; where
//! the device comes from (-d, -i, BERINGIA_INPUT_DEV, BERINGIA_INSTANCE, `beringia -i N input`), and the refusals of
//! anything that is not a character device; the host's counters; the errors and their exit status.
#![cfg(target_os = "linux")]
use std::fs;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-input-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn input_env(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_beringia"));
    c.args(args)
        .env_remove("BERINGIA_INPUT_DEV")
        .env_remove("BERINGIA_INSTANCE")
        .env_remove("BERINGIA_TEST_SYSROOT")
        .stdin(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn input(args: &[&str]) -> Output {
    let mut a = vec!["input"];
    a.extend_from_slice(args);
    input_env(&a, &[])
}

fn out(o: &Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// A record as the dry run prints it.
fn rec(t: u32, code: u32, x: i32, y: i32, buttons: u32, down: u32) -> Vec<u8> {
    [t, code, x as u32, y as u32, buttons, down, 0, 0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

fn lines(records: &[Vec<u8>]) -> String {
    records
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let hex: Vec<String> = r.iter().map(|b| format!("{b:02x}")).collect();
            format!("{i:2}: {}\n", hex.join(" "))
        })
        .collect()
}

fn dry(args: &[&str]) -> (Option<i32>, String, String) {
    let mut a = vec!["-n", "--delay", "0"];
    a.extend_from_slice(args);
    out(&input(&a))
}

fn key(code: u32, down: u32) -> Vec<u8> {
    rec(1, code, 0, 0, 0, down)
}

fn ptr(x: i32, y: i32, buttons: u32) -> Vec<u8> {
    rec(2, 0, x, y, buttons, 0)
}

const KEEP: u32 = 0xffff_ffff;

#[test]
fn each_command_writes_its_records() {
    let ok = |args: &[&str], records: &[Vec<u8>]| {
        assert_eq!(dry(args), (Some(0), lines(records), String::new()), "{args:?}");
    };
    ok(&["key", "a"], &[key(4, 1), key(4, 0)]);
    ok(&["key", "A", "down"], &[key(4, 1)]);
    ok(&["key", "lshift", "up"], &[key(0xe1, 0)]);
    ok(&["key", "F5", "tap"], &[key(0x3e, 1), key(0x3e, 0)]);
    ok(&["key", "a", "DOWN"], &[key(4, 1), key(4, 0)]);
    ok(&["key", "cmd", "x", "y"], &[key(0xe3, 1), key(0xe3, 0)]);
    ok(&["keydown", "Return"], &[key(0x28, 1)]);
    ok(&["KEYUP", "esc", "down"], &[key(0x29, 0)]);
    ok(&["key", "!"], &[key(0x1e, 1), key(0x1e, 0)]);
    ok(
        &["text", "a", "B"],
        &[
            key(4, 1),
            key(4, 0),
            key(0x2c, 1),
            key(0x2c, 0),
            key(0xe1, 1),
            key(5, 1),
            key(5, 0),
            key(0xe1, 0),
        ],
    );
    ok(&["text", ""], &[]);
    ok(&["move", "0.5", "0.6"], &[ptr(16384, 19660, KEEP)]);
    ok(&["move", "640", "400"], &[ptr(640, 400, KEEP)]);
    ok(&["move", "0.5", "40000"], &[ptr(0, 32767, KEEP)]);
    ok(&["move", "16383.5", "-0.5"], &[ptr(16384, 0, KEEP)]);
    ok(&["move", " 1_0 ", "1e3"], &[ptr(10, 1000, KEEP)]);
    ok(&["click"], &[ptr(-1, -1, 1), ptr(-1, -1, 0)]);
    ok(&["click", "RIGHT", "down"], &[ptr(-1, -1, 2)]);
    ok(&["click", "middle", "up"], &[ptr(-1, -1, 0)]);
    ok(&["click", "down"], &[ptr(-1, -1, 1)]);
    ok(&["scroll", "down"], &[rec(3, 0, 0, -120, 0, 0)]);
    ok(
        &["scroll", "up", "2.5"],
        &[rec(3, 0, 0, 120, 0, 0), rec(3, 0, 0, 120, 0, 0), rec(3, 0, 0, 60, 0, 0)],
    );
    ok(&["scroll", "Left", "0.5"], &[rec(3, 0, -60, 0, 0, 0)]);
    ok(&["scroll", "right", "1"], &[rec(3, 0, 120, 0, 0, 0)]);
    ok(&["raw", "1", "0x04", "0", "0", "0", "1"], &[key(4, 1)]);
    ok(
        &["raw", "0o7", "0b101", "-1", "+5", "0xffffffff", " 6 "],
        &[rec(7, 5, -1, 5, KEEP, 6)],
    );
}

#[test]
fn the_scripts_errors() {
    let fails = |args: &[&str], msg: &str| {
        assert_eq!(
            dry(args),
            (Some(1), String::new(), format!("beringia input: {msg}\n")),
            "{args:?}"
        );
    };
    fails(&["key"], "key needs a name");
    fails(&["keyup"], "key needs a name");
    fails(&["key", "nope"], "no key named 'nope'");
    fails(&["key", "Nope"], "no key named 'Nope'");
    fails(&["key", "É"], "no key named 'é'");
    fails(&["key", "'x"], "no key named \"'x\"");
    fails(&["text"], "text needs a string");
    fails(&["text", "aé"], "no key named 'é'");
    fails(&["move", "1"], "move needs X Y");
    fails(&["move", "x", "1"], "could not convert string to float: 'x'");
    fails(&["move", "nan", "1"], "cannot convert float NaN to integer");
    fails(&["move", "1", "-inf"], "cannot convert float infinity to integer");
    fails(&["click", "x"], "click action must be down/up");
    fails(&["click", "left", "DOWN"], "click action must be down/up");
    fails(&["scroll"], "scroll up|down|left|right [NOTCHES]");
    fails(&["scroll", "up", "1", "2"], "scroll up|down|left|right [NOTCHES]");
    fails(&["scroll", "up", "0.004"], "scroll needs a positive number of notches");
    fails(&["scroll", "up", "-1"], "scroll needs a positive number of notches");
    fails(&["raw", "1"], "raw TYPE CODE X Y BUTTONS DOWN");
    fails(
        &["raw", "007", "0", "0", "0", "0", "0"],
        "invalid literal for int() with base 0: '007'",
    );
    fails(
        &["raw", "-1", "0", "0", "0", "0", "x"],
        "invalid literal for int() with base 0: 'x'",
    );
    fails(
        &["raw", "-1", "0", "0", "0", "0", "0"],
        "'I' format requires 0 <= number <= 4294967295",
    );
    fails(
        &["raw", "0", "0", "0", "2147483648", "0", "0"],
        "'i' format requires -2147483648 <= number <= 2147483647",
    );
    fails(&["Nope"], "unknown command nope");
    let o = out(&input(&["-x", "key", "a"]));
    assert_eq!(
        o,
        (Some(1), String::new(), "beringia input: unknown option -x\n".into())
    );
    let o = out(&input(&["--delay", "x", "-h"]));
    assert_eq!(o.2, "beringia input: invalid literal for int() with base 10: 'x'\n");
    let o = out(&input(&["-n", "-d"]));
    assert_eq!(o, (Some(1), String::new(), "beringia input: -d needs a value\n".into()));
    // a delay too long to wait for stops the first wait, not the commands that do not wait
    let big = "99999999999999999999999999";
    assert_eq!(out(&input(&["-n", "--delay", big, "move", "1", "1"])).0, Some(0));
    let o = out(&input(&["-n", "--delay", big, "key", "a"]));
    assert_eq!(
        o,
        (
            Some(1),
            String::new(),
            "beringia input: timestamp out of range for platform time_t\n".into()
        )
    );
}

#[test]
fn help_and_no_command() {
    let (code, stdout, stderr) = out(&input(&["-n", "-h", "-x"]));
    assert_eq!((code, stderr.as_str()), (Some(0), ""));
    assert!(stdout.starts_with("\nberingia input: drive") && stdout.ends_with("HID usages.\n\n"));
    let (code, stdout2, _) = out(&input(&["--delay", "0"]));
    assert_eq!((code, stdout2), (Some(2), stdout));
}

/// A raw pseudo-terminal: the device is its slave end, the bytes come out of the master.
struct Pty {
    master: OwnedFd,
    _slave: OwnedFd,
    path: String,
}

impl Pty {
    fn new() -> Pty {
        // SAFETY: plain libc calls on descriptors this function owns; the name buffer is large enough.
        unsafe {
            let m = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
            assert!(m >= 0);
            assert_eq!(libc::grantpt(m), 0);
            assert_eq!(libc::unlockpt(m), 0);
            let mut name = [0 as libc::c_char; 128];
            assert_eq!(libc::ptsname_r(m, name.as_mut_ptr(), name.len()), 0);
            let path = std::ffi::CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
            let s = libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY);
            assert!(s >= 0);
            let mut t: libc::termios = std::mem::zeroed();
            assert_eq!(libc::tcgetattr(s, &mut t), 0);
            libc::cfmakeraw(&mut t);
            assert_eq!(libc::tcsetattr(s, libc::TCSANOW, &t), 0);
            Pty {
                master: OwnedFd::from_raw_fd(m),
                _slave: OwnedFd::from_raw_fd(s),
                path,
            }
        }
    }

    /// What has been written so far.
    fn take(&self) -> Vec<u8> {
        let mut got = Vec::new();
        loop {
            let mut p = libc::pollfd {
                fd: self.master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one pollfd; a read into a buffer of its own length.
            unsafe {
                if libc::poll(&mut p, 1, 100) <= 0 {
                    return got;
                }
                let mut buf = [0u8; 4096];
                let n = libc::read(self.master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len());
                if n <= 0 {
                    return got;
                }
                got.extend_from_slice(&buf[..n as usize]);
            }
        }
    }
}

#[test]
fn the_device_gets_the_records() {
    let pty = Pty::new();
    let o = input(&["-d", &pty.path, "text", "Hi"]);
    assert_eq!(out(&o), (Some(0), String::new(), String::new()));
    let want: Vec<u8> = [
        key(0xe1, 1),
        key(0x0b, 1),
        key(0x0b, 0),
        key(0xe1, 0),
        key(0x0c, 1),
        key(0x0c, 0),
    ]
    .concat();
    assert_eq!(pty.take(), want);
    // the same bytes as the dry run prints, through BERINGIA_INPUT_DEV
    for args in [
        &["scroll", "down", "2"][..],
        &["move", "0.25", "0.75"],
        &["click", "right"],
        &["raw", "3", "0", "1", "-2", "0", "0"],
    ] {
        let mut a = vec!["input", "--delay", "0"];
        a.extend_from_slice(args);
        let o = input_env(&a, &[("BERINGIA_INPUT_DEV", &pty.path), ("BERINGIA_INSTANCE", "x")]);
        assert_eq!(out(&o), (Some(0), String::new(), String::new()), "{args:?}");
        let got = pty.take();
        let printed = dry(args).1;
        assert_eq!(
            lines(&got.chunks(32).map(<[u8]>::to_vec).collect::<Vec<_>>()),
            printed,
            "{args:?}"
        );
    }
    // what came before a character without a key is written, then it stops
    let o = input(&["-d", &pty.path, "--delay", "0", "text", "aé"]);
    assert_eq!(
        out(&o),
        (Some(1), String::new(), "beringia input: no key named 'é'\n".into())
    );
    assert_eq!(pty.take(), [key(4, 1), key(4, 0)].concat());
    // an explicit device wins over -i, in either order
    let o = input(&["-i", "x", "-d", &pty.path, "-i", "7", "keydown", "z"]);
    assert_eq!(out(&o).0, Some(0));
    assert_eq!(pty.take(), key(0x1d, 1));
}

#[test]
fn where_the_device_is() {
    let root = dir("where");
    fs::create_dir_all(root.join("dev")).unwrap();
    let sysroot = root.to_str().unwrap();
    let run = |args: &[&str], env: &[(&str, &str)]| {
        let mut e = vec![("BERINGIA_TEST_SYSROOT", sysroot)];
        e.extend_from_slice(env);
        out(&input_env(args, &e))
    };
    let missing = |dev: &str| {
        format!(
            "beringia input: no input device {dev}; /dev/beringia-input (instance N: /dev/beringia-inputN) exists \
             while beringia_host.ko (beringia_hostN.ko) is loaded\n"
        )
    };
    let i0 = "/dev/beringia-input";
    assert_eq!(run(&["input", "key", "a"], &[]), (Some(1), String::new(), missing(i0)));
    assert_eq!(run(&["input", "key", "a"], &[("BERINGIA_INSTANCE", "")]).2, missing(i0));
    assert_eq!(
        run(&["input", "key", "a"], &[("BERINGIA_INSTANCE", "00")]).2,
        missing(i0)
    );
    assert_eq!(
        run(&["input", "key", "a"], &[("BERINGIA_INSTANCE", "01")]).2,
        missing("/dev/beringia-input1")
    );
    assert_eq!(
        run(&["input", "-i", "2", "key", "a"], &[("BERINGIA_INSTANCE", "x")]).2,
        missing("/dev/beringia-input2")
    );
    assert_eq!(
        run(&["-i", "3", "input", "key", "a"], &[]).2,
        missing("/dev/beringia-input3")
    );
    assert_eq!(run(&["-i", "3", "input", "-n", "-i", "4", "key", "a"], &[]).0, Some(0));
    assert_eq!(
        run(&["-i", "3", "input", "-d", "/dev/x", "key", "a"], &[]).2,
        missing("/dev/x")
    );
    assert_eq!(
        run(
            &["input", "key", "a"],
            &[("BERINGIA_INPUT_DEV", "/dev/other"), ("BERINGIA_INSTANCE", "1")]
        )
        .2,
        missing("/dev/other")
    );
    assert_eq!(
        run(
            &["input", "key", "a"],
            &[("BERINGIA_INPUT_DEV", ""), ("BERINGIA_INSTANCE", "1")]
        )
        .2,
        missing("/dev/beringia-input1")
    );
    let bad = (Some(1), String::new(), "not an instance number: x\n".to_string());
    assert_eq!(run(&["input", "-n", "key", "a"], &[("BERINGIA_INSTANCE", "x")]), bad);
    assert_eq!(
        run(&["input"], &[("BERINGIA_INSTANCE", "x")]),
        bad,
        "before the help a missing command gives"
    );
    assert_eq!(run(&["input", "-n", "-i", "x", "key", "a"], &[]), bad);
    assert_eq!(
        run(&["input", "-n", "-i", "-1", "key", "a"], &[]).2,
        "not an instance number: -1\n"
    );
    // a file where the device should be is refused, and never written
    fs::write(root.join("dev/beringia-input"), b"").unwrap();
    assert_eq!(
        run(&["input", "key", "a"], &[]),
        (
            Some(1),
            String::new(),
            "beringia input: /dev/beringia-input is not a character device (is beringia_host loaded? remove the \
             file)\n"
                .into()
        )
    );
    assert_eq!(fs::read(root.join("dev/beringia-input")).unwrap(), b"");
    // nor created
    assert!(!root.join("dev/beringia-input1").exists());
    // a directory: the error as Python words it
    let d = root.join("adir");
    fs::create_dir_all(&d).unwrap();
    let ds = d.to_str().unwrap();
    assert_eq!(
        run(&["input", "-d", ds, "key", "a"], &[]).2,
        format!("beringia input: [Errno 21] Is a directory: '{ds}'\n")
    );
    // a key without a name is found before the device is opened
    assert_eq!(
        run(&["input", "-d", "/nowhere", "key", "nope"], &[]).2,
        "beringia input: no key named 'nope'\n"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn state_prints_the_hosts_counters() {
    let root = dir("state");
    let sysroot = root.to_str().unwrap();
    let run = |args: &[&str]| out(&input_env(args, &[("BERINGIA_TEST_SYSROOT", sysroot)]));
    assert_eq!(
        run(&["input", "state"]),
        (
            Some(1),
            "beringia input: host stats unavailable: [Errno 2] No such file or directory: \
             '/sys/class/misc/beringia-input/stats'\n"
                .into(),
            String::new()
        )
    );
    let stats = root.join("sys/class/misc/beringia-input");
    fs::create_dir_all(&stats).unwrap();
    fs::write(stats.join("stats"), "queued 3 dropped 0 coalesced 1\r\n").unwrap();
    // instance 0's counters whatever the device, as the script read them
    let o = run(&["input", "-i", "1", "STATE", "extra"]);
    assert_eq!(o, (Some(0), "queued 3 dropped 0 coalesced 1\n".into(), String::new()));
    let _ = fs::remove_dir_all(&root);
}
