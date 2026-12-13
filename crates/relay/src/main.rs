// SPDX-License-Identifier: GPL-2.0-only
//! beringia-relay: gpud's frames (viewer link v2: the desktop as surface 0, the captured windows) into the VAIL v2
//! section Windows maps, and the reader's ACKs and input back up (crates/relay/README.md).
//!
//!   beringia-gpud --link v2--> beringia-relay --VAIL v2 section--> beringia-windows
//!        ^                        |    ^                                |
//!        +-- ACK, INPUT ----------+    +-- ACK, STOP, INPUT (AF_VSOCK) --+
//!
//! It runs in WSLg's system distribution, the one that has the DAX mount Windows sees (/mnt/shared_memory). The
//! relay is the link's one reader: on a FRAME it copies the slot into a free slot of the section, and when the window
//! ACKs that frame, the ACK goes up and frees gpud's slot. A frame it cannot write goes back up at once; a slot the
//! window has not ACKed for --stall-ms is released (gpud's STALLED). The daemon gone (BYE, EOF) ends the relay with 1,
//! SIGTERM or SIGINT with 0; either way the section file is removed.
mod control;
mod link;
mod section;

use control::{Control, Rec as Ctl};
use link::{Link, Rec};
use section::{now_ns, Frame, Lock, Section};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

const USAGE: &str =
    "usage: beringia-relay [--instance N] [--vm GUID] [--link PATH] [--section NAME] [--section-bytes N] \
[--mount DIR] [--port N | --control PATH] [--connect-timeout S] [--stall-ms MS]";
const STATS_NS: u64 = 10_000_000_000;

static QUIT: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    QUIT.store(true, Ordering::Relaxed);
}

struct Args {
    instance: u32,
    vm: Option<String>,
    link: String,
    section: String,
    section_bytes: u64,
    mount: String,
    port: u32,
    control: Option<String>,
    connect_timeout: u64,
    stall_ms: u64,
}

fn number(v: Option<String>) -> Result<u64, String> {
    let v = v.ok_or("a value is missing")?;
    let r = match v.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16),
        None => v.parse(),
    };
    r.map_err(|_| format!("{v}: not a number"))
}

fn args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let mut a = Args {
        instance: 0,
        vm: None,
        link: String::new(),
        section: String::new(),
        section_bytes: beringia_wire::VAIL2_MAX_BYTES as u64,
        mount: "/mnt/shared_memory".into(),
        port: 0,
        control: None,
        connect_timeout: 60,
        stall_ms: 500,
    };
    let (mut link, mut section, mut port) = (None, None, None);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--instance" => a.instance = number(it.next())? as u32,
            "--vm" => a.vm = it.next(),
            "--link" => link = it.next(),
            "--section" => section = it.next(),
            "--section-bytes" => a.section_bytes = number(it.next())?,
            "--mount" => a.mount = it.next().ok_or("--mount needs a directory")?,
            "--port" => port = Some(number(it.next())? as u32),
            "--control" => a.control = it.next(),
            "--connect-timeout" => a.connect_timeout = number(it.next())?,
            "--stall-ms" => a.stall_ms = number(it.next())?,
            _ => return Err(format!("{k}: unknown")),
        }
    }
    if a.instance > 999 || a.connect_timeout < 1 || !(10..=60000).contains(&a.stall_ms) {
        return Err("--instance 0..999, --connect-timeout >= 1, --stall-ms 10..60000".into());
    }
    // the per-instance names (docs/adr/0009-two-instances.md; gpud's link2::socket_path)
    let n = a.instance;
    let suffix = if n > 0 { format!("-{n}") } else { String::new() };
    a.link = link.unwrap_or(format!("/mnt/wslg/beringia-vail2{suffix}.sock"));
    a.section = section.unwrap_or(format!("beringia-vail2{suffix}"));
    a.port = port.unwrap_or(47839 + n);
    if a.section.contains('/') || a.section.is_empty() {
        return Err(format!("--section {}: a bare name", a.section));
    }
    Ok(a)
}

