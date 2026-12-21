// SPDX-License-Identifier: GPL-2.0-only
//! `beringia selftest [SECONDS] [CPUS] [SPIN] [--instances N]`: the world-switch self-test (ROADMAP M1 + ADR 0019
//! concurrent multi-instance self-test), `beringia_host.ko`'s foreign test kernel; no XNU needed; as root.
//!
//! If `beringia_host.ko` is already loaded (and no custom `BERINGIA_SELFTEST_ARGS` require insmod parameters), runs
//! dynamically via `BERINGIA_CTL_SELFTEST` on `/dev/beringia-ctl` without disturbing live instances (using free CPUs
//! from the pool). Otherwise loads `beringia_host.ko` with `selftest=... selftest_cpus=... selftest_instances=...
//! selftest_spin=...` and unloads it afterwards.
use std::process::{Child, Stdio};

use beringia_core::Env;

use super::common::{build_modules, var};
use super::ctl;
use super::lock::{wait_secs, Flock};
use super::machine;
use super::sys::Sys;

pub fn selftest(env: &Env, sys: &Sys, secs: u32, ncpu: u32, spin: u32, instances: u32) -> Result<bool, String> {
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    let instances = instances.clamp(1, 4);
    if var(env, "BERINGIA_NO_BUILD") != "1" {
        // as the tree's owner: root-owned objects break the owner's next build
        build_modules(env, sys)?;
    }
    let mstate = var(env, "BERINGIA_MACHINE_STATE");
    let _ = std::fs::create_dir_all(sys.path(mstate));
    let mut lock = Flock::take(&sys.path(format!("{mstate}/boot.lock")), wait_secs())
        .map_err(|e| format!("{mstate}/boot.lock: {e}"))?
        .ok_or_else(|| format!("another boot holds {mstate}/boot.lock"))?;

    let host_loaded = machine::module_loaded(sys, "beringia_host");
    let extra_args = var(env, "BERINGIA_SELFTEST_ARGS");
    let use_ioctl = host_loaded && extra_args.is_empty();

    sys.quiet("sysctl", ["-qw", "kernel.panic_on_oops=0"]);
    sys.quiet("dmesg", ["-n", "7"]);
    let mark = format!("beringia: selftest {} begins", std::process::id());
    if machine::instances(sys).is_empty() {
        sys.quiet("dmesg", ["-C"]);
    }
    let _ = sys.write("/dev/kmsg", &format!("{mark}\n"));

    let user = var(env, "BERINGIA_SELFTEST_USER") == "1";
    let mut checkers: Vec<(u32, Child)> = Vec::new();
    if user {
        let total_cpus = instances.saturating_mul(ncpu);
        let used = machine::all_hosted_cpus(sys);
        let mut c = 1u32;
        let mut spawned = 0u32;
        while spawned < total_cpus && c < 64 {
            if !used.contains(&c) {
                let me = std::env::current_exe().map_err(|e| format!("this program: {e}"))?;
                let child = std::process::Command::new(me)
                    .args(["debug", "user-return-check"])
                    .arg(c.to_string())
                    .arg((secs + 2).to_string())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("beringia debug user-return-check: {e}"))?;
                checkers.push((c, child));
                spawned += 1;
            }
            c += 1;
        }
    }

    let rc = if use_ioctl {
        match ctl::selftest(sys, instances, ncpu, secs) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        }
    } else {
        if host_loaded {
            return Err(
                "beringia_host is already loaded; unload it (`beringia host unload`) to pass BERINGIA_SELFTEST_ARGS"
                    .into(),
            );
        }
        let ko = env.root().join("native/linux/host/beringia_host.ko");
        let mut insmod = sys.tool("insmod");
        insmod.arg(&ko).args([
            format!("selftest={secs}"),
            format!("selftest_cpus={ncpu}"),
            format!("selftest_instances={instances}"),
            format!("selftest_spin={spin}"),
        ]);
        insmod.args(extra_args.split_whitespace());
        if !var(env, "BERINGIA_TRACE").is_empty() {
            insmod.arg(format!("trace={}", var(env, "BERINGIA_TRACE")));
        }
        insmod.status().map(|s| s.code().unwrap_or(1)).unwrap_or(1)
    };
    lock.release();

    let dmesg = sys.text("dmesg", [] as [&str; 0]).unwrap_or_default();
    let since: Vec<&str> = dmesg.lines().skip_while(|l| !l.contains(&mark)).collect();
    for l in since
        .iter()
        .filter(|l| l.contains("beringia:") || l.contains("selftest"))
    {
        println!("{l}");
    }
    let warn = since
        .iter()
        .filter(|l| {
            ["WARNING", "BUG", "Oops", "lockup", "stall", "bad value"]
                .iter()
                .any(|k| l.contains(k))
        })
        .count();
    if !use_ioctl {
        sys.quiet("rmmod", ["beringia_host"]);
    }
    let mut user_fail = 0;
    if user {
        let mut outs = Vec::new();
        for (_, child) in checkers {
            let o = child.wait_with_output().map_err(|e| e.to_string())?;
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            print!("{text}");
            outs.push(text);
        }
        if outs.iter().any(|o| !o.contains(" 0 wrong CPU numbers")) || outs.iter().any(|o| o.contains(" 0 wakeups")) {
            user_fail = 1;
        }
        let put = since.iter().filter(|l| contains_put(l)).count();
        if put == 0 {
            println!("user check: no return to user mode put Linux's MSRs back");
            user_fail = 1;
        }
    }
    println!(
        "selftest rc={rc} (instances={instances}, cpus={ncpu}, secs={secs}), kernel warnings: {warn}{}",
        if user {
            format!(", user check failures: {user_fail}")
        } else {
            String::new()
        }
    );
    Ok(rc == 0 && warn == 0 && user_fail == 0)
}

/// "put Linux's MSRs back: N" with N > 0.
fn contains_put(l: &str) -> bool {
    l.split("put Linux's MSRs back: ")
        .nth(1)
        .is_some_and(|r| r.starts_with(|c: char| ('1'..='9').contains(&c)))
}

#[cfg(test)]
mod tests {
    /// The host module is built as the tree's owner (common::build_modules), not by a `make` of its own as root.
    #[test]
    fn the_modules_are_built_as_the_trees_owner() {
        let src = include_str!("selftest.rs");
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
        assert!(
            code.contains("build_modules(env, sys)"),
            "selftest builds through build_modules"
        );
        assert!(!code.contains(".tool(\"make\")"), "no make of its own");
    }
}
