// SPDX-License-Identifier: GPL-2.0-only
//! The native layout's volumes written from a made-up update (was tools/disk/build-native.sh's writing part), the
//! volumes plain directories mounted one at a time.
#![cfg(unix)]
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use beringia_image::build::{check_inputs, firmlinks, write_volumes, Inputs, Kind, Volumes, CRYPTEX1};
use beringia_image::patch::Owner;
use beringia_testdata::{Aar, Field};

struct Dirs {
    root: PathBuf,
    cur: Option<usize>,
    order: Vec<usize>,
}

impl Volumes for Dirs {
    fn mount(&mut self, n: usize) -> Result<PathBuf, String> {
        assert_eq!(self.cur, None, "one volume at a time");
        self.cur = Some(n);
        self.order.push(n);
        let d = self.root.join(n.to_string());
        fs::create_dir_all(&d).unwrap();
        Ok(d)
    }
    fn umount(&mut self) -> Result<(), String> {
        assert!(self.cur.take().is_some());
        Ok(())
    }
}

fn entry(kind: u8, path: &str, mode: u64, flags: u64) -> Vec<Field> {
    vec![
        Field::Int("TYP", 1, u64::from(kind)),
        Field::Text("PAT", path.as_bytes().to_vec()),
        Field::Int("UID", 1, 0),
        Field::Int("GID", 1, 0),
        Field::Int("MOD", 2, mode),
        Field::Int("FLG", 4, flags),
        Field::Raw("MTM", b'S', 1_700_000_000u64.to_le_bytes().to_vec()),
    ]
}

fn file(a: &mut Aar, path: &str, data: &[u8], flags: u64) {
    let mut f = entry(b'F', path, 0o644, flags);
    f.push(Field::Blob("DAT", b'B', data.to_vec()));
    a.entry(&f);
}

fn dir(a: &mut Aar, path: &str) {
    a.entry(&entry(b'D', path, 0o755, 0));
}

fn pbzx(archive: &[u8]) -> Vec<u8> {
    let mut p = b"pbzx".to_vec();
    p.extend((1u64 << 24).to_be_bytes());
    p.extend((archive.len() as u64).to_be_bytes());
    p.extend((archive.len() as u64).to_be_bytes());
    p.extend_from_slice(archive);
    p
}

const FIRMLINKS: &str =
    "/Applications\tApplications\n/Library\tLibrary\n/Users\tUsers\n/AppleInternal\tAppleInternal\n";

/// An update's payloadv2: the system with a firmlinked /Applications that holds Safari, the Data template, the
/// Bluetooth audio plug-in; `extra` more files.
fn payload(d: &Path, extra: &[&str]) -> PathBuf {
    let p = d.join("payloadv2");
    fs::create_dir_all(&p).unwrap();
    let mut a = Aar::new();
    for x in [
        "",
        "usr",
        "usr/share",
        "Applications",
        "Applications/Safari.app",
        "Library",
        "Users",
        "System",
        "System/Library",
        "System/Library/Templates",
        "System/Library/Templates/Data",
        "System/Library/Templates/Data/Library",
        "System/Library/Templates/Data/Library/Preferences",
        "System/Library/Templates/Data/private",
        "System/Library/Templates/Data/private/var",
        "System/Library/Templates/Data/private/var/db",
        "System/Library/Audio",
        "System/Library/Audio/Plug-Ins",
        "System/Library/Audio/Plug-Ins/HAL",
        "System/Library/Audio/Plug-Ins/HAL/BTAudioHALPlugin.driver",
        "System/Library/CoreServices",
    ] {
        dir(&mut a, x);
    }
    file(&mut a, "usr/share/firmlinks", FIRMLINKS.as_bytes(), 0);
    file(&mut a, "Applications/Safari.app/Info.plist", b"safari", 0x80000);
    file(
        &mut a,
        "System/Library/Templates/Data/Library/Preferences/x.plist",
        b"pref",
        0,
    );
    file(
        &mut a,
        "System/Library/Audio/Plug-Ins/HAL/BTAudioHALPlugin.driver/Info.plist",
        b"bt",
        0,
    );
    file(
        &mut a,
        "System/Library/CoreServices/SystemVersion.plist",
        b"26.5.1",
        0x80000,
    );
    for x in extra {
        file(&mut a, x, b"extra", 0);
    }
    fs::write(p.join("payload.000"), pbzx(&a.finish())).unwrap();
    fs::write(p.join("links.txt"), b"").unwrap();
    let mut f = Aar::new();
    for x in ["", "Applications", "Library", "Users"] {
        f.entry(&entry(b'D', x, 0o755, 0x0080_0000));
    }
    fs::write(p.join("firmlinks_payload"), f.finish()).unwrap();
    p
}

