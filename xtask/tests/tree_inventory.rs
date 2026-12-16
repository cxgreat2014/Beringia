// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask tree-inventory` (xtask::tree_inventory) against real git repositories in temporary directories
//! (was tests/tools/test_tree_inventory.py), then the command line.
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use xtask::tree_inventory::{inventory, main, reachable_objects, Item};

fn git(cwd: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(["-c", "safe.directory=*", "-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", "-C"])
        .arg(cwd)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?} in {}", cwd.display());
}

/// A canonical repository with one commit (a.txt, build/ ignored) and a clone of it.
struct Fixture {
    root: PathBuf,
    canonical: PathBuf,
    clone: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!("xtask-tree-inventory-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let canonical = root.join("canonical");
        let clone = root.join("clone");
        fs::create_dir_all(&canonical).unwrap();
        git(&canonical, &["init", "-q", "-b", "main"]);
        fs::write(canonical.join(".gitignore"), "build/\n").unwrap();
        fs::write(canonical.join("a.txt"), "one\n").unwrap();
        git(&canonical, &["add", "."]);
        git(&canonical, &["commit", "-q", "-m", "base"]);
        git(
            &root,
            &["clone", "-q", canonical.to_str().unwrap(), clone.to_str().unwrap()],
        );
        Fixture { root, canonical, clone }
    }

    /// One of each kind in the clone: a stash, a commit, a changed file, an untracked one, an ignored one.
    fn dirty(&self) {
        let c = &self.clone;
        fs::write(c.join("a.txt"), "stashed\n").unwrap();
        git(c, &["stash"]);
        fs::write(c.join("b.txt"), "new commit\n").unwrap();
        git(c, &["add", "b.txt"]);
        git(c, &["commit", "-q", "-m", "clone commit"]);
        fs::write(c.join("a.txt"), "modified\n").unwrap();
        fs::write(c.join("u.txt"), "untracked\n").unwrap();
        fs::create_dir_all(c.join("build")).unwrap();
        fs::write(c.join("build/x.o"), "junk\n").unwrap();
    }

    fn inventory_of(&self, tree: &Path) -> Result<Vec<Item>, String> {
        let reachable: HashSet<String> = reachable_objects(self.canonical.to_str().unwrap())?;
        inventory(tree.to_str().unwrap(), &reachable)
    }

    fn inventory(&self) -> Vec<Item> {
        self.inventory_of(&self.clone).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn kinds(items: &[Item]) -> Vec<&str> {
    let mut k: Vec<&str> = items.iter().map(|i| i.kind).collect();
    k.sort();
    k
}

fn by_kind<'a>(items: &'a [Item], kind: &str) -> &'a Item {
    items.iter().find(|i| i.kind == kind).unwrap()
}

#[test]
fn finds_each_kind() {
    let f = Fixture::new("kinds");
    f.dirty();
    let items = f.inventory();
    assert_eq!(kinds(&items), ["commit", "stash", "uncommitted", "untracked"]);
    assert_eq!(by_kind(&items, "uncommitted").reference, b"a.txt");
    assert_eq!(by_kind(&items, "untracked").reference, b"u.txt");
    assert_eq!(by_kind(&items, "stash").reference, b"stash@{0}");
    assert_eq!(by_kind(&items, "commit").detail, "clone commit");
}

#[test]
fn clean_clone_is_zero() {
    let f = Fixture::new("clean");
    assert_eq!(f.inventory(), []);
}

#[test]
fn ignored_files_are_not_unique() {
    let f = Fixture::new("ignored");
    fs::create_dir_all(f.clone.join("build")).unwrap();
    fs::write(f.clone.join("build/x.o"), "junk\n").unwrap();
    assert_eq!(f.inventory(), []);
}

#[test]
fn preserved_content_not_reported() {
    let f = Fixture::new("preserved");
    f.dirty();
    let c = &f.canonical;
    git(c, &["fetch", "-q", f.clone.to_str().unwrap(), "HEAD:refs/heads/rescue"]);
    git(c, &["checkout", "-q", "-b", "rescue2"]);
    fs::write(c.join("a.txt"), "modified\n").unwrap();
    fs::write(c.join("u.txt"), "untracked\n").unwrap();
    git(c, &["add", "."]);
    git(c, &["commit", "-q", "-m", "preserve"]);
    assert_eq!(kinds(&f.inventory()), ["stash"]);
}

