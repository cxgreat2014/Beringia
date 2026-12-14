// SPDX-License-Identifier: GPL-2.0-only
//! The prelinked kernel's tools on Mach-Os made here: a fat file's slice, the skeleton of a small kernel with a KPI
//! symbol set, a kext's alias import bound through its dependency. The real kernel and KDK are compared with the
//! Python originals outside the tests (s6/cmp in the migration's workspace).
use std::fs;
use std::path::{Path, PathBuf};

use beringia_kc::{deps, kpibind, macho, skeleton};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-kc-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// A segment: name, vmaddr, vmsize, fileoff, filesize, section names.
type Seg<'a> = (&'a str, u64, u64, u64, u64, &'a [&'a str]);

fn name16(s: &str) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[..s.len()].copy_from_slice(s.as_bytes());
    b
}

/// An x86_64 Mach-O: the header, the segments' load commands, an LC_SYMTAB when `symtab` is (symoff, nsyms, stroff,
/// strsize); `len` bytes in all.
fn macho(filetype: u32, segs: &[Seg], symtab: Option<(u32, u32, u32, u32)>, len: usize) -> Vec<u8> {
    let mut cmds = Vec::new();
    let mut n = 0u32;
    for (name, vmaddr, vmsize, fileoff, filesize, sects) in segs {
        n += 1;
        let mut c = Vec::new();
        c.extend(0x19u32.to_le_bytes());
        c.extend(((72 + 80 * sects.len()) as u32).to_le_bytes());
        c.extend(name16(name));
        for v in [vmaddr, vmsize, fileoff, filesize] {
            c.extend(v.to_le_bytes());
        }
        c.extend([7u32, 5, sects.len() as u32, 0].iter().flat_map(|v| v.to_le_bytes()));
        for s in *sects {
            c.extend(name16(s));
            c.extend(name16(name));
            c.extend([0u8; 48]);
        }
        cmds.extend(c);
    }
    if let Some((a, b, c, d)) = symtab {
        n += 1;
        for v in [2u32, 24, a, b, c, d] {
            cmds.extend(v.to_le_bytes());
        }
    }
    let mut out = Vec::new();
    for v in [0xFEED_FACFu32, 0x0100_0007, 3, filetype, n, cmds.len() as u32, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    out.extend(cmds);
    assert!(out.len() <= len);
    out.resize(len, 0);
    out
}

fn nlist(strx: u32, typ: u8, value: u64) -> Vec<u8> {
    let mut e = strx.to_le_bytes().to_vec();
    e.extend([typ, 0, 0, 0]);
    e.extend(value.to_le_bytes());
    e
}

fn info(dir: &Path, id: &str, exe: Option<&str>, extra: &str) {
    let exe = exe.map_or(String::new(), |e| {
        format!("<key>CFBundleExecutable</key><string>{e}</string>")
    });
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("Info.plist"),
        format!(
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string>\
             {exe}{extra}</dict></plist>"
        ),
    )
    .unwrap();
}

#[test]
fn a_fat_file_gives_its_x86_64_slice() {
    let thin = macho(0xB, &[], None, 64);
    let mut fat = Vec::new();
    for v in [0xCAFE_BABEu32, 2, 0x0100_000C, 0, 64, 8, 0, 0x0100_0007, 3, 128, 64, 0] {
        fat.extend(v.to_be_bytes());
    }
    fat.resize(128, 0);
    fat.extend(&thin);
    let (got, ftype) = macho::thin_x86_64(&fat, "fat").unwrap();
    assert_eq!((got, ftype), (thin.clone(), 0xB));
    assert_eq!(macho::thin_x86_64(&thin, "thin").unwrap().0, thin);
    assert!(macho::thin_x86_64(&fat[..120], "cut").is_err());
    assert!(macho::thin_x86_64(b"not a mach-o at all, really", "x")
        .unwrap_err()
        .contains("not an x86_64 Mach-O"));
}

