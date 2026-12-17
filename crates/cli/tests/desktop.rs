// SPDX-License-Identifier: GPL-2.0-only
//! `beringia start`, `stop`, `status` with a stand-in desktop entry (BERINGIA_DESKTOP_SCRIPT), and `beringia phases`
//! with a stand-in for macOS (BERINGIA_PHASES_EXEC) and a stand-in /proc/modules and /sys. Moved from
//! tests/tools/test_beringia_run.py and test_beringia_phases.py.
#![cfg(unix)]
#![cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_beringia");

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("beringia-desktop-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("state")).unwrap();
        Dir(d)
    }
    fn p(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
    fn write(&self, rel: &str, text: &str) {
        let p = self.p(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    fn script(&self, rel: &str, body: &str) -> PathBuf {
        self.write(rel, &format!("#!/usr/bin/env bash\n{body}\n"));
        std::fs::set_permissions(self.p(rel), std::fs::Permissions::from_mode(0o755)).unwrap();
        self.p(rel)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn runner(d: &Dir, args: &[&str], extra: &[(&str, &str)]) -> Output {
    let mut c = Command::new(BIN);
    c.args(args)
        .env_remove("BERINGIA_INSTANCE")
        .env("BERINGIA_STATE_DIR", d.p("state"))
        .env("BERINGIA_DESKTOP_SCRIPT", d.p("fake-desktop.sh"))
        .env("BERINGIA_PROC_MODULES", d.p("proc_modules"));
    for (k, v) in extra {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn events(o: &Output) -> Vec<serde_json::Value> {
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn pairs(o: &Output) -> Vec<(String, String)> {
    events(o)
        .iter()
        .map(|e| {
            (
                e["phase"].as_str().unwrap().to_string(),
                e["state"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn ps(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

#[test]
fn status_stopped_when_idle_and_stop_when_already_stopped() {
    let d = Dir::new("idle");
    d.write("proc_modules", "ext4 1000 0 - Live 0x0\n");
    let o = runner(&d, &["status", "--json"], &[]);
    assert!(o.status.success());
    let e = &events(&o)[0];
    assert_eq!((e["state"].as_str(), e["run_id"].as_str()), (Some("stopped"), Some("")));
    let o = runner(&d, &["stop", "--json"], &[]);
    assert!(o.status.success());
    assert_eq!(events(&o)[0]["state"], "stopped");
}

#[test]
fn start_emits_ordered_phase_events_and_records_status() {
    let d = Dir::new("start");
    d.write("proc_modules", "");
    d.script(
        "fake-desktop.sh",
        r#"set -e
if [ "${1:-}" = "--stop" ]; then rm -f "$BERINGIA_STATE_DIR/desktop.pid"; exit 0; fi
echo "BERINGIA_PHASE modules done 31.0"
echo "BERINGIA_RUN 20261211-120000"
echo "BERINGIA_PHASE kernel done 36.2"
echo "BERINGIA_PHASE windowserver done 38.9"
echo "BERINGIA_PHASE login done 47.5"
echo "BERINGIA_PHASE desktop done 49.1"
echo "==> macOS is up (run 20261211-120000). Close the viewer""#,
    );
    let o = runner(&d, &["start", "--json"], &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let ev = events(&o);
    assert_eq!(
        ev.iter().map(|e| e["phase"].as_str().unwrap()).collect::<Vec<_>>(),
        ["modules", "kernel", "windowserver", "login", "desktop"]
    );
    for e in &ev {
        assert_eq!(e["state"], "done");
        assert!(e["t"].as_f64().unwrap() >= 0.0);
    }
    assert_eq!(ev[4]["run_id"], "20261211-120000");
}

#[test]
fn duplicate_start_rejected_when_already_running_and_status_reports_it() {
    let d = Dir::new("dup");
    d.write("proc_modules", "beringia_host 1000 0 - Live 0x0\n");
    d.write("state/desktop.pid", &format!("{}\n", std::process::id()));
    d.write(
        "state/status.json",
        r#"{"state": "running", "run_id": "20261211-111111"}"#,
    );
    let o = runner(&d, &["start", "--json"], &[]);
    assert!(!o.status.success());
    let last = events(&o).pop().unwrap();
    assert_eq!(last["state"], "failed");
    assert!(last["error"].as_str().unwrap().contains("already running"));
    assert!(last["help"].as_str().unwrap().contains("docs/debugging.md#"));
    let o = runner(&d, &["status", "--json"], &[]);
    let e = &events(&o)[0];
    assert_eq!(
        (e["state"].as_str(), e["run_id"].as_str()),
        (Some("running"), Some("20261211-111111"))
    );
}

#[test]
fn a_failure_before_any_phase_is_the_modules_phase_with_its_error_and_help() {
    let d = Dir::new("fail");
    d.write("proc_modules", "");
    d.script(
        "fake-desktop.sh",
        "echo \"error: the GPU artifacts are stale\" >&2\nexit 1",
    );
    let o = runner(&d, &["start", "--json"], &[]);
    assert!(!o.status.success());
    assert_eq!(pairs(&o), ps(&[("modules", "failed")]));
    let last = events(&o).pop().unwrap();
    assert!(last["error"].as_str().unwrap().contains("stale"));
    assert!(last["help"].as_str().unwrap().contains("docs/debugging.md#"));
}

#[test]
fn a_phase_the_entry_did_not_report_is_not_reported() {
    let d = Dir::new("partial");
    d.write("proc_modules", "");
    d.script("fake-desktop.sh", "echo \"BERINGIA_PHASE modules done 30.0\"\necho \"BERINGIA_PHASE kernel done 35.0\"\necho \"==> the window was closed\"");
    let o = runner(&d, &["start", "--json"], &[]);
    assert!(o.status.success());
    assert_eq!(pairs(&o), ps(&[("modules", "done"), ("kernel", "done")]));
}

#[test]
fn a_boot_that_stops_names_the_phase_it_did_not_reach() {
    let d = Dir::new("stops");
    d.write("proc_modules", "");
    d.script(
        "fake-desktop.sh",
        "echo \"BERINGIA_PHASE modules done 30.0\"\necho \"BERINGIA_PHASE kernel done 35.0\"\necho \"BERINGIA_PHASE windowserver done 37.0\"\n\
         echo \"BERINGIA_PHASE login failed 600.0 not reached within 600 s\"\necho \"error: macOS did not reach the desktop\" >&2\nexit 1",
    );
    let o = runner(&d, &["start", "--json"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        pairs(&o),
        ps(&[
            ("modules", "done"),
            ("kernel", "done"),
            ("windowserver", "done"),
            ("login", "failed")
        ])
    );
    assert_eq!(events(&o).pop().unwrap()["error"], "not reached within 600 s");
}

#[test]
fn a_run_ended_on_request_is_not_a_failure() {
    let d = Dir::new("asked");
    d.write("proc_modules", "");
    d.script(
        "fake-desktop.sh",
        "echo \"BERINGIA_PHASE modules done 30.0\"\necho \"==> ending the desktop run\"\nexit 130",
    );
    let o = runner(&d, &["start", "--json"], &[]);
    assert!(o.status.success());
    assert_eq!(pairs(&o), ps(&[("modules", "done")]));
}

/// A stand-in for the two commands the forced stop runs (BERINGIA_FORCE_SCRIPT): it writes each call and its instance
/// to `force.log`, and `stop --run` unloads the stand-in modules unless told to fail.
fn force_script(d: &Dir, fail: bool) -> String {
    let then = if fail {
        "exit 1".to_string()
    } else {
        format!("if [ \"$1\" = stop ]; then : > {}; fi", d.p("proc_modules").display())
    };
    d.script(
        "force.sh",
        &format!(
            "echo \"$* instance=${{BERINGIA_INSTANCE-unset}}\" >> {}\n{then}",
            d.p("force.log").display()
        ),
    )
    .display()
    .to_string()
}

const LOADED: &str = "beringia_xnu 397312 0 - Live 0x0\nberingia_host 1609728 4 - Live 0x0\n";

/// A desktop run that was killed left macOS running: stop ends the run itself, then takes its network down (the
/// desktop does that after the harvest, and it is gone). Before 2026-12-17 it printed "stopped" over a running XNU,
/// and the run's dnsmasq held the address at the next boot (runq 20261217-085949-login-swap-image).
#[test]
fn stop_ends_a_run_whose_desktop_died_and_takes_its_network_down() {
    let d = Dir::new("forced");
    d.write("proc_modules", LOADED);
    d.script("fake-desktop.sh", "exit 0");
    let f = force_script(&d, false);
    let o = runner(&d, &["stop", "--json"], &[("BERINGIA_FORCE_SCRIPT", &f)]);
    assert!(o.status.success(), "{o:?}");
    assert_eq!(events(&o)[0]["state"], "stopped");
    assert_eq!(
        std::fs::read_to_string(d.p("force.log")).unwrap(),
        "stop --run instance=unset\nnet down instance=unset\n"
    );
}

/// When the run cannot be ended macOS still runs: stop fails and says so, the status stays running, and the network
/// macOS is using is left up.
#[test]
fn a_run_that_cannot_be_ended_is_an_error_and_keeps_its_network() {
    let d = Dir::new("force-fails");
    d.write("proc_modules", LOADED);
    d.script("fake-desktop.sh", "exit 0");
    let f = force_script(&d, true);
    let o = runner(&d, &["stop", "--json"], &[("BERINGIA_FORCE_SCRIPT", &f)]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let e = &events(&o)[0];
    assert_eq!(e["state"], "running");
    assert!(e["error"].as_str().unwrap().contains("still running"), "{e}");
    assert_eq!(
        std::fs::read_to_string(d.p("force.log")).unwrap(),
        "stop --run instance=unset\n"
    );
    let o = runner(&d, &["status", "--json"], &[]);
    assert_eq!(events(&o)[0]["state"], "running");
}

/// `beringia -i 1 stop` ends instance 1, not the environment's instance: the desktop entry and both forced commands
/// get it.
#[test]
fn stop_of_an_instance_ends_that_instance() {
    let d = Dir::new("instance-1");
    d.write(
        "proc_modules",
        "beringia_xnu1 397312 0 - Live 0x0\nberingia_host1 1609728 4 - Live 0x0\n",
    );
    d.script(
        "fake-desktop.sh",
        &format!(
            "echo \"entry $* instance=${{BERINGIA_INSTANCE-unset}}\" >> {}",
            d.p("force.log").display()
        ),
    );
    let f = force_script(&d, false);
    let o = runner(&d, &["-i", "1", "stop"], &[("BERINGIA_FORCE_SCRIPT", &f)]);
    assert!(o.status.success(), "{o:?}");
    assert_eq!(
        std::fs::read_to_string(d.p("force.log")).unwrap(),
        "entry --stop instance=1\nstop --run instance=1\nnet down instance=1\n"
    );
}

fn start_time(pid: u32) -> String {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    stat[stat.rfind(')').unwrap() + 2..]
        .split(' ')
        .nth(19)
        .unwrap()
        .to_string()
}

/// A desktop run killed before its boot leaves a window and a relay and no run: stop ends them, though there is
/// nothing else to stop.
#[test]
fn stop_ends_a_side_left_without_a_run() {
    let d = Dir::new("side-only");
    d.write("proc_modules", "ext4 1000 0 - Live 0x0\n");
    d.script("fake-desktop.sh", "exit 0");
    let mut a = Command::new("sleep").arg("60").spawn().unwrap();
    d.write(
        "state/side.pids",
        &format!("owner 4194000 1\nsleep {} {}\n", a.id(), start_time(a.id())),
    );
    let o = runner(&d, &["stop"], &[]);
    assert!(o.status.success(), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stdout).contains("already stopped"), "{o:?}");
    assert!(a.wait().is_ok_and(|s| !s.success()), "the leftover was not ended");
    assert!(!d.p("state/side.pids").exists());
}

/// desktop.pid outlives a desktop run that was killed, and its pid goes to another process: stop does not signal that
/// process, and does not wait two minutes for it to end the run.
#[test]
fn a_stale_desktop_pid_is_neither_signalled_nor_waited_for() {
    let d = Dir::new("stale-pid");
    d.write("proc_modules", LOADED);
    // the entry fails, as the real one does when it has no run to ask: stop then signals the pid it has
    d.script("fake-desktop.sh", "exit 1");
    let mut other = Command::new("sleep").arg("60").spawn().unwrap();
    d.write("state/desktop.pid", &format!("{} 1\n", other.id()));
    let f = force_script(&d, false);
    let t0 = std::time::Instant::now();
    let o = runner(&d, &["stop"], &[("BERINGIA_FORCE_SCRIPT", &f)]);
    assert!(o.status.success(), "{o:?}");
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(30),
        "waited {:?}",
        t0.elapsed()
    );
    assert!(other.try_wait().unwrap().is_none(), "another process was signalled");
    let _ = other.kill();
    let _ = other.wait();
}

fn start_records_instance(extra: &[(&str, &str)], argv: &[&str]) -> String {
    let d = Dir::new(&format!(
        "inst{}",
        argv.len() + extra.len() * 2 + extra.first().map_or(0, |e| e.1.len() * 7)
    ));
    d.write("proc_modules", "");
    let seen = d.p("instance");
    d.script(
        "fake-desktop.sh",
        &format!(
            "[ \"${{1:-}}\" = \"--stop\" ] && exit 0\necho \"${{BERINGIA_INSTANCE-unset}}\" > {}\n\
             echo \"BERINGIA_PHASE modules done 1.0\"\necho \"BERINGIA_RUN 20261214-000000\"\necho \"BERINGIA_PHASE desktop done 2.0\"",
            seen.display()
        ),
    );
    let mut args: Vec<&str> = argv.to_vec();
    args.extend(["start", "--json"]);
    let o = runner(&d, &args, extra);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    std::fs::read_to_string(seen).unwrap().trim().to_string()
}

#[test]
fn a_start_of_the_one_machine_leaves_the_instance_unset() {
    // BERINGIA_INSTANCE unset is one run with all of the machine; 0 or 1 is one of two that share it, half each. The
    // panel's start (no instance asked for) got the half (run 20261214-145947, meta.txt "instance=0 (of 2)", ncpus=4).
    assert_eq!(start_records_instance(&[], &[]), "unset");
}

#[test]
fn an_instance_asked_for_is_passed_on() {
    assert_eq!(start_records_instance(&[("BERINGIA_INSTANCE", "1")], &[]), "1");
    assert_eq!(start_records_instance(&[("BERINGIA_INSTANCE", "0")], &[]), "0");
    assert_eq!(start_records_instance(&[], &["-i", "1"]), "1");
}

// ---- phases

struct Phases {
    d: Dir,
}

const BOTH: &str = "beringia_host 1 0 - Live 0x0\nberingia_xnu 1 0 - Live 0x0\n";

impl Phases {
    fn new(name: &str) -> Phases {
        let d = Dir::new(&format!("ph-{name}"));
        d.write("modules", BOTH);
        let p = Phases { d };
        p.stats(
            "beringia-chan",
            "open 0 hung_up 0 resets_guest 0 dropped 0 guest_calls 1",
        );
        p
    }
    fn stats(&self, dev: &str, line: &str) {
        self.d
            .write(&format!("sys/class/misc/{dev}/stats"), &format!("{line}\n"));
    }
    fn run(&self, guest: &str, timeout: &str, instance: Option<&str>) -> (i32, Vec<(String, String)>, String) {
        self.run_with(guest, timeout, instance, &[])
    }
    /// With more options of `beringia phases` (--wait-for-setup: an install whose user sets macOS up).
    fn run_with(
        &self,
        guest: &str,
        timeout: &str,
        instance: Option<&str>,
        more: &[&str],
    ) -> (i32, Vec<(String, String)>, String) {
        let g = self.d.script("guest.sh", guest);
        let mut c = Command::new(BIN);
        if let Some(i) = instance {
            c.args(["-i", i]);
        }
        c.args(["phases", "--timeout", timeout])
            .args(more)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap())
            .env("BERINGIA_PROC_MODULES", self.d.p("modules"))
            .env("BERINGIA_SYSFS", self.d.p("sys"))
            .env("BERINGIA_PHASES_EXEC", &g)
            .env("D", &self.d.0);
        let o = c.output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        let mut got = Vec::new();
        for l in out.lines() {
            let w: Vec<&str> = l.split_whitespace().collect();
            assert_eq!(w[0], "BERINGIA_PHASE");
            w[3].parse::<f64>().unwrap();
            got.push((w[1].to_string(), w[2].to_string()));
        }
        (o.status.code().unwrap_or(-1), got, out)
    }
}

const ALL: [&str; 5] = ["modules", "kernel", "windowserver", "login", "desktop"];

fn all_done() -> Vec<(String, String)> {
    ALL.iter().map(|p| (p.to_string(), "done".to_string())).collect()
}

#[test]
fn every_phase_in_order_when_each_signal_comes() {
    let p = Phases::new("order");
    let (rc, got, _) = p.run(
        "for p in kernel windowserver login desktop; do echo $p; sleep 0.1; done",
        "20",
        None,
    );
    assert_eq!((rc, got), (0, all_done()));
}

#[test]
fn a_phase_without_its_signal_is_not_printed_and_fails_at_the_timeout() {
    let p = Phases::new("timeout");
    let (rc, got, out) = p.run("echo kernel; echo windowserver; sleep 30", "1.5", None);
    assert_eq!(rc, 1);
    assert_eq!(
        got,
        ps(&[
            ("modules", "done"),
            ("kernel", "done"),
            ("windowserver", "done"),
            ("login", "failed")
        ])
    );
    assert!(out.contains("not reached within 1.5 s"), "{out}");
}

#[test]
fn no_modules_no_phase() {
    let p = Phases::new("nomod");
    p.d.write("modules", "beringia_host 1 0 - Live 0x0\nnvme 1 0 - Live 0x0\n");
    let (rc, got, _) = p.run("echo kernel; echo windowserver; echo login; echo desktop", "1", None);
    assert_eq!((rc, got), (1, ps(&[("modules", "failed")])));
}

#[test]
fn a_channel_that_does_not_answer_yet_is_asked_again() {
    let p = Phases::new("again");
    let (rc, got, _) = p.run(
        "n=$(cat \"$D/n\" 2> /dev/null || echo 0); echo $((n + 1)) > \"$D/n\"\n[ \"$n\" -ge 2 ] || exit 1\necho kernel; echo windowserver; echo login; echo desktop",
        "20",
        None,
    );
    assert_eq!(rc, 0);
    assert_eq!(got.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ALL);
    assert_eq!(std::fs::read_to_string(p.d.p("n")).unwrap().trim(), "3");
}

#[test]
fn a_broken_channel_does_not_print_a_phase_twice() {
    let p = Phases::new("broken");
    let (rc, got, _) = p.run(
        "if [ ! -e \"$D/once\" ]; then touch \"$D/once\"; echo kernel; echo windowserver; exit 1; fi\necho kernel; echo windowserver; echo login; echo desktop",
        "20",
        None,
    );
    assert_eq!((rc, got), (0, all_done()));
}

#[test]
fn only_the_next_phase_counts() {
    let p = Phases::new("next");
    let (rc, got, _) = p.run(
        "echo desktop; echo noise; echo kernel; echo login; sleep 30",
        "1.5",
        None,
    );
    assert_eq!(
        (rc, got),
        (
            1,
            ps(&[("modules", "done"), ("kernel", "done"), ("windowserver", "failed")])
        )
    );
}

#[test]
fn the_run_ending_and_a_halted_xnu_are_said() {
    let p = Phases::new("ended");
    let (rc, got, out) = p.run(
        "echo kernel; sleep 0.3; : > \"$BERINGIA_PROC_MODULES\"; sleep 30",
        "20",
        None,
    );
    assert_eq!(
        (rc, got),
        (
            2,
            ps(&[("modules", "done"), ("kernel", "done"), ("windowserver", "failed")])
        )
    );
    assert!(out.contains("the run ended"));
    let p = Phases::new("halted");
    p.d.write("sys/module/beringia_xnu/parameters/state", "halted\n");
    let (rc, got, out) = p.run("sleep 30", "20", None);
    assert_eq!((rc, got), (2, ps(&[("modules", "done"), ("kernel", "failed")])));
    assert!(out.contains("XNU halted"));
}

#[test]
fn the_kernel_is_seen_from_the_channels_driver_not_asked_of_macos() {
    let p = Phases::new("kernel");
    for line in [
        "open 0 hung_up 0 resets_guest 0 dropped 0 guest_calls 0",
        "open 0 hung_up 0 dropped 0",
        "",
    ] {
        p.stats("beringia-chan", line);
        let (rc, got, _) = p.run(
            "touch \"$D/asked\"; echo windowserver; echo login; echo desktop",
            "1",
            None,
        );
        assert_eq!(
            (rc, got),
            (1, ps(&[("modules", "done"), ("kernel", "failed")])),
            "{line}"
        );
        assert!(
            !Path::new(&p.d.p("asked")).exists(),
            "macOS was asked before its kernel was seen"
        );
    }
}

#[test]
fn another_instance_has_its_own_modules_and_channel() {
    let p = Phases::new("inst1");
    let (rc, got, _) = p.run("echo windowserver", "1", Some("1"));
    assert_eq!((rc, got), (1, ps(&[("modules", "failed")])));
    p.d.write(
        "modules",
        "beringia_host1 1 0 - Live 0x0\nberingia_xnu1 1 0 - Live 0x0\n",
    );
    let (rc, got, _) = p.run("echo windowserver", "1", Some("1"));
    assert_eq!((rc, got), (1, ps(&[("modules", "done"), ("kernel", "failed")])));
    p.stats("beringia-chan1", "open 0 guest_calls 3");
    let (rc, _, _) = p.run(
        "echo kernel; echo windowserver; echo login; echo desktop",
        "20",
        Some("1"),
    );
    assert_eq!(rc, 0);
}

/// An install whose user sets macOS up (`beringia phases --wait-for-setup`, which the desktop entry passes in account
/// mode own): macOS's own setup takes as long as its user does, so nothing ends the boot for being slow once
/// WindowServer runs; and the watcher says when that setup is on the screen.
mod self_setup {
    use super::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(p, s)| (p.to_string(), s.to_string())).collect()
    }

    const OWN: [&str; 1] = ["--wait-for-setup"];

    #[test]
    fn a_first_start_reports_setup_and_waits() {
        let p = Phases::new("setup-waits");
        // the user takes 3 s over macOS's setup, with a 1 s time limit
        let (rc, got, out) = p.run_with(
            "echo windowserver; echo setup; sleep 3; echo login; echo desktop",
            "1",
            None,
            &OWN,
        );
        assert_eq!(rc, 0, "{out}");
        assert_eq!(
            got,
            pairs(&[
                ("modules", "done"),
                ("kernel", "done"),
                ("windowserver", "done"),
                ("setup", "waiting"),
                ("login", "done"),
                ("desktop", "done"),
            ])
        );
    }

    #[test]
    fn setup_is_said_once_when_the_channel_starts_the_command_again() {
        let p = Phases::new("setup-once");
        // the command ends (the channel broke) and is started again: it prints what it sees again
        let (rc, got, out) = p.run_with(
            "echo windowserver; echo setup; if [ -e $D/again ]; then sleep 0.3; echo login; echo desktop; else touch $D/again; fi",
            "20",
            None,
            &OWN,
        );
        assert_eq!(rc, 0, "{out}");
        assert_eq!(got.iter().filter(|(p, _)| p == "setup").count(), 1, "{out}");
    }

    #[test]
    fn no_time_limit_at_the_login_window_in_own_mode() {
        let p = Phases::new("own-login");
        // no setup on the screen (the account is made): the user is at the login window, typing a password
        let (rc, got, out) = p.run_with("echo windowserver; sleep 3; echo login; echo desktop", "1", None, &OWN);
        assert_eq!(rc, 0, "{out}");
        assert_eq!(got, all_done());
        // and from the login to the desktop, which is where a new account's first login does its work
        let (rc, got, out) = p.run_with("echo windowserver; echo login; sleep 3; echo desktop", "1", None, &OWN);
        assert_eq!(rc, 0, "{out}");
        assert_eq!(got, all_done());
    }

    #[test]
    fn the_time_limit_holds_until_windowserver_in_own_mode() {
        let p = Phases::new("own-early");
        let (rc, got, out) = p.run_with("sleep 5; echo windowserver", "1", None, &OWN);
        assert_eq!(rc, 1, "{out}");
        assert_eq!(
            got.last(),
            Some(&("windowserver".to_string(), "failed".to_string())),
            "{out}"
        );
        assert!(out.contains("not reached within 1 s"), "{out}");
    }

    #[test]
    fn ready_mode_keeps_its_time_limit() {
        let p = Phases::new("ready-limit");
        let (rc, got, out) = p.run(
            "echo windowserver; echo setup; sleep 5; echo login; echo desktop",
            "1",
            None,
        );
        assert_eq!(rc, 1, "{out}");
        assert_eq!(got.last(), Some(&("login".to_string(), "failed".to_string())), "{out}");
    }

    #[test]
    fn a_boot_without_setup_assistant_prints_no_setup_line() {
        let p = Phases::new("no-setup");
        for more in [&OWN[..], &[]] {
            let (rc, got, out) = p.run_with("echo windowserver; echo login; echo desktop", "20", None, more);
            assert_eq!(rc, 0, "{out}");
            assert_eq!(got, all_done(), "{more:?}");
        }
    }

    #[test]
    fn the_wait_ends_when_the_run_does() {
        let p = Phases::new("setup-ends");
        // the user closes the window in the middle of macOS's setup: the run is stopped, the modules go
        let (rc, got, out) = p.run_with(
            "echo windowserver; echo setup; sleep 1; : > $D/modules; sleep 20",
            "1",
            None,
            &OWN,
        );
        assert_eq!(rc, 2, "{out}");
        assert_eq!(got.last(), Some(&("login".to_string(), "failed".to_string())), "{out}");
        assert!(out.contains("the run ended"), "{out}");
    }

    /// What macOS runs looks for its setup only while nobody is logged in, and not at every turn of the wait (a
    /// process launch costs this macOS some 30 ms of CPU).
    #[test]
    fn the_guest_command_looks_for_macoss_setup() {
        let o = Command::new(BIN).args(["phases", "--print-guest"]).output().unwrap();
        let g = String::from_utf8_lossy(&o.stdout).into_owned();
        assert!(g.contains("pgrep -x 'Setup Assistant|Language Chooser'"), "{g}");
        let login = g.lines().find(|l| l.ends_with("print login")).expect("the login wait");
        assert!(login.contains("print setup"), "{login}");
        assert!(login.contains("% 10"), "looked for at every tenth turn: {login}");
    }
}
