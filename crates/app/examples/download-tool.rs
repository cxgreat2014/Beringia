// SPDX-License-Identifier: GPL-2.0-only
//! The control panel's download code without its window (acceptance, scripts): one of the manifest's items fetched
//! into a folder by download::Fetch (curl.exe, resuming), its progress each second, then download::verify.
//!
//!   download-tool kdk|macos DIR [--stop-after BYTES]
//!
//! --stop-after pauses once that many bytes are there (the resume is the next call's). Exit 0 when the file is
//! fetched and verified, 3 when paused, 1 on an error.
use beringia_app::download::{verify, Fetch, State};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let item = match args.first().map(String::as_str) {
        Some("kdk") => beringia_app::manifest::kdk(),
        Some("macos") => beringia_app::manifest::macos_update(),
        _ => {
            eprintln!("usage: download-tool kdk|macos DIR [--stop-after BYTES]");
            std::process::exit(2)
        }
    };
    let Some(dir) = args.get(1).map(std::path::PathBuf::from) else {
        eprintln!("usage: download-tool kdk|macos DIR [--stop-after BYTES]");
        std::process::exit(2)
    };
    let stop_after = args
        .iter()
        .position(|a| a == "--stop-after")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<u64>().ok());
    let _ = std::fs::create_dir_all(&dir);
    let mut f = Fetch::new(item.clone(), &dir);
    if let Err(e) = f.start() {
        eprintln!("start: {e}");
        std::process::exit(1)
    }
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        match f.poll() {
            State::Running { done, total } => {
                println!("running {done} / {total}");
                if stop_after.is_some_and(|s| done >= s) {
                    f.pause();
                    println!("paused at {done}");
                    std::process::exit(3)
                }
            }
            State::Done => break,
            State::Failed(e) => {
                eprintln!("failed: {e}");
                std::process::exit(1)
            }
            s => println!("{s:?}"),
        }
    }
    let path = dir.join(&item.file);
    match verify(&item, &path, &mut |_| {}) {
        Ok(()) => println!("verified {} ({} bytes, {})", path.display(), item.size, item.digest),
        Err(e) => {
            eprintln!("verify: {e}");
            std::process::exit(1)
        }
    }
}
