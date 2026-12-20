// SPDX-License-Identifier: GPL-2.0-or-later
//! `MTLCompiler.framework` dynamic loader & codegen request runner (MSL source + stitched libraries).
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;
use std::sync::{Mutex, OnceLock};

use block2::StackBlock;
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send, sel};

use crate::format::quote_arg;
use crate::mtl_types::{
    _dyld_get_image_header, _dyld_get_image_name, _dyld_image_count, getsectiondata, ns_string, ns_utf8, responds_to,
    AutoreleasePool, NSTemporaryDirectory, StrongObj, MTL_LANGUAGE_VERSION_3_1, MTL_LIBRARY_OPTIMIZATION_LEVEL_SIZE,
    MTL_MATH_FP_FUNCTIONS_FAST, MTL_MATH_FP_FUNCTIONS_PRECISE, MTL_MATH_MODE_FAST, MTL_MATH_MODE_RELAXED,
    MTL_MATH_MODE_SAFE,
};

type CreateFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type BuildFn = unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *const c_void, usize, *const c_void);

struct CodeGenService {
    service: *mut c_void,
    build: BuildFn,
}

unsafe impl Send for CodeGenService {}
unsafe impl Sync for CodeGenService {}

fn load_codegen_service() -> Option<&'static CodeGenService> {
    static SERVICE: OnceLock<Option<CodeGenService>> = OnceLock::new();
    SERVICE
        .get_or_init(|| unsafe {
            const K_FRAMEWORK: &str = "/System/Library/PrivateFrameworks/MTLCompiler.framework";
            let open_path = |p: &str| -> *mut c_void {
                let Ok(cs) = CString::new(p) else {
                    return ptr::null_mut();
                };
                libc::dlopen(cs.as_ptr(), libc::RTLD_NOW)
            };

            let mut lib = open_path(&format!("{K_FRAMEWORK}/MTLCompiler"));
            if lib.is_null() {
                const PREFIX: &[u8] = b"/System/Library/PrivateFrameworks/MTLCompiler.framework/Versions/";
                const SUFFIX: &[u8] = b"/MTLCompiler";
                let n = _dyld_image_count();
                for i in 0..n {
                    if !lib.is_null() {
                        break;
                    }
                    let name_ptr = _dyld_get_image_name(i);
                    if name_ptr.is_null() {
                        continue;
                    }
                    let name = CStr::from_ptr(name_ptr).to_bytes();
                    if !name.windows(17).any(|w| w == b"/Metal.framework/") || !name.ends_with(b"/Metal") {
                        continue;
                    }
                    let mut size = 0usize;
                    let strings = getsectiondata(
                        _dyld_get_image_header(i),
                        c"__TEXT".as_ptr(),
                        c"__cstring".as_ptr(),
                        &mut size,
                    );
                    if strings.is_null() || size <= PREFIX.len() {
                        continue;
                    }
                    let slice = std::slice::from_raw_parts(strings, size);
                    let mut at = 0usize;
                    while at + PREFIX.len() < size {
                        let rest = &slice[at..];
                        let len = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
                        let text = &rest[..len];
                        if text.starts_with(PREFIX) && text.len() > PREFIX.len() && text.ends_with(SUFFIX) {
                            if let Ok(p) = std::str::from_utf8(text) {
                                lib = open_path(p);
                                break;
                            }
                        }
                        at += len + 1;
                    }
                }
            }
            if lib.is_null() {
                lib = open_path(&format!("{K_FRAMEWORK}/Versions/Current/MTLCompiler"));
            }
            if lib.is_null() {
                let mut highest = 0u64;
                if let Ok(rd) = std::fs::read_dir(format!("{K_FRAMEWORK}/Versions")) {
                    for ent in rd.flatten() {
                        if let Some(s) = ent.file_name().to_str() {
                            if let Ok(ver) = s.parse::<u64>() {
                                if ver > highest && ver.to_string() == s {
                                    highest = ver;
                                }
                            }
                        }
                    }
                }
                if highest > 0 {
                    lib = open_path(&format!("{K_FRAMEWORK}/Versions/{highest}/MTLCompiler"));
                }
            }
            if lib.is_null() {
                return None;
            }
            let create_ptr = libc::dlsym(lib, c"MTLCodeGenServiceCreate".as_ptr());
            let build_ptr = libc::dlsym(lib, c"MTLCodeGenServiceBuildRequest".as_ptr());
            if create_ptr.is_null() || build_ptr.is_null() {
                return None;
            }
            let create: CreateFn = std::mem::transmute(create_ptr);
            let build: BuildFn = std::mem::transmute(build_ptr);
            let service = create(c"xnu-cpu-metal".as_ptr());
            if service.is_null() {
                None
            } else {
                Some(CodeGenService { service, build })
            }
        })
        .as_ref()
}

