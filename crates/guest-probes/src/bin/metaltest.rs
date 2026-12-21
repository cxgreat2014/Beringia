// SPDX-License-Identifier: GPL-2.0-only
//! metaltest: bring-up probe for Metal inside the hosted macOS (lists devices, checks empty command buffers, blit
//! fill+copy, compute kernel compiled from source, and optional triangle render + readback).
//! Replaces tools/macos/metaltest.m.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("metaltest: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
mod macos {
    use beringia_guest_probes::mac::*;
    use objc2::encode::{Encode, Encoding};
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use std::ffi::{c_char, c_void, CStr};
    use std::io::Write;
    use std::ptr;

    const CLOCK_UPTIME_RAW: u32 = 8;
    const MTL_RESOURCE_STORAGE_MODE_SHARED: usize = 0;
    const MTL_COMMAND_BUFFER_STATUS_COMPLETED: usize = 4;
    const MTL_PIXEL_FORMAT_BGRA8_UNORM: usize = 80;
    const MTL_PIXEL_FORMAT_BGRA8_UNORM_SRGB: usize = 81;
    const MTL_TEXTURE_USAGE_SHADER_READ: usize = 1;
    const MTL_TEXTURE_USAGE_RENDER_TARGET: usize = 4;
    const MTL_TEXTURE_USAGE_PIXEL_FORMAT_VIEW: usize = 16;
    const MTL_STORAGE_MODE_MANAGED: usize = 1;
    const MTL_LOAD_ACTION_CLEAR: usize = 2;
    const MTL_STORE_ACTION_STORE: usize = 1;
    const MTL_PRIMITIVE_TYPE_TRIANGLE: usize = 3;
    const K_IOSURFACE_LOCK_READ_ONLY: u32 = 1;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSRange {
        location: usize,
        length: usize,
    }
    unsafe impl Encode for NSRange {
        const ENCODING: Encoding = Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MTLSize {
        width: usize,
        height: usize,
        depth: usize,
    }
    unsafe impl Encode for MTLSize {
        const ENCODING: Encoding = Encoding::Struct("MTLSize", &[usize::ENCODING, usize::ENCODING, usize::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MTLOrigin {
        x: usize,
        y: usize,
        z: usize,
    }
    unsafe impl Encode for MTLOrigin {
        const ENCODING: Encoding = Encoding::Struct("MTLOrigin", &[usize::ENCODING, usize::ENCODING, usize::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MTLRegion {
        origin: MTLOrigin,
        size: MTLSize,
    }
    unsafe impl Encode for MTLRegion {
        const ENCODING: Encoding = Encoding::Struct("MTLRegion", &[MTLOrigin::ENCODING, MTLSize::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MTLClearColor {
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
    }
    unsafe impl Encode for MTLClearColor {
        const ENCODING: Encoding = Encoding::Struct(
            "MTLClearColor",
            &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING],
        );
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MTLViewport {
        origin_x: f64,
        origin_y: f64,
        width: f64,
        height: f64,
        znear: f64,
        zfar: f64,
    }
    unsafe impl Encode for MTLViewport {
        const ENCODING: Encoding = Encoding::Struct(
            "MTLViewport",
            &[
                f64::ENCODING,
                f64::ENCODING,
                f64::ENCODING,
                f64::ENCODING,
                f64::ENCODING,
                f64::ENCODING,
            ],
        );
    }

    #[link(name = "Metal", kind = "framework")]
    extern "C" {
        fn MTLCopyAllDevices() -> *mut AnyObject;
        fn MTLCreateSystemDefaultDevice() -> *mut AnyObject;
    }

    #[link(name = "Foundation", kind = "framework")]
    extern "C" {}

    #[link(name = "IOSurface", kind = "framework")]
    extern "C" {
        static kIOSurfaceWidth: *mut AnyObject;
        static kIOSurfaceHeight: *mut AnyObject;
        static kIOSurfaceBytesPerElement: *mut AnyObject;
        static kIOSurfacePixelFormat: *mut AnyObject;
        fn IOSurfaceCreate(props: *mut AnyObject) -> Ref;
        fn IOSurfaceLock(surf: Ref, options: u32, seed: *mut u32) -> i32;
        fn IOSurfaceUnlock(surf: Ref, options: u32, seed: *mut u32) -> i32;
        fn IOSurfaceGetBaseAddress(surf: Ref) -> *mut c_void;
        fn IOSurfaceGetBytesPerRow(surf: Ref) -> usize;
    }

    extern "C" {
        fn clock_gettime_nsec_np(clock_id: u32) -> u64;
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
        fn objc_release(obj: *mut AnyObject);
    }

    const K_SOURCE: &std::ffi::CStr = c"#include <metal_stdlib>\n\
using namespace metal;\n\
kernel void twice_plus_one(device const uint *in [[buffer(0)]], device uint *out [[buffer(1)]],\n\
                           uint i [[thread_position_in_grid]]) { out[i] = in[i] * 2 + 1; }\n";

    const K_RENDER_SOURCE: &std::ffi::CStr = c"#include <metal_stdlib>\n\
using namespace metal;\n\
struct V { float4 pos [[position]]; float4 color; };\n\
vertex V tri_vertex(uint vid [[vertex_id]]) {\n\
    const float2 p[3] = { float2(-0.8, -0.8), float2(0.8, -0.8), float2(0.0, 0.8) };\n\
    V o; o.pos = float4(p[vid], 0.0, 1.0); o.color = float4(1.0, 0.2, 0.0, 1.0); return o;\n\
}\n\
fragment float4 tri_fragment(V in [[stage_in]]) { return in.color; }\n";

    const K_SAMPLE_SOURCE: &std::ffi::CStr = c"#include <metal_stdlib>\n\
using namespace metal;\n\
struct SV { float4 pos [[position]]; float2 uv; };\n\
vertex SV fs_vertex(uint vid [[vertex_id]]) {\n\
    const float2 p[3] = { float2(-1.0, -1.0), float2(3.0, -1.0), float2(-1.0, 3.0) };\n\
    SV o; o.pos = float4(p[vid], 0.0, 1.0); o.uv = (p[vid] + 1.0) * 0.5; return o;\n\
}\n\
fragment float4 fs_sample(SV in [[stage_in]], texture2d<float> t [[texture(0)]]) {\n\
    constexpr sampler s(mag_filter::nearest, min_filter::nearest);\n\
    return t.sample(s, in.uv);\n\
}\n";

    unsafe fn make_bgra_iosurface(w: i32, h: i32) -> Ref {
        let keys: [*mut AnyObject; 4] = [
            kIOSurfaceWidth,
            kIOSurfaceHeight,
            kIOSurfaceBytesPerElement,
            kIOSurfacePixelFormat,
        ];
        let v_w: *mut AnyObject = msg_send![class!(NSNumber), numberWithInt: w];
        let v_h: *mut AnyObject = msg_send![class!(NSNumber), numberWithInt: h];
        let v_bpe: *mut AnyObject = msg_send![class!(NSNumber), numberWithInt: 4i32];
        let v_pf: *mut AnyObject = msg_send![class!(NSNumber), numberWithUnsignedInt: 0x4247_5241u32];
        let vals: [*mut AnyObject; 4] = [v_w, v_h, v_bpe, v_pf];
        let dict: *mut AnyObject = msg_send![
            class!(NSDictionary),
            dictionaryWithObjects: vals.as_ptr(),
            forKeys: keys.as_ptr(),
            count: 4usize
        ];
        IOSurfaceCreate(dict)
    }

    unsafe fn run_iosurface_tests(dev: *mut AnyObject, queue: *mut AnyObject) -> i32 {
        let mut fails = 0i32;
        let (w, h) = (64usize, 64usize);
        let nil_opts: *mut AnyObject = ptr::null_mut();
        let src = CFStringCreateWithCString(ptr::null(), K_SAMPLE_SOURCE.as_ptr(), KCF_STRING_ENCODING_UTF8);
        let mut err: *mut AnyObject = ptr::null_mut();
        let lib: *mut AnyObject = msg_send![dev, newLibraryWithSource: src, options: nil_opts, error: &mut err];
        CFRelease(src);
        let pd: *mut AnyObject = msg_send![class!(MTLRenderPipelineDescriptor), new];
        let vn = CFStringCreateWithCString(ptr::null(), c"fs_vertex".as_ptr(), KCF_STRING_ENCODING_UTF8);
        let fn_ = CFStringCreateWithCString(ptr::null(), c"fs_sample".as_ptr(), KCF_STRING_ENCODING_UTF8);
        if !lib.is_null() {
            let vf: *mut AnyObject = msg_send![lib, newFunctionWithName: vn];
            let ff: *mut AnyObject = msg_send![lib, newFunctionWithName: fn_];
            let _: () = msg_send![pd, setVertexFunction: vf];
            let _: () = msg_send![pd, setFragmentFunction: ff];
        }
        CFRelease(vn);
        CFRelease(fn_);
        let cas: *mut AnyObject = msg_send![pd, colorAttachments];
        let ca0: *mut AnyObject = msg_send![cas, objectAtIndexedSubscript: 0usize];
        let _: () = msg_send![ca0, setPixelFormat: MTL_PIXEL_FORMAT_BGRA8_UNORM];
        err = ptr::null_mut();
        let pso: *mut AnyObject = if !lib.is_null() {
            msg_send![dev, newRenderPipelineStateWithDescriptor: pd, error: &mut err]
        } else {
            ptr::null_mut()
        };

        let dst_td: *mut AnyObject = msg_send![
            class!(MTLTextureDescriptor),
            texture2DDescriptorWithPixelFormat: MTL_PIXEL_FORMAT_BGRA8_UNORM,
            width: w,
            height: h,
            mipmapped: Bool::NO
        ];
        let _: () = msg_send![dst_td, setUsage: MTL_TEXTURE_USAGE_RENDER_TARGET | MTL_TEXTURE_USAGE_SHADER_READ];
        let _: () = msg_send![dst_td, setStorageMode: MTL_STORAGE_MODE_MANAGED];
        let dst: *mut AnyObject = msg_send![dev, newTextureWithDescriptor: dst_td];

        if pso.is_null() || dst.is_null() {
            for name in [
                "shared-render-sample",
                "cpu-write-invalidation",
                "gpu-render-cpu-readback",
                "srgb-and-readonly-views",
                "release-and-new-surface",
            ] {
                println!("metaltest: iosurface {name} -> FAIL (setup failed)");
            }
            return 5;
        }

        let sample_into = |src_tex: *mut AnyObject| -> [u8; 4] {
            let cb: *mut AnyObject = msg_send![queue, commandBuffer];
            let rp: *mut AnyObject = msg_send![class!(MTLRenderPassDescriptor), new];
            let rcas: *mut AnyObject = msg_send![rp, colorAttachments];
            let rca0: *mut AnyObject = msg_send![rcas, objectAtIndexedSubscript: 0usize];
            let _: () = msg_send![rca0, setTexture: dst];
            let _: () = msg_send![rca0, setLoadAction: MTL_LOAD_ACTION_CLEAR];
            let _: () = msg_send![rca0, setStoreAction: MTL_STORE_ACTION_STORE];
            let _: () = msg_send![rca0, setClearColor: MTLClearColor { red: 0.0, green: 0.0, blue: 0.0, alpha: 1.0 }];
            let re: *mut AnyObject = msg_send![cb, renderCommandEncoderWithDescriptor: rp];
            let _: () = msg_send![re, setRenderPipelineState: pso];
            let _: () = msg_send![re, setFragmentTexture: src_tex, atIndex: 0usize];
            let _: () =
                msg_send![re, drawPrimitives: MTL_PRIMITIVE_TYPE_TRIANGLE, vertexStart: 0usize, vertexCount: 3usize];
            let _: () = msg_send![re, endEncoding];
            let bl: *mut AnyObject = msg_send![cb, blitCommandEncoder];
            let _: () = msg_send![bl, synchronizeResource: dst];
            let _: () = msg_send![bl, endEncoding];
            let _: () = msg_send![cb, commit];
            let _: () = msg_send![cb, waitUntilCompleted];
            let mut px = vec![0u8; w * h * 4];
            let _: () = msg_send![
                dst,
                getBytes: px.as_mut_ptr() as *mut c_void,
                bytesPerRow: w * 4,
                fromRegion: MTLRegion {
                    origin: MTLOrigin { x: 0, y: 0, z: 0 },
                    size: MTLSize { width: w, height: h, depth: 1 },
                },
                mipmapLevel: 0usize
            ];
            let ci = ((h / 2) * w + (w / 2)) * 4;
            [px[ci], px[ci + 1], px[ci + 2], px[ci + 3]]
        };

        let clear_tex = |tex: *mut AnyObject, clr: MTLClearColor, wait: bool| {
            let cb: *mut AnyObject = msg_send![queue, commandBuffer];
            let rp: *mut AnyObject = msg_send![class!(MTLRenderPassDescriptor), new];
            let rcas: *mut AnyObject = msg_send![rp, colorAttachments];
            let rca0: *mut AnyObject = msg_send![rcas, objectAtIndexedSubscript: 0usize];
            let _: () = msg_send![rca0, setTexture: tex];
            let _: () = msg_send![rca0, setLoadAction: MTL_LOAD_ACTION_CLEAR];
            let _: () = msg_send![rca0, setStoreAction: MTL_STORE_ACTION_STORE];
            let _: () = msg_send![rca0, setClearColor: clr];
            let re: *mut AnyObject = msg_send![cb, renderCommandEncoderWithDescriptor: rp];
            let _: () = msg_send![re, endEncoding];
            let _: () = msg_send![cb, commit];
            if wait {
                let _: () = msg_send![cb, waitUntilCompleted];
            }
        };

        let near4 =
            |got: [u8; 4], want: [i32; 4], tol: i32| -> bool { (0..4).all(|k| (got[k] as i32 - want[k]).abs() <= tol) };

        // Cases (a)-(d) inside an autorelease pool so all textures and surf1 are released before (e).
        {
            let inner = objc_autoreleasePoolPush();
            let surf1 = make_bgra_iosurface(w as i32, h as i32);
            let td: *mut AnyObject = msg_send![
                class!(MTLTextureDescriptor),
                texture2DDescriptorWithPixelFormat: MTL_PIXEL_FORMAT_BGRA8_UNORM,
                width: w,
                height: h,
                mipmapped: Bool::NO
            ];
            let _: () = msg_send![td, setUsage: MTL_TEXTURE_USAGE_RENDER_TARGET | MTL_TEXTURE_USAGE_SHADER_READ | MTL_TEXTURE_USAGE_PIXEL_FORMAT_VIEW];
            let tex_a: *mut AnyObject = msg_send![dev, newTextureWithDescriptor: td, iosurface: surf1, plane: 0usize];

            // (a) Render solid C1 into A without waiting, immediately sample via new texture B on same IOSurface.
            clear_tex(
                tex_a,
                MTLClearColor {
                    red: 0.8,
                    green: 0.2,
                    blue: 0.1,
                    alpha: 1.0,
                },
                false,
            );
            let tex_b: *mut AnyObject = msg_send![dev, newTextureWithDescriptor: td, iosurface: surf1, plane: 0usize];
            let p_a = sample_into(tex_b);
            let ok_a = near4(p_a, [26, 51, 204, 255], 3);
            if !ok_a {
                fails += 1;
            }
            println!(
                "metaltest: iosurface shared-render-sample -> {} (bgra {:?})",
                if ok_a { "ok" } else { "FAIL" },
                p_a
            );

            // (b) CPU writes C2 into IOSurface; B must see the updated pixels.
            if IOSurfaceLock(surf1, 0, ptr::null_mut()) == 0 {
                let base = IOSurfaceGetBaseAddress(surf1) as *mut u8;
                let bpr = IOSurfaceGetBytesPerRow(surf1);
                for y in 0..h {
                    let row = base.add(y * bpr);
                    for x in 0..w {
                        *row.add(x * 4) = 0x10;
                        *row.add(x * 4 + 1) = 0xC0;
                        *row.add(x * 4 + 2) = 0x30;
                        *row.add(x * 4 + 3) = 0xFF;
                    }
                }
                IOSurfaceUnlock(surf1, 0, ptr::null_mut());
            }
            let p_b = sample_into(tex_b);
            let ok_b = near4(p_b, [0x10, 0xC0, 0x30, 0xFF], 3);
            if !ok_b {
                fails += 1;
            }
            println!(
                "metaltest: iosurface cpu-write-invalidation -> {} (bgra {:?})",
                if ok_b { "ok" } else { "FAIL" },
                p_b
            );

            // (c) Render C3 into A + waitUntilCompleted; CPU IOSurfaceLock read must see C3.
            clear_tex(
                tex_a,
                MTLClearColor {
                    red: 0.1,
                    green: 0.7,
                    blue: 0.9,
                    alpha: 1.0,
                },
                true,
            );
            let mut p_c = [0u8; 4];
            if IOSurfaceLock(surf1, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut()) == 0 {
                let base = IOSurfaceGetBaseAddress(surf1) as *const u8;
                let bpr = IOSurfaceGetBytesPerRow(surf1);
                let px = base.add((h / 2) * bpr + (w / 2) * 4);
                p_c = [*px, *px.add(1), *px.add(2), *px.add(3)];
                IOSurfaceUnlock(surf1, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut());
            }
            let ok_c = near4(p_c, [230, 179, 26, 255], 3);
            if !ok_c {
                fails += 1;
            }
            println!(
                "metaltest: iosurface gpu-render-cpu-readback -> {} (bgra {:?})",
                if ok_c { "ok" } else { "FAIL" },
                p_c
            );

            // (d) BGRA8Unorm_sRGB view and ShaderRead-only view on the same IOSurface.
            let td_srgb: *mut AnyObject = msg_send![
                class!(MTLTextureDescriptor),
                texture2DDescriptorWithPixelFormat: MTL_PIXEL_FORMAT_BGRA8_UNORM_SRGB,
                width: w,
                height: h,
                mipmapped: Bool::NO
            ];
            let _: () = msg_send![td_srgb, setUsage: MTL_TEXTURE_USAGE_SHADER_READ];
            let tex_srgb: *mut AnyObject =
                msg_send![dev, newTextureWithDescriptor: td_srgb, iosurface: surf1, plane: 0usize];

            let td_ro: *mut AnyObject = msg_send![
                class!(MTLTextureDescriptor),
                texture2DDescriptorWithPixelFormat: MTL_PIXEL_FORMAT_BGRA8_UNORM,
                width: w,
                height: h,
                mipmapped: Bool::NO
            ];
            let _: () = msg_send![td_ro, setUsage: MTL_TEXTURE_USAGE_SHADER_READ];
            let tex_ro: *mut AnyObject =
                msg_send![dev, newTextureWithDescriptor: td_ro, iosurface: surf1, plane: 0usize];

            let (ok_d, p_srgb, p_ro) = if !tex_srgb.is_null() && !tex_ro.is_null() {
                let ps = sample_into(tex_srgb);
                let pr = sample_into(tex_ro);
                // sRGB decode of (0.902, 0.702, 0.102) -> ~(0.791, 0.451, 0.010) -> BGRA ~(202, 115, 3, 255)
                let ok = near4(pr, [230, 179, 26, 255], 3) && near4(ps, [202, 115, 3, 255], 5);
                (ok, ps, pr)
            } else {
                (false, [0; 4], [0; 4])
            };
            if !ok_d {
                fails += 1;
            }
            println!(
                "metaltest: iosurface srgb-and-readonly-views -> {} (ro={:?} srgb={:?})",
                if ok_d { "ok" } else { "FAIL" },
                p_ro,
                p_srgb
            );

            if !tex_ro.is_null() {
                objc_release(tex_ro);
            }
            if !tex_srgb.is_null() {
                objc_release(tex_srgb);
            }
            if !tex_b.is_null() {
                objc_release(tex_b);
            }
            if !tex_a.is_null() {
                objc_release(tex_a);
            }
            CFRelease(surf1);
            objc_autoreleasePoolPop(inner);
        }

        // (e) Create a brand-new IOSurface with different content after releasing all previous textures and surface.
        {
            let inner = objc_autoreleasePoolPush();
            let surf2 = make_bgra_iosurface(w as i32, h as i32);
            if IOSurfaceLock(surf2, 0, ptr::null_mut()) == 0 {
                let base = IOSurfaceGetBaseAddress(surf2) as *mut u8;
                let bpr = IOSurfaceGetBytesPerRow(surf2);
                for y in 0..h {
                    let row = base.add(y * bpr);
                    for x in 0..w {
                        *row.add(x * 4) = 0xE0;
                        *row.add(x * 4 + 1) = 0x40;
                        *row.add(x * 4 + 2) = 0x90;
                        *row.add(x * 4 + 3) = 0xFF;
                    }
                }
                IOSurfaceUnlock(surf2, 0, ptr::null_mut());
            }
            let td: *mut AnyObject = msg_send![
                class!(MTLTextureDescriptor),
                texture2DDescriptorWithPixelFormat: MTL_PIXEL_FORMAT_BGRA8_UNORM,
                width: w,
                height: h,
                mipmapped: Bool::NO
            ];
            let _: () = msg_send![td, setUsage: MTL_TEXTURE_USAGE_RENDER_TARGET | MTL_TEXTURE_USAGE_SHADER_READ];
            let tex_e: *mut AnyObject = msg_send![dev, newTextureWithDescriptor: td, iosurface: surf2, plane: 0usize];
            let p_e = if !tex_e.is_null() { sample_into(tex_e) } else { [0; 4] };
            let ok_e = near4(p_e, [0xE0, 0x40, 0x90, 0xFF], 3);
            if !ok_e {
                fails += 1;
            }
            println!(
                "metaltest: iosurface release-and-new-surface -> {} (bgra {:?})",
                if ok_e { "ok" } else { "FAIL" },
                p_e
            );
            if !tex_e.is_null() {
                objc_release(tex_e);
            }
            CFRelease(surf2);
            objc_autoreleasePoolPop(inner);
        }

        fails
    }

    fn now_ms() -> f64 {
        unsafe { clock_gettime_nsec_np(CLOCK_UPTIME_RAW) as f64 / 1e6 }
    }

    fn near(got: u8, want: i32) -> bool {
        let g = got as i32;
        g >= want - 2 && g <= want + 2
    }

    unsafe fn ns_utf8(obj: *mut AnyObject) -> String {
        if obj.is_null() {
            return String::new();
        }
        let p: *const c_char = msg_send![obj, UTF8String];
        if p.is_null() {
            return String::new();
        }
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }

    unsafe fn err_desc(err: *mut AnyObject) -> String {
        if err.is_null() {
            return "none".into();
        }
        let d: *mut AnyObject = msg_send![err, localizedDescription];
        ns_utf8(d)
    }

    fn parse_usize_auto(s: &str) -> usize {
        if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            usize::from_str_radix(hex, 16).unwrap_or(0)
        } else {
            s.parse().unwrap_or(0)
        }
    }

    pub fn run() -> i32 {
        let args: Vec<String> = std::env::args().collect();
        let (mut delay, mut empty, mut repeat, mut frames, mut hold, mut failures) =
            (0i32, 0i32, 0i32, 0i32, 0i32, 0i32);
        let mut do_iosurface = false;
        let mut n: usize = 1024;
        let mut i = 1;
        while i < args.len() {
            if args[i] == "--iosurface" {
                do_iosurface = true;
                i += 1;
                continue;
            }
            if i + 1 >= args.len() {
                eprintln!("metaltest: {} wants a value", args[i]);
                return 64;
            }
            let v = &args[i + 1];
            match args[i].as_str() {
                "--delay" => delay = v.parse().unwrap_or(0),
                "--empty" => empty = v.parse().unwrap_or(0),
                "--n" => n = parse_usize_auto(v),
                "--repeat" => repeat = v.parse().unwrap_or(0),
                "--render" => frames = v.parse().unwrap_or(0),
                "--hold" => hold = v.parse().unwrap_or(0),
                _ => {
                    eprintln!(
                        "usage: metaltest [--delay N] [--empty N] [--n ELEMENTS] [--repeat N] [--render FRAMES] [--hold N] [--iosurface]"
                    );
                    return 64;
                }
            }
            i += 2;
        }
        if delay < 0 || empty < 0 || repeat < 0 || frames < 0 || hold < 0 || n > (1usize << 28) {
            eprintln!(
                "metaltest: counts must not be negative, and --n at most {}",
                1usize << 28
            );
            return 64;
        }
        n = if n < 64 { 64 } else { n.div_ceil(64) * 64 };
        if delay > 0 {
            unsafe { libc::sleep(delay as u32) };
        }

        let t_start = now_ms();
        let (t_blit, t_compile, t_pipeline);
        let mut t_compute = -1.0;
        let (mut rep_median, mut rep_mean, mut per_frame, mut t_readback, mut empty_median) =
            (-1.0, -1.0, -1.0, -1.0, -1.0);
        let t_create: f64;
        let t_total: f64;
        let devname: String;

        unsafe {
            let pool = objc_autoreleasePoolPush();
            let t = now_ms();
            let all = MTLCopyAllDevices();
            let count: usize = if all.is_null() { 0 } else { msg_send![all, count] };
            println!("metaltest: MTLCopyAllDevices: {count} ({:.1} ms)", now_ms() - t);
            for idx in 0..count {
                let d: *mut AnyObject = msg_send![all, objectAtIndex: idx];
                let dname: *mut AnyObject = msg_send![d, name];
                let rid: u64 = msg_send![d, registryID];
                let lp: Bool = msg_send![d, isLowPower];
                let hl: Bool = msg_send![d, isHeadless];
                println!(
                    "metaltest:   '{}' registryID 0x{rid:x} lowPower {} headless {}",
                    ns_utf8(dname),
                    i32::from(lp.as_bool()),
                    i32::from(hl.as_bool())
                );
            }
            let dev = MTLCreateSystemDefaultDevice();
            t_create = now_ms() - t_start;
            if dev.is_null() {
                println!("metaltest: MTLCreateSystemDefaultDevice: nil ({t_create:.1} ms since the start)");
                objc_autoreleasePoolPop(pool);
                return 1;
            }
            let dn: *mut AnyObject = msg_send![dev, name];
            devname = ns_utf8(dn);
            println!("metaltest: MTLCreateSystemDefaultDevice: {devname} ({t_create:.1} ms since the start)");

            let queue: *mut AnyObject = msg_send![dev, newCommandQueue];
            let a: *mut AnyObject =
                msg_send![dev, newBufferWithLength: n * 4, options: MTL_RESOURCE_STORAGE_MODE_SHARED];
            let b: *mut AnyObject =
                msg_send![dev, newBufferWithLength: n * 4, options: MTL_RESOURCE_STORAGE_MODE_SHARED];
            println!(
                "metaltest: queue {:p} buffers {:p} {:p} of {} bytes",
                queue,
                a,
                b,
                n * 4
            );
            if queue.is_null() || a.is_null() || b.is_null() {
                objc_autoreleasePoolPop(pool);
                return 2;
            }

            if empty > 0 {
                let mut et = vec![0.0f64; empty as usize];
                for r in -100..empty {
                    let ep = objc_autoreleasePoolPush();
                    let t = now_ms();
                    let ecb: *mut AnyObject = msg_send![queue, commandBuffer];
                    let _: () = msg_send![ecb, commit];
                    let _: () = msg_send![ecb, waitUntilCompleted];
                    let st: usize = msg_send![ecb, status];
                    if st != MTL_COMMAND_BUFFER_STATUS_COMPLETED {
                        let e: *mut AnyObject = msg_send![ecb, error];
                        println!(
                            "metaltest: empty command buffer {r}: status {st} error {} -> FAIL",
                            err_desc(e)
                        );
                        objc_autoreleasePoolPop(ep);
                        objc_autoreleasePoolPop(pool);
                        return 4;
                    }
                    if r >= 0 {
                        et[r as usize] = (now_ms() - t) * 1e3;
                    }
                    objc_autoreleasePoolPop(ep);
                }
                let sum: f64 = et.iter().sum();
                et.sort_by(|x, y| x.total_cmp(y));
                empty_median = et[empty as usize / 2];
                let p99 = et[((empty as f64 * 0.99) as usize).min(et.len() - 1)];
                println!(
                    "metaltest: {empty} empty command buffers, each committed and waited for: median {empty_median:.1} us p99 {p99:.1} us mean {:.1} us min {:.1} us max {:.1} us",
                    sum / empty as f64,
                    et[0],
                    et[et.len() - 1]
                );
            }

            // blit
            let t = now_ms();
            let cb: *mut AnyObject = msg_send![queue, commandBuffer];
            let blit: *mut AnyObject = msg_send![cb, blitCommandEncoder];
            let _: () = msg_send![blit, fillBuffer: a, range: NSRange { location: 0, length: n * 4 }, value: 0x5au8];
            let _: () = msg_send![blit, copyFromBuffer: a, sourceOffset: 0usize, toBuffer: b, destinationOffset: 0usize, size: n * 4];
            let _: () = msg_send![blit, endEncoding];
            let _: () = msg_send![cb, commit];
            let _: () = msg_send![cb, waitUntilCompleted];
            t_blit = now_ms() - t;
            let pb: *const u8 = msg_send![b, contents];
            let b_slice = std::slice::from_raw_parts(pb, n * 4);
            let bad = b_slice.iter().filter(|&&x| x != 0x5a).count();
            if bad != 0 {
                failures += 1;
            }
            let st: usize = msg_send![cb, status];
            let ce: *mut AnyObject = msg_send![cb, error];
            println!(
                "metaltest: blit status {st} error {} mismatches {bad} ({t_blit:.1} ms) -> {}",
                err_desc(ce),
                if bad != 0 { "FAIL" } else { "PASS" }
            );

            // compute
            let src_str = CFStringCreateWithCString(ptr::null(), K_SOURCE.as_ptr(), KCF_STRING_ENCODING_UTF8);
            let mut err: *mut AnyObject = ptr::null_mut();
            let nil_opts: *mut AnyObject = ptr::null_mut();
            let t = now_ms();
            let lib: *mut AnyObject = msg_send![dev, newLibraryWithSource: src_str, options: nil_opts, error: &mut err];
            CFRelease(src_str);
            t_compile = now_ms() - t;
            let err_note = if !err.is_null() {
                format!(" ({})", err_desc(err))
            } else {
                String::new()
            };
            println!(
                "metaltest: newLibraryWithSource: {}{err_note} ({t_compile:.1} ms)",
                if lib.is_null() { "nil" } else { "ok" }
            );

            let t = now_ms();
            let fn_name = CFStringCreateWithCString(ptr::null(), c"twice_plus_one".as_ptr(), KCF_STRING_ENCODING_UTF8);
            let mfn: *mut AnyObject = if !lib.is_null() {
                msg_send![lib, newFunctionWithName: fn_name]
            } else {
                ptr::null_mut()
            };
            CFRelease(fn_name);
            err = ptr::null_mut();
            let pso: *mut AnyObject = if !mfn.is_null() {
                msg_send![dev, newComputePipelineStateWithFunction: mfn, error: &mut err]
            } else {
                ptr::null_mut()
            };
            t_pipeline = now_ms() - t;
            println!(
                "metaltest: pipeline: {} ({t_pipeline:.1} ms)",
                if pso.is_null() { "nil" } else { "ok" }
            );
            if pso.is_null() {
                failures += 1;
            } else {
                let pa: *mut u32 = msg_send![a, contents];
                for idx in 0..n {
                    *pa.add(idx) = idx as u32;
                }
                let mut times = vec![0.0f64; (repeat + 1) as usize];
                for r in 0..=repeat {
                    let t = now_ms();
                    let ccb: *mut AnyObject = msg_send![queue, commandBuffer];
                    let enc: *mut AnyObject = msg_send![ccb, computeCommandEncoder];
                    let _: () = msg_send![enc, setComputePipelineState: pso];
                    let _: () = msg_send![enc, setBuffer: a, offset: 0usize, atIndex: 0usize];
                    let _: () = msg_send![enc, setBuffer: b, offset: 0usize, atIndex: 1usize];
                    let _: () = msg_send![
                        enc,
                        dispatchThreads: MTLSize { width: n, height: 1, depth: 1 },
                        threadsPerThreadgroup: MTLSize { width: 64, height: 1, depth: 1 }
                    ];
                    let _: () = msg_send![enc, endEncoding];
                    let _: () = msg_send![ccb, commit];
                    let _: () = msg_send![ccb, waitUntilCompleted];
                    times[r as usize] = now_ms() - t;
                    if r == 0 || r == repeat {
                        let out_ptr: *const u32 = msg_send![b, contents];
                        let out_s = std::slice::from_raw_parts(out_ptr, n);
                        let bad = out_s
                            .iter()
                            .enumerate()
                            .filter(|&(idx, &v)| v != (idx as u32).wrapping_mul(2).wrapping_add(1))
                            .count();
                        if bad != 0 {
                            failures += 1;
                        }
                        let st: usize = msg_send![ccb, status];
                        println!(
                            "metaltest: compute{} status {st} mismatches {bad} (out[5]={}) ({:.1} ms) -> {}",
                            if r != 0 { " (last repeat)" } else { "" },
                            out_s[5],
                            times[r as usize],
                            if bad != 0 { "FAIL" } else { "PASS" }
                        );
                    }
                }
                t_compute = times[0];
                if repeat > 0 {
                    let rep = &mut times[1..];
                    rep_mean = rep.iter().sum::<f64>() / repeat as f64;
                    rep.sort_by(|x, y| x.total_cmp(y));
                    rep_median = rep[repeat as usize / 2];
                    println!(
                        "metaltest: {repeat} more dispatches of {n} threads, each committed and waited for: median {rep_median:.3} ms, mean {rep_mean:.3} ms, min {:.3} ms, max {:.3} ms",
                        rep[0],
                        rep[rep.len() - 1]
                    );
                }
            }

            // render
            if frames > 0 {
                let (w, h) = (1280usize, 800usize);
                let t = now_ms();
                let rsrc = CFStringCreateWithCString(ptr::null(), K_RENDER_SOURCE.as_ptr(), KCF_STRING_ENCODING_UTF8);
                err = ptr::null_mut();
                let rlib: *mut AnyObject =
                    msg_send![dev, newLibraryWithSource: rsrc, options: nil_opts, error: &mut err];
                CFRelease(rsrc);
                let pd: *mut AnyObject = msg_send![class!(MTLRenderPipelineDescriptor), new];
                let vname = CFStringCreateWithCString(ptr::null(), c"tri_vertex".as_ptr(), KCF_STRING_ENCODING_UTF8);
                let fname = CFStringCreateWithCString(ptr::null(), c"tri_fragment".as_ptr(), KCF_STRING_ENCODING_UTF8);
                if !rlib.is_null() {
                    let vf: *mut AnyObject = msg_send![rlib, newFunctionWithName: vname];
                    let ff: *mut AnyObject = msg_send![rlib, newFunctionWithName: fname];
                    let _: () = msg_send![pd, setVertexFunction: vf];
                    let _: () = msg_send![pd, setFragmentFunction: ff];
                }
                CFRelease(vname);
                CFRelease(fname);
                let cas: *mut AnyObject = msg_send![pd, colorAttachments];
                let ca0: *mut AnyObject = msg_send![cas, objectAtIndexedSubscript: 0usize];
                let _: () = msg_send![ca0, setPixelFormat: MTL_PIXEL_FORMAT_BGRA8_UNORM];
                let rpso: *mut AnyObject = if !rlib.is_null() {
                    msg_send![dev, newRenderPipelineStateWithDescriptor: pd, error: &mut err]
                } else {
                    ptr::null_mut()
                };
                let en = if !err.is_null() && rpso.is_null() {
                    format!(" ({})", err_desc(err))
                } else {
                    String::new()
                };
                println!(
                    "metaltest: render pipeline: {}{en} ({:.1} ms)",
                    if rpso.is_null() { "nil" } else { "ok" },
                    now_ms() - t
                );
                let td: *mut AnyObject = msg_send![
                    class!(MTLTextureDescriptor),
                    texture2DDescriptorWithPixelFormat: MTL_PIXEL_FORMAT_BGRA8_UNORM,
                    width: w,
                    height: h,
                    mipmapped: Bool::NO
                ];
                let _: () = msg_send![td, setUsage: MTL_TEXTURE_USAGE_RENDER_TARGET | MTL_TEXTURE_USAGE_SHADER_READ];
                let _: () = msg_send![td, setStorageMode: MTL_STORAGE_MODE_MANAGED];
                let tex: *mut AnyObject = if !rpso.is_null() {
                    msg_send![dev, newTextureWithDescriptor: td]
                } else {
                    ptr::null_mut()
                };
                if tex.is_null() {
                    failures += 1;
                } else {
                    let t = now_ms();
                    let mut last_cb: *mut AnyObject = ptr::null_mut();
                    for f in 0..frames {
                        let rcb: *mut AnyObject = msg_send![queue, commandBuffer];
                        let rp: *mut AnyObject = msg_send![class!(MTLRenderPassDescriptor), new];
                        let rcas: *mut AnyObject = msg_send![rp, colorAttachments];
                        let rca0: *mut AnyObject = msg_send![rcas, objectAtIndexedSubscript: 0usize];
                        let _: () = msg_send![rca0, setTexture: tex];
                        let _: () = msg_send![rca0, setLoadAction: MTL_LOAD_ACTION_CLEAR];
                        let _: () = msg_send![rca0, setStoreAction: MTL_STORE_ACTION_STORE];
                        let _: () = msg_send![rca0, setClearColor: MTLClearColor { red: 0.0, green: 0.0, blue: 0.3, alpha: 1.0 }];
                        let re: *mut AnyObject = msg_send![rcb, renderCommandEncoderWithDescriptor: rp];
                        let _: () = msg_send![re, setRenderPipelineState: rpso];
                        let _: () = msg_send![re, setViewport: MTLViewport { origin_x: 0.0, origin_y: 0.0, width: w as f64, height: h as f64, znear: 0.0, zfar: 1.0 }];
                        let _: () = msg_send![re, drawPrimitives: MTL_PRIMITIVE_TYPE_TRIANGLE, vertexStart: 0usize, vertexCount: 3usize];
                        let _: () = msg_send![re, endEncoding];
                        if f == frames - 1 {
                            let sync: *mut AnyObject = msg_send![rcb, blitCommandEncoder];
                            let _: () = msg_send![sync, synchronizeResource: tex];
                            let _: () = msg_send![sync, endEncoding];
                        }
                        let _: () = msg_send![rcb, commit];
                        if f == frames - 1 {
                            let _: () = msg_send![rcb, waitUntilCompleted];
                        }
                        last_cb = rcb;
                    }
                    per_frame = (now_ms() - t) / frames as f64;
                    let st: usize = msg_send![last_cb, status];
                    let le: *mut AnyObject = msg_send![last_cb, error];
                    println!(
                        "metaltest: {frames} frames at {w}x{h}, the last waited for: {per_frame:.3} ms a frame, status {st} error {}",
                        err_desc(le)
                    );
                    let mut px = vec![0u8; w * h * 4];
                    let t = now_ms();
                    let _: () = msg_send![
                        tex,
                        getBytes: px.as_mut_ptr() as *mut c_void,
                        bytesPerRow: w * 4,
                        fromRegion: MTLRegion {
                            origin: MTLOrigin { x: 0, y: 0, z: 0 },
                            size: MTLSize { width: w, height: h, depth: 1 },
                        },
                        mipmapLevel: 0usize
                    ];
                    t_readback = now_ms() - t;
                    let ci = ((h / 2) * w + (w / 2)) * 4;
                    let c = &px[ci..ci + 4];
                    let k = &px[0..4];
                    let ok = near(c[0], 0)
                        && near(c[1], 51)
                        && near(c[2], 255)
                        && near(c[3], 255)
                        && near(k[0], 77)
                        && near(k[1], 0)
                        && near(k[2], 0)
                        && near(k[3], 255);
                    if !ok {
                        failures += 1;
                    }
                    println!(
                        "metaltest: getBytes {} bytes ({t_readback:.1} ms); centre bgra {} {} {} {}, corner {} {} {} {} -> {}",
                        w * h * 4,
                        c[0],
                        c[1],
                        c[2],
                        c[3],
                        k[0],
                        k[1],
                        k[2],
                        k[3],
                        if ok { "PASS" } else { "FAIL" }
                    );
                }
            }

            if do_iosurface {
                failures += run_iosurface_tests(dev, queue);
            }

            t_total = now_ms() - t_start;
            if hold > 0 {
                println!("metaltest: holding the device for {hold} s");
                let _ = std::io::stdout().flush();
                libc::sleep(hold as u32);
            }
            objc_autoreleasePoolPop(pool);
        }

        println!(
            "metaltest: summary device '{devname}' n {n} create {t_create:.1} blit {t_blit:.1} compile {t_compile:.1} pipeline {t_pipeline:.1} compute {t_compute:.1} repeat-median {rep_median:.3} repeat-mean {rep_mean:.3} frame {per_frame:.3} readback {t_readback:.1} total {t_total:.1} ms, empty-median {empty_median:.1} us, {failures} failed"
        );
        println!("metaltest: done");
        if failures != 0 {
            3
        } else {
            0
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(macos::run());
}
