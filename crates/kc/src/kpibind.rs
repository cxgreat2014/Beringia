// SPDX-License-Identifier: GPL-2.0-only
//! A kext's imports bound the way Apple's kext linker binds them: through the dependencies its Info.plist declares
//! (was tools/kc/kpibind.py).
//!
//! Why: a KPI symbol set (com.apple.kpi.private, ...) can export a name as an alias of another kernel function
//! (config/*.exports in XNU, e.g. _kfree_type_impl -> _kfree_type_impl_external). XNU's link applies these aliases
//! to the kernel's own symbol table, so for most of them the kernel symbol with the KPI name already is the alias
//! target. Not for all: in xnu-12377.1.9, _kalloc_type_var_impl and _kfree_type_var_impl (2 of the KDK's 110
//! aliases) are also internal kernel functions at different addresses, which expect a kalloc_type view processed at
//! startup (a kext's is not). OpenCorePkg's linker looks a name up in the kernel before the KPIs and would bind a kext
//! to the internal function. So every aliased import is renamed to its target first; the linker then finds the right
//! function.
//!
//! It also reports imports that no declared dependency exports (Apple's linker would refuse them; OpenCorePkg would
//! silently bind them to any kernel symbol of that name). Strict makes that an error, except for names an allowed
//! pattern matches: IOPCIDevice's _RESERVEDIOPCIDevice vtable slots are exported by the kernel's IOPCIFamily but not
//! by the KDK kext's export list, and a subclass references them.
//!
//! The kext's code signature is dropped (the string table grows into its place; prelinked kexts are not verified
//! against it, and linking invalidates it anyway).
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use crate::macho::*;

