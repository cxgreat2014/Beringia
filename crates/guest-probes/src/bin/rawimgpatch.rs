// SPDX-License-Identifier: GPL-2.0-only
//! rawimgpatch PATCH OUTPUT [INPUT]: macOS's own RawImagePatch (/usr/lib/libParallelCompression.dylib) restores a disk
//! image from an update's RIDIFF10 image patch (beringia image cryptexes). Replaces tools/macos/rawimgpatch.c.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::mem::offset_of;
use std::ptr;

#[repr(C)]
struct RawImagePatchArgs {
    progress: *mut c_void,
    context: *mut c_void,
    input: *const c_char,
    output: *const c_char,
    patch: *const c_char,
    flags: u32,
    threads: u32,
    verbosity: i32,
    reserved: i32,
}

const _: () = assert!(offset_of!(RawImagePatchArgs, flags) == 0x28);
const _: () = assert!(offset_of!(RawImagePatchArgs, verbosity) == 0x30);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 && args.len() != 4 {
        eprintln!("usage: {} PATCH OUTPUT [INPUT]", args[0]);
        std::process::exit(2);
    }
    let patch_c = CString::new(args[1].as_str()).unwrap();
    let out_c = CString::new(args[2].as_str()).unwrap();
    let in_c = args.get(3).map(|s| CString::new(s.as_str()).unwrap());

    unsafe {
        let lib = libc::dlopen(c"/usr/lib/libParallelCompression.dylib".as_ptr(), libc::RTLD_NOW);
        if lib.is_null() {
            let err = libc::dlerror();
            let s = if err.is_null() {
                "?"
            } else {
                CStr::from_ptr(err).to_str().unwrap_or("?")
            };
            eprintln!("rawimgpatch: {s}");
            std::process::exit(2);
        }
        let sym = libc::dlsym(lib, c"RawImagePatch".as_ptr());
        if sym.is_null() {
            let err = libc::dlerror();
            let s = if err.is_null() {
                "?"
            } else {
                CStr::from_ptr(err).to_str().unwrap_or("?")
            };
            eprintln!("rawimgpatch: no RawImagePatch: {s}");
            std::process::exit(2);
        }
        let patch_fn: extern "C" fn(*mut RawImagePatchArgs) -> c_int = std::mem::transmute(sym);
        let mut a = RawImagePatchArgs {
            progress: ptr::null_mut(),
            context: ptr::null_mut(),
            input: in_c.as_ref().map_or(ptr::null(), |c| c.as_ptr()),
            output: out_c.as_ptr(),
            patch: patch_c.as_ptr(),
            flags: 0,
            threads: 0,
            verbosity: 1,
            reserved: 0,
        };
        let rc = patch_fn(&mut a);
        println!("rawimgpatch: RawImagePatch returned {rc}");
        std::process::exit(if rc == 0 { 0 } else { 1 });
    }
}
