// SPDX-License-Identifier: GPL-2.0-only
//! Several runs' display measurements side by side, as a Markdown table (`beringia perf summary RUN_DIR...`; was
//! tools/perf/summary.py, with the same arguments, output and exit status).
//!
//! Each run directory's perf/perf.jsonl (tools/perf/fbperf.c, through fbperf.sh) holds one JSON record per
//! measurement. The rows are the labels, in the order the runs first name them; when every label of a run starts
//! with the same PREFIX- (tools/perf/chrome-set.sh PREFIX), that prefix is dropped so that runs line up, otherwise
//! the full labels are kept. A label measured twice in one run shows the later record. The columns are the runs,
//! named by their directory's last component (`os.path.basename(os.path.normpath(dir))`). A cell is:
//!
//! - latency (`"mode": "latency"`): "median / p90 ms" of `latency_ms`, with " (N timed out)" when `timeouts` is
//!   true; "no change" when the median is null or missing;
//! - a rate with an estimate (`est_fps`): "est_fps/s (ups-fps)", else "ups/s (fps)"; either followed by ", CPUs B%"
//!   when `hosted_busy_mean_pct` is there and not null;
//! - empty when the run has no such label.
//!
//! With no argument it prints its use and exits 2. A missing or unreadable perf.jsonl, a line that is not JSON, a
//! record that is not an object or whose label is not a string, and a cell whose fields are missing or not numbers
//! are errors: "summary: MESSAGE" on stderr, exit 1, as the Python's traceback was (the table's earlier rows stay
//! printed). The JSON is read as serde_json reads it, which refuses the NaN and Infinity that Python's json took and
//! numbers past a double's range; fbperf writes neither (it writes null).
use std::io::Write;

use serde_json::{Map, Value};

const DOC: &str =
    "beringia perf summary: tools/perf's numbers from one or more run directories side by side, as a Markdown table.

    beringia perf summary RUN_DIR [RUN_DIR...]

Each run directory's perf/perf.jsonl (tools/perf/fbperf.sh) holds one record per measurement. Rows are the labels;
when every label of a run starts with the same PREFIX- (tools/perf/chrome-set.sh PREFIX), that prefix is dropped so
that runs line up, otherwise the full labels are kept (two prefixes in one run never collide). Columns are the runs. A
rate cell is \"estimated/s (updates-changed looks), hosted CPUs busy %\" (records older than the estimate:
\"updates/s (changed looks)\"); a latency cell is \"median / p90 ms\".";

/// A run's records by row name, in the order of their first record.
pub type Records = Vec<(String, Map<String, Value>)>;

/// A run directory's perf/perf.jsonl, keyed by label (its common prefix dropped).
pub fn load(run_dir: &str) -> Result<Records, String> {
    let path = join(&join(run_dir, "perf"), "perf.jsonl");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut records = Vec::new();
    for line in text.split_inclusive('\n') {
        let line = line.trim_matches(is_space);
        if line.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(line).map_err(|e| format!("{path}: {e}"))?;
        match v {
            Value::Object(m) => records.push(m),
            other => return Err(format!("{path}: a record is not an object: {other}")),
        }
    }
    let mut labels = Vec::new();
    for r in &records {
        match r.get("label") {
            None => labels.push(String::new()),
            Some(Value::String(s)) => labels.push(s.clone()),
            Some(other) => return Err(format!("{path}: a label is not a string: {other}")),
        }
    }
    let mut prefixes: Vec<&str> = labels
        .iter()
        .filter_map(|lb| lb.split_once('-').map(|(p, _)| p))
        .collect();
    prefixes.sort_unstable();
    prefixes.dedup();
    let strip = prefixes.len() == 1 && labels.iter().all(|lb| lb.contains('-'));
    let mut keyed: Records = Vec::new();
    for (r, lb) in records.into_iter().zip(labels) {
        let key = if strip {
            lb.split_once('-').unwrap().1.to_string()
        } else {
            lb
        };
        match keyed.iter_mut().find(|(k, _)| *k == key) {
            Some((_, slot)) => *slot = r,
            None => keyed.push((key, r)),
        }
    }
    Ok(keyed)
}

