// SPDX-License-Identifier: GPL-2.0-only
//! The text of one run's result, and the Markdown table of several runs' --json results.
use super::py::{self, f, get, item, num, pad, py_str, V};
use super::{AMBIGUOUS, MISSING, PHASES, R};

/// Rows the table adds after the phases.
const TABLE_EXTRA: [(&str, &str); 9] = [
    ("first_unlock", "launchd：Got first unlock（日历）"),
    ("state:StartedAuthCopy", "登录：开始认证"),
    ("state:UAULaunched", "登录：UAU 开始"),
    ("state:UAUEnded", "登录：UAU 结束"),
    ("state:FinderEtcLaunched", "登录：FinderEtcLaunched"),
    ("state:ContinueAfterDesktopReady", "登录：ContinueAfterDesktopReady"),
    ("desktop_ready_registered", "loginwindow 收到 DeskTopReady"),
    ("black_start", "黑屏开始"),
    ("first_present", "gpud 首个 PRESENT"),
];

/// A value of a dict that this tool wrote (None when it is None or missing).
fn n(v: &V, key: &str) -> Option<f64> {
    v.get(key).and_then(V::num)
}

fn s<'a>(v: &'a V, key: &str) -> &'a str {
    v.get(key).and_then(V::as_str).unwrap_or("")
}

fn list<'a>(v: &'a V, key: &str) -> &'a [V] {
    match v.get(key) {
        Some(V::List(l)) => l,
        _ => &[],
    }
}

fn null() -> V {
    V::Null
}

/// `"%d" % v[key]` of an int this tool wrote.
fn d(v: &V, key: &str) -> String {
    int(v.get(key).unwrap_or(&V::Null))
}

fn int(v: &V) -> String {
    match v {
        V::Int(i) => i.to_string(),
        other => format!("{}", other.num().unwrap_or(0.0).trunc()),
    }
}

/// `_fmt`: an event's g, "lo–hi" where it is only known between two times, or "缺".
pub fn fmt_event(e: Option<&V>) -> R<String> {
    let Some(e) = e.filter(|e| !e.is_null()) else {
        return Ok(MISSING.into());
    };
    if get(e, "g")?.is_none_or(V::is_null) {
        return Ok(MISSING.into());
    }
    let (lo, hi) = (item(e, "lo")?, item(e, "hi")?);
    if !lo.is_null() && !hi.is_null() && num(hi)? - num(lo)? >= AMBIGUOUS {
        return Ok(format!("{}–{}", f(num(lo)?, 2), f(num(hi)?, 2)));
    }
    Ok(f(num(item(e, "g")?)?, 2))
}

/// `"x" in v` for a str x.
fn contains(v: &V, x: &str) -> R<bool> {
    match v {
        V::Str(t) => Ok(t.contains(x)),
        V::List(l) => Ok(l.iter().any(|i| i.as_str() == Some(x))),
        V::Dict(d) => Ok(d.iter().any(|(k, _)| k == x)),
        other => Err(format!(
            "TypeError: argument of type '{}' is not iterable",
            other.type_name()
        )),
    }
}

/// `_cell`: † marks WindowServer or loginwindow read from the console (the first line naming the process, later than
/// its start), not from the unified log.
fn cell(e: Option<&V>) -> R<String> {
    let s = fmt_event(e)?;
    let Some(e) = e.filter(|e| e.truthy()) else {
        return Ok(s);
    };
    if get(e, "g")?.is_none_or(V::is_null) {
        return Ok(s);
    }
    if !matches!(get(e, "source")?.and_then(V::as_str), Some("console" | "trace")) {
        return Ok(s);
    }
    let empty = V::str("");
    let detail = get(e, "detail")?.unwrap_or(&empty);
    let console = contains(detail, "WindowServer")? || contains(detail, "loginwindow")?;
    Ok(if console { s + "†" } else { s })
}

/// `len(v)`, or Python's TypeError.
fn len(v: &V) -> R<usize> {
    match v {
        V::List(l) => Ok(l.len()),
        V::Dict(d) => Ok(d.len()),
        V::Str(s) => Ok(s.chars().count()),
        other => Err(format!(
            "TypeError: object of type '{}' has no len()",
            other.type_name()
        )),
    }
}

/// `r["cpu"][i]` where `r["cpu"] and i < len(r["cpu"])`, else None.
fn cpu_at(cpu: &V, i: usize) -> R<Option<&V>> {
    if !cpu.truthy() || i >= len(cpu)? {
        return Ok(None);
    }
    match cpu {
        V::List(l) => Ok(Some(&l[i])),
        V::Dict(_) => Err(format!("KeyError: {i}")),
        other => Err(format!(
            "TypeError: string indices must be integers, not '{}'",
            other.type_name()
        )),
    }
}

