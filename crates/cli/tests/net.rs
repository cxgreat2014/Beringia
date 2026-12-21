// SPDX-License-Identifier: GPL-2.0-only
//! beringia net up, down and status without a machine (moved from tools/net/beringia-net.sh, migration step 6): the
//! program runs with BERINGIA_TEST_SYSROOT and fake ip, dnsmasq, sysctl and nft in front of PATH, which log what they
//! are asked; the repository's tools/net/beringia-share.sh is a fake that logs too.
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const FAKES: &[(&str, &str)] = &[
    (
        "ip",
        r##"echo "ip $*" >> "$FAKE_LOG"
case "$*" in
"link show "*|"-br addr show "*|"-s link show "*) [ -z "${FAKE_NODEV:-}" ] || exit 1 ;;
"-4 addr show dev "*) [ -z "${FAKE_ADDR:-}" ] || printf '5: %s\n    inet %s scope global %s\n' "$4" "$FAKE_ADDR" "$4" ;;
"-4 route show default") [ -n "${FAKE_NOROUTE:-}" ] || echo "default via 172.20.0.1 dev eth0 proto kernel" ;;
esac
exit 0"##,
    ),
    ("dnsmasq", r##"echo "dnsmasq $*" >> "$FAKE_LOG""##),
    (
        "sysctl",
        r##"echo "sysctl $*" >> "$FAKE_LOG"; [ "$1" = -n ] && echo "${FAKE_FWD:-0}"; exit 0"##,
    ),
    (
        "nft",
        r##"echo "nft $*" >> "$FAKE_LOG"
case "$*" in
"-f -") cat >> "$FAKE_LOG" ;;
"list tables ip") [ -z "${FAKE_TABLES:-}" ] || printf '%s\n' "$FAKE_TABLES" ;;
"list table ip "*) exit "${FAKE_NAT_RC:-1}" ;;
esac
exit 0"##,
    ),
];

