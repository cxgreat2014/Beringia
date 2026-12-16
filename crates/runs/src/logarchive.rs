// SPDX-License-Identifier: GPL-2.0-only
//! A run's log archive by content (moved from tools/archive/logarchive_cas.py: store and assemble in migration step
//! 6, mirror in step 9a): the store is `<runs>/../shared/uuidtext/<sha256>`, one file per content; a run's
//! `logarchive/refs.tsv` (`path<TAB>sha256`, sorted by path) maps each relative path to its hash. `store` puts the
//! archive's files there and deletes each one only after the store's copy is checked; `assemble` rebuilds the whole
//! archive in another directory with symlinks, for the unified log's decoder. Without `apply`, store writes and
//! deletes nothing. When a run moves to another runs directory, `mirror_refs` copies the contents its refs need into
//! that directory's store first (`crate::archive`).
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

pub const REFS: &str = "refs.tsv";
const HEADER: &str = "path\tsha256";

#[derive(Default, Debug)]
pub struct Summary {
    pub files: u64,
    pub total_bytes: u64,
    pub stored_new_bytes: u64,
    pub deleted_bytes: u64,
    pub io_errors: u64,
    pub failures: Vec<String>,
}

impl Summary {
    /// The line logarchive_cas.py printed (harvest-cas.txt).
    pub fn line(&self) -> String {
        format!(
            "files={} total={} stored_new={} deleted={} io_errors={} failures={}",
            self.files,
            self.total_bytes,
            self.stored_new_bytes,
            self.deleted_bytes,
            self.io_errors,
            self.failures.len()
        )
    }
}

pub fn sha256_file(p: &Path) -> io::Result<String> {
    let mut f = fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn safe_rel(rel: &str) -> Result<&str, String> {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.contains('\\')
        || rel.split('/').any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(format!("bad relative path {rel:?}"));
    }
    Ok(rel)
}

fn is_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `{relative path: sha256}` from `logarchive/refs.tsv`; empty when the file is absent or empty.
pub fn read_refs(logarchive: &Path) -> Result<BTreeMap<String, String>, String> {
    let path = logarchive.join(REFS);
    let mut refs = BTreeMap::new();
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(refs),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut lines = text.lines();
    match lines.next() {
        None => return Ok(refs),
        Some(HEADER) => {}
        Some(h) => return Err(format!("{}: header {h:?}", path.display())),
    }
    for line in lines {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 2 {
            return Err(format!("{}: {line:?}", path.display()));
        }
        let rel = safe_rel(f[0]).map_err(|e| format!("{}: {e}", path.display()))?;
        if !is_sha(f[1]) {
            return Err(format!("{}: bad sha256 {:?}", path.display(), f[1]));
        }
        if refs.insert(rel.to_string(), f[1].to_string()).is_some() {
            return Err(format!("{}: duplicate {rel}", path.display()));
        }
    }
    Ok(refs)
}

fn write_refs(logarchive: &Path, refs: &BTreeMap<String, String>) -> io::Result<()> {
    let path = logarchive.join(REFS);
    let tmp = logarchive.join(format!("{REFS}.tmp"));
    let mut text = format!("{HEADER}\n");
    for (rel, sha) in refs {
        text.push_str(&format!("{rel}\t{sha}\n"));
    }
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path)
}

/// The archive's files (not refs.tsv), as (relative path, path), sorted by path.
fn files(logarchive: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
        for e in fs::read_dir(dir)? {
            let p = e?.path();
            let m = fs::metadata(&p)?;
            if m.is_dir() {
                walk(&p, out)?;
            } else if m.is_file() {
                out.push(p);
            }
        }
        Ok(())
    }
    let mut v = Vec::new();
    walk(logarchive, &mut v).map_err(|e| format!("{}: {e}", logarchive.display()))?;
    v.sort();
    let refs = logarchive.join(REFS);
    let mut out = Vec::new();
    for p in v.into_iter().filter(|p| *p != refs) {
        let rel = p
            .strip_prefix(logarchive)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .into_owned();
        safe_rel(&rel)?;
        out.push((rel, p));
    }
    Ok(out)
}

