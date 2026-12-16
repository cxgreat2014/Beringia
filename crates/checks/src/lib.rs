// SPDX-License-Identifier: GPL-2.0-only
//! The evidence checkers (ADR 0015 step 9b): each reads what a boot left behind and gives a gate its verdict or a
//! figure. `beringia check TOOL ARGS` runs one; each keeps the old tool's arguments, output and exit status.
use std::io::Write;

pub mod boot_ui_check;
pub mod display_check;
pub mod display_write_check;
pub mod fbcheck;
pub mod gz;
pub mod logcheck;
pub mod login_check;
pub mod readback_ab;

pub use beringia_perf::py;

/// A tool's entry: its arguments (without the tool's name), stdout, stderr; the exit status.
pub type Main = fn(&[String], &mut dyn Write, &mut dyn Write) -> i32;

/// Each tool's name, what it was, its entry and one line on what it does.
pub const TOOLS: [(&str, &str, Main, &str); 7] = [
    (
        "display-check",
        "tests/acceptance/display_check.py",
        display_check::main,
        "display acceptance's verdict from a run's evidence directory: PASS or PENDING with the reasons",
    ),
    (
        "readback-ab",
        "tools/debug/readback_ab.py",
        readback_ab::main,
        "two evidence directories side by side for the read-whole readback A/B",
    ),
    (
        "display-write-check",
        "tests/gpu/display_write_check.py",
        display_write_check::main,
        "the zero-copy direct-write (Z1) run's verdict: the display ring, the ACK path, the window's rate",
    ),
    (
        "boot-ui-check",
        "tests/gpu/boot_ui_check.py",
        boot_ui_check::main,
        "the boot UI continuity oracle over a boot's window capture: no long black screen before the desktop",
    ),
    (
        "fbcheck",
        "tests/e2e/fbcheck.py",
        fbcheck::main,
        "the framebuffer grabbed as a PNG, a region's colours counted, two grabs compared",
    ),
    (
        "logcheck",
        "tests/e2e/logcheck.py",
        logcheck::main,
        "launchd's crashes, throttles and failed lookups per service, from a decoded unified log",
    ),
    (
        "login-check",
        "tools/debug/login_check.py",
        login_check::main,
        "whether a run's login was not a first login: one boot, no new user, Dock soon after the session",
    ),
];

/// `beringia check TOOL ARGS`.
pub fn main(tool: &str, args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match TOOLS.iter().find(|(name, ..)| *name == tool) {
        Some((_, _, run, _)) => run(args, out, err),
        None => {
            let _ = writeln!(err, "check: unknown tool: {tool}");
            let _ = write!(err, "{}", usage());
            2
        }
    }
}

/// The tools, one a line.
pub fn usage() -> String {
    let mut s = String::from("tools:\n");
    for (name, was, _, what) in TOOLS {
        s.push_str(&format!("  {name:<20} {what} (was {was})\n"));
    }
    s
}