// content the first version of the Python silently dropped

#[test]
fn untracked_nested_repo_reported() {
    let f = Fixture::new("nested");
    let nested = f.clone.join("nested");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "-q"]);
    fs::write(nested.join("f"), "x\n").unwrap();
    git(&nested, &["add", "f"]);
    git(&nested, &["commit", "-q", "-m", "n"]);
    let items = f.inventory();
    assert_eq!(kinds(&items), ["untracked"]);
    assert_eq!(items[0].detail, "unhashable");
}

#[test]
fn newline_named_file_reported() {
    let f = Fixture::new("newline");
    fs::write(f.clone.join("nl\nname.txt"), "hello\n").unwrap();
    let items = f.inventory();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].reference, b"nl\nname.txt");
    assert_eq!(items[0].detail, "6");
}

#[test]
fn non_utf8_name_reported() {
    let f = Fixture::new("non-utf8");
    fs::write(f.clone.join(OsStr::from_bytes(b"\xff.txt")), "data\n").unwrap();
    let items = f.inventory();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].reference, b"\xff.txt");
}

#[test]
fn modified_gitlink_reported() {
    let f = Fixture::new("gitlink");
    let sub = f.clone.join("sub");
    fs::create_dir_all(&sub).unwrap();
    git(&sub, &["init", "-q", "-b", "main"]);
    fs::write(sub.join("f"), "1\n").unwrap();
    git(&sub, &["add", "f"]);
    git(&sub, &["commit", "-q", "-m", "s1"]);
    git(&f.clone, &["add", "sub"]);
    git(&f.clone, &["commit", "-q", "-m", "add sub"]);
    fs::write(sub.join("f"), "2\n").unwrap();
    git(&sub, &["commit", "-q", "-am", "s2"]);
    let items = f.inventory();
    let sub_item = items
        .iter()
        .find(|i| i.kind == "uncommitted" && i.reference == b"sub")
        .unwrap();
    assert_eq!(sub_item.detail, "unhashable");
}

#[test]
fn symlink_reported() {
    let f = Fixture::new("symlink");
    std::os::unix::fs::symlink("a.txt", f.clone.join("link")).unwrap();
    let items = f.inventory();
    let got: Vec<(&str, &[u8])> = items.iter().map(|i| (i.kind, i.reference.as_slice())).collect();
    assert_eq!(got, [("untracked", b"link".as_slice())]);
}

#[test]
fn deleted_tracked_file_not_reported() {
    let f = Fixture::new("deleted");
    fs::remove_file(f.clone.join("a.txt")).unwrap();
    assert_eq!(f.inventory(), []);
}

#[test]
fn staged_add_reported() {
    let f = Fixture::new("staged");
    fs::write(f.clone.join("s.txt"), "staged\n").unwrap();
    git(&f.clone, &["add", "s.txt"]);
    let items = f.inventory();
    let got: Vec<(&str, &[u8], &str)> = items
        .iter()
        .map(|i| (i.kind, i.reference.as_slice(), i.detail.as_str()))
        .collect();
    assert_eq!(got, [("uncommitted", b"s.txt".as_slice(), "A")]);
}

#[test]
fn detached_head() {
    let f = Fixture::new("detached");
    git(&f.clone, &["checkout", "-q", "--detach"]);
    assert_eq!(f.inventory(), []);
    fs::write(f.clone.join("d.txt"), "d\n").unwrap();
    git(&f.clone, &["add", "d.txt"]);
    git(&f.clone, &["commit", "-q", "-m", "detached commit"]);
    let details: Vec<String> = f.inventory().into_iter().map(|i| i.detail).collect();
    assert_eq!(details, ["detached commit"]);
}

#[test]
fn unborn_tree_with_staged_file() {
    let f = Fixture::new("unborn");
    let fresh = f.root.join("fresh");
    fs::create_dir_all(&fresh).unwrap();
    git(&fresh, &["init", "-q", "-b", "main"]);
    fs::write(fresh.join("n.txt"), "new\n").unwrap();
    git(&fresh, &["add", "n.txt"]);
    let items = f.inventory_of(&fresh).unwrap();
    let got: Vec<(&str, &[u8])> = items.iter().map(|i| (i.kind, i.reference.as_slice())).collect();
    assert_eq!(got, [("uncommitted", b"n.txt".as_slice())]);
}

