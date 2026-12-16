// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask tree-inventory --canonical REPO TREE...` (was tools/repo/tree_inventory.py, with the same arguments,
//! output and exit status): the content of a git tree that no ref of a canonical repository reaches, before the tree
//! is archived or deleted.
//!
//! Items: uncommitted (a changed tracked path), untracked (a file git does not ignore), stash (a stash entry) and
//! commit (a commit of the tree). Content counts as kept when its object is in `git rev-list --objects --all` of the
//! canonical repository. Each item is a line `TREE\tKIND\tREF\tDETAIL`, then `TOTAL TREE N`; a git that fails, or a
//! tree whose HEAD is broken, ends the run with `error: MESSAGE` and status 1.
use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Stdio};

use beringia_perf::py::{self, Cli, Opt};
use sha1::{Digest, Sha1};

const CLI: Cli = Cli {
    usage: "usage: cargo xtask tree-inventory [-h] --canonical CANONICAL trees [trees ...]\n",
    help: "usage: cargo xtask tree-inventory [-h] --canonical CANONICAL trees [trees ...]

List content in a git tree that is reachable from no ref of a canonical
repository. Items: uncommitted (changed tracked path), untracked (non-ignored
file), stash (stash entry) and commit (commit of the tree). Content counts as
preserved when its object is in `git rev-list --objects --all` of the
canonical repository.

positional arguments:
  trees

options:
  -h, --help            show this help message and exit
  --canonical CANONICAL
",
    prog: "cargo xtask tree-inventory",
    options: &[Opt {
        long: "--canonical",
        takes_value: true,
    }],
    positional: "trees",
    many: true,
    required: &["--canonical"],
    floats: &[],
    ints: &[],
};

/// One piece of content found in no canonical ref.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// uncommitted, untracked, stash or commit.
    pub kind: &'static str,
    /// The path (bytes, as the file system names it), the stash entry or the commit.
    pub reference: Vec<u8>,
    /// The status letter or "unhashable", the size, the stash commit, the commit's subject.
    pub detail: String,
}

/// A git command in REPO; its stdout, or the error that names the command, the repository and git's message.
fn git(repo: &str, args: &[&OsStr], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let mut c = Command::new("git");
    c.args(["-c", "safe.directory=*", "-C", repo])
        .args(args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| py::os_error(&e, "git"))?;
    if let Some(data) = stdin {
        let mut w = child.stdin.take().expect("piped stdin");
        let data = data.to_vec();
        // written from a thread: git may answer before it has read everything
        std::thread::spawn(move || {
            let _ = w.write_all(&data);
        });
    }
    let out = child.wait_with_output().map_err(|e| py::os_error(&e, "git"))?;
    if !out.status.success() {
        let words: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git {} failed in {repo}: {}", words.join(" "), py::strip(&msg)));
    }
    Ok(out.stdout)
}

fn os(s: &str) -> &OsStr {
    OsStr::new(s)
}

/// Whether a git command succeeds (its output unused).
fn git_ok(repo: &str, args: &[&str]) -> Result<(bool, Vec<u8>), String> {
    let out = Command::new("git")
        .args(["-c", "safe.directory=*", "-C", repo])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| py::os_error(&e, "git"))?;
    Ok((out.status.success(), out.stdout))
}

/// Every object reachable from a ref of the canonical repository.
pub fn reachable_objects(canonical: &str) -> Result<HashSet<String>, String> {
    let out = git(canonical, &[os("rev-list"), os("--objects"), os("--all")], None)?;
    let text = py::utf8(&out)?;
    Ok(py::splitlines(text)
        .into_iter()
        .filter(|l| !l.is_empty())
        .map(|l| l.split(' ').next().unwrap_or("").to_string())
        .collect())
}

