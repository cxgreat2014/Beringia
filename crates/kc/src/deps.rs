// SPDX-License-Identifier: GPL-2.0-only
//! A kext dependency closure and its load order, from a KDK's /System/Library/Extensions (was tools/kc/deps.py).
//! Like XNU (OSKext::getPropertyForHostArch), a kext's OSBundleLibraries_x86_64 replaces OSBundleLibraries on x86_64:
//! Apple's security kexts drop their Apple silicon dependencies there. com.apple.kpi.* pseudo-extensions are provided
//! by the kernel (the skeleton) and are not listed.
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::macho::{kext_executable, libraries, thin_x86_64};

/// {bundle identifier: bundle path} for every kext under `extensions`, PlugIns included. Directories are walked in
/// name order and the first bundle of an identifier wins; symbolic links to directories are listed, not entered.
pub fn bundle_index(extensions: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut index = BTreeMap::new();
    let mut stack = vec![extensions.to_path_buf()];
    while let Some(top) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&top) else { continue };
        let mut dirs: Vec<(String, PathBuf, bool)> = rd
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| {
                let link = e.file_type().is_ok_and(|t| t.is_symlink());
                (e.file_name().to_string_lossy().into_owned(), e.path(), link)
            })
            .collect();
        dirs.sort();
        for (name, path, _) in &dirs {
            if name.ends_with(".kext") {
                if let Some((info, _)) = kext_executable(path)? {
                    if let Some(id) = info.get("CFBundleIdentifier").and_then(|v| v.as_string()) {
                        index.entry(id.to_string()).or_insert_with(|| path.clone());
                    }
                }
            }
        }
        // depth first in name order, as os.walk goes down each directory in turn
        for (_, path, link) in dirs.into_iter().rev() {
            if !link {
                stack.push(path);
            }
        }
    }
    Ok(index)
}

/// (bundle paths relative to `root`, dependencies before dependents; problems) for the closure of `roots`.
pub fn closure(
    root: &Path,
    index: &BTreeMap<String, PathBuf>,
    roots: &[String],
) -> Result<(Vec<String>, Vec<String>), String> {
    struct W<'a> {
        root: &'a Path,
        index: &'a BTreeMap<String, PathBuf>,
        order: Vec<String>,
        problems: Vec<String>,
        done: HashSet<String>,
        visiting: HashSet<String>,
    }
    fn visit(w: &mut W, ident: &str) -> Result<(), String> {
        if w.done.contains(ident) || ident.starts_with("com.apple.kpi.") {
            return Ok(());
        }
        if w.visiting.contains(ident) {
            w.problems.push(format!("dependency cycle at {ident}"));
            return Ok(());
        }
        w.visiting.insert(ident.to_string());
        match w.index.get(ident).cloned() {
            None => w.problems.push(format!("{ident}: not in the extensions directory")),
            Some(path) => {
                let (info, exe) = kext_executable(&path)?.unwrap_or_default();
                let mut libs = libraries(&info);
                libs.sort();
                for dep in libs {
                    visit(w, &dep)?;
                }
                let rel = relative(&path, w.root);
                if let Some(exe) = exe {
                    let data = std::fs::read(&exe).map_err(|e| format!("{}: {e}", exe.display()))?;
                    if thin_x86_64(&data, "").is_err() {
                        w.problems.push(format!("{ident}: no x86_64 executable ({rel})"));
                    }
                }
                w.order.push(rel);
            }
        }
        w.visiting.remove(ident);
        w.done.insert(ident.to_string());
        Ok(())
    }
    let mut w = W {
        root,
        index,
        order: Vec::new(),
        problems: Vec::new(),
        done: HashSet::new(),
        visiting: HashSet::new(),
    };
    for r in roots {
        visit(&mut w, r)?;
    }
    Ok((w.order, w.problems))
}

/// `path` relative to `root` (both as given; `path` is under `root` here).
pub fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).display().to_string()
}
