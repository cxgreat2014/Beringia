// SPDX-License-Identifier: GPL-2.0-only
//! `beringia stats --json`: macOS's processor and memory, one JSON line a second.
//!
//! One console-channel session runs GUEST in macOS: iostat and vm_stat stream a line a second (one process each,
//! started once: a process start costs this macOS some 30 ms of CPU, docs/research/2026-12-12-boot-record.md) and
//! sysctl runs every 5 s for the memory pressure level and the swap in use. Each line comes back tagged (I, V, S) and
//! State turns them into the sample:
//!
//! ```text
//! {"cpu_user": 14.0, "cpu_system": 9.0, "cores": [], "mem_app": …, "mem_wired": …, "mem_compressed": …,
//!  "mem_cached": …, "mem_used": …, "pressure": "normal", "swap_used": …}
//! ```
//!
//! Memory as Activity Monitor counts it: App = anonymous less purgeable, Wired, Compressed = the pages the compressor
//! occupies, Cached files = file-backed and purgeable, Used = App + Wired + Compressed. A value no line gave is left out
//! (the window shows a dash), never guessed. "cores" is each hosted CPU's load from the Linux side (Cores); empty when
//! it cannot be read.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use crate::desktop::runner::dumps;

pub const GUEST: &str = r#"
/usr/sbin/iostat -n 0 -w 1 | /usr/bin/awk '{ print "I " $0; fflush() }' &
/usr/bin/vm_stat 1 | /usr/bin/awk '{ print "V " $0; fflush() }' &
while :; do
  /usr/sbin/sysctl kern.memorystatus_vm_pressure_level vm.swapusage | /usr/bin/awk '{ print "S " $0; fflush() }'
  sleep 5
done
"#;

