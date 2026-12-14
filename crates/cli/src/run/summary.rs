// SPDX-License-Identifier: GPL-2.0-only
//! A run directory's summary, written at the end of every run (beringia experiment; was tools/debug/run-summary.py):
//! summary.json and summary.txt in the run directory, the text printed too.
//!
//! It collects the run's meta.txt; each screenshot (fb-<T>s.png and frames.tsv, a repeated shot a "=prev" line; an
//! older run's fb-*.png alone) with the share of pixels that are not near-black and the number of distinct colours (so
//! "did anything appear on screen" needs no eyes); kernel panics and Linux warnings in the saved dmesg files and the
//! watchdog's incidents; macOS's crash reports; launchd's exits by service; the unified log's size, top writers and
//! the messages that match the --grep patterns (regular expressions; one that does not compile is taken literally).
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde_json::{json, Map, Value};

/// Counts in the order each key was first seen, as Python's Counter keeps them.
#[derive(Default)]
struct Counter {
    keys: Vec<String>,
    n: HashMap<String, u64>,
}

impl Counter {
    fn add(&mut self, k: &str) {
        match self.n.get_mut(k) {
            Some(c) => *c += 1,
            None => {
                self.keys.push(k.to_string());
                self.n.insert(k.to_string(), 1);
            }
        }
    }

    fn in_order(&self) -> Vec<(String, u64)> {
        self.keys.iter().map(|k| (k.clone(), self.n[k])).collect()
    }

    /// The `top` most counted, the first seen first among equals.
    fn most_common(&self, top: usize) -> Vec<(String, u64)> {
        let mut all = self.in_order();
        all.sort_by_key(|a| std::cmp::Reverse(a.1));
        all.truncate(top);
        all
    }
}

fn pairs_json(p: &[(String, u64)]) -> Value {
    Value::Array(p.iter().map(|(k, n)| json!([k, n])).collect())
}

/// Python's repr of a list of (name, count) pairs, as the text has always shown them.
fn pairs_text(p: &[(String, u64)]) -> String {
    let items: Vec<String> = p.iter().map(|(k, n)| format!("('{k}', {n})")).collect();
    format!("[{}]", items.join(", "))
}

fn lossy(p: &Path) -> String {
    fs::read(p)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// The names in `dir` that start with `prefix` and end with `suffix`, sorted.
fn names(dir: &Path, prefix: &str, suffix: &str) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.starts_with(prefix) && n.ends_with(suffix) && n.len() >= prefix.len() + suffix.len())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// (share of sampled pixels that are not near-black, distinct colours) of a screenshot, every 4th row and column; the
/// alpha byte (the framebuffer's X) does not count. None when it cannot be read.
fn png_stats(path: &Path) -> Option<(f64, usize)> {
    let (w, h, rgba) = beringia_shots::png_read(path).ok()?;
    let (w, h) = (w as usize, h as usize);
    let (mut lit, mut total) = (0u64, 0u64);
    let mut colours = std::collections::HashSet::new();
    for y in (0..h).step_by(4) {
        for x in (0..w).step_by(4) {
            let o = (y * w + x) * 4;
            let (r, g, b) = (rgba[o], rgba[o + 1], rgba[o + 2]);
            total += 1;
            if r as u32 + g as u32 + b as u32 > 48 {
                lit += 1;
            }
            if colours.len() < 5000 {
                colours.insert((r, g, b));
            }
        }
    }
    let share = if total == 0 {
        0.0
    } else {
        (lit as f64 / total as f64 * 10000.0).round() / 10000.0
    };
    Some((share, colours.len()))
}

fn shot(file: &str, picture: Option<&str>, stats: Option<(f64, usize)>) -> Value {
    let mut m = Map::new();
    m.insert("file".into(), json!(file));
    if let Some(p) = picture {
        m.insert("picture".into(), json!(p));
    }
    match stats {
        Some((lit, colours)) => {
            m.insert("lit".into(), json!(lit));
            m.insert("colours".into(), json!(colours));
        }
        None => {
            m.insert("unreadable".into(), json!(true));
        }
    }
    Value::Object(m)
}