fn on_large_stack<F: FnOnce() + Send>(body: F) {
    extern "C" fn runner<F: FnOnce()>(ctx: *mut c_void) -> *mut c_void {
        let _pool = AutoreleasePool::push();
        let f = unsafe { Box::from_raw(ctx as *mut F) };
        f();
        ptr::null_mut()
    }
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_attr_init(&mut attr) != 0 {
            body();
            return;
        }
        let ok_stack = libc::pthread_attr_setstacksize(&mut attr, 16usize << 20) == 0;
        let mut thread: libc::pthread_t = std::mem::zeroed();
        let mut boxed = Some(Box::new(body));
        let made = if ok_stack {
            let raw = Box::into_raw(boxed.take().unwrap()) as *mut c_void;
            if libc::pthread_create(&mut thread, &attr, runner::<F>, raw) == 0 {
                true
            } else {
                boxed = Some(Box::from_raw(raw as *mut F));
                false
            }
        } else {
            false
        };
        libc::pthread_attr_destroy(&mut attr);
        if made {
            libc::pthread_join(thread, ptr::null_mut());
        } else if let Some(f) = boxed {
            f();
        }
    }
}

pub struct CodeGenOutput {
    pub metallib: Option<StrongObj>,
    pub warnings: Option<String>,
    pub failure: Option<String>,
}

pub fn codegen_request(req_type: u32, request: &[u8]) -> CodeGenOutput {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let Some(svc) = load_codegen_service() else {
        return CodeGenOutput {
            metallib: None,
            warnings: None,
            failure: Some("MTLCompiler.framework not available".to_string()),
        };
    };

    let mut metallib: Option<Vec<u8>> = None;
    let mut warned: Option<String> = None;
    let mut message: Option<String> = None;
    let mut called = false;

    {
        let _guard = LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
        let req_ptr = request.as_ptr() as usize;
        let req_len = request.len();
        let svc_ptr = svc.service as usize;
        let build = svc.build;

        // Share stack slots via raw pointers across the joined 16 MiB stack thread.
        #[derive(Clone, Copy)]
        struct OutSlots {
            metallib: *mut Option<Vec<u8>>,
            warned: *mut Option<String>,
            message: *mut Option<String>,
            called: *mut bool,
        }
        unsafe impl Send for OutSlots {}

        let slots = OutSlots {
            metallib: &mut metallib,
            warned: &mut warned,
            message: &mut message,
            called: &mut called,
        };

        on_large_stack(move || {
            let slots = slots;
            let reply_block = StackBlock::new(
                move |status: i32, reply: *const c_void, length: usize, why: *const c_char| {
                    let slots = &slots;
                    unsafe {
                        *slots.called = true;
                        let mut hdr = 0u32;
                        let mut warn = 0u32;
                        if !reply.is_null() && length >= 16 {
                            let bytes = std::slice::from_raw_parts(reply as *const u8, length);
                            hdr = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
                            warn = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
                        }
                        if status != 0
                            || reply.is_null()
                            || length < 16
                            || (hdr as u64) + (warn as u64) > (length as u64)
                        {
                            let msg = if !why.is_null() && *why != 0 {
                                CStr::from_ptr(why).to_string_lossy().into_owned()
                            } else {
                                format!("MTLCompiler failed (status {status})")
                            };
                            *slots.message = Some(msg);
                            return;
                        }
                        let bytes = std::slice::from_raw_parts(reply as *const u8, length);
                        let hdr_u = hdr as usize;
                        let warn_u = warn as usize;
                        if warn_u > 0 {
                            *slots.warned = Some(String::from_utf8_lossy(&bytes[hdr_u..hdr_u + warn_u]).into_owned());
                        }
                        *slots.metallib = Some(bytes[hdr_u + warn_u..].to_vec());
                    }
                },
            );
            unsafe {
                build(
                    svc_ptr as *mut c_void,
                    ptr::null_mut(),
                    req_type,
                    req_ptr as *const c_void,
                    req_len,
                    &*reply_block as *const _ as *const c_void,
                );
            }
        });
    }

    if !called {
        message = Some("MTLCompiler did not respond".to_string());
    }
    let ns_metallib = metallib.map(|bytes| unsafe {
        let p: *mut AnyObject = msg_send![
            class!(NSData),
            dataWithBytes: bytes.as_ptr() as *const c_void,
            length: bytes.len()
        ];
        StrongObj::retain(p)
    });
    CodeGenOutput {
        metallib: ns_metallib,
        warnings: warned,
        failure: message,
    }
}

