// SPDX-License-Identifier: GPL-2.0-only
//! Write and check artifact manifests (was tools/build/manifest.py).
//!
//! A manifest records what a build consumed and produced: the repository commit and dirty state, each source file's
//! sha256, each output file's sha256, and the manifest hash of every artifact this one depends on. It lives next to
//! the artifact, so the artifact and its provenance travel together.
//!
//! The check fails when a source changed or was added, when a dependency was rebuilt, when the builder changed, or
//! when an output is missing or changed: an artifact is stale when what it is built from changed, never because the
//! repository moved. The commit and the dirty state are recorded for provenance and not compared, so a commit that
//! changes none of an artifact's sources (a documentation change, a `git pull` of one) leaves it current. That makes
//! the registry's source lists the whole truth.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::py;
use crate::registry::{Artifact, Paths, Registry};

pub const SCHEMA: i64 = 1;
const CHUNK: usize = 1 << 20;

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn sha(path: &Path) -> Result<String, String> {
    sha256_file(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn skipped(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name == "__pycache__" || py::suffix(&name) == ".pyc" || path.iter().any(|c| c == ".git")
}

/// The artifact's manifest directory.
pub fn manifest_dir(a: &Artifact, p: &Paths) -> Result<String, String> {
    p.resolve(&a.manifest_dir, None)
}

/// The builder's argv, its templates expanded.
pub fn builder_argv(a: &Artifact, p: &Paths) -> Result<Vec<String>, String> {
    let dir = manifest_dir(a, p)?;
    a.builder
        .iter()
        .map(|t| {
            if t.contains('{') {
                p.resolve(t, Some(&dir))
            } else {
                Ok(t.clone())
            }
        })
        .collect()
}

/// Every source file, repo-relative, with its sha256; a missing root is None.
pub fn source_set(repo: &Path, a: &Artifact) -> Result<BTreeMap<String, Option<String>>, String> {
    let mut files = BTreeMap::new();
    for source in &a.sources {
        let root = repo.join(source);
        if root.is_file() {
            files.insert(source.clone(), Some(sha(&root)?));
        } else if root.is_dir() {
            for path in py::files_under(&root) {
                if skipped(&path) {
                    continue;
                }
                let rel = path.strip_prefix(repo).unwrap_or(&path).to_string_lossy().into_owned();
                files.insert(rel, Some(sha(&path)?));
            }
        } else {
            files.insert(source.clone(), None);
        }
    }
    Ok(files)
}

/// Each registered output as a path; one outside the manifest directory is an error.
pub fn expand_outputs(a: &Artifact, p: &Paths) -> Result<Vec<String>, String> {
    let dir = manifest_dir(a, p)?;
    let real_dir = py::resolve(Path::new(&dir));
    let mut out = Vec::new();
    for o in &a.outputs {
        let path = if o == "." {
            dir.clone()
        } else if o.starts_with('/') || o.contains('{') {
            p.resolve(o, Some(&dir))?
        } else {
            py::join(&dir, o)
        };
        if py::relative(&py::resolve(Path::new(&path)), &real_dir).is_none() {
            return Err(format!("output outside the manifest directory: {path}"));
        }
        out.push(path);
    }
    Ok(out)
}

/// A registered output's files: a directory's every file but manifest.json (at any depth), sorted; else itself.
fn output_files(path: &str) -> Vec<PathBuf> {
    let p = Path::new(path);
    if p.is_dir() {
        let mut v: Vec<PathBuf> = py::files_under(p)
            .into_iter()
            .filter(|f| f.file_name().is_none_or(|n| n != "manifest.json"))
            .collect();
        v.sort_by_key(|f| f.to_string_lossy().into_owned());
        v
    } else {
        vec![p.to_path_buf()]
    }
}

/// The manifest hash of each dependency.
pub fn dep_hashes(a: &Artifact, p: &Paths, r: &Registry) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for name in &a.deps {
        let dep = r.get(name).ok_or_else(|| format!("unknown dependency: {name}"))?;
        let m = Path::new(&manifest_dir(dep, p)?).join("manifest.json");
        if !m.is_file() {
            return Err(format!("dependency has no manifest: {name} ({})", m.display()));
        }
        out.insert(name.clone(), sha(&m)?);
    }
    Ok(out)
}

/// A release's runtime (/opt/beringia): `xtask release` wrote RELEASE into a `git archive` of its commit, and its
/// artifacts are prebuilt from that commit.
pub fn release_tree(root: &Path) -> bool {
    root.join("RELEASE").is_file() && !root.join(".git").exists()
}

/// The commit a release tree was made from (its RELEASE's commit=).
pub fn release_commit(root: &Path) -> String {
    fs::read_to_string(root.join("RELEASE"))
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("commit=").map(String::from))
        .unwrap_or_default()
}

