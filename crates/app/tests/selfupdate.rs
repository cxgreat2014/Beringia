// SPDX-License-Identifier: GPL-2.0-only
//! Beringia's own updates (selfupdate.rs): which release is newer, what it carries, the digest check and the swap of
//! the running program.
use beringia_app::selfupdate::{self, Offer};
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("selfupdate-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// GitHub's answer for /releases/latest, cut to what is read (a real answer has many more fields).
const LATEST: &str = r#"{
  "tag_name": "v0.2.0", "name": "Beringia 0.2.0", "draft": false, "prerelease": false,
  "html_url": "https://github.com/cxgreat2014/Beringia/releases/tag/v0.2.0",
  "assets": [
    {"name": "SHA256SUMS", "size": 160, "browser_download_url": "https://github.com/cxgreat2014/Beringia/releases/download/v0.2.0/SHA256SUMS"},
    {"name": "beringia.exe", "size": 44035072, "browser_download_url": "https://github.com/cxgreat2014/Beringia/releases/download/v0.2.0/beringia.exe"}
  ]
}"#;

#[test]
fn a_newer_tag_is_an_update_and_an_equal_or_older_one_is_not() {
    assert!(selfupdate::is_newer("0.1.0", "v0.2.0"));
    assert!(selfupdate::is_newer("0.1.9", "v0.1.10"));
    assert!(!selfupdate::is_newer("0.1.0", "v0.1.0"));
    assert!(!selfupdate::is_newer("0.2.0", "v0.1.9"));
    assert!(
        !selfupdate::is_newer("0.1.0", "v0.2.0-rc1"),
        "a pre-release is not offered"
    );
    assert!(!selfupdate::is_newer("0.1.0", "nightly"));
}

#[test]
fn the_latest_release_offers_its_exe_with_the_sums_file() {
    let o = selfupdate::offer("0.1.0", LATEST).unwrap().expect("an offer");
    assert_eq!(
        o,
        Offer {
            version: "0.2.0".into(),
            exe_url: "https://github.com/cxgreat2014/Beringia/releases/download/v0.2.0/beringia.exe".into(),
            exe_size: 44035072,
            sums_url: "https://github.com/cxgreat2014/Beringia/releases/download/v0.2.0/SHA256SUMS".into(),
            page: "https://github.com/cxgreat2014/Beringia/releases/tag/v0.2.0".into(),
        }
    );
    assert_eq!(selfupdate::offer("0.2.0", LATEST).unwrap(), None, "up to date");
}

#[test]
fn a_release_without_its_exe_or_sums_is_not_offered() {
    let no_sums = LATEST.replace("\"SHA256SUMS\"", "\"notes.txt\"");
    assert_eq!(selfupdate::offer("0.1.0", &no_sums).unwrap(), None);
    let no_exe = LATEST.replace("\"beringia.exe\"", "\"beringia-runtime.tar.zst\"");
    assert_eq!(selfupdate::offer("0.1.0", &no_exe).unwrap(), None);
}

#[test]
fn no_release_published_yet_is_up_to_date_and_a_bad_answer_is_an_error() {
    // GitHub answers 404 {"message":"Not Found"} while a repository has no release
    assert_eq!(
        selfupdate::offer("0.1.0", r#"{"message":"Not Found","status":"404"}"#).unwrap(),
        None
    );
    assert!(selfupdate::offer("0.1.0", "<html>proxy error</html>").is_err());
}

#[test]
fn the_exes_digest_comes_from_sha256sums() {
    let sums = "0f1e  beringia-runtime.tar.zst\n\
                AB12CD34ef  *beringia.exe\n";
    assert_eq!(selfupdate::sum_for(sums, "beringia.exe").as_deref(), Some("ab12cd34ef"));
    assert_eq!(selfupdate::sum_for(sums, "beringia-windows.exe"), None);
}

#[test]
fn a_download_whose_digest_differs_is_refused() {
    let d = tmp("check");
    let f = d.join("beringia.exe.new");
    std::fs::write(&f, b"abc").unwrap();
    // sha256("abc")
    let good = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert!(selfupdate::check(&f, good).is_ok());
    let e = selfupdate::check(&f, &good.replace("ba78", "0000")).unwrap_err();
    assert!(e.contains("SHA-256"), "{e}");
}

#[test]
fn the_running_program_is_renamed_aside_and_the_new_one_put_in_its_place() {
    let d = tmp("swap");
    let exe = d.join("beringia.exe");
    let new = d.join("beringia.exe.new");
    std::fs::write(&exe, b"old").unwrap();
    std::fs::write(&new, b"new").unwrap();
    std::fs::write(d.join("beringia.exe.old"), b"older").unwrap(); // a previous update's
    selfupdate::swap(&exe, &new).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"new");
    assert_eq!(std::fs::read(d.join("beringia.exe.old")).unwrap(), b"old");
    assert!(!new.exists());
    selfupdate::clean_old(&exe);
    assert!(!d.join("beringia.exe.old").exists(), "the next start removes it");
}

/// Windows lets the running program be renamed (not overwritten): this test's own program is swapped for a copy of
/// itself, then put back.
#[cfg(windows)]
#[test]
fn the_running_program_itself_can_be_swapped() {
    let exe = std::env::current_exe().unwrap();
    let mut new = exe.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    std::fs::copy(&exe, &new).unwrap();
    selfupdate::swap(&exe, &new).unwrap();
    let mut old = exe.as_os_str().to_owned();
    old.push(".old");
    let old = PathBuf::from(old);
    assert!(old.exists() && exe.exists() && !new.exists());
    // back as it was: the copy goes, the running one gets its name again
    std::fs::remove_file(&exe).unwrap();
    std::fs::rename(&old, &exe).unwrap();
}
