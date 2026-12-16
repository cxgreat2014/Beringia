// SPDX-License-Identifier: GPL-2.0-only
//! Crash and throttle counts per launchd service from a decoded unified log (`beringia check logcheck [--lookups
//! MACH-SERVICE] UNIFIEDLOG.jsonl.gz [SERVICE-SUBSTRING...]`; was tests/e2e/logcheck.py, with the same arguments,
//! output and exit status). The log is beringia debug harvest's unifiedlog.jsonl.gz. launchd logs a service's exit
//! with the service as the entry's subsystem, e.g. "gui/501/com.apple.iconservices.iconservicesagent [1094]" and
//! "exited due to SIGSEGV | sent by exc handler[1094] ...".
//!
//! A service launchd itself ends during the system's shutdown is not a crash and is not counted. It prints
//! "crashes LABEL N" and "throttled LABEL N" lines, most first (twelve at most each), then "watched SUBSTRING crashes N
//! throttled N" for each SERVICE-SUBSTRING given (matched without regard to case). Exit status 1 if any watched
//! service crashed or was throttled, or never appears in launchd's log at all (a name that matches nothing would
//! otherwise pass). With --lookups, also launchd's "failed lookup: name = MACH-SERVICE, requestor = NAME[PID]"
//! entries: a "lookups NAME N" line per requestor, most first, then "lookups-total MACH-SERVICE N" (information; the
//! exit status does not change). A process that retries a missing service without pause makes hundreds of thousands
//! of them (run 20261201-054038: ContextStoreAgent and tipsd, com.apple.server.bluetooth.general.xpc). One pass over
//! the log. A log that cannot be read exits 1 with `logcheck: <message>`.
use std::collections::HashMap;
use std::io::Write;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::gz::GzLines;
use crate::py;

const USAGE: &str =
    "usage: beringia check logcheck [--lookups MACH-SERVICE] UNIFIEDLOG.jsonl.gz [SERVICE-SUBSTRING...]";

// a subsystem's trailing " [PID]"; \s as Python's
static PID_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s\x1c-\x1f]*\[\d+\]\z").unwrap());

/// collections.Counter as these counts used it: by first count, and most_common's order (most first, ties in that
/// order).
#[derive(Default)]
pub struct Counter {
    index: HashMap<String, usize>,
    items: Vec<(String, u64)>,
}

impl Counter {
    pub fn add(&mut self, key: &str) {
        match self.index.get(key) {
            Some(&i) => self.items[i].1 += 1,
            None => {
                self.index.insert(key.to_string(), self.items.len());
                self.items.push((key.to_string(), 1));
            }
        }
    }

    pub fn most_common(&self, n: usize) -> Vec<(&str, u64)> {
        let mut v: Vec<(&str, u64)> = self.items.iter().map(|(k, c)| (k.as_str(), *c)).collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.1));
        v.truncate(n);
        v
    }

    pub fn items(&self) -> impl Iterator<Item = (&str, u64)> {
        self.items.iter().map(|(k, c)| (k.as_str(), *c))
    }

    pub fn total(&self) -> u64 {
        self.items.iter().map(|i| i.1).sum()
    }
}

/// Python's type name of a JSON value.
pub fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// `repr()` of a JSON value as json.loads made it.
fn repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => py::float_repr(f),
            _ => n.to_string(),
        },
        Value::String(s) => py::repr_str(s),
        Value::Array(a) => format!("[{}]", a.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", py::repr_str(k), repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `str()` of a JSON value.
pub fn str_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        v => repr(v),
    }
}

/// Python's truth of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `e.get(key)` of a parsed line, or Python's AttributeError for a line that is not an object.
pub fn get<'a>(e: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
    match e {
        Value::Object(o) => Ok(o.get(key)),
        v => Err(format!("'{}' object has no attribute 'get'", type_name(v))),
    }
}

/// The service's label: the subsystem without its " [PID]", the last part of its launchd domain path.
pub fn label(subsystem: Option<&Value>) -> Result<String, String> {
    let s = match subsystem {
        Some(v) if truthy(v) => match v {
            Value::String(s) => s.as_str(),
            v => return Err(format!("expected string or bytes-like object, got '{}'", type_name(v))),
        },
        _ => "",
    };
    // `$` also matches before a final newline
    let (body, nl) = match s.strip_suffix('\n') {
        Some(b) => (b, "\n"),
        None => (s, ""),
    };
    let s = match PID_RE.find(body) {
        Some(m) => format!("{}{nl}", &body[..m.start()]),
        None => s.to_string(),
    };
    Ok(match s.rsplit_once('/') {
        Some((_, last)) => last.to_string(),
        None => s,
    })
}

