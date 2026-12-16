// SPDX-License-Identifier: GPL-2.0-only
//! beringia-viewer: the software display path's window (crates/viewer/src/lib.rs).
fn main() {
    // a panic's message is kept for the program's own (lib.rs's PANIC), not printed with a backtrace
    std::panic::set_hook(Box::new(|info| {
        let p = info.payload();
        let m = p
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| info.to_string());
        if let Ok(mut kept) = beringia_viewer::PANIC.lock() {
            *kept = Some(m);
        }
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = std::panic::catch_unwind(|| {
        beringia_viewer::main(&args, &mut std::io::stdout().lock(), &mut std::io::stderr())
    })
    .unwrap_or_else(|_| {
        eprintln!("{}: {}", beringia_viewer::PROG, beringia_viewer::panicked());
        1
    });
    std::process::exit(code);
}
