// SPDX-License-Identifier: GPL-2.0-only
//! Safe client for `/dev/beringia-ctl` (ADR 0019 dynamic multi-instance host control) and host module lifecycle helpers
//! (`beringia ps`, `beringia host load|unload`).
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::Path;

use beringia_abi::{
    beringia_ctl_create, beringia_ctl_destroy, beringia_ctl_dump, beringia_ctl_event, beringia_ctl_info,
    beringia_ctl_list, beringia_ctl_selftest, beringia_ctl_shutdown, beringia_ctl_status, beringia_ctl_suspend,
    BERINGIA_ABI_VERSION, BERINGIA_CPU_AUTO, BERINGIA_CTL_CREATE, BERINGIA_CTL_DESTROY, BERINGIA_CTL_DEVICE,
    BERINGIA_CTL_DEVICE_EVENT, BERINGIA_CTL_DUMP, BERINGIA_CTL_INFO, BERINGIA_CTL_LIST, BERINGIA_CTL_RESUME,
    BERINGIA_CTL_SELFTEST, BERINGIA_CTL_SHUTDOWN, BERINGIA_CTL_STATUS, BERINGIA_CTL_SUSPEND, BERINGIA_INST_AUTO,
    BERINGIA_MAX_INSTANCES, BERINGIA_SHUTDOWN_F_ESCALATE, BERINGIA_STATE_HALTED, BERINGIA_STATE_RUNNING,
    BERINGIA_STATE_STARTING, BERINGIA_STATE_STOPPING, BERINGIA_STATE_SUSPENDED,
};
use beringia_core::Env;
use serde_json::json;

use super::common::{build_modules, var};
use super::machine;
use super::sys::Sys;

/// Copy a UTF-8 string into a NUL-terminated fixed `c_char` buffer, refusing overflow.
pub fn copy_cstr(dst: &mut [libc::c_char], src: &str, field: &str) -> Result<(), String> {
    let bytes = src.as_bytes();
    if bytes.contains(&0) {
        return Err(format!("{field} contains a NUL byte"));
    }
    if bytes.len() >= dst.len() {
        return Err(format!(
            "{field} is too long ({} bytes, max {})",
            bytes.len(),
            dst.len() - 1
        ));
    }
    dst.fill(0);
    for (d, &b) in dst.iter_mut().zip(bytes.iter()) {
        *d = b as libc::c_char;
    }
    Ok(())
}

fn cstr_lossy(buf: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = buf.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Human-readable state name for `beringia_ctl_status::state`.
pub fn state_name(state: u32) -> &'static str {
    match state {
        BERINGIA_STATE_STARTING => "starting",
        BERINGIA_STATE_RUNNING => "running",
        BERINGIA_STATE_HALTED => "halted",
        BERINGIA_STATE_STOPPING => "stopping",
        BERINGIA_STATE_SUSPENDED => "suspended",
        _ => "unknown",
    }
}

fn fake_log(line: &str) {
    if let Ok(p) = std::env::var("FAKE_LOG") {
        if !p.is_empty() {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(p) {
                let _ = writeln!(f, "{line}");
            }
        }
    }
}

fn fake_fail(op: &str) -> bool {
    std::env::var("FAKE_CTL_FAIL")
        .ok()
        .is_some_and(|v| v.split_whitespace().any(|w| w == op))
}

fn open(sys: &Sys, write: bool) -> Result<File, String> {
    let p = sys.path(BERINGIA_CTL_DEVICE);
    OpenOptions::new()
        .read(true)
        .write(write)
        .open(&p)
        .map_err(|e| format!("{BERINGIA_CTL_DEVICE}: {e}"))
}

