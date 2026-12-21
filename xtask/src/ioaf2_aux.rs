// SPDX-License-Identifier: GPL-2.0-only
//! Generate `BeringiaIOAF2Aux.h` and `BeringiaIOAF2AuxStubs.inc` from the KDK's `IOAcceleratorFamily2` vtable symbol
//! tables (replaced `tools/build/gen_ioaf2_aux.py`, ADR 0015 step 9).
//!
//! The IOAF2 classes BeringiaAccelerator must instantiate (`IOAccelResource2`, `IOAccelSysMemory`, `IOAccelVidMemory`,
//! `IOAccelMemoryMap`, `IOAccelEventMachineFast2`) are abstract or have non-constructing metaclass allocs. This task
//! reconstructs their slot-accurate declarations and concrete `Beringia*` subclasses from the KDK binary (read-only).
use beringia_core::Env;
use beringia_kc::macho::{self, LC_DYSYMTAB};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SPEC: &[(&str, &str, Option<&str>)] = &[
    ("IOAccelMemory", "__ZTV13IOAccelMemory", None),
    ("IOAccelResource2", "__ZTV16IOAccelResource2", None),
    ("IOAccelMemoryMap", "__ZTV16IOAccelMemoryMap", None),
    ("IOAccelSysMemory", "__ZTV16IOAccelSysMemory", Some("IOAccelMemory")),
    ("IOAccelVidMemory", "__ZTV16IOAccelVidMemory", Some("IOAccelMemory")),
    ("IOAccelEventMachine2", "__ZTV20IOAccelEventMachine2", None),
    (
        "IOAccelEventMachineFast2",
        "__ZTV24IOAccelEventMachineFast2",
        Some("IOAccelEventMachine2"),
    ),
];

const CONCRETE: &[(&str, &str)] = &[
    ("IOAccelResource2", "BeringiaResource"),
    ("IOAccelMemoryMap", "BeringiaMemoryMap"),
    ("IOAccelSysMemory", "BeringiaSysMemory"),
    ("IOAccelVidMemory", "BeringiaVidMemory"),
    ("IOAccelEventMachineFast2", "BeringiaEventMachine"),
];

const TYPES: &[&str] = &[
    "IOAccelChannel2",
    "IOAccelNewResourceArgs",
    "IOAccelResourcePrivate",
    "IOAccelGetResourceInfoReturnData",
    "IOSurfaceDeviceCache",
    "IOAccelSurface",
    "IOAccelEvent",
    "IOAccelTask",
    "IOAccelMemoryMap",
    "IOAccelShared2",
    "IOAccelClientSharedRO",
    "IOAccelClientSharedRW",
    "IOAccelMemory",
    "IOAccelSysMemory",
    "IOAccelVidMemory",
    "IORangeAllocator",
    "IOGraphicsAccelerator2",
    "IOMemoryDescriptor",
    "IOAccelEventQueue",
    "IOSurface",
    "vendevtCommandRec",
    "vendevtBarrierRec",
];

fn instance_size(cls: &str) -> u32 {
    match cls {
        "IOAccelMemory" => 0xb0,
        "IOAccelResource2" => 0x180,
        "IOAccelMemoryMap" => 0x118,
        "IOAccelSysMemory" => 0x198,
        "IOAccelVidMemory" => 0x110,
        "IOAccelEventMachine2" => 0xf0,
        "IOAccelEventMachineFast2" => 0xd30,
        _ => unreachable!("unknown IOAF2 class {cls}"),
    }
}