/// The blob id of each path's content now (paths relative to the tree). A path that cannot be hashed (a directory,
/// a gitlink, a file gone) has none: the caller reports it rather than dropping it.
fn blob_shas(tree: &str, paths: &[Vec<u8>]) -> Result<Vec<Option<String>>, String> {
    let mut result: Vec<Option<String>> = vec![None; paths.len()];
    let mut batch: Vec<usize> = Vec::new();
    for (i, p) in paths.iter().enumerate() {
        let full = Path::new(tree).join(OsStr::from_bytes(p));
        let meta = std::fs::symlink_metadata(&full);
        if meta.as_ref().is_ok_and(|m| m.file_type().is_symlink()) {
            let target = std::fs::read_link(&full).map_err(|e| py::os_error(&e, &full.to_string_lossy()))?;
            let data = target.as_os_str().as_bytes();
            let mut h = Sha1::new();
            h.update(format!("blob {}\0", data.len()).as_bytes());
            h.update(data);
            result[i] = Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect());
        } else if std::fs::metadata(&full).is_ok_and(|m| m.is_file()) {
            if p.contains(&b'\n') {
                let out = git(tree, &[os("hash-object"), os("--"), OsStr::from_bytes(p)], None)?;
                result[i] = Some(py::strip(py::utf8(&out)?).to_string());
            } else {
                batch.push(i);
            }
        }
    }
    if !batch.is_empty() {
        let mut stdin = Vec::new();
        for &i in &batch {
            stdin.extend_from_slice(&paths[i]);
            stdin.push(b'\n');
        }
        let out = git(tree, &[os("hash-object"), os("--stdin-paths")], Some(&stdin))?;
        let ids = py::split_ws(py::utf8(&out)?);
        for (&i, id) in batch.iter().zip(ids) {
            result[i] = Some(id.to_string());
        }
    }
    Ok(result)
}

/// NUL-separated fields, the empty one after the last NUL included.
fn split_z(raw: &[u8]) -> Vec<Vec<u8>> {
    raw.split(|&b| b == 0).map(<[u8]>::to_vec).collect()
}

/// Whether the tree has a commit; `Ok(false)` when HEAD names a branch with none yet, an error when HEAD is broken.
fn head_born(tree: &str) -> Result<bool, String> {
    if git_ok(tree, &["rev-parse", "-q", "--verify", "HEAD"])?.0 {
        return Ok(true);
    }
    let (ok, out) = git_ok(tree, &["symbolic-ref", "-q", "HEAD"])?;
    if ok {
        let reference = py::strip(py::utf8(&out)?).to_string();
        if !git_ok(tree, &["show-ref", "--verify", "-q", &reference])?.0 {
            return Ok(false);
        }
    }
    Err(format!("broken HEAD in {tree}"))
}

