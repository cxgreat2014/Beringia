// SPDX-License-Identifier: BSD-2-Clause-Patent
//! macOS `IOGPUMetalDevice` compatibility selectors and Metal protocol conformances.
//! Adapted from UniXNU/AdrenoMetal's `IOGPUMetalDeviceShim.h` (BSD-2-Clause-Patent) via xnulinux `XnuCpuMetalShim.h`.
use std::ffi::{c_char, c_void, CStr};
use std::ptr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::{class, msg_send, sel};

use crate::mtl_types::{
    class_addMethod, class_addProtocol, class_getInstanceMethod, class_getName, class_getSuperclass,
    method_getTypeEncoding, ns_string, ns_utf8, objc_getAssociatedObject, objc_getClass, objc_getProtocol,
    objc_setAssociatedObject, object_getClass, sel_getName, sel_registerName, IOObjectRetain, ObjCSync, StrongObj,
    WeakObj, CC_SHA256, CC_SHA256_DIGEST_LENGTH, NS_UTF8_STRING_ENCODING, OBJC_ASSOCIATION_RETAIN_NONATOMIC,
};
use crate::oslog::progname;

static ACCELERATOR_PORT: AtomicU32 = AtomicU32::new(0);
static ACCELERATOR_SERVICE: OnceLock<Mutex<StrongObj>> = OnceLock::new();
static DEVICE_WRAPPER: OnceLock<Mutex<Option<WeakObj>>> = OnceLock::new();

static PRIORITY_KEY: u8 = 0;
static BG_PRIORITY_KEY: u8 = 0;
static USER_DICT_KEY: u8 = 0;
static BITCODE_HASH_KEY: u8 = 0;

unsafe extern "C" fn set_accelerator_service(_this: *mut AnyObject, _cmd: Sel, service: *mut AnyObject) {
    let mut g = ACCELERATOR_SERVICE
        .get_or_init(|| Mutex::new(StrongObj::null()))
        .lock()
        .unwrap();
    *g = StrongObj::retain(service);
}

unsafe extern "C" fn accelerator_port(_this: *mut AnyObject, _cmd: Sel) -> u32 {
    ACCELERATOR_PORT.load(Ordering::Relaxed)
}

unsafe extern "C" fn set_device_wrapper(_this: *mut AnyObject, _cmd: Sel, wrapper: *mut AnyObject) {
    let mut g = DEVICE_WRAPPER.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if let Some(w) = g.as_mut() {
        w.store(wrapper);
    } else {
        *g = Some(WeakObj::new(wrapper));
    }
}

unsafe extern "C" fn device_wrapper(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let w = DEVICE_WRAPPER
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap()
        .as_ref()
        .map(|wk| wk.load_strong())
        .unwrap_or_else(StrongObj::null);
    if !w.is_null() {
        w.to_autoreleased()
    } else {
        this
    }
}

unsafe extern "C" fn is_built_in(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::YES
}
unsafe extern "C" fn ret_no(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::NO
}
unsafe extern "C" fn ret_zero(_this: *mut AnyObject, _cmd: Sel) -> u64 {
    0
}
unsafe extern "C" fn ret_one(_this: *mut AnyObject, _cmd: Sel) -> u32 {
    1
}
unsafe extern "C" fn nothing(_this: *mut AnyObject, _cmd: Sel) {}
unsafe extern "C" fn nothing_with(_this: *mut AnyObject, _cmd: Sel, _arg: u64) {}
unsafe extern "C" fn amplification_count(_this: *mut AnyObject, _cmd: Sel, count: usize) -> Bool {
    Bool::new(count == 1)
}
unsafe extern "C" fn cmd_buf_args_size(_this: *mut AnyObject, _cmd: Sel) -> u64 {
    48
}
unsafe extern "C" fn working_set_size(_this: *mut AnyObject, _cmd: Sel) -> u64 {
    let info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
    let phys: u64 = msg_send![info, physicalMemory];
    phys / 3 * 2
}
unsafe extern "C" fn gpu_core_count(_this: *mut AnyObject, _cmd: Sel) -> usize {
    4
}
unsafe extern "C" fn stub(_this: *mut AnyObject, _cmd: Sel) -> u64 {
    0
}