/// The uid gpud may run as besides root: its device's owner, when this distribution has the device, else ours.
fn owner(instance: u32) -> u32 {
    let path = if instance > 0 {
        format!("/dev/beringia-gpu{instance}")
    } else {
        "/dev/beringia-gpu".to_string()
    };
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid
    std::fs::metadata(path)
        .map(|m| m.uid())
        .unwrap_or_else(|_| unsafe { libc::getuid() })
}

/// The counters, in the order and with the names the C relay this replaced printed them.
fn stats_line(tag: &str, s: &Section, c: &Counts) -> String {
    let t = &s.stats;
    let (p50, p95, max) = t.copy_percentiles();
    format!(
        "{tag} published={} acks={} ignored={} dropped={} refused={} refused_surfaces={} released={} stalled={} \
         stopped={} surfaces={} stop={} inputs={} input_errors={} copy_p50_us={p50} copy_p95_us={p95} copy_max_us={max}",
        t.published,
        t.acks,
        t.ignored,
        t.dropped,
        t.refused,
        t.refused_surfaces,
        c.released,
        t.stalled,
        t.stopped_frames,
        s.surfaces(),
        s.stopped() as u32,
        c.inputs,
        c.input_errors
    )
}

#[derive(Default)]
struct Counts {
    released: u64,
    ack_errors: u64,
    setups: u64,
    inputs: u64,
    input_errors: u64,
    link_gone: bool,
}

fn release(link: &Link, rel: &mut Vec<(u32, u64, u64)>, c: &mut Counts) {
    for (s, f, e) in rel.drain(..) {
        match link.ack(s, f, e) {
            Ok(()) => c.released += 1,
            Err(_) => c.ack_errors += 1,
        }
    }
}