fn is_number(t: &str) -> bool {
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

#[derive(Default)]
pub struct State {
    io_cols: Option<Vec<String>>,
    io_rows: u32,
    page: Option<u64>,
    vm_cols: Option<Vec<String>>,
    vm: Option<HashMap<String, u64>>,
    pressure: Option<&'static str>,
    swap: Option<u64>,
}

impl State {
    /// What is known of the memory, in the sample's order.
    pub fn memory(&self) -> Vec<(&'static str, Value)> {
        let mut out: Vec<(&'static str, Value)> = Vec::new();
        let mut used: [Option<u64>; 3] = [None; 3];
        if let (Some(v), Some(p)) = (&self.vm, self.page) {
            let g = |k: &str| v.get(k).copied();
            if let (Some(a), Some(pg)) = (g("anonymous"), g("prgable")) {
                used[0] = Some(a.saturating_sub(pg) * p);
                out.push(("mem_app", json!(used[0])));
            }
            if let Some(w) = g("wired") {
                used[1] = Some(w * p);
                out.push(("mem_wired", json!(used[1])));
            }
            if let Some(c) = g("cmprssor") {
                used[2] = Some(c * p);
                out.push(("mem_compressed", json!(used[2])));
            }
            if let (Some(f), Some(pg)) = (g("file-backed"), g("prgable")) {
                out.push(("mem_cached", json!((f + pg) * p)));
            }
            if let [Some(a), Some(w), Some(c)] = used {
                out.push(("mem_used", json!(a + w + c)));
            }
        }
        if let Some(pr) = self.pressure {
            out.push(("pressure", json!(pr)));
        }
        if let Some(s) = self.swap {
            out.push(("swap_used", json!(s)));
        }
        out
    }

    /// One tagged line; the sample when the line completes one (an iostat row), else None.
    pub fn feed(&mut self, line: &str) -> Option<Vec<(&'static str, Value)>> {
        let (tag, rest) = line.split_once(' ').unwrap_or((line, ""));
        match tag {
            "I" => {
                let toks: Vec<&str> = rest.split_whitespace().collect();
                if toks.contains(&"us") && toks.contains(&"sy") {
                    self.io_cols = Some(toks.iter().map(|s| s.to_string()).collect());
                    self.io_rows = 0;
                    return None;
                }
                let cols = self.io_cols.as_ref()?;
                if toks.is_empty() || !toks.iter().all(|t| is_number(t)) {
                    return None;
                }
                self.io_rows += 1;
                if self.io_rows == 1 {
                    // iostat's first row is the average since boot
                    return None;
                }
                let at = |name: &str| {
                    cols.iter()
                        .position(|c| c == name)
                        .and_then(|i| toks.get(i))
                        .and_then(|t| t.parse::<f64>().ok())
                };
                let mut s = vec![
                    ("cpu_user", json!(at("us")?)),
                    ("cpu_system", json!(at("sy")?)),
                    ("cores", json!([])),
                ];
                s.extend(self.memory());
                Some(s)
            }
            "V" => {
                if let Some(i) = rest.find("page size of ") {
                    let n: String = rest[i + 13..].chars().take_while(char::is_ascii_digit).collect();
                    if rest[i + 13 + n.len()..].starts_with(" bytes") {
                        self.page = n.parse().ok();
                        return None;
                    }
                }
                let toks: Vec<&str> = rest.split_whitespace().collect();
                if toks.contains(&"free") && toks.contains(&"wired") {
                    self.vm_cols = Some(toks.iter().map(|s| s.to_string()).collect());
                    return None;
                }
                if let Some(cols) = &self.vm_cols {
                    if !toks.is_empty()
                        && toks.len() == cols.len()
                        && toks.iter().all(|t| t.bytes().all(|b| b.is_ascii_digit()))
                    {
                        self.vm = Some(
                            cols.iter()
                                .cloned()
                                .zip(toks.iter().map(|t| t.parse().unwrap_or(0)))
                                .collect(),
                        );
                    }
                }
                None
            }
            "S" => {
                if let Some(v) = rest.strip_prefix("kern.memorystatus_vm_pressure_level:") {
                    let n: String = v.trim_start().chars().take_while(char::is_ascii_digit).collect();
                    if let Ok(n) = n.parse::<u32>() {
                        self.pressure = Some(match n {
                            2 => "warn",
                            4 => "critical",
                            _ => "normal",
                        });
                    }
                }
                if rest.starts_with("vm.swapusage") {
                    if let Some(i) = rest.find("used = ") {
                        let num: String = rest[i + 7..]
                            .chars()
                            .take_while(|c| c.is_ascii_digit() || *c == '.')
                            .collect();
                        let unit = rest[i + 7 + num.len()..].chars().next();
                        let mul = match unit {
                            Some('K') => 1u64 << 10,
                            Some('M') => 1 << 20,
                            Some('G') => 1 << 30,
                            _ => 0,
                        };
                        if let (Ok(x), true) = (num.parse::<f64>(), mul > 0) {
                            self.swap = Some((x * mul as f64) as u64);
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }
}

/// The hosted CPUs' Linux CPUs, and each one's (total, idle) jiffies.
type Reading = (Vec<u32>, Vec<(u64, u64)>);

/// Per-core load in %, one value per hosted CPU. Each hosted CPU is a Linux thread on its own Linux CPU, from
/// beringia_host's linux_cpu= for ncpus= (native/linux/host/cpu.c:112-114), and the thread sleeps while XNU idles
/// (bh_idle, cpu.c:955; idle_poll_us is 0, so no poll first): that Linux CPU's busy share between two readings of
/// /proc/stat is the core's load. Empty when there is no earlier reading or no run of this instance.
pub struct Cores {
    stat: PathBuf,
    params: PathBuf,
    prev: Option<Reading>,
}

impl Cores {
    pub fn new(instance: u32, stat: &Path, modules: &Path) -> Cores {
        let sfx = if instance > 0 {
            instance.to_string()
        } else {
            String::new()
        };
        Cores {
            stat: stat.to_path_buf(),
            params: modules.join(format!("beringia_host{sfx}")).join("parameters"),
            prev: None,
        }
    }

    fn placement(&self) -> Option<Vec<u32>> {
        let read = |p: &str| {
            std::fs::read_to_string(self.params.join(p))
                .ok()?
                .trim()
                .parse::<u32>()
                .ok()
        };
        let (first, count) = (read("linux_cpu")?, read("ncpus")?);
        Some((first..first + count).collect())
    }

    /// (total, idle + iowait) of each CPU; guest time is in user already.
    fn times(&self, cpus: &[u32]) -> Option<Vec<(u64, u64)>> {
        let text = std::fs::read_to_string(&self.stat).ok()?;
        let mut out = Vec::new();
        for n in cpus {
            let name = format!("cpu{n}");
            let line = text
                .lines()
                .find(|l| l.split_whitespace().next() == Some(name.as_str()))?;
            let v: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .take(8)
                .map(|x| x.parse().unwrap_or(0))
                .collect();
            out.push((
                v.iter().sum(),
                v.get(3).copied().unwrap_or(0) + v.get(4).copied().unwrap_or(0),
            ));
        }
        Some(out)
    }

    pub fn sample(&mut self) -> Vec<f64> {
        let Some(cpus) = self.placement() else {
            self.prev = None;
            return Vec::new();
        };
        let now = self.times(&cpus);
        let prev = self.prev.take();
        let out = match (&now, &prev) {
            (Some(now), Some((pc, pt))) if *pc == cpus => now
                .iter()
                .zip(pt)
                .map(|((t1, i1), (t0, i0))| {
                    let dt = t1.saturating_sub(*t0);
                    if dt > 0 {
                        (1000.0 * (dt.saturating_sub(i1.saturating_sub(*i0))) as f64 / dt as f64).round() / 10.0
                    } else {
                        0.0
                    }
                })
                .collect(),
            _ => Vec::new(),
        };
        if let Some(now) = now {
            self.prev = Some((cpus, now));
        }
        out
    }
}

/// Streams samples until the session ends (macOS stops, or the caller ends it); 0 if any came.
pub fn run(instance: u32) -> i32 {
    let exe = std::env::current_exe().unwrap_or_else(|_| "beringia".into());
    let child = Command::new(exe)
        .args([
            "-i",
            &instance.to_string(),
            "exec",
            "-n",
            "--",
            "/bin/zsh",
            "-f",
            "-c",
            GUEST,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return 1 };
    let (mut state, mut cores, mut any) = (
        State::default(),
        Cores::new(instance, Path::new("/proc/stat"), Path::new("/sys/module")),
        false,
    );
    let out = std::io::stdout();
    for line in BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
    {
        if let Some(mut s) = state.feed(&line) {
            any = true;
            s[2].1 = json!(cores.sample());
            let mut o = out.lock();
            if writeln!(o, "{}", dumps(&s)).and_then(|()| o.flush()).is_err() {
                break;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    if any {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VM_HEADER: &str = "Mach Virtual Memory Statistics: (page size of 4096 bytes)";
    const VM_COLS: &str =
        "    free   active   specul inactive throttle    wired  prgable   faults     copy    0fill reactive   purged \
         file-backed anonymous cmprssed cmprssor  dcmprs   comprs  pageins  pageout  swapins swapouts";
    const VM_ROW: &str =
        "  100000   400000    20000   300000        0   230000    10000  9999999   111111  2222222      123      456 \
              500000    600000   200000   115000   12345   67890    11111       22        0        0";

    fn get(s: &[(&str, Value)], k: &str) -> Option<Value> {
        s.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone())
    }

    #[test]
    fn the_tools_are_where_macos_has_them() {
        // 26.5.1 (run 20261214-044823): /usr/sbin/iostat; /usr/bin/iostat does not exist
        assert!(GUEST.contains("/usr/sbin/iostat ") && !GUEST.contains("/usr/bin/iostat"));
        assert!(GUEST.contains("/usr/bin/vm_stat ") && GUEST.contains("/usr/sbin/sysctl "));
    }

    #[test]
    fn iostat_rows_by_header() {
        let mut s = State::default();
        s.feed("I                 cpu    load average");
        s.feed("I    us sy id   1m   5m   15m");
        assert!(
            s.feed("I    10  5 85  1.20 1.10 1.00").is_none(),
            "the first row is since boot: not a sample"
        );
        let out = s.feed("I    14  9 77  1.30 1.10 1.00").unwrap();
        assert_eq!(
            (get(&out, "cpu_user"), get(&out, "cpu_system")),
            (Some(json!(14.0)), Some(json!(9.0)))
        );
    }

    #[test]
    fn vm_stat_breakdown_like_activity_monitor() {
        let mut s = State::default();
        for l in [VM_HEADER, VM_COLS, VM_ROW] {
            s.feed(&format!("V {l}"));
        }
        let m = s.memory();
        let p = 4096u64;
        assert_eq!(get(&m, "mem_wired"), Some(json!(230000 * p)));
        assert_eq!(get(&m, "mem_compressed"), Some(json!(115000 * p)));
        assert_eq!(get(&m, "mem_app"), Some(json!((600000 - 10000) * p)));
        assert_eq!(get(&m, "mem_cached"), Some(json!((500000 + 10000) * p)));
        assert_eq!(get(&m, "mem_used"), Some(json!((590000 + 230000 + 115000) * p)));
    }

    #[test]
    fn sysctl_pressure_and_swap() {
        let mut s = State::default();
        s.feed("S kern.memorystatus_vm_pressure_level: 2");
        s.feed("S vm.swapusage: total = 1024.00M  used = 256.50M  free = 767.50M  (encrypted)");
        let m = s.memory();
        assert_eq!(get(&m, "pressure"), Some(json!("warn")));
        assert_eq!(get(&m, "swap_used"), Some(json!((256.5 * 1024.0 * 1024.0) as u64)));
    }

    #[test]
    fn a_sample_carries_the_latest_memory_and_unknowns_are_absent() {
        let mut s = State::default();
        s.feed("I    us sy id   1m   5m   15m");
        s.feed("I    1 1 98 0 0 0");
        for l in [VM_HEADER, VM_COLS, VM_ROW] {
            s.feed(&format!("V {l}"));
        }
        let out = s.feed("I    20 10 70 0 0 0").unwrap();
        assert_eq!(get(&out, "mem_wired"), Some(json!(230000 * 4096)));
        assert_eq!(get(&out, "cores"), Some(json!([])));
        assert!(s.feed("garbage").is_none());
        let mut s = State::default();
        s.feed("I    us sy id");
        s.feed("I    1 1 98");
        let out = s.feed("I    2 1 97").unwrap();
        assert!(get(&out, "mem_used").is_none() && get(&out, "pressure").is_none());
        assert_eq!(dumps(&out), r#"{"cpu_user": 2.0, "cpu_system": 1.0, "cores": []}"#);
    }

    #[test]
    fn the_hosted_cpus_busy_share_since_the_last_reading_and_no_run_no_cores() {
        let d = std::env::temp_dir().join(format!("beringia-cores-{}", std::process::id()));
        std::fs::create_dir_all(d.join("beringia_host/parameters")).unwrap();
        std::fs::write(d.join("beringia_host/parameters/linux_cpu"), "1\n").unwrap();
        std::fs::write(d.join("beringia_host/parameters/ncpus"), "2\n").unwrap();
        let stat = d.join("stat");
        let write = |c1: &str, c2: &str| {
            std::fs::write(&stat, format!("cpu  9 9 9 9 9 9 9 9 0 0\ncpu0 5 0 5 90 0 0 0 0 0 0\ncpu1 {c1}\ncpu2 {c2}\ncpu3 1 0 1 98 0 0 0 0 0 0\nintr 1 2\n")).unwrap();
        };
        let mut c = Cores::new(0, &stat, &d);
        write("100 0 100 800 0 0 0 0 0 0", "0 0 0 1000 0 0 0 0 0 0");
        assert!(c.sample().is_empty(), "the first reading has nothing to compare with");
        // cpu1: +30 user +10 system +60 idle; cpu2: +5 irq +95 idle (iowait counts as idle)
        write("130 0 110 860 0 0 0 0 0 0", "0 0 0 1090 5 5 0 0 0 0");
        assert_eq!(c.sample(), vec![40.0, 5.0]);
        let mut c1 = Cores::new(1, &stat, &d);
        assert!(c1.sample().is_empty() && c1.sample().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
