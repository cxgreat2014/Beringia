// SPDX-License-Identifier: GPL-2.0-only
//! The Linux end of the hosted macOS's Ethernet link: `beringia net up | down | status`, as root, while the instance's
//! beringia_host is loaded (the device beringiaN, native/linux/host/net.c; en0 in macOS, native/macos/kexts/BeringiaNet).
//! Moved from tools/net/beringia-net.sh (migration step 6).
//!
//! up: PREFIX.1/24 on the device, IPv4 forwarding, NAT for PREFIX.0/24 out of the default route (an nftables table of
//! its own, beringiaN), and dnsmasq on the device only (DHCP PREFIX.10-50, DNS forwarding to the host's resolvers).
//! Besides the device, that table and dnsmasq, up turns on the host-wide net.ipv4.ip_forward; down puts back the value
//! it had before the first up and removes the rest. PREFIX is 192.168.(77+N) for instance N (docs/adr/0009), or
//! BERINGIA_NET_PREFIX. dnsmasq's pid file, leases and log are in the instance's BERINGIA_STATE (/run/beringiaN); the
//! saved forwarding in BERINGIA_MACHINE_STATE, which every distribution of the VM shares: the down of the last instance
//! whose link is up puts it back. The Windows folders go with the network: up starts tools/net/beringia-share.sh's smbd
//! when its prepare has run (as beringia demo chrome does before the boot), and down stops it.
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use beringia_core::Env;

use super::common::{num, var};
use super::sys::Sys;

struct Link {
    bi: u32,
    dev: String,
    prefix: String,
    table: String,
    state: String,
    machine: String,
    share: PathBuf,
}

impl Link {
    fn of(env: &Env) -> Link {
        let bi: u32 = num(env, "bi", 0);
        let sfx = if bi == 0 { String::new() } else { bi.to_string() };
        let prefix = std::env::var("BERINGIA_NET_PREFIX")
            .ok()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| format!("192.168.{}", 77 + bi));
        Link {
            bi,
            dev: var(env, "BERINGIA_NETDEV").to_string(),
            prefix,
            table: format!("beringia{sfx}"),
            state: var(env, "BERINGIA_STATE").to_string(),
            machine: var(env, "BERINGIA_MACHINE_STATE").to_string(),
            share: env.root().join("tools/net/beringia-share.sh"),
        }
    }

    fn pidfile(&self) -> String {
        format!("{}/dnsmasq.pid", self.state)
    }

    fn saved(&self) -> String {
        format!("{}/ip_forward.before", self.machine)
    }

    fn share(&self, what: &str) -> Command {
        let mut c = Command::new(&self.share);
        c.arg(what)
            .env("BERINGIA_INSTANCE", self.bi.to_string())
            .stdin(Stdio::null());
        c
    }
}

fn root(sys: &Sys) -> Result<(), String> {
    if sys.is_root() {
        Ok(())
    } else {
        Err("run as root (sudo beringia net ...)".into())
    }
}