/// The loop: the link's records, the reader's records, the stall deadlines, the counters every 10 s. Returns when
/// the daemon is gone or a signal came.
fn serve(link: &mut Link, sec: &mut Section, ctl: &mut Control, c: &mut Counts) {
    let mut rel = Vec::new();
    let mut stats_at = now_ns() + STATS_NS;
    while !QUIT.load(Ordering::Relaxed) {
        let now = now_ns();
        let mut until = stats_at.min(now + 1_000_000_000);
        if let Some(t) = sec.next_stall() {
            until = until.min(t);
        }
        let mut pf = vec![
            libc::pollfd {
                fd: link.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: ctl.listener(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        if ctl.conn() >= 0 {
            pf.push(libc::pollfd {
                fd: ctl.conn(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let timeout = until.saturating_sub(now).div_ceil(1_000_000) as i32;
        // SAFETY: poll over pf
        unsafe { libc::poll(pf.as_mut_ptr(), pf.len() as libc::nfds_t, timeout) };
        sec.expire(now_ns(), &mut rel);
        release(link, &mut rel, c);
        if pf[0].revents != 0 {
            while let Some(r) = link.next() {
                match r {
                    Rec::Setup => c.setups += 1,
                    Rec::Frame(f) => {
                        match link.view(&f) {
                            Some(v) => sec.frame(
                                &Frame {
                                    surface: &v.surface,
                                    frame: f.frame,
                                    epoch: f.epoch,
                                    pixels: v.pixels,
                                },
                                &mut rel,
                            ),
                            None => rel.push((f.surface_id, f.frame, f.epoch)), // not in the pool as named
                        }
                        release(link, &mut rel, c);
                    }
                    Rec::Unmap(s, e) => sec.unmap(s, e),
                    Rec::Gone => {
                        c.link_gone = true;
                        return;
                    }
                }
            }
        }
        if pf[1].revents & libc::POLLIN != 0 {
            ctl.accept(); // a new reader replaces a stale one
        } else if pf.len() > 2 && pf[2].revents != 0 {
            for r in ctl.read().unwrap_or_default() {
                match r {
                    Ctl::Ack(s, f, e) => {
                        if sec.ack(s, f, e) {
                            // the section's slot is free: gpud may reuse its own
                            if link.ack(s, f, e).is_err() {
                                c.ack_errors += 1;
                            }
                        }
                    }
                    Ctl::Stop => sec.stop(),
                    Ctl::Input(s, ev) => match link.input(s, ev) {
                        Ok(()) => c.inputs += 1,
                        Err(_) => c.input_errors += 1,
                    },
                    Ctl::Other => sec.stats.ignored += 1,
                }
                sec.control_taken();
            }
        }
        if now_ns() >= stats_at {
            println!("{}", stats_line("VAIL2_RELAY_STATS", sec, c));
            stats_at = now_ns() + STATS_NS;
        }
    }
}

fn main() -> ExitCode {
    let a = match args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("beringia-relay: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let file = format!("{}/{}", a.mount.trim_end_matches('/'), a.section);
    let _lock = match Lock::take(&file) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("beringia-relay: {e}");
            return ExitCode::from(1);
        }
    };
    let mut sec = match Section::create(&file, a.section_bytes, a.stall_ms) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("beringia-relay: {e}");
            return ExitCode::from(1);
        }
    };
    let mut ctl = match Control::listen(a.control.as_deref(), a.port) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("beringia-relay: {e}");
            return ExitCode::from(1);
        }
    };
    let vm =
        a.vm.clone()
            .or_else(|| std::env::var("WSL2_VM_ID").ok())
            .filter(|v| !v.is_empty());
    let object = match vm {
        Some(vm) => format!("WSL\\{vm}\\wslg\\{}", a.section),
        None => a.section.clone(),
    };
    println!(
        "VAIL2_RELAY_READY file={file} path={object} bytes={} slots={} surfaces={} stall_ms={} link={}",
        sec.bytes(),
        beringia_wire::VAIL2_SLOTS,
        beringia_wire::VAIL2_MAX_SURFACES,
        a.stall_ms,
        a.link
    );
    // SAFETY: the handlers of SIGINT and SIGTERM (no SA_RESTART: poll returns), SIGPIPE ignored
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let mut c = Counts::default();
    let deadline = now_ns() + a.connect_timeout * 1_000_000_000;
    let mut link = None;
    let mut why = String::new();
    while link.is_none() && !QUIT.load(Ordering::Relaxed) && now_ns() < deadline {
        match Link::connect(&a.link, owner(a.instance)) {
            Ok(l) => link = Some(l),
            Err(e) => {
                why = e;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
    let mut failed = false;
    match link.as_mut() {
        Some(l) => serve(l, &mut sec, &mut ctl, &mut c),
        None if !QUIT.load(Ordering::Relaxed) => {
            eprintln!("beringia-relay: {why}");
            failed = true;
        }
        None => {}
    }
    drop(link);
    failed |= c.link_gone;
    let t = &sec.stats;
    println!("{}", stats_line("VAIL2_RELAY_STATS", &sec, &c));
    println!(
        "VAIL2_RELAY_DONE published={} acks={} ignored={} dropped={} refused={} refused_surfaces={} released={} \
         stalled={} stopped={} surfaces={} stop={} result={} control_seq={} setups={} unmaps={} control_connects={} \
         ack_errors={} link_gone={} inputs={} input_errors={}",
        t.published,
        t.acks,
        t.ignored,
        t.dropped,
        t.refused,
        t.refused_surfaces,
        c.released,
        t.stalled,
        t.stopped_frames,
        sec.surfaces(),
        sec.stopped() as u32,
        failed as u32,
        t.control_seq,
        c.setups,
        t.unmaps,
        ctl.connects,
        c.ack_errors,
        c.link_gone as u32,
        c.inputs,
        c.input_errors
    );
    drop(sec); // the file removed
    ExitCode::from(failed as u8)
}
