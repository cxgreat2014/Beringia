// SPDX-License-Identifier: GPL-2.0-only
//! Real macOS Metal + CoreImage reflection self-test (`e2e-metal-selftest`).
//! Guards against `XnuCpuMetal.bundle` regressions such as the Contacts (`com.apple.AddressBook`)
//! `CIKernelReflection::reflect` / `_MTLFunctionInternal` crash.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("e2e-metal-selftest: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
mod macos {
    use beringia_guest_probes::mac::{
        CFRelease, CFStringCreateWithCString, CGPoint, CGRect, CGSize, Ref, KCF_STRING_ENCODING_UTF8,
    };
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use std::ffi::c_char;

    #[link(name = "Metal", kind = "framework")]
    extern "C" {
        fn MTLCreateSystemDefaultDevice() -> *mut AnyObject;
    }

    #[link(name = "CoreImage", kind = "framework")]
    extern "C" {}

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGImageGetWidth(image: Ref) -> usize;
        fn CGImageGetHeight(image: Ref) -> usize;
        fn CGImageRelease(image: Ref);
    }

    fn ns_str(s: &std::ffi::CStr) -> *mut AnyObject {
        unsafe {
            CFStringCreateWithCString(std::ptr::null(), s.as_ptr() as *const c_char, KCF_STRING_ENCODING_UTF8)
                as *mut AnyObject
        }
    }

    pub fn run() -> i32 {
        unsafe {
            let dev = MTLCreateSystemDefaultDevice();
            if dev.is_null() {
                eprintln!("e2e-metal-selftest: FAIL MTLCreateSystemDefaultDevice returned null");
                return 1;
            }
            let name_obj: *mut AnyObject = msg_send![dev, name];
            let name_ptr: *const c_char = if name_obj.is_null() {
                std::ptr::null()
            } else {
                msg_send![name_obj, UTF8String]
            };
            let name = if name_ptr.is_null() {
                "<unknown>"
            } else {
                std::ffi::CStr::from_ptr(name_ptr).to_str().unwrap_or("<utf8>")
            };

            // Exercise CoreImage Metal context + filter + CGImage rendering (exact Contacts colorExtraction path).
            let ctx: *mut AnyObject = msg_send![class!(CIContext), contextWithMTLDevice: dev];
            if ctx.is_null() {
                eprintln!("e2e-metal-selftest: FAIL CIContext contextWithMTLDevice returned null");
                return 1;
            }
            let filter_name = ns_str(c"CISmoothLinearGradient");
            let filter: *mut AnyObject = msg_send![class!(CIFilter), filterWithName: filter_name];
            CFRelease(filter_name as Ref);
            if filter.is_null() {
                eprintln!("e2e-metal-selftest: FAIL CIFilter CISmoothLinearGradient returned null");
                return 1;
            }
            let _: () = msg_send![filter, setDefaults];
            let out_img: *mut AnyObject = msg_send![filter, outputImage];
            if out_img.is_null() {
                eprintln!("e2e-metal-selftest: FAIL CIFilter outputImage returned null");
                return 1;
            }
            let rect = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 64.0,
                    height: 64.0,
                },
            };
            let cg: Ref = msg_send![ctx, createCGImage: out_img, fromRect: rect];
            if cg.is_null() {
                eprintln!("e2e-metal-selftest: FAIL createCGImage returned null");
                return 1;
            }
            let w = CGImageGetWidth(cg);
            let h = CGImageGetHeight(cg);
            CGImageRelease(cg);

            // Also verify CIGaussianBlur (compiles & reflects CIKernel through Metal library).
            let blur_name = ns_str(c"CIGaussianBlur");
            let blur: *mut AnyObject = msg_send![class!(CIFilter), filterWithName: blur_name];
            CFRelease(blur_name as Ref);
            if !blur.is_null() {
                let k_in = ns_str(c"inputImage");
                let _: () = msg_send![blur, setValue: out_img, forKey: k_in];
                CFRelease(k_in as Ref);
                let blur_out: *mut AnyObject = msg_send![blur, outputImage];
                if !blur_out.is_null() {
                    let cg2: Ref = msg_send![ctx, createCGImage: blur_out, fromRect: rect];
                    if cg2.is_null() {
                        eprintln!("e2e-metal-selftest: FAIL CIGaussianBlur createCGImage returned null");
                        return 1;
                    }
                    CGImageRelease(cg2);
                }
            }

            println!("{{\"status\":\"ok\",\"device\":\"{name}\",\"rendered_w\":{w},\"rendered_h\":{h}}}");
            0
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(macos::run());
}