fn cryptex1(d: &Path) -> PathBuf {
    let c = d.join("cryptex1");
    fs::create_dir_all(&c).unwrap();
    for f in CRYPTEX1 {
        fs::write(c.join(f), f).unwrap();
    }
    c
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-build-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn me(d: &Path) -> Owner {
    let m = fs::metadata(d).unwrap();
    Owner {
        uid: m.uid(),
        gid: m.gid(),
    }
}

fn inputs<'a>(payload: &'a Path, cx: &'a Path, kind: Kind, owner: Owner) -> Inputs<'a> {
    Inputs {
        payload,
        cryptex1: cx,
        group: "0A1B2C3D-0000-4000-8000-00000000AAAA",
        kind,
        xattr_prefix: "user.".into(),
        owners: false,
        owner,
    }
}

fn ino(p: &Path) -> u64 {
    fs::symlink_metadata(p).unwrap().ino()
}

#[test]
fn a_new_image_has_the_firmlinked_content_on_data_the_cryptexes_on_preboot_and_the_deviations() {
    let d = scratch("image");
    let (p, cx) = (payload(&d, &[]), cryptex1(&d));
    check_inputs(&p, &cx, Kind::Image).unwrap();
    let mut v = Dirs {
        root: d.join("vol"),
        cur: None,
        order: vec![],
    };
    let mut said = Vec::new();
    let flags = write_volumes(&mut v, &inputs(&p, &cx, Kind::Image, me(&d)), &mut |s| said.push(s)).unwrap();
    assert_eq!(v.order, [0, 1, 2]);
    let (sys, data, pre) = (d.join("vol/0"), d.join("vol/1"), d.join("vol/2"));
    // System: the firmlinked directory emptied, its content on Data; the mount points; the plug-in out
    assert!(sys.join("Applications").is_dir());
    assert_eq!(fs::read_dir(sys.join("Applications")).unwrap().count(), 0);
    assert!(data.join("Applications/Safari.app/Info.plist").is_file());
    for m in ["Data", "Preboot", "VM"] {
        assert!(sys.join("System/Volumes").join(m).is_dir());
    }
    // v1.2.0 SSV purity: /System stays 100% unmodified (BTAudioHALPlugin.driver is never moved out).
    assert!(sys
        .join("System/Library/Audio/Plug-Ins/HAL/BTAudioHALPlugin.driver/Info.plist")
        .is_file());
    assert!(!sys.join("System/Library/Audio/Plug-Ins/HAL.beringia-disabled").exists());
    // Data: the template, the firmlink targets (not AppleInternal: the update makes no such firmlink), the overrides
    assert!(data.join("Library/Preferences/x.plist").is_file());
    assert!(data.join("Users").is_dir() && !data.join("AppleInternal").exists());
    assert!(
        said.iter().any(|s| s == "firmlink target not in the template: Users"),
        "{said:?}"
    );
    let off = fs::read_to_string(data.join("private/var/db/com.apple.xpc.launchd/disabled.plist")).unwrap();
    assert!(off.contains("com.apple.cloudd"));
    assert!(
        !off.contains("com.apple.bluetoothd"),
        "bluetoothd runs: IOBluetoothFamily is in the kernel collection and it answers Unsupported"
    );
    // Preboot: cryptex1 and the clone of os.dmg, a file of its own
    let c = pre.join("0A1B2C3D-0000-4000-8000-00000000AAAA/cryptex1/current");
    for f in CRYPTEX1.iter().chain(&["os.clone.dmg"]) {
        assert!(c.join(f).is_file(), "{f}");
    }
    assert_ne!(ino(&c.join("os.dmg")), ino(&c.join("os.clone.dmg")));
    // the flags: each on the volume that keeps its inode
    let sv = ino(&sys.join("System/Library/CoreServices/SystemVersion.plist"));
    assert_eq!(flags[0].get(&sv), Some(&0x80000));
    let safari = ino(&data.join("Applications/Safari.app/Info.plist"));
    assert_eq!(flags[1].get(&safari), Some(&0x80000));
    assert!(
        flags[0].len() >= 4,
        "the firmlinked directories' SF_FIRMLINK too: {:?}",
        flags[0]
    );
}

#[test]
fn the_bootstrap_has_the_cache_on_system_and_no_cryptex1() {
    let d = scratch("bootstrap");
    let p = payload(&d, &[]);
    let cx = d.join("cache");
    fs::create_dir_all(cx.join("System/Library/dyld")).unwrap();
    fs::write(cx.join("System/Library/dyld/dyld_shared_cache_x86_64h"), b"cache").unwrap();
    fs::write(cx.join("System/Library/dyld/dyld_shared_cache_x86_64h.01"), b"sub").unwrap();
    assert!(check_inputs(&p, &cx, Kind::Image).unwrap_err().starts_with("no "));
    check_inputs(&p, &cx, Kind::Bootstrap).unwrap();
    let mut v = Dirs {
        root: d.join("vol"),
        cur: None,
        order: vec![],
    };
    let flags = write_volumes(&mut v, &inputs(&p, &cx, Kind::Bootstrap, me(&d)), &mut |_| ()).unwrap();
    let cache = d.join("vol/0/System/Library/dyld/dyld_shared_cache_x86_64h");
    assert!(cache.is_file());
    assert_eq!(flags[0].get(&ino(&cache)), Some(&0x80000));
    assert_eq!(
        fs::read_dir(d.join("vol/2")).unwrap().count(),
        0,
        "no cryptex1 on Preboot"
    );
}

#[test]
fn an_update_keeps_the_users_data_and_replaces_the_systems_entries() {
    let d = scratch("update");
    let (p, cx) = (payload(&d, &[]), cryptex1(&d));
    let (sys, data) = (d.join("vol/0"), d.join("vol/1"));
    fs::create_dir_all(sys.join("old")).unwrap();
    fs::create_dir_all(data.join("Applications/Safari.app")).unwrap();
    fs::write(data.join("Applications/Safari.app/stale"), b"old").unwrap();
    fs::create_dir_all(data.join("Applications/Mine.app")).unwrap();
    fs::create_dir_all(data.join("Users/beringia")).unwrap();
    // an image of before 2026-12-18 has bluetoothd disabled
    let off = data.join("private/var/db/com.apple.xpc.launchd/disabled.plist");
    fs::create_dir_all(off.parent().unwrap()).unwrap();
    fs::write(
        &off,
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>"#,
            "<key>com.apple.bluetoothd</key><true/><key>com.apple.mine</key><true/></dict></plist>"
        ),
    )
    .unwrap();
    let mut v = Dirs {
        root: d.join("vol"),
        cur: None,
        order: vec![],
    };
    let mut said = Vec::new();
    write_volumes(&mut v, &inputs(&p, &cx, Kind::Update, me(&d)), &mut |s| said.push(s)).unwrap();
    assert!(!sys.join("old").exists(), "the old system goes whole");
    assert!(data.join("Applications/Safari.app/Info.plist").is_file());
    assert!(
        !data.join("Applications/Safari.app/stale").exists(),
        "a bundle is replaced whole"
    );
    assert!(data.join("Applications/Mine.app").is_dir() && data.join("Users/beringia").is_dir());
    assert!(
        !data.join("Library/Preferences/x.plist").exists(),
        "the template seeds a new Data volume only"
    );
    assert!(
        said.iter().any(|s| s == "the update replaces Applications/Safari.app"),
        "{said:?}"
    );
    let off = fs::read_to_string(off).unwrap();
    assert!(
        !off.contains("com.apple.bluetoothd"),
        "the old image's override goes: {off}"
    );
    assert!(
        off.contains("com.apple.mine") && off.contains("com.apple.cloudd"),
        "{off}"
    );
}

#[test]
fn the_os_cryptex_on_the_system_volume_is_refused() {
    let d = scratch("cryptex-on-system");
    let (p, cx) = (payload(&d, &["usr/lib/libSystem.B.dylib"]), cryptex1(&d));
    let mut v = Dirs {
        root: d.join("vol"),
        cur: None,
        order: vec![],
    };
    // usr/lib is not in the archive as a directory: the extractor makes the parents
    let err = write_volumes(&mut v, &inputs(&p, &cx, Kind::Image, me(&d)), &mut |_| ());
    let err = err.err().unwrap_or_default();
    assert!(
        err.contains("belongs to the OS cryptex") || err.contains("usr/lib"),
        "{err}"
    );
}

#[test]
fn only_the_firmlinks_the_update_makes() {
    let mut f = Aar::new();
    for x in ["", "Applications", "Library"] {
        f.entry(&entry(b'D', x, 0o755, 0));
    }
    let got = firmlinks(FIRMLINKS, &f.finish());
    assert_eq!(
        got,
        [
            ("/Applications".to_string(), "Applications".to_string()),
            ("/Library".to_string(), "Library".to_string())
        ]
    );
    let _: BTreeMap<u64, u32> = BTreeMap::new();
}
