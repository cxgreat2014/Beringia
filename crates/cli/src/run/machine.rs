// SPDX-License-Identifier: GPL-2.0-only
//! What the kernel says about the runs (ADR 0019 dynamic multi-instance): active instances under
//! `/sys/class/beringia/inst<N>`, resident `beringia_host` / `beringia_xnu` modules, hosted CPUs per instance,
//! a panic in a run's kernel log, the disk an active instance uses, and the kernel a boot loads.
use std::path::Path;

use beringia_core::Env;

use super::sys::Sys;

/// A loaded module of an instance: (instance, module name). Kept for diagnostics.
pub type Loaded = (u32, String);

/// Whether kernel module `name` is currently loaded (`/proc/modules`).
pub fn module_loaded(sys: &Sys, name: &str) -> bool {
    let mods = sys.read("/proc/modules").unwrap_or_default();
    mods.lines().any(|l| l.split_whitespace().next() == Some(name))
}

/// Active instance IDs discovered under `/sys/class/beringia/inst<N>`, sorted ascending.
pub fn instances(sys: &Sys) -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir(sys.path("/sys/class/beringia")) else {
        return Vec::new();
    };
    let mut ids: Vec<u32> = dir
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let s = name.to_str()?;
            let rest = s.strip_prefix("inst")?;
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            rest.parse::<u32>().ok()
        })
        .collect();
    ids.sort_unstable();
    ids
}

/// Active instances formatted as `(id, "inst<id>")`.
pub fn loaded(sys: &Sys) -> Vec<Loaded> {
    instances(sys).into_iter().map(|id| (id, format!("inst{id}"))).collect()
}

/// Whether instance `bi` is currently active (`/sys/class/beringia/inst<bi>`).
pub fn active(sys: &Sys, bi: u32) -> bool {
    sys.path(format!("/sys/class/beringia/inst{bi}")).is_dir()
}

/// The last whole thread dump in a kernel log (the hosted XNU's "BERINGIA dump: N threads" to "BERINGIA dump: end"),
/// each line from after "BERINGIA dump: ": what `beringia debug symbolize` reads. None without a whole one.
pub fn last_dump(log: &str) -> Option<String> {
    const TAG: &str = "BERINGIA dump: ";
    let lines: Vec<&str> = log.lines().collect();
    let start = lines.iter().rposition(|l| {
        l.find(TAG)
            .is_some_and(|i| l[i + TAG.len()..].contains(" threads (current "))
    })?;
    let mut out = String::new();
    for l in &lines[start..] {
        if let Some(i) = l.find(TAG) {
            let rest = l[i + TAG.len()..].trim_end();
            out.push_str(rest);
            out.push('\n');
            if rest == "end" {
                return Some(out);
            }
        }
    }
    None
}

/// Parse `halt_reason=N` from `/sys/class/beringia/inst<bi>/state` when the state begins with `"halted"`.
/// Reason codes (`native/include/beringia/abi.h`): `0` = halt/shutdown, `1` = reboot, `2` = panic.
pub fn parse_halt_reason(state: &str) -> Option<u32> {
    let mut parts = state.split_whitespace();
    if parts.next() != Some("halted") {
        return None;
    }
    for tok in parts {
        if let Some(v) = tok.strip_prefix("halt_reason=") {
            if let Ok(n) = v.parse::<u32>() {
                return Some(n);
            }
        }
    }
    Some(0)
}

/// When instance `bi` has halted, return its `halt_reason` (`0` = shutdown, `1` = reboot, `2` = panic).
pub fn halt_reason(sys: &Sys, bi: u32) -> Option<u32> {
    let s = sys.value(format!("/sys/class/beringia/inst{bi}/state"))?;
    parse_halt_reason(&s)
}

/// Whether instance `bi` has halted (macOS shut itself down, rebooted, or panicked): `/sys/class/beringia/inst<bi>/state`
/// begins with `"halted"`.
pub fn halted(sys: &Sys, bi: u32) -> bool {
    halt_reason(sys, bi).is_some()
}

/// Whether any instance other than `bi` is active.
pub fn others_active(sys: &Sys, bi: u32) -> bool {
    instances(sys).iter().any(|&i| i != bi)
}

