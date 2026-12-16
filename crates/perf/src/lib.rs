// SPDX-License-Identifier: GPL-2.0-only
//! The offline analysers of a run's records (were tools/perf/*.py and tools/debug/{rates,present_trace}.py; ADR 0015
//! step 9a). `beringia perf TOOL ARGS` runs one; each keeps the old tool's arguments, output and exit status.
use std::io::Write;

pub mod boot_timeline;
pub mod frame_budget;
pub mod hcstats;
pub mod ktsum;
pub mod present_trace;
pub mod py;
pub mod rates;
pub mod spinsum;
pub mod summary;
pub mod topsum;

/// A tool's entry: its arguments (without the tool's name), stdout, stderr; the exit status.
pub type Main = fn(&[String], &mut dyn Write, &mut dyn Write) -> i32;

/// Each tool's name, what it was, its entry and one line on what it does.
pub const TOOLS: [(&str, &str, Main, &str); 9] = [
    (
        "boot-timeline",
        "tools/perf/boot-timeline.py",
        boot_timeline::main,
        "when each phase of a run's boot happened, on one clock (g, the guest's mach time)",
    ),
    (
        "ktsum",
        "tools/perf/ktsum.py",
        ktsum::main,
        "a boot second by second from a kernel trace file: who had the CPUs, execs, disk requests",
    ),
    (
        "spinsum",
        "tools/perf/spinsum.py",
        spinsum::main,
        "where a spindump report's samples were taken: processes, kernel functions, the way into the kernel, user binaries",
    ),
    (
        "topsum",
        "tools/perf/topsum.py",
        topsum::main,
        "the busiest processes in each sample of macOS's top log, and on average",
    ),
    (
        "summary",
        "tools/perf/summary.py",
        summary::main,
        "several runs' display measurements (perf/perf.jsonl) side by side, as a Markdown table",
    ),
    (
        "hcstats",
        "tools/perf/hcstats.py",
        hcstats::main,
        "what each kind of host call costs: XNU's round trip against the loader's handling",
    ),
    (
        "frame-budget",
        "tools/perf/frame-budget.py",
        frame_budget::main,
        "where a frame's time goes, from beringia-gpud's FRAME and BUDGET lines (and bench.c's)",
    ),
    (
        "rates",
        "tools/debug/rates.py",
        rates::main,
        "a display acceptance run's capture, present and window rates, from its evidence directory",
    ),
    (
        "present-trace",
        "tools/debug/present_trace.py",
        present_trace::main,
        "the kext's present rate and gpud's frame timing from a console or gpud log",
    ),
];

/// `beringia perf TOOL ARGS`.
pub fn main(tool: &str, args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match TOOLS.iter().find(|(name, ..)| *name == tool) {
        Some((_, _, run, _)) => run(args, out, err),
        None => {
            let _ = writeln!(err, "perf: unknown tool: {tool}");
            let _ = write!(err, "{}", usage());
            2
        }
    }
}

/// The tools, one a line.
pub fn usage() -> String {
    let mut s = String::from("tools:\n");
    for (name, was, _, what) in TOOLS {
        s.push_str(&format!("  {name:<14} {what} (was {was})\n"));
    }
    s
}
