// SPDX-License-Identifier: GPL-2.0-only
//! CRYPTEX1 from the restored images and the update's Firmware directory (beringia_image::cryptex::cryptex1_files).
use beringia_image::cryptex::cryptex1_files;
use beringia_testdata::im4p;
use std::fs;
use std::path::PathBuf;

fn firmware(tag: &str, kinds: &[(&str, &[u8; 4])]) -> (PathBuf, PathBuf) {
    let d = std::env::temp_dir().join(format!("cx1-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let fw = d.join("Firmware");
    fs::create_dir_all(fw.join("Manifests/Boot/restore/cryptex1")).unwrap();
    fs::write(
        fw.join("Manifests/Boot/restore/cryptex1/apticket.x86legacyap.im4m"),
        b"ticket",
    )
    .unwrap();
    for (stem, kind) in kinds {
        fs::write(fw.join(format!("{stem}.root_hash")), im4p(kind, "0", &[2; 208])).unwrap();
        fs::write(fw.join(format!("{stem}.trustcache")), b"tc").unwrap();
    }
    let r = d.join("restored");
    fs::create_dir_all(&r).unwrap();
    fs::write(r.join("os.dmg"), b"os").unwrap();
    fs::write(r.join("app.dmg"), b"app").unwrap();
    (fw, r)
}

#[test]
fn each_root_hash_goes_with_its_image_by_its_type() {
    let (fw, r) = firmware(
        "ok",
        &[
            ("094-56170-094.dmg", b"cssy"),
            ("094-56385-097.dmg", b"casy"),
            ("094-56453-088.dmg.aea.x86", b"xsys"),
        ],
    );
    let got = cryptex1_files(&fw, &r).unwrap();
    let names: Vec<&str> = got.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "app.dmg",
            "app.dmg.root_hash",
            "app.dmg.trustcache",
            "apticket.x86legacyap.im4m",
            "os.dmg",
            "os.dmg.root_hash",
            "os.dmg.trustcache"
        ]
    );
    let src = |n: &str| {
        got.iter()
            .find(|x| x.1 == n)
            .unwrap()
            .0
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(src("os.dmg.root_hash"), "094-56170-094.dmg.root_hash");
    assert_eq!(src("app.dmg.trustcache"), "094-56385-097.dmg.trustcache");
}

#[test]
fn a_missing_root_hash_or_image_is_said() {
    let (fw, r) = firmware("no-app", &[("a.dmg", b"cssy")]);
    assert!(cryptex1_files(&fw, &r).unwrap_err().contains("app.dmg.root_hash"));
    let (fw, r) = firmware("no-img", &[("a.dmg", b"cssy"), ("b.dmg", b"casy")]);
    fs::remove_file(r.join("os.dmg")).unwrap();
    assert!(cryptex1_files(&fw, &r).unwrap_err().contains("os.dmg"));
}