unsafe fn reference_class(cls: *const AnyClass) -> *const AnyClass {
    const CLASSES: &[(&[u8], Option<&CStr>)] = &[
        (b"XcmBuffer", Some(c"IOGPUMetalBuffer")),
        (b"XcmTexture", Some(c"IOGPUMetalTexture")),
        (b"XcmQueue", Some(c"IOGPUMetalCommandQueue")),
        (b"XcmCommandBuffer", Some(c"IOGPUMetalCommandBuffer")),
        (b"XcmComputeEncoder", Some(c"IOGPUMetalComputeCommandEncoder")),
        (b"XcmRenderEncoder", Some(c"IOGPUMetalRenderCommandEncoder")),
        (b"XcmBlitEncoder", Some(c"IOGPUMetalBlitCommandEncoder")),
        (b"XcmFence", Some(c"IOGPUMetalFence")),
        (b"XcmEvent", Some(c"IOGPUMetalEvent")),
        (b"XcmSharedEvent", Some(c"IOGPUMetalSharedEvent")),
        (b"XcmHeap", Some(c"IOGPUMetalHeap")),
        (b"XcmLibrary", Some(c"_MTLLibrary")),
        // `_MTLFunctionInternal` is Metal's concrete subclass of `_MTLFunction` carrying reflection SPI selectors
        // (`returnType`, `arguments`, `functionInputs`, `precompiledOutput`, `bitCodeOffset`) called by CoreImage's
        // `CIKernelReflection::reflect` (Contacts / PortraitFilters).
        (b"XcmFunction", Some(c"_MTLFunctionInternal")),
        (b"XcmArgumentEncoder", Some(c"_MTLArgumentEncoder")),
        (b"XcmComputePipeline", Some(c"_MTLComputePipelineState")),
        (b"XcmRenderPipeline", Some(c"_MTLRenderPipelineState")),
        (b"XcmObject", None),
    ];
    let mut c = cls;
    while !c.is_null() {
        let cname = CStr::from_ptr(class_getName(c)).to_bytes();
        for &(frontend, iogpu) in CLASSES {
            if cname == frontend {
                return match iogpu {
                    Some(name) => objc_getClass(name.as_ptr()),
                    None => ptr::null(),
                };
            }
        }
        c = class_getSuperclass(c);
    }
    objc_getClass(c"IOGPUMetalDevice".as_ptr())
}

unsafe extern "C" fn resolve_stub(cls: *mut AnyObject, _cmd: Sel, selector: Sel) -> Bool {
    let cls_ptr = cls as *const AnyClass;
    let ref_cls = reference_class(cls_ptr);
    let method = if ref_cls.is_null() {
        ptr::null()
    } else {
        class_getInstanceMethod(ref_cls, selector)
    };
    if method.is_null() {
        return Bool::NO;
    }
    let cname = CStr::from_ptr(class_getName(cls_ptr)).to_string_lossy();
    let sname = CStr::from_ptr(sel_getName(selector)).to_string_lossy();
    eprintln!("XnuCpuMetal: {}: stubbed {cname} {sname}", progname());
    Bool::new(class_addMethod(
        cls as *mut AnyClass,
        selector,
        stub as *const c_void,
        method_getTypeEncoding(method),
    ))
}

unsafe fn priority_of(queue: *mut AnyObject, key: *const u8, initial: usize) -> usize {
    let v = objc_getAssociatedObject(queue, key as *const c_void);
    if v.is_null() {
        initial
    } else {
        msg_send![v, unsignedIntegerValue]
    }
}

