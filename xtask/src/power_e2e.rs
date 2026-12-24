// SPDX-License-Identifier: GPL-2.0-only
//! Real-hardware macOS Boot -> Orderly Shutdown -> Reboot -> Clean Shutdown E2E gate (`cargo xtask power-e2e`).
//!
//! Guards releases against regressions like the `v1.1.0`/`v1.1.1` `IODeviceTreeAlloc` 8-byte OOB panic by booting the
//! real hosted XNU kernel with Static TrustCache, persistent NVRAM, and SIP active, shutting it down cleanly via
//! `launchd`, immediately booting a second cycle (reboot), and shutting down cleanly again.
use std::path::Path;
use std::process::Command;

const USAGE: &str = "\
usage: cargo xtask power-e2e [OPTIONS]
  Real-hardware Cold Boot -> Orderly Shutdown -> Reboot -> Clean Shutdown E2E gate.

Options:
  --distro NAME       Run commands inside WSL distro NAME via wsl.exe (default: run locally)
  --seconds N         Seconds to let each boot cycle run before orderly shutdown (default: 8)
  --trust-cache PATH  Static TrustCache path inside guest host (default: /run/beringia/0/trustcache.bin)
  --nvram PATH        Persistent NVRAM path (default: /home/beringia/beringia-work/assets/25F80/nvram.bin)
  --skip-trustcache   Do not pass BERINGIA_TRUST_CACHE (not recommended for release gate)
  --reload            Unload beringia_xnu before Cycle 1 so the latest loader module is built and loaded
  --desktop           Boot full desktop path (gpud + relay + WindowServer) and assert live frames (published > 0) + agent ping
  --self-test         Verify trace analyzer assertions offline without booting hardware
  -h, --help          Show this help";

#[derive(Debug, Clone)]
pub struct CycleReport {
    pub run_id: String,
    pub saw_smp: bool,
    pub saw_amfi: bool,
    pub saw_trustcache: bool,
    pub saw_nvram: bool,
}

/// Evaluate a boot trace for a single power cycle. Rejects any kernel panic, missing SMP bring-up, missing AMFI,
/// missing Static TrustCache load (when `expect_trustcache` is true), or missing NVRAM init.
pub fn verify_cycle_trace(trace: &str, expect_trustcache: bool, expect_nvram: bool) -> Result<CycleReport, String> {
    for needle in ["BERINGIA panic:", "Debugger called: <panic>", "panic(cpu "] {
        if let Some(line) = trace.lines().find(|l| l.contains(needle)) {
            return Err(format!("kernel panic detected during boot: {}", line.trim()));
        }
    }
    let saw_smp = trace.contains("start cpu 1 on linux cpu");
    if !saw_smp {
        return Err("secondary CPUs never started (missing `start cpu 1 on linux cpu`)".into());
    }
    let saw_amfi = trace.contains("Security policy loaded: Apple Mobile File Integrity (AMFI)");
    if !saw_amfi {
        return Err("Apple Mobile File Integrity (AMFI) did not load".into());
    }
    let saw_trustcache = trace.contains("loaded external trust cache module: 0")
        && trace.contains("completed loading external trust cache modules");
    if expect_trustcache && !saw_trustcache {
        return Err(
            "Static TrustCache did not load (missing `loaded external trust cache module: 0` / `completed loading`)"
                .into(),
        );
    }
    let saw_nvram = trace.contains("IONVRAM.cpp:initImageFormat") || trace.contains("loaded persistent NVRAM bank");
    if expect_nvram && !saw_nvram {
        return Err("NVRAM did not initialize cleanly during boot".into());
    }
    Ok(CycleReport {
        run_id: String::new(),
        saw_smp,
        saw_amfi,
        saw_trustcache,
        saw_nvram,
    })
}

/// Verify that `beringia stop --run` output reflects a clean shutdown rather than a pre-existing crash/panic.
pub fn verify_shutdown_output(out: &str) -> Result<(), String> {
    if out.contains("XNU had halted before the shutdown request") {
        return Err(format!("macOS had already halted/panicked before shutdown:\n{out}"));
    }
    if !out.contains("XNU shut down and halted") && !out.contains("stopped") {
        return Err(format!("unexpected shutdown output:\n{out}"));
    }
    Ok(())
}

/// Extract the run directory path emitted by `beringia boot` (`run <id>: <path>`).
pub fn extract_run_dir(boot_output: &str) -> Option<(String, String)> {
    for line in boot_output.lines().rev() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("run ") {
            if let Some((id, tail)) = rest.split_once(": ") {
                let path = tail.split_whitespace().next().unwrap_or("").to_string();
                if !id.is_empty() && path.starts_with('/') {
                    return Some((id.to_string(), path));
                }
            }
        }
    }
    None
}