/// Pure-slot names/signatures from AppleParavirtGPU's concrete subclasses: `(signature, return type)`.
fn pure_sig(cls: &str, slot: usize) -> Option<(&'static str, &'static str)> {
    Some(match (cls, slot) {
        ("IOAccelResource2", 58) => ("rebuildPagingBuffer()", "bool"),
        ("IOAccelResource2", 60) => ("getLevelOffset(unsigned char, unsigned char, int*)", "bool"),
        ("IOAccelResource2", 61) => ("getBackingLevelOffset(unsigned char, unsigned char, int*)", "bool"),
        ("IOAccelResource2", 62) => (
            "calculateIOSurfaceDeviceCacheVRAMBytes(unsigned long long*, unsigned long long*)",
            "bool",
        ),
        ("IOAccelResource2", 63) => ("addToAperture()", "bool"),
        ("IOAccelResource2", 64) => ("removeFromAperture()", "bool"),
        ("IOAccelResource2", 65) => ("getApertureMemoryDescriptor(unsigned long long*)", "bool"),
        ("IOAccelMemoryMap", 46) => ("commitIntoGPUPageTable()", "bool"),
        ("IOAccelMemoryMap", 47) => ("releaseFromGPUPageTable()", "bool"),
        ("IOAccelMemoryMap", 48) => ("updateGPUPageTable()", "bool"),
        ("IOAccelVidMemory", 61) => ("allocPhysical()", "bool"),
        ("IOAccelVidMemory", 62) => ("deallocPhysical()", "bool"),
        ("IOAccelEventMachineFast2", 84) => ("writeStamp(int, vendevtCommandRec*, unsigned int)", "bool"),
        ("IOAccelEventMachineFast2", 85) => ("prepareBarrier(vendevtBarrierRec*)", "bool"),
        ("IOAccelEventMachineFast2", 86) => ("completeBarrier(vendevtBarrierRec*)", "bool"),
        ("IOAccelEventMachineFast2", 87) => ("writeBarrierElement(vendevtBarrierRec*, int, unsigned int)", "bool"),
        _ => return None,
    })
}

fn osobj_ret(sig: &str) -> Option<&'static str> {
    Some(match sig {
        "getRetainCount() const" => "int",
        "retain() const" | "release() const" | "free()" => "void",
        "init()" | "serialize(OSSerialize*) const" => "bool",
        _ => return None,
    })
}

#[derive(Clone, Debug)]
struct Row {
    idx: usize,
    sym: String,
    ext: bool,
    pure: bool,
}

#[derive(Clone, Debug)]
struct Decl {
    sig: String,
    ret: String,
    pure: bool,
    local: bool,
}

fn v2o(segs: &[macho::Segment], v: u64) -> Option<usize> {
    for s in segs {
        if s.vmaddr <= v && v < s.vmaddr.saturating_add(s.vmsize) && (v - s.vmaddr) < s.filesize {
            return Some((s.fileoff + (v - s.vmaddr)) as usize);
        }
    }
    None
}