unsafe extern "C" fn get_gpu_priority(this: *mut AnyObject, _cmd: Sel) -> usize {
    priority_of(this, &PRIORITY_KEY, 1)
}
unsafe extern "C" fn get_bg_gpu_priority(this: *mut AnyObject, _cmd: Sel) -> usize {
    priority_of(this, &BG_PRIORITY_KEY, 2)
}
unsafe fn set_priorities(this: *mut AnyObject, priority: usize, background: usize) {
    let p_num: *mut AnyObject = msg_send![class!(NSNumber), numberWithUnsignedInteger: priority];
    let b_num: *mut AnyObject = msg_send![class!(NSNumber), numberWithUnsignedInteger: background];
    objc_setAssociatedObject(
        this,
        &PRIORITY_KEY as *const u8 as *const c_void,
        p_num,
        OBJC_ASSOCIATION_RETAIN_NONATOMIC,
    );
    objc_setAssociatedObject(
        this,
        &BG_PRIORITY_KEY as *const u8 as *const c_void,
        b_num,
        OBJC_ASSOCIATION_RETAIN_NONATOMIC,
    );
}
unsafe extern "C" fn set_gpu_priority(this: *mut AnyObject, _cmd: Sel, priority: usize) -> Bool {
    set_priorities(
        this,
        priority,
        get_bg_gpu_priority(this, sel!(getBackgroundGPUPriority)),
    );
    Bool::YES
}
unsafe extern "C" fn set_gpu_priority_offset(this: *mut AnyObject, cmd: Sel, priority: usize, _offset: usize) -> Bool {
    set_gpu_priority(this, cmd, priority)
}
unsafe extern "C" fn set_both_gpu_priorities(
    this: *mut AnyObject,
    _cmd: Sel,
    priority: usize,
    background: usize,
) -> Bool {
    set_priorities(this, priority, background);
    Bool::YES
}