pub unsafe fn compile_arguments(options: *mut AnyObject) -> String {
    let mut args = vec!["--driver-mode=metal".to_string(), "-x".to_string(), "metal".to_string()];
    let version = if !options.is_null() {
        let v: usize = msg_send![options, languageVersion];
        if v != 0 {
            v
        } else {
            MTL_LANGUAGE_VERSION_3_1
        }
    } else {
        MTL_LANGUAGE_VERSION_3_1
    };
    let major = (version >> 16) as u32;
    let minor = (version & 0xffff) as u32;
    if major >= 3 {
        args.push(format!("-std=metal{major}.{minor}"));
    } else {
        args.push(format!("-std=macos-metal{major}.{minor}"));
    }

    let mode_sel = sel!(mathMode);
    let fn_sel = sel!(mathFloatingPointFunctions);
    let mut mode_name: Option<&str> = None;
    let mut fn_name: Option<&str> = None;
    if !options.is_null() && responds_to(options, mode_sel) && responds_to(options, fn_sel) {
        let mode: isize = msg_send![options, mathMode];
        mode_name = match mode {
            MTL_MATH_MODE_SAFE => Some("safe"),
            MTL_MATH_MODE_RELAXED => Some("relaxed"),
            MTL_MATH_MODE_FAST => Some("fast"),
            _ => None,
        };
        let fp: isize = msg_send![options, mathFloatingPointFunctions];
        fn_name = match fp {
            MTL_MATH_FP_FUNCTIONS_FAST => Some("fast"),
            MTL_MATH_FP_FUNCTIONS_PRECISE => Some("precise"),
            _ => None,
        };
    }
    if let (Some(m), Some(f)) = (mode_name, fn_name) {
        args.push(format!("-fmetal-math-mode={m}"));
        args.push(format!("-fmetal-math-fp32-functions={f}"));
    } else {
        let fast = if !options.is_null() {
            let b: Bool = msg_send![options, fastMathEnabled];
            b.as_bool()
        } else {
            true
        };
        args.push(if fast { "-ffast-math" } else { "-fno-fast-math" }.to_string());
    }

    if !options.is_null() {
        let inv: Bool = msg_send![options, preserveInvariance];
        if inv.as_bool() {
            args.push("-fpreserve-invariance".to_string());
        }
        let opt: isize = msg_send![options, optimizationLevel];
        if opt == MTL_LIBRARY_OPTIMIZATION_LEVEL_SIZE {
            args.push("-Os".to_string());
        }
        let macros: *mut AnyObject = msg_send![options, preprocessorMacros];
        if !macros.is_null() {
            let keys: *mut AnyObject = msg_send![macros, allKeys];
            let count: usize = msg_send![keys, count];
            for i in 0..count {
                let k: *mut AnyObject = msg_send![keys, objectAtIndex: i];
                let v: *mut AnyObject = msg_send![macros, objectForKey: k];
                let ks = ns_utf8(k).unwrap_or_default();
                let vd: *mut AnyObject = msg_send![v, description];
                let vs = ns_utf8(vd).unwrap_or_default();
                args.push(quote_arg(&format!("-D{ks}={vs}")));
            }
        }
    }

    let tmp_dir = NSTemporaryDirectory();
    let xcm_msl = ns_string("xcm-msl");
    let cache_ns: *mut AnyObject = msg_send![tmp_dir, stringByAppendingPathComponent: xcm_msl.as_ptr()];
    let cache = ns_utf8(cache_ns).unwrap_or_else(|| "/tmp/xcm-msl".to_string());
    args.push(quote_arg(&format!("-fmodules-cache-path={cache}")));
    args.join(" ")
}