fn do_ioctl<T>(f: &File, cmd: u64, arg: &mut T, name: &str) -> Result<(), String> {
    // SAFETY: `cmd` matches the kernel ABI struct `T` defined in native/include/beringia/ctl.h.
    let rc = unsafe { libc::ioctl(f.as_raw_fd(), cmd as libc::c_ulong, arg as *mut T) };
    if rc < 0 {
        Err(format!("{name}: {}", std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

pub fn info(sys: &Sys) -> Result<beringia_ctl_info, String> {
    if sys.is_test() {
        if !machine::module_loaded(sys, "beringia_host") {
            return Err(format!("{BERINGIA_CTL_DEVICE}: No such file or directory"));
        }
        let active = machine::instances(sys);
        let used_cpus = machine::all_hosted_cpus(sys).len() as u32;
        let online = 16u32;
        return Ok(beringia_ctl_info {
            abi_version: BERINGIA_ABI_VERSION,
            host_version: 2,
            max_instances: BERINGIA_MAX_INSTANCES,
            active_instances: active.len() as u32,
            loader_registered: u32::from(machine::module_loaded(sys, "beringia_xnu")),
            online_cpus: online,
            free_cpus: online.saturating_sub(1 + used_cpus),
            reserved0: 0,
            total_low_bytes: 3u64 << 30,
            free_low_bytes: (3u64 << 30).saturating_sub(active.len() as u64 * (256u64 << 20)),
            total_high_bytes: 5u64 << 30,
            free_high_bytes: (5u64 << 30).saturating_sub(active.len() as u64 * (1u64 << 30)),
        });
    }
    let f = open(sys, false)?;
    let mut out = beringia_ctl_info::default();
    do_ioctl(&f, BERINGIA_CTL_INFO, &mut out, "BERINGIA_CTL_INFO")?;
    Ok(out)
}

pub fn create(sys: &Sys, req: &mut beringia_ctl_create) -> Result<u32, String> {
    if sys.is_test() {
        if fake_fail("create") {
            return Err("BERINGIA_CTL_CREATE: simulated failure".into());
        }
        if !machine::module_loaded(sys, "beringia_host") || !machine::module_loaded(sys, "beringia_xnu") {
            return Err("BERINGIA_CTL_CREATE: host or loader not loaded".into());
        }
        let id = if req.id == BERINGIA_INST_AUTO {
            (0..BERINGIA_MAX_INSTANCES)
                .find(|&i| !machine::active(sys, i))
                .ok_or("BERINGIA_CTL_CREATE: no free instance slots")?
        } else {
            if machine::active(sys, req.id) {
                return Err(format!("BERINGIA_CTL_CREATE: instance {} already exists", req.id));
            }
            req.id
        };
        req.id = id;
        let used = machine::all_hosted_cpus(sys);
        let ncpus = req.ncpus.max(1);
        let first = if req.first_linux_cpu == BERINGIA_CPU_AUTO {
            let mut cand = 1u32;
            while (cand..cand + ncpus).any(|c| used.contains(&c)) {
                cand += 1;
            }
            cand
        } else {
            let f = req.first_linux_cpu;
            if (f..f + ncpus).any(|c| used.contains(&c)) {
                return Err(format!(
                    "BERINGIA_CTL_CREATE: Linux CPUs {f}-{} already in use",
                    f + ncpus - 1
                ));
            }
            f
        };
        let mut mask = 0u64;
        for c in first..first + ncpus {
            if c < 64 {
                mask |= 1u64 << c;
            }
        }
        let inst_dir = sys.path(format!("/sys/class/beringia/inst{id}"));
        std::fs::create_dir_all(&inst_dir).map_err(|e| e.to_string())?;
        let state = std::env::var("FAKE_STATE").unwrap_or_else(|_| "running".into());
        let _ = std::fs::write(inst_dir.join("state"), format!("{state} halt_reason=0 uptime_ns=1\n"));
        let _ = std::fs::write(
            inst_dir.join("cpus"),
            format!("ncpus={ncpus} first_linux_cpu={first} mask={mask:#x}\n"),
        );
        let _ = std::fs::write(
            inst_dir.join("mem"),
            format!(
                "low_pa=0x20000000 low_size={} total_ram={} ranges=2\n",
                if req.low_bytes > 0 { req.low_bytes } else { 256 << 20 },
                req.ram_bytes
            ),
        );
        let _ = std::fs::write(inst_dir.join("shutdown"), "");
        let _ = std::fs::write(inst_dir.join("dump"), "");
        fake_log(&format!(
            "ctl create id={id} ncpus={ncpus} first_linux_cpu={first} ram={} low={} kernel={} disk={} boot_uuid={} boot_args=\"{}\"",
            req.ram_bytes,
            req.low_bytes,
            cstr_lossy(&req.kernel),
            cstr_lossy(&req.disk),
            cstr_lossy(&req.boot_uuid),
            cstr_lossy(&req.boot_args),
        ));
        return Ok(id);
    }
    let f = open(sys, true)?;
    do_ioctl(&f, BERINGIA_CTL_CREATE, req, "BERINGIA_CTL_CREATE")?;
    Ok(req.id)
}

pub fn status(sys: &Sys, id: u32) -> Result<beringia_ctl_status, String> {
    if sys.is_test() {
        if !machine::active(sys, id) {
            return Err(format!("BERINGIA_CTL_STATUS: instance {id} not found"));
        }
        let cpus = machine::inst_cpus(sys, id);
        let mut mask = 0u64;
        for &c in &cpus {
            if c < 64 {
                mask |= 1u64 << c;
            }
        }
        let st_str = sys
            .value(format!("/sys/class/beringia/inst{id}/state"))
            .unwrap_or_default();
        let state = match st_str.split_whitespace().next() {
            Some("halted") => BERINGIA_STATE_HALTED,
            Some("stopping") => BERINGIA_STATE_STOPPING,
            Some("starting") => BERINGIA_STATE_STARTING,
            _ => BERINGIA_STATE_RUNNING,
        };
        return Ok(beringia_ctl_status {
            id,
            state,
            ncpus: cpus.len() as u32,
            first_linux_cpu: cpus.first().copied().unwrap_or(0),
            cpu_mask: mask,
            ..Default::default()
        });
    }
    let f = open(sys, false)?;
    let mut st = beringia_ctl_status {
        id,
        ..Default::default()
    };
    do_ioctl(&f, BERINGIA_CTL_STATUS, &mut st, "BERINGIA_CTL_STATUS")?;
    Ok(st)
}

pub fn list(sys: &Sys) -> Result<Vec<beringia_ctl_status>, String> {
    if sys.is_test() {
        let mut items = Vec::new();
        for id in machine::instances(sys) {
            if let Ok(st) = status(sys, id) {
                items.push(st);
            }
        }
        return Ok(items);
    }
    let f = open(sys, false)?;
    let mut out = beringia_ctl_list {
        count: BERINGIA_MAX_INSTANCES,
        ..Default::default()
    };
    do_ioctl(&f, BERINGIA_CTL_LIST, &mut out, "BERINGIA_CTL_LIST")?;
    let n = (out.count as usize).min(out.items.len());
    Ok(out.items[..n].to_vec())
}

pub fn shutdown(sys: &Sys, id: u32, escalate: bool) -> Result<(), String> {
    if sys.is_test() {
        fake_log(&format!("ctl shutdown id={id} escalate={}", u8::from(escalate)));
        if fake_fail("shutdown") {
            return Err("BERINGIA_CTL_SHUTDOWN: simulated failure".into());
        }
        return Ok(());
    }
    let f = open(sys, true)?;
    let mut req = beringia_ctl_shutdown {
        id,
        flags: if escalate { BERINGIA_SHUTDOWN_F_ESCALATE } else { 0 },
    };
    do_ioctl(&f, BERINGIA_CTL_SHUTDOWN, &mut req, "BERINGIA_CTL_SHUTDOWN")
}

pub fn dump(sys: &Sys, id: u32, filter: &str) -> Result<(), String> {
    if sys.is_test() {
        fake_log(&format!("ctl dump id={id} filter={filter}"));
        return Ok(());
    }
    let f = open(sys, true)?;
    let mut req = beringia_ctl_dump {
        id,
        ..Default::default()
    };
    copy_cstr(&mut req.filter, filter, "dump filter")?;
    do_ioctl(&f, BERINGIA_CTL_DUMP, &mut req, "BERINGIA_CTL_DUMP")
}

#[allow(dead_code)]
pub fn device_event(sys: &Sys, id: u32, bit: u32) -> Result<(), String> {
    if sys.is_test() {
        fake_log(&format!("ctl device_event id={id} bit={bit}"));
        return Ok(());
    }
    let f = open(sys, true)?;
    let mut req = beringia_ctl_event { id, bit };
    do_ioctl(&f, BERINGIA_CTL_DEVICE_EVENT, &mut req, "BERINGIA_CTL_DEVICE_EVENT")
}

pub fn destroy(sys: &Sys, id: u32) -> Result<(), String> {
    if sys.is_test() {
        fake_log(&format!("ctl destroy id={id}"));
        if fake_fail("destroy") {
            return Err("BERINGIA_CTL_DESTROY: simulated failure".into());
        }
        let _ = std::fs::remove_dir_all(sys.path(format!("/sys/class/beringia/inst{id}")));
        return Ok(());
    }
    let f = open(sys, true)?;
    let mut req = beringia_ctl_destroy { id, flags: 0 };
    do_ioctl(&f, BERINGIA_CTL_DESTROY, &mut req, "BERINGIA_CTL_DESTROY")
}

pub fn selftest(sys: &Sys, instances: u32, ncpus: u32, seconds: u32) -> Result<(), String> {
    if sys.is_test() {
        fake_log(&format!(
            "ctl selftest instances={instances} ncpus={ncpus} seconds={seconds}"
        ));
        return Ok(());
    }
    let f = open(sys, true)?;
    let mut req = beringia_ctl_selftest {
        instances,
        ncpus,
        seconds,
        flags: 0,
    };
    do_ioctl(&f, BERINGIA_CTL_SELFTEST, &mut req, "BERINGIA_CTL_SELFTEST")
}

/// Warm-suspend hosted macOS instance `id` (parks all hosted CPUs off host CPU spinning while retaining RAM, v0.6.0).
pub fn suspend(sys: &Sys, id: u32) -> Result<(), String> {
    if sys.is_test() {
        fake_log(&format!("ctl suspend id={id}"));
        let p = sys.path(format!("/sys/class/beringia/inst{id}/state"));
        let _ = std::fs::write(&p, "suspended halt_reason=0 uptime_ns=1\n");
        return Ok(());
    }
    let f = open(sys, true)?;
    let mut req = beringia_ctl_suspend { id, flags: 0 };
    do_ioctl(&f, BERINGIA_CTL_SUSPEND, &mut req, "BERINGIA_CTL_SUSPEND")
}

/// Instant warm-resume hosted macOS instance `id` from suspended state (v0.6.0).
pub fn resume(sys: &Sys, id: u32) -> Result<(), String> {
    if sys.is_test() {
        fake_log(&format!("ctl resume id={id}"));
        let p = sys.path(format!("/sys/class/beringia/inst{id}/state"));
        let _ = std::fs::write(&p, "running halt_reason=0 uptime_ns=2\n");
        return Ok(());
    }
    let f = open(sys, true)?;
    let mut req = beringia_ctl_suspend { id, flags: 0 };
    do_ioctl(&f, BERINGIA_CTL_RESUME, &mut req, "BERINGIA_CTL_RESUME")
}

fn insmod(sys: &Sys, ko: &Path, args: &[String]) -> Result<(), String> {
    let ok = sys
        .tool("insmod")
        .arg(ko)
        .args(args)
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        Ok(())
    } else {
        Err(format!("insmod {} failed", ko.display()))
    }
}

/// Ensure the resident `beringia_host.ko` and `beringia_xnu.ko` modules are loaded.
/// Returns `(loaded_host_now, loaded_loader_now)`.
pub fn ensure_loaded(env: &Env, sys: &Sys) -> Result<(bool, bool), String> {
    let (mut host_loaded, mut xnu_loaded) = (false, false);
    if !machine::module_loaded(sys, "beringia_host") {
        let carve = var(env, "BERINGIA_CARVE");
        let ram = var(env, "BERINGIA_RAM");
        if carve.is_empty() && ram.is_empty() {
            return Err("set BERINGIA_CARVE to the memmap= reservations (docs/setup/wsl2.md)".into());
        }
        let host_ko = env.root().join("native/linux/host/beringia_host.ko");
        let mut args = Vec::new();
        if !carve.is_empty() {
            args.push(format!("carve={carve}"));
        }
        if !ram.is_empty() {
            args.push(format!("ram={ram}"));
        }
        insmod(sys, &host_ko, &args)?;
        if sys.is_test() {
            let _ = std::fs::write(sys.path(BERINGIA_CTL_DEVICE), "");
        }
        host_loaded = true;
    }
    if !machine::module_loaded(sys, "beringia_xnu") {
        let xnu_ko = env.root().join("native/linux/loader/beringia_xnu.ko");
        if let Err(e) = insmod(sys, &xnu_ko, &[]) {
            if host_loaded {
                sys.quiet("rmmod", ["beringia_host"]);
            }
            return Err(e);
        }
        xnu_loaded = true;
    }
    Ok((host_loaded, xnu_loaded))
}

/// `beringia host load`: build (unless `BERINGIA_NO_BUILD=1`) and load the resident host + loader modules.
pub fn cmd_host_load(env: &Env, sys: &Sys) -> Result<(), String> {
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    if var(env, "BERINGIA_NO_BUILD") != "1" {
        build_modules(env, sys)?;
    }
    let (h, x) = ensure_loaded(env, sys)?;
    println!(
        "beringia_host: {}, beringia_xnu: {}",
        if h { "loaded" } else { "already loaded" },
        if x { "loaded" } else { "already loaded" }
    );
    Ok(())
}

/// `beringia host unload`: unload `beringia_xnu` and `beringia_host` when no instances are active.
pub fn cmd_host_unload(sys: &Sys) -> Result<(), String> {
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    let active = machine::instances(sys);
    if !active.is_empty() {
        let ids: Vec<String> = active.iter().map(u32::to_string).collect();
        return Err(format!(
            "active instance(s) still running ({}): stop them first with beringia -i N stop --run",
            ids.join(", ")
        ));
    }
    if machine::module_loaded(sys, "beringia_xnu") && !sys.quiet("rmmod", ["beringia_xnu"]) {
        return Err("rmmod beringia_xnu failed".into());
    }
    if machine::module_loaded(sys, "beringia_host") {
        let mut unloaded = false;
        for _ in 0..6 {
            if sys.quiet("rmmod", ["beringia_host"]) || !machine::module_loaded(sys, "beringia_host") {
                unloaded = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        if !unloaded {
            return Err("rmmod beringia_host failed (a process may still hold a device open)".into());
        }
        if sys.is_test() {
            let _ = std::fs::remove_file(sys.path(BERINGIA_CTL_DEVICE));
        }
    }
    println!("unloaded");
    Ok(())
}

fn fmt_mib(bytes: u64) -> String {
    format!("{} MiB", bytes >> 20)
}

fn fmt_cpus(mask: u64) -> String {
    let cpus: Vec<String> = (0..64u32)
        .filter(|&c| (mask & (1u64 << c)) != 0)
        .map(|c| c.to_string())
        .collect();
    if cpus.is_empty() {
        "-".into()
    } else {
        cpus.join(",")
    }
}

/// `beringia ps [--json]`: list resident host pool info and all active instances.
pub fn cmd_ps(sys: &Sys, as_json: bool) -> Result<(), String> {
    let host_loaded = machine::module_loaded(sys, "beringia_host");
    let xnu_loaded = machine::module_loaded(sys, "beringia_xnu");
    let has_ctl = sys.is_test() || sys.path(BERINGIA_CTL_DEVICE).exists();

    if !host_loaded || !has_ctl {
        if as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "host_loaded": host_loaded,
                    "loader_loaded": xnu_loaded,
                    "instances": [],
                }))
                .map_err(|e| e.to_string())?
            );
        } else {
            println!("host: not loaded (0 active instances)");
        }
        return Ok(());
    }

    match (info(sys), list(sys)) {
        (Ok(inf), Ok(items)) => {
            if as_json {
                let rows: Vec<serde_json::Value> = items
                    .iter()
                    .map(|st| {
                        json!({
                            "id": st.id,
                            "state": state_name(st.state),
                            "ncpus": st.ncpus,
                            "first_linux_cpu": st.first_linux_cpu,
                            "cpu_mask": format!("{:#x}", st.cpu_mask),
                            "fb": format!("{}x{}", st.fb_width, st.fb_height),
                            "low_pa": format!("{:#x}", st.low_pa),
                            "low_size": st.low_size,
                            "total_ram_bytes": st.total_ram_bytes,
                            "uptime_secs": st.uptime_ns / 1_000_000_000,
                            "halt_reason": st.halt_reason,
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "host_loaded": true,
                        "loader_loaded": inf.loader_registered != 0,
                        "abi_version": inf.abi_version,
                        "host_version": inf.host_version,
                        "max_instances": inf.max_instances,
                        "active_instances": inf.active_instances,
                        "online_cpus": inf.online_cpus,
                        "free_cpus": inf.free_cpus,
                        "total_low_bytes": inf.total_low_bytes,
                        "free_low_bytes": inf.free_low_bytes,
                        "total_high_bytes": inf.total_high_bytes,
                        "free_high_bytes": inf.free_high_bytes,
                        "instances": rows,
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "host: v{} (abi {})  loader: {}  cpus: {}/{} free  low: {}/{} free  high: {}/{} free  instances: {}/{}",
                    inf.host_version,
                    inf.abi_version,
                    if inf.loader_registered != 0 { "ready" } else { "not loaded" },
                    inf.free_cpus,
                    inf.online_cpus,
                    fmt_mib(inf.free_low_bytes),
                    fmt_mib(inf.total_low_bytes),
                    fmt_mib(inf.free_high_bytes),
                    fmt_mib(inf.total_high_bytes),
                    inf.active_instances,
                    inf.max_instances,
                );
                if items.is_empty() {
                    println!("(no active instances)");
                } else {
                    println!(
                        "{:<4} {:<10} {:<12} {:<12} {:<12} {:<10} UPTIME",
                        "ID", "STATE", "CPUS", "RAM", "LOW", "FB"
                    );
                    for st in &items {
                        println!(
                            "{:<4} {:<10} {:<12} {:<12} {:<12} {:<10} {}s",
                            st.id,
                            state_name(st.state),
                            fmt_cpus(st.cpu_mask),
                            fmt_mib(st.total_ram_bytes),
                            fmt_mib(st.low_size),
                            format!("{}x{}", st.fb_width, st.fb_height),
                            st.uptime_ns / 1_000_000_000,
                        );
                    }
                }
            }
            Ok(())
        }
        // Non-root users without /dev/beringia-ctl access can still see sysfs instance summaries.
        (Err(_), _) | (_, Err(_)) => {
            let ids = machine::instances(sys);
            if as_json {
                let rows: Vec<serde_json::Value> = ids
                    .iter()
                    .map(|&id| {
                        let st = sys
                            .value(format!("/sys/class/beringia/inst{id}/state"))
                            .unwrap_or_default();
                        let state = st.split_whitespace().next().unwrap_or("unknown").to_string();
                        json!({
                            "id": id,
                            "state": state,
                            "cpus": machine::inst_cpus(sys, id),
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "host_loaded": host_loaded,
                        "loader_loaded": xnu_loaded,
                        "instances": rows,
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "host: loaded (run as root for full pool stats)  instances: {}",
                    ids.len()
                );
                for id in ids {
                    let st = sys
                        .value(format!("/sys/class/beringia/inst{id}/state"))
                        .unwrap_or_else(|| "unknown".into());
                    let cpus = sys
                        .value(format!("/sys/class/beringia/inst{id}/cpus"))
                        .unwrap_or_default();
                    println!("  inst{id}: {st}  {cpus}");
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_cstr_terminates_and_rejects_overflow() {
        let mut buf = [1 as libc::c_char; 8];
        copy_cstr(&mut buf, "abc", "x").unwrap();
        assert_eq!(&buf[..4], &[b'a' as i8, b'b' as i8, b'c' as i8, 0]);
        assert!(copy_cstr(&mut buf, "12345678", "x").is_err());
        assert!(copy_cstr(&mut buf, "a\0b", "x").is_err());
    }
}
