// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask docs`: checks the repository's Markdown files, as CI does (docs/development/layout.md).
//!
//! - **links**: a relative link (`[text](path)`, `[text](path#anchor)`, `[text](#anchor)`) names a tracked file or
//!   directory, and an anchor into a Markdown file names one of its headings (GitHub's slugs) or an
//!   `<a id=...>`/`<a name=...>` in it. Links inside code (fenced blocks, `code spans`) are not links.
//! - **machine paths**: the current documents write a location as the variable that holds it
//!   (`$BERINGIA_WORK`, `$BERINGIA_RUNS_DIR`, ...; docs/development/layout.md), never one machine's home
//!   (`/home/NAME`, `C:\Users\NAME`, `/mnt/c/Users/NAME`) or the project's data on an external drive
//!   (`/mnt/e/beringia-archive`). Placeholders
//!   (`<you>`, `$HOME`) and the examples `me`, `Shared`, `Public` pass. Records of their day are left as written:
//!   docs/research, docs/superpowers, docs/audit, docs/history.md and experiments/.
//!
//! Prints one line per finding, `FILE:LINE: what`, then the count; exit 0 with none, 1 with some, 2 if git fails.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

/// Directories and files whose text is a record of its date: not checked for machine paths.
const RECORDS: [&str; 5] = [
    "docs/research/",
    "docs/superpowers/",
    "docs/audit/",
    "docs/history.md",
    "experiments/",
];
/// User names that are examples, not someone's machine.
const EXAMPLE_USERS: [&str; 4] = ["me", "Shared", "Public", "Default"];

#[derive(Debug, PartialEq, Eq)]
pub struct Finding {
    pub file: String,
    pub line: usize,
    pub what: String,
}

pub fn run(root: &Path) -> i32 {
    let out = match Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z"])
        .output()
    {
        Ok(o) if o.status.success() => o.stdout,
        Ok(o) => {
            eprintln!("error: git ls-files: {}", String::from_utf8_lossy(&o.stderr).trim());
            return 2;
        }
        Err(e) => {
            eprintln!("error: git: {e}");
            return 2;
        }
    };
    let tracked: BTreeSet<String> = out
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    let mut docs = BTreeMap::new();
    for f in tracked.iter().filter(|f| f.ends_with(".md")) {
        // a tracked file deleted in the work tree is not read; a link to it still counts as tracked
        if let Ok(text) = std::fs::read_to_string(root.join(f)) {
            docs.insert(f.clone(), text);
        }
    }
    let found = check(&docs, &tracked);
    for f in &found {
        println!("{}:{}: {}", f.file, f.line, f.what);
    }
    println!("{} finding(s) in {} Markdown files", found.len(), docs.len());
    i32::from(!found.is_empty())
}

/// All findings for `docs` (path -> text), against the tracked paths.
pub fn check(docs: &BTreeMap<String, String>, tracked: &BTreeSet<String>) -> Vec<Finding> {
    let mut dirs = BTreeSet::new();
    for t in tracked {
        let mut p = t.as_str();
        while let Some(i) = p.rfind('/') {
            p = &p[..i];
            dirs.insert(p.to_string());
        }
    }
    let anchors: BTreeMap<&str, BTreeSet<String>> = docs.iter().map(|(f, t)| (f.as_str(), anchors_of(t))).collect();
    let mut found = Vec::new();
    for (file, text) in docs {
        let prose = blank_code(text);
        let dir = file.rfind('/').map_or("", |i| &file[..i]);
        for (n, line) in prose.lines().enumerate() {
            for target in links(line) {
                if let Some(what) = check_link(file, dir, &target, tracked, &dirs, &anchors) {
                    found.push(Finding {
                        file: file.clone(),
                        line: n + 1,
                        what,
                    });
                }
            }
        }
        if !RECORDS.iter().any(|r| file.starts_with(r)) {
            for (n, line) in text.lines().enumerate() {
                if let Some(p) = machine_path(line) {
                    found.push(Finding {
                        file: file.clone(),
                        line: n + 1,
                        what: format!(
                            "a machine's path `{p}`: write the variable that holds it (docs/development/layout.md)"
                        ),
                    });
                }
            }
        }
    }
    found
}