/// Parse `/sys/class/beringia/inst<bi>/cpus` (`ncpus=N first_linux_cpu=C mask=0x...`) into the list of Linux CPU IDs.
pub fn parse_cpus_attr(text: &str) -> Vec<u32> {
    for tok in text.split_whitespace() {
        if let Some(hex) = tok.strip_prefix("mask=") {
            let val = hex
                .strip_prefix("0x")
                .or_else(|| hex.strip_prefix("0X"))
                .and_then(|h| u64::from_str_radix(h, 16).ok())
                .or_else(|| hex.parse::<u64>().ok())
                .unwrap_or(0);
            return (0..64u32).filter(|&c| (val & (1u64 << c)) != 0).collect();
        }
    }
    let (mut first, mut ncpus) = (None::<u32>, None::<u32>);
    for tok in text.split_whitespace() {
        if let Some(v) = tok.strip_prefix("first_linux_cpu=") {
            first = v.parse().ok();
        } else if let Some(v) = tok.strip_prefix("ncpus=") {
            ncpus = v.parse().ok();
        }
    }
    match (first, ncpus) {
        (Some(f), Some(n)) => (f..f + n).collect(),
        _ => Vec::new(),
    }
}

/// Linux CPUs currently claimed by instance `bi` (from `/sys/class/beringia/inst<bi>/cpus`).
pub fn inst_cpus(sys: &Sys, bi: u32) -> Vec<u32> {
    sys.value(format!("/sys/class/beringia/inst{bi}/cpus"))
        .map(|t| parse_cpus_attr(&t))
        .unwrap_or_default()
}