struct Machine {
    dir: PathBuf,
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Machine {
    fn new(name: &str) -> Machine {
        let dir = std::env::temp_dir().join(format!("beringia-net-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in ["root/proc", "root/run", "root/mnt/wsl", "bin", "repo/tools/net", "work"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        let mut fakes: Vec<(String, String)> = FAKES.iter().map(|(n, b)| (format!("bin/{n}"), b.to_string())).collect();
        fakes.push((
            "repo/tools/net/beringia-share.sh".into(),
            r##"echo "share $* instance=${BERINGIA_INSTANCE:-}" >> "$FAKE_LOG""##.into(),
        ));
        for (p, body) in fakes {
            let p = dir.join(p);
            fs::write(&p, format!("#!/bin/bash\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Machine { dir }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    /// A path of the machine (/run/..., /mnt/wsl/...) as the test sees it.
    fn m(&self, machine: &str) -> PathBuf {
        self.p(&format!("root{machine}"))
    }

    fn log(&self) -> String {
        fs::read_to_string(self.p("log")).unwrap_or_default()
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let path = format!("{}:{}", self.p("bin").display(), std::env::var("PATH").unwrap());
        let mut c = Command::new(env!("CARGO_BIN_EXE_beringia"));
        c.args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.p("work"))
            .env("BERINGIA_TEST_SYSROOT", self.p("root"))
            .env("FAKE_LOG", self.p("log"))
            .env("BERINGIA_ROOT", self.p("repo"))
            .env("BERINGIA_LOCAL_ENV", "")
            .env("BERINGIA_CONFIG", "/nonexistent")
            .env("BERINGIA_WORK", self.p("work"))
            .env("BERINGIA_CARVE", "0x20000000:0xc0000000,0x200000000:0x140000000");
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    /// Where IPv4 forwarding's value before the first up is kept: BERINGIA_MACHINE_STATE (/mnt/wsl/beringia in WSL).
    fn saved(&self) -> PathBuf {
        let o = self.run(&["env"], &[]);
        let s = String::from_utf8_lossy(&o.stdout).into_owned();
        let v = s
            .lines()
            .find_map(|l| l.strip_prefix("BERINGIA_MACHINE_STATE="))
            .unwrap_or_else(|| panic!("no BERINGIA_MACHINE_STATE in beringia env: {s}"))
            .to_string();
        self.m(&format!("{v}/ip_forward.before"))
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The lines of `log` appear in this order (each after the one before).
fn in_order(log: &str, lines: &[&str]) {
    let mut at = 0;
    for l in lines {
        match log[at..].find(l) {
            Some(i) => at += i + l.len(),
            None => panic!("{l:?} not after position {at} in:\n{log}"),
        }
    }
}

const DNSMASQ0: &str = "dnsmasq --interface=beringia0 --bind-interfaces --except-interface=lo \
--pid-file=/run/beringia/0/dnsmasq.pid --dhcp-range=192.168.77.10,192.168.77.50,12h \
--dhcp-option=option:router,192.168.77.1 --dhcp-option=option:dns-server,192.168.77.1 \
--dhcp-leasefile=/run/beringia/0/dnsmasq.leases --dhcp-authoritative --log-dhcp \
--log-facility=/run/beringia/0/dnsmasq.log";

#[test]
fn up_gives_the_link_its_address_dhcp_forwarding_and_nat() {
    let m = Machine::new("up");
    let o = m.run(&["net", "up"], &[]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(
        out(&o).contains(
            "beringia0 192.168.77.1/24, NAT via eth0, DHCP 192.168.77.10-50 (leases /run/beringia/0/dnsmasq.leases)"
        ),
        "{}",
        out(&o)
    );
    let log = m.log();
    in_order(
        &log,
        &[
            "ip link show beringia0\n",
            "ip link set beringia0 up\n",
            "ip -4 addr show dev beringia0\n",
            "ip addr add 192.168.77.1/24 dev beringia0\n",
            DNSMASQ0,
            "sysctl -n net.ipv4.ip_forward\n",
            "sysctl -qw net.ipv4.ip_forward=1\n",
            "ip -4 route show default\n",
            "nft delete table ip beringia\n",
            "nft -f -\n",
            "table ip beringia {",
            "type nat hook postrouting priority srcnat;",
            "ip saddr 192.168.77.0/24 oifname \"eth0\" masquerade",
            "type filter hook forward priority filter;",
            "iifname \"beringia0\" accept",
            "oifname \"beringia0\" accept",
        ],
    );
    assert!(
        !log.contains("share "),
        "no Windows folders without their prepare: {log}"
    );
    assert_eq!(fs::read_to_string(m.saved()).unwrap(), "0\n");
    assert!(m.m("/run/beringia/0").is_dir());
}

#[test]
fn an_address_already_there_and_a_saved_forwarding_are_kept() {
    let m = Machine::new("again");
    let saved = m.saved();
    fs::create_dir_all(saved.parent().unwrap()).unwrap();
    fs::write(&saved, "1\n").unwrap();
    let o = m.run(&["net", "up"], &[("FAKE_ADDR", "192.168.77.1/24"), ("FAKE_FWD", "1")]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let log = m.log();
    assert!(!log.contains("ip addr add"), "{log}");
    assert!(!log.contains("sysctl -n"), "the value before the first up stays: {log}");
    assert_eq!(fs::read_to_string(&saved).unwrap(), "1\n");
}

#[test]
fn instance_1_has_its_own_device_prefix_table_and_state() {
    let m = Machine::new("one");
    let o = m.run(&["net", "up"], &[("BERINGIA_INSTANCE", "1")]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(
        out(&o).contains(
            "beringia1 192.168.78.1/24, NAT via eth0, DHCP 192.168.78.10-50 (leases /run/beringia/1/dnsmasq.leases)"
        ),
        "{}",
        out(&o)
    );
    let log = m.log();
    for l in [
        "ip link set beringia1 up",
        "--pid-file=/run/beringia/1/dnsmasq.pid",
        "--dhcp-range=192.168.78.10,192.168.78.50,12h",
        "nft delete table ip beringia1\n",
        "table ip beringia1 {",
        "ip saddr 192.168.78.0/24 oifname \"eth0\" masquerade",
    ] {
        assert!(log.contains(l), "{l:?} in {log}");
    }
}

#[test]
fn without_the_device_nothing_is_done() {
    let m = Machine::new("nodev");
    let o = m.run(&["net", "up"], &[("FAKE_NODEV", "1")]);
    assert!(!o.status.success());
    assert!(
        err(&o).contains("no beringia0 (is beringia_host.ko loaded?)"),
        "{}",
        err(&o)
    );
    assert_eq!(m.log(), "ip link show beringia0\n");
}

#[test]
fn without_a_default_route_the_link_reaches_the_host_only() {
    let m = Machine::new("noroute");
    let o = m.run(&["net", "up"], &[("FAKE_NOROUTE", "1")]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains("beringia0 192.168.77.1/24, NAT off,"), "{}", out(&o));
    assert!(
        err(&o).contains("warning: no NAT (default route: none); the link reaches the host only"),
        "{}",
        err(&o)
    );
    assert!(!m.log().contains("nft -f -"));
}

#[test]
fn the_windows_folders_start_with_the_network_and_stop_with_it() {
    let m = Machine::new("share");
    fs::create_dir_all(m.m("/run/beringia/0/share")).unwrap();
    fs::write(m.m("/run/beringia/0/share/smb.conf"), "[global]\n").unwrap();
    assert!(m.run(&["net", "up"], &[]).status.success());
    in_order(&m.log(), &["nft -f -\n", "share up instance=0\n"]);
    assert!(m.run(&["net", "down"], &[]).status.success());
    in_order(
        &m.log(),
        &[
            "share up instance=0\n",
            "share down instance=0\n",
            "nft delete table ip beringia\n",
        ],
    );
}

/// A process standing in for dnsmasq, its pid in the instance's pid file and `dnsmasq` as its name in /proc.
fn dnsmasq(m: &Machine, comm: &str) -> std::process::Child {
    let child = Command::new("sleep").arg("30").spawn().unwrap();
    let pid = child.id();
    fs::create_dir_all(m.m(&format!("/proc/{pid}"))).unwrap();
    fs::write(m.m(&format!("/proc/{pid}/comm")), format!("{comm}\n")).unwrap();
    fs::create_dir_all(m.m("/run/beringia/0")).unwrap();
    fs::write(m.m("/run/beringia/0/dnsmasq.pid"), format!("{pid}\n")).unwrap();
    child
}

fn ended(child: &mut std::process::Child) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn down_stops_dnsmasq_removes_nat_and_puts_forwarding_back() {
    let m = Machine::new("down");
    let mut d = dnsmasq(&m, "dnsmasq");
    let saved = m.saved();
    fs::create_dir_all(saved.parent().unwrap()).unwrap();
    fs::write(&saved, "1\n").unwrap();
    let o = m.run(&["net", "down"], &[]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(ended(&mut d), "dnsmasq was not stopped");
    assert!(!m.m("/run/beringia/0/dnsmasq.pid").exists());
    in_order(
        &m.log(),
        &[
            "share down instance=0\n",
            "nft delete table ip beringia\n",
            "nft list tables ip\n",
            "sysctl -qw net.ipv4.ip_forward=1\n",
            "ip link show beringia0\n",
            "ip addr flush dev beringia0\n",
            "ip link set beringia0 down\n",
        ],
    );
    assert!(!saved.exists());
    assert!(out(&o).contains("down"), "{}", out(&o));
}

#[test]
fn down_leaves_forwarding_on_while_another_instances_nat_is_there() {
    let m = Machine::new("other");
    let saved = m.saved();
    fs::create_dir_all(saved.parent().unwrap()).unwrap();
    fs::write(&saved, "0\n").unwrap();
    let o = m.run(&["net", "down"], &[("FAKE_TABLES", "table ip beringia1")]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(!m.log().contains("ip_forward="), "{}", m.log());
    assert!(saved.exists());
}

#[test]
fn a_pid_file_that_names_another_program_kills_nothing() {
    let m = Machine::new("notdns");
    let mut d = dnsmasq(&m, "sleep");
    let o = m.run(&["net", "down"], &[]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(d.try_wait().unwrap().is_none(), "another program was killed");
    assert!(!m.m("/run/beringia/0/dnsmasq.pid").exists());
    let _ = d.kill();
    let _ = d.wait();
}

#[test]
fn status_says_what_is_there() {
    let m = Machine::new("status");
    let o = m.run(&["net", "status"], &[("FAKE_NODEV", "1")]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let s = out(&o);
    for l in ["no beringia0", "dnsmasq: not running", "nat: off"] {
        assert!(s.contains(l), "{l:?} in {s}");
    }
    let o = m.run(&["net", "status"], &[("FAKE_NAT_RC", "0")]);
    assert!(out(&o).contains("nat: on"), "{}", out(&o));
}

#[test]
fn not_as_root_it_says_so() {
    let m = Machine::new("user");
    // without BERINGIA_TEST_SYSROOT the program acts on this machine: as a user, it refuses before anything
    let path = format!("{}:{}", m.p("bin").display(), std::env::var("PATH").unwrap());
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let o = Command::new(env!("CARGO_BIN_EXE_beringia"))
        .args(["net", "up"])
        .env("PATH", path)
        .env("FAKE_LOG", m.p("log"))
        .env("BERINGIA_ROOT", m.p("repo"))
        .env("BERINGIA_LOCAL_ENV", "")
        .env("BERINGIA_CONFIG", "/nonexistent")
        .env_remove("BERINGIA_TEST_SYSROOT")
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(err(&o).contains("run as root"), "{}", err(&o));
    assert_eq!(m.log(), "");
}