/// The run's screenshots in time order: frames.tsv's lines (a =prev line names its picture), or an older run's
/// fb-*.png by the number in their names.
fn screenshots(d: &Path) -> Vec<Value> {
    if d.join(beringia_shots::TSV).exists() {
        let rows = match beringia_shots::read_frames(d) {
            Ok((_, rows)) => rows,
            Err(e) => return vec![json!({"file": beringia_shots::TSV, "unreadable": e})],
        };
        let mut stats: HashMap<String, Option<(f64, usize)>> = HashMap::new();
        return rows
            .iter()
            .map(|r| {
                let s = *stats
                    .entry(r.file.clone())
                    .or_insert_with(|| png_stats(&d.join(&r.file)));
                if r.repeat {
                    shot(beringia_shots::PREV, Some(&r.file), s)
                } else {
                    shot(&r.file, None, s)
                }
            })
            .collect();
    }
    let mut files = names(d, "fb-", ".png");
    let number = |f: &str| {
        f.chars()
            .filter(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u64>()
            .unwrap_or(0)
    };
    files.sort_by_key(|f| number(f));
    files.iter().map(|f| shot(f, None, png_stats(&d.join(f)))).collect()
}

/// The unified log's entries, last time, top writers and each pattern's matches (the first 25 of each, so that one noisy
/// pattern does not crowd out the others).
fn unified_log(path: &Path, greps: &[String]) -> (Value, Vec<String>) {
    let pats: Vec<regex::Regex> = greps
        .iter()
        .map(|g| regex::Regex::new(g).unwrap_or_else(|_| regex::Regex::new(&regex::escape(g)).unwrap()))
        .collect();
    let mut per = vec![0u64; pats.len()];
    let (mut writers, mut matches, mut n, mut last) = (Counter::default(), Vec::new(), 0u64, String::new());
    if let Ok(f) = fs::File::open(path) {
        let gz = BufReader::new(flate2::read::GzDecoder::new(f));
        for line in gz.split(b'\n').map_while(Result::ok) {
            let Ok(r) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            n += 1;
            let text = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let process = text("process");
            let proc = process.rsplit('/').next().unwrap_or("").to_string();
            writers.add(&proc);
            let ts = text("timestamp");
            if ts > last {
                last = ts.clone();
            }
            let msg = text("message");
            for (i, p) in pats.iter().enumerate() {
                if per[i] < 25 && (p.is_match(&msg) || p.is_match(&proc)) {
                    per[i] += 1;
                    let pid = match r.get("pid") {
                        None | Some(Value::Null) => "None".to_string(),
                        Some(Value::String(s)) => s.clone(),
                        Some(v) => v.to_string(),
                    };
                    let when: String = ts.chars().skip(11).take(12).collect();
                    let said: String = msg.replace('\n', " | ").chars().take(300).collect();
                    matches.push(format!("{when} {proc}[{pid}] {said}"));
                    break;
                }
            }
        }
    }
    matches.sort();
    let per_grep: Map<String, Value> = greps.iter().zip(&per).map(|(g, c)| (g.clone(), json!(c))).collect();
    let v = json!({
        "entries": n,
        "last": last,
        "top_writers": pairs_json(&writers.most_common(10)),
        "matches_per_grep": per_grep,
    });
    (v, matches)
}

/// Summarizes run directory `d`: writes summary.json and summary.txt there and returns the text.
pub fn summarize(d: &Path, greps: &[String]) -> Result<String, String> {
    let mut meta: Vec<(String, String)> = Vec::new();
    for line in lossy(&d.join("meta.txt")).lines() {
        let (k, v) = line.split_once('=').unwrap_or((line, ""));
        match meta.iter_mut().find(|(key, _)| key == k) {
            Some(kv) => kv.1 = v.to_string(),
            None => meta.push((k.to_string(), v.to_string())),
        }
    }
    let get = |k: &str| meta.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
    let mut s_meta = Map::new();
    for k in [
        "run_id",
        "instance",
        "date",
        "boot_args",
        "disk",
        "golden",
        "fb",
        "note",
        "image_patch",
    ] {
        if let Some(v) = get(k) {
            s_meta.insert(k.into(), json!(v));
        }
    }
    let screens = screenshots(d);

    // XNU's lines carry the run's instance's prefix (docs/adr/0009-two-instances.md): the kernel log may also hold
    // another instance's run, whose panic is not this run's. Linux's own warnings are the machine's either way.
    let inst = get("instance")
        .and_then(|v| v.split_whitespace().next().map(str::to_string))
        .unwrap_or("0".into());
    let prefix = format!("beringia{}: ", if inst == "0" { "" } else { inst.as_str() });
    let mut kern = Counter::default();
    let mut panic = Vec::new();
    for f in names(d, "dmesg", ".txt") {
        for line in lossy(&d.join(&f)).lines() {
            for (key, pat) in [
                ("xnu_panic", "XNU PANIC"),
                ("linux_bug", "BUG:"),
                ("linux_oops", "Oops:"),
                ("linux_warning", "WARNING:"),
                ("rcu_stall", "rcu: INFO"),
                ("soft_lockup", "soft lockup"),
            ] {
                if line.contains(pat) && (key != "xnu_panic" || line.contains(&prefix)) {
                    kern.add(key);
                }
            }
            if line.contains("panic(cpu") && line.contains(&prefix) && panic.len() < 5 {
                let t: Vec<char> = line.trim().chars().collect();
                panic.push(t[t.len().saturating_sub(200)..].iter().collect::<String>());
            }
        }
    }
    let incidents = names(d, "incident-", ".txt");
    let logs = d.join("macos-logs");
    let crashes = names(&logs.join("DiagnosticReports"), "", ".ips");
    let exited =
        regex::Regex::new(r"\((?:system|user/\d+|gui/\d+|loginwindow/\d+)/([^ )\[]+)[^)]*\) <Notice>: exited ")
            .unwrap();
    let mut exits = Counter::default();
    for f in names(&logs.join("launchd"), "launchd.log", "") {
        for line in lossy(&logs.join("launchd").join(f)).lines() {
            if let Some(c) = exited.captures(line) {
                exits.add(&c[1]);
            }
        }
    }
    let exits = exits.most_common(15);

    let kernel: Map<String, Value> = kern.in_order().into_iter().map(|(k, n)| (k, json!(n))).collect();
    let mut s = json!({
        "run_dir": d.display().to_string(),
        "meta": s_meta,
        "screenshots": screens,
        "kernel": kernel,
        "panic": panic,
        "watchdog_incidents": incidents,
        "crash_reports": crashes,
        "launchd_exits": pairs_json(&exits),
    });
    let ul = logs.join("unifiedlog.jsonl.gz");
    let unified = ul.exists().then(|| unified_log(&ul, greps));
    if let Some((v, m)) = &unified {
        s["unified_log"] = v.clone();
        s["matches"] = json!(m);
    }
    let pretty = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
    fs::write(d.join("summary.json"), pretty + "\n").map_err(|e| format!("summary.json: {e}"))?;

    let mut out = vec![format!(
        "run {}  {}",
        get("run_id").unwrap_or("?".into()),
        get("note").unwrap_or_default()
    )];
    let shown: Vec<String> = s["screenshots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            let num = |k: &str| match &x[k] {
                Value::Null => "None".to_string(),
                Value::Number(n) if n.is_f64() => format!("{:?}", n.as_f64().unwrap()),
                v => v.to_string(),
            };
            let pic = x["picture"].as_str().map(|p| format!(" ({p})")).unwrap_or_default();
            format!(
                "{}{pic} lit={} colours={}",
                x["file"].as_str().unwrap_or(""),
                num("lit"),
                num("colours")
            )
        })
        .collect();
    out.push(format!("screenshots: {}", shown.join(", ")));
    let kern_text = if kern.keys.is_empty() {
        "clean".to_string()
    } else {
        let items: Vec<String> = kern.in_order().iter().map(|(k, n)| format!("'{k}': {n}")).collect();
        format!("{{{}}}", items.join(", "))
    };
    out.push(format!(
        "kernel: {kern_text}{}",
        if panic.is_empty() { "" } else { "; PANIC" }
    ));
    out.extend(panic.iter().map(|l| format!("  {l}")));
    if !incidents.is_empty() {
        let items: Vec<String> = incidents.iter().map(|i| format!("'{i}'")).collect();
        out.push(format!("watchdog incidents: [{}]", items.join(", ")));
    }
    let mut kinds = Counter::default();
    let dated = regex::Regex::new(r"-\d{4}-.*").unwrap();
    for c in &crashes {
        kinds.add(&dated.replace(c, ""));
    }
    let mut kinds = kinds.in_order();
    kinds.sort();
    out.push(format!("crash reports: {} {}", crashes.len(), pairs_text(&kinds)));
    out.push(format!("launchd exits: {}", pairs_text(&exits[..exits.len().min(8)])));
    if let Some((v, m)) = &unified {
        out.push(format!(
            "unified log: {} entries, last {}",
            v["entries"],
            v["last"].as_str().unwrap_or("")
        ));
        let top: Vec<(String, u64)> = v["top_writers"]
            .as_array()
            .unwrap()
            .iter()
            .take(6)
            .map(|p| (p[0].as_str().unwrap_or("").to_string(), p[1].as_u64().unwrap_or(0)))
            .collect();
        out.push(format!("  top writers: {}", pairs_text(&top)));
        out.extend(m.iter().map(|l| format!("  {l}")));
    }
    let text = out.join("\n") + "\n";
    fs::write(d.join("summary.txt"), &text).map_err(|e| format!("summary.txt: {e}"))?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    const W: u32 = 8;
    const H: u32 = 8;

    /// BGRA bytes whose 4 sampled pixels (every 4th row and column) are: `lit` of them bright, each another colour; the
    /// rest black.
    fn picture(lit: usize, alpha: u8) -> Vec<u8> {
        let mut px = [0, 0, 0, alpha].repeat((W * H) as usize);
        for (i, (x, y)) in [(0usize, 0usize), (4, 0), (0, 4), (4, 4)].iter().take(lit).enumerate() {
            let o = (y * W as usize + x) * 4;
            px[o..o + 3].copy_from_slice(&[50, 10 * i as u8, 200]);
        }
        px
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("beringia-summary-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn summary(d: &Path, greps: &[&str]) -> (Value, String) {
        let greps: Vec<String> = greps.iter().map(|g| g.to_string()).collect();
        let text = summarize(d, &greps).unwrap();
        assert_eq!(fs::read_to_string(d.join("summary.txt")).unwrap(), text);
        (
            serde_json::from_str(&fs::read_to_string(d.join("summary.json")).unwrap()).unwrap(),
            text,
        )
    }

    #[test]
    fn an_older_runs_screenshots_in_the_order_of_their_names_numbers() {
        let d = dir("old");
        for (t, lit) in [(120, 1), (60, 0), (180, 4)] {
            beringia_shots::png_write(&d.join(format!("fb-{t}s.png")), &picture(lit, 0), W, H, W * 4).unwrap();
        }
        let (j, _) = summary(&d, &[]);
        assert_eq!(
            j["screenshots"],
            json!([
                {"file": "fb-60s.png", "lit": 0.0, "colours": 1},
                {"file": "fb-120s.png", "lit": 0.25, "colours": 2},
                {"file": "fb-180s.png", "lit": 1.0, "colours": 4}
            ])
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn every_line_of_frames_tsv_is_a_screenshot() {
        let d = dir("series");
        let mut s = beringia_shots::Shots::open(&d, "epoch_ms").unwrap();
        for (t, lit) in [(60, 1), (120, 1), (180, 4)] {
            s.frame(1000 * t, &format!("fb-{t}s.png"), &picture(lit, 0), W, H, W * 4)
                .unwrap();
        }
        let (j, text) = summary(&d, &[]);
        assert_eq!(
            j["screenshots"],
            json!([
                {"file": "fb-60s.png", "lit": 0.25, "colours": 2},
                {"file": "=prev", "picture": "fb-60s.png", "lit": 0.25, "colours": 2},
                {"file": "fb-180s.png", "lit": 1.0, "colours": 4}
            ])
        );
        assert!(text.contains("=prev (fb-60s.png) lit=0.25 colours=2"), "{text}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn alpha_does_not_count() {
        let mut got = Vec::new();
        for alpha in [255, 0] {
            let d = dir(&format!("alpha{alpha}"));
            let mut s = beringia_shots::Shots::open(&d, "epoch_ms").unwrap();
            s.frame(1, "fb-60s.png", &picture(2, alpha), W, H, W * 4).unwrap();
            got.push(summary(&d, &[]).0["screenshots"].clone());
            let _ = fs::remove_dir_all(&d);
        }
        assert_eq!(got[0], json!([{"file": "fb-60s.png", "lit": 0.5, "colours": 3}]));
        assert_eq!(got[0], got[1]);
    }

    #[test]
    fn kernel_crashes_launchd_and_the_unified_log() {
        let d = dir("logs");
        fs::write(d.join("meta.txt"), "run_id=R1\ninstance=1\nnote=desktop\nother=x\n").unwrap();
        fs::write(
            d.join("dmesg-boot.txt"),
            "beringia1: XNU PANIC here\nberingia: XNU PANIC (the other instance's)\nWARNING: CPU: 1 PID: 2\n\
             beringia1: panic(cpu 0 caller 0x1): boom\n",
        )
        .unwrap();
        fs::write(d.join("incident-1.txt"), "").unwrap();
        let logs = d.join("macos-logs");
        fs::create_dir_all(logs.join("DiagnosticReports")).unwrap();
        fs::create_dir_all(logs.join("launchd")).unwrap();
        for c in [
            "WindowServer-2026-12-14-1.ips",
            "WindowServer-2026-12-14-2.ips",
            "Dock-2026-12-14-1.ips",
        ] {
            fs::write(logs.join("DiagnosticReports").join(c), "").unwrap();
        }
        fs::write(
            logs.join("launchd/launchd.log"),
            "t (system/com.apple.a [12]) <Notice>: exited due to exit(1)\nt (system/com.apple.a [13]) <Notice>: exited \
             due to exit(1)\nt (gui/501/com.apple.b) <Notice>: exited due to SIGKILL\n",
        )
        .unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(
            b"{\"process\":\"/usr/sbin/a\",\"timestamp\":\"2026-12-14 10:00:00.123456+0900\",\"message\":\"hello world\",\"pid\":5}\n\
              {\"process\":\"/b\",\"timestamp\":\"2026-12-14 10:00:01.000000+0900\",\"message\":\"x\\ny\",\"pid\":null}\nnot json\n",
        )
        .unwrap();
        fs::write(logs.join("unifiedlog.jsonl.gz"), gz.finish().unwrap()).unwrap();

        let (j, text) = summary(&d, &["hello", "b", "(unclosed"]);
        assert_eq!(j["meta"], json!({"run_id": "R1", "instance": "1", "note": "desktop"}));
        assert_eq!(j["kernel"], json!({"xnu_panic": 1, "linux_warning": 1}));
        assert_eq!(j["panic"], json!(["beringia1: panic(cpu 0 caller 0x1): boom"]));
        assert_eq!(j["watchdog_incidents"], json!(["incident-1.txt"]));
        assert_eq!(j["launchd_exits"], json!([["com.apple.a", 2], ["com.apple.b", 1]]));
        assert_eq!(j["unified_log"]["entries"], 2);
        assert_eq!(
            j["unified_log"]["matches_per_grep"],
            json!({"hello": 1, "b": 1, "(unclosed": 0})
        );
        assert_eq!(
            j["matches"],
            json!(["10:00:00.123 a[5] hello world", "10:00:01.000 b[None] x | y"])
        );
        assert!(text.starts_with("run R1  desktop\nscreenshots: \n"), "{text}");
        assert!(
            text.contains("kernel: {'xnu_panic': 1, 'linux_warning': 1}; PANIC\n  beringia1: panic(cpu"),
            "{text}"
        );
        assert!(text.contains("watchdog incidents: ['incident-1.txt']"), "{text}");
        assert!(
            text.contains("crash reports: 3 [('Dock', 1), ('WindowServer', 2)]"),
            "{text}"
        );
        assert!(
            text.contains("launchd exits: [('com.apple.a', 2), ('com.apple.b', 1)]"),
            "{text}"
        );
        assert!(
            text.contains("unified log: 2 entries, last 2026-12-14 10:00:01.000000+0900"),
            "{text}"
        );
        let _ = fs::remove_dir_all(&d);
    }
}
