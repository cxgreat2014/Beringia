// SPDX-License-Identifier: GPL-2.0-only
//! The host settings a boot changes for a run (fail-fast panics, the RCU stall timeout, the console log level): saved
//! once in $BERINGIA_MACHINE_STATE/host-settings (not again by a second boot without stop, nor by a second instance),
//! and put back by the stop of the last instance to stop, both under host-settings.lock. They are the machine's, not
//! one run's.
use std::fs;
use std::path::Path;

use super::lock::Flock;
use super::machine;
use super::sys::Sys;

const SYSCTLS: [&str; 4] = [
    "kernel.panic_on_oops",
    "kernel.softlockup_panic",
    "kernel.softlockup_all_cpu_backtrace",
    "kernel.panic_on_rcu_stall",
];
const RCU_TIMEOUT: &str = "/sys/module/rcupdate/parameters/rcu_cpu_stall_timeout";

/// Saves the settings (if not saved already), then sets a run's: no panic on an oops; with fail-fast (`stall_secs`)
/// RCU stalls and soft lockups panic, so a wedged CPU leaves a backtrace in the host-side console log; console log
/// level 7, so Beringia's pr_info lines reach the console the host records.
pub fn apply(sys: &Sys, state: &str, failfast: Option<u32>) -> Result<(), String> {
    let lock = sys.path(format!("{state}/host-settings.lock"));
    let _l = Flock::take(&lock, 60)
        .map_err(|e| format!("cannot lock {state}/host-settings.lock: {e}"))?
        .ok_or_else(|| format!("cannot lock {state}/host-settings.lock"))?;
    let saved = sys.path(format!("{state}/host-settings"));
    if !saved.exists() {
        let mut s = String::new();
        for k in SYSCTLS {
            s.push_str(&format!(
                "sysctl {k} {}\n",
                sys.text("sysctl", ["-n", k]).unwrap_or_default()
            ));
        }
        s.push_str(&format!(
            "rcu_cpu_stall_timeout {}\n",
            sys.value(RCU_TIMEOUT).unwrap_or_default()
        ));
        let printk = sys.value("/proc/sys/kernel/printk").unwrap_or_default();
        s.push_str(&format!(
            "console_loglevel {}\n",
            printk.split_whitespace().next().unwrap_or("")
        ));
        let tmp = saved.with_extension("tmp");
        fs::write(&tmp, s)
            .and_then(|()| fs::rename(&tmp, &saved))
            .map_err(|e| format!("{}: {e}", saved.display()))?;
    }
    sys.quiet("sysctl", ["-qw", "kernel.panic_on_oops=0"]);
    if let Some(secs) = failfast {
        sys.quiet(
            "sysctl",
            [
                "-qw",
                "kernel.softlockup_panic=1",
                "kernel.softlockup_all_cpu_backtrace=1",
                "kernel.panic_on_rcu_stall=1",
            ],
        );
        let _ = sys.write(RCU_TIMEOUT, &format!("{secs}\n"));
    }
    sys.quiet("dmesg", ["-n", "7"]);
    Ok(())
}

/// Puts the settings back, from what was saved: not while another instance is loaded, nor while another boot is
/// loading its modules (it holds the boot lock; `booting`: this is that boot itself, after a failed load).
pub fn restore(sys: &Sys, state: &str, bi: u32, booting: bool) {
    let saved = sys.path(format!("{state}/host-settings"));
    if !saved.exists() {
        return;
    }
    let lock = sys.path(format!("{state}/host-settings.lock"));
    let Ok(Some(_l)) = Flock::take(&lock, 60) else {
        eprintln!("host settings left: cannot lock {state}/host-settings.lock");
        return;
    };
    let Ok(text) = fs::read_to_string(&saved) else { return };
    if machine::others_active(sys, bi) {
        eprintln!("host settings left as the runs need them: another instance is still loaded");
        return;
    }
    if !booting && !Flock::free(&sys.path(format!("{state}/boot.lock"))) {
        eprintln!("host settings left as the runs need them: another instance is booting");
        return;
    }
    for l in text.lines() {
        let mut w = l.splitn(3, ' ');
        match (w.next(), w.next(), w.next()) {
            (Some("sysctl"), Some(k), Some(v)) => {
                sys.quiet("sysctl", ["-qw", &format!("{k}={v}")]);
            }
            (Some("rcu_cpu_stall_timeout"), Some(v), _) => {
                let _ = sys.write(RCU_TIMEOUT, &format!("{v}\n"));
            }
            (Some("console_loglevel"), Some(v), _) => {
                sys.quiet("dmesg", ["-n", v]);
            }
            _ => {}
        }
    }
    let _ = fs::remove_file(Path::new(&saved));
}
