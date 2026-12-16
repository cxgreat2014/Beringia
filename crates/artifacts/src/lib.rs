// SPDX-License-Identifier: GPL-2.0-only
//! The artifact registry, its manifests and the freshness check (was tools/build: artifacts.py, manifest.py,
//! check_artifacts.py, build_artifacts.py, e2e_provenance.py; ADR 0015 step 9a). `cargo xtask artifacts` is its
//! command line; `beringia` checks a gate's artifacts with [`check`] before it boots.
pub mod cli;
pub mod manifest;
pub mod py;
pub mod registry;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::Command;

pub use registry::{builtin, gate, order, Artifact, Paths, Registry, GATES};

/// The command that rebuilds an artifact, as the check's messages name it.
pub fn fix(name: &str) -> String {
    format!("cargo xtask artifacts build {name}")
}

/// (artifact, error) for every stale artifact, sorted. An output inside the repository is an error the manifest
/// cannot see; a stale dependency makes its dependents stale too, so the first failure names every rebuild the gate
/// needs. A release's runtime has nothing to compare: its artifacts are its own commit's.
pub fn check(names: &[String], p: &Paths, r: &Registry) -> Result<Vec<(String, String)>, String> {
    if manifest::release_tree(&p.repo) {
        return Ok(Vec::new());
    }
    let ordered = order(names, r)?;
    let real_repo = py::resolve(&p.repo);
    let mut by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let push = |by: &mut BTreeMap<String, Vec<String>>, n: &str, e: String| by.entry(n.into()).or_default().push(e);
    for name in &ordered {
        let a = r.get(name).expect("ordered names are the registry's");
        let outputs = match manifest::expand_outputs(a, p) {
            Ok(o) => o,
            Err(e) => {
                push(&mut by_name, name, e);
                continue;
            }
        };
        if let Some(inside) = outputs
            .iter()
            .find(|o| py::relative(&py::resolve(Path::new(o)), &real_repo).is_some())
        {
            push(&mut by_name, name, format!("output inside the repository: {inside}"));
            continue;
        }
        for e in manifest::check(a, p, r)? {
            push(&mut by_name, name, e);
        }
    }
    for name in &ordered {
        for dep in &r.get(name).expect("ordered").deps {
            if by_name.get(dep).is_some_and(|v| !v.is_empty()) {
                let msg = format!("dependency stale: {dep}");
                let v = by_name.entry(name.clone()).or_default();
                if !v.contains(&msg) {
                    v.push(msg);
                }
            }
        }
    }
    let mut out: Vec<(String, String)> = by_name
        .into_iter()
        .flat_map(|(n, v)| v.into_iter().map(move |e| (n.clone(), e)))
        .collect();
    out.sort();
    Ok(out)
}

/// Build the artifacts in dependency order, each from its builder in the repository, and write each one's manifest.
/// The old manifest goes before its builder runs, and a new one is written only when the builder exits 0 and every
/// registered output exists: a failed or partial build leaves no manifest, so no gate can consume it. A dry run
/// prints the order and the argv and touches nothing. Returns the exit status.
pub fn build(
    names: &[String],
    p: &Paths,
    r: &Registry,
    dry_run: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32, String> {
    for name in order(names, r)? {
        let a = r.get(&name).expect("ordered");
        let dir = manifest::manifest_dir(a, p)?;
        let argv = manifest::builder_argv(a, p)?;
        let _ = writeln!(out, "==> build {name}");
        let quoted: Vec<String> = argv.iter().map(|t| py::shell_quote(t)).collect();
        let _ = writeln!(out, "    {}", quoted.join(" "));
        let _ = out.flush();
        if dry_run {
            continue;
        }
        let manifest = Path::new(&dir).join("manifest.json");
        if let Err(e) = std::fs::remove_file(&manifest) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("{}: {e}", manifest.display()));
            }
        }
        let status = Command::new(&argv[0]).args(&argv[1..]).current_dir(&p.repo).status();
        let code = match status {
            Ok(s) if s.success() => 0,
            Ok(s) => s.code().unwrap_or_else(|| {
                use std::os::unix::process::ExitStatusExt;
                -s.signal().unwrap_or(0)
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!("{}: no such program", argv[0]));
            }
            Err(e) => return Err(format!("{}: {e}", argv[0])),
        };
        if code != 0 {
            let _ = writeln!(err, "build: {name} failed (exit {code}); no manifest written");
            return Ok(2);
        }
        match manifest::write(a, p, r) {
            Ok(path) => {
                let _ = writeln!(out, "    manifest: {}", path.display());
            }
            Err(e) => {
                let _ = writeln!(err, "build: {name}: {e}");
                return Ok(2);
            }
        }
    }
    Ok(0)
}