struct Counts {
    crashes: Counter,
    throttled: Counter,
    lookups: Counter,
    seen: Vec<String>,
}

fn count(path: &str, lookup: Option<&str>, watched: &[String]) -> Result<Counts, String> {
    let mut c = Counts {
        crashes: Counter::default(),
        throttled: Counter::default(),
        lookups: Counter::default(),
        seen: Vec::new(),
    };
    let marker = lookup.map(|l| format!("failed lookup: name = {l}, requestor = "));
    let marker_re = marker
        .as_ref()
        .map(|m| Regex::new(&format!(r"{}([^,\[\]]*)", regex::escape(m))).unwrap());
    let mut lines = GzLines::open(path).map_err(|e| e.message)?;
    while let Some(line) = lines.next_line().map_err(|e| e.message)? {
        if line.contains("\"process\":") && line.contains("launchd") {
            let low = line.to_lowercase();
            for w in watched {
                if low.contains(w.as_str()) && !c.seen.contains(w) {
                    c.seen.push(w.clone());
                }
            }
        }
        if let (Some(m), Some(re)) = (&marker, &marker_re) {
            if line.contains(m.as_str()) {
                let who = re.captures(&line).map_or("?".to_string(), |c| c[1].to_string());
                c.lookups.add(&who);
                continue;
            }
        }
        if !line.contains("\"exited due to SIG") && !line.contains("Pushing respawn out") {
            continue;
        }
        let Ok(e) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let process = get(&e, "process")?.map_or(String::new(), str_of);
        if !process.ends_with("launchd") {
            continue;
        }
        let msg = get(&e, "message")?.map_or(String::new(), str_of);
        let lab = label(get(&e, "subsystem")?)?;
        // launchd ends what still runs when the system shuts down ("exited due to SIGKILL | sent by launchd[1]
        // during system shutdown"): hundreds of services in a log that reaches the shutdown (408 in run
        // 20261209-080428), none of them a crash
        if msg.starts_with("exited due to SIG") && !msg.contains("during system shutdown") {
            c.crashes.add(&lab);
        } else if msg.contains("Pushing respawn out") {
            c.throttled.add(&lab);
        }
    }
    Ok(c)
}

/// `beringia check logcheck [--lookups MACH-SERVICE] UNIFIEDLOG.jsonl.gz [SERVICE-SUBSTRING...]`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let mut args = args;
    let mut lookup = None;
    if args.len() >= 2 && args[0] == "--lookups" {
        lookup = Some(args[1].as_str());
        args = &args[2..];
    }
    if args.is_empty() {
        let _ = writeln!(err, "{USAGE}");
        return 1;
    }
    let lookup = lookup.filter(|l| !l.is_empty());
    let watched: Vec<String> = args[1..].iter().map(|w| w.to_lowercase()).collect();
    let c = match count(&args[0], lookup, &watched) {
        Ok(c) => c,
        Err(e) => {
            let _ = writeln!(err, "logcheck: {e}");
            return 1;
        }
    };
    for (name, counter) in [("crashes", &c.crashes), ("throttled", &c.throttled)] {
        for (lab, n) in counter.most_common(12) {
            let _ = writeln!(out, "{name} {lab} {n}");
        }
    }
    if let Some(l) = lookup {
        for (who, n) in c.lookups.most_common(12) {
            let _ = writeln!(out, "lookups {who} {n}");
        }
        let _ = writeln!(out, "lookups-total {l} {}", c.lookups.total());
    }
    let mut bad = false;
    for want in &watched {
        let sum = |counter: &Counter| -> u64 {
            counter
                .items()
                .filter(|(lab, _)| lab.to_lowercase().contains(want.as_str()))
                .map(|(_, n)| n)
                .sum()
        };
        let (crashed, throttled) = (sum(&c.crashes), sum(&c.throttled));
        let seen = c.seen.contains(want);
        if seen {
            let _ = writeln!(out, "watched {want} crashes {crashed} throttled {throttled}");
        } else {
            let _ = writeln!(out, "watched {want} not-seen (no launchd entry names it)");
        }
        bad |= crashed > 0 || throttled > 0 || !seen;
    }
    i32::from(bad)
}
