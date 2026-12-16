// SPDX-License-Identifier: GPL-2.0-only
//! Move old runs out of the runs directory by the retention rule (ADR 0012 D6), never a protected one
//! (`cargo xtask runs archive`; moved from tools/docs/archive_runs.py, with the same rule, output and exit status).
//!
//! The rule keeps, and every other run directory is moved to `--dest`:
//!
//! - **baseline**: the run docs/baseline.md of the repository names as the current milestone, in the line
//!   "**Run `<id>` is the current milestone.**"; always kept, with or without `--include-cited`. If the file is
//!   missing, or names no such run id or more than one, nothing is planned or changed (exit 2).
//! - **newest**: the `--keep` newest runs (by run id, which is the run's start time; default 10).
//! - **protected**: every run that a doc of the repository cites and that is in the runs dir ([`crate::evidence`]
//!   over all the docs, i.e. every *.md and *.html file in the repository's working tree: tracked, or untracked and
//!   not ignored); not with `--include-cited`.
//! - **extra**: the ids given with `--protect`.
//! - **in use**: a run whose directory holds a file named armed (armed.* does not count), that a runq job in
//!   running/ or pending/ names in its cwd= or cmd=, or whose id is at or after the start of a running job
//!   (started=, else submitted=, else the job file's mtime), as that job may have made it.
//!
//! Without `--apply` it prints the plan and changes nothing. With `--apply` it moves the runs one at a time, oldest
//! first: copy to `<dest>/.<id>.archive-tmp` (each file's sha256 taken as it is read), compare the copy with the
//! source (the same paths, types, file sizes and link targets, and the source unchanged meanwhile), hash every copied
//! file again and compare, rename the copy to `<dest>/<id>`, then delete the source. A run's log archive store
//! (`<runs>/../shared/uuidtext`) is mirrored into the destination's first ([`crate::logarchive::mirror_refs`]).
//! Each moved id gets the line "<id> <dest>/<id>（移动于 <date>[，<note>]）" in docs/runs-archived.txt (the list
//! the evidence check reads), with <dest> written as `$BERINGIA_ARCHIVE/...` when it is under the directory that
//! variable names, so the list does not hold one machine's paths (docs/development/layout.md): a line already there
//! for the id is replaced, never repeated. The first failure stops the moves; the runs moved before it stay
//! recorded.
//!
//! With `--include-cited` a run that the docs cite is no longer kept for that reason alone: it moves unless it is
//! the baseline, one of the newest, an extra or in use. Its citations stay valid, because the evidence check accepts
//! an id that docs/runs-archived.txt lists, and every move writes that line (ADR 0012 D6; the disk-relief brief's
//! second step).
//!
//! With run ids as arguments only those are moved, and only if the rule would move them: an id the rule keeps is
//! refused (exit 1) and nothing is changed.
//!
//! `--dest` is made if it is missing, but never its parent, the archive root: a missing root is a drive not plugged
//! in or a typo, and nothing is planned or changed (exit 2). A `--dest` under /mnt/<x>/ must also be on that drive:
//! /mnt/<x> must be a mount point. Without its drive /mnt/e is a plain, empty directory of WSL's own disk, and runs
//! "archived" there would stay in the distribution's virtual disk on C:.
//!
//! Exit status: 0 done (or the plan printed), 1 refused, 2 usage or I/O error before any change, 3 a failure once
//! moving has begun: a move failed, the next run did not fit in `--dest`, the runq queue could not be read, or the
//! archive list could not be written (each run moved before it is recorded, or else named on stderr with its line).
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use clap::Parser;
use sha2::{Digest, Sha256};

use crate::evidence::{self, git, ARCHIVED_LIST};
use crate::{logarchive, py};

pub const BASELINE_DOC: &str = "docs/baseline.md";
/// Bytes left free in `--dest` after each copy.
pub const RESERVE: u64 = 1 << 30;
const CHUNK: usize = 8 << 20;

/// One runq job in running/ or pending/: its file name, cwd=, cmd=, and for a running job the run id of the moment it
/// started (started=, else submitted=, else its file's mtime: never later).
#[derive(Clone, Debug)]
pub struct Job {
    pub name: String,
    pub cwd: String,
    pub cmd: String,
    pub since: Option<String>,
}