fn load_symbols(nm: &Path, binary: &Path) -> Result<HashMap<u64, (String, bool)>, String> {
    let out = Command::new(nm)
        .args(["-nm"])
        .arg(binary)
        .output()
        .map_err(|e| format!("{}: {e}", nm.display()))?;
    if !out.status.success() {
        return Err(format!(
            "{} failed ({}): {}",
            nm.display(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let mut map = HashMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let name = parts[parts.len() - 1];
        if !name.starts_with("__Z") {
            continue;
        }
        let Ok(av) = u64::from_str_radix(parts[0], 16) else {
            continue;
        };
        let ext = parts[parts.len() - 2] == "external";
        map.entry(av).or_insert_with(|| (name.to_string(), ext));
    }
    Ok(map)
}

fn demangle(cxxfilt: &Path, names: &[String]) -> Result<HashMap<String, String>, String> {
    let mangled: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|n| n.starts_with("__Z"))
        .collect();
    if mangled.is_empty() {
        return Ok(HashMap::new());
    }
    let mut child = Command::new(cxxfilt)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", cxxfilt.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(mangled.join("\n").as_bytes())
            .map_err(|e| format!("write to {}: {e}", cxxfilt.display()))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("wait {}: {e}", cxxfilt.display()))?;
    if !out.status.success() {
        return Err(format!(
            "{} failed ({}): {}",
            cxxfilt.display(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let dm: Vec<&str> = text.lines().collect();
    let mut map = HashMap::new();
    if dm.len() == mangled.len() {
        for (m, d) in mangled.into_iter().zip(dm) {
            map.insert(m.to_string(), d.to_string());
        }
    }
    Ok(map)
}

fn strip_prefix(demangled: &HashMap<String, String>, cls: &str, sym: &str) -> Option<String> {
    let t = demangled.get(sym).map(String::as_str).unwrap_or(sym);
    let pre = format!("{cls}::");
    t.strip_prefix(&pre).map(str::to_string)
}

fn owner_class(demangled: &HashMap<String, String>, sym: &str) -> Option<String> {
    let t = demangled.get(sym).map(String::as_str).unwrap_or(sym);
    let idx = t.find("::")?;
    let head = &t[..idx];
    let mut chars = head.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Some(head.to_string())
    } else {
        None
    }
}

fn ret_for(sig: &str) -> &'static str {
    let name = sig.split('(').next().unwrap_or("");
    if name == "getLength" {
        "unsigned long long"
    } else {
        "bool"
    }
}

fn params_of(sig: &str) -> Vec<String> {
    let Some(i) = sig.find('(') else {
        return Vec::new();
    };
    let Some(j) = sig.rfind(')') else {
        return Vec::new();
    };
    let inner = sig[i + 1..j].trim();
    if inner.is_empty() || inner == "void" {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut cur = String::new();
    for ch in inner.chars() {
        match ch {
            '(' | '<' | '[' => {
                depth += 1;
                cur.push(ch);
            }
            ')' | '>' | ']' => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                parts.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    parts.push(cur.trim().to_string());
    parts
}

fn sig_suffix(sig: &str) -> &str {
    sig.rfind(')').map(|j| &sig[j + 1..]).unwrap_or("")
}

fn stub_body(cls: &str, i: usize, e: &Decl) -> &'static str {
    let name = e.sig.split('(').next().unwrap_or("");
    if cls == "IOAccelResource2" && i == 3 {
        return "return *(volatile const int *)((const UInt8 *)this + 0x2c);";
    }
    if name == "getLength" {
        if cls == "IOAccelMemoryMap" {
            return "return 0;   /* IOAccelMemoryMap::getLength forwards to the mapped memory */";
        }
        return "return *(volatile const unsigned long long *)((const UInt8 *)this + 0x40);";
    }
    match e.ret.as_str() {
        "bool" => "return false;",
        "int" | "unsigned long long" => "return 0;",
        "void" => "",
        _ => "return {};",
    }
}

fn render(rows_by_cls: &HashMap<&str, Vec<Row>>, demangled: &HashMap<String, String>) -> (String, String, Vec<String>) {
    let sup_map: HashMap<&str, Option<&str>> = SPEC.iter().map(|&(c, _, s)| (c, s)).collect();
    let mut decl: HashMap<&str, BTreeMap<usize, Decl>> = HashMap::new();

    for &(cls, _, sup) in SPEC {
        let base = sup.and_then(|s| rows_by_cls.get(s));
        let own_start = base.map_or(35, Vec::len);
        let mut dd = BTreeMap::new();
        let rows = &rows_by_cls[cls];

        for r in rows {
            let i = r.idx;
            if i >= 35 {
                break;
            }
            if matches!(i, 0 | 1 | 7) {
                continue;
            }
            let Some(sig) = strip_prefix(demangled, cls, &r.sym) else {
                continue;
            };
            let Some(ret) = osobj_ret(&sig) else {
                continue;
            };
            dd.insert(
                i,
                Decl {
                    sig,
                    ret: ret.to_string(),
                    pure: false,
                    local: !r.ext,
                },
            );
        }

        for r in rows {
            let i = r.idx;
            if i < 35 {
                continue;
            }
            if let (Some(sup_name), Some(base_rows)) = (sup, base) {
                if i < own_start {
                    let b = &base_rows[i];
                    if b.sym == r.sym {
                        continue;
                    }
                    let be = &decl[sup_name][&i];
                    if r.pure {
                        if !be.pure {
                            dd.insert(
                                i,
                                Decl {
                                    sig: be.sig.clone(),
                                    ret: be.ret.clone(),
                                    pure: true,
                                    local: false,
                                },
                            );
                        }
                        continue;
                    }
                    dd.insert(
                        i,
                        Decl {
                            sig: be.sig.clone(),
                            ret: be.ret.clone(),
                            pure: false,
                            local: !r.ext,
                        },
                    );
                    continue;
                }
            }
            if let Some((sig, ret)) = pure_sig(cls, i) {
                dd.insert(
                    i,
                    Decl {
                        sig: sig.to_string(),
                        ret: ret.to_string(),
                        pure: true,
                        local: false,
                    },
                );
                continue;
            }
            if r.pure {
                let mut found = None;
                for &(c2, _, sup2) in SPEC {
                    if sup2 != Some(cls) {
                        continue;
                    }
                    let rr = &rows_by_cls[c2];
                    if i < rr.len() && !rr[i].pure {
                        if let Some(s) = strip_prefix(demangled, c2, &rr[i].sym) {
                            found = Some(s);
                            break;
                        }
                    }
                }
                let sig = found.unwrap_or_else(|| format!("_beringiaPure{cls}{i:02}()"));
                dd.insert(
                    i,
                    Decl {
                        sig,
                        ret: "bool".to_string(),
                        pure: true,
                        local: false,
                    },
                );
            } else {
                let oc = owner_class(demangled, &r.sym);
                let sig =
                    strip_prefix(demangled, cls, &r.sym).unwrap_or_else(|| format!("_beringiaForeign{cls}{i:02}()"));
                let ret = ret_for(&sig).to_string();
                dd.insert(
                    i,
                    Decl {
                        sig,
                        ret,
                        pure: false,
                        local: !r.ext || oc.as_deref() != Some(cls),
                    },
                );
            }
        }
        decl.insert(cls, dd);
    }

    let base_entry = |cls: &str, i: usize| -> Option<Decl> {
        let mut c = Some(cls);
        while let Some(name) = c {
            if let Some(e) = decl.get(name).and_then(|m| m.get(&i)) {
                return Some(e.clone());
            }
            c = sup_map.get(name).copied().flatten();
        }
        None
    };

    let mut summary = Vec::new();
    let mut overrides: HashMap<&str, BTreeMap<usize, Decl>> = HashMap::new();
    for &(cls, _) in CONCRETE {
        let mut need = BTreeMap::new();
        for r in &rows_by_cls[cls] {
            let i = r.idx;
            if r.pure || !r.ext {
                match base_entry(cls, i) {
                    Some(e) => {
                        need.insert(i, e);
                    }
                    None if i < 35 => {}
                    None => summary.push(format!("WARNING: {cls} slot {i} has no declaration")),
                }
            }
        }
        overrides.insert(cls, need);
    }

    let mut h = vec![
        "// SPDX-License-Identifier: APSL-2.0".to_string(),
        "/* Generated by cargo xtask ioaf2-aux - do not edit.".to_string(),
        " * Slot-accurate declarations of the abstract IOAF2 classes (KDK 25A349".to_string(),
        " * x86_64) and concrete Beringia subclasses that fill their pure and".to_string(),
        " * local-symbol slots.  Pure signatures recovered from AppleParavirtGPU. */".to_string(),
        "#ifndef _BERINGIA_IOAF2_AUX_H".to_string(),
        "#define _BERINGIA_IOAF2_AUX_H".to_string(),
        "#include <libkern/c++/OSObject.h>".to_string(),
        "#include <IOKit/IOTypes.h>".to_string(),
        "#include \"IOGraphicsAccelerator2.h\"".to_string(),
        String::new(),
    ];
    for t in TYPES {
        h.push(format!("class {t};"));
    }
    h.push(String::new());

    for &(cls, _, sup) in SPEC {
        let base_name = sup.unwrap_or("OSObject");
        let sz = instance_size(cls);
        h.push(format!("class {cls} : public {base_name}"));
        h.push("{".to_string());
        h.push(format!("\tOSDeclareDefaultStructors({cls})"));
        h.push("public:".to_string());
        for (&i, e) in &decl[cls] {
            let kind = if e.pure {
                "pure"
            } else if e.local {
                "LOCAL"
            } else {
                "ext"
            };
            if e.pure {
                h.push(format!(
                    "\t/* {i:3} +0x{:03x} {kind} */ virtual {} {} = 0;",
                    i * 8,
                    e.ret,
                    e.sig
                ));
            } else {
                h.push(format!(
                    "\t/* {i:3} +0x{:03x} {kind} */ virtual {} {};",
                    i * 8,
                    e.ret,
                    e.sig
                ));
            }
        }
        h.push(format!(
            "\t/* opaque tail padding: real instance size 0x{sz:x}, base sizeof({base_name}) */"
        ));
        h.push(format!(
            "\talignas(8) UInt8 _beringiaReserved[0x{sz:x} - sizeof({base_name})];"
        ));
        h.push("};".to_string());
        h.push(format!("static_assert(sizeof({cls}) == 0x{sz:x}, \"{cls} size\");"));
        h.push(String::new());
    }

    for &(cls, name) in CONCRETE {
        h.push(format!("class {name} : public {cls}"));
        h.push("{".to_string());
        h.push(format!("\tOSDeclareDefaultStructors({name})"));
        h.push("public:".to_string());
        for (&i, e) in &overrides[cls] {
            let kind = if e.pure { "pure" } else { "local" };
            h.push(format!(
                "\t/* {i:3} +0x{:03x} {kind} */ virtual {} {} APPLE_KEXT_OVERRIDE;",
                i * 8,
                e.ret,
                e.sig
            ));
        }
        h.push("};".to_string());
        h.push(String::new());
    }
    h.push("#endif /* _BERINGIA_IOAF2_AUX_H */".to_string());

    let mut c = vec![
        "// SPDX-License-Identifier: APSL-2.0".to_string(),
        "/* Generated by cargo xtask ioaf2-aux - do not edit.  Inert stubs for slots that are pure or local in"
            .to_string(),
        " * the KDK: some differ from Apple's code (IOAccelMemoryMap::matchOptionBits returns false and getLength 0;"
            .to_string(),
        " * the IOAccelSysMemory/IOAccelVidMemory tag accessors do not store).  Harmless while nothing maps a resource"
            .to_string(),
        " * into a task; revisit with the CPU Metal plugin work. */".to_string(),
    ];
    for &(cls, name) in CONCRETE {
        for (&i, e) in &overrides[cls] {
            let ps = params_of(&e.sig);
            let plist = ps
                .iter()
                .enumerate()
                .map(|(n, t)| format!("{t} p{n}"))
                .collect::<Vec<_>>()
                .join(", ");
            let suffix = sig_suffix(&e.sig);
            let body = stub_body(cls, i, e);
            let method = e.sig.split('(').next().unwrap_or("");
            c.push(format!("{} {name}::{method}({plist}){suffix}\n{{\n\t{body}\n}}", e.ret));
            c.push(String::new());
        }
    }

    for &(cls, _, _) in SPEC {
        let pure: Vec<usize> = decl[cls].iter().filter(|(_, x)| x.pure).map(|(&i, _)| i).collect();
        let loc: Vec<usize> = decl[cls]
            .iter()
            .filter(|(_, x)| !x.pure && x.local)
            .map(|(&i, _)| i)
            .collect();
        summary.push(format!(
            "{cls}: {} declared, pure={pure:?} local={loc:?}",
            decl[cls].len()
        ));
    }
    for &(cls, name) in CONCRETE {
        summary.push(format!("{name} overrides {} slots", overrides[cls].len()));
    }

    (format!("{}\n", h.join("\n")), format!("{}\n", c.join("\n")), summary)
}

fn generate(kdk_ext: &Path, toolchain: &Path, cxxfilt: &Path, out_dir: &Path) -> Result<Vec<String>, String> {
    let kdk = kdk_ext.join("IOAcceleratorFamily2.kext/Contents/MacOS/IOAcceleratorFamily2");
    let nm = toolchain.join("toolchain/bin/x86_64-apple-darwin-nm");
    let raw = fs::read(&kdk).map_err(|e| format!("{}: {e}", kdk.display()))?;
    let (data, _) = macho::thin_x86_64(&raw, &kdk.to_string_lossy())?;
    let segs = macho::segments(&data);
    let syms = macho::symbols(&data);
    let addr_sym = load_symbols(&nm, &kdk)?;

    let (dysym_off, _) =
        macho::find_command(&data, LC_DYSYMTAB).ok_or_else(|| format!("{}: missing LC_DYSYMTAB", kdk.display()))?;
    let extreloff = macho::u32_at(&data, dysym_off + 16 * 4) as usize;
    let nextrel = macho::u32_at(&data, dysym_off + 17 * 4) as usize;

    let sym_names: HashMap<usize, &str> = syms.iter().map(|s| (s.index, s.name.as_str())).collect();
    let mut rel: HashMap<u64, String> = HashMap::new();
    for i in 0..nextrel {
        let o = extreloff + 8 * i;
        let a = macho::u32_at(&data, o) as u64;
        let b = macho::u32_at(&data, o + 4);
        let name = sym_names.get(&((b & 0x00ff_ffff) as usize)).copied().unwrap_or("?");
        rel.insert(a, name.to_string());
    }

    let mut vsym: HashMap<&str, u64> = HashMap::new();
    for s in &syms {
        if s.name.starts_with("__ZTV") && s.value != 0 {
            vsym.entry(s.name.as_str()).or_insert(s.value);
        }
    }

    let mut rows_by_cls: HashMap<&str, Vec<Row>> = HashMap::new();
    let mut all_syms = Vec::new();
    for &(cls, vt, _) in SPEC {
        let &addr = vsym
            .get(vt)
            .ok_or_else(|| format!("{}: missing vtable symbol {vt}", kdk.display()))?;
        let mut out = Vec::new();
        let mut k = 2u64;
        loop {
            let a = addr + k * 8;
            let Some(oa) = v2o(&segs, a) else {
                break;
            };
            let val = macho::u64_at(&data, oa);
            if val == 0 && !rel.contains_key(&a) {
                break;
            }
            let (sym, ext) = if val != 0 {
                match addr_sym.get(&val) {
                    Some((s, e)) => (s.clone(), *e),
                    None => (format!("__addr_{val:x}"), true),
                }
            } else {
                (rel[&a].clone(), true)
            };
            all_syms.push(sym.clone());
            let pure = sym == "___cxa_pure_virtual";
            out.push(Row {
                idx: (k - 2) as usize,
                sym,
                ext,
                pure,
            });
            k += 1;
        }
        rows_by_cls.insert(cls, out);
    }

    let demangled = demangle(cxxfilt, &all_syms)?;
    let (h, c, summary) = render(&rows_by_cls, &demangled);
    fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let out_h = out_dir.join("BeringiaIOAF2Aux.h");
    let out_c = out_dir.join("BeringiaIOAF2AuxStubs.inc");
    fs::write(&out_h, h).map_err(|e| format!("{}: {e}", out_h.display()))?;
    fs::write(&out_c, c).map_err(|e| format!("{}: {e}", out_c.display()))?;
    Ok(summary)
}

pub fn run(root: &Path, args: &[String]) -> i32 {
    let mut out_dir: Option<PathBuf> = None;
    let mut kdk_ext: Option<PathBuf> = None;
    let mut toolchain: Option<PathBuf> = None;
    let mut cxxfilt: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                println!(
                    "usage: cargo xtask ioaf2-aux [--out DIR] [--kdk-extensions DIR] [--toolchain DIR] [--cxxfilt PATH]"
                );
                return 0;
            }
            "--out" if i + 1 < args.len() => {
                out_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--kdk-extensions" if i + 1 < args.len() => {
                kdk_ext = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--toolchain" if i + 1 < args.len() => {
                toolchain = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--cxxfilt" if i + 1 < args.len() => {
                cxxfilt = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            other => {
                eprintln!("ioaf2-aux: unknown argument: {other}");
                return 2;
            }
        }
    }

    let env = Env::load(root).ok();
    let kdk_ext = kdk_ext
        .or_else(|| std::env::var_os("BERINGIA_KDK_EXTENSIONS").map(PathBuf::from))
        .or_else(|| env.as_ref().and_then(|e| e.path("BERINGIA_KDK_EXTENSIONS").ok()));
    let Some(kdk_ext) = kdk_ext else {
        eprintln!("ioaf2-aux: set BERINGIA_KDK_EXTENSIONS or pass --kdk-extensions");
        return 2;
    };
    let toolchain = toolchain
        .or_else(|| std::env::var_os("BERINGIA_TOOLCHAIN").map(PathBuf::from))
        .or_else(|| env.as_ref().and_then(|e| e.path("BERINGIA_TOOLCHAIN").ok()));
    let Some(toolchain) = toolchain else {
        eprintln!("ioaf2-aux: set BERINGIA_TOOLCHAIN or pass --toolchain");
        return 2;
    };
    let cxxfilt = cxxfilt
        .or_else(|| std::env::var_os("BERINGIA_CXXFILT").map(PathBuf::from))
        .or_else(|| env.as_ref().and_then(|e| e.get("BERINGIA_CXXFILT")).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/usr/lib/llvm-21/bin/llvm-cxxfilt"));
    let out_dir = out_dir.unwrap_or_else(|| root.join("native/macos/kexts/BeringiaFramebuffer"));

    match generate(&kdk_ext, &toolchain, &cxxfilt, &out_dir) {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            0
        }
        Err(e) => {
            eprintln!("ioaf2-aux: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_and_suffix_handle_nested_and_const() {
        assert_eq!(params_of("init()"), Vec::<String>::new());
        assert_eq!(params_of("init(void)"), Vec::<String>::new());
        assert_eq!(
            params_of("foo(unsigned char, int (*)(int, int), unsigned long long*) const"),
            vec!["unsigned char", "int (*)(int, int)", "unsigned long long*"]
        );
        assert_eq!(sig_suffix("getLength() const"), " const");
        assert_eq!(sig_suffix("prepare()"), "");
    }

    #[test]
    fn owner_and_return_type_rules() {
        let dm = HashMap::from([
            ("__Z1".to_string(), "IOAccelMemory::getLength() const".to_string()),
            ("__Z2".to_string(), "___cxa_pure_virtual".to_string()),
        ]);
        assert_eq!(owner_class(&dm, "__Z1").as_deref(), Some("IOAccelMemory"));
        assert_eq!(owner_class(&dm, "__Z2"), None);
        assert_eq!(ret_for("getLength() const"), "unsigned long long");
        assert_eq!(ret_for("prepare()"), "bool");
    }

    #[test]
    fn stub_bodies_match_special_cases() {
        let rc = Decl {
            sig: "getRetainCount() const".into(),
            ret: "int".into(),
            pure: false,
            local: true,
        };
        assert!(stub_body("IOAccelResource2", 3, &rc).contains("+ 0x2c"));
        let gl = Decl {
            sig: "getLength() const".into(),
            ret: "unsigned long long".into(),
            pure: false,
            local: true,
        };
        assert!(stub_body("IOAccelMemoryMap", 45, &gl).starts_with("return 0;"));
        assert!(stub_body("IOAccelSysMemory", 36, &gl).contains("+ 0x40"));
    }
}
