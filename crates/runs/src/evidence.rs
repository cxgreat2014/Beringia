// SPDX-License-Identifier: GPL-2.0-only
//! Check the evidence that docs cite: run ids, commits, repository paths and plans (`cargo xtask docs evidence`;
//! moved from tools/docs/check_evidence.py, with the same rules and output).
//!
//! Kinds of reference, and when each is ok:
//!
//! - **run**: 20YYMMDD-HHMMSS anywhere in the text, with no digit right before or after it (so
//!   shot_20261204-051045.png counts) and no hyphen right before it (a name that ends in a time stamp, as the
//!   evidence directory warm-golden-20261212-071417 does, is not a run id); ok if `<DIR>/<id>` exists for one of the
//!   `--runs` dirs, or if the id is listed in docs/runs-archived.txt of the repository (one "<run-id> <where it
//!   went>" per line; # comments and blank lines allowed).
//! - **commit**: a code span that is wholly 7-40 lower-case hex digits; ok if it names a commit of the repository,
//!   or if docs/commits-elsewhere.txt of the repository lists it: one "<sha> <where it is>" per line for commits of
//!   other projects and of branches and tags that were never pushed (# comments and blank lines allowed; a listed
//!   sha and a cited one match when one starts with the other).
//! - **path**: a code span that starts with tools/ scripts/ docs/ native/linux/host/ native/linux/loader/ gpu/
//!   native/macos/kexts/ tests/ or xnu/: its first word, less a line suffix (:N, :N-M, or a list of them such as
//!   :43,53), must exist under the repository root or under the citing document's own directory (a crate's README
//!   cites tests/x.rs) (a trailing / asks for a directory); a word with no extension may also name a program, built
//!   from the source beside it (tools/macos/cgprobe from tools/macos/cgprobe.c; .c .m .mm .cpp .sh). Words holding
//!   any of * ? < > { } $ … are globs, placeholders or elisions and are not checked. Paths of other projects are
//!   written `<project>:<path>`, which is no repository path. A path that is not there: docs/paths-moved.txt of the
//!   repository (# comments and blank lines allowed) has one of, per line,
//!   - "<old path> <new path>": the file moved, or this replaced it; a reference to the old path is ok if the new
//!     one exists, or if another line accounts for the new one (moved again, or removed), up to 8 lines in a row;
//!   - "<old path> - <commit>": the commit removed it, with nothing in its place; ok if the path (or, for a program,
//!     its source) exists in the commit's first parent and not in the commit;
//!   - "<path> never": a plan named it and it was never made; ok if no commit of HEAD's history touches it.
//!
//!   An old path that ends in / stands for the directory and everything under it ("<old dir>/ <new dir>/",
//!   "<old dir>/ - <commit>", "<dir>/ never"); the longest such entry applies, and a line for the file itself before
//!   any.
//! - **plan**: in docs/superpowers/plans/INDEX.md alone: every .md or .html file under docs/superpowers/plans/ that
//!   it links to or names in a code span must exist; links and code spans without a repository prefix (bare file
//!   names) are read relative to INDEX.md, code spans starting docs/superpowers/plans/ from the root.
//!
//! Prints one line per dangling reference, `<file>:<line>\t<kind>\t<ref>`, then `DANGLING <n>`; exits 0 if n is 0,
//! 1 if not, 2 on a usage or I/O error. A scanned INDEX.md that yields no plan reference gets a warning on stderr.
//! With `--protect-list` it prints instead, one per line, the referenced run ids that exist in a `--runs` dir (ids
//! that are only archived are left out), and exits 0.
use std::collections::{BTreeSet, HashMap};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use clap::Parser;

use crate::py;