#[test]
fn broken_head_raises() {
    let f = Fixture::new("broken");
    fs::write(f.clone.join(".git/HEAD"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
    // git takes the id for HEAD; the diff against it fails
    let e = f.inventory_of(&f.clone).unwrap_err();
    assert!(
        e.starts_with("git diff --name-status --no-renames -z HEAD failed in "),
        "{e}"
    );
}

// beyond the Python's cases

#[test]
fn the_symlinks_blob_is_its_target_as_git_hashes_it() {
    // a link whose target the canonical repository has as a blob is kept, as the link's own blob would be
    let f = Fixture::new("link-kept");
    std::os::unix::fs::symlink("one\n", f.clone.join("same")).unwrap();
    assert_eq!(f.inventory(), []);
}

#[test]
fn the_tree_branch_of_a_commit_and_a_typechange() {
    let f = Fixture::new("typechange");
    fs::remove_file(f.clone.join("a.txt")).unwrap();
    std::os::unix::fs::symlink("elsewhere", f.clone.join("a.txt")).unwrap();
    let items = f.inventory();
    let got: Vec<(&str, &[u8], &str)> = items
        .iter()
        .map(|i| (i.kind, i.reference.as_slice(), i.detail.as_str()))
        .collect();
    assert_eq!(got, [("uncommitted", b"a.txt".as_slice(), "T")]);
}

#[test]
fn a_tree_that_is_no_repository_is_a_broken_head() {
    let f = Fixture::new("plain");
    let plain = f.root.join("plain");
    fs::create_dir_all(&plain).unwrap();
    assert_eq!(
        f.inventory_of(&plain).unwrap_err(),
        format!("broken HEAD in {}", plain.display())
    );
}

fn run(args: &[&str], cwd: &Path) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("tree-inventory")
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn the_command_prints_each_item_and_the_total() {
    let f = Fixture::new("cli");
    f.dirty();
    let clone2 = f.root.join("clone2");
    git(&f.root, &["clone", "-q", "canonical", "clone2"]);
    assert!(clone2.is_dir());
    let (code, out, err) = run(&["--canonical", "canonical", "clone", "clone2"], &f.root);
    assert_eq!((code, err.as_str()), (0, ""));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 6, "{out}");
    assert_eq!(lines[0], "clone\tuncommitted\ta.txt\tM");
    assert_eq!(lines[1], "clone\tuntracked\tu.txt\t10");
    assert!(lines[2].starts_with("clone\tstash\tstash@{0}\t"), "{out}");
    assert!(
        lines[3].starts_with("clone\tcommit\t") && lines[3].ends_with("\tclone commit"),
        "{out}"
    );
    assert_eq!(&lines[4..], ["TOTAL clone 4", "TOTAL clone2 0"]);
}

#[test]
fn the_command_stops_at_an_error() {
    let f = Fixture::new("cli-error");
    let (code, out, err) = run(&["--canonical", "canonical", "clone", "nope"], &f.root);
    assert_eq!((code, out.as_str()), (1, "TOTAL clone 0\n"));
    assert_eq!(err, "error: broken HEAD in nope\n");
    let (code, out, err) = run(&["--canonical", "nope", "clone"], &f.root);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(
        err.starts_with("error: git rev-list --objects --all failed in nope: fatal: cannot change to 'nope'"),
        "{err}"
    );
}

#[test]
fn the_command_line_as_argparse_had_it() {
    let mut out = Vec::new();
    let mut err = Vec::new();
    assert_eq!(main(&[], &mut out, &mut err), 2);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "usage: cargo xtask tree-inventory [-h] --canonical CANONICAL trees [trees ...]\n\
         cargo xtask tree-inventory: error: the following arguments are required: --canonical, trees\n"
    );
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(main(&["-h".into()], &mut out, &mut err), 0);
    assert!(String::from_utf8(out).unwrap().contains("--canonical CANONICAL\n"));
}