/// (names, {alias: target}) a dependency provides to the kexts that link against it.
pub fn exports(bundle: &Path) -> Result<(BTreeSet<String>, HashMap<String, String>), String> {
    let Some((info, Some(exe))) = kext_executable(bundle)? else {
        return Ok((BTreeSet::new(), HashMap::new()));
    };
    let raw = std::fs::read(&exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    let (data, _) = thin_x86_64(&raw, &exe.display().to_string())?;
    let symbol_set = matches!(info.get("OSKernelResource"), Some(plist::Value::Boolean(true)));
    let (mut names, mut aliases) = (BTreeSet::new(), HashMap::new());
    for s in symbols(&data) {
        if s.typ & N_STAB != 0 {
            continue;
        }
        if let Some(t) = s.indr {
            aliases.insert(s.name.clone(), t);
            names.insert(s.name);
        } else if symbol_set || (s.typ & N_EXT != 0 && matches!(s.typ & N_TYPE, N_SECT | N_ABS)) {
            // a symbol set lists the kernel symbols it exports as undefined
            names.insert(s.name);
        }
    }
    Ok((names, aliases))
}

/// Removes LC_CODE_SIGNATURE from the load commands; its (dataoff, datasize) when there was one.
fn drop_code_signature(buf: &mut [u8]) -> Option<(u32, u32)> {
    let (off, size) = find_command(buf, LC_CODE_SIGNATURE)?;
    let (dataoff, datasize) = (u32_at(buf, off + 8), u32_at(buf, off + 12));
    let (ncmds, sizeofcmds) = (u32_at(buf, 16), u32_at(buf, 20));
    let end = 32 + sizeofcmds as usize;
    buf.copy_within(off + size..end, off);
    buf[end - size..end].fill(0);
    put_u32(buf, 16, ncmds - 1);
    put_u32(buf, 20, sizeofcmds - size as u32);
    Some((dataoff, datasize))
}

/// What binding one kext did.
pub struct Bound {
    /// The kext executable, aliased imports renamed (and its code signature dropped when there were some).
    pub data: Vec<u8>,
    /// The report: one summary line, then each missing dependency, then each import no dependency exports.
    pub lines: Vec<String>,
    /// Dependencies not in the extensions directory.
    pub missing: Vec<String>,
    /// Imports no dependency exports and no allowed pattern matches.
    pub unresolved: Vec<String>,
}

/// Binds the kext executable `kext` (thin or fat) whose Info.plist is `info_path`, against the dependencies in
/// `extensions` (the KDK's /System/Library/Extensions); `index` is [`crate::deps::bundle_index`] of it.
pub fn bind(
    kext: &[u8],
    kext_name: &str,
    info_path: &Path,
    extensions: &Path,
    index: &BTreeMap<String, std::path::PathBuf>,
    allows: &[regex::Regex],
) -> Result<Bound, String> {
    let (data, _) = thin_x86_64(kext, kext_name)?;
    let info = read_dict(info_path)?;
    let ident = info
        .get("CFBundleIdentifier")
        .and_then(|v| v.as_string())
        .unwrap_or(kext_name)
        .to_string();
    let (mut names, mut aliases, mut missing) = (BTreeSet::new(), HashMap::<String, String>::new(), Vec::new());
    // XNU (getPropertyForHostArch) prefers the architecture's own dependency list; in its own order
    for dep in libraries(&info) {
        let Some(path) = index.get(&dep) else {
            missing.push(dep);
            continue;
        };
        let (n, a) = exports(path)?;
        names.extend(n);
        for (k, v) in a {
            match aliases.get(&k) {
                Some(old) if *old != v => {
                    return Err(format!(
                        "{ident}: {k} is an alias of both {old} and {v} in its dependencies"
                    ))
                }
                Some(_) => {}
                None => {
                    aliases.insert(k, v);
                }
            }
        }
    }
    let syms = symbols(&data);
    let imports: Vec<&Sym> = syms
        .iter()
        .filter(|s| (s.typ & N_TYPE) == N_UNDF && s.typ & N_EXT != 0 && s.typ & N_STAB == 0 && s.value == 0)
        .collect();
    let rebind: Vec<(usize, String)> = imports
        .iter()
        .filter_map(|s| aliases.get(&s.name).map(|t| (s.index, t.clone())))
        .collect();
    let mut unresolved: Vec<String> = imports
        .iter()
        .filter(|s| !names.contains(&s.name))
        .map(|s| s.name.clone())
        .collect();
    unresolved.sort();

    let mut buf = data.clone();
    if !rebind.is_empty() {
        let (lc, _) = find_command(&buf, LC_SYMTAB).ok_or_else(|| format!("{ident}: no symbol table"))?;
        let (symoff, nsyms) = (u32_at(&buf, lc + 8) as usize, u32_at(&buf, lc + 12) as usize);
        let (stroff, strsize) = (u32_at(&buf, lc + 16) as usize, u32_at(&buf, lc + 20) as usize);
        let mut ends = vec![symoff + nsyms * NLIST_SIZE, stroff + strsize];
        if let Some((dy, _)) = find_command(&buf, LC_DYSYMTAB) {
            let v = |i: usize| u32_at(&buf, dy + 8 + 4 * i) as usize;
            // tocoff/ntoc (the entry size does not matter: it must be empty), modtab, extrefs, indirect symbols,
            // external and local relocations
            ends.extend([
                v(6) + v(7) * 4,
                v(10) + v(11) * 4,
                v(12) + v(13) * 4,
                v(14) + v(15) * 8,
                v(16) + v(17) * 8,
            ]);
        }
        let sig = drop_code_signature(&mut buf);
        if ends.iter().max() != Some(&(stroff + strsize)) {
            return Err(format!(
                "{ident}: the string table is not last in __LINKEDIT; cannot extend it"
            ));
        }
        if sig.is_some_and(|(o, _)| (o as usize) < stroff + strsize) {
            return Err(format!("{ident}: the code signature is not after the string table"));
        }
        let mut strtab = buf[stroff..stroff + strsize].to_vec();
        for (i, target) in &rebind {
            let strx = strtab.len() as u32;
            strtab.extend_from_slice(target.as_bytes());
            strtab.push(0);
            put_u32(&mut buf, symoff + i * NLIST_SIZE, strx);
        }
        strtab.resize(align(strtab.len() as u64, 8) as usize, 0);
        buf.truncate(stroff);
        buf.extend_from_slice(&strtab);
        put_u32(&mut buf, lc + 20, strtab.len() as u32);
        let mut le = segment(&segments(&buf), "__LINKEDIT")
            .cloned()
            .ok_or_else(|| format!("{ident}: no __LINKEDIT"))?;
        le.filesize = buf.len() as u64 - le.fileoff;
        le.vmsize = align(le.filesize, PAGE);
        put_segment(&mut buf, &le);
    }

    let mut lines = Vec::new();
    let mut head = format!(
        "kpibind: {ident}: {} imports, {} through KPI aliases",
        imports.len(),
        rebind.len()
    );
    if !rebind.is_empty() {
        let pairs: Vec<String> = rebind
            .iter()
            .map(|(i, t)| format!("{} -> {t}", syms[*i].name))
            .collect();
        head += &format!(" ({})", pairs.join(", "));
    }
    head += &format!(", {} not exported by its dependencies", unresolved.len());
    lines.push(head);
    for dep in &missing {
        lines.push(format!(
            "kpibind: {ident}: dependency {dep} is not in {}",
            extensions.display()
        ));
    }
    for name in &unresolved {
        lines.push(format!("kpibind: {ident}: {name} is not exported by its dependencies"));
    }
    unresolved.retain(|n| !allows.iter().any(|a| a.is_match(n)));
    Ok(Bound {
        data: buf,
        lines,
        missing,
        unresolved,
    })
}
