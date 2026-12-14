// SPDX-License-Identifier: GPL-2.0-only
//! The system disk's VHDX operations of beringia-ui.exe (src/vhdx.rs) from a command line, for acceptance jobs that drive
//! a real disk through a boot (r0 plan 2026-12-14-gui-v1, G3 acceptance) and for developers:
//!   vhdx-tool create PATH GIB sparse|fixed | child CHILD PARENT | resize PATH GIB | compact PATH | info PATH
//! Prints one JSON line (info) or "ok"; exit 1 with the error otherwise. Windows only.

#[cfg(windows)]
fn main() {
    use beringia_app::vhdx::{self, Kind};
    use std::path::Path;
    let a: Vec<String> = std::env::args().skip(1).collect();
    let gib = |s: &str| s.parse::<u64>().map(|g| g << 30).map_err(|e| format!("{s}: {e}"));
    let r: Result<String, String> = match a.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["create", p, g, k] => gib(g).and_then(|size| {
            let kind = if *k == "fixed" { Kind::Fixed } else { Kind::Dynamic };
            vhdx::create(Path::new(p), size, kind, &mut |_, _| {}).map(|_| "ok".into())
        }),
        ["child", c, p] => vhdx::create_child(Path::new(c), Path::new(p)).map(|_| "ok".into()),
        ["resize", p, g] => gib(g).and_then(|size| vhdx::resize(Path::new(p), size).map(|_| "ok".into())),
        ["compact", p] => vhdx::compact(Path::new(p), &mut |_, _| {}).map(|_| "ok".into()),
        ["info", p] => vhdx::info(Path::new(p)).map(|i| {
            format!(
                "{{\"kind\":\"{:?}\",\"virtual_size\":{},\"physical_size\":{}}}",
                i.kind, i.virtual_size, i.physical_size
            )
        }),
        _ => Err("usage: vhdx-tool create PATH GIB sparse|fixed | child CHILD PARENT | resize PATH GIB | compact PATH | info PATH".into()),
    };
    match r {
        Ok(s) => println!("{s}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("vhdx-tool runs on Windows");
    std::process::exit(1);
}