/// How much a path's file system has free.
pub type FreeBytes = Box<dyn Fn(&Path) -> io::Result<u64>>;
/// Whether a path is a mount point.
pub type IsMount = Box<dyn Fn(&Path) -> bool>;
/// The jobs of a runq queue.
pub type ReadJobs = Box<dyn Fn(&Path) -> Result<Vec<Job>, String>>;
/// Writes a run's line into the archive list (list, run id, line).
pub type Record = Box<dyn Fn(&Path, &str, &str) -> io::Result<()>>;
/// Looks at a file right after it is copied (source, copy).
pub type Copied = Box<dyn Fn(&Path, &Path)>;

/// What the tool does to the world that a test replaces: the free space, whether a path is a mount point, reading
/// the runq queue, writing the archive list, and a look at each file right after it is copied.
pub struct Hooks {
    pub free_bytes: FreeBytes,
    pub is_mount: IsMount,
    pub jobs: ReadJobs,
    pub record: Record,
    pub copied: Copied,
}

impl Default for Hooks {
    fn default() -> Self {
        Hooks {
            free_bytes: Box::new(py::free_bytes),
            is_mount: Box::new(py::ismount),
            jobs: Box::new(read_jobs),
            record: Box::new(record),
            copied: Box::new(|_, _| {}),
        }
    }
}

/// Where the tool runs: its working directory, `$BERINGIA_ARCHIVE`, the default `--runq`, the directory WSL mounts
/// Windows' drives in (/mnt) and the hooks.
pub struct Ctx {
    pub cwd: PathBuf,
    pub archive_var: Option<String>,
    pub default_runq: String,
    pub mount_root: PathBuf,
    pub hooks: Hooks,
}

impl Ctx {
    /// The process's: the queue r0/runq.sh keeps is `$RUNQ_DIR`, else `$BERINGIA_WORK/runq` (BERINGIA_WORK's default
    /// ~/beringia-work, crates/core/src/rules.rs).
    pub fn from_process() -> io::Result<Ctx> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let work = var("BERINGIA_WORK").unwrap_or_else(|| format!("{}/beringia-work", var("HOME").unwrap_or_default()));
        Ok(Ctx {
            cwd: std::env::current_dir()?,
            archive_var: var("BERINGIA_ARCHIVE"),
            default_runq: var("RUNQ_DIR").unwrap_or_else(|| format!("{work}/runq")),
            mount_root: PathBuf::from("/mnt"),
            hooks: Hooks::default(),
        })
    }
}

enum Fail {
    Refused(String),
    Usage(String),
}

impl From<String> for Fail {
    fn from(s: String) -> Fail {
        Fail::Usage(s)
    }
}

fn io_err(p: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |e| format!("{}: {e}", p.display())
}

/// A move that failed; `moved` when the verified copy is in place (the run counts as moved).
#[derive(Debug)]
pub struct MoveError {
    pub msg: String,
    pub moved: bool,
}

impl MoveError {
    fn new(msg: impl Into<String>) -> MoveError {
        MoveError {
            msg: msg.into(),
            moved: false,
        }
    }
}

impl std::fmt::Display for MoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl From<String> for MoveError {
    fn from(s: String) -> MoveError {
        MoveError::new(s)
    }
}