/// git in `repo`, which it is told is safe: root reads its owner's tree, which git refuses otherwise.
pub fn git_command(repo: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.arg("-c")
        .arg(format!("safe.directory={}", repo.display()))
        .arg("-C")
        .arg(repo)
        .args(args);
    c
}

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = git_command(repo, args)
        .output()
        .map_err(|e| format!("git {} failed: {e}", args.join(" ")))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The tree's commit, whether it has uncommitted changes to tracked files, and its branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitInfo {
    pub commit: String,
    pub dirty: bool,
    pub branch: String,
}

impl GitInfo {
    pub fn json(&self) -> Value {
        json!({"commit": self.commit, "dirty": self.dirty, "branch": self.branch})
    }
}

pub fn git_info(repo: &Path) -> Result<GitInfo, String> {
    if release_tree(repo) {
        return Ok(GitInfo {
            commit: release_commit(repo),
            dirty: false,
            branch: "release".into(),
        });
    }
    Ok(GitInfo {
        commit: git(repo, &["rev-parse", "HEAD"])?,
        dirty: !git(repo, &["status", "--porcelain", "--untracked-files=no"])?.is_empty(),
        branch: git(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?,
    })
}

fn size(path: &Path) -> Result<u64, String> {
    fs::metadata(path)
        .map(|m| m.len())
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn manifest_outputs(a: &Artifact, p: &Paths) -> Result<Vec<Value>, String> {
    let dir = manifest_dir(a, p)?;
    let real_dir = py::resolve(Path::new(&dir));
    let mut out: BTreeMap<String, Value> = BTreeMap::new();
    for registered in expand_outputs(a, p)? {
        for path in output_files(&registered) {
            if !path.is_file() {
                return Err(format!("missing output: {}", path.display()));
            }
            let rel = py::relative(&py::resolve(&path), &real_dir)
                .ok_or_else(|| format!("output outside the manifest directory: {}", path.display()))?;
            if out.contains_key(&rel) {
                continue;
            }
            let entry = json!({"path": rel, "sha256": sha(&path)?, "size": size(&path)?});
            out.insert(rel, entry);
        }
    }
    if out.is_empty() {
        return Err(format!("no output files for {} in {dir}", a.name));
    }
    Ok(out.into_values().collect())
}

/// UTC now as `datetime.now(timezone.utc).replace(microsecond=0).isoformat()` writes it.
pub fn utc_now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // the civil date of a day count (Howard Hinnant's days_from_civil inverted)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Write the artifact's manifest.json after a build; returns its path.
pub fn write(a: &Artifact, p: &Paths, r: &Registry) -> Result<PathBuf, String> {
    let dir = manifest_dir(a, p)?;
    let outputs = manifest_outputs(a, p)?;
    let sources = source_set(&p.repo, a)?;
    if let Some((missing, _)) = sources.iter().find(|(_, d)| d.is_none()) {
        return Err(format!("source missing: {missing}"));
    }
    let deps = dep_hashes(a, p, r)?;
    let mut source_list = Vec::new();
    for (path, digest) in &sources {
        source_list.push(json!({"path": path, "sha256": digest, "size": size(&p.repo.join(path))?}));
    }
    let manifest = json!({
        "artifact": a.name,
        "schema": SCHEMA,
        "built_at": utc_now(),
        "builder": builder_argv(a, p)?,
        "git": git_info(&p.repo)?.json(),
        "sources": source_list,
        "outputs": outputs,
        "deps": deps,
    });
    fs::create_dir_all(&dir).map_err(|e| format!("{dir}: {e}"))?;
    let path = Path::new(&dir).join("manifest.json");
    fs::write(&path, py::dumps_indent1(&manifest) + "\n").map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

fn schema_ok(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Number(n)) => n.as_f64() == Some(SCHEMA as f64),
        Some(Value::Bool(b)) => *b,
        _ => false,
    }
}

/// Why the artifact is stale (nothing if it is current).
pub fn check(a: &Artifact, p: &Paths, r: &Registry) -> Result<Vec<String>, String> {
    let dir = manifest_dir(a, p)?;
    let real_dir = py::resolve(Path::new(&dir));
    let path = Path::new(&dir).join("manifest.json");
    if !path.is_file() {
        return Ok(vec![format!("manifest: no manifest at {}", path.display())]);
    }
    let data: Value = match fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
    {
        Ok(v) => v,
        Err(e) => return Ok(vec![format!("manifest: unreadable ({e})")]),
    };
    let empty = Map::new();
    let obj = data.as_object().unwrap_or(&empty);
    if !schema_ok(obj.get("schema")) {
        return Ok(vec![format!(
            "manifest: schema {} is not {SCHEMA}",
            py::str_of(obj.get("schema"))
        )]);
    }

    let mut errors = Vec::new();
    if obj.get("artifact").and_then(Value::as_str) != Some(a.name.as_str()) {
        errors.push(format!(
            "manifest: artifact is {}, expected {}",
            py::str_of(obj.get("artifact")),
            a.name
        ));
    }
    match builder_argv(a, p) {
        Err(e) => errors.push(format!("manifest: {e}")),
        Ok(expected) => {
            if obj.get("builder") != Some(&json!(expected)) {
                errors.push("builder changed: the registry's builder differs from the recorded one".into());
            }
        }
    }
    let current_outputs: BTreeSet<String> = match expand_outputs(a, p).and_then(|outs| {
        let mut set = BTreeSet::new();
        for o in outs {
            for f in output_files(&o) {
                let rel = py::relative(&py::resolve(&f), &real_dir).ok_or_else(|| {
                    format!(
                        "'{}' is not in the subpath of '{}'",
                        py::resolve(&f).display(),
                        real_dir.display()
                    )
                })?;
                set.insert(rel);
            }
        }
        Ok(set)
    }) {
        Ok(s) => s,
        Err(e) => {
            errors.push(format!("manifest: {e}"));
            BTreeSet::new()
        }
    };
    let entries = |k: &str| -> Vec<Value> { obj.get(k).and_then(Value::as_array).cloned().unwrap_or_default() };
    let field = |e: &Value, k: &str| -> String { e.get(k).and_then(Value::as_str).unwrap_or("").to_string() };
    let recorded_outputs: BTreeSet<String> = entries("outputs").iter().map(|e| field(e, "path")).collect();
    for rel in current_outputs.difference(&recorded_outputs) {
        errors.push(format!("new output: {rel}"));
    }
    for rel in recorded_outputs.difference(&current_outputs) {
        errors.push(format!("removed output: {rel}"));
    }

    let current = source_set(&p.repo, a)?;
    let recorded: BTreeMap<String, Option<String>> = entries("sources")
        .iter()
        .map(|e| {
            (
                field(e, "path"),
                e.get("sha256").and_then(Value::as_str).map(String::from),
            )
        })
        .collect();
    for (source, digest) in &recorded {
        match current.get(source) {
            None => errors.push(format!("source missing: {source}")),
            Some(now) if now != digest => errors.push(format!("source changed: {source}")),
            _ => {}
        }
    }
    for source in current.keys() {
        if !recorded.contains_key(source) {
            errors.push(format!("new source: {source}"));
        }
    }

    let recorded_deps = obj.get("deps").and_then(Value::as_object).cloned().unwrap_or_default();
    for name in &a.deps {
        let m = match r.get(name) {
            Some(dep) => Some(Path::new(&manifest_dir(dep, p)?).join("manifest.json")),
            None => None,
        };
        match m {
            Some(m) if m.is_file() => {
                if recorded_deps.get(name).and_then(Value::as_str) != Some(sha(&m)?.as_str()) {
                    errors.push(format!("dependency changed: {name}"));
                }
            }
            _ => errors.push(format!("dependency changed: {name} (no manifest)")),
        }
    }
    let gone: BTreeSet<&String> = recorded_deps.keys().filter(|k| !a.deps.contains(k)).collect();
    for name in gone {
        errors.push(format!("dependency changed: {name} (no longer a dependency)"));
    }

    for e in entries("outputs") {
        let rel = field(&e, "path");
        let output = py::resolve(&Path::new(&dir).join(&rel));
        if py::relative(&output, &real_dir).is_none() {
            errors.push(format!("manifest: output outside the manifest directory: {rel}"));
            continue;
        }
        if !output.is_file() {
            errors.push(format!("missing output: {rel}"));
        } else if Some(sha(&output)?.as_str()) != e.get("sha256").and_then(Value::as_str) {
            errors.push(format!("output changed: {rel}"));
        }
    }
    Ok(errors)
}