/// A Markdown table of several runs' --json results.
pub fn render_table(results: &[V]) -> R<String> {
    let mut cols = Vec::new();
    for r in results {
        match item(r, "run")? {
            V::Str(s) => cols.push(s.clone()),
            other => {
                return Err(format!(
                    "TypeError: sequence item 0: expected str instance, {} found",
                    other.type_name()
                ))
            }
        }
    }
    let mut out = vec![
        format!("| 阶段 | {} |", cols.join(" | ")),
        format!("|---|{}", "---|".repeat(cols.len())),
    ];
    let mut ncpus = Vec::new();
    for r in results {
        ncpus.push(py_str(get(item(r, "meta")?, "ncpus")?.unwrap_or(&null())));
    }
    out.push(format!("| ncpus | {} |", ncpus.join(" | ")));
    for (key, label) in PHASES.iter().chain(TABLE_EXTRA.iter()) {
        let mut cells = Vec::new();
        for r in results {
            cells.push(cell(get(item(r, "events")?, key)?)?);
        }
        out.push(format!("| {label} | {} |", cells.join(" | ")));
    }
    let mut most = 0;
    for r in results {
        let cpu = item(r, "cpu")?;
        most = most.max(if cpu.truthy() { len(cpu)? } else { 0 });
    }
    for i in 0..most.min(6) {
        let mut cells = Vec::new();
        for r in results {
            let c = cpu_at(item(r, "cpu")?, i)?;
            cells.push(match c.filter(|c| c.truthy()) {
                Some(c) => format!("{}%", f(num(item(c, "busy")?)?, 0)),
                None => MISSING.to_string(),
            });
        }
        let mut span = (0.0, 0.0);
        for r in results {
            if let Some(c) = cpu_at(item(r, "cpu")?, i)? {
                span = (num(item(c, "g0")?)?, num(item(c, "g1")?)?);
                break;
            }
        }
        out.push(format!(
            "| CPU 忙 g {}–{} | {} |",
            f(span.0, 0),
            f(span.1, 0),
            cells.join(" | ")
        ));
    }
    out.push(String::new());
    out.push(
        "g：guest 的 mach_absolute_time（秒）。缺：没有来源。a–b：只知道在这两个时刻之间（trace.txt 的锚点），或日历回拨的\
         两种读法。†：console 里第一次提到这个进程的行，晚于它启动。"
            .into(),
    );
    Ok(out.join("\n") + "\n")
}

