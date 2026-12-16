// SPDX-License-Identifier: GPL-2.0-only
//! `beringia perf spinsum`: where the samples of a spindump report (heavy format) were taken.
//!
//! A frame's line is its count, then the symbol; children are indented under it; kernel frames have a * before the
//! count. A sample belongs to the deepest frame it reached: a frame's own samples are its count less its children's.
//! The expected outputs in tests/fixtures/spinsum/ are what tools/perf/spinsum.py printed for the same reports (deep-nm
//! with an nm that prints nm.txt).
use std::fs;
use std::os::unix::fs::PermissionsExt;

use beringia_perf::spinsum;
use regex::Regex;

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/spinsum");

fn run(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = spinsum::main(&args, &mut out, &mut err);
    (rc, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

fn report() -> String {
    format!("{DATA}/report.txt")
}

fn ok(args: &[&str]) -> String {
    let (rc, out, err) = run(args);
    assert_eq!(rc, 0, "{err}");
    out
}

fn tmp(name: &str, text: &str, exec: bool) -> String {
    let d = std::env::temp_dir().join(format!("beringia-perf-spinsum-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    let p = d.join(name);
    fs::write(&p, text).unwrap();
    if exec {
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }
    p.to_string_lossy().into_owned()
}

fn has(out: &str, pattern: &str) -> bool {
    Regex::new(pattern).unwrap().is_match(out)
}

#[test]
fn a_sample_is_counted_where_it_was_taken() {
    let out = ok(&[&report()]);
    assert!(out.contains("samples 13 (1 per ms on a CPU): kernel 5 (38.5%), user 8"));
    assert!(has(&out, r"10 +76\.9% +kernel +20% +sleep"));
    assert!(has(&out, r"3 +23\.1% +kernel 100% +launchd"));
    // the kernel's own time is at the deepest kernel frame; the way in names the frames above it
    assert!(has(&out, r"3 +60\.0% +0xffffff8000200010\n"));
    assert!(has(&out, r"2 +40\.0% +0xffffff8000300010\n"));
    assert!(has(&out, r"2 +40\.0% +0xffffff8000200010 > 0xffffff8000300010"));
    // user time by binary and by function: start has none of its own
    assert!(has(&out, r"4 +50\.0% +dyld\n"));
    assert!(has(&out, r"4 +50\.0% +sleep\n"));
    assert!(has(&out, r"4 +50\.0% +dyld +dyld4::bind\(\)"));
    assert!(!has(&out, r"dyld +start"));
    assert_eq!(out, fs::read_to_string(format!("{DATA}/report.out")).unwrap());
}

#[test]
fn one_process() {
    let out = ok(&[&report(), "--proc", "launchd"]);
    assert!(out.contains("samples 3 (1 per ms on a CPU): kernel 3 (100.0%), user 0"));
    assert!(!out.contains("sleep"));
    // an empty name is no filter; an unknown one leaves nothing
    assert_eq!(ok(&[&report(), "--proc", ""]), ok(&[&report()]));
    let out = ok(&[&report(), "--proc=nobody"]);
    assert!(out.starts_with("samples 0 (1 per ms on a CPU): kernel 0 (0.0%), user 0\n"));
}

#[test]
fn kernel_symbols_kexts_and_the_way_in() {
    let nm = tmp("nm", &format!("#!/bin/sh\ncat '{DATA}/nm.txt'\n"), true);
    let out = ok(&[&format!("{DATA}/deep.txt"), "--kernel", &report(), "--nm", &nm]);
    assert_eq!(out, fs::read_to_string(format!("{DATA}/deep-nm.out")).unwrap());
    // the symbol at or below the address (of two at one address, the later name); s and S count, D does not
    assert!(out.contains("  _hndl_unix_scall64\n"));
    assert!(out.contains("  _mach_msg_overwrite_trap\n"));
    assert!(out.contains("  _bzero\n"));
    // a kext's address by its page; up to three kernel frames in the way in
    assert!(out.contains("kext@0xffffff7f81234000\n"));
    assert!(out.contains("_hndl_unix_scall64_b > _unix_syscall64 > _mach_msg_overwrite_trap\n"));
    // without --kernel the addresses stand
    let out = ok(&[&format!("{DATA}/deep.txt"), "--kernel", "", "--nm", "/nonexistent/nm"]);
    assert!(out.contains("0xffffff8000201000 > 0xffffff8000202000 > 0xffffff8000203000\n"));
    // an address wider than 128 bits, and a kernel frame without one: its first 40 characters
    assert!(out.contains("  0xfffffffffffffffff0\n"));
    assert!(out.contains("  no address here at all, a long kernel fr\n"));
}

#[test]
fn top_is_a_count_for_the_counters_and_a_slice_for_the_processes() {
    let deep = format!("{DATA}/deep.txt");
    assert_eq!(
        ok(&[&deep, "--top", "3"]),
        fs::read_to_string(format!("{DATA}/deep-top3.out")).unwrap()
    );
    let both = format!(
        "{}\n{}",
        fs::read_to_string(report()).unwrap(),
        fs::read_to_string(&deep).unwrap()
    );
    let both = tmp("both.txt", &both, false);
    let out = ok(&[&both, "--top", "-1"]);
    let procs: Vec<&str> = out.split("\n\n").nth(1).unwrap().lines().skip(1).collect();
    assert_eq!(procs.len(), 2, "{out}");
    assert!(out.contains("== kernel self time by function\n\n== the way into"));
    let out = ok(&[&both, "--to", "1"]);
    assert_eq!(out.split("\n\n").nth(1).unwrap().lines().count(), 2);
}

#[test]
fn stacks_end_at_blank_lines_and_threads() {
    let text = concat!(
        "  Thread 0\n",
        "  5  orphan (x + 1) [0x1]\n",
        "Process:   a b [1] [2]\n",
        "  4  f (lib + 1) [0x1]\n",
        "weird line\n",
        "    3  g (lib + 1) [0x2]\n",
        "\t2  tabbed (lib + 1) [0x3]\n",
        "  Thread 1\n",
        "    2  h (lib + 1) [0x4]\n",
        "  1  i (lib + 1) [0x5]\n",
    );
    let out = ok(&[&tmp("stacks.txt", text, false)]);
    // before any Process: nothing counts; "a b [1]" is the name; g is f's child across the odd line; h and i are
    // siblings in another stack
    assert!(
        out.starts_with("samples 7 (1 per ms on a CPU): kernel 0 (0.0%), user 7\n"),
        "{out}"
    );
    assert!(out.contains("      7  100.0%  kernel   0%  a b [1]\n"));
    assert!(out.contains(
        "      3   42.9%  lib  g\n      2   28.6%  lib  h\n      1   14.3%  lib  f\n      1   14.3%  lib  i\n"
    ));
}

#[test]
fn errors() {
    let (rc, out, err) = run(&[]);
    assert_eq!((rc, out.as_str()), (2, ""));
    assert!(err.contains("Usage"), "{err}");
    let (rc, _, _) = run(&[&report(), "--top", "x"]);
    assert_eq!(rc, 2);
    let (rc, out, _) = run(&[&report(), "--help"]);
    assert_eq!(rc, 0);
    assert!(out.contains("--proc"));
    let (rc, _, err) = run(&["/nonexistent/report.txt"]);
    assert_eq!(rc, 1);
    assert!(err.starts_with("spinsum: /nonexistent/report.txt: "), "{err}");
    let (rc, out, err) = run(&[&tmp("noname.txt", "Process:   \n", false)]);
    assert_eq!((rc, out.as_str()), (1, ""));
    assert!(err.starts_with("spinsum: a Process: line with no name"), "{err}");
    let fail = tmp("nm-fail", "#!/bin/sh\nexit 3\n", true);
    let (rc, _, err) = run(&[&report(), "--kernel", &report(), "--nm", &fail]);
    assert_eq!(rc, 1);
    assert!(err.starts_with("spinsum: "), "{err}");
    let bad = tmp("nm-bad", "#!/bin/sh\necho 'zz T _bad'\n", true);
    let (rc, _, err) = run(&[&report(), "--kernel", &report(), "--nm", &bad]);
    assert_eq!(rc, 1);
    assert_eq!(err, "spinsum: invalid literal for int() with base 16: 'zz'\n");
    let (rc, _, _) = run(&[&report(), "--kernel", &report(), "--nm", "/nonexistent/nm"]);
    assert_eq!(rc, 1);
}