pub const ARCHIVED_LIST: &str = "docs/runs-archived.txt";
pub const MOVED_LIST: &str = "docs/paths-moved.txt";
pub const ELSEWHERE_LIST: &str = "docs/commits-elsewhere.txt";
const PLANS_DIR: &str = "docs/superpowers/plans";
pub const PLAN_INDEX: &str = "docs/superpowers/plans/INDEX.md";
const PLAN_SUFFIXES: [&str; 2] = [".md", ".html"];
const PATH_PREFIXES: [&str; 9] = [
    "tools/",
    "scripts/",
    "docs/",
    "native/linux/host/",
    "native/linux/loader/",
    "gpu/",
    "native/macos/kexts/",
    "tests/",
    "xnu/",
];
const PLACEHOLDER_CHARS: [char; 8] = ['*', '?', '<', '>', '{', '}', '$', '…'];

/// `git -c safe.directory=*`: the trees are often another user's.
pub fn git() -> Command {
    let mut c = Command::new("git");
    c.args(["-c", "safe.directory=*"]);
    c
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Run,
    Commit,
    Path,
    Plan,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Run => "run",
            Kind::Commit => "commit",
            Kind::Path => "path",
            Kind::Plan => "plan",
        }
    }
}

/// One reference: the file as it was given, its line (from 1), the kind, the text and whether what it cites exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ref {
    pub file: String,
    pub line: usize,
    pub kind: Kind,
    pub reference: String,
    pub ok: bool,
}

fn is_run_at(b: &[u8], i: usize) -> bool {
    let d = |k: usize| b.get(i + k).is_some_and(u8::is_ascii_digit);
    b.get(i) == Some(&b'2')
        && b.get(i + 1) == Some(&b'0')
        && (2..8).all(d)
        && b.get(i + 8) == Some(&b'-')
        && (9..15).all(d)
}

/// Whether `s` is a run id and nothing else (`RUN_RE.fullmatch`).
pub fn is_run_id(s: &str) -> bool {
    s.len() == 15 && is_run_at(s.as_bytes(), 0)
}

/// The run ids in a line, as (byte offset, id): not after a digit or a hyphen, not before a digit.
pub fn run_ids(line: &str) -> Vec<(usize, &str)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 15 <= b.len() {
        let before_ok = i == 0 || !(b[i - 1].is_ascii_digit() || b[i - 1] == b'-');
        if before_ok && is_run_at(b, i) && !b.get(i + 15).is_some_and(u8::is_ascii_digit) {
            out.push((i, &line[i..i + 15]));
            i += 15;
        } else {
            i += 1;
        }
    }
    out
}

/// The run id an archive-list line starts with: "<run-id><whitespace>..." of the stripped line.
pub fn archived_entry(stripped: &str) -> Option<&str> {
    let b = stripped.as_bytes();
    (b.len() > 16 && is_run_at(b, 0) && b" \t\n\r\x0b\x0c".contains(&b[15])).then(|| &stripped[..15])
}

/// The code spans of a line, as (byte offset of the content, content): a run of n backticks, at least one character,
/// a run of exactly n backticks.
fn code_spans(line: &str) -> Vec<(usize, &str)> {
    let b = line.as_bytes();
    let run_len = |i: usize| b[i..].iter().take_while(|&&c| c == b'`').count();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'`' || (i > 0 && b[i - 1] == b'`') {
            i += 1;
            continue;
        }
        let n = run_len(i);
        let mut j = i + n + 1;
        let mut close = None;
        while j < b.len() {
            if b[j] == b'`' && b[j - 1] != b'`' {
                let m = run_len(j);
                if m == n {
                    close = Some(j);
                    break;
                }
                j += m;
            } else {
                j += 1;
            }
        }
        match close {
            Some(j) => {
                out.push((i + n, &line[i + n..j]));
                i = j + n;
            }
            None => i += n,
        }
    }
    out
}

