// SPDX-License-Identifier: GPL-2.0-only
//! `beringia debug stress-summary checks|timing OUT_DIR` (was tests/stress/summary.py): the stress test's numbers
//! (tests/stress/desktop-30min.sh), the checks that come from its round and monitor logs and the timing of every kind
//! of step.
//!
//! ```text
//! checks OUT_DIR   one "CHECK PASS|FAIL DETAIL" line per check, read by desktop-30min.sh
//! timing OUT_DIR   the timing tables (seconds per step and per round, the monitor's samples)
//! ```
//!
//! OUT_DIR is <run dir>/stress, with steps.tsv (round, step, status, seconds, summary) and monitor.log (one line of
//! key=value words per sample). The checks and their limits:
//!
//! ```text
//! steps-ok              no step hung (ran into its timeout) and at most 5% of the steps failed
//! xnu-stayed-up         every sample saw XNU's state "running" and no "XNU PANIC" in Linux's log
//! ssh-kept-answering    a new ssh connection never failed twice in a row (a minute or more without ssh)
//! screen-kept-changing  the framebuffer never stayed the same for three samples in a row (three minutes or more)
//! linux-log-quiet       no BUG, Oops, WARNING or stall in Linux's log at any sample
//! vm-never-reset        the watchdog's marker named this run at every sample, and it recorded no incident
//! ```
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use beringia_perf::py::{self, Int};

/// A line of steps.tsv: round, step, status, seconds, summary.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub round: i128,
    pub name: String,
    pub status: String,
    pub seconds: f64,
    pub summary: String,
}

/// A monitor sample: its key=value words (a later key over an earlier one), in their order.
pub type Sample = Vec<(String, String)>;

fn get<'a>(m: &'a Sample, k: &str) -> Option<&'a str> {
    m.iter().rev().find(|(key, _)| key == k).map(|(_, v)| v.as_str())
}