/// Every *.md and *.html file in the repository's working tree, tracked or untracked and not ignored.
pub fn doc_files(repo: &Path) -> Result<Vec<PathBuf>, String> {
    let out = git()
        .arg("-C")
        .arg(repo)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "*.md",
            "*.html",
        ])
        .output()
        .map_err(|e| format!("git ls-files failed in {}: {e}", repo.display()))?;
    if !out.status.success() {
        return Err(format!(
            "git ls-files failed in {}: {}",
            repo.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let names: BTreeSet<String> = String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect();
    Ok(names.iter().map(|n| repo.join(n)).filter(|p| p.is_file()).collect())
}

/// The run ids of the lines "**Run `<id>` is the current milestone.**" in the text.
fn milestones(text: &str) -> BTreeSet<String> {
    const HEAD: &str = "**Run `";
    const TAIL: &str = "` is the current milestone.**";
    let mut ids = BTreeSet::new();
    let mut pos = 0;
    while let Some(k) = text[pos..].find(HEAD).map(|k| k + pos) {
        let id = k + HEAD.len();
        match text.get(id..id + 15) {
            Some(rid) if evidence::is_run_id(rid) && text[id + 15..].starts_with(TAIL) => {
                ids.insert(rid.to_string());
                pos = id + 15 + TAIL.len();
            }
            _ => pos = k + 1,
        }
    }
    ids
}

/// The run id docs/baseline.md names as the current milestone. Unless it names exactly one this is an error: the
/// baseline is always kept, so without it nothing may be planned (fail closed).
pub fn baseline_run(repo: &Path) -> Result<String, String> {
    let path = repo.join(BASELINE_DOC);
    let text = match py::read_strict(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(format!(
                "{} not found: the baseline run is always kept, so nothing is planned without it",
                path.display()
            ))
        }
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let ids: Vec<String> = milestones(&text).into_iter().collect();
    if ids.len() != 1 {
        let joined = if ids.is_empty() { "-".to_string() } else { ids.join(" ") };
        return Err(format!(
            "{} names {} baseline run ({joined}) in a line \"**Run `<id>` is the current milestone.**\"; the baseline \
             is always kept, so nothing is planned without exactly one",
            path.display(),
            if ids.is_empty() { "no" } else { "more than one" },
        ));
    }
    Ok(ids.into_iter().next().unwrap_or_default())
}

/// (ids, number of docs): the runs that the docs cite and that are in the runs dir.
pub fn protect_list(repo: &Path, runs_dir: &Path) -> Result<(Vec<String>, usize), String> {
    let files: Vec<String> = doc_files(repo)?.iter().map(|p| p.display().to_string()).collect();
    let runs = [runs_dir.display().to_string()];
    let results = evidence::scan(repo, &files, &runs, repo)?;
    Ok((evidence::protected_runs(repo, &results, &runs)?, files.len()))
}

/// (run ids, other names) of the entries of the runs dir; a run is a directory named by a run id.
pub fn list_runs(runs_dir: &Path) -> io::Result<(Vec<String>, Vec<String>)> {
    let mut names: Vec<String> = fs::read_dir(runs_dir)?
        .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<io::Result<_>>()?;
    names.sort();
    let (mut runs, mut others) = (Vec::new(), Vec::new());
    for name in names {
        let is_dir = fs::symlink_metadata(runs_dir.join(&name)).is_ok_and(|m| m.is_dir());
        if evidence::is_run_id(&name) && is_dir {
            runs.push(name);
        } else {
            others.push(name);
        }
    }
    Ok((runs, others))
}

/// Every job in runq's running/ and pending/ (a file that just moved on is left out). A queue without running/ is an
/// error, not an idle queue.
pub fn read_jobs(runq: &Path) -> Result<Vec<Job>, String> {
    if !runq.join("running").is_dir() {
        return Err(format!(
            "no runq queue at {} (no running/); give --runq DIR",
            runq.display()
        ));
    }
    let mut jobs = Vec::new();
    for state in ["running", "pending"] {
        let d = runq.join(state);
        if !d.is_dir() {
            continue;
        }
        let mut names: Vec<String> = fs::read_dir(&d)
            .map_err(io_err(&d))?
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<_>>()
            .map_err(io_err(&d))?;
        names.sort();
        for name in names {
            if name.starts_with('.') || name.ends_with(".tmp") {
                continue;
            }
            let path = d.join(&name);
            let text = match py::read_lossy(&path) {
                Ok(t) => t,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // pending -> running -> done
                Err(e) => return Err(format!("{}: {e}", path.display())),
            };
            let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
            for line in text.split_inclusive('\n') {
                if let Some((k, v)) = line.strip_suffix('\n').unwrap_or(line).split_once('=') {
                    fields.entry(k).or_insert(v);
                }
            }
            let mut since = None;
            if state == "running" {
                let t = ["started", "submitted"]
                    .iter()
                    .find_map(|k| fields.get(k).filter(|v| py::is_digits(v)));
                let secs = match t {
                    Some(v) => v.parse::<i64>().map_err(|e| format!("{}: {e}", path.display()))?,
                    None => match fs::metadata(&path) {
                        Ok(m) => m.mtime(),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                        Err(e) => return Err(format!("{}: {e}", path.display())),
                    },
                };
                since = Some(py::local_time(secs, true).map_err(|e| e.to_string())?);
            }
            jobs.push(Job {
                name: name.clone(),
                cwd: fields.get("cwd").unwrap_or(&"").to_string(),
                cmd: fields.get("cmd").unwrap_or(&"").to_string(),
                since,
            });
        }
    }
    Ok(jobs)
}

/// Why the run is in use, or None.
pub fn in_use(runs_dir: &Path, run_id: &str, jobs: &[Job]) -> Option<String> {
    if fs::symlink_metadata(runs_dir.join(run_id).join("armed")).is_ok() {
        return Some("in use (armed)".into());
    }
    for j in jobs {
        if j.cwd.contains(run_id) || j.cmd.contains(run_id) {
            return Some(format!("in use (runq job {})", j.name));
        }
        if let Some(since) = &j.since {
            if run_id >= since.as_str() {
                // the job may have made it, armed or not
                return Some(format!("in use (made since runq job {} started at {since})", j.name));
            }
        }
    }
    None
}

/// The reasons to keep each run; none means move it. The baseline is always kept. With `include_cited`, being cited
/// by the docs (in `protected`) is no reason to keep a run.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    runs: &[String],
    keep: usize,
    baseline: &str,
    protected: &BTreeSet<String>,
    extra: &BTreeSet<String>,
    runs_dir: &Path,
    jobs: &[Job],
    include_cited: bool,
) -> BTreeMap<String, Vec<String>> {
    let newest: BTreeSet<&String> = runs[runs.len().saturating_sub(keep)..].iter().collect();
    let mut reasons = BTreeMap::new();
    for rid in runs {
        let mut why = Vec::new();
        if rid == baseline {
            why.push("baseline".to_string());
        }
        if newest.contains(rid) {
            why.push("newest".into());
        }
        if protected.contains(rid) && !include_cited {
            why.push("protected".into());
        }
        if extra.contains(rid) {
            why.push("extra".into());
        }
        if let Some(u) = in_use(runs_dir, rid, jobs) {
            why.push(u);
        }
        reasons.insert(rid.clone(), why);
    }
    reasons
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Dir,
    Link,
    File,
}

/// (relative path, kind, path) of everything under top, a directory before what it holds.
fn entries(top: &Path) -> Result<Vec<(PathBuf, EntryKind, PathBuf)>, MoveError> {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let dir = top.join(&rel);
        let mut items: Vec<fs::DirEntry> = fs::read_dir(&dir)
            .map_err(io_err(&dir))?
            .collect::<io::Result<_>>()
            .map_err(io_err(&dir))?;
        items.sort_by_key(|e| e.file_name());
        for e in items {
            let r = rel.join(e.file_name());
            let t = e.file_type().map_err(io_err(&e.path()))?;
            let kind = if t.is_symlink() {
                EntryKind::Link
            } else if t.is_dir() {
                stack.push(r.clone());
                EntryKind::Dir
            } else if t.is_file() {
                EntryKind::File
            } else {
                return Err(MoveError::new(format!(
                    "{}: not a file, directory or symlink",
                    e.path().display()
                )));
            };
            out.push((r, kind, e.path()));
        }
    }
    Ok(out)
}

