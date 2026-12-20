// SPDX-License-Identifier: GPL-2.0-or-later
//! `XcmObject` base class (`label`, `setLabel:`, `globalTraceObjectID`) and optional window-label tracing.
use std::collections::HashSet;
use std::ffi::{c_void, CStr};
use std::ptr;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{class, msg_send};

use crate::mtl_types::{
    add_method, add_state_ivar, ns_copy, ns_string, ns_utf8, objc_allocateClassPair, objc_registerClassPair,
    objc_release, object_getClassName, record_ivar_offset, state_slot_ptr, super_dealloc, CFRelease,
    IOSurfaceCopyAllValues, IOSurfaceGetAllocSize, IOSurfaceGetID, NSRange, StrongObj, NS_NOT_FOUND,
};
use crate::oslog::{os_log_error, window_label_trace_on};
use crate::texture::{xcm_texture_class, xcm_texture_state};

static XCM_OBJECT_CLASS: OnceLock<usize> = OnceLock::new();
static LABEL_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

static WINDOW_SURFACES: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();

pub fn window_surfaces() -> &'static Mutex<HashSet<u32>> {
    WINDOW_SURFACES.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn xcm_object_class() -> *const AnyClass {
    *XCM_OBJECT_CLASS.get_or_init(|| register_xcm_object() as usize) as *const AnyClass
}

unsafe extern "C" fn xcm_object_dealloc(this: *mut AnyObject, _cmd: Sel) {
    let slot = state_slot_ptr(this, &LABEL_IVAR_OFF);
    let old = *slot as *mut AnyObject;
    *slot = ptr::null_mut();
    if !old.is_null() {
        objc_release(old);
    }
    super_dealloc(this, class!(NSObject));
}

unsafe extern "C" fn xcm_object_global_trace_id(_this: *mut AnyObject, _cmd: Sel) -> u64 {
    0
}

unsafe extern "C" fn xcm_object_label(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let slot = state_slot_ptr(this, &LABEL_IVAR_OFF);
    let ptr = *slot as *mut AnyObject;
    StrongObj::retain(ptr).to_autoreleased()
}

unsafe extern "C" fn xcm_object_set_label(this: *mut AnyObject, _cmd: Sel, label: *mut AnyObject) {
    let copied = ns_copy(label);
    let slot = state_slot_ptr(this, &LABEL_IVAR_OFF);
    let old = *slot as *mut AnyObject;
    let new_ptr = copied.into_raw_owned();
    *slot = new_ptr as *mut c_void;
    if !old.is_null() {
        objc_release(old);
    }
    xcm_trace_label(this, new_ptr);
}

fn register_xcm_object() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(class!(NSObject), c"XcmObject".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmObject");
        add_state_ivar(cls, c"_xcm_label");
        add_method(cls, c"dealloc", xcm_object_dealloc as *const c_void, c"v16@0:8");
        add_method(
            cls,
            c"globalTraceObjectID",
            xcm_object_global_trace_id as *const c_void,
            c"Q16@0:8",
        );
        add_method(cls, c"label", xcm_object_label as *const c_void, c"@16@0:8");
        add_method(cls, c"setLabel:", xcm_object_set_label as *const c_void, c"v24@0:8@16");
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_label", &LABEL_IVAR_OFF);
        cls as *const AnyClass
    }
}

pub unsafe fn xcm_trace_label(object: *mut AnyObject, label: *mut AnyObject) {
    static OTHERS: AtomicU32 = AtomicU32::new(0);
    static ONCE_SET: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
    static SEEN_SURF: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();

    if label.is_null() || !window_label_trace_on() {
        return;
    }
    let needle = ns_string("wid = ");
    let range: NSRange = msg_send![label, rangeOfString: needle.as_ptr()];
    let is_window = range.location != NS_NOT_FOUND;

    let mut sid = 0u32;
    let mut w = 0usize;
    let mut h = 0usize;
    let mut fmt = 0usize;
    let mut iosurface = ptr::null_mut();

    if crate::mtl_types::is_kind_of_class(object, xcm_texture_class()) {
        if let Some(st) = xcm_texture_state(object) {
            if !st.iosurface.is_null() {
                sid = IOSurfaceGetID(st.iosurface);
                iosurface = st.iosurface;
            }
            w = st.width;
            h = st.height;
            fmt = st.pixel_format;
        }
    }
    if !is_window && sid == 0 {
        return;
    }

    let label_hash: usize = msg_send![label, hash];
    let key = ((sid as u64) << 32) ^ (label_hash as u64);
    {
        let mut guard = ONCE_SET.get_or_init(|| Mutex::new(HashSet::new())).lock().unwrap();
        if !guard.insert(key) || OTHERS.fetch_add(1, Ordering::Relaxed) >= 3000 {
            return;
        }
    }

    let cls_name = CStr::from_ptr(object_getClassName(object))
        .to_string_lossy()
        .into_owned();
    let label_str = ns_utf8(label).unwrap_or_default();
    os_log_error(&format!(
        "XCM WLABEL {cls_name} {object:p} iosurface=0x{sid:x} {w}x{h} fmt={fmt} label={label_str}"
    ));

    if sid != 0
        && (label_str == "com.apple.coreanimation.surface" || label_str == "com.apple.coreanimation.iosurface")
        && w >= 64
        && h >= 64
    {
        window_surfaces().lock().unwrap().insert(sid);
    }

    if sid != 0 && !iosurface.is_null() && label_str.starts_with("com.apple.coreanimation") {
        {
            let mut seen = SEEN_SURF.get_or_init(|| Mutex::new(HashSet::new())).lock().unwrap();
            if seen.len() >= 64 || !seen.insert(sid) {
                return;
            }
        }
        let values = IOSurfaceCopyAllValues(iosurface);
        let desc = if !values.is_null() {
            let d: *mut AnyObject = msg_send![values as *mut AnyObject, description];
            let s = ns_utf8(d).unwrap_or_else(|| "(none)".to_string());
            CFRelease(values);
            s
        } else {
            "(none)".to_string()
        };
        let mut flat: String = desc.split(['\n', '\r']).collect::<Vec<_>>().join(" ");
        if flat.len() > 900 {
            flat.truncate(900);
        }
        let alloc_sz = IOSurfaceGetAllocSize(iosurface);
        os_log_error(&format!(
            "XCM WSURF iosurface=0x{sid:x} {w}x{h} alloc={alloc_sz} values={flat}"
        ));
    }
}