fn check_link(
    file: &str,
    dir: &str,
    target: &str,
    tracked: &BTreeSet<String>,
    dirs: &BTreeSet<String>,
    anchors: &BTreeMap<&str, BTreeSet<String>>,
) -> Option<String> {
    if target.contains("://") || target.starts_with("mailto:") || target.starts_with('<') {
        return None;
    }
    let (path, frag) = match target.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (target, None),
    };
    let resolved = if path.is_empty() {
        file.to_string()
    } else {
        normalize(dir, &path.replace("%20", " "))?
    };
    let is_dir = resolved.is_empty() || dirs.contains(resolved.trim_end_matches('/'));
    if !tracked.contains(&resolved) && !is_dir {
        return Some(format!("link to `{target}`: {resolved} is not in the repository"));
    }
    match (frag, anchors.get(resolved.as_str())) {
        (Some(f), Some(set)) if !f.is_empty() && !set.contains(f) => {
            Some(format!("link to `{target}`: {resolved} has no heading or anchor `{f}`"))
        }
        _ => None,
    }
}

/// `rel` against `dir`, both relative to the repository's root; None when it leaves the repository (not ours).
fn normalize(dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = if rel.starts_with('/') {
        Vec::new()
    } else {
        dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// The targets of the inline links of one line of prose.
fn links(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(i) = rest.find("](") {
        let after = &rest[i + 2..];
        let end = after.find([')', ' ', '\t']).unwrap_or(after.len());
        if after[end..].starts_with(')') || after[end..].starts_with(' ') {
            let t = &after[..end];
            if !t.is_empty() {
                out.push(t.to_string());
            }
        }
        rest = &after[end..];
    }
    out
}

/// The text with fenced blocks and code spans replaced by spaces, so that line numbers stay.
fn blank_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        let marker = if t.starts_with("```") {
            Some("```")
        } else if t.starts_with("~~~") {
            Some("~~~")
        } else {
            None
        };
        match (fence, marker) {
            (None, Some(m)) => {
                fence = Some(m);
                out.push_str(&blank(line));
            }
            (Some(f), Some(m)) if f == m => {
                fence = None;
                out.push_str(&blank(line));
            }
            (Some(_), _) => out.push_str(&blank(line)),
            (None, None) => out.push_str(&blank_spans(line)),
        }
    }
    out
}

fn blank(s: &str) -> String {
    s.chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect()
}

/// Code spans (one or more backticks, closed by as many) as spaces.
fn blank_spans(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`' {
            let n = chars[i..].iter().take_while(|c| **c == '`').count();
            let close = (i + n..chars.len()).find(|&j| {
                chars[j..].iter().take_while(|c| **c == '`').count() == n && (j == 0 || chars[j - 1] != '`')
            });
            if let Some(j) = close {
                out.extend(std::iter::repeat_n(' ', j + n - i));
                i = j + n;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// The anchors a Markdown file has: its headings' GitHub slugs (a repeated one gets -1, -2, ...) and
/// `<a id="...">` / `<a name="...">`.
fn anchors_of(text: &str) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for line in blank_fences_only(text).lines() {
        let t = line.trim_start();
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            let s = slug(t[hashes..].trim().trim_end_matches('#').trim());
            let k = seen.entry(s.clone()).or_insert(0);
            set.insert(if *k == 0 { s.clone() } else { format!("{s}-{k}") });
            *k += 1;
        }
        for key in ["id=\"", "name=\""] {
            let mut rest = line;
            while let Some(i) = rest.find(key) {
                let v = &rest[i + key.len()..];
                if let Some(j) = v.find('"') {
                    set.insert(v[..j].to_string());
                }
                rest = &rest[i + key.len()..];
            }
        }
    }
    set
}

fn blank_fences_only(text: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            out.push('\n');
        } else if in_fence {
            out.push('\n');
        } else {
            out.push_str(line);
        }
    }
    out
}