#[derive(Debug, PartialEq, Eq)]
enum Entry {
    Dir,
    Link(PathBuf),
    File(u64),
}

/// Everything under top: a directory, a link's target, a file's size.
fn manifest(top: &Path) -> Result<BTreeMap<PathBuf, Entry>, MoveError> {
    let mut m = BTreeMap::new();
    for (rel, kind, path) in entries(top)? {
        let e = match kind {
            EntryKind::Dir => Entry::Dir,
            EntryKind::Link => Entry::Link(fs::read_link(&path).map_err(io_err(&path))?),
            EntryKind::File => Entry::File(fs::symlink_metadata(&path).map_err(io_err(&path))?.len()),
        };
        m.insert(rel, e);
    }
    Ok(m)
}

/// (files, bytes) of a manifest.
fn totals(m: &BTreeMap<PathBuf, Entry>) -> (u64, u64) {
    m.values().fold((0, 0), |(n, b), e| match e {
        Entry::File(s) => (n + 1, b + s),
        _ => (n, b),
    })
}

/// (files, bytes) under a run directory.
pub fn run_size(dir: &Path) -> Result<(u64, u64), String> {
    Ok(totals(&manifest(dir).map_err(|e| e.msg)?))
}

fn hex(h: Sha256) -> String {
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Copies one file (data and times) to the new file dst; returns the sha256 of the data read from src.
fn copy_file(src: &Path, dst: &Path) -> io::Result<String> {
    let mut fi = fs::File::open(src)?;
    let mut fo = fs::OpenOptions::new().write(true).create_new(true).open(dst)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = fi.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        fo.write_all(&buf[..n])?;
    }
    drop(fo);
    py::copystat(src, dst)?;
    Ok(hex(h))
}

