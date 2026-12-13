// SPDX-License-Identifier: GPL-2.0-or-later
//! beringia-gpud (gpu/remote/README.md; crates/gpud/README.md from task 2.8): the command line (cli), then xnulinux's TCP server or the rings.
use beringia_gpud::cli::{parse, Error, Mode};
use std::ffi::{c_char, c_int, CString};
use std::process::exit;

extern "C" {
    /// server_glue.c: xnulinux's main, the TCP server (`[ADDRESS:]PORT LOADER ICD_JSON [CACHE_DIR]`).
    fn bgr_server_tcp_main(argc: c_int, argv: *mut *mut c_char) -> c_int;
}

fn usage(me: &str) -> i32 {
    eprintln!("usage: {me} [-i INSTANCE] [-d DEVICE|loop:PATH] LOADER ICD_JSON [CACHE_DIR]");
    eprintln!("       {me} [ADDRESS:]PORT LOADER ICD_JSON [CACHE_DIR]   (TCP)");
    2
}

fn tcp(args: &[String]) -> i32 {
    let owned: Vec<CString> = args
        .iter()
        .map(|a| CString::new(a.as_str()).unwrap_or_default())
        .collect();
    let mut argv: Vec<*mut c_char> = owned.iter().map(|a| a.as_ptr() as *mut c_char).collect();
    argv.push(std::ptr::null_mut());
    // SAFETY: argv is NUL-terminated C strings that outlive the call, as main's are.
    unsafe { bgr_server_tcp_main(args.len() as c_int, argv.as_mut_ptr()) }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let me = args.first().map(String::as_str).unwrap_or("beringia-gpud").to_string();
    let instance = std::env::var("BERINGIA_INSTANCE").ok();
    let code = match parse(&args, instance.as_deref()) {
        Ok(Mode::Tcp) => tcp(&args),
        Ok(Mode::Ring { .. }) => {
            eprintln!("beringia-gpud: the rings are not served by this build yet (migration step 2, task 2.4)");
            2
        }
        Err(Error::Usage) => usage(&me),
        Err(Error::Instance(i)) => {
            eprintln!("beringia-gpud: instance {i}: want 0 to 9");
            2
        }
    };
    exit(code);
}