/// All Linux CPUs currently claimed by every active instance.
pub fn all_hosted_cpus(sys: &Sys) -> Vec<u32> {
    let mut out = Vec::new();
    for id in instances(sys) {
        out.extend(inst_cpus(sys, id));
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// BASE:SIZE,... as (start, end) byte ranges.
#[allow(dead_code)]
pub fn ranges(carve: &str) -> Vec<(u64, u64)> {
    let num = |s: &str| {
        let s = s.trim();
        s.strip_prefix("0x")
            .map_or_else(|| s.parse().ok(), |h| u64::from_str_radix(h, 16).ok())
    };
    carve
        .split(',')
        .filter(|r| !r.is_empty())
        .filter_map(|r| {
            let (b, s) = r.split_once(':')?;
            let (b, s) = (num(b)?, num(s)?);
            Some((b, b + s))
        })
        .collect()
}

/// Whether a run's kernel log (a saved one or a console copy; CR line ends too) has an XNU panic: the loader's "XNU
/// PANIC" line under this instance's prefix, after the last "run ID begins" marker (all of it when it has none). A
/// panic halts XNU as its own halt does, so a halted run is not a clean one until this says no.
pub fn panicked(prefix: &str, log: &str) -> bool {
    let p = format!("{prefix} ");
    let mut n = 0;
    for l in log.lines() {
        let l = l.trim_end_matches('\r');
        if let Some(i) = l.find(&p) {
            let rest = &l[i..];
            if rest.starts_with(&format!("{p}run ")) && l.ends_with(" begins") {
                n = 0;
            } else if rest.starts_with(&format!("{p}XNU PANIC")) {
                n += 1;
            }
        }
    }
    n > 0
}

/// What a disk is whatever the path that names it: "b MAJ:MIN" for a block device, "f DEV:INODE" for a file.
pub fn disk_id(sys: &Sys, path: &str) -> Option<String> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let p = std::fs::canonicalize(sys.path(path)).ok()?;
    let m = std::fs::metadata(&p).ok()?;
    if m.file_type().is_block_device() {
        let r = m.rdev();
        Some(format!("b {:x}:{:x}", libc::major(r), libc::minor(r)))
    } else {
        Some(format!("f {}:{}", m.dev(), m.ino()))
    }
}

/// Whether any active instance has `path` open as its disk (recorded in `/run/beringia/<id>/disk` by `boot`).
pub fn disk_in_use(sys: &Sys, path: &str) -> bool {
    let Some(id) = disk_id(sys, path) else { return false };
    for inst in instances(sys) {
        if let Some(d) = sys.value(format!("/run/beringia/{inst}/disk")) {
            if !d.is_empty() && disk_id(sys, &d).as_deref() == Some(&id) {
                return true;
            }
        }
    }
    false
}

/// What a boot loads: BERINGIA_KERNEL, else the kernel collection beringia kc full links (macOS's own kexts
/// start only from it, and corecrypto among them installs the kernel's PRNG, osfmk/prng/prng_random.c:333; a bare
/// kernel panics in random_cpu_init, :364), else the bare kernel (bring-up, before any collection).
pub fn kernel(env: &Env) -> String {
    if let Some(k) = env.get("BERINGIA_KERNEL").filter(|k| !k.is_empty()) {
        return k.to_string();
    }
    let build = env.get("BERINGIA_BUILD").unwrap_or("");
    let kc = format!("{build}/kc/prelinkedkernel");
    if Path::new(&kc).is_file() {
        kc
    } else {
        format!("{build}/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped")
    }
}

/// This WSL distribution's name, also under sudo (whose env_reset drops WSL_DISTRO_NAME): the UNC path of / names
/// it. Empty outside WSL.
pub fn wsl_distro(sys: &Sys) -> String {
    if let Some(n) = std::env::var("WSL_DISTRO_NAME").ok().filter(|n| !n.is_empty()) {
        return n;
    }
    let unc = sys.text("wslpath", ["-w", "/"]).unwrap_or_default();
    let rest = unc
        .strip_prefix(r"\\wsl.localhost\")
        .or_else(|| unc.strip_prefix(r"\\wsl$\"))
        .unwrap_or("");
    rest.split('\\').next().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_whole_thread_dump() {
        let log = "[1.0] beringia0: BERINGIA dump: 3 threads (current 0x1)\n\
                   [1.1] beringia0: BERINGIA dump: end\n\
                   [9.0] beringia0: xnu: something else\n\
                   [9.1] beringia1: BERINGIA dump: 2 threads (current 0x2)\n\
                   [9.2] beringia1: BERINGIA dump: pid 0 proc 'kernel_task' thread 0x3 tid 4 '' state 0x1\n\
                   [9.3] beringia1: xnu1: interleaved\n\
                   [9.4] beringia1: BERINGIA dump:   rip 0xffffff8000001000 bt 0xffffff8000002000\n\
                   [9.5] beringia1: BERINGIA dump: end\n";
        assert_eq!(
            last_dump(log).unwrap(),
            "2 threads (current 0x2)\npid 0 proc 'kernel_task' thread 0x3 tid 4 '' state 0x1\n  \
             rip 0xffffff8000001000 bt 0xffffff8000002000\nend\n"
        );
        assert_eq!(
            last_dump("[1] BERINGIA dump: 5 threads (current 0x1)\n[2] BERINGIA dump: pid 1\n"),
            None,
            "not whole"
        );
        assert_eq!(last_dump("[1] BERINGIA dump: refused: 8 CPUs\n"), None);
    }

    #[test]
    fn halted_and_active_come_from_sysfs_inst() {
        let root = std::env::temp_dir().join(format!("beringia-halted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let inst1 = root.join("sys/class/beringia/inst1");
        std::fs::create_dir_all(&inst1).unwrap();
        let sys = Sys::at(&root);
        assert!(active(&sys, 1));
        assert!(!active(&sys, 0));
        assert!(others_active(&sys, 0));
        assert!(!others_active(&sys, 1));
        assert!(!halted(&sys, 1), "no state file");
        std::fs::write(inst1.join("state"), "running halt_reason=0 uptime_ns=10\n").unwrap();
        assert!(!halted(&sys, 1));
        std::fs::write(inst1.join("state"), "halted halt_reason=1 uptime_ns=99\n").unwrap();
        assert!(halted(&sys, 1));
        assert!(!halted(&sys, 0), "another instance");
        std::fs::write(inst1.join("cpus"), "ncpus=2 first_linux_cpu=3 mask=0x18\n").unwrap();
        assert_eq!(inst_cpus(&sys, 1), vec![3, 4]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_panic_after_this_runs_marker() {
        let p = "beringia0:";
        assert!(!panicked(p, "beringia0: run 1 begins\nberingia0: all fine\n"));
        assert!(panicked(p, "beringia0: run 1 begins\r\nberingia0: XNU PANIC at x\r\n"));
        assert!(
            !panicked(p, "beringia0: XNU PANIC old\nberingia0: run 2 begins\n"),
            "an earlier run's"
        );
        assert!(panicked(p, "[ 1.0] beringia0: XNU PANIC\n"), "no marker: all of it");
        assert!(
            !panicked(p, "beringia1: run 1 begins\nberingia1: XNU PANIC\n"),
            "the other instance's"
        );
        assert!(
            !panicked(p, "panic(cpu 0 caller ...)\n"),
            "XNU's own text is not the loader's line"
        );
    }

    #[test]
    fn ranges_of_a_carve() {
        assert_eq!(
            ranges("0x20000000:0x10000000,0x40000000:0x1000"),
            vec![(0x2000_0000, 0x3000_0000), (0x4000_0000, 0x4000_1000)]
        );
        assert_eq!(ranges(""), vec![]);
    }

    #[test]
    fn parse_halt_reason_distinguishes_shutdown_reboot_and_running() {
        assert_eq!(parse_halt_reason("running halt_reason=0 uptime_ns=999"), None);
        assert_eq!(parse_halt_reason("suspended halt_reason=0 uptime_ns=999"), None);
        assert_eq!(parse_halt_reason("halted halt_reason=0 uptime_ns=12345"), Some(0));
        assert_eq!(parse_halt_reason("halted halt_reason=1 uptime_ns=12345"), Some(1));
        assert_eq!(parse_halt_reason("halted halt_reason=2 uptime_ns=12345"), Some(2));
        assert_eq!(parse_halt_reason("halted"), Some(0));
    }
}