/// One run's result as text; `other_boots` is the repr of the unified log's other boots.
pub fn render_text(res: &V, other_boots: &str) -> R<String> {
    let mut out: Vec<String> = Vec::new();
    let m = res.get("meta").unwrap();
    let meta = |k: &str| py_str(m.get(k).unwrap_or(&V::Null));
    let golden = m.get("golden").and_then(V::as_str).unwrap_or("");
    let golden = py::basename(golden);
    out.push(format!(
        "run {}  ncpus={}  golden={}  rev={}  gate={}",
        s(res, "run"),
        meta("ncpus"),
        if golden.is_empty() { "None" } else { golden },
        meta("beringia_rev"),
        meta("gate")
    ));
    out.push("时钟 g：guest 的 mach_absolute_time，秒（rtclock_early_init 时为 0）".into());
    let clock = res.get("clock").unwrap();
    let cc = clock.get("console").unwrap();
    out.push(match s(cc, "method") {
        "system-event" => format!(
            "  console：t0 = {}（printk 秒；{} 行 [System Event] 的 t - mach 的最小值，中位延迟 {} s）",
            f(n(cc, "t0").unwrap(), 3),
            d(cc, "n"),
            f(n(cc, "latency_median").unwrap(), 3)
        ),
        "vstart" => format!(
            "  console：t0 = {}（printk 秒；没有 [System Event] 行，取 vstart，偏早约 0.01 s）",
            f(n(cc, "t0").unwrap(), 3)
        ),
        "trace" => {
            "  console：只有 trace.txt，没有主机时间：各行取前后锚点（vstart、[System Event]、统计块）之间".into()
        }
        _ => "  console：缺".into(),
    });
    let uc = clock.get("ulog").unwrap();
    if uc.truthy() {
        let steps: Vec<String> = list(uc, "steps")
            .iter()
            .map(|st| {
                format!(
                    "g {} 处日历 {} s",
                    f(n(st, "mach").unwrap(), 3),
                    py::f_signed(n(st, "adjust").unwrap(), 3)
                )
            })
            .collect();
        let steps = if steps.is_empty() {
            "没有 settimeofday".to_string()
        } else {
            steps.join("；")
        };
        let note = s(uc, "note");
        out.push(format!(
            "  统一日志：{}，{} 段（{steps}）{}",
            s(uc, "method"),
            list(uc, "segments").len(),
            if note.is_empty() {
                String::new()
            } else {
                format!("；{note}")
            }
        ));
        if let Some(cov) = uc.get("coverage").filter(|c| c.truthy()) {
            let others = cov.get("other_boots").is_some_and(V::truthy);
            out.push(format!(
                "    覆盖 g {}–{}，{} 行{}",
                f(n(cov, "first_g").unwrap(), 1),
                f(n(cov, "last_g").unwrap(), 1),
                d(cov, "entries"),
                if others {
                    format!("；别的 boot 的行 {other_boots}")
                } else {
                    String::new()
                }
            ));
        }
        let x = uc.get("crosscheck").cloned().unwrap_or(V::Dict(Vec::new()));
        if x.get("n").is_some_and(V::truthy) {
            out.push(format!(
                "    互校：launchd 的同一行在 console 和统一日志里各一次，n={}：{} 行相差不到 10 ms；console 最多晚 {} s\
                 （console 积压），最多早 {} s",
                d(&x, "n"),
                d(&x, "agree"),
                f(n(&x, "console_late_max").unwrap(), 3),
                f(n(&x, "console_early_max").unwrap(), 3)
            ));
        } else {
            out.push("    互校：缺（没有两边各出现一次的 launchd 行）".into());
        }
    } else {
        let has_ulog = res.get("sources").and_then(|x| x.get("ulog")).is_some_and(V::truthy);
        out.push(
            if has_ulog {
                "  统一日志：没有时钟锚点"
            } else {
                "  统一日志：缺"
            }
            .into(),
        );
    }
    out.push(String::new());
    out.push(format!(
        "{} {} {}  {}",
        pad("阶段", 14, true),
        pad("g (s)", 16, false),
        pad("距上一阶段", 10, false),
        "来源"
    ));
    let events = res.get("events").unwrap();
    let mut prev: Option<f64> = None;
    for (key, label) in PHASES {
        let e = events.get(key);
        let Some(e) = e.filter(|e| n(e, "g").is_some()) else {
            let why = e.map_or(String::new(), |e| s(e, "missing").to_string());
            out.push(format!("{}{MISSING}（{why}）", pad(label, 14, true) + " "));
            continue;
        };
        let g = n(e, "g").unwrap();
        let d = prev.map_or(String::new(), |p| py::f_signed(g - p, 2));
        let (detail, note) = (s(e, "detail"), s(e, "note"));
        let src = format!(
            "{}{}{}",
            s(e, "source"),
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            },
            if note.is_empty() {
                String::new()
            } else {
                format!("；{note}")
            }
        );
        out.push(format!(
            "{} {} {}  {}",
            pad(label, 14, true),
            pad(&fmt_event(Some(e))?, 16, false),
            pad(&d, 10, false),
            py::head(&src, 110)
        ));
        prev = Some(g);
    }
    let mut states: Vec<(f64, &str, &V)> = Vec::new();
    if let V::Dict(items) = events {
        for (k, v) in items {
            if let Some(name) = k.strip_prefix("state:") {
                states.push((n(v, "g").unwrap_or(f64::NAN), name, v));
            }
        }
    }
    states.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if !states.is_empty() {
        out.push(String::new());
        out.push("loginwindow 登录状态（KeyMilestone）：".into());
        for (_, name, v) in &states {
            out.push(format!(
                "  {} {}",
                pad(name, 28, true),
                pad(&fmt_event(Some(v))?, 16, false)
            ));
        }
        let dr = fmt_event(events.get("desktop_ready_registered"))?;
        out.push(format!(
            "  {} {}",
            pad("(DeskTopReady received)", 28, true),
            pad(&dr, 16, false)
        ));
    }
    for (k, label) in [
        ("first_unlock", "launchd: Got first unlock（日历时间）"),
        ("frame_first", "首帧"),
        ("first_present", "gpud 首个 PRESENT"),
    ] {
        if let Some(e) = events.get(k) {
            out.push(format!("{label}：{}", fmt_event(Some(e))?));
        }
    }
    let frames = list(res, "frames");
    if !frames.is_empty() {
        out.push(String::new());
        out.push("截图序列：".into());
        for sr in frames {
            let note = s(sr, "note");
            match n(sr, "first") {
                None => out.push(format!("  {}：{MISSING}（{note}）", s(sr, "label"))),
                Some(first) => {
                    let fnb = sr
                        .get("first_nonblack")
                        .filter(|x| x.truthy())
                        .map_or(MISSING.to_string(), py_str);
                    out.push(format!(
                        "  {}：{}，{} 帧，首帧 {}，最长黑屏 {}–{fnb}（{} s）{}",
                        s(sr, "label"),
                        py_str(sr.get("clock").unwrap()),
                        d(sr, "n"),
                        f(first, 2),
                        py_str(sr.get("black_start").unwrap()),
                        py_str(sr.get("black_s").unwrap()),
                        if note.is_empty() {
                            String::new()
                        } else {
                            format!("；{note}")
                        }
                    ));
                }
            }
        }
    }
    out.push(String::new());
    let cpu = list(res, "cpu");
    if !cpu.is_empty() {
        out.push(format!(
            "hosted CPU（loader 每 {} s 的统计；忙 = 100 − idle）：",
            f(n(&cpu[0], "g1").unwrap() - n(&cpu[0], "g0").unwrap(), 0)
        ));
        for c in cpu {
            let per: Vec<String> = list(c, "per_cpu").iter().map(|x| f(x.num().unwrap(), 0)).collect();
            out.push(format!(
                "  g {}–{}  忙 {}%  每 CPU {}  world switch {}/s/CPU",
                pad(&f(n(c, "g0").unwrap(), 1), 7, false),
                pad(&f(n(c, "g1").unwrap(), 1), 7, false),
                pad(&f(n(c, "busy").unwrap(), 1), 5, false),
                per.join(" "),
                py::f_thousands(n(c, "switches").unwrap())
            ));
        }
    } else {
        out.push(format!(
            "hosted CPU 忙闲：{MISSING}（console 里没有 loader 的 stats 行）"
        ));
    }
    let segs = list(res, "segments");
    let pairs = |v: Option<&V>| -> Option<String> {
        match v {
            Some(V::List(l)) if !l.is_empty() => Some(
                l.iter()
                    .map(|x| match x {
                        V::List(pn) => format!("{} {}", py_str(&pn[0]), int(&pn[1])),
                        _ => String::new(),
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            _ => None,
        }
    };
    if !segs.is_empty() {
        out.push(String::new());
        out.push("最大的几段：".into());
        for (i, sg) in segs.iter().take(5).enumerate() {
            let busy = match n(sg, "busy") {
                Some(b) => format!("{}%（覆盖 {}%）", f(b, 0), f(n(sg, "busy_cover").unwrap() * 100.0, 0)),
                None => MISSING.into(),
            };
            let top = pairs(sg.get("top")).unwrap_or(MISSING.into());
            let lps = sg
                .get("lines_per_s")
                .filter(|x| !x.is_null())
                .map_or(MISSING.to_string(), py_str);
            out.push(format!(
                "  {}. {} → {}：{} s（g {}–{}）  CPU 忙 {busy}  日志 {lps} 行/s  {top}",
                i + 1,
                s(sg, "from"),
                s(sg, "to"),
                f(n(sg, "dur").unwrap(), 2),
                f(n(sg, "a").unwrap(), 2),
                f(n(sg, "b").unwrap(), 2)
            ));
        }
    }
    out.push(String::new());
    match res.get("log_window").filter(|x| x.truthy()) {
        Some(lw) => out.push(format!(
            "开机后 {} s 内日志行数（共 {} 行）：{}",
            f(n(lw, "seconds").unwrap(), 0),
            d(lw, "total"),
            pairs(lw.get("top")).unwrap_or_default()
        )),
        None => out.push(format!("开机后日志行数：{MISSING}（没有统一日志）")),
    }
    let crashes = list(res, "crashes");
    if !crashes.is_empty() {
        // collections.Counter(...).most_common(): by count, ties in order of first appearance
        let mut counts: Vec<(&V, usize)> = Vec::new();
        for x in crashes {
            let p = x.get("process").unwrap();
            if !p.hashable() {
                return Err(format!("TypeError: unhashable type: '{}'", p.type_name()));
            }
            match counts.iter_mut().find(|(k, _)| k.key_eq(p)) {
                Some(slot) => slot.1 += 1,
                None => counts.push((p, 1)),
            }
        }
        counts.sort_by_key(|c| std::cmp::Reverse(c.1));
        let c: Vec<String> = counts.iter().map(|(k, c)| format!("{} {c}", py_str(k))).collect();
        out.push(format!("崩溃报告 {} 份：{}", crashes.len(), c.join(", ")));
        for x in crashes.iter().take(20) {
            let g = n(x, "g").map_or(MISSING.to_string(), |g| f(g, 2));
            out.push(format!("  {}  {}", pad(&g, 8, false), s(x, "file")));
        }
    } else {
        let has_ulog = res.get("sources").and_then(|x| x.get("ulog")).is_some_and(V::truthy);
        out.push(if has_ulog {
            "崩溃报告：0 份".into()
        } else {
            format!("崩溃报告：{MISSING}（没有 macos-logs）")
        });
    }
    Ok(out.join("\n") + "\n")
}