fn is_commit(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn link_target(s: &str, allow_paren: bool) -> Option<(usize, &str)> {
    let stop = |c: char| py::is_space(c) || c == '>' || (!allow_paren && c == ')');
    let lead = s.len() - s.trim_start_matches(py::is_space).len();
    let mut start = lead;
    let rest = &s[lead..];
    if rest.starts_with('<') && rest[1..].chars().next().is_some_and(|c| !stop(c)) {
        start += 1;
    }
    let len = s[start..].find(stop).unwrap_or(s.len() - start);
    (len > 0).then(|| (start, &s[start..start + len]))
}

/// The targets of the inline links of a line (`](target`), as (byte offset, target).
fn inline_links(line: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(k) = line[pos..].find("](").map(|k| k + pos) {
        match link_target(&line[k + 2..], false) {
            Some((off, t)) => {
                let start = k + 2 + off;
                out.push((start, t));
                pos = start + t.len();
            }
            None => pos = k + 1,
        }
    }
    out
}

/// The target of a reference-link definition (`[label]: target`) the line is, as (byte offset, target).
fn ref_link(line: &str) -> Option<(usize, &str)> {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    if spaces > 3 {
        return None;
    }
    let rest = line[spaces..].strip_prefix('[')?;
    let close = rest.find(']')?;
    if close == 0 {
        return None;
    }
    let after = rest[close + 1..].strip_prefix(':')?;
    let base = line.len() - after.len();
    link_target(after, true).map(|(off, t)| (base + off, t))
}

fn has_placeholder(s: &str) -> bool {
    s.contains(PLACEHOLDER_CHARS)
}

fn has_path_prefix(s: &str) -> bool {
    PATH_PREFIXES.iter().any(|p| s.starts_with(p))
}

/// The path a code span names (its first word), or None for globs and placeholders.
fn path_word(code: &str) -> Option<&str> {
    let end = code
        .find(|c: char| py::is_space(c) || matches!(c, ';' | '|' | '&'))
        .unwrap_or(code.len());
    let word = &code[..end];
    (has_path_prefix(word) && !has_placeholder(word)).then_some(word)
}

/// A path less its line suffix: :N, :N-M, or a comma-separated list of those (:43,53).
fn strip_line_suffix(word: &str) -> &str {
    if let Some(k) = word.rfind(':') {
        let lines = |part: &str| {
            let (a, b) = match part.split_once('-') {
                Some((a, b)) => (a, Some(b)),
                None => (part, None),
            };
            py::is_digits(a) && b.is_none_or(py::is_digits)
        };
        if word[k + 1..].split(',').all(lines) {
            return &word[..k];
        }
    }
    word
}

fn exists(repo: &Path, path: &str) -> bool {
    let full = repo.join(path);
    if path.ends_with('/') {
        full.is_dir()
    } else {
        full.exists()
    }
}

/// What docs/paths-moved.txt says of an old path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Moved {
    /// It moved here, or this replaced it.
    To(String),
    /// This commit removed it.
    Removed(String),
    /// A plan named it and it was never made.
    Never,
}

/// Whether a reference is ok: known now, or (a removed or never made path) only once git has said so.
enum Check {
    Known(bool),
    /// `<commit>^:<path>` must exist (a tree if `dir`) and `<commit>:<path>` must not.
    Removed {
        commit: String,
        path: String,
        dir: bool,
    },
    /// No commit of HEAD's history may touch the path.
    Never(String),
}

/// The suffixes of the sources a program cited by its built name (`tools/macos/cgprobe`) can be built from.
const PROGRAM_SOURCES: [&str; 5] = ["c", "m", "mm", "cpp", "sh"];

