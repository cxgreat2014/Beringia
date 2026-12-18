// SPDX-License-Identifier: GPL-2.0-only
//! G5's downloads: fetched with curl (Windows' own curl.exe there) from a file:// source, going on from a partial
//! file, checked by size and digest.
use std::path::PathBuf;
use std::time::{Duration, Instant};

use beringia_app::download::{curl_args, digest, verify, Fetch, Item, State};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-dl-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn digests() {
    let d = dir("digests");
    let p = d.join("abc");
    std::fs::write(&p, b"abc").unwrap();
    assert_eq!(
        digest(&p, "sha1", &mut |_| {}).unwrap(),
        "sha1:a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert_eq!(
        digest(&p, "sha256", &mut |_| {}).unwrap(),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_command_resumes() {
    let i = Item {
        name: "x".into(),
        url: "https://example.invalid/x.zip".into(),
        size: 1,
        digest: "sha1:00".into(),
        file: "x.zip".into(),
        agent: "MobileAsset/1.0".into(),
    };
    let a = curl_args(&i, std::path::Path::new("/d/x.zip"));
    let at = |f: &str| a.iter().position(|x| x == f).unwrap();
    assert_eq!(a[at("--continue-at") + 1], "-");
    assert_eq!(a[at("--user-agent") + 1], "MobileAsset/1.0");
    assert_eq!(a[at("--output") + 1], "/d/x.zip");
    assert_eq!(a.last().unwrap(), "https://example.invalid/x.zip");
    assert!(a.contains(&"--fail".to_string()));
}

#[test]
fn a_fetch_goes_on_from_what_is_there_and_is_checked() {
    let d = dir("fetch");
    let src = d.join("source.bin");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    let dl = d.join("downloads");
    std::fs::create_dir_all(&dl).unwrap();
    let sum = digest(&src, "sha256", &mut |_| {}).unwrap();
    let item = Item {
        name: "test".into(),
        url: format!(
            "file:///{}",
            src.display().to_string().replace('\\', "/").trim_start_matches('/')
        ),
        size: data.len() as u64,
        digest: sum,
        file: "got.bin".into(),
        agent: String::new(),
    };
    // a third is there from before: the fetch goes on from it
    std::fs::write(dl.join("got.bin"), &data[..1_000_000]).unwrap();
    let mut f = Fetch::new(item.clone(), &dl);
    assert_eq!(
        f.poll(),
        State::Paused {
            done: 1_000_000,
            total: 3_000_000
        }
    );
    f.start().unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let mut s = f.poll();
    while matches!(s, State::Running { .. }) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
        s = f.poll();
    }
    assert_eq!(s, State::Done);
    assert_eq!(std::fs::read(dl.join("got.bin")).unwrap(), data);
    // a file with other bytes is refused, and the whole wrong file goes
    let mut bad = data.clone();
    bad[5] ^= 1;
    std::fs::write(dl.join("got.bin"), &bad).unwrap();
    assert!(verify(&item, &dl.join("got.bin"), &mut |_| {})
        .unwrap_err()
        .contains("digest"));
    std::fs::remove_dir_all(&d).unwrap();
}

/// A file shorter than the item (the drive filled, the PC slept) is never taken for the download.
#[test]
fn a_short_file_is_not_done() {
    let d = dir("short");
    let body = b"0123456789";
    let item = Item {
        name: "short".into(),
        url: "http://127.0.0.1:9/none".into(),
        size: body.len() as u64 * 2,
        digest: "sha1:0000000000000000000000000000000000000000".into(),
        file: "short.bin".into(),
        agent: String::new(),
    };
    std::fs::write(d.join("short.bin"), body).unwrap();
    let mut f = Fetch::new(item, &d);
    assert_eq!(f.poll(), State::Paused { done: 10, total: 20 });
}