/// A record's cell.
pub fn cell(r: Option<&Map<String, Value>>) -> Result<String, String> {
    let Some(r) = r else { return Ok(String::new()) };
    if r.get("mode") == Some(&Value::String("latency".into())) {
        let d = match r.get("latency_ms") {
            None => return Ok("no change".into()),
            Some(Value::Object(d)) => d,
            Some(other) => return Err(format!("latency_ms is not an object: {other}")),
        };
        if matches!(d.get("median"), None | Some(Value::Null)) {
            return Ok("no change".into());
        }
        let t = match r.get("timeouts") {
            Some(v) if truthy(v) => format!(" ({} timed out)", int(v, "timeouts")?),
            _ => String::new(),
        };
        return Ok(format!(
            "{} / {} ms{t}",
            f(field(d, "median")?, 1, "median")?,
            f(field(d, "p90")?, 1, "p90")?
        ));
    }
    let b = match r.get("hosted_busy_mean_pct") {
        None | Some(Value::Null) => String::new(),
        Some(v) => format!(", CPUs {}%", f(v, 0, "hosted_busy_mean_pct")?),
    };
    if r.contains_key("est_fps") {
        let (est, ups, fps) = (field(r, "est_fps")?, field(r, "ups")?, field(r, "fps")?);
        return Ok(format!(
            "{}/s ({}-{}){b}",
            f(est, 1, "est_fps")?,
            f(ups, 1, "ups")?,
            f(fps, 1, "fps")?
        ));
    }
    let (ups, fps) = (field(r, "ups")?, field(r, "fps")?);
    Ok(format!("{}/s ({}){b}", f(ups, 1, "ups")?, f(fps, 1, "fps")?))
}

fn field<'a>(m: &'a Map<String, Value>, key: &str) -> Result<&'a Value, String> {
    m.get(key).ok_or_else(|| format!("no {key} in a record"))
}

/// Python's truth of a JSON value.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `%d` of a JSON value: an integer as it is, a float cut toward zero, a boolean as 0 or 1.
fn int(v: &Value, what: &str) -> Result<String, String> {
    match v {
        Value::Bool(b) => Ok(u8::from(*b).to_string()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        Value::Number(n) => Ok((n.as_f64().unwrap().trunc() as i128).to_string()),
        other => Err(format!("{what}: %d format: a real number is required, not {other}")),
    }
}

/// `%.<prec>f` of a JSON value: a number, or a boolean as 0 or 1.
fn f(v: &Value, prec: usize, what: &str) -> Result<String, String> {
    let x = match v {
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap(),
        other => return Err(format!("{what}: must be real number, not {other}")),
    };
    Ok(format!("{x:.prec$}"))
}

/// `str.isspace()`: Unicode's White_Space and the separators \x1c-\x1f.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// `os.path.join(dir, name)` for a relative name.
fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() || dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// `posixpath.normpath`.
fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".into();
    }
    let initial = if path.starts_with("//") && !path.starts_with("///") {
        2
    } else {
        usize::from(path.starts_with('/'))
    };
    let mut comps: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp != ".." || (initial == 0 && comps.is_empty()) || comps.last() == Some(&"..") {
            comps.push(comp);
        } else if !comps.is_empty() {
            comps.pop();
        }
    }
    let p = "/".repeat(initial) + &comps.join("/");
    if p.is_empty() {
        ".".into()
    } else {
        p
    }
}

/// A run directory's column name: `os.path.basename(os.path.normpath(dir))`.
pub fn run_name(dir: &str) -> String {
    let p = normpath(dir);
    p[p.rfind('/').map_or(0, |i| i + 1)..].to_string()
}

/// `beringia perf summary ARGS`; returns the exit status.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    if args.is_empty() {
        let _ = writeln!(out, "{DOC}");
        return 2;
    }
    let mut runs = Vec::new();
    for d in args {
        match load(d) {
            Ok(recs) => runs.push((run_name(d), recs)),
            Err(e) => {
                let _ = writeln!(err, "summary: {e}");
                return 1;
            }
        }
    }
    let mut names: Vec<&str> = Vec::new();
    for (_, recs) in &runs {
        for (n, _) in recs {
            if !names.contains(&n.as_str()) {
                names.push(n);
            }
        }
    }
    let heads: Vec<&str> = runs.iter().map(|(r, _)| r.as_str()).collect();
    let _ = writeln!(out, "| measurement | {} |", heads.join(" | "));
    let _ = writeln!(out, "|---|{}", "---|".repeat(runs.len()));
    for n in names {
        let mut cells = Vec::new();
        for (_, recs) in &runs {
            match cell(recs.iter().find(|(k, _)| k == n).map(|(_, r)| r)) {
                Ok(c) => cells.push(c),
                Err(e) => {
                    let _ = writeln!(err, "summary: {n}: {e}");
                    return 1;
                }
            }
        }
        let _ = writeln!(out, "| {n} | {} |", cells.join(" | "));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_names_as_python_gives_them() {
        for (dir, name) in [
            ("runs/a/", "a"),
            ("a/b/..", "a"),
            (".", "."),
            ("", "."),
            ("/", ""),
            ("//", ""),
            ("../x/./", "x"),
            ("..", ".."),
            ("/..", ""),
        ] {
            assert_eq!(run_name(dir), name, "{dir}");
        }
    }
}