/// Copies src to the new directory dst; returns the sha256 of each file, by relative path.
fn copy_tree(src: &Path, dst: &Path, hooks: &Hooks) -> Result<BTreeMap<PathBuf, String>, MoveError> {
    let ioe = |p: &Path, e: io::Error| MoveError::new(format!("{}: {e}", p.display()));
    fs::create_dir(dst).map_err(|e| ioe(dst, e))?;
    let mut digests = BTreeMap::new();
    let mut dirs = Vec::new();
    for (rel, kind, path) in entries(src)? {
        let out = dst.join(&rel);
        match kind {
            EntryKind::Dir => {
                fs::create_dir(&out).map_err(|e| ioe(&out, e))?;
                dirs.push((path, out));
            }
            EntryKind::Link => {
                let target = fs::read_link(&path).map_err(|e| ioe(&path, e))?;
                std::os::unix::fs::symlink(target, &out).map_err(|e| ioe(&out, e))?;
            }
            EntryKind::File => {
                digests.insert(rel, copy_file(&path, &out).map_err(|e| ioe(&path, e))?);
                (hooks.copied)(&path, &out);
            }
        }
    }
    for (s, d) in dirs.iter().rev() {
        py::copystat(s, d).map_err(|e| ioe(d, e))?;
    }
    py::copystat(src, dst).map_err(|e| ioe(dst, e))?;
    Ok(digests)
}

/// Copies, verifies and deletes one run; returns (files, bytes).
pub fn move_run(
    runs_dir: &Path,
    dest: &Path,
    run_id: &str,
    hooks: &Hooks,
    out: &mut dyn Write,
) -> Result<(u64, u64), MoveError> {
    if dest.file_name().is_none_or(|n| n != "runs") {
        return Err(MoveError::new(format!(
            "--dest must be a runs directory, not {}",
            dest.display()
        )));
    }
    let src = runs_dir.join(run_id);
    let fin = dest.join(run_id);
    let tmp = dest.join(format!(".{run_id}.archive-tmp"));
    if fs::symlink_metadata(&fin).is_ok() {
        return Err(MoveError::new(format!("{} exists already", fin.display())));
    }
    if fs::symlink_metadata(&tmp).is_ok() {
        let _ = writeln!(
            out,
            "removing the unfinished copy {} of an earlier attempt",
            tmp.display()
        );
        fs::remove_dir_all(&tmp).map_err(io_err(&tmp))?;
    }
    let before = manifest(&src)?;
    let (files, size) = totals(&before);
    let src_store = logarchive::store_for_runs_root(runs_dir);
    let dst_store = logarchive::store_for_runs_root(dest);
    let mirror_err = |e: String| MoveError::new(format!("{run_id}: refs cannot be mirrored: {e}"));
    let mirror_bytes = logarchive::refs_missing_bytes(&src, &src_store, &dst_store).map_err(mirror_err)?;
    let free = (hooks.free_bytes)(dest).map_err(io_err(dest))?;
    if free < size + mirror_bytes + RESERVE {
        return Err(MoveError::new(format!(
            "not enough space in {} for {run_id}: {} bytes needed, {free} free (keeping {RESERVE} free)",
            dest.display(),
            size + mirror_bytes
        )));
    }
    logarchive::mirror_refs(&src, &src_store, &dst_store).map_err(mirror_err)?;
    let copied = (|| {
        let digests = copy_tree(&src, &tmp, hooks)?;
        if manifest(&tmp)? != before {
            return Err(MoveError::new(format!(
                "the copy of {run_id} differs from the source (paths, types, sizes or links)"
            )));
        }
        if manifest(&src)? != before {
            return Err(MoveError::new(format!("{run_id} changed during the copy")));
        }
        for (rel, digest) in &digests {
            let p = tmp.join(rel);
            if logarchive::sha256_file(&p).map_err(io_err(&p))? != *digest {
                return Err(MoveError::new(format!(
                    "{run_id}/{}: the copy's sha256 differs from the source's",
                    rel.display()
                )));
            }
        }
        fs::rename(&tmp, &fin).map_err(|e| MoveError::new(format!("copying {run_id}: {e}")))
    })();
    if let Err(e) = copied {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::remove_dir_all(&src) {
        return Err(MoveError {
            msg: format!(
                "{run_id} is copied and verified at {}, but deleting {} failed: {e}",
                fin.display(),
                src.display()
            ),
            moved: true,
        });
    }
    Ok((files, size))
}

/// Puts line into the archive list as the one line of run_id: replaces the first, drops the others.
pub fn record(list: &Path, run_id: &str, line: &str) -> io::Result<()> {
    let text = match py::read_strict(list) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() != Some(&"") {
        lines.push("");
    }
    let mut out: Vec<&str> = Vec::new();
    let mut done = false;
    for ln in &lines[..lines.len() - 1] {
        let s = py::strip(ln);
        if !s.starts_with('#') && evidence::archived_entry(s) == Some(run_id) {
            if !done {
                out.push(line);
                done = true;
            }
            continue;
        }
        out.push(ln);
    }
    if !done {
        out.push(line);
    }
    let mut tmp = list.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, out.join("\n") + "\n")?;
    if let Ok(m) = fs::metadata(list) {
        fs::set_permissions(&tmp, fs::Permissions::from_mode(m.mode() & 0o7777))?;
    }
    fs::rename(&tmp, list)
}