struct Target {
    distro: Option<String>,
}

impl Target {
    fn run_sh(&self, script: &str) -> Result<(i32, String), String> {
        let mut cmd = if let Some(ref d) = self.distro {
            let mut c = Command::new("wsl.exe");
            c.args(["-d", d, "--", "bash", "-lc", script]);
            c
        } else {
            let mut c = Command::new("bash");
            c.args(["-lc", script]);
            c
        };
        let out = cmd.output().map_err(|e| format!("spawn shell: {e}"))?;
        let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
        if !out.stderr.is_empty() {
            if !combined.is_empty() && !combined.ends_with('\n') {
                combined.push('\n');
            }
            combined.push_str(&String::from_utf8_lossy(&out.stderr));
        }
        Ok((out.status.code().unwrap_or(1), combined))
    }

    fn read_file(&self, path: &str) -> Result<String, String> {
        let (code, text) = self.run_sh(&format!("cat -- {}", shell_quote(path)))?;
        if code != 0 {
            return Err(format!("read {path} failed ({code}): {text}"));
        }
        Ok(text)
    }

    fn file_exists(&self, path: &str) -> bool {
        self.run_sh(&format!("test -f {}", shell_quote(path)))
            .map(|(c, _)| c == 0)
            .unwrap_or(false)
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn run_single_cycle(
    target: &Target,
    label: &str,
    seconds: u32,
    trust_cache: Option<&str>,
    nvram: Option<&str>,
) -> Result<CycleReport, String> {
    eprintln!("==> power-e2e [{label}]: booting macOS for {seconds}s");
    let mut env_parts = vec![format!(
        "BERINGIA_BOOT_ARGS={}",
        shell_quote("-pmap_pcid_disable keepsyms=1 rd=disk0 serial=3 -v")
    )];
    let expect_tc = if let Some(tc) = trust_cache {
        if target.file_exists(tc) {
            env_parts.push(format!("BERINGIA_TRUST_CACHE={}", shell_quote(tc)));
            true
        } else {
            return Err(format!(
                "TrustCache file {tc} does not exist (pass --trust-cache PATH or --skip-trustcache)"
            ));
        }
    } else {
        false
    };
    let expect_nv = if let Some(nv) = nvram {
        env_parts.push(format!("BERINGIA_NVRAM={}", shell_quote(nv)));
        true
    } else {
        false
    };

    let boot_cmd = format!("sudo env {} beringia boot {seconds}", env_parts.join(" "));
    let (boot_code, boot_out) = target.run_sh(&boot_cmd)?;
    let run_info = extract_run_dir(&boot_out);

    // Always attempt orderly shutdown so no instance is ever left dangling on failure.
    eprintln!("==> power-e2e [{label}]: issuing orderly shutdown (beringia stop --run)");
    let (stop_code, stop_out) = target.run_sh("sudo beringia stop --run")?;

    if boot_code != 0 {
        return Err(format!(
            "{label}: `beringia boot` exited {boot_code}:\n{}",
            tail_lines(&boot_out, 40)
        ));
    }

    let (run_id, trace) = if let Some((id, dir)) = run_info {
        let trace_path = format!("{dir}/trace.txt");
        let text = target.read_file(&trace_path).unwrap_or_else(|_| boot_out.clone());
        (id, text)
    } else {
        ("unknown".to_string(), boot_out.clone())
    };

    let mut report =
        verify_cycle_trace(&trace, expect_tc, expect_nv).map_err(|e| format!("{label} (run {run_id}): {e}"))?;
    report.run_id = run_id.clone();

    if stop_code != 0 {
        return Err(format!("{label} (run {run_id}): stop exited {stop_code}:\n{stop_out}"));
    }
    verify_shutdown_output(&stop_out).map_err(|e| format!("{label} (run {run_id}): {e}"))?;

    let (ps_code, ps_out) = target.run_sh("sudo beringia ps")?;
    if ps_code != 0 {
        return Err(format!("{label}: `beringia ps` exited {ps_code}:\n{ps_out}"));
    }
    if ps_out.contains("beringia0") && ps_out.contains("running") {
        return Err(format!("{label}: instance 0 still running after shutdown:\n{ps_out}"));
    }

    eprintln!(
        "    PASS [{label}] run={} (SMP={}, AMFI={}, TrustCache={}, NVRAM={}, shutdown=clean)",
        report.run_id, report.saw_smp, report.saw_amfi, report.saw_trustcache, report.saw_nvram
    );
    Ok(report)
}

/// Parse `VAIL2_RELAY_STATS published=<N>` from `relay-desktop.log` and return the maximum published frame count.
pub fn max_relay_published(relay_log: &str) -> u64 {
    let mut best = 0u64;
    for line in relay_log.lines() {
        if let Some(rest) = line.split("published=").nth(1) {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u64>() {
                best = best.max(n);
            }
        }
    }
    best
}

fn run_desktop_cycle(target: &Target, label: &str, timeout_secs: u32) -> Result<String, String> {
    eprintln!(
        "==> power-e2e [{label}]: booting full desktop (waiting up to {timeout_secs}s for live GPU frames + agent)"
    );
    let script = format!(
        r#"python3 -c '
import os, subprocess, glob, time, sys
cmd = ["sudo", "env"]
for k in ["WSL_INTEROP", "WSL_DISTRO_NAME", "PATH"]:
    if k in os.environ:
        cmd.append(f"{{k}}={{os.environ[k]}}")
cmd += ["beringia", "desktop"]
p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
t0 = time.time()
pub = 0
ping_ok = False
desk_dir = ""
run_dir = ""
while time.time() - t0 < {timeout_secs}:
    if p.poll() is not None:
        break
    time.sleep(1.0)
    desks = sorted(glob.glob("/home/beringia/beringia-work/desktop/*"))
    if desks and os.path.getmtime(desks[-1]) > t0 - 2:
        desk_dir = desks[-1]
        rf = os.path.join(desk_dir, "relay-desktop.log")
        if os.path.exists(rf):
            for l in open(rf, errors="replace"):
                if "published=" in l:
                    try:
                        val = int(l.split("published=")[1].split()[0])
                        if val > pub:
                            pub = val
                    except Exception:
                        pass
    runs = sorted(glob.glob("/home/beringia/beringia-work/runs/*"))
    if runs and os.path.getmtime(runs[-1]) > t0 - 2:
        run_dir = runs[-1]
    if pub > 0 and not ping_ok:
        r = subprocess.run(["beringia", "ping", "--wait", "3"], capture_output=True, text=True)
        if r.returncode == 0:
            ping_ok = True
    if pub > 0 and ping_ok:
        break
stop = subprocess.run(["sudo", "beringia", "stop"], capture_output=True, text=True, timeout=30)
try:
    p.wait(timeout=8)
except Exception:
    p.kill()
print(f"RESULT desk={{desk_dir}} run={{run_dir}} published={{pub}} ping={{int(ping_ok)}} stop_rc={{stop.returncode}}")
if stop.stdout:
    print("STOP_OUT:", stop.stdout.strip())
if pub == 0 or not ping_ok or stop.returncode != 0:
    sys.exit(1)
'"#
    );
    let (code, out) = target.run_sh(&script)?;
    if code != 0 {
        return Err(format!(
            "{label}: desktop boot failed (need published > 0 and beringia ping):\n{}",
            tail_lines(&out, 30)
        ));
    }
    let summary = out
        .lines()
        .find(|l| l.starts_with("RESULT "))
        .unwrap_or("RESULT ok")
        .to_string();
    eprintln!("    PASS [{label}] {summary}");
    Ok(summary)
}

fn tail_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

pub fn self_test() -> Result<(), String> {
    let panic_trace = "\
xnu: static trust cache /run/beringia/0/trustcache.bin at PA 0x233b5000 (164 bytes)
xnu0: BERINGIA panic:machine_routines.c:224 Assertion failed: ppn != (ppnum_t)NULL at 0xffffff8020585275, registers:
xnu: halt (1): the run ended itself
";
    assert!(
        verify_cycle_trace(panic_trace, true, true).is_err(),
        "must reject machine_routines.c:224 panic"
    );

    let healthy_trace = "\
xnu: static trust cache /run/beringia/0/trustcache.bin at PA 0x233b5000 (164 bytes)
xnu: start cpu 1 on linux cpu 2 (entry 0xffffff802057c650, cr3 0x23bba000)
xnu0: IONVRAM.cpp:initImageFormat:1586 - NVRAM size is 4096 bytes
xnu0: Security policy loaded: Apple Mobile File Integrity (AMFI)
xnu0: attempting to load 1 external trust cache modules
xnu0: loaded external trust cache module: 0
xnu0: completed loading external trust cache modules
";
    let rep = verify_cycle_trace(healthy_trace, true, true)?;
    assert!(rep.saw_smp && rep.saw_amfi && rep.saw_trustcache && rep.saw_nvram);

    let missing_tc = healthy_trace.replace("loaded external trust cache module: 0\n", "");
    assert!(
        verify_cycle_trace(&missing_tc, true, true).is_err(),
        "must reject missing static trustcache load when expected"
    );
    assert!(
        verify_cycle_trace(&missing_tc, false, true).is_ok(),
        "allows skipped trustcache when expect_trustcache=false"
    );

    verify_shutdown_output("XNU shut down and halted (launchd's path)\nstopped\n")?;
    assert!(
        verify_shutdown_output("XNU had halted before the shutdown request: the run ended itself\nstopped\n").is_err(),
        "must reject pre-halted panic during shutdown"
    );
    assert_eq!(
        max_relay_published("VAIL2_RELAY_STATS published=0 acks=0\nVAIL2_RELAY_STATS published=12 acks=12\n"),
        12
    );
    assert_eq!(
        extract_run_dir(
            "run 20261224-005754: /home/beringia/beringia-work/runs/20261224-005754 ( beringia stop --run to end)\n"
        ),
        Some((
            "20261224-005754".to_string(),
            "/home/beringia/beringia-work/runs/20261224-005754".to_string()
        ))
    );
    Ok(())
}

pub fn run(_root: &Path, args: &[String]) -> i32 {
    let mut distro: Option<String> = None;
    let mut seconds: u32 = 8;
    let mut trust_cache = Some("/run/beringia/0/trustcache.bin".to_string());
    let mut nvram = Some("/home/beringia/beringia-work/assets/25F80/nvram.bin".to_string());
    let mut reload = false;
    let mut desktop = false;
    let mut do_self_test = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            "--self-test" => do_self_test = true,
            "--reload" => reload = true,
            "--desktop" => desktop = true,
            "--skip-trustcache" => trust_cache = None,
            "--distro" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("power-e2e: --distro needs a value");
                    return 2;
                }
                distro = Some(args[i].clone());
            }
            "--seconds" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("power-e2e: --seconds needs a value");
                    return 2;
                }
                match args[i].parse::<u32>() {
                    Ok(v) if v >= 3 => seconds = v,
                    _ => {
                        eprintln!("power-e2e: --seconds must be an integer >= 3");
                        return 2;
                    }
                }
            }
            "--trust-cache" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("power-e2e: --trust-cache needs a value");
                    return 2;
                }
                trust_cache = Some(args[i].clone());
            }
            "--nvram" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("power-e2e: --nvram needs a value");
                    return 2;
                }
                nvram = Some(args[i].clone());
            }
            other => {
                eprintln!("power-e2e: unknown argument: {other}\n{USAGE}");
                return 2;
            }
        }
        i += 1;
    }

    if do_self_test {
        return match self_test() {
            Ok(()) => {
                eprintln!("power-e2e: self-test PASSED");
                0
            }
            Err(e) => {
                eprintln!("power-e2e: self-test FAILED: {e}");
                1
            }
        };
    }

    let target = Target { distro };
    // Ensure a clean starting state before Cycle 1.
    let _ = target.run_sh("sudo beringia stop --run >/dev/null 2>&1 || true");
    if reload {
        eprintln!("==> power-e2e: unloading host modules for clean loader rebuild");
        let _ = target.run_sh("sudo beringia host unload >/dev/null 2>&1 || true");
    }

    if desktop {
        let timeout_secs = seconds.max(35);
        let d1 = match run_desktop_cycle(&target, "desktop-1 cold-boot", timeout_secs) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("power-e2e FAILED: {e}");
                return 1;
            }
        };
        let d2 = match run_desktop_cycle(&target, "desktop-2 reboot", timeout_secs) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("power-e2e FAILED: {e}");
                return 1;
            }
        };
        eprintln!("POWER E2E (DESKTOP): ALL PASSED\n  {d1}\n  {d2}");
        return 0;
    }

    let c1 = match run_single_cycle(
        &target,
        "cycle-1 cold-boot",
        seconds,
        trust_cache.as_deref(),
        nvram.as_deref(),
    ) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("power-e2e FAILED: {e}");
            return 1;
        }
    };

    let c2 = match run_single_cycle(
        &target,
        "cycle-2 reboot",
        seconds,
        trust_cache.as_deref(),
        nvram.as_deref(),
    ) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("power-e2e FAILED: {e}");
            return 1;
        }
    };

    eprintln!(
        "POWER E2E: ALL PASSED (cold-boot={} -> shutdown -> reboot={} -> shutdown)",
        c1.run_id, c2.run_id
    );
    0
}