/// Whether `path` names a file or directory of the repository: from the root, from the citing document's directory,
/// or as a program beside its source.
fn found(repo: &Path, doc_dir: &Path, path: &str) -> bool {
    if exists(repo, path) || doc_dir != repo && exists(doc_dir, path) {
        return true;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    !name.is_empty()
        && !name.contains('.')
        && PROGRAM_SOURCES
            .iter()
            .any(|ext| repo.join(format!("{path}.{ext}")).is_file())
}

/// The entry of the list for `target`: the file's own line, else the longest directory line holding it; with the
/// part of `target` below the entry.
fn moved_entry<'a>(moved: &'a HashMap<String, Moved>, target: &'a str) -> Option<(&'a Moved, &'a str)> {
    if let Some(m) = moved.get(target) {
        return Some((m, ""));
    }
    let bare = target.strip_suffix('/').unwrap_or(target);
    if let Some(m) = moved.get(&format!("{bare}/")) {
        return Some((m, &target[bare.len()..]));
    }
    let mut cut = bare.len();
    while let Some(k) = bare[..cut].rfind('/') {
        if let Some(m) = moved.get(&bare[..=k]) {
            return Some((m, &target[k + 1..]));
        }
        cut = k;
    }
    None
}

fn path_check(repo: &Path, doc_dir: &Path, word: &str, moved: &HashMap<String, Moved>) -> Check {
    follow(repo, doc_dir, strip_line_suffix(word), moved, 0)
}

/// How many "<old> <new>" lines one reference may pass through (a path moved, then moved or removed again).
const MAX_MOVES: usize = 8;

fn follow(repo: &Path, doc_dir: &Path, target: &str, moved: &HashMap<String, Moved>, moves: usize) -> Check {
    if found(repo, doc_dir, target) {
        return Check::Known(true);
    }
    match moved_entry(moved, target) {
        None => Check::Known(false),
        Some((Moved::To(new), rest)) => {
            let new = if rest.is_empty() {
                new.clone()
            } else {
                format!("{new}{rest}")
            };
            if moves + 1 >= MAX_MOVES {
                return Check::Known(exists(repo, &new));
            }
            follow(repo, repo, &new, moved, moves + 1)
        }
        Some((Moved::Removed(commit), _)) => Check::Removed {
            commit: commit.clone(),
            path: target.trim_end_matches('/').to_string(),
            dir: target.ends_with('/'),
        },
        Some((Moved::Never, _)) => Check::Never(target.trim_end_matches('/').to_string()),
    }
}

fn is_url(t: &str) -> bool {
    let mut cs = t.chars();
    if !cs.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    for c in cs {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) {
            return false;
        }
    }
    false
}

/// The repository path of the plan file that t, relative to INDEX.md's directory, names.
fn plan_rel(t: &str) -> Option<String> {
    if t.is_empty() || t.starts_with('/') || is_url(t) {
        return None;
    }
    let rel = py::normpath(&format!("{PLANS_DIR}/{t}"));
    (rel.starts_with(&format!("{PLANS_DIR}/")) && PLAN_SUFFIXES.iter().any(|s| rel.ends_with(s))).then_some(rel)
}

/// `urllib.parse.unquote`.
fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let (Some(h), Some(l)) = (b.get(i + 1).and_then(|&c| hex(c)), b.get(i + 2).and_then(|&c| hex(c))) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The plan file a link in INDEX.md points to, or None if it is no plan.
fn plan_link(target: &str) -> Option<String> {
    let t = target.split('#').next().unwrap_or("");
    let t = t.split('?').next().unwrap_or("");
    plan_rel(&unquote(t))
}

/// The plan file a code span in INDEX.md names, or None if it is no plan. A span starting docs/superpowers/plans/
/// is read from the repository root, one with no repository prefix (a bare file name) relative to INDEX.md, as a
/// link would be.
fn plan_name(code: &str) -> Option<String> {
    if code.chars().any(py::is_space) || has_placeholder(code) {
        return None;
    }
    if let Some(rest) = code.strip_prefix(&format!("{PLANS_DIR}/")) {
        return plan_rel(rest);
    }
    if has_path_prefix(code) {
        None
    } else {
        plan_rel(code)
    }
}

fn line_error(path: &Path, n: usize, what: &str, got: &str) -> String {
    format!("{}:{n}: expected '{what}', got {got:?}", path.display())
}

