// SPDX-License-Identifier: GPL-2.0-only
//! `beringia debug symbolize KERNEL [--slide SLIDE] [--nm NM] < LOG` (was tools/debug/symbolize.py): every slid XNU
//! address in a log (`0xffffff80` and 8 hex digits: a "BERINGIA dump" thread dump, a panic backtrace) annotated as
//! `ADDR<symbol+offset>`, from the unstripped kernel's symbols (kernel.development.unstripped; its functions and data
//! as `NM --defined-only` lists them) after subtracting the slide (default 0x20000000). An address more than 1 MiB
//! past the nearest symbol is left as it is. NM is $NM, else /usr/lib/llvm-21/bin/llvm-nm.
use std::io::Write;
use std::process::Command;
use std::sync::LazyLock;

use beringia_perf::py::{self, Int};
use regex::{Captures, Regex};

/// The symbols of `nm --defined-only` output: (address, name) of each text, data, bss or other section symbol ("t",
/// "d", "b", "s" in either case), sorted.
pub fn symbols(nm: &str) -> Vec<(i128, String)> {
    let mut syms = Vec::new();
    for line in py::splitlines(nm) {
        let p = py::split_ws(line);
        // the type is a part of "tdbs", as the script's `in` read it
        if p.len() >= 3 && "tdbs".contains(p[1].to_lowercase().as_str()) {
            if let Int::Ok(a) = py::parse_hex(p[0]) {
                syms.push((a, p[2].to_string()));
            }
        }
    }
    syms.sort();
    syms
}

/// `text` with each slid kernel address annotated.
pub fn annotate(text: &str, syms: &[(i128, String)], slide: i128) -> String {
    static ADDR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"0xffffff80[0-9a-f]{8}").unwrap());
    ADDR.replace_all(text, |m: &Captures| {
        let v = i128::from_str_radix(&m[0][2..], 16).unwrap();
        let u = v - slide;
        let i = syms.partition_point(|(a, _)| *a <= u);
        match i.checked_sub(1).map(|i| &syms[i]) {
            Some((a, name)) if u - a <= 0x100000 => format!("{}<{name}+{:#x}>", &m[0], u - a),
            _ => m[0].to_string(),
        }
    })
    .into_owned()
}

/// A list of arguments as Python's repr of a list shows them, for the error of a command that failed.
fn list_repr(args: &[&str]) -> String {
    let items: Vec<String> = args.iter().map(|a| py::repr_str(a)).collect();
    format!("[{}]", items.join(", "))
}

/// `beringia debug symbolize`: the log on `input` annotated to `out`.
pub fn main(
    kernel: &str,
    slide: i128,
    nm: Option<&str>,
    input: &[u8],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let nm = nm
        .map(str::to_string)
        .unwrap_or_else(|| std::env::var("NM").unwrap_or_else(|_| "/usr/lib/llvm-21/bin/llvm-nm".to_string()));
    let fail = |err: &mut dyn Write, m: String| {
        let _ = writeln!(err, "symbolize: {m}");
        1
    };
    let listed = match Command::new(&nm).args(["--defined-only", kernel]).output() {
        Ok(o) => o,
        Err(e) => return fail(err, py::os_error(&e, &nm)),
    };
    if !listed.status.success() {
        let how = match listed.status.code() {
            Some(c) => format!("returned non-zero exit status {c}."),
            None => {
                use std::os::unix::process::ExitStatusExt;
                format!("died with signal {}.", listed.status.signal().unwrap_or(0))
            }
        };
        return fail(
            err,
            format!("Command '{}' {how}", list_repr(&[&nm, "--defined-only", kernel])),
        );
    }
    let syms = match py::utf8(&listed.stdout) {
        Ok(t) => symbols(t),
        Err(e) => return fail(err, e),
    };
    // stdin is read as Python reads it on POSIX: split at \n alone, \r kept
    let text = match py::utf8(input) {
        Ok(t) => t,
        Err(e) => return fail(err, e),
    };
    let _ = out.write_all(annotate(text, &syms, slide).as_bytes());
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default slide: where the hosted XNU's kernel runs.
    const SLIDE: i128 = 0x2000_0000;

    const NM: &str = "ffffff8000200000 T _start\nffffff8000201000 t _idle\nffffff8000300000 D _data\n\
                      ffffff8000400000 S _sect\n                 U _undefined\nffffff8000500000 r _rodata\n\
                      zz T _bad\nffffff8000202000 W _weak\n";

    #[test]
    fn symbols_are_text_data_bss_and_sections() {
        let names: Vec<String> = symbols(NM).into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["_start", "_idle", "_data", "_sect"]);
    }

    #[test]
    fn addresses_get_the_symbol_below_them() {
        let syms = symbols(NM);
        let log = "rip 0xffffff8020201010 x 0xffffff8020100000 far 0xffffff8020400000\n";
        assert_eq!(
            annotate(log, &syms, SLIDE),
            "rip 0xffffff8020201010<_idle+0x10> x 0xffffff8020100000 far 0xffffff8020400000<_sect+0x0>\n"
        );
        // more than 1 MiB past the last symbol: as it was
        assert_eq!(annotate("0xffffff8020600000", &syms, SLIDE), "0xffffff8020600000");
        assert_eq!(
            annotate("0xffffff8000201000", &syms, 0),
            "0xffffff8000201000<_idle+0x0>"
        );
    }

    #[test]
    fn a_failing_nm_stops_it() {
        let mut err = Vec::new();
        assert_eq!(main("k", SLIDE, Some("/bin/false"), b"", &mut Vec::new(), &mut err), 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "symbolize: Command '['/bin/false', '--defined-only', 'k']' returned non-zero exit status 1.\n"
        );
        let mut err = Vec::new();
        assert_eq!(
            main("k", SLIDE, Some("/nonexistent/nm"), b"", &mut Vec::new(), &mut err),
            1
        );
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "symbolize: [Errno 2] No such file or directory: '/nonexistent/nm'\n"
        );
    }
}