/// GitHub's heading anchor: lower case; letters, digits, `-`, `_` and spaces kept, spaces as `-`.
pub fn slug(heading: &str) -> String {
    heading
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// The first path in `line` that names one machine: a Linux or Windows home (`/home/NAME`, `/mnt/c/Users/NAME`,
/// `C:\Users\NAME`; macOS's own `/Users/NAME` is the guest's, not a machine's) or the project's data on a drive
/// mounted from outside (`/mnt/e/beringia-archive`: any letter but `c`, a directory named beringia...).
fn machine_path(line: &str) -> Option<String> {
    let user_ok =
        |name: &str| name.is_empty() || name.starts_with(['<', '$', '%', '{']) || EXAMPLE_USERS.contains(&name);
    for key in ["/home/", "/mnt/c/Users/", "Users\\"] {
        let mut rest = line;
        while let Some(i) = rest.find(key) {
            let after = rest[i + key.len()..].trim_start_matches('\\');
            let name: String = after
                .chars()
                .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '<' | '>' | '$' | '%' | '{' | '}'))
                .collect();
            if !user_ok(&name) {
                return Some(format!("{key}{name}"));
            }
            rest = &rest[i + key.len()..];
        }
    }
    let b = line.as_bytes();
    let mut i = 0;
    while let Some(j) = line[i..].find("/mnt/") {
        let k = i + j + 5;
        if k + 1 < b.len()
            && b[k].is_ascii_lowercase()
            && b[k] != b'c'
            && b[k + 1] == b'/'
            && line[k + 2..].starts_with("beringia")
        {
            return Some(line[i + j..k + 2].to_string());
        }
        i = k;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_on(docs: &[(&str, &str)], extra: &[&str]) -> Vec<Finding> {
        let d: BTreeMap<String, String> = docs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let mut t: BTreeSet<String> = d.keys().cloned().collect();
        t.extend(extra.iter().map(|s| s.to_string()));
        check(&d, &t)
    }

    #[test]
    fn links_to_files_dirs_and_anchors() {
        let f = run_on(
            &[
                (
                    "README.md",
                    "# Top\n## What works today\nsee [a](docs/a.md#part-two), [d](docs/), [s](#top)\n",
                ),
                (
                    "docs/a.md",
                    "# A\n## Part two\n[up](../README.md#what-works-today) [x](../src/main.rs)\n",
                ),
            ],
            &["src/main.rs"],
        );
        assert_eq!(f, vec![]);
    }

    #[test]
    fn a_missing_file_or_anchor_is_found() {
        let f = run_on(
            &[
                ("docs/a.md", "# A\n[x](gone.md)\n\n[y](#nowhere) [z](b.md#nope)\n"),
                ("docs/b.md", "# B\n"),
            ],
            &[],
        );
        assert_eq!(f.iter().map(|x| x.line).collect::<Vec<_>>(), vec![2, 4, 4]);
        assert!(f[0].what.contains("docs/gone.md is not in the repository"), "{f:?}");
        assert!(f[2].what.contains("no heading or anchor `nope`"), "{f:?}");
    }

    #[test]
    fn code_is_not_a_link() {
        let f = run_on(
            &[(
                "a.md",
                "`[x](gone.md)` and\n```\n[y](gone.md)\n```\n`` a`[z](gone.md) ``\n",
            )],
            &[],
        );
        assert_eq!(f, vec![]);
    }

    #[test]
    fn slugs_as_github_makes_them() {
        assert_eq!(
            slug("Metal on the host's GPU for one process (ADR 0008, stage 0)"),
            "metal-on-the-hosts-gpu-for-one-process-adr-0008-stage-0"
        );
        assert_eq!(
            slug("Problems removed from current-issues.md"),
            "problems-removed-from-current-issuesmd"
        );
        assert_eq!(slug("现在能做什么"), "现在能做什么");
        let a = anchors_of("# Run\n## Run\n```\n# not a heading\n```\n<a id=\"here\"></a>\n");
        assert_eq!(a, ["here", "run", "run-1"].iter().map(|s| s.to_string()).collect());
    }

    #[test]
    fn machine_paths_in_current_docs_only() {
        let text = "a `/home/solar/x` b\nC:\\Users\\solar\\xnu-work\n/mnt/e/beringia-archive/runs\n\
                    fine: /home/<you>, $HOME, /mnt/c/Users/me, C:\\Users\\<you>, /mnt/c/, /mnt/wsl/x, /Users/beringia/Library, D=/mnt/d/data\n";
        let f = run_on(
            &[
                ("docs/usage.md", text),
                ("docs/research/old.md", text),
                ("docs/history.md", text),
            ],
            &[],
        );
        assert_eq!(
            f.iter().map(|x| (x.file.as_str(), x.line)).collect::<Vec<_>>(),
            vec![("docs/usage.md", 1), ("docs/usage.md", 2), ("docs/usage.md", 3)]
        );
    }
}