/// path as docs/runs-archived.txt writes it: $BERINGIA_ARCHIVE/<rest> when it is under $BERINGIA_ARCHIVE.
pub fn shown_path(path: &Path, archive_var: Option<&str>) -> String {
    let Some(archive) = archive_var.filter(|a| !a.is_empty()) else {
        return path.display().to_string();
    };
    let (root, real) = (py::realpath(Path::new(archive)), py::realpath(path));
    match real.strip_prefix(&root) {
        Ok(rest) if !rest.as_os_str().is_empty() => format!("$BERINGIA_ARCHIVE/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// Unless the archive root (--dest's parent) exists and, for a --dest under <mount root>/<x>/, <mount root>/<x> is
/// a mount point (its drive is there), an error.
fn check_dest(dest: &Path, ctx: &Ctx) -> Result<(), String> {
    let root = dest.parent().unwrap_or(Path::new("/"));
    if !root.is_dir() {
        return Err(format!(
            "the archive root {} does not exist (is its drive plugged in?); nothing is made there: make it by hand if \
             it is meant to be new",
            root.display()
        ));
    }
    if let Ok(rel) = py::realpath(dest).strip_prefix(py::realpath(&ctx.mount_root)) {
        if let Some(first) = rel.components().next() {
            let drive = ctx.mount_root.join(first);
            if !(ctx.hooks.is_mount)(&drive) {
                return Err(format!(
                    "{} is not a mount point: its drive is not there, and {} would be a directory of WSL's own disk; \
                     plug the drive in (wsl: sudo mount -t drvfs X: {})",
                    drive.display(),
                    dest.display(),
                    drive.display()
                ));
            }
        }
    }
    Ok(())
}

fn head(repo: &Path) -> String {
    let out = git()
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--short", "HEAD"])
        .output();
    let s = out
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if s.is_empty() {
        "?".into()
    } else {
        s
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "cargo xtask runs archive",
    args_override_self = true,
    about = "Move old runs out of the runs directory by the retention rule (ADR 0012 D6), never a protected one",
    long_about = "Move old runs out of the runs directory by the retention rule (ADR 0012 D6), never a protected \
                  one: kept are the baseline (docs/baseline.md), the --keep newest, the runs the docs cite (not with \
                  --include-cited), the --protect extras and the runs in use; the rule in full: \
                  crates/runs/src/archive.rs. Without --apply it prints the plan and changes nothing. Exit status: \
                  0 done (or the plan printed), 1 refused, 2 usage or I/O error before any change, 3 a failure once \
                  moving has begun."
)]
struct Args {
    /// The runs directory (<DIR>/<run-id>)
    #[arg(long, value_name = "DIR")]
    runs: String,
    /// Where the moved runs go (<DIR>/<run-id>)
    #[arg(long, value_name = "DIR")]
    dest: String,
    /// Keep the N newest runs
    #[arg(long, value_name = "N", default_value_t = 10, allow_negative_numbers = true)]
    keep: i64,
    /// Keep this run as well; may be given more than once (the baseline is always kept)
    #[arg(long, value_name = "ID")]
    protect: Vec<String>,
    /// Move the runs the docs cite as well (not the baseline, the newest, the extras or one in use); the archive
    /// list keeps their citations valid
    #[arg(long)]
    include_cited: bool,
    /// The runq queue whose running/ and pending/ jobs are checked (default $RUNQ_DIR, else $BERINGIA_WORK/runq)
    #[arg(long, value_name = "DIR")]
    runq: Option<String>,
    /// The repository whose docs are read (default: the one holding the cwd)
    #[arg(long, value_name = "DIR")]
    repo: Option<String>,
    /// Added to each archive-list line after the date (e.g. 'Task 10')
    #[arg(long, default_value = "")]
    note: String,
    /// Move the runs (default: print the plan only)
    #[arg(long)]
    apply: bool,
    /// Move only these runs (each must be one the rule moves)
    #[arg(value_name = "ID")]
    ids: Vec<String>,
}

/// `cargo xtask runs archive ARGS`; returns the exit status.
pub fn main(args: &[String], ctx: &Ctx, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args =
        match Args::try_parse_from(std::iter::once("cargo xtask runs archive".to_string()).chain(args.iter().cloned()))
        {
            Ok(a) => a,
            Err(e) => return evidence::clap_exit(e, out, err),
        };
    match run(&args, ctx, out, err) {
        Ok(rc) => rc,
        Err(Fail::Refused(e)) => {
            let _ = writeln!(err, "error: {e}");
            1
        }
        Err(Fail::Usage(e)) => {
            let _ = writeln!(err, "error: {e}");
            2
        }
    }
}

fn run(args: &Args, ctx: &Ctx, out: &mut dyn Write, err: &mut dyn Write) -> Result<i32, Fail> {
    let runs_dir = py::abspath(&ctx.cwd, Path::new(&args.runs));
    let dest = py::abspath(&ctx.cwd, Path::new(&args.dest));
    if !runs_dir.is_dir() {
        return Err(Fail::Usage(format!("runs dir not found: {}", runs_dir.display())));
    }
    if args.keep < 0 {
        return Err(Fail::Usage("--keep must be 0 or more".into()));
    }
    let (real_runs, real_dest) = (py::realpath(&runs_dir), py::realpath(&dest));
    if real_dest.starts_with(&real_runs) || real_runs.starts_with(&real_dest) {
        return Err(Fail::Usage("--dest and --runs must not hold each other".into()));
    }
    check_dest(&dest, ctx)?;
    let repo = evidence::repo_root(&ctx.cwd, Path::new(args.repo.as_deref().unwrap_or(".")))?;
    let list_path = repo.join(ARCHIVED_LIST);
    let baseline = baseline_run(&repo)?;
    let runq_arg = args.runq.clone().unwrap_or_else(|| ctx.default_runq.clone());
    let runq = ctx.cwd.join(&runq_arg);
    let jobs = (ctx.hooks.jobs)(&runq)?;
    let (runs, others) = list_runs(&runs_dir).map_err(io_err(&runs_dir))?;
    let (protected, ndocs) = protect_list(&repo, &runs_dir)?;
    let protected_set: BTreeSet<String> = protected.iter().cloned().collect();
    let extra: BTreeSet<String> = args.protect.iter().cloned().collect();
    let reasons = plan(
        &runs,
        args.keep as usize,
        &baseline,
        &protected_set,
        &extra,
        &runs_dir,
        &jobs,
        args.include_cited,
    );
    let todo: Vec<String> = if !args.ids.is_empty() {
        let unknown: Vec<&str> = args
            .ids
            .iter()
            .filter(|i| !reasons.contains_key(*i))
            .map(String::as_str)
            .collect();
        if !unknown.is_empty() {
            return Err(Fail::Usage(format!(
                "not a run in {}: {}",
                runs_dir.display(),
                unknown.join(" ")
            )));
        }
        let kept: Vec<String> = args
            .ids
            .iter()
            .filter(|i| !reasons[*i].is_empty())
            .map(|i| format!("{i} ({})", reasons[i].join(", ")))
            .collect();
        if !kept.is_empty() {
            return Err(Fail::Refused(format!(
                "refusing to move runs that the rule keeps: {}",
                kept.join("; ")
            )));
        }
        args.ids.iter().cloned().collect::<BTreeSet<_>>().into_iter().collect()
    } else {
        runs.iter().filter(|r| reasons[*r].is_empty()).cloned().collect()
    };
    for rid in &todo {
        let p = dest.join(rid);
        if fs::symlink_metadata(&p).is_ok() {
            return Err(Fail::Usage(format!(
                "{} exists already; resolve it by hand",
                p.display()
            )));
        }
    }
    let mut sizes = BTreeMap::new();
    for rid in &todo {
        sizes.insert(rid.clone(), run_size(&runs_dir.join(rid))?);
    }

    let date = py::local_time(py::now(), false).map_err(|e| e.to_string())?;
    let free = (ctx.hooks.free_bytes)(&dest).map_err(io_err(&dest))?;
    let dash = |v: String| if v.is_empty() { "-".to_string() } else { v };
    let mut w = |s: String| {
        let _ = writeln!(out, "{s}");
    };
    w(format!(
        "archive_runs: {}",
        if args.apply {
            "moving"
        } else {
            "dry run (nothing is changed; --apply moves)"
        }
    ));
    w(format!("runs: {} ({} runs)", runs_dir.display(), runs.len()));
    w(format!("dest: {} ({free} bytes free)", dest.display()));
    w(format!("docs: {ndocs} files in {} at {}", repo.display(), head(&repo)));
    w(format!(
        "protect list: {} ids: {}{}",
        protected.len(),
        protected.join(" "),
        if args.include_cited {
            " (--include-cited: they move too, unless kept for another reason)"
        } else {
            ""
        }
    ));
    w(format!("baseline: {baseline} ({BASELINE_DOC}; always kept)"));
    w(format!(
        "extra protected: {}",
        dash(extra.iter().cloned().collect::<Vec<_>>().join(" "))
    ));
    w(format!("newest kept: {}", args.keep));
    w(format!(
        "runq: {runq_arg} ({} jobs running or pending: {})",
        jobs.len(),
        dash(jobs.iter().map(|j| j.name.as_str()).collect::<Vec<_>>().join(" "))
    ));
    w(String::new());
    for rid in &runs {
        match sizes.get(rid) {
            Some((n, b)) => {
                let cited = if protected_set.contains(rid) { ", cited" } else { "" };
                w(format!("move {rid}  {n} files, {b} bytes{cited}"));
            }
            None => {
                let why = reasons[rid].join(", ");
                w(format!(
                    "keep {rid}  {}",
                    if why.is_empty() { "not named" } else { &why }
                ));
            }
        }
    }
    for name in &others {
        w(format!("skip {name}  not a run directory"));
    }
    let total: u64 = sizes.values().map(|s| s.1).sum();
    w(format!(
        "total: {} runs; keep {}, move {} ({total} bytes)",
        runs.len(),
        runs.len() - todo.len(),
        todo.len()
    ));
    if !args.apply {
        return Ok(0);
    }

    if !dest.is_dir() {
        fs::create_dir(&dest).map_err(io_err(&dest))?; // only --dest: its parent, the archive root, exists
    }
    let note = if args.note.is_empty() {
        String::new()
    } else {
        format!("，{}", args.note)
    };
    let (mut moved, mut moved_bytes) = (0u64, 0u64);
    // after the first change: exit 3, never 2
    let failed = |out: &mut dyn Write, err: &mut dyn Write, moved: u64, moved_bytes: u64, msg: String| {
        let _ = writeln!(out, "moved {moved} runs, {moved_bytes} bytes before the failure");
        let _ = writeln!(err, "error: {msg}");
        3
    };
    // the archive-list line; on failure, a message naming the run and where it went
    let recorded = |rid: &str, fin: &Path, line: &str| -> Option<String> {
        (ctx.hooks.record)(&list_path, rid, line).err().map(|e| {
            format!(
                "{rid} is moved to {}, but writing {} failed ({e}); add this line to it by hand: {line}",
                fin.display(),
                list_path.display()
            )
        })
    };
    for rid in &todo {
        let fin = dest.join(rid);
        let line = format!(
            "{rid} {}（移动于 {date}{note}）",
            shown_path(&fin, ctx.archive_var.as_deref())
        );
        let jobs = match (ctx.hooks.jobs)(&runq) {
            Ok(j) => j,
            Err(e) => {
                let msg = format!("reading the runq queue before moving {rid}: {e}");
                return Ok(failed(out, err, moved, moved_bytes, msg));
            }
        };
        if let Some(u) = in_use(&runs_dir, rid, &jobs) {
            let _ = writeln!(out, "skipped {rid}: {u} now");
            continue;
        }
        let (files, size) = match move_run(&runs_dir, &dest, rid, &ctx.hooks, out) {
            Ok(r) => r,
            Err(e) if !e.moved => return Ok(failed(out, err, moved, moved_bytes, format!("{rid}: {e}"))),
            Err(e) => {
                moved += 1;
                let rec = recorded(rid, &fin, &line)
                    .unwrap_or_else(|| format!("{rid} is recorded in {}", list_path.display()));
                return Ok(failed(out, err, moved, moved_bytes, format!("{e}; {rec}")));
            }
        };
        moved += 1;
        moved_bytes += size;
        let e = recorded(rid, &fin, &line);
        let _ = writeln!(
            out,
            "moved {rid} -> {}: {files} files, {size} bytes, sha256 verified{}",
            fin.display(),
            if e.is_some() { " (NOT recorded)" } else { "" }
        );
        let _ = out.flush();
        if let Some(e) = e {
            return Ok(failed(out, err, moved, moved_bytes, e));
        }
    }
    let _ = writeln!(
        out,
        "moved {moved} runs, {moved_bytes} bytes; recorded in {}",
        list_path.display()
    );
    Ok(0)
}