/// The tree's content that no object in `reachable` keeps.
pub fn inventory(tree: &str, reachable: &HashSet<String>) -> Result<Vec<Item>, String> {
    let mut items = Vec::new();

    // uncommitted: changed tracked paths whose content now is not kept (in git's order; a path once)
    let born = head_born(tree)?;
    let mut changed: Vec<(Vec<u8>, String)> = Vec::new();
    let mut put = |path: Vec<u8>, status: String| match changed.iter_mut().find(|(p, _)| *p == path) {
        Some(e) => e.1 = status,
        None => changed.push((path, status)),
    };
    if born {
        let out = git(
            tree,
            &[
                os("diff"),
                os("--name-status"),
                os("--no-renames"),
                os("-z"),
                os("HEAD"),
            ],
            None,
        )?;
        let fields = split_z(&out);
        let mut i = 0;
        while i + 1 < fields.len() {
            put(fields[i + 1].clone(), String::from_utf8_lossy(&fields[i]).into_owned());
            i += 2;
        }
    } else {
        let out = git(tree, &[os("ls-files"), os("--cached"), os("-z")], None)?;
        for p in split_z(&out).into_iter().filter(|p| !p.is_empty()) {
            put(p, "A".into());
        }
    }
    let live: Vec<Vec<u8>> = changed
        .iter()
        .filter(|(_, s)| s != "D")
        .map(|(p, _)| p.clone())
        .collect();
    let shas = blob_shas(tree, &live)?;
    let mut sha_of = live.iter().zip(shas);
    for (path, status) in &changed {
        if status == "D" {
            continue;
        }
        let (_, sha) = sha_of.next().expect("one hash per live path");
        match sha {
            None => items.push(Item {
                kind: "uncommitted",
                reference: path.clone(),
                detail: "unhashable".into(),
            }),
            Some(s) if !reachable.contains(&s) => items.push(Item {
                kind: "uncommitted",
                reference: path.clone(),
                detail: status.clone(),
            }),
            Some(_) => {}
        }
    }

    // untracked files git does not ignore (a nested repository shows up as a directory)
    let out = git(
        tree,
        &[os("ls-files"), os("--others"), os("--exclude-standard"), os("-z")],
        None,
    )?;
    let names: Vec<Vec<u8>> = split_z(&out).into_iter().filter(|n| !n.is_empty()).collect();
    let shas = blob_shas(tree, &names)?;
    for (path, sha) in names.iter().zip(shas) {
        match sha {
            None => items.push(Item {
                kind: "untracked",
                reference: path.clone(),
                detail: "unhashable".into(),
            }),
            Some(s) if !reachable.contains(&s) => {
                let full = Path::new(tree).join(OsStr::from_bytes(path));
                let size = std::fs::symlink_metadata(&full)
                    .map_err(|e| py::os_error(&e, &full.to_string_lossy()))?
                    .len();
                items.push(Item {
                    kind: "untracked",
                    reference: path.clone(),
                    detail: size.to_string(),
                });
            }
            Some(_) => {}
        }
    }

    // stash entries
    let out = git(tree, &[os("stash"), os("list"), os("--format=%H\t%gd")], None)?;
    for line in py::splitlines(py::utf8(&out)?) {
        let fields: Vec<&str> = line.split('\t').collect();
        let &[sha, name] = &fields[..] else {
            return Err(if fields.len() < 2 {
                format!("not enough values to unpack (expected 2, got {})", fields.len())
            } else {
                format!("too many values to unpack (expected 2, got {})", fields.len())
            });
        };
        if !reachable.contains(sha) {
            items.push(Item {
                kind: "stash",
                reference: name.as_bytes().to_vec(),
                detail: sha.to_string(),
            });
        }
    }

    // the tree's own commits (the stash's left out)
    let has_ref = || -> Result<bool, String> {
        let out = git(tree, &[os("for-each-ref"), os("--count=1")], None)?;
        Ok(!out.trim_ascii().is_empty())
    };
    if born || has_ref()? {
        let out = git(
            tree,
            &[
                os("log"),
                os("--exclude=refs/stash"),
                os("--all"),
                os("--format=%H\t%s"),
            ],
            None,
        )?;
        let text = String::from_utf8_lossy(&out);
        for line in py::splitlines(&text) {
            let (sha, subject) = line.split_once('\t').unwrap_or((line, ""));
            if !reachable.contains(sha) {
                items.push(Item {
                    kind: "commit",
                    reference: sha.as_bytes().to_vec(),
                    detail: subject.to_string(),
                });
            }
        }
    }
    Ok(items)
}

/// The command: each tree's items and total, or `error: MESSAGE` and status 1.
pub fn main(argv: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(argv, out, err) {
        Ok(a) => a,
        Err(code) => return code,
    };
    let canonical = args.get("--canonical").unwrap_or_default().to_string();
    let run = |out: &mut dyn Write| -> Result<(), String> {
        let reachable = reachable_objects(&canonical)?;
        for tree in &args.positional {
            let items = inventory(tree, &reachable)?;
            for i in &items {
                let mut line = format!("{tree}\t{}\t", i.kind).into_bytes();
                line.extend_from_slice(&i.reference);
                line.extend_from_slice(format!("\t{}\n", i.detail).as_bytes());
                out.write_all(&line).map_err(|e| e.to_string())?;
            }
            writeln!(out, "TOTAL {tree} {}", items.len()).map_err(|e| e.to_string())?;
        }
        Ok(())
    };
    match run(out) {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(err, "error: {e}");
            1
        }
    }
}