/// The run ids listed in docs/runs-archived.txt of the repository (none if the file is absent).
pub fn load_archived(repo: &Path) -> Result<BTreeSet<String>, String> {
    let path = repo.join(ARCHIVED_LIST);
    let text = match py::read_strict(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut ids = BTreeSet::new();
    for (n, line) in text.split('\n').enumerate() {
        let s = py::strip(line);
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        match archived_entry(s) {
            Some(id) => ids.insert(id.to_string()),
            None => return Err(line_error(&path, n + 1, "<run-id> <where it went>", s)),
        };
    }
    Ok(ids)
}

/// Old path -> where it went, from docs/paths-moved.txt of the repository (none if the file is absent).
pub fn load_moved(repo: &Path) -> Result<HashMap<String, Moved>, String> {
    let path = repo.join(MOVED_LIST);
    let text = match py::read_strict(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut moved = HashMap::new();
    for (n, line) in text.split('\n').enumerate() {
        let s = py::strip(line);
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        let entry = match py::split(s)[..] {
            [old, "never"] => (old, Moved::Never),
            [old, new] if new != "-" && old.ends_with('/') == new.ends_with('/') => (old, Moved::To(new.to_string())),
            [old, "-", commit] if is_commit(commit) => (old, Moved::Removed(commit.to_string())),
            _ => {
                return Err(line_error(
                    &path,
                    n + 1,
                    "<old path> <new path>', '<old path> - <commit>' or '<path> never",
                    s,
                ))
            }
        };
        moved.insert(entry.0.to_string(), entry.1);
    }
    Ok(moved)
}

/// The shas listed in docs/commits-elsewhere.txt of the repository (none if the file is absent).
pub fn load_elsewhere(repo: &Path) -> Result<Vec<String>, String> {
    let path = repo.join(ELSEWHERE_LIST);
    let text = match py::read_strict(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut shas = Vec::new();
    for (n, line) in text.split('\n').enumerate() {
        let s = py::strip(line);
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        match py::split(s)[..] {
            [sha, _, ..] if is_commit(sha) => shas.push(sha.to_string()),
            _ => return Err(line_error(&path, n + 1, "<sha> <where it is>", s)),
        }
    }
    Ok(shas)
}

fn checked_runs_dirs(cwd: &Path, runs_dirs: &[String]) -> Result<Vec<PathBuf>, String> {
    runs_dirs
        .iter()
        .map(|d| {
            let p = cwd.join(d);
            if p.is_dir() {
                Ok(p)
            } else {
                Err(format!("runs dir not found: {d}"))
            }
        })
        .collect()
}

fn run_exists(id: &str, runs_dirs: &[PathBuf]) -> bool {
    runs_dirs.iter().any(|d| d.join(id).exists())
}

/// The type git gives each object name (`git cat-file --batch-check`), or None if it names nothing.
fn object_types(repo: &Path, names: &[String]) -> Result<Vec<Option<String>>, String> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let fail = |e: &dyn std::fmt::Display| format!("git cat-file failed in {}: {e}", repo.display());
    let mut child = git()
        .arg("-C")
        .arg(repo)
        .args(["cat-file", "--batch-check"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| fail(&e))?;
    let input: String = names.iter().map(|s| format!("{s}\n")).collect();
    let mut stdin = child.stdin.take().expect("piped stdin");
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = child.wait_with_output().map_err(|e| fail(&e))?;
    let _ = writer.join();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    if !out.status.success() || lines.len() != names.len() {
        return Err(fail(&String::from_utf8_lossy(&out.stderr).trim()));
    }
    // "<sha> <type> <size>", or "<name> missing" / "<name> ambiguous"; a name may hold spaces, so read from the end.
    Ok(lines
        .iter()
        .map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            match w[..] {
                [.., t, size] if size.bytes().all(|b| b.is_ascii_digit()) => Some(t.to_string()),
                _ => None,
            }
        })
        .collect())
}

/// Whether a commit of HEAD's history touches `path`.
fn touched(repo: &Path, path: &str) -> Result<bool, String> {
    let out = git()
        .arg("-C")
        .arg(repo)
        .args(["rev-list", "-1", "HEAD", "--", path])
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("git rev-list failed in {}: {e}", repo.display()))?;
    if !out.status.success() {
        return Err(format!(
            "git rev-list failed in {}: {}",
            repo.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(!out.stdout.is_empty())
}

/// Whether each hex string names a commit of the repository.
fn commits(repo: &Path, shas: &BTreeSet<String>) -> Result<HashMap<String, bool>, String> {
    let names: Vec<String> = shas.iter().map(|s| format!("{s}^{{commit}}")).collect();
    let types = object_types(repo, &names)?;
    Ok(shas
        .iter()
        .zip(types)
        .map(|(s, t)| (s.clone(), t.as_deref() == Some("commit")))
        .collect())
}

/// Every run, commit, path and plan reference in the files, in order (by line, then by column), each with whether
/// the evidence it cites exists. Files and runs dirs are read relative to `cwd`; `Ref::file` is the name as given.
pub fn scan(cwd: &Path, files: &[String], runs_dirs: &[String], repo: &Path) -> Result<Vec<Ref>, String> {
    let repo = py::abspath(cwd, repo);
    let runs_dirs = checked_runs_dirs(cwd, runs_dirs)?;
    let archived = load_archived(&repo)?;
    let moved = load_moved(&repo)?;
    let elsewhere = load_elsewhere(&repo)?;
    let mut removed: Vec<(usize, String, String, bool)> = Vec::new();
    let mut never: Vec<(usize, String)> = Vec::new();
    let index = py::realpath(&repo.join(PLAN_INDEX));
    let mut run_ok: HashMap<String, bool> = HashMap::new();
    let mut results = Vec::new();
    for file in files {
        let path = cwd.join(file);
        let doc_dir = py::abspath(cwd, path.parent().unwrap_or(cwd));
        let is_index = py::realpath(&path) == index;
        let text = py::read_lossy(&path).map_err(|e| format!("{file}: {e}"))?;
        for (n, line) in text.split('\n').enumerate() {
            let mut found: Vec<(usize, Kind, String, Check)> = Vec::new();
            for (col, id) in run_ids(line) {
                let ok = *run_ok
                    .entry(id.to_string())
                    .or_insert_with(|| archived.contains(id) || run_exists(id, &runs_dirs));
                found.push((col, Kind::Run, id.to_string(), Check::Known(ok)));
            }
            if is_index {
                let mut links = inline_links(line);
                links.extend(ref_link(line));
                for (col, target) in links {
                    if let Some(rel) = plan_link(target) {
                        found.push((
                            col,
                            Kind::Plan,
                            target.to_string(),
                            Check::Known(repo.join(rel).is_file()),
                        ));
                    }
                }
            }
            for (col, content) in code_spans(line) {
                let code = py::strip(content);
                if is_commit(code) {
                    found.push((col, Kind::Commit, code.to_string(), Check::Known(false)));
                    continue;
                }
                if let Some(rel) = is_index.then(|| plan_name(code)).flatten() {
                    found.push((
                        col,
                        Kind::Plan,
                        code.to_string(),
                        Check::Known(repo.join(rel).is_file()),
                    ));
                    continue;
                }
                if let Some(word) = path_word(code) {
                    found.push((
                        col,
                        Kind::Path,
                        word.to_string(),
                        path_check(&repo, &doc_dir, word, &moved),
                    ));
                }
            }
            found.sort_by_key(|f| f.0);
            for (_, kind, reference, check) in found {
                let ok = match check {
                    Check::Known(ok) => ok,
                    Check::Removed { commit, path, dir } => {
                        removed.push((results.len(), commit, path, dir));
                        false
                    }
                    Check::Never(path) => {
                        never.push((results.len(), path));
                        false
                    }
                };
                results.push(Ref {
                    file: file.clone(),
                    line: n + 1,
                    kind,
                    reference,
                    ok,
                });
            }
        }
    }
    let shas: BTreeSet<String> = results
        .iter()
        .filter(|r| r.kind == Kind::Commit)
        .map(|r| r.reference.clone())
        .collect();
    let known = commits(&repo, &shas)?;
    for r in results.iter_mut().filter(|r| r.kind == Kind::Commit) {
        r.ok = known[&r.reference]
            || elsewhere
                .iter()
                .any(|e| e.starts_with(r.reference.as_str()) || r.reference.starts_with(e.as_str()));
    }
    // A removed path: in the commit's first parent (a tree if a directory was cited), not in the commit; a program
    // cited by its built name, by its source.
    let variants = |p: &str, dir: bool| -> Vec<String> {
        let mut v = vec![p.to_string()];
        let name = p.rsplit('/').next().unwrap_or(p);
        if !dir && !name.contains('.') {
            v.extend(PROGRAM_SOURCES.iter().map(|ext| format!("{p}.{ext}")));
        }
        v
    };
    let mut names: Vec<String> = Vec::new();
    for (_, c, p, dir) in &removed {
        for v in variants(p, *dir) {
            names.push(format!("{c}^:{v}"));
            names.push(format!("{c}:{v}"));
        }
    }
    let types = object_types(&repo, &names)?;
    let mut types = types.chunks(2);
    for (i, _, p, dir) in &removed {
        let (mut before, mut after) = (false, false);
        for (k, _) in variants(p, *dir).iter().enumerate() {
            let t = types.next().expect("two answers per name");
            before |= match &t[0] {
                Some(t) => k > 0 || !*dir || t == "tree",
                None => false,
            };
            after |= t[1].is_some();
        }
        results[*i].ok = before && !after;
    }
    // Never made: no commit of HEAD's history touches the path.
    let mut untouched: HashMap<String, bool> = HashMap::new();
    for (i, path) in never {
        let ok = match untouched.get(&path) {
            Some(&ok) => ok,
            None => {
                let ok = !touched(&repo, &path)?;
                untouched.insert(path, ok);
                ok
            }
        };
        results[i].ok = ok;
    }
    Ok(results)
}

/// The sorted run ids that the results reference and that exist in one of the runs dirs.
pub fn protected_runs(cwd: &Path, results: &[Ref], runs_dirs: &[String]) -> Result<Vec<String>, String> {
    let dirs = checked_runs_dirs(cwd, runs_dirs)?;
    let ids: BTreeSet<&str> = results
        .iter()
        .filter(|r| r.kind == Kind::Run)
        .map(|r| r.reference.as_str())
        .collect();
    Ok(ids
        .into_iter()
        .filter(|i| run_exists(i, &dirs))
        .map(String::from)
        .collect())
}

/// The top of the git repository holding `start` (relative to `cwd`).
pub fn repo_root(cwd: &Path, start: &Path) -> Result<PathBuf, String> {
    let out = git()
        .current_dir(cwd)
        .arg("-C")
        .arg(start)
        .args(["rev-parse", "--show-toplevel"])
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => Ok(PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())),
        _ => Err(format!(
            "not in a git repository: {} (give --repo DIR)",
            cwd.join(start).display()
        )),
    }
}

/// A clap error, printed where clap prints it: help on stdout (0), a usage error on stderr (2).
pub fn clap_exit(e: clap::Error, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let text = e.render().to_string();
    if e.use_stderr() {
        let _ = write!(err, "{text}");
        2
    } else {
        let _ = write!(out, "{text}");
        0
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "cargo xtask docs evidence",
    args_override_self = true,
    about = "Check the evidence that docs cite: run ids, commits, repository paths and plans",
    long_about = "Check the evidence that docs cite: run ids, commits, repository paths and plans (the rules: \
                  crates/runs/src/evidence.rs). Prints one line per dangling reference, \"<file>:<line>\\t<kind>\\t\
                  <ref>\", then \"DANGLING <n>\"; exits 0 if n is 0, 1 if not, 2 on a usage or I/O error."
)]
struct Args {
    /// A directory of run outputs (<DIR>/<run-id>); may be given more than once
    #[arg(long = "runs", value_name = "DIR")]
    runs: Vec<String>,
    /// The repository the references are resolved in (default: the one holding the cwd)
    #[arg(long, value_name = "DIR")]
    repo: Option<String>,
    /// Print the referenced run ids that exist in a --runs dir instead of the dangling references
    #[arg(long, requires = "runs")]
    protect_list: bool,
    #[arg(required = true, value_name = "FILE")]
    files: Vec<String>,
}

/// `cargo xtask docs evidence ARGS`, in `cwd`; returns the exit status.
pub fn main(args: &[String], cwd: &Path, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match Args::try_parse_from(
        std::iter::once("cargo xtask docs evidence".to_string()).chain(args.iter().cloned()),
    ) {
        Ok(a) => a,
        Err(e) => return clap_exit(e, out, err),
    };
    match run(&args, cwd, out, err) {
        Ok(rc) => rc,
        Err(e) => {
            let _ = writeln!(err, "error: {e}");
            2
        }
    }
}

fn run(args: &Args, cwd: &Path, out: &mut dyn Write, err: &mut dyn Write) -> Result<i32, String> {
    let repo = repo_root(cwd, Path::new(args.repo.as_deref().unwrap_or(".")))?;
    let results = scan(cwd, &args.files, &args.runs, &repo)?;
    let index = py::realpath(&repo.join(PLAN_INDEX));
    if args.files.iter().any(|f| py::realpath(&cwd.join(f)) == index) && !results.iter().any(|r| r.kind == Kind::Plan) {
        let _ = writeln!(
            err,
            "warning: {PLAN_INDEX} names no plan file; the plan rule checked nothing"
        );
    }
    if args.protect_list {
        for id in protected_runs(cwd, &results, &args.runs)? {
            let _ = writeln!(out, "{id}");
        }
        return Ok(0);
    }
    let dangling: Vec<&Ref> = results.iter().filter(|r| !r.ok).collect();
    for r in &dangling {
        let _ = writeln!(out, "{}:{}\t{}\t{}", r.file, r.line, r.kind.as_str(), r.reference);
    }
    let _ = writeln!(out, "DANGLING {}", dangling.len());
    Ok(if dangling.is_empty() { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_spans_pair_runs_of_the_same_length() {
        assert_eq!(code_spans("`a` and ``b ` c`` and `"), vec![(1, "a"), (10, "b ` c")]);
        assert_eq!(code_spans("``"), vec![]);
        assert_eq!(code_spans("` `x"), vec![(1, " ")]);
        assert_eq!(code_spans("```a``b```"), vec![(3, "a``b")]);
    }

    #[test]
    fn links_and_line_suffixes() {
        assert_eq!(
            inline_links("[a](x.md) [b]( <y.md>) [c](<)"),
            vec![(4, "x.md"), (16, "y.md"), (27, "<")]
        );
        assert_eq!(ref_link("   [r]: <a.html> x"), Some((9, "a.html")));
        assert_eq!(ref_link("    [r]: a.html"), None);
        assert_eq!(ref_link("[]: a.html"), None);
        assert_eq!(strip_line_suffix("tools/a.py:3-9"), "tools/a.py");
        assert_eq!(strip_line_suffix("tools/a.py:1:2"), "tools/a.py:1");
        assert_eq!(strip_line_suffix("tools/a.py:x"), "tools/a.py:x");
        assert_eq!(unquote("a%20b%zz%2"), "a b%zz%2");
    }
}
