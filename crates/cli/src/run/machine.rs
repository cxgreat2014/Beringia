// SPDX-License-Identifier: GPL-2.0-only
//! What the kernel says about the runs: the instances that have a module loaded, the CPUs and memory another one
//! holds, a panic in a run's kernel log, the disk a loader has, the kernel a boot loads. Moved from the helpers of
//! scripts/lib/env.sh (migration step 5).
use std::path::Path;

use beringia_core::Env;

use super::sys::Sys;

/// A loaded module of an instance: (instance, module name).
pub type Loaded = (u32, String);

/// The modules of the instances that have one loaded (beringia_host, beringia_xnu, beringia_hostN, beringia_xnuN).
pub fn loaded(sys: &Sys) -> Vec<Loaded> {
    let mods = sys.read("/proc/modules").unwrap_or_default();
    mods.lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter_map(|m| {
            let n = m
                .strip_prefix("beringia_host")
                .or_else(|| m.strip_prefix("beringia_xnu"))?;
            match n {
                "" => Some((0, m.to_string())),
                n if n.len() == 1 && n.as_bytes()[0].is_ascii_digit() && n != "0" => {
                    Some((n.parse().ok()?, m.to_string()))
                }
                _ => None,
            }
        })
        .collect()
}

/// Whether instance `bi` has a module loaded.
pub fn active(sys: &Sys, bi: u32) -> bool {
    loaded(sys).iter().any(|(i, _)| *i == bi)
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

/// Whether XNU module `xnu` has halted: macOS shut itself down (or panicked: a panic halts it too). The module stays
/// loaded until stop unloads it.
pub fn halted(sys: &Sys, xnu: &str) -> bool {
    sys.value(format!("/sys/module/{xnu}/parameters/state")).as_deref() == Some("halted")
}

/// Whether another instance than `bi` has one.
pub fn others_active(sys: &Sys, bi: u32) -> bool {
    loaded(sys).iter().any(|(i, _)| *i != bi)
}

/// BASE:SIZE,... as (start, end) byte ranges.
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

/// Refuses when another loaded instance has one of the Linux CPUs first..first+count-1 (its loader's linux_cpu and
/// ncpus) or memory in `carve` (its host module's carve=). Gives the other instances' CPUs, (first, count) each.
/// Callers hold the machine's boot lock, so no other instance is between its two insmods.
pub fn check_others(sys: &Sys, bi: u32, first: u32, count: u32, carve: &str) -> Result<Vec<(u32, u32)>, String> {
    let mut cpus = Vec::new();
    for (i, m) in loaded(sys) {
        if i == bi {
            continue;
        }
        let param = |p: &str| sys.value(format!("/sys/module/{m}/parameters/{p}"));
        if m.starts_with("beringia_host") {
            if carve.is_empty() {
                continue;
            }
            let theirs = param("carve").unwrap_or_default();
            for (a1, a2) in ranges(carve) {
                for (b1, b2) in ranges(&theirs) {
                    if !(a1 >= b2 || b1 >= a2) {
                        return Err(format!(
                            "instance {i} ({m}) holds memory this run needs ({theirs}; this run: {carve}): share the \
                             machine with BERINGIA_INSTANCE=0 and 1"
                        ));
                    }
                }
            }
        } else {
            let f: i64 = param("linux_cpu").and_then(|v| v.parse().ok()).unwrap_or(-1);
            let n: i64 = param("ncpus").and_then(|v| v.parse().ok()).unwrap_or(0);
            let (first, count) = (first as i64, count as i64);
            if !(f >= first + count || f + n <= first) {
                return Err(format!(
                    "instance {i} ({m}) runs on Linux CPUs {f}-{}; this run wants {first}-{}",
                    f + n - 1,
                    first + count - 1
                ));
            }
            cpus.push((f.max(0) as u32, n.max(0) as u32));
        }
    }
    Ok(cpus)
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

/// Whether a loaded loader, of any instance, has that disk (its disk= parameter).
pub fn disk_in_use(sys: &Sys, path: &str) -> bool {
    let Some(id) = disk_id(sys, path) else { return false };
    let Ok(dir) = std::fs::read_dir(sys.path("/sys/module")) else {
        return false;
    };
    dir.flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("beringia_xnu"))
        .filter_map(|e| std::fs::read_to_string(e.path().join("parameters/disk")).ok())
        .map(|d| d.trim().to_string())
        .any(|d| !d.is_empty() && disk_id(sys, &d).as_deref() == Some(&id))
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
        let log = "[1.0] beringia: BERINGIA dump: 3 threads (current 0x1)\n\
                   [1.1] beringia: BERINGIA dump: end\n\
                   [9.0] beringia: xnu: something else\n\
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
    fn halted_is_the_modules_state() {
        let root = std::env::temp_dir().join(format!("beringia-halted-{}", std::process::id()));
        let params = root.join("sys/module/beringia_xnu1/parameters");
        std::fs::create_dir_all(&params).unwrap();
        let sys = Sys::at(&root);
        assert!(!halted(&sys, "beringia_xnu1"), "no state file");
        std::fs::write(params.join("state"), "running\n").unwrap();
        assert!(!halted(&sys, "beringia_xnu1"));
        std::fs::write(params.join("state"), "halted\n").unwrap();
        assert!(halted(&sys, "beringia_xnu1"));
        assert!(!halted(&sys, "beringia_xnu"), "another instance's module");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_panic_after_this_runs_marker() {
        let p = "beringia:";
        assert!(!panicked(p, "beringia: run 1 begins\nberingia: all fine\n"));
        assert!(panicked(p, "beringia: run 1 begins\r\nberingia: XNU PANIC at x\r\n"));
        assert!(
            !panicked(p, "beringia: XNU PANIC old\nberingia: run 2 begins\n"),
            "an earlier run's"
        );
        assert!(panicked(p, "[ 1.0] beringia: XNU PANIC\n"), "no marker: all of it");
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
}
