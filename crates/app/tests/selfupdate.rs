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
    {"name": "Beringia-0.2.0-windows-x64.exe", "size": 44035072, "browser_download_url": "https://github.com/cxgreat2014/Beringia/releases/download/v0.2.0/Beringia-0.2.0-windows-x64.exe"},
    {"name": "beringia-cli-0.2.0-windows-x64.exe", "size": 3145728, "browser_download_url": "https://github.com/cxgreat2014/Beringia/releases/download/v0.2.0/beringia-cli-0.2.0-windows-x64.exe"}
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
            exe_name: "Beringia-0.2.0-windows-x64.exe".into(),
            exe_url: "https://github.com/cxgreat2014/Beringia/releases/download/v0.2.0/Beringia-0.2.0-windows-x64.exe"
                .into(),
            exe_size: 44035072,
            cli: Some((
                "beringia-cli-0.2.0-windows-x64.exe".into(),
                "https://github.com/cxgreat2014/Beringia/releases/download/v0.2.0/beringia-cli-0.2.0-windows-x64.exe"
                    .into(),
            )),
            sums_url: "https://github.com/cxgreat2014/Beringia/releases/download/v0.2.0/SHA256SUMS".into(),
            page: "https://github.com/cxgreat2014/Beringia/releases/tag/v0.2.0".into(),
        }
    );
    assert_eq!(selfupdate::offer("0.2.0", LATEST).unwrap(), None, "up to date");
    // Legacy v0.1.0 asset name still works
    let legacy = LATEST.replace("Beringia-0.2.0-windows-x64.exe", "beringia-ui.exe");
    let lo = selfupdate::offer("0.1.0", &legacy).unwrap().expect("legacy offer");
    assert_eq!(lo.exe_name, "beringia-ui.exe");
}

#[test]
fn a_release_without_its_exe_or_sums_is_not_offered() {
    let no_sums = LATEST.replace("\"SHA256SUMS\"", "\"notes.txt\"");
    assert_eq!(selfupdate::offer("0.1.0", &no_sums).unwrap(), None);
    let no_exe = LATEST.replace("\"Beringia-0.2.0-windows-x64.exe\"", "\"beringia-runtime.tar.zst\"");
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
                AB12CD34ef  *beringia-ui.exe\n";
    assert_eq!(
        selfupdate::sum_for(sums, "beringia-ui.exe").as_deref(),
        Some("ab12cd34ef")
    );
    assert_eq!(selfupdate::sum_for(sums, "beringia-windows.exe"), None);
}

#[test]
fn a_download_whose_digest_differs_is_refused() {
    let d = tmp("check");
    let f = d.join("beringia-ui.exe.new");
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
    let exe = d.join("beringia-ui.exe");
    let new = d.join("beringia-ui.exe.new");
    std::fs::write(&exe, b"old").unwrap();
    std::fs::write(&new, b"new").unwrap();
    std::fs::write(d.join("beringia-ui.exe.old"), b"older").unwrap(); // a previous update's
    selfupdate::swap(&exe, &new).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"new");
    assert_eq!(std::fs::read(d.join("beringia-ui.exe.old")).unwrap(), b"old");
    assert!(!new.exists());
    selfupdate::clean_old(&exe);
    assert!(!d.join("beringia-ui.exe.old").exists(), "the next start removes it");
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

/// G5c.1: the runtime package of a release, for this machine's WSL kernel (xtask release names it), and fallback to
/// any runtime package of the same release when the user runs another WSL2 kernel.
#[test]
fn the_runtime_for_this_kernel() {
    use beringia_app::selfupdate::{runtime_asset, runtime_asset_or_fallback, runtime_name};
    let k = "6.18.58.1-microsoft-standard-WSL2";
    assert_eq!(runtime_name("1.2.0", k), "beringia-wsl-runtime-1.2.0-6.18.58.1.tar.zst");
    let json = r#"{"tag_name": "v1.2.0", "assets": [
            {"name": "Beringia-1.2.0-windows-x64.exe", "size": 9, "browser_download_url": "https://x/Beringia.exe"},
            {"name": "beringia-wsl-runtime-1.2.0-6.18.58.1.tar.zst", "size": 7, "browser_download_url": "https://x/rt"},
            {"name": "beringia-wsl-runtime-1.2.0-6.6.0-other.tar.zst", "size": 5, "browser_download_url": "https://x/o"}]}"#;
    assert_eq!(
        runtime_asset(json, "1.2.0", k),
        Some((runtime_name("1.2.0", k), "https://x/rt".to_string(), 7))
    );
    assert_eq!(runtime_asset(json, "1.2.0", "6.1.0-none"), None);
    assert_eq!(
        runtime_asset_or_fallback(json, "1.2.0", k),
        Some((runtime_name("1.2.0", k), "https://x/rt".to_string(), 7, true))
    );
    assert_eq!(
        runtime_asset_or_fallback(json, "1.2.0", "6.6.87.2-microsoft-standard-WSL2"),
        Some((runtime_name("1.2.0", k), "https://x/rt".to_string(), 7, false))
    );
}

