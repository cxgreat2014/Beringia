// SPDX-License-Identifier: GPL-2.0-only
//! `beringia selftest [SECONDS] [CPUS] [SPIN]`: the world-switch self-test (ROADMAP M1), beringia_host.ko's foreign
//! test kernel; no XNU needed; as root. Moved from scripts/run/selftest.sh (migration step 5).
//! BERINGIA_NO_BUILD=1 does not build; BERINGIA_SELFTEST_ARGS adds beringia_host.ko parameters; BERINGIA_SELFTEST_USER=1
//! keeps a user process on each of the test's Linux CPUs returning to user mode through the run (beringia debug
//! user-return-check, crates/cli/src/debug/user_return.rs); BERINGIA_INSTANCE=N tests instance N's module on its CPUs.
use std::process::{Child, Stdio};

use beringia_core::Env;

use super::common::{build_modules, num, var};
use super::lock::{wait_secs, Flock};
use super::machine;
use super::sys::Sys;

pub fn selftest(env: &Env, sys: &Sys, secs: u32, ncpu: u32, spin: u32) -> Result<bool, String> {
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    let bi: u32 = num(env, "bi", 0);
    if var(env, "BERINGIA_NO_BUILD") != "1" {
        // as the tree's owner: root-owned objects break the owner's next build
        build_modules(env, sys)?;
    }
    if machine::active(sys, bi) {
        return Err(format!(
            "instance {bi} has a run loaded: end it first, or test another instance (BERINGIA_INSTANCE)"
        ));
    }
    // as boot does: under the machine's boot lock, refuse CPUs another instance runs on
    let mstate = var(env, "BERINGIA_MACHINE_STATE");
    let _ = std::fs::create_dir_all(sys.path(mstate));
    let mut lock = Flock::take(&sys.path(format!("{mstate}/boot.lock")), wait_secs())
        .map_err(|e| format!("{mstate}/boot.lock: {e}"))?
        .ok_or_else(|| format!("another boot holds {mstate}/boot.lock"))?;
    let first: u32 = num(env, "BERINGIA_RUN_LINUX_CPU", 1);
    machine::check_others(sys, bi, first, ncpu, "")?;
    sys.quiet("sysctl", ["-qw", "kernel.panic_on_oops=0"]);
    sys.quiet("dmesg", ["-n", "7"]);
    // the kernel log is the machine's: kept while another instance runs, and this test's lines read from a marker
    let prefix = var(env, "BERINGIA_LOG_PREFIX");
    let mark = format!("{prefix} selftest {} begins", std::process::id());
    if !machine::others_active(sys, bi) {
        sys.quiet("dmesg", ["-C"]);
    }
    let _ = sys.write("/dev/kmsg", &format!("{mark}\n"));
    let user = var(env, "BERINGIA_SELFTEST_USER") == "1";
    let mut checkers: Vec<(u32, Child)> = Vec::new();
    if user {
        for c in first..first + ncpu {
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
        }
    }
    let ko = env
        .root()
        .join(format!("native/linux/host/{}.ko", var(env, "BERINGIA_HOST_MOD")));
    let mut insmod = sys.tool("insmod");
    insmod.arg(&ko).args([
        format!("selftest={secs}"),
        format!("selftest_cpus={ncpu}"),
        format!("selftest_spin={spin}"),
        format!("selftest_cpu={first}"),
    ]);
    insmod.args(var(env, "BERINGIA_SELFTEST_ARGS").split_whitespace());
    if !var(env, "BERINGIA_TRACE").is_empty() {
        insmod.arg(format!("trace={}", var(env, "BERINGIA_TRACE")));
    }
    let rc = insmod.status().map(|s| s.code().unwrap_or(1)).unwrap_or(1);
    lock.release(); // the test ran during the insmod
    let dmesg = sys.text("dmesg", [] as [&str; 0]).unwrap_or_default();
    let since: Vec<&str> = dmesg.lines().skip_while(|l| !l.contains(&mark)).collect();
    for l in since.iter().filter(|l| l.contains(&format!("{prefix} "))) {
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
    sys.quiet("rmmod", [var(env, "BERINGIA_HOST_MOD")]);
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
        "insmod rc={rc}, kernel warnings: {warn}{}",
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
    /// The host module is built as the tree's owner (common::build_modules), not by a `make` of its own as root: the
    /// selftest of job 20261214-191942 left root-owned objects in native/linux/host, and the owner's next build failed
    /// ("opening dependency file ./.net.o.d: Permission denied", job 20261214-205326).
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