#[test]
fn the_skeleton_places_the_kpi_sets_after_the_kernel_and_lists_them() {
    let d = dir("skeleton");
    let text = 0xffff_ff80_0020_0000u64;
    let segs: [Seg; 4] = [
        ("__TEXT", text, 0x2000, 0, 0x2000, &["__text"]),
        ("__PRELINK_TEXT", 0, 0, 0, 0, &["__text"]),
        ("__PRELINK_INFO", 0, 0, 0, 0, &["__info"]),
        ("__LINKEDIT", text + 0x2000, 0x1800, 0x2000, 0x100, &[]),
    ];
    let kernel = macho(2, &segs, None, 0x2100);
    fs::write(d.join("kernel"), &kernel).unwrap();
    let kpi = d.join("PlugIns");
    info(
        &kpi.join("A.kext"),
        "com.apple.kpi.a",
        Some("A"),
        "<key>IOKitPersonalities</key><dict/><key>N</key><integer>7</integer>",
    );
    fs::write(kpi.join("A.kext/A"), macho(0xB, &[], None, 0x30)).unwrap();
    info(
        &kpi.join("B.kext"),
        "com.apple.b",
        None,
        "<key>S</key><string>a&amp;b</string><key>T</key><true/>",
    );
    fs::write(kpi.join("README"), "not a kext").unwrap();

    let (out, line) = skeleton::skeleton(&d.join("kernel"), &kpi).unwrap();
    // the kernel ends at TEXT + 0x3800 in memory, 0x3000 in the file (page-aligned 0x2100)
    let vm_end = text + 0x4000;
    assert!(
        line.starts_with(&format!(
            "2 pseudo-extensions; __PRELINK_TEXT {vm_end:#x}+0x1000 (file 0x3000"
        )),
        "{line}"
    );
    let segs = macho::segments(&out);
    let pt = macho::segment(&segs, "__PRELINK_TEXT").unwrap();
    assert_eq!(
        (pt.vmaddr, pt.vmsize, pt.fileoff, pt.filesize),
        (vm_end, 0x1000, 0x3000, 0x1000)
    );
    let pi = macho::segment(&segs, "__PRELINK_INFO").unwrap().clone();
    assert_eq!((pi.vmaddr, pi.fileoff), (vm_end + 0x1000, 0x4000));
    assert_eq!(out.len() as u64, 0x4000 + pi.filesize);
    assert_eq!(&out[0x3000..0x3030], &macho(0xB, &[], None, 0x30)[..]);
    let xml = &out[0x4000..];
    let xml = std::str::from_utf8(&xml[..xml.iter().position(|&b| b == 0).unwrap()]).unwrap();
    assert!(
        xml.starts_with("<dict>\n\t<key>_PrelinkInfoDictionary</key>\n\t<array>\n\t\t<dict>\n"),
        "{xml}"
    );
    assert!(!xml.contains("IOKitPersonalities"), "an empty personality list goes");
    assert!(
        xml.contains("\t\t\t<key>N</key>\n\t\t\t<integer>7</integer>\n"),
        "{xml}"
    );
    let load = 0xffff_ff80_0020_2000u64.wrapping_sub(0x8000_0000);
    assert!(xml.contains(&format!(
        "<key>_PrelinkExecutableLoadAddr</key>\n\t\t\t<integer size=\"64\">{load:#x}</integer>"
    )));
    assert!(xml.contains("<string>a&amp;b</string>") && xml.contains("<true/>"));
    assert!(xml.contains("<string>/System/Library/Extensions/System.kext/PlugIns/B.kext</string>"));
    assert!(
        xml.contains("\t<key>_PrelinkKCID</key>\n\t<data>") && xml.ends_with("</data>\n</dict>\n"),
        "{xml}"
    );

    // a kernel already prelinked, and a KPI directory without symbol sets, are refused
    fs::write(d.join("again"), &out).unwrap();
    assert!(skeleton::skeleton(&d.join("again"), &kpi)
        .unwrap_err()
        .contains("already prelinked"));
    fs::remove_dir_all(kpi.join("A.kext")).unwrap();
    assert!(skeleton::skeleton(&d.join("kernel"), &kpi)
        .unwrap_err()
        .contains("no KPI symbol sets"));
}

/// A kext whose one import is `name`: symbols at 0x100, strings at 0x110, `sig` bytes of a code signature after them.
fn kext_importing(name: &str) -> Vec<u8> {
    let mut strtab = b"\0".to_vec();
    strtab.extend(name.as_bytes());
    strtab.push(0);
    let strsize = strtab.len() as u32;
    let segs: [Seg; 1] = [("__LINKEDIT", 0, 0x1000, 0x100, 0x10 + strsize as u64, &[])];
    let mut k = macho(0xB, &segs, Some((0x100, 1, 0x110, strsize)), 0x100);
    k.extend(nlist(1, 0x01, 0));
    k.extend(strtab);
    k
}