/// Runs one of the system's programs; its failure ends the command, with what it said.
fn must(sys: &Sys, name: &str, args: &[&str]) -> Result<(), String> {
    let o = sys
        .tool(name)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{name}: {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{name} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

/// The interface of the default route (`ip -4 route show default`: `default via A dev IF ...`).
fn default_dev(routes: &str) -> Option<String> {
    let w: Vec<&str> = routes.lines().next()?.split_whitespace().collect();
    w.iter()
        .position(|x| *x == "dev")
        .and_then(|i| w.get(i + 1))
        .map(|s| s.to_string())
}

/// The NAT and the forwarding of the instance's /24: masquerade out of `wan`, and both directions of the device
/// accepted (no conntrack match, "ct state": the WSL kernel has nftables' ct expression only as a module it does not
/// ship; masquerade itself is built in).
fn ruleset(l: &Link, wan: &str) -> String {
    format!(
        "table ip {t} {{\n\tchain postrouting {{\n\t\ttype nat hook postrouting priority srcnat;\n\t\t\
         ip saddr {p}.0/24 oifname \"{wan}\" masquerade\n\t}}\n\tchain forward {{\n\t\t\
         type filter hook forward priority filter;\n\t\tiifname \"{d}\" accept\n\t\toifname \"{d}\" accept\n\t}}\n}}\n",
        t = l.table,
        p = l.prefix,
        d = l.dev
    )
}

fn nft_load(sys: &Sys, rules: &str) -> bool {
    let Ok(mut c) = sys
        .tool("nft")
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
    else {
        return false;
    };
    let wrote = c
        .stdin
        .take()
        .is_some_and(|mut i| i.write_all(rules.as_bytes()).is_ok());
    c.wait().is_ok_and(|s| s.success()) && wrote
}

/// Stops the dnsmasq that up started (only if the pid file still names a dnsmasq) and waits up to 2 s for it to end.
fn stop_dnsmasq(sys: &Sys, l: &Link) {
    let pf = l.pidfile();
    if let Some(pid) = sys.value(&pf).and_then(|p| p.parse::<i32>().ok()).filter(|p| *p > 0) {
        if sys.value(format!("/proc/{pid}/comm")).as_deref() == Some("dnsmasq") {
            end(pid);
        }
    }
    let _ = fs::remove_file(sys.path(&pf));
}

/// Who holds a DNS or DHCP socket on an address: a process of this distribution, or one that is not visible here
/// (WSL's distributions share the network and not the processes: a run in another one that did not stop).
#[derive(Debug, PartialEq)]
pub enum Holder {
    Here { pid: u32 },
    Elsewhere,
}

/// The holders of `addr`:53 and `addr`:67 in the output of `ss -H -lunp`.
pub fn holders(ss: &str, addr: &str) -> Vec<Holder> {
    ss.lines()
        .filter(|l| {
            l.split_whitespace()
                .nth(3)
                .is_some_and(|local| local == format!("{addr}:53") || local == format!("{addr}:67"))
        })
        .map(|l| {
            let pid = l
                .split("pid=")
                .nth(1)
                .and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok());
            match pid {
                Some(pid) => Holder::Here { pid },
                None => Holder::Elsewhere,
            }
        })
        .collect()
}

/// A dnsmasq that holds this link's address without being the pid file's: one of this instance that an earlier run
/// left (its command line names the link's device) is ended; one of another distribution cannot be, and is named.
fn clear_strays(sys: &Sys, l: &Link) -> Result<(), String> {
    let addr = format!("{}.1", l.prefix);
    let ss = sys.text("ss", ["-H", "-lunp"]).unwrap_or_default();
    for h in holders(&ss, &addr) {
        match h {
            Holder::Here { pid } => {
                let cmd = fs::read(sys.path(format!("/proc/{pid}/cmdline"))).unwrap_or_default();
                let ours = String::from_utf8_lossy(&cmd)
                    .split('\0')
                    .any(|a| a == format!("--interface={}", l.dev));
                if ours && sys.value(format!("/proc/{pid}/comm")).as_deref() == Some("dnsmasq") {
                    end(pid as i32);
                }
            }
            Holder::Elsewhere => {
                return Err(format!(
                    "net up: {addr} is taken by a dnsmasq of another WSL distribution (a run there that did not \
                     stop): run 'beringia net down' there"
                ))
            }
        }
    }
    Ok(())
}

/// SIGTERM to a dnsmasq, and up to 2 s for it to end.
fn end(pid: i32) {
    // SAFETY: kill has no memory preconditions; the pid is dnsmasq's, as /proc says.
    unsafe { libc::kill(pid, libc::SIGTERM) };
    for _ in 0..10 {
        // SAFETY: as above; signal 0 only asks whether it is still there.
        if unsafe { libc::kill(pid, 0) } != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Extract IPv4 upstream DNS nameservers from `/etc/resolv.conf` (WSL2 automatically mirrors Windows and VPN DNS
/// here) so dnsmasq forwards guest lookups through the Windows host DNS when `network.host_dns = true` (v0.4.0).
pub fn parse_resolv_nameservers(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some(rest) = line.strip_prefix("nameserver") else {
            continue;
        };
        let ip = rest.trim();
        if !ip.is_empty() && ip.parse::<std::net::Ipv4Addr>().is_ok() && !out.iter().any(|s| s == ip) {
            out.push(ip.to_string());
        }
    }
    out
}

pub fn up(env: &Env, sys: &Sys) -> Result<String, String> {
    root(sys)?;
    let l = Link::of(env);
    if !sys.quiet("ip", ["link", "show", &l.dev]) {
        let sfx = if l.bi == 0 { String::new() } else { l.bi.to_string() };
        return Err(format!("no {} (is beringia_host{sfx}.ko loaded?)", l.dev));
    }
    for d in [&l.state, &l.machine] {
        fs::create_dir_all(sys.path(d)).map_err(|e| format!("{d}: {e}"))?;
    }
    must(sys, "ip", &["link", "set", &l.dev, "up"])?;
    let addr = format!("{}.1/24", l.prefix);
    let have = sys
        .text("ip", ["-4", "addr", "show", "dev", &l.dev])
        .unwrap_or_default();
    if !have.contains(&format!(" {addr} ")) {
        must(sys, "ip", &["addr", "add", &addr, "dev", &l.dev])?;
    }
    // DHCP and DNS first: the link is usable to the host even if NAT cannot be set up
    stop_dnsmasq(sys, &l);
    clear_strays(sys, &l)?;
    let p = &l.prefix;
    let s = &l.state;
    let mut dns_args: Vec<String> = vec![
        format!("--interface={}", l.dev),
        "--bind-interfaces".into(),
        "--except-interface=lo".into(),
        format!("--pid-file={}", l.pidfile()),
        format!("--dhcp-range={p}.10,{p}.50,12h"),
        format!("--dhcp-option=option:router,{p}.1"),
        format!("--dhcp-option=option:dns-server,{p}.1"),
        format!("--dhcp-leasefile={s}/dnsmasq.leases"),
        "--dhcp-authoritative".into(),
        "--log-dhcp".into(),
        format!("--log-facility={s}/dnsmasq.log"),
    ];
    let host_dns_on = env
        .get("BERINGIA_HOST_DNS")
        .map(|v| v != "0" && v != "false")
        .unwrap_or_else(|| {
            beringia_core::config::load(&beringia_core::env::config_path(), beringia_core::env::linux_cpus())
                .ok()
                .and_then(|c| c.get("network.host_dns").ok().cloned())
                .is_none_or(|v| matches!(v, beringia_core::config::Value::Bool(true)))
        });
    if host_dns_on {
        if let Ok(resolv) = fs::read_to_string(sys.path("/etc/resolv.conf")) {
            for ns in parse_resolv_nameservers(&resolv) {
                dns_args.push(format!("--server={ns}"));
            }
        }
    }
    let dns_refs: Vec<&str> = dns_args.iter().map(String::as_str).collect();
    must(sys, "dnsmasq", &dns_refs)?;
    if !sys.exists(l.saved()) {
        let v = sys
            .text("sysctl", ["-n", "net.ipv4.ip_forward"])
            .ok_or("sysctl -n net.ipv4.ip_forward failed")?;
        sys.write(l.saved(), &format!("{v}\n"))
            .map_err(|e| format!("{}: {e}", l.saved()))?;
    }
    must(sys, "sysctl", &["-qw", "net.ipv4.ip_forward=1"])?;
    let wan = default_dev(&sys.text("ip", ["-4", "route", "show", "default"]).unwrap_or_default());
    let _ = sys.quiet("nft", ["delete", "table", "ip", &l.table]);
    let nat = match &wan {
        Some(w) if nft_load(sys, &ruleset(&l, w)) => format!("via {w}"),
        _ => {
            eprintln!(
                "beringia net: warning: no NAT (default route: {}); the link reaches the host only",
                wan.as_deref().unwrap_or("none")
            );
            "off".to_string()
        }
    };
    // the shares need the address; a share that fails must not take the network down with it
    if sys.exists(format!("{s}/share/smb.conf")) && !l.share("up").status().is_ok_and(|st| st.success()) {
        eprintln!("beringia net: warning: the Windows folders did not start");
    }
    Ok(format!(
        "{} {addr}, NAT {nat}, DHCP {p}.10-50 (leases {s}/dnsmasq.leases)",
        l.dev
    ))
}

pub fn down(env: &Env, sys: &Sys) -> Result<String, String> {
    root(sys)?;
    let l = Link::of(env);
    let _ = l.share("down").stdout(Stdio::null()).status();
    stop_dnsmasq(sys, &l);
    // one of this instance that the pid file no longer names; another distribution's is not this down's to report
    let _ = clear_strays(sys, &l);
    let _ = sys.quiet("nft", ["delete", "table", "ip", &l.table]);
    // another instance's link still forwards (its NAT table is there): leave forwarding on for it
    let tables = sys.text("nft", ["list", "tables", "ip"]).unwrap_or_default();
    let other = tables.lines().any(|t| {
        t.trim()
            .strip_prefix("table ip beringia")
            .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
    });
    if !other {
        if let Some(v) = sys.value(l.saved()) {
            let _ = sys.quiet("sysctl", ["-qw", &format!("net.ipv4.ip_forward={v}")]);
            let _ = fs::remove_file(sys.path(l.saved()));
        }
    }
    if sys.quiet("ip", ["link", "show", &l.dev]) {
        must(sys, "ip", &["addr", "flush", "dev", &l.dev])?;
        must(sys, "ip", &["link", "set", &l.dev, "down"])?;
    }
    Ok("down".into())
}

pub fn status(env: &Env, sys: &Sys) -> Result<String, String> {
    let l = Link::of(env);
    let mut s = Vec::new();
    s.push(
        sys.text("ip", ["-br", "addr", "show", &l.dev])
            .unwrap_or_else(|| format!("no {}", l.dev)),
    );
    let running = sys
        .value(l.pidfile())
        .and_then(|p| p.parse::<i32>().ok())
        .filter(|p| *p > 0)
        // SAFETY: signal 0 only asks whether the process is there.
        .is_some_and(|p| unsafe { libc::kill(p, 0) } == 0);
    s.push(format!("dnsmasq: {}", if running { "running" } else { "not running" }));
    if let Ok(leases) = sys.read(format!("{}/dnsmasq.leases", l.state)) {
        s.push(leases.trim_end().to_string());
    }
    let nat = sys.quiet("nft", ["list", "table", "ip", &l.table]);
    s.push(format!("nat: {}", if nat { "on" } else { "off" }));
    if let Some(st) = sys.text("ip", ["-s", "link", "show", &l.dev]) {
        s.extend(st.lines().skip(2).take(4).map(str::to_string));
    }
    Ok(s.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::{default_dev, holders, Holder};

    #[test]
    fn the_default_routes_device() {
        assert_eq!(
            default_dev("default via 172.20.0.1 dev eth0 proto kernel\n").as_deref(),
            Some("eth0")
        );
        assert_eq!(default_dev(""), None);
        assert_eq!(default_dev("default via 1.2.3.4"), None);
    }
    #[test]
    fn a_foreign_dnsmasq_is_named() {
        assert_eq!(
            holders("UNCONN 0 0 192.168.77.1:53 0.0.0.0:*\n", "192.168.77.1"),
            [Holder::Elsewhere]
        );
    }

    #[test]
    fn our_dnsmasq_is_ours() {
        assert_eq!(
            holders(
                "UNCONN 0 0 192.168.77.1:53 0.0.0.0:* users:((\"dnsmasq\",pid=341935,fd=6))\n",
                "192.168.77.1"
            ),
            [Holder::Here { pid: 341935 }]
        );
    }

    #[test]
    fn other_addresses_do_not_count() {
        assert!(holders(
            "UNCONN 0 0 127.0.0.53%lo:53 0.0.0.0:*\nUNCONN 0 0 192.168.77.10:53 0.0.0.0:*\n",
            "192.168.77.1"
        )
        .is_empty());
    }

    #[test]
    fn parse_resolv_nameservers_filters_and_deduplicates_ipv4() {
        let sample = "# generated by WSL\nnameserver 10.255.255.254\nnameserver 1.1.1.1 # cloudflare\nnameserver 10.255.255.254\nnameserver 2001:4860:4860::8888\nnameserver not-an-ip\n";
        assert_eq!(
            super::parse_resolv_nameservers(sample),
            vec!["10.255.255.254".to_string(), "1.1.1.1".to_string()]
        );
    }
}