/// A file's text as the script read it: strict UTF-8, universal newlines.
fn read(path: &str) -> Result<String, String> {
    let data = std::fs::read(path).map_err(|e| py::os_error(&e, path))?;
    Ok(py::newlines(py::utf8(&data)?))
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() || dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// steps.tsv's lines after its header; a line whose round or seconds is not a number is left out.
pub fn steps(out: &str) -> Result<Vec<Step>, String> {
    let text = read(&join(out, "steps.tsv"))?;
    let mut rows = Vec::new();
    for line in py::lines_keep(&text).into_iter().skip(1) {
        let p: Vec<&str> = line.trim_end_matches('\n').split('\t').collect();
        if p.len() < 4 {
            continue;
        }
        if let (Int::Ok(round), Some(seconds)) = (py::parse_int(p[0], false), py::parse_float(p[3])) {
            rows.push(Step {
                round,
                name: p[1].to_string(),
                status: p[2].to_string(),
                seconds,
                summary: p.get(4).unwrap_or(&"").to_string(),
            });
        }
    }
    Ok(rows)
}

/// monitor.log's samples; none when it is not there.
pub fn monitor(out: &str) -> Result<Vec<Sample>, String> {
    let path = join(out, "monitor.log");
    if !Path::new(&path).exists() {
        return Ok(Vec::new());
    }
    let text = read(&path)?;
    Ok(py::lines_keep(&text)
        .into_iter()
        .map(|line| {
            py::split_ws(line)
                .into_iter()
                .filter_map(|w| w.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
                .collect()
        })
        .collect())
}

/// The value at fraction `q` of the sorted values (0 for none).
fn pct(values: &[f64], q: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let v = py::sorted_f(values.to_vec());
    v[(v.len() - 1).min((q * v.len() as f64) as usize)]
}

/// statistics.median.
fn median(values: &[f64]) -> f64 {
    let v = py::sorted_f(values.to_vec());
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// statistics.mean: the sum's exact value divided by the count, rounded once (as Python's exact fractions give it,
/// but for sums whose remainder a double cannot hold).
fn mean(values: &[f64]) -> f64 {
    let n = values.len() as f64;
    if values.iter().any(|v| !v.is_finite()) {
        return values.iter().sum::<f64>() / n;
    }
    // Shewchuk's exact partials, as math.fsum: their sum is the exact sum
    let mut partials: Vec<f64> = Vec::new();
    for &x in values {
        let mut x = x;
        let mut i = 0;
        for j in 0..partials.len() {
            let mut y = partials[j];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let hi = x + y;
            let lo = y - (hi - x);
            if lo != 0.0 {
                partials[i] = lo;
                i += 1;
            }
            x = hi;
        }
        partials.truncate(i);
        partials.push(x);
    }
    // the exact sum as hi + lo, the largest partials first
    let (mut hi, mut lo) = (0.0f64, 0.0f64);
    for &p in partials.iter().rev() {
        let s = hi + p;
        let bp = s - hi;
        lo += (hi - (s - bp)) + (p - bp);
        hi = s;
    }
    // (hi + lo) / n: the quotient of hi, then what it leaves (exact, by fma) and lo divided in
    let q = hi / n;
    let rem = (-q).mul_add(n, hi);
    q + (rem + lo) / n
}

/// The longest run of trues.
fn longest(flags: &[bool]) -> usize {
    let (mut best, mut run) = (0, 0);
    for &f in flags {
        run = if f { run + 1 } else { 0 };
        best = best.max(run);
    }
    best
}

fn int_of(s: &str) -> Result<i128, String> {
    match py::parse_int(s, false) {
        Int::Ok(v) => Ok(v),
        Int::TooBig => Ok(i128::MAX),
        Int::Invalid => Err(format!("invalid literal for int() with base 10: {}", py::repr_str(s))),
    }
}

fn float_of(s: &str) -> Result<f64, String> {
    py::parse_float(s).ok_or_else(|| format!("could not convert string to float: {}", py::repr_str(s)))
}

fn none_or(v: Option<&str>) -> &str {
    v.unwrap_or("None")
}

/// The checks: (name, passed, detail).
pub fn checks(out: &str) -> Result<Vec<(&'static str, bool, String)>, String> {
    let rows: Vec<Step> = steps(out)?.into_iter().filter(|r| r.name != "round").collect();
    let mon = monitor(out)?;
    let mut res = Vec::new();
    let hung: Vec<&Step> = rows.iter().filter(|r| r.status == "timeout").collect();
    let bad: Vec<&Step> = rows.iter().filter(|r| r.status != "ok").collect();
    // Counter.most_common: by count, ties in the order first seen
    let mut byname: Vec<(&str, usize)> = Vec::new();
    for r in &bad {
        match byname.iter_mut().find(|(n, _)| *n == r.name) {
            Some(e) => e.1 += 1,
            None => byname.push((&r.name, 1)),
        }
    }
    byname.sort_by_key(|b| std::cmp::Reverse(b.1));
    let rounds: std::collections::HashSet<i128> = rows.iter().map(|r| r.round).collect();
    let mut detail = format!("{} steps in {} rounds, {} failed", rows.len(), rounds.len(), bad.len());
    if !bad.is_empty() {
        let names: Vec<String> = byname.iter().take(8).map(|(n, c)| format!("{n} x{c}")).collect();
        detail.push_str(&format!(": {}", names.join(", ")));
    }
    let ok = !rows.is_empty() && hung.is_empty() && bad.len() as f64 <= 0.05 * rows.len() as f64;
    if !hung.is_empty() {
        let h: Vec<String> = hung
            .iter()
            .take(4)
            .map(|r| format!("{} (round {})", r.name, r.round))
            .collect();
        detail.push_str(&format!("; hung: {}", h.join(", ")));
    }
    res.push(("steps-ok", ok, detail));
    if mon.is_empty() {
        res.push(("xnu-stayed-up", false, "no monitor samples".to_string()));
        return Ok(res);
    }
    let notrun: Vec<&Sample> = mon.iter().filter(|m| get(m, "state") != Some("running")).collect();
    let mut panics = i128::MIN;
    for m in &mon {
        panics = panics.max(int_of(get(m, "panic").unwrap_or("0"))?);
    }
    let first = notrun.first().map_or(String::new(), |m| {
        format!(" (first at {} s: {})", none_or(get(m, "t")), none_or(get(m, "state")))
    });
    res.push((
        "xnu-stayed-up",
        notrun.is_empty() && panics == 0,
        format!(
            "{} samples, {} not running{first}, {panics} panic lines",
            mon.len(),
            notrun.len()
        ),
    ));
    let probes: Vec<&str> = mon.iter().filter_map(|m| get(m, "ssh")).collect();
    let mut lat = Vec::new();
    for p in probes.iter().filter(|p| **p != "fail") {
        lat.push(float_of(p)?);
    }
    let fails: Vec<bool> = probes.iter().map(|p| *p == "fail").collect();
    let run = longest(&fails);
    let (med, max) = if lat.is_empty() {
        (0.0, 0.0)
    } else {
        (median(&lat), py::max_f(lat.iter().copied()).unwrap())
    };
    res.push((
        "ssh-kept-answering",
        !probes.is_empty() && run < 2,
        format!(
            "{} new connections, {} failed (at most {run} in a row); {} s median, {} s max",
            probes.len(),
            fails.iter().filter(|f| **f).count(),
            py::fixed(med, 2),
            py::fixed(max, 2)
        ),
    ));
    let shots: Vec<&str> = mon
        .iter()
        .filter_map(|m| get(m, "fb"))
        .filter(|s| *s != "first")
        .collect();
    // a grab that keeps failing is not a screen that keeps changing: counted as unchanged, so three in a row fail
    let same: Vec<bool> = shots.iter().map(|s| *s == "same" || *s == "no-grab").collect();
    let mut frac = Vec::new();
    for s in shots.iter().filter(|s| s.starts_with("changed:")) {
        frac.push(float_of(s.split_once(':').unwrap().1)?);
    }
    let run = longest(&same);
    res.push((
        "screen-kept-changing",
        !shots.is_empty() && run < 3,
        format!(
            "{} minute-apart comparisons, {} unchanged (at most {run} in a row); median {} of the screen changed",
            shots.len(),
            same.iter().filter(|f| **f).count(),
            py::fixed(if frac.is_empty() { 0.0 } else { median(&frac) }, 3)
        ),
    ));
    let lb: Vec<&Sample> = mon
        .iter()
        .filter(|m| get(m, "linux-bad").unwrap_or("0") != "0")
        .collect();
    res.push((
        "linux-log-quiet",
        lb.is_empty(),
        match lb.first() {
            None => "no BUG/Oops/WARNING/stall at any sample".to_string(),
            Some(m) => format!(
                "{} lines at {} s (dmesg-bad.txt)",
                none_or(get(m, "linux-bad")),
                none_or(get(m, "t"))
            ),
        },
    ));
    let unarmed = mon.iter().filter(|m| get(m, "armed") != Some("yes")).count();
    let mut inc = i128::MIN;
    for m in &mon {
        inc = inc.max(int_of(get(m, "incidents").unwrap_or("0"))?);
    }
    let fine = unarmed == 0 && inc == 0;
    res.push((
        "vm-never-reset",
        fine,
        if fine {
            "armed at every sample, no watchdog incident".to_string()
        } else {
            format!("{unarmed} samples not armed, {inc} incident files")
        },
    ));
    Ok(res)
}

/// The timing tables' lines.
pub fn timing(out: &str) -> Result<Vec<String>, String> {
    let rows = steps(out)?;
    let mon = monitor(out)?;
    let mut lines = vec![
        "step timing (seconds)".to_string(),
        format!(
            "  {:<26} {:>5} {:>5} {:>7} {:>7} {:>7} {:>7}",
            "step", "runs", "fail", "median", "p90", "max", "total"
        ),
    ];
    let mut groups: Vec<(&str, Vec<&Step>)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for r in &rows {
        match at.get(r.name.as_str()) {
            Some(&i) => groups[i].1.push(r),
            None => {
                at.insert(&r.name, groups.len());
                groups.push((&r.name, vec![r]));
            }
        }
    }
    // the steps by name, the rounds last
    groups.sort_by(|a, b| (a.0 == "round", a.0).cmp(&(b.0 == "round", b.0)));
    for (name, g) in &groups {
        let t: Vec<f64> = g.iter().map(|r| r.seconds).collect();
        let w = |x: f64, p: usize| format!("{:>7}", py::fixed(x, p));
        lines.push(format!(
            "  {name:<26} {:>5} {:>5} {} {} {} {}",
            g.len(),
            g.iter().filter(|r| r.status != "ok").count(),
            w(median(&t), 1),
            w(pct(&t, 0.9), 1),
            w(py::max_f(t.iter().copied()).unwrap(), 1),
            w(py::fsum(t.iter().copied()).unwrap(), 0)
        ));
    }
    if !mon.is_empty() {
        let mut busy = Vec::new();
        for m in &mon {
            if let Some(v) = get(m, "busy-mean").filter(|v| !v.is_empty()) {
                busy.push(float_of(v)?);
            }
        }
        lines.push(format!(
            "monitor: {} samples over {} s; hosted CPUs busy {}% mean (p10 {}%, p90 {}%)",
            mon.len(),
            get(mon.last().unwrap(), "t").unwrap_or("?"),
            py::fixed(if busy.is_empty() { 0.0 } else { mean(&busy) }, 0),
            py::fixed(pct(&busy, 0.1), 0),
            py::fixed(pct(&busy, 0.9), 0)
        ));
    }
    Ok(lines)
}

/// `beringia debug stress-summary checks|timing OUT_DIR`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let (mode, dir) = match args {
        [m, d] if m == "checks" || m == "timing" => (m.as_str(), d.as_str()),
        _ => {
            let _ = writeln!(err, "usage: beringia debug stress-summary checks|timing OUT_DIR");
            return 1;
        }
    };
    let r = if mode == "checks" {
        checks(dir).map(|res| {
            res.into_iter()
                .map(|(name, ok, detail)| format!("{name} {} {detail}", if ok { "PASS" } else { "FAIL" }))
                .collect::<Vec<_>>()
        })
    } else {
        timing(dir)
    };
    match r {
        Ok(lines) => {
            for l in lines {
                let _ = writeln!(out, "{l}");
            }
            0
        }
        Err(e) => {
            let _ = writeln!(err, "stress-summary: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Out(std::path::PathBuf);

    impl Out {
        fn new(name: &str, steps: &str, monitor: Option<&str>) -> Out {
            let d = std::env::temp_dir().join(format!("beringia-stress-summary-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("steps.tsv"), steps).unwrap();
            if let Some(m) = monitor {
                std::fs::write(d.join("monitor.log"), m).unwrap();
            }
            Out(d)
        }

        fn run(&self, mode: &str) -> (i32, String, String) {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let args = [mode.to_string(), self.0.to_string_lossy().into_owned()];
            let code = main(&args, &mut out, &mut err);
            (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
        }
    }

    impl Drop for Out {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const HEAD: &str = "round\tstep\tstatus\tseconds\tsummary\n";

    fn verdicts(o: &Out) -> Vec<(String, String)> {
        let (code, out, err) = o.run("checks");
        assert_eq!((code, err.as_str()), (0, ""));
        out.lines()
            .map(|l| {
                let mut w = l.splitn(3, ' ');
                (w.next().unwrap().to_string(), w.next().unwrap().to_string())
            })
            .collect()
    }

    /// Was tests/tools/test_stress_screen.py's test_summary_takes_them: the screen samples fbcheck gives (a first,
    /// then two changed) pass screen-kept-changing.
    #[test]
    fn the_screen_samples_pass() {
        let monitor: String = ["first", "changed:1.000", "changed:1.000"]
            .iter()
            .enumerate()
            .map(|(i, fb)| format!("t={} state=running panic=0 fb={fb} armed=yes incidents=0\n", 60 * i))
            .collect();
        let o = Out::new("screen", &format!("{HEAD}1\tsample\tok\t1.0\tx\n"), Some(&monitor));
        let v = verdicts(&o);
        assert!(v.contains(&("screen-kept-changing".into(), "PASS".into())), "{v:?}");
    }

    #[test]
    fn three_unchanged_or_failed_grabs_in_a_row_fail_the_screen() {
        let monitor: String = ["first", "same", "no-grab", "same", "changed:0.5"]
            .iter()
            .enumerate()
            .map(|(i, fb)| format!("t={} state=running panic=0 fb={fb}\n", 60 * i))
            .collect();
        let o = Out::new("screen-same", &format!("{HEAD}1\tsample\tok\t1.0\tx\n"), Some(&monitor));
        let (_, out, _) = o.run("checks");
        let line = out.lines().find(|l| l.starts_with("screen-kept-changing ")).unwrap();
        assert_eq!(
            line,
            "screen-kept-changing FAIL 4 minute-apart comparisons, 3 unchanged (at most 3 in a row); median 0.500 \
             of the screen changed"
        );
    }

    #[test]
    fn every_check_in_its_order_with_its_detail() {
        let steps = format!(
            "{HEAD}1\tboot\tok\t30.5\t\n1\tlogin\tfail\t4\t\n1\tround\tok\t40\t\n2\tlogin\ttimeout\t9\t\n2\tsafari\tok\t3\t\n"
        );
        let monitor = "t=0 state=running panic=0 ssh=0.5 fb=first linux-bad=0 armed=yes incidents=0 busy-mean=40\n\
                       t=60 state=stopped panic=1 ssh=fail fb=changed:0.25 linux-bad=2 armed=no incidents=1 busy-mean=50\n";
        let o = Out::new("all", &steps, Some(monitor));
        let (code, out, _) = o.run("checks");
        assert_eq!(code, 0);
        let names: Vec<&str> = out.lines().map(|l| l.split(' ').next().unwrap()).collect();
        assert_eq!(
            names,
            [
                "steps-ok",
                "xnu-stayed-up",
                "ssh-kept-answering",
                "screen-kept-changing",
                "linux-log-quiet",
                "vm-never-reset"
            ]
        );
        assert_eq!(
            out.lines().collect::<Vec<_>>(),
            [
                "steps-ok FAIL 4 steps in 2 rounds, 2 failed: login x2; hung: login (round 2)",
                "xnu-stayed-up FAIL 2 samples, 1 not running (first at 60 s: stopped), 1 panic lines",
                "ssh-kept-answering PASS 2 new connections, 1 failed (at most 1 in a row); 0.50 s median, 0.50 s max",
                "screen-kept-changing PASS 1 minute-apart comparisons, 0 unchanged (at most 0 in a row); median 0.250 of \
                 the screen changed",
                "linux-log-quiet FAIL 2 lines at 60 s (dmesg-bad.txt)",
                "vm-never-reset FAIL 1 samples not armed, 1 incident files",
            ]
        );
    }

    #[test]
    fn no_monitor_log_is_no_samples() {
        let o = Out::new("nomon", &format!("{HEAD}1\ta\tok\t1\t\n"), None);
        let v = verdicts(&o);
        assert_eq!(v[0], ("steps-ok".into(), "PASS".into()));
        assert_eq!(v[1], ("xnu-stayed-up".into(), "FAIL".into()));
    }

    #[test]
    fn timing_tables_by_step_rounds_last() {
        let steps = format!(
            "{HEAD}1\tround\tok\t40\t\n1\tlogin\tok\t4.25\t\n2\tlogin\tok\t3.75\t\n2\tround\tok\t20\t\n1\tboot\tfail\t30.5\t\n"
        );
        let o = Out::new("timing", &steps, Some("t=0 busy-mean=40\nt=120 busy-mean=60\n"));
        let (code, out, err) = o.run("timing");
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(
            out,
            "step timing (seconds)\n  step                        runs  fail  median     p90     max   total\n  \
             boot                           1     1    30.5    30.5    30.5      30\n  login                          2     \
             0     4.0     4.2     4.2       8\n  round                          2     0    30.0    40.0    40.0      60\n\
             monitor: 2 samples over 120 s; hosted CPUs busy 50% mean (p10 40%, p90 60%)\n"
        );
    }

    #[test]
    fn python_errors_in_python_words() {
        let o = Out::new("bad", &format!("{HEAD}1\ta\tok\t1\t\n"), Some("t=0 panic=x\n"));
        assert_eq!(
            o.run("checks"),
            (
                1,
                String::new(),
                "stress-summary: invalid literal for int() with base 10: 'x'\n".into()
            )
        );
        let none = Out::new("missing", "", None);
        std::fs::remove_file(none.0.join("steps.tsv")).unwrap();
        let (code, _, err) = none.run("timing");
        assert_eq!(code, 1);
        assert!(
            err.starts_with("stress-summary: [Errno 2] No such file or directory: '"),
            "{err}"
        );
        assert!(err.ends_with("/steps.tsv'\n"), "{err}");
    }

    #[test]
    fn usage() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(main(&["sums".into(), "x".into()], &mut out, &mut err), 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "usage: beringia debug stress-summary checks|timing OUT_DIR\n"
        );
    }

    #[test]
    fn medians_percentiles_and_means_as_python_has_them() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), 2.5);
        assert_eq!(mean(&[0.1, 0.2, 0.3]), 0.2);
        assert_eq!(mean(&[1e16, 1.0, -1e16]), 1.0 / 3.0);
        assert_eq!(longest(&[true, true, false, true, true, true, false]), 3);
        assert_eq!(longest(&[]), 0);
    }
}
