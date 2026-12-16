// SPDX-License-Identifier: GPL-2.0-only
//! What the checkers' tests share: a fresh directory, and a tool run with its output caught.
#![allow(dead_code)]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

/// A fresh, empty directory for one test.
pub fn dir(name: &str) -> PathBuf {
    let n = N.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("checks-{}-{name}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Files into a directory: (name, Some(text)) a file, (name, None) a directory of that name.
pub fn put(dir: &Path, files: &[(&str, Option<&str>)]) {
    for (name, text) in files {
        match text {
            Some(t) => fs::write(dir.join(name), t).unwrap(),
            None => fs::create_dir_all(dir.join(name)).unwrap(),
        }
    }
}

/// A tool's (exit status, stdout, stderr).
pub fn run(main: beringia_checks::Main, args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = main(&args, &mut out, &mut err);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

/// Text gzip-compressed, as beringia debug harvest writes unifiedlog.jsonl.gz.
pub fn gzip(text: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(text).unwrap();
    e.finish().unwrap()
}