/// G5c.1 + ADR 0019: the runtime's update in the distribution: /opt/beringia replaced whole from the package, refused
/// while any macOS instance is active (`inst[0-9]*` under /sys/class/beringia), allowed when idle.
#[cfg(unix)]
#[test]
fn the_runtime_update_replaces_opt_beringia() {
    use beringia_app::selfupdate::runtime_script;
    use std::process::Command;
    let d = std::env::temp_dir().join(format!("rt-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let stage = d.join("stage/opt/beringia");
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(stage.join("RELEASE"), "version=1.2.0\n").unwrap();
    let pkg = d.join("pkg.tar.zst");
    let ok = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "tar -C {}/stage -cf - . | zstd -q -o {}",
            d.display(),
            pkg.display()
        ))
        .status()
        .unwrap();
    assert!(ok.success());
    let root = d.join("root");
    std::fs::create_dir_all(root.join("opt/beringia")).unwrap();
    std::fs::write(root.join("opt/beringia/RELEASE"), "version=1.0.0\n").unwrap();
    std::fs::write(root.join("opt/beringia/stale"), "x").unwrap();
    let class_dir = d.join("sys-class-beringia");
    std::fs::create_dir_all(&class_dir).unwrap();
    let run = |c: &std::path::Path| {
        Command::new("sh")
            .arg("-c")
            .arg(runtime_script(
                &pkg.to_string_lossy(),
                &root.to_string_lossy(),
                &c.to_string_lossy(),
            ))
            .status()
            .unwrap()
    };
    assert!(run(&class_dir).success());
    assert_eq!(
        std::fs::read_to_string(root.join("opt/beringia/RELEASE")).unwrap(),
        "version=1.2.0\n"
    );
    assert!(!root.join("opt/beringia/stale").exists());
    std::fs::create_dir_all(class_dir.join("inst0")).unwrap();
    assert!(!run(&class_dir).success(), "applied while macOS instance is active");
    std::fs::remove_dir_all(&d).unwrap();
}

/// G5c.3: the new tree's top directory gets its files' owner (the runtime's user, xtask release): `mkdir` as root made it
/// root's, and beringia boot takes the run's user from it (the devices, gpud, the channel's socket directory), so after an
/// update a user's `beringia exec` had no socket directory (job g5c3-newmachine-10: "/run/beringia/mux-1000:
/// Permission denied") and gpud ran as root.
#[test]
fn the_runtime_update_keeps_the_trees_owner() {
    use beringia_app::selfupdate::runtime_script;
    let s = runtime_script("/mnt/d/p.tar.zst", "", "/sys/class/beringia");
    let own = s
        .find(r#"chown "$(stat -c %u:%g "$n/RELEASE")" "$n""#)
        .expect("the owner set");
    assert!(own < s.find(r#"mv "$n" "$o""#).unwrap(), "before the swap: {s}");
    assert!(s.contains("rmmod beringia_xnu"), "unloads idle resident modules: {s}");
}

/// G5c.1: an update of the distribution's runtime installs the packages the new runtime lists and the distribution
/// lacks (/opt/beringia/PACKAGES): only in the distribution itself, not in a test's directory.
#[test]
fn the_runtime_update_installs_what_the_new_runtime_lists() {
    use beringia_app::selfupdate::runtime_script;
    let real = runtime_script("/mnt/d/p.tar.zst", "", "/sys/class/beringia");
    assert!(
        real.contains("/opt/beringia/PACKAGES") || real.contains("$o/PACKAGES"),
        "{real}"
    );
    assert!(real.contains("apt-get install"), "{real}");
    assert!(real.contains("dpkg-query"), "only the missing ones: {real}");
    // the services the runtime keeps off are masked before an installation could start them
    let mask = real.find("$o/MASKED").expect("MASKED read");
    assert!(mask < real.find("apt-get install").unwrap(), "{real}");
    assert!(real.contains("ln -sf /dev/null"), "{real}");
    let test = runtime_script("/tmp/p.tar.zst", "/tmp/root", "/tmp/sys-class");
    assert!(!test.contains("apt-get"), "{test}");
}

/// The first-run install takes its own version's release and finds a file in it by name.
#[test]
fn a_release_s_file_by_its_name() {
    use beringia_app::selfupdate::{asset, release_url, REPO};
    let json = r#"{"tag_name":"v1.2.0","assets":[{"name":"SHA256SUMS","browser_download_url":"https://x/SHA256SUMS","size":200}]}"#;
    assert_eq!(
        asset(json, "SHA256SUMS"),
        Some(("https://x/SHA256SUMS".to_string(), 200))
    );
    assert_eq!(asset(json, "beringia-ui.exe"), None);
    assert_eq!(asset(r#"{"message":"Not Found"}"#, "SHA256SUMS"), None);
    if std::env::var_os("BERINGIA_RELEASES_URL").is_none() {
        assert_eq!(
            release_url("1.2.0"),
            format!("https://api.github.com/repos/{REPO}/releases/tags/v1.2.0")
        );
    }
}