unsafe extern "C" fn user_dictionary(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let _lock = ObjCSync::lock(this);
    let mut d = objc_getAssociatedObject(this, &USER_DICT_KEY as *const u8 as *const c_void);
    if d.is_null() {
        d = msg_send![class!(NSMutableDictionary), dictionary];
        objc_setAssociatedObject(
            this,
            &USER_DICT_KEY as *const u8 as *const c_void,
            d,
            OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
    }
    StrongObj::retain(d).to_autoreleased()
}

unsafe extern "C" fn bit_code_hash(this: *mut AnyObject, _cmd: Sel) -> *const c_void {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let _lock = ObjCSync::lock(this);
    let mut hash = objc_getAssociatedObject(this, &BITCODE_HASH_KEY as *const u8 as *const c_void);
    if hash.is_null() {
        let key = ns_string("name");
        let nm_obj: *mut AnyObject = msg_send![this, valueForKey: key.as_ptr()];
        let nm = ns_utf8(nm_obj).unwrap_or_else(|| "(null)".to_string());
        let id = SERIAL.fetch_add(1, Ordering::Relaxed) + 1;
        let text = ns_string(&format!("{nm}#{id}"));
        let bytes_data: *mut AnyObject = msg_send![text.as_ptr(), dataUsingEncoding: NS_UTF8_STRING_ENCODING];
        let src: *const c_void = msg_send![bytes_data, bytes];
        let src_len: usize = msg_send![bytes_data, length];
        let digest: *mut AnyObject = msg_send![class!(NSMutableData), dataWithLength: CC_SHA256_DIGEST_LENGTH];
        let dst: *mut u8 = msg_send![digest, mutableBytes];
        CC_SHA256(src, src_len as u32, dst);
        hash = digest;
        objc_setAssociatedObject(
            this,
            &BITCODE_HASH_KEY as *const u8 as *const c_void,
            hash,
            OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
    }
    msg_send![hash, bytes]
}

struct MethodSpec {
    name: &'static CStr,
    imp: *const c_void,
    types: &'static CStr,
    override_existing: bool,
}

unsafe fn add_methods(cls: *mut AnyClass, methods: &[MethodSpec]) {
    for m in methods {
        let sel = sel_registerName(m.name.as_ptr());
        let responds: Bool = msg_send![cls as *const AnyObject, instancesRespondToSelector: sel];
        if m.override_existing || !responds.as_bool() {
            class_addMethod(cls, sel, m.imp, m.types.as_ptr());
        }
    }
}

pub unsafe fn install(device: *mut AnyObject, port: u32) {
    if port != 0 {
        IOObjectRetain(port);
    }
    ACCELERATOR_PORT.store(port, Ordering::Relaxed);

    let device_methods = [
        MethodSpec {
            name: c"_setAcceleratorService:",
            imp: set_accelerator_service as *const c_void,
            types: c"v24@0:8@16",
            override_existing: false,
        },
        MethodSpec {
            name: c"acceleratorPort",
            imp: accelerator_port as *const c_void,
            types: c"I16@0:8",
            override_existing: true,
        },
        MethodSpec {
            name: c"_setDeviceWrapper:",
            imp: set_device_wrapper as *const c_void,
            types: c"v24@0:8@16",
            override_existing: true,
        },
        MethodSpec {
            name: c"_deviceWrapper",
            imp: device_wrapper as *const c_void,
            types: c"@16@0:8",
            override_existing: true,
        },
        MethodSpec {
            name: c"isBuiltIn",
            imp: is_built_in as *const c_void,
            types: c"B16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"supportPriorityBand",
            imp: ret_no as *const c_void,
            types: c"B16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"supportsBackgroundAppRole",
            imp: ret_no as *const c_void,
            types: c"B16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"isSlotted",
            imp: ret_no as *const c_void,
            types: c"B16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"supportsResourceDetachBacking",
            imp: ret_no as *const c_void,
            types: c"B16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"supportsVertexAmplification",
            imp: ret_no as *const c_void,
            types: c"B16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"supportsVertexAmplificationCount:",
            imp: amplification_count as *const c_void,
            types: c"B24@0:8Q16",
            override_existing: false,
        },
        MethodSpec {
            name: c"maxTransferRate",
            imp: ret_zero as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"location",
            imp: ret_zero as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"locationNumber",
            imp: ret_zero as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"peerGroupID",
            imp: ret_zero as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"peerIndex",
            imp: ret_zero as *const c_void,
            types: c"I16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"peerCount",
            imp: ret_one as *const c_void,
            types: c"I16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"dedicatedMemorySize",
            imp: ret_zero as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"hwResourcePoolCount",
            imp: ret_zero as *const c_void,
            types: c"I16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"cmdBufArgsSize",
            imp: cmd_buf_args_size as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"kickCleanupQueue",
            imp: nothing as *const c_void,
            types: c"v16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"updateGPUSelectionProperties",
            imp: nothing as *const c_void,
            types: c"v16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"updateResourcePoolPurgeability",
            imp: nothing as *const c_void,
            types: c"v16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"periodicUpdateResourcePoolPurgeability",
            imp: nothing as *const c_void,
            types: c"v16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"cancelPeriodicUpdateResourcePoolPurgeability",
            imp: nothing as *const c_void,
            types: c"v16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"recommendedMaxWorkingSetSize",
            imp: working_set_size as *const c_void,
            types: c"Q16@0:8",
            override_existing: true,
        },
        MethodSpec {
            name: c"sharedMemorySize",
            imp: working_set_size as *const c_void,
            types: c"Q16@0:8",
            override_existing: true,
        },
        MethodSpec {
            name: c"currentAllocatedSize",
            imp: ret_zero as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"gpuCoreCount",
            imp: gpu_core_count as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"featureProfile",
            imp: ret_zero as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"compilerPropagatesThreadPriority:",
            imp: nothing_with as *const c_void,
            types: c"v20@0:8B16",
            override_existing: false,
        },
    ];
    let cls = object_getClass(device) as *mut AnyClass;
    add_methods(cls, &device_methods);
    let meta = object_getClass(cls as *const AnyObject) as *mut AnyClass;
    class_addMethod(
        meta,
        sel!(resolveInstanceMethod:),
        resolve_stub as *const c_void,
        c"B24@0:8:16".as_ptr(),
    );

    let queue_methods = [
        MethodSpec {
            name: c"getGPUPriority",
            imp: get_gpu_priority as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"getBackgroundGPUPriority",
            imp: get_bg_gpu_priority as *const c_void,
            types: c"Q16@0:8",
            override_existing: false,
        },
        MethodSpec {
            name: c"setGPUPriority:",
            imp: set_gpu_priority as *const c_void,
            types: c"B24@0:8Q16",
            override_existing: false,
        },
        MethodSpec {
            name: c"setGPUPriority:offset:",
            imp: set_gpu_priority_offset as *const c_void,
            types: c"B32@0:8Q16Q24",
            override_existing: false,
        },
        MethodSpec {
            name: c"_setGPUPriority:backgroundPriority:",
            imp: set_both_gpu_priorities as *const c_void,
            types: c"B32@0:8Q16Q24",
            override_existing: false,
        },
        MethodSpec {
            name: c"setCompletionQueue:",
            imp: nothing_with as *const c_void,
            types: c"v24@0:8@16",
            override_existing: false,
        },
        MethodSpec {
            name: c"setSubmissionQueue:",
            imp: nothing_with as *const c_void,
            types: c"v24@0:8@16",
            override_existing: false,
        },
    ];
    let q = objc_getClass(c"XcmQueue".as_ptr()) as *mut AnyClass;
    if !q.is_null() {
        add_methods(q, &queue_methods);
    }

    let res_methods = [
        MethodSpec {
            name: c"setResponsibleProcess:",
            imp: nothing_with as *const c_void,
            types: c"v20@0:8i16",
            override_existing: false,
        },
        MethodSpec {
            name: c"makeAliasable",
            imp: nothing as *const c_void,
            types: c"v16@0:8",
            override_existing: false,
        },
    ];
    for name in [c"XcmBuffer", c"XcmTexture"] {
        let r = objc_getClass(name.as_ptr()) as *mut AnyClass;
        if !r.is_null() {
            add_methods(r, &res_methods);
        }
    }

    let cb_methods = [MethodSpec {
        name: c"userDictionary",
        imp: user_dictionary as *const c_void,
        types: c"@16@0:8",
        override_existing: true,
    }];
    let fn_methods = [MethodSpec {
        name: c"bitCodeHash",
        imp: bit_code_hash as *const c_void,
        types: c"^v16@0:8",
        override_existing: false,
    }];
    let fn_cls = objc_getClass(c"XcmFunction".as_ptr()) as *mut AnyClass;
    if !fn_cls.is_null() {
        add_methods(fn_cls, &fn_methods);
    }
    let cb_cls = objc_getClass(c"XcmCommandBuffer".as_ptr()) as *mut AnyClass;
    if !cb_cls.is_null() {
        add_methods(cb_cls, &cb_methods);
    }

    const CONFORMANCES: &[(&CStr, &CStr)] = &[
        (c"XcmBuffer", c"MTLBuffer"),
        (c"XcmTexture", c"MTLTexture"),
        (c"XcmLibrary", c"MTLLibrary"),
        (c"XcmFunction", c"MTLFunction"),
        (c"XcmArgumentEncoder", c"MTLArgumentEncoder"),
        (c"XcmComputePipeline", c"MTLComputePipelineState"),
        (c"XcmRenderPipeline", c"MTLRenderPipelineState"),
        (c"XcmSampler", c"MTLSamplerState"),
        (c"XcmDepthStencil", c"MTLDepthStencilState"),
        (c"XcmEvent", c"MTLEvent"),
        (c"XcmSharedEvent", c"MTLEvent"),
        (c"XcmSharedEvent", c"MTLSharedEvent"),
        (c"XcmFence", c"MTLFence"),
        (c"XcmHeap", c"MTLHeap"),
        (c"XcmQueue", c"MTLCommandQueue"),
        (c"XcmCommandBuffer", c"MTLCommandBuffer"),
        (c"XcmComputeEncoder", c"MTLComputeCommandEncoder"),
        (c"XcmRenderEncoder", c"MTLRenderCommandEncoder"),
        (c"XcmBlitEncoder", c"MTLBlitCommandEncoder"),
    ];
    for &(frontend_name, proto_name) in CONFORMANCES {
        let frontend = objc_getClass(frontend_name.as_ptr()) as *mut AnyClass;
        let proto = objc_getProtocol(proto_name.as_ptr());
        if !frontend.is_null() && !proto.is_null() {
            class_addProtocol(frontend, proto);
        }
    }

    let obj_cls = objc_getClass(c"XcmObject".as_ptr()) as *mut AnyClass;
    if !obj_cls.is_null() {
        let obj_meta = object_getClass(obj_cls as *const AnyObject) as *mut AnyClass;
        class_addMethod(
            obj_meta,
            sel!(resolveInstanceMethod:),
            resolve_stub as *const c_void,
            c"B24@0:8:16".as_ptr(),
        );
    }
    let _ = ptr::null::<c_char>();
}
