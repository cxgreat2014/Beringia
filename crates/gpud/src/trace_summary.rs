// SPDX-License-Identifier: GPL-2.0-or-later
//! A summary of one trace crate::trace writes (BERINGIA_GPUD_TRACE, DIR/ringN-PID.trace; was
//! crates/gpud/scripts/trace-summary.py): `beringia debug trace-summary TRACE [--passes]`.
//!
//! - Activity: command buffers committed, passes, draws and bytes of replace_region in each 10 s of the process's life.
//! - Textures: each one made (size, format, usage), how it got its content on this device (replace_region, a pass that
//!   rendered into it, a blit), and how often it was sampled. A texture sampled before anything wrote it on this device
//!   is listed: it reads zeros here, whatever the guest's surface holds.
//! - With --passes, every render pass: its attachments and load actions, the pipelines it set (their fragment
//!   functions) and the textures it sampled.
//!
//! A line is "MS EVENT REST" (MS whole or with a fraction, EVENT a word); other lines are not read. An event that lacks
//! the words it needs stops the summary (as an IndexError stopped the script), in Python's words.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;

/// `str.split()`.
fn words(s: &str) -> Vec<&str> {
    s.split(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
        .filter(|w| !w.is_empty())
        .collect()
}

/// A trace line taken apart as `^(\d+(?:\.\d+)?) (\w+) ?(.*)$` takes it: (time, event, rest).
fn parse(line: &str) -> Option<(&str, &str, &str)> {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let mut i = digits(line);
    if i == 0 {
        return None;
    }
    if line[i..].starts_with('.') {
        let k = digits(&line[i + 1..]);
        if k > 0 {
            i += 1 + k;
        }
    }
    let t = &line[..i];
    let rest = line[i..].strip_prefix(' ')?;
    let ev_len: usize = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum();
    if ev_len == 0 {
        return None;
    }
    let (ev, rest) = rest.split_at(ev_len);
    Some((t, ev, rest.strip_prefix(' ').unwrap_or(rest)))
}

/// Python's `x // y` of floats.
fn floordiv(x: f64, y: f64) -> f64 {
    let m = x % y;
    let mut div = (x - m) / y;
    if m != 0.0 && ((y < 0.0) != (m < 0.0)) {
        div -= 1.0;
    }
    if div != 0.0 {
        let f = div.floor();
        if div - f > 0.5 {
            f + 1.0
        } else {
            f
        }
    } else {
        0.0f64.copysign(x / y)
    }
}

/// `int(s)` of a texture's number (the digits after its "t"); Err is the ValueError's message.
fn int(s: &str) -> Result<i128, String> {
    let bad = || format!("invalid literal for int() with base 10: '{s}'");
    let t = s.trim_matches(|c: char| c.is_whitespace());
    let (neg, body) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    if body.is_empty() || body.starts_with('_') || body.ends_with('_') || body.contains("__") {
        return Err(bad());
    }
    let d: String = body.chars().filter(|&c| c != '_').collect();
    if !d.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let v: i128 = d.parse().map_err(|_| bad())?;
    Ok(if neg { -v } else { v })
}

struct Pass {
    t: f64,
    cb: String,
    enc: String,
    att: Vec<String>,
    fs: Vec<String>,
    tex: Vec<String>,
}

#[derive(Default)]
struct Window {
    commits: u64,
    passes: u64,
    draws: u64,
    dispatches: u64,
    blits: u64,
    replace: u64,
}

/// The summary of the trace `text` to `out`; Err with Python's words for a line it could not take.
pub fn summary(text: &str, show_passes: bool, out: &mut dyn Write) -> Result<(), String> {
    let mut tex: HashMap<String, String> = HashMap::new();
    let mut written: HashMap<String, (f64, String)> = HashMap::new();
    let mut sampled: HashSet<String> = HashSet::new();
    let mut unwritten: Vec<(String, (f64, String))> = Vec::new();
    let mut windows: BTreeMap<i128, Window> = BTreeMap::new();
    let mut pso_fs: HashMap<String, String> = HashMap::new();
    let mut cur: HashMap<String, usize> = HashMap::new();
    let mut passes: Vec<Pass> = Vec::new();
    let set_unwritten = |u: &mut Vec<(String, (f64, String))>, tt: &str, v: (f64, String)| {
        if !u.iter().any(|(k, _)| k == tt) {
            u.push((tt.to_string(), v));
        }
    };
    for raw in text.split_inclusive('\n') {
        let short = || "list index out of range".to_string();
        let Some((t, ev, rest)) = parse(raw.trim_end_matches('\n')) else {
            continue;
        };
        let t: f64 = t.parse().map_err(|_| short())?;
        let k = floordiv(t, 10000.0);
        if !k.is_finite() {
            return Err("cannot convert float NaN to integer".to_string());
        }
        let w = windows.entry(k as i128 * 10).or_default();
        let f = words(rest);
        let at = |i: usize| f.get(i).copied().ok_or_else(short);
        match ev {
            "tex" => {
                tex.insert(at(0)?.to_string(), f[1..].join(" "));
            }
            "rel" => {}
            "replace" => {
                w.replace += 1;
                written.entry(at(0)?.to_string()).or_insert((t, "replace".into()));
            }
            "rpso" => {
                let fs = f.iter().find_map(|x| x.strip_prefix("fs=")).unwrap_or("-");
                pso_fs.insert(at(0)?.to_string(), fs.to_string());
            }
            "pass" => {
                w.passes += 1;
                let (cb, enc) = (at(0)?, at(1)?);
                let att: Vec<String> = f[2..].iter().map(|s| s.to_string()).collect();
                cur.insert(enc.to_string(), passes.len());
                for a in &att {
                    // (c\d|depth|stencil)=(t\d+)\(l(\d)
                    let Some((slot, v)) = a.split_once('=') else { continue };
                    let slot_ok = slot == "depth"
                        || slot == "stencil"
                        || (slot.len() == 2 && slot.starts_with('c') && slot.as_bytes()[1].is_ascii_digit());
                    let Some(tv) = v.strip_prefix('t') else { continue };
                    let d = tv.bytes().take_while(u8::is_ascii_digit).count();
                    let after = &tv[d..];
                    let load = after
                        .strip_prefix("(l")
                        .and_then(|s| s.bytes().next())
                        .filter(u8::is_ascii_digit);
                    let (true, true, Some(load)) = (slot_ok, d > 0, load) else {
                        continue;
                    };
                    let tt = &v[..1 + d];
                    if load == b'1' && !written.contains_key(tt) {
                        set_unwritten(&mut unwritten, tt, (t, "loaded by a pass".into()));
                    }
                    written.entry(tt.to_string()).or_insert((t, "rendered".into()));
                }
                passes.push(Pass {
                    t,
                    cb: cb.to_string(),
                    enc: enc.to_string(),
                    att,
                    fs: Vec::new(),
                    tex: Vec::new(),
                });
            }
            "pipe" => {
                if let Some(&p) = cur.get(at(0)?) {
                    let pso = at(1)?;
                    passes[p]
                        .fs
                        .push(pso_fs.get(pso).map_or(pso, String::as_str).to_string());
                }
            }
            "ftex" | "vtex" | "ktex" | "use" | "argtex" => {
                let tt = at(if ev == "argtex" { 1 } else { 2 })?;
                sampled.insert(tt.to_string());
                if !written.contains_key(tt) && tt != "t0" {
                    set_unwritten(&mut unwritten, tt, (t, ev.to_string()));
                }
                if let Some(&p) = cur.get(at(0)?) {
                    passes[p].tex.push(tt.to_string());
                }
            }
            "draw" | "drawi" => w.draws += 1,
            "dispatch" => w.dispatches += 1,
            "b2t" | "t2t" => {
                if let Some(i) = f.iter().position(|x| *x == "->") {
                    written.entry(at(i + 1)?.to_string()).or_insert((t, ev.to_string()));
                }
                w.blits += 1;
            }
            "commit" => w.commits += 1,
            "end" => {
                if let Some(e) = f.first() {
                    cur.remove(*e);
                }
            }
            _ => {}
        }
    }
    let mut o = String::from("activity (per 10 s of the serving process's life):\n");
    for (k, c) in &windows {
        o.push_str(&format!(
            "  {k:>4} s: {:>3} commits {:>3} passes {:>5} draws {:>3} dispatches {:>3} blits {:>4} replace_region\n",
            c.commits, c.passes, c.draws, c.dispatches, c.blits, c.replace
        ));
    }
    o.push_str(&format!("\n{} textures made, {} sampled\n", tex.len(), sampled.len()));
    o.push_str(&format!(
        "sampled or loaded before this device wrote them ({}):\n",
        unwritten.len()
    ));
    for (tt, (t, how)) in &unwritten {
        let w = match written.get(tt) {
            Some((wt, wh)) => format!("at {:.1} s ({wh})", wt / 1000.0),
            None => "never".into(),
        };
        let made = tex.get(tt).map_or("?", String::as_str);
        o.push_str(&format!(
            "  {tt} at {:.1} s by {how}: {made}; written {w}\n",
            t / 1000.0
        ));
    }
    out.write_all(o.as_bytes()).map_err(|e| e.to_string())?;
    if show_passes {
        let _ = writeln!(out, "\npasses:");
        for p in &passes {
            let mut fs: Vec<&str> = p.fs.iter().map(String::as_str).collect();
            fs.sort();
            fs.dedup();
            let mut keyed: Vec<(i128, &str)> = Vec::new();
            let mut seen = HashSet::new();
            for s in &p.tex {
                if seen.insert(s.as_str()) {
                    keyed.push((int(s.get(1..).unwrap_or(""))?, s));
                }
            }
            keyed.sort();
            let texs: Vec<&str> = keyed.iter().map(|(_, s)| *s).collect();
            let _ = writeln!(
                out,
                "  {:.1} s {} {} {} | fs {} | sampled {}",
                p.t / 1000.0,
                p.cb,
                p.enc,
                p.att.join(" "),
                fs.join(","),
                texs.join(" ")
            );
        }
    }
    Ok(())
}

/// `beringia debug trace-summary TRACE [--passes]` (--passes anywhere after TRACE).
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let Some(path) = args.first() else {
        let _ = writeln!(err, "usage: beringia debug trace-summary TRACE [--passes]");
        return 1;
    };
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).replace("\r\n", "\n").replace('\r', "\n"),
        Err(e) => {
            let _ = writeln!(err, "trace-summary: {}", beringia_shots::pytext::os_error(&e, path));
            return 1;
        }
    };
    match summary(&text, args[1..].iter().any(|a| a == "--passes"), out) {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(err, "trace-summary: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, passes: bool) -> Result<String, String> {
        let mut out = Vec::new();
        summary(text, passes, &mut out).map(|()| String::from_utf8(out).unwrap())
    }

    const TRACE: &str = "0.0 tex t1 256x256 fmt=80 usage=5
0.5 tex t2 64x64 fmt=70
2.25 rpso p1 vs=v fs=frag_a
3 rpso p2 vs=v
10 pass cb1 e1 c0=t1(l1,s1) depth=t9(l2
11 pipe e1 p1
12 pipe e1 p2
13 ftex e1 0 t2
15 argtex e1 t3
15 use e1 x t0
16 draw e1
16 drawi e1 x
17 end e1
18 ftex e1 0 t2
19 commit cb1
10500 replace t2 0 0 64 64
10600 b2t buf -> t3
10700 t2t t1 t5
10900 dispatch e2
not a line
";

    #[test]
    fn activity_textures_and_what_was_sampled_before_it_was_written() {
        let out = run(TRACE, false).unwrap();
        assert_eq!(
            out,
            "activity (per 10 s of the serving process's life):
     0 s:   1 commits   1 passes     2 draws   0 dispatches   0 blits    0 replace_region
    10 s:   0 commits   0 passes     0 draws   1 dispatches   2 blits    1 replace_region

2 textures made, 3 sampled
sampled or loaded before this device wrote them (3):
  t1 at 0.0 s by loaded by a pass: 256x256 fmt=80 usage=5; written at 0.0 s (rendered)
  t2 at 0.0 s by ftex: 64x64 fmt=70; written at 10.5 s (replace)
  t3 at 0.0 s by argtex: ?; written at 10.6 s (b2t)
"
        );
    }

    #[test]
    fn passes_with_their_pipelines_and_samples() {
        let out = run(TRACE, true).unwrap();
        assert!(
            out.ends_with("\npasses:\n  0.0 s cb1 e1 c0=t1(l1,s1) depth=t9(l2 | fs -,frag_a | sampled t0 t2 t3\n"),
            "{out}"
        );
    }

    #[test]
    fn a_line_short_of_words_stops_in_pythons_words() {
        assert_eq!(run("5 tex\n", false).unwrap_err(), "list index out of range");
        assert_eq!(run("5 pass cb\n", false).unwrap_err(), "list index out of range");
        assert_eq!(
            run("5 pass cb e\n6 ftex e 0 tx\n", true).unwrap_err(),
            "invalid literal for int() with base 10: 'x'"
        );
        let huge = format!("{} commit\n", "9".repeat(400));
        assert_eq!(run(&huge, false).unwrap_err(), "cannot convert float NaN to integer");
    }

    #[test]
    fn lines_as_the_pattern_took_them() {
        assert_eq!(parse("1.5 tex t1 x"), Some(("1.5", "tex", "t1 x")));
        assert_eq!(parse("1. tex"), None);
        assert_eq!(parse("1 commit"), Some(("1", "commit", "")));
        assert_eq!(parse("-1 commit"), None);
        assert_eq!(parse("1  commit"), None);
        assert_eq!(parse("1.5.5 commit"), None);
        assert_eq!(floordiv(25000.75, 10000.0), 2.0);
        assert_eq!(floordiv(-1.0, 10000.0), -1.0);
        assert!(floordiv(f64::INFINITY, 10000.0).is_nan());
        assert_eq!(int("12"), Ok(12));
        assert!(int("1x").is_err());
    }

    #[test]
    fn main_reads_the_file_with_damage_replaced() {
        let p = std::env::temp_dir().join(format!("beringia-trace-summary-{}", std::process::id()));
        std::fs::write(&p, b"\xff 1 commit\n1 tex t1 \xe9\n2 ftex e 0 t1\r\n").unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let args = [p.to_string_lossy().into_owned()];
        assert_eq!(main(&args, &mut out, &mut err), 0);
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.contains("  t1 at 0.0 s by ftex: \u{fffd}; written never\n"),
            "{out}"
        );
        std::fs::remove_file(&p).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(main(&args, &mut out, &mut err), 1);
        assert!(String::from_utf8(err)
            .unwrap()
            .starts_with("trace-summary: [Errno 2] No such file or directory: '"));
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(main(&[], &mut out, &mut err), 1);
    }
}