#[test]
fn an_alias_import_is_renamed_to_its_target_and_the_rest_is_reported() {
    let d = dir("kpibind");
    let ext = d.join("Extensions");
    // the dependency: a KPI symbol set that exports _foo as an alias of _foo_external
    let dep = ext.join("System.kext/PlugIns/K.kext");
    info(&dep, "com.apple.kpi.k", Some("K"), "<key>OSKernelResource</key><true/>");
    let mut strtab = b"\0_foo\0_foo_external\0".to_vec();
    strtab.resize(24, 0);
    let mut k = macho(0xB, &[], Some((0x100, 1, 0x110, 24)), 0x100);
    k.extend(nlist(1, 0x0B, 6));
    k.extend(strtab);
    fs::write(dep.join("K"), k).unwrap();
    let index = deps::bundle_index(&ext).unwrap();
    assert_eq!(index.keys().collect::<Vec<_>>(), ["com.apple.kpi.k"]);

    let me = d.join("Me.kext");
    info(
        &me,
        "org.example.me",
        None,
        "<key>OSBundleLibraries</key><dict><key>com.apple.kpi.k</key><string>1</string><key>com.apple.gone</key><string>1</string></dict>",
    );
    let kext = kext_importing("_foo");
    let b = kpibind::bind(&kext, "me", &me.join("Info.plist"), &ext, &index, &[]).unwrap();
    assert_eq!(
        b.lines[0],
        "kpibind: org.example.me: 1 imports, 1 through KPI aliases (_foo -> _foo_external), 0 not exported by its dependencies"
    );
    assert_eq!(b.missing, ["com.apple.gone"]);
    assert!(b.lines[1].contains("dependency com.apple.gone is not in"));
    let syms = macho::symbols(&b.data);
    assert_eq!(syms[0].name, "_foo_external");
    assert_eq!(b.data.len() % 8, 0, "the string table ends 8-aligned");
    let le = macho::segment(&macho::segments(&b.data), "__LINKEDIT").unwrap().clone();
    assert_eq!(le.filesize, b.data.len() as u64 - 0x100);

    // an import nobody exports: reported, and left out of the strict list when an allowed pattern matches it
    let other = kext_importing("_RESERVEDThing0");
    let allow = [regex::Regex::new("_RESERVED").unwrap()];
    let b = kpibind::bind(&other, "me", &me.join("Info.plist"), &ext, &index, &[]).unwrap();
    assert_eq!(b.unresolved, ["_RESERVEDThing0"]);
    assert_eq!(b.data, other, "nothing to rename: the kext as it was");
    let b = kpibind::bind(&other, "me", &me.join("Info.plist"), &ext, &index, &allow).unwrap();
    assert!(
        b.unresolved.is_empty()
            && b.lines
                .iter()
                .any(|l| l.ends_with("_RESERVEDThing0 is not exported by its dependencies"))
    );
}

#[test]
fn the_closure_lists_dependencies_first_and_names_what_is_missing() {
    let d = dir("deps");
    let ext = d.join("Extensions");
    info(
        &ext.join("A.kext/Contents"),
        "com.a",
        None,
        "<key>OSBundleLibraries</key><dict><key>com.b</key><string>1</string><key>com.apple.kpi.x</key><string>1</string></dict>\
         <key>OSBundleLibraries_x86_64</key><dict><key>com.c</key><string>1</string><key>com.b</key><string>1</string></dict>",
    );
    info(&ext.join("B.kext"), "com.b", None, "");
    info(
        &ext.join("B.kext/PlugIns/C.kext"),
        "com.c",
        None,
        "<key>OSBundleLibraries</key><dict><key>com.gone</key><string>1</string></dict>",
    );
    let index = deps::bundle_index(&ext).unwrap();
    let (order, problems) = deps::closure(&ext, &index, &["com.a".into()]).unwrap();
    assert_eq!(order, ["B.kext", "B.kext/PlugIns/C.kext", "A.kext"]);
    assert_eq!(problems, ["com.gone: not in the extensions directory"]);
}