/// Copies `src` into the store as `sha`, through a temporary name, and keeps it only when its hash is `sha`.
fn put(src: &Path, store: &Path, sha: &str) -> Result<(), String> {
    fs::create_dir_all(store).map_err(|e| format!("{}: {e}", store.display()))?;
    let tmp = store.join(format!("{sha}.tmp"));
    fs::copy(src, &tmp).map_err(|e| format!("{}: {e}", src.display()))?;
    if sha256_file(&tmp).ok().as_deref() != Some(sha) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("{}: the copy did not verify", src.display()));
    }
    fs::rename(&tmp, store.join(sha)).map_err(|e| format!("{}: {e}", store.display()))
}

/// Puts the files under `logarchive` into `store` and leaves refs.tsv; a file is deleted only once the store holds
/// its content, checked. The refs already there are checked against the store first. With `stop_after_io_errors`,
/// the deletions stop after that many failures in a row.
pub fn store(
    logarchive: &Path,
    store: &Path,
    apply: bool,
    stop_after_io_errors: Option<u64>,
) -> Result<Summary, String> {
    let mut s = Summary::default();
    let mut refs = read_refs(logarchive)?;
    for (rel, sha) in &refs {
        let p = store.join(sha);
        if !p.exists() {
            return Err(format!("{}: {rel} is missing from the store", logarchive.display()));
        }
        if sha256_file(&p).ok().as_deref() != Some(sha.as_str()) {
            return Err(format!("{}: the store copy of {rel} is corrupt", logarchive.display()));
        }
    }
    for (rel, path) in files(logarchive)? {
        let size = fs::metadata(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .len();
        s.files += 1;
        s.total_bytes += size;
        let sha = sha256_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let target = store.join(&sha);
        if target.exists() {
            if sha256_file(&target).ok().as_deref() != Some(sha.as_str()) {
                s.failures
                    .push(format!("{}: the store copy is corrupt", target.display()));
                continue;
            }
        } else if apply {
            if let Err(e) = put(&path, store, &sha) {
                s.failures.push(e);
                continue;
            }
            s.stored_new_bytes += size;
        }
        refs.insert(rel, sha);
    }
    if apply {
        write_refs(logarchive, &refs).map_err(|e| format!("{}: {e}", logarchive.join(REFS).display()))?;
        let mut in_a_row = 0;
        for rel in refs.keys() {
            let p = logarchive.join(rel);
            let Ok(m) = fs::symlink_metadata(&p) else { continue };
            match fs::remove_file(&p) {
                Ok(()) => {
                    s.deleted_bytes += m.len();
                    in_a_row = 0;
                }
                Err(e) => {
                    s.io_errors += 1;
                    in_a_row += 1;
                    s.failures.push(format!("{}: {e}", p.display()));
                    if stop_after_io_errors.is_some_and(|n| in_a_row >= n) {
                        break;
                    }
                }
            }
        }
    }
    Ok(s)
}

/// Rebuilds `logarchive` in `out` with symlinks: a ref to its content in `store`, a file not stored yet to itself.
/// Returns how many links it made.
pub fn assemble(logarchive: &Path, out: &Path, store: &Path) -> Result<usize, String> {
    let refs = read_refs(logarchive)?;
    fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let link = |target: &Path, dest: &Path| -> Result<(), String> {
        if let Some(d) = dest.parent() {
            fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::os::unix::fs::symlink(target, dest).map_err(|e| format!("{}: {e}", dest.display()))
    };
    let mut n = 0;
    for (rel, sha) in &refs {
        let target = store.join(sha);
        if !target.exists() {
            return Err(format!("{}: {rel} is missing from the store", logarchive.display()));
        }
        let dest = out.join(rel);
        if fs::symlink_metadata(&dest).is_ok() {
            return Err(format!("{}: both a ref and a real file", dest.display()));
        }
        link(&target, &dest)?;
        n += 1;
    }
    for (rel, path) in files(logarchive)? {
        if refs.contains_key(&rel) {
            return Err(format!("{}: both a ref and a real file", path.display()));
        }
        let real = fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        link(&real, &out.join(&rel))?;
        n += 1;
    }
    Ok(n)
}

/// The store of the runs in `runs_root`: `<runs_root>/../shared/uuidtext`.
pub fn store_for_runs_root(runs_root: &Path) -> PathBuf {
    runs_root
        .parent()
        .unwrap_or(Path::new("/"))
        .join("shared")
        .join("uuidtext")
}

/// For each ref of the run's log archive that `dst_store` lacks, its size in `src_store`; a copy in `dst_store` that
/// does not match its hash, or a ref that `src_store` lacks or holds corrupt, is an error.
fn refs_to_mirror(run_dir: &Path, src_store: &Path, dst_store: &Path) -> Result<Vec<(String, u64)>, String> {
    let refs = read_refs(&run_dir.join("macos-logs").join("logarchive"))?;
    let mut todo = Vec::new();
    for (rel, sha) in &refs {
        let dst = dst_store.join(sha);
        if dst.exists() {
            if sha256_file(&dst).map_err(|e| format!("{}: {e}", dst.display()))? != *sha {
                return Err(format!(
                    "{}: the destination copy of {rel} is corrupt",
                    dst_store.display()
                ));
            }
            continue;
        }
        let src = src_store.join(sha);
        if !src.exists() || sha256_file(&src).map_err(|e| format!("{}: {e}", src.display()))? != *sha {
            return Err(format!(
                "{}: {rel} is missing from the source store",
                src_store.display()
            ));
        }
        let size = fs::metadata(&src).map_err(|e| format!("{}: {e}", src.display()))?.len();
        todo.push((sha.clone(), size));
    }
    Ok(todo)
}

/// The bytes `mirror_refs` would copy, copying nothing.
pub fn refs_missing_bytes(run_dir: &Path, src_store: &Path, dst_store: &Path) -> Result<u64, String> {
    Ok(refs_to_mirror(run_dir, src_store, dst_store)?
        .iter()
        .map(|(_, n)| n)
        .sum())
}

/// Copies every content the run's refs need from `src_store` to `dst_store`, each through a temporary name and kept
/// only when its hash matches; returns the bytes copied.
pub fn mirror_refs(run_dir: &Path, src_store: &Path, dst_store: &Path) -> Result<u64, String> {
    let todo = refs_to_mirror(run_dir, src_store, dst_store)?;
    if todo.is_empty() {
        return Ok(0);
    }
    fs::create_dir_all(dst_store).map_err(|e| format!("{}: {e}", dst_store.display()))?;
    let mut copied = 0;
    for (sha, size) in todo {
        let dst = dst_store.join(&sha);
        if dst.exists() {
            continue; // two refs, one content
        }
        let tmp = dst_store.join(format!("{sha}.tmp"));
        fs::copy(src_store.join(&sha), &tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        if sha256_file(&tmp).ok().as_deref() != Some(sha.as_str()) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("{}: the copy did not verify", dst.display()));
        }
        fs::rename(&tmp, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        copied += size;
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    //! Moved from tests/tools/test_logarchive_cas.py.
    use super::*;

    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, std::os::unix::fs::PermissionsExt::from_mode(0o755));
            for d in ["la/dsc", "la/00"] {
                let _ = fs::set_permissions(self.0.join(d), std::os::unix::fs::PermissionsExt::from_mode(0o755));
            }
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("beringia-logarchive-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("la")).unwrap();
        Dir(d)
    }

    fn write(p: &Path, data: &[u8]) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }

    fn sha(data: &[u8]) -> String {
        Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn archive(d: &Dir, files: &[(&str, &[u8])]) -> PathBuf {
        let la = d.0.join("la");
        for (rel, data) in files {
            write(&la.join(rel), data);
        }
        la
    }

    #[test]
    fn identical_files_are_one_copy_in_the_store() {
        let d = dir("same");
        let la = archive(&d, &[("dsc/a", b"same"), ("00/b", b"same")]);
        let st = d.0.join("store");
        let s = store(&la, &st, true, None).unwrap();
        assert_eq!(s.files, 2);
        let names: Vec<String> = fs::read_dir(&st)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![sha(b"same")]);
        let refs = read_refs(&la).unwrap();
        assert_eq!(refs.get("dsc/a"), Some(&sha(b"same")));
        assert_eq!(refs.get("00/b"), Some(&sha(b"same")));
        assert!(!la.join("dsc/a").exists() && !la.join("00/b").exists());
        assert_eq!(
            fs::read_to_string(la.join(REFS)).unwrap(),
            format!("path\tsha256\n00/b\t{0}\ndsc/a\t{0}\n", sha(b"same"))
        );
        assert_eq!(
            s.line(),
            "files=2 total=8 stored_new=4 deleted=8 io_errors=0 failures=0"
        );
    }

    #[test]
    fn a_dry_run_writes_nothing() {
        let d = dir("dry");
        let la = archive(&d, &[("dsc/a", b"a")]);
        let st = d.0.join("store");
        assert_eq!(store(&la, &st, false, None).unwrap().files, 1);
        assert!(!st.exists());
        assert!(la.join("dsc/a").exists());
        assert!(!la.join(REFS).exists());
    }

    #[test]
    fn a_second_store_keeps_the_refs_of_the_first() {
        let d = dir("merge");
        let la = archive(&d, &[("dsc/a", b"a")]);
        let st = d.0.join("store");
        store(&la, &st, true, None).unwrap();
        write(&la.join("00/b"), b"b");
        store(&la, &st, true, None).unwrap();
        let refs = read_refs(&la).unwrap();
        assert_eq!(refs.len(), 2);
        assert_eq!(refs["dsc/a"], sha(b"a"));
        assert_eq!(refs["00/b"], sha(b"b"));
        assert!(st.join(sha(b"a")).exists() && st.join(sha(b"b")).exists());
    }

    #[test]
    fn a_ref_whose_store_copy_is_gone_or_corrupt_stops_the_store() {
        let d = dir("verify");
        let la = archive(&d, &[("dsc/a", b"a")]);
        let st = d.0.join("store");
        store(&la, &st, true, None).unwrap();
        fs::write(st.join(sha(b"a")), b"x").unwrap();
        assert!(store(&la, &st, true, None).unwrap_err().contains("is corrupt"));
        fs::remove_file(st.join(sha(b"a"))).unwrap();
        assert!(store(&la, &st, true, None)
            .unwrap_err()
            .contains("missing from the store"));
    }

    #[test]
    fn deletions_stop_after_that_many_failures_in_a_row() {
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return; // root deletes in a read-only directory
        }
        let d = dir("io");
        let la = archive(&d, &[("dsc/a", b"a"), ("00/b", b"b"), ("00/c", b"c")]);
        for sub in ["dsc", "00"] {
            fs::set_permissions(la.join(sub), std::os::unix::fs::PermissionsExt::from_mode(0o555)).unwrap();
        }
        let s = store(&la, &d.0.join("store"), true, Some(2)).unwrap();
        assert_eq!(s.io_errors, 2);
        assert_eq!(read_refs(&la).unwrap().len(), 3);
        for f in ["dsc/a", "00/b", "00/c"] {
            assert!(la.join(f).exists(), "{f}");
        }
    }

    #[test]
    fn assemble_links_refs_into_the_store_and_the_rest_to_themselves() {
        let d = dir("assemble");
        let la = archive(&d, &[("00/real", b"real")]);
        let st = d.0.join("store");
        write(&st.join(sha(b"dsc")), b"dsc");
        fs::write(la.join(REFS), format!("path\tsha256\ndsc/a\t{}\n", sha(b"dsc"))).unwrap();
        let out = d.0.join("out");
        assert_eq!(assemble(&la, &out, &st).unwrap(), 2);
        for (rel, data) in [("dsc/a", b"dsc".as_slice()), ("00/real", b"real")] {
            assert!(fs::symlink_metadata(out.join(rel)).unwrap().file_type().is_symlink());
            assert_eq!(fs::read(out.join(rel)).unwrap(), data);
        }
        assert!(assemble(&la, &d.0.join("out2"), &d.0.join("wrong"))
            .unwrap_err()
            .contains("missing from the store"));
    }

    #[test]
    fn refs_with_a_path_out_of_the_archive_or_a_bad_hash_are_refused() {
        let d = dir("refs");
        let la = archive(&d, &[]);
        fs::write(la.join(REFS), format!("path\tsha256\n../x\t{}\n", sha(b"x"))).unwrap();
        assert!(read_refs(&la).is_err());
        for bad in ["../../x", "/abs", "", "abc"] {
            fs::write(la.join(REFS), format!("path\tsha256\ndsc/a\t{bad}\n")).unwrap();
            assert!(read_refs(&la).is_err(), "{bad:?}");
        }
        fs::write(la.join(REFS), "path\tsha\n").unwrap();
        assert!(read_refs(&la).unwrap_err().contains("header"));
    }

    #[test]
    fn the_store_of_a_runs_dir_is_beside_it() {
        assert_eq!(
            store_for_runs_root(Path::new("/mnt/c/Users/u/xnu-work/runs")),
            PathBuf::from("/mnt/c/Users/u/xnu-work/shared/uuidtext")
        );
        assert_eq!(
            store_for_runs_root(Path::new("/mnt/e/beringia-archive/runs")),
            PathBuf::from("/mnt/e/beringia-archive/shared/uuidtext")
        );
    }

    fn run_with_ref(d: &Dir, data: &[u8]) -> PathBuf {
        let run = d.0.join("runs/one");
        write(&run.join("macos-logs/logarchive/dsc/a"), data);
        fs::write(
            run.join("macos-logs/logarchive").join(REFS),
            format!("path\tsha256\ndsc/a\t{}\n", sha(data)),
        )
        .unwrap();
        run
    }

    #[test]
    fn mirror_copies_the_missing_contents_and_counts_them() {
        let d = dir("mirror");
        let run = run_with_ref(&d, b"a");
        write(&d.0.join("src").join(sha(b"a")), b"a");
        let (src, dst) = (d.0.join("src"), d.0.join("dst"));
        assert_eq!(refs_missing_bytes(&run, &src, &dst).unwrap(), 1);
        assert!(!dst.exists(), "counting copies nothing");
        assert_eq!(mirror_refs(&run, &src, &dst).unwrap(), 1);
        assert_eq!(fs::read(dst.join(sha(b"a"))).unwrap(), b"a");
        assert_eq!(refs_missing_bytes(&run, &src, &dst).unwrap(), 0);
        assert_eq!(mirror_refs(&run, &src, &dst).unwrap(), 0);
    }

    #[test]
    fn mirror_checks_the_destination_and_the_source() {
        let d = dir("mirror-bad");
        let run = run_with_ref(&d, b"a");
        let (src, dst) = (d.0.join("src"), d.0.join("dst"));
        assert!(mirror_refs(&run, &src, &dst)
            .unwrap_err()
            .contains("missing from the source store"));
        write(&src.join(sha(b"a")), b"a");
        write(&dst.join(sha(b"a")), b"corrupt");
        assert!(mirror_refs(&run, &src, &dst).unwrap_err().contains("is corrupt"));
        assert!(refs_missing_bytes(&run, &src, &dst).unwrap_err().contains("is corrupt"));
    }

    #[test]
    fn a_run_without_refs_mirrors_nothing() {
        let d = dir("mirror-none");
        let (src, dst) = (d.0.join("src"), d.0.join("dst"));
        assert_eq!(mirror_refs(&d.0.join("runs/none"), &src, &dst).unwrap(), 0);
        assert!(!dst.exists());
    }
}
