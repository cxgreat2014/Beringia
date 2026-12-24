// SPDX-License-Identifier: GPL-2.0-or-later
//! `XcmFunction` and `XcmLibrary` (function lookup, constant specialization, missing-function caching,
//! and CoreImage dynamic-library metallib parsing).
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_void, CString};
use std::ptr;
use std::sync::atomic::AtomicIsize;
use std::sync::{Mutex, OnceLock};

use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{class, msg_send, sel};

use crate::m2v::{
    xm2v_function_new_argument_encoder, xm2v_function_release, xm2v_function_type, xm2v_library_extern_function_count,
    xm2v_library_extern_function_name_at, xm2v_library_function_count, xm2v_library_function_name_at,
    xm2v_library_new_extern_function, xm2v_library_new_function, xm2v_library_new_function_specialized,
    xm2v_library_new_function_with_descriptor, xm2v_library_release, Xm2vConstant, Xm2vFunction, Xm2vLibrary,
};
use crate::metallib::{
    constant_bytes, extract_function_bitcode, fnv1a_data_key, for_each_metallib_entry, is_ci_kernel_function,
};
use crate::mtl_types::{
    add_method, add_state_ivar, alloc_init_with_state, get_state, get_state_mut, ns_copy, ns_string, ns_string_cstr,
    ns_utf8, objc_allocateClassPair, objc_registerClassPair, record_ivar_offset, responds_to, super_dealloc,
    take_state, write_error, xcm_error, MTLLibraryErrorDomain, ObjCSync, OwnedBlock, StrongObj,
    MTL_FUNCTION_TYPE_KERNEL, MTL_LIBRARY_ERROR_FUNCTION_NOT_FOUND, MTL_LIBRARY_ERROR_INTERNAL,
    MTL_LIBRARY_TYPE_EXECUTABLE,
};
use crate::object::xcm_object_class;
use crate::oslog::{last_m2v_error, trace_on};
use crate::pipeline::new_xcm_argument_encoder;

// ---- XcmFunction ----

pub struct FunctionState {
    pub handle: *mut Xm2vFunction,
    pub device: StrongObj,
    pub library: StrongObj,
    pub name: StrongObj,
    pub source_name: StrongObj,
    pub function_type: usize,
    pub constant_values: StrongObj,
}

static XCM_FUNCTION_CLASS: OnceLock<usize> = OnceLock::new();
static FUNCTION_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_function_class() -> *const AnyClass {
    *XCM_FUNCTION_CLASS.get_or_init(|| register_xcm_function() as usize) as *const AnyClass
}

pub unsafe fn xcm_function_state(obj: *mut AnyObject) -> Option<&'static FunctionState> {
    get_state::<FunctionState>(obj, &FUNCTION_IVAR_OFF)
}

pub unsafe fn xcm_function_state_mut(obj: *mut AnyObject) -> Option<&'static mut FunctionState> {
    get_state_mut::<FunctionState>(obj, &FUNCTION_IVAR_OFF)
}

pub unsafe fn new_xcm_function(
    handle: *mut Xm2vFunction,
    device: *mut AnyObject,
    library: *mut AnyObject,
    name: *mut AnyObject,
    fallback_type: usize,
) -> StrongObj {
    let function_type = if !handle.is_null() {
        xm2v_function_type(handle) as usize
    } else {
        fallback_type
    };
    let state = FunctionState {
        handle,
        device: StrongObj::retain(device),
        library: StrongObj::retain(library),
        name: ns_copy(name),
        source_name: ns_copy(name),
        function_type,
        constant_values: StrongObj::null(),
    };
    alloc_init_with_state(xcm_function_class(), &FUNCTION_IVAR_OFF, state)
}

pub unsafe fn extract_xcm_function_bitcode(fn_obj: *mut AnyObject) -> Option<Vec<u8>> {
    let st = xcm_function_state(fn_obj)?;
    let lib_st = xcm_library_state(st.library.as_ptr())?;
    if lib_st.metallib_data.is_null() {
        return None;
    }
    let bytes_ptr: *const u8 = msg_send![lib_st.metallib_data.as_ptr(), bytes];
    let len: usize = msg_send![lib_st.metallib_data.as_ptr(), length];
    if bytes_ptr.is_null() || len < 88 {
        return None;
    }
    let wanted_obj = if !st.source_name.is_null() {
        st.source_name.as_ptr()
    } else {
        st.name.as_ptr()
    };
    let wanted = ns_utf8(wanted_obj)?;
    let data = std::slice::from_raw_parts(bytes_ptr, len);
    extract_function_bitcode(data, &wanted).map(|s| s.to_vec())
}

unsafe extern "C" fn fn_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<FunctionState>(this, &FUNCTION_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_function_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn fn_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_function_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn fn_name(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_function_state(this)
        .map(|st| st.name.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn fn_type(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_function_state(this).map(|st| st.function_type).unwrap_or(0)
}
unsafe extern "C" fn fn_empty_array(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    msg_send![class!(NSArray), array]
}
unsafe extern "C" fn fn_empty_dict(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    msg_send![class!(NSDictionary), dictionary]
}
unsafe extern "C" fn fn_null(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    ptr::null_mut()
}
unsafe extern "C" fn fn_new_arg_encoder(this: *mut AnyObject, _cmd: Sel, buffer_index: usize) -> *mut AnyObject {
    let Some(st) = xcm_function_state(this) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() {
        return ptr::null_mut();
    }
    let enc = xm2v_function_new_argument_encoder(st.handle, buffer_index as u32);
    if enc.is_null() {
        if trace_on() {
            let name = ns_utf8(st.name.as_ptr()).unwrap_or_else(|| "?".to_string());
            eprintln!(
                "XCM newArgumentEncoderWithBufferIndex:{buffer_index} ({name}) FAILED: {}",
                last_m2v_error()
            );
        }
        return ptr::null_mut();
    }
    new_xcm_argument_encoder(enc, st.device.as_ptr()).into_raw_owned()
}
unsafe extern "C" fn fn_new_arg_encoder_refl(
    this: *mut AnyObject,
    cmd: Sel,
    buffer_index: usize,
    reflection: *mut *mut AnyObject,
) -> *mut AnyObject {
    write_error(reflection, ptr::null_mut());
    fn_new_arg_encoder(this, cmd, buffer_index)
}

fn register_xcm_function() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmFunction".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmFunction");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", fn_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", fn_device as *const c_void, c"@16@0:8");
        add_method(cls, c"name", fn_name as *const c_void, c"@16@0:8");
        add_method(cls, c"functionType", fn_type as *const c_void, c"Q16@0:8");
        add_method(cls, c"vertexAttributes", fn_empty_array as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"stageInputAttributes",
            fn_empty_array as *const c_void,
            c"@16@0:8",
        );
        add_method(
            cls,
            c"functionConstantsDictionary",
            fn_empty_dict as *const c_void,
            c"@16@0:8",
        );
        add_method(cls, c"returnType", fn_null as *const c_void, c"@16@0:8");
        add_method(cls, c"arguments", fn_null as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"newArgumentEncoderWithBufferIndex:",
            fn_new_arg_encoder as *const c_void,
            c"@24@0:8Q16",
        );
        add_method(
            cls,
            c"newArgumentEncoderWithBufferIndex:reflection:",
            fn_new_arg_encoder_refl as *const c_void,
            c"@32@0:8Q16^@24",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &FUNCTION_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ---- Function Constants Extraction ----

pub struct ExtractedConstants {
    pub constants: Vec<Xm2vConstant>,
    _names: Vec<CString>,
    _bytes: Vec<Vec<u8>>,
}

pub unsafe fn extract_constants(constant_values: *mut AnyObject) -> ExtractedConstants {
    let mut constants = Vec::new();
    let mut names: Vec<CString> = Vec::new();
    let mut bytes_vec: Vec<Vec<u8>> = Vec::new();
    if constant_values.is_null() {
        return ExtractedConstants {
            constants,
            _names: names,
            _bytes: bytes_vec,
        };
    }
    let snap = ns_copy(constant_values);
    let indexed_sel = sel!(newIndexedConstantArray);
    let named_sel = sel!(newNamedConstantArray);
    let indexed = if responds_to(snap.as_ptr(), indexed_sel) {
        let p: *mut AnyObject = msg_send![snap.as_ptr(), newIndexedConstantArray];
        StrongObj::from_owned(p)
    } else {
        StrongObj::null()
    };
    let named = if responds_to(snap.as_ptr(), named_sel) {
        let p: *mut AnyObject = msg_send![snap.as_ptr(), newNamedConstantArray];
        StrongObj::from_owned(p)
    } else {
        StrongObj::null()
    };

    // Collect raw payloads first so Vec reallocations never invalidate pointers into _names/_bytes.
    struct RawConst {
        data_type: u64,
        index: u32,
        name_idx: Option<usize>,
        bytes_idx: usize,
    }
    let mut raw = Vec::new();

    for (grp, arr) in [(0, &indexed), (1, &named)] {
        if arr.is_null() {
            continue;
        }
        let count: usize = msg_send![arr.as_ptr(), count];
        for i in 0..count {
            let v: *mut AnyObject = msg_send![arr.as_ptr(), objectAtIndex: i];
            if v.is_null() {
                continue;
            }
            let dt: usize = msg_send![v, dataType];
            let sz = constant_bytes(dt as u64);
            let ptr: *mut c_void = msg_send![v, data];
            if sz == 0 || ptr.is_null() {
                continue;
            }
            let b = std::slice::from_raw_parts(ptr as *const u8, sz as usize).to_vec();
            let bytes_idx = bytes_vec.len();
            bytes_vec.push(b);
            if grp == 0 {
                let idx: usize = msg_send![v, index];
                raw.push(RawConst {
                    data_type: dt as u64,
                    index: idx as u32,
                    name_idx: None,
                    bytes_idx,
                });
            } else {
                let nm_obj: *mut AnyObject = msg_send![v, name];
                let nm = ns_utf8(nm_obj).unwrap_or_default();
                let cstr = CString::new(nm.replace('\0', "")).unwrap_or_default();
                let name_idx = names.len();
                names.push(cstr);
                raw.push(RawConst {
                    data_type: dt as u64,
                    index: 0,
                    name_idx: Some(name_idx),
                    bytes_idx,
                });
            }
        }
    }

    for r in raw {
        constants.push(Xm2vConstant {
            data_type: r.data_type,
            index: r.index,
            name: r.name_idx.map(|i| names[i].as_ptr()).unwrap_or(ptr::null()),
            bytes: bytes_vec[r.bytes_idx].as_ptr() as *const c_void,
            length: bytes_vec[r.bytes_idx].len(),
        });
    }

    ExtractedConstants {
        constants,
        _names: names,
        _bytes: bytes_vec,
    }
}

// ---- XcmLibrary ----

static MISSING_BY_DATA: OnceLock<Mutex<HashMap<String, HashSet<String>>>> = OnceLock::new();

fn missing_by_data() -> &'static Mutex<HashMap<String, HashSet<String>>> {
    MISSING_BY_DATA.get_or_init(|| Mutex::new(HashMap::new()))
}

pub struct LibraryState {
    pub handle: *mut Xm2vLibrary,
    pub device: StrongObj,
    pub metallib_data: StrongObj,
    pub function_names_cache: StrongObj,
    pub extern_function_names_cache: StrongObj,
    pub missing_functions: HashSet<String>,
    pub data_key: String,
    pub data_key_done: bool,
}

static XCM_LIBRARY_CLASS: OnceLock<usize> = OnceLock::new();
static LIBRARY_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_library_class() -> *const AnyClass {
    *XCM_LIBRARY_CLASS.get_or_init(|| register_xcm_library() as usize) as *const AnyClass
}

pub unsafe fn xcm_library_state(obj: *mut AnyObject) -> Option<&'static LibraryState> {
    get_state::<LibraryState>(obj, &LIBRARY_IVAR_OFF)
}

pub unsafe fn xcm_library_state_mut(obj: *mut AnyObject) -> Option<&'static mut LibraryState> {
    get_state_mut::<LibraryState>(obj, &LIBRARY_IVAR_OFF)
}

pub unsafe fn new_xcm_library(handle: *mut Xm2vLibrary, device: *mut AnyObject, data: *mut AnyObject) -> StrongObj {
    let state = LibraryState {
        handle,
        device: StrongObj::retain(device),
        metallib_data: StrongObj::retain(data),
        function_names_cache: StrongObj::null(),
        extern_function_names_cache: StrongObj::null(),
        missing_functions: HashSet::new(),
        data_key: String::new(),
        data_key_done: false,
    };
    alloc_init_with_state(xcm_library_class(), &LIBRARY_IVAR_OFF, state)
}

unsafe fn library_data_slice(st: &LibraryState) -> Option<&[u8]> {
    if st.metallib_data.is_null() {
        return None;
    }
    let ptr: *const u8 = msg_send![st.metallib_data.as_ptr(), bytes];
    let len: usize = msg_send![st.metallib_data.as_ptr(), length];
    if ptr.is_null() || len == 0 {
        None
    } else {
        Some(std::slice::from_raw_parts(ptr, len))
    }
}

unsafe fn library_data_key(this: *mut AnyObject) -> String {
    let _lock = ObjCSync::lock(this);
    let Some(st) = xcm_library_state_mut(this) else {
        return String::new();
    };
    if !st.data_key_done {
        st.data_key_done = true;
        if let Some(bytes) = library_data_slice(st) {
            st.data_key = fnv1a_data_key(bytes);
        }
    }
    st.data_key.clone()
}

unsafe fn library_known_missing(this: *mut AnyObject, name: &str) -> bool {
    {
        let _lock = ObjCSync::lock(this);
        if let Some(st) = xcm_library_state(this) {
            if st.missing_functions.contains(name) {
                return true;
            }
        }
    }
    let key = library_data_key(this);
    if key.is_empty() {
        return false;
    }
    let guard = missing_by_data().lock().unwrap();
    guard.get(&key).is_some_and(|set| set.contains(name))
}

unsafe fn library_remember_missing(this: *mut AnyObject, name: &str) {
    {
        let _lock = ObjCSync::lock(this);
        if let Some(st) = xcm_library_state_mut(this) {
            if st.missing_functions.len() < 4096 {
                st.missing_functions.insert(name.to_string());
            }
        }
    }
    let key = library_data_key(this);
    if key.is_empty() {
        return;
    }
    let mut guard = missing_by_data().lock().unwrap();
    if guard.len() < 1024 || guard.contains_key(&key) {
        let names = guard.entry(key).or_default();
        if names.len() < 4096 {
            names.insert(name.to_string());
        }
    }
}

unsafe fn lookup_ci_kernel_function(this: *mut AnyObject, name_obj: *mut AnyObject, name: &str) -> Option<StrongObj> {
    let st = xcm_library_state(this)?;
    let bytes = library_data_slice(st)?;
    if is_ci_kernel_function(bytes, name) {
        return Some(new_xcm_function(ptr::null_mut(), st.device.as_ptr(), this, name_obj, 4));
    }
    None
}

unsafe extern "C" fn lib_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<LibraryState>(this, &LIBRARY_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_library_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn lib_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_library_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn lib_type(_this: *mut AnyObject, _cmd: Sel) -> usize {
    MTL_LIBRARY_TYPE_EXECUTABLE
}
unsafe extern "C" fn lib_install_name(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    ptr::null_mut()
}
unsafe extern "C" fn lib_function_names(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    {
        let _lock = ObjCSync::lock(this);
        if let Some(st) = xcm_library_state(this) {
            if !st.function_names_cache.is_null() {
                return st.function_names_cache.to_autoreleased();
            }
        }
    }
    let arr: *mut AnyObject = msg_send![class!(NSMutableArray), array];
    let Some(st) = xcm_library_state(this) else {
        return arr;
    };
    if st.handle.is_null() {
        return arr;
    }
    let count = xm2v_library_function_count(st.handle);
    let mut buf = [0u8; 512];
    for i in 0..count {
        let len = xm2v_library_function_name_at(st.handle, i, buf.as_mut_ptr() as *mut c_char, buf.len());
        if len > 0 {
            let s = ns_string_cstr(buf.as_ptr() as *const c_char);
            let _: () = msg_send![arr, addObject: s.as_ptr()];
        }
    }
    let _lock = ObjCSync::lock(this);
    if let Some(stm) = xcm_library_state_mut(this) {
        if stm.function_names_cache.is_null() {
            stm.function_names_cache = ns_copy(arr);
        }
        return stm.function_names_cache.to_autoreleased();
    }
    arr
}
unsafe extern "C" fn lib_extern_function_names(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    {
        let _lock = ObjCSync::lock(this);
        if let Some(st) = xcm_library_state(this) {
            if !st.extern_function_names_cache.is_null() {
                return st.extern_function_names_cache.to_autoreleased();
            }
        }
    }
    let arr: *mut AnyObject = msg_send![class!(NSMutableArray), array];
    let Some(st) = xcm_library_state(this) else {
        return arr;
    };
    if !st.handle.is_null() {
        let count = xm2v_library_extern_function_count(st.handle);
        let mut buf = [0u8; 512];
        for i in 0..count {
            let len = xm2v_library_extern_function_name_at(st.handle, i, buf.as_mut_ptr() as *mut c_char, buf.len());
            if len > 0 {
                let s = ns_string_cstr(buf.as_ptr() as *const c_char);
                let _: () = msg_send![arr, addObject: s.as_ptr()];
            }
        }
    }
    let arr_count: usize = msg_send![arr, count];
    if arr_count == 0 {
        if let Some(bytes) = library_data_slice(st) {
            for_each_metallib_entry(bytes, |entry, ty| {
                if ty == 5 && !entry.is_empty() {
                    let s = ns_string(entry);
                    let _: () = msg_send![arr, addObject: s.as_ptr()];
                }
                true
            });
        }
    }
    if st.handle.is_null() {
        return arr;
    }
    let _lock = ObjCSync::lock(this);
    if let Some(stm) = xcm_library_state_mut(this) {
        if stm.extern_function_names_cache.is_null() {
            stm.extern_function_names_cache = ns_copy(arr);
        }
        return stm.extern_function_names_cache.to_autoreleased();
    }
    arr
}

unsafe extern "C" fn lib_new_function_name(
    this: *mut AnyObject,
    _cmd: Sel,
    function_name: *mut AnyObject,
) -> *mut AnyObject {
    let Some(name_str) = ns_utf8(function_name) else {
        return ptr::null_mut();
    };
    // Note: intentionally do NOT synthesize handle-less CI extern stubs here (`lookup_ci_kernel_function`).
    // CoreImage's `+[CIKernel kernelWithString:fromMetalLibraryData:]` calls `newFunctionWithName:` solely to
    // run `CIKernelReflection::reflect` (`returnType`/`arguments`) and crashes inside `CIKernelReflection::consolidate`
    // if a stub function lacks reflection metadata; returning `nil` lets CoreImage cleanly compile the CIKL fallback
    // while `newFunctionWithDescriptor:error:` still serves handle-less CI bitcode for stitched libraries.
    let Some(st) = xcm_library_state(this) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() || library_known_missing(this, &name_str) {
        return ptr::null_mut();
    }
    let Ok(cname) = CString::new(name_str.clone()) else {
        return ptr::null_mut();
    };
    let fn_h = xm2v_library_new_function(st.handle, cname.as_ptr());
    if fn_h.is_null() {
        library_remember_missing(this, &name_str);
        return ptr::null_mut();
    }
    // `MTLFunctionTypeVisible` (5) functions in CoreImage metallibs (e.g. PortraitFilters) are queried via
    // `newFunctionWithName:` by `CIKernelReflection::reflect` for `returnType`/`arguments`; since XnuCpuMetal
    // does not yet synthesize `_MTLFunctionInternal` reflection metadata for visible functions, returning a
    // reflection-less `XcmFunction` crashes `CIKernelReflection::consolidate`. Returning `nil` lets CoreImage
    // fall back cleanly to compiling the CIKL kernel source (or return NSError), while `newFunctionWithDescriptor:`
    // continues to expose visible/stitched functions.
    if xm2v_function_type(fn_h) == 5 {
        xm2v_function_release(fn_h);
        return ptr::null_mut();
    }
    new_xcm_function(fn_h, st.device.as_ptr(), this, function_name, MTL_FUNCTION_TYPE_KERNEL).into_raw_owned()
}

unsafe extern "C" fn lib_new_extern_function_name(
    this: *mut AnyObject,
    _cmd: Sel,
    function_name: *mut AnyObject,
) -> *mut AnyObject {
    let Some(name_str) = ns_utf8(function_name) else {
        return ptr::null_mut();
    };
    if let Some(ci_fn) = lookup_ci_kernel_function(this, function_name, &name_str) {
        return ci_fn.into_raw_owned();
    }
    let Some(st) = xcm_library_state(this) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() {
        return ptr::null_mut();
    }
    let Ok(cname) = CString::new(name_str) else {
        return ptr::null_mut();
    };
    let fn_h = xm2v_library_new_extern_function(st.handle, cname.as_ptr());
    if fn_h.is_null() {
        return ptr::null_mut();
    }
    new_xcm_function(fn_h, st.device.as_ptr(), this, function_name, 4).into_raw_owned()
}

unsafe extern "C" fn lib_new_function_constants(
    this: *mut AnyObject,
    _cmd: Sel,
    name: *mut AnyObject,
    constant_values: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    let Some(name_str) = ns_utf8(name) else {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_FUNCTION_NOT_FOUND,
                "Nil function name",
            ),
        );
        return ptr::null_mut();
    };
    if let Some(ci_fn) = lookup_ci_kernel_function(this, name, &name_str) {
        write_error(error, ptr::null_mut());
        return ci_fn.into_raw_owned();
    }
    let Some(st) = xcm_library_state(this) else {
        write_error(
            error,
            xcm_error(MTLLibraryErrorDomain, MTL_LIBRARY_ERROR_INTERNAL, "Null library"),
        );
        return ptr::null_mut();
    };
    if st.handle.is_null() {
        write_error(
            error,
            xcm_error(MTLLibraryErrorDomain, MTL_LIBRARY_ERROR_INTERNAL, "Null library"),
        );
        return ptr::null_mut();
    }
    let extracted = extract_constants(constant_values);
    if extracted.constants.is_empty() && library_known_missing(this, &name_str) {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_FUNCTION_NOT_FOUND,
                "Function not found",
            ),
        );
        return ptr::null_mut();
    }
    let Ok(cname) = CString::new(name_str.clone()) else {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_FUNCTION_NOT_FOUND,
                "Function not found",
            ),
        );
        return ptr::null_mut();
    };
    let mut fn_h = if extracted.constants.is_empty() {
        xm2v_library_new_function(st.handle, cname.as_ptr())
    } else {
        xm2v_library_new_function_specialized(
            st.handle,
            cname.as_ptr(),
            extracted.constants.as_ptr(),
            extracted.constants.len() as u32,
        )
    };
    if fn_h.is_null() {
        fn_h = xm2v_library_new_extern_function(st.handle, cname.as_ptr());
    }
    if fn_h.is_null() {
        if extracted.constants.is_empty() {
            library_remember_missing(this, &name_str);
        }
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_FUNCTION_NOT_FOUND,
                "Function not found",
            ),
        );
        return ptr::null_mut();
    }
    write_error(error, ptr::null_mut());
    let out = new_xcm_function(fn_h, st.device.as_ptr(), this, name, MTL_FUNCTION_TYPE_KERNEL);
    if !constant_values.is_null() {
        if let Some(fst) = xcm_function_state_mut(out.as_ptr()) {
            fst.constant_values = ns_copy(constant_values);
        }
    }
    out.into_raw_owned()
}

unsafe extern "C" fn lib_new_function_constants_async(
    this: *mut AnyObject,
    cmd: Sel,
    name: *mut AnyObject,
    constant_values: *mut AnyObject,
    handler: *const c_void,
) {
    let mut err: *mut AnyObject = ptr::null_mut();
    let fn_obj = StrongObj::from_owned(lib_new_function_constants(this, cmd, name, constant_values, &mut err));
    if !handler.is_null() {
        OwnedBlock::copy_from(handler).invoke_2(fn_obj.as_ptr(), err);
    }
}

unsafe extern "C" fn lib_new_function_desc(
    this: *mut AnyObject,
    _cmd: Sel,
    d: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    let name: *mut AnyObject = if d.is_null() {
        ptr::null_mut()
    } else {
        msg_send![d, name]
    };
    let Some(name_str) = ns_utf8(name) else {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_FUNCTION_NOT_FOUND,
                "Missing function name",
            ),
        );
        return ptr::null_mut();
    };
    let spec_name: *mut AnyObject = msg_send![d, specializedName];
    if let Some(ci_fn) = lookup_ci_kernel_function(this, name, &name_str) {
        if !spec_name.is_null() {
            if let Some(fst) = xcm_function_state_mut(ci_fn.as_ptr()) {
                fst.name = ns_copy(spec_name);
            }
        }
        write_error(error, ptr::null_mut());
        return ci_fn.into_raw_owned();
    }
    let Some(st) = xcm_library_state(this) else {
        write_error(
            error,
            xcm_error(MTLLibraryErrorDomain, MTL_LIBRARY_ERROR_INTERNAL, "Null library"),
        );
        return ptr::null_mut();
    };
    if st.handle.is_null() {
        write_error(
            error,
            xcm_error(MTLLibraryErrorDomain, MTL_LIBRARY_ERROR_INTERNAL, "Null library"),
        );
        return ptr::null_mut();
    }
    let constant_values: *mut AnyObject = msg_send![d, constantValues];
    let options: usize = msg_send![d, options];
    let extracted = extract_constants(constant_values);
    let plain = extracted.constants.is_empty() && spec_name.is_null() && options == 0;
    if plain && library_known_missing(this, &name_str) {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_FUNCTION_NOT_FOUND,
                "Function not found",
            ),
        );
        return ptr::null_mut();
    }
    let Ok(cname) = CString::new(name_str.clone()) else {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_FUNCTION_NOT_FOUND,
                "Function not found",
            ),
        );
        return ptr::null_mut();
    };
    let cspec = ns_utf8(spec_name).and_then(|s| CString::new(s).ok());
    let mut fn_h = xm2v_library_new_function_with_descriptor(
        st.handle,
        cname.as_ptr(),
        cspec.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
        if extracted.constants.is_empty() {
            ptr::null()
        } else {
            extracted.constants.as_ptr()
        },
        extracted.constants.len() as u32,
        options as u64,
    );
    if fn_h.is_null() {
        fn_h = xm2v_library_new_extern_function(st.handle, cname.as_ptr());
    }
    if fn_h.is_null() {
        if plain {
            library_remember_missing(this, &name_str);
        }
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_FUNCTION_NOT_FOUND,
                "Function not found",
            ),
        );
        return ptr::null_mut();
    }
    write_error(error, ptr::null_mut());
    let out = new_xcm_function(fn_h, st.device.as_ptr(), this, name, MTL_FUNCTION_TYPE_KERNEL);
    if let Some(fst) = xcm_function_state_mut(out.as_ptr()) {
        if !spec_name.is_null() {
            fst.name = ns_copy(spec_name);
        }
        if !constant_values.is_null() {
            fst.constant_values = ns_copy(constant_values);
        }
    }
    out.into_raw_owned()
}

unsafe extern "C" fn lib_new_function_desc_async(
    this: *mut AnyObject,
    cmd: Sel,
    d: *mut AnyObject,
    handler: *const c_void,
) {
    let mut err: *mut AnyObject = ptr::null_mut();
    let fn_obj = StrongObj::from_owned(lib_new_function_desc(this, cmd, d, &mut err));
    if !handler.is_null() {
        OwnedBlock::copy_from(handler).invoke_2(fn_obj.as_ptr(), err);
    }
}

fn register_xcm_library() -> *const AnyClass {
    let _ = xcm_function_class();
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmLibrary".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmLibrary");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", lib_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", lib_device as *const c_void, c"@16@0:8");
        add_method(cls, c"type", lib_type as *const c_void, c"Q16@0:8");
        add_method(cls, c"installName", lib_install_name as *const c_void, c"@16@0:8");
        add_method(cls, c"functionNames", lib_function_names as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"externFunctionNames",
            lib_extern_function_names as *const c_void,
            c"@16@0:8",
        );
        add_method(
            cls,
            c"newFunctionWithName:",
            lib_new_function_name as *const c_void,
            c"@24@0:8@16",
        );
        add_method(
            cls,
            c"newExternFunctionWithName:",
            lib_new_extern_function_name as *const c_void,
            c"@24@0:8@16",
        );
        add_method(
            cls,
            c"newFunctionWithName:constantValues:error:",
            lib_new_function_constants as *const c_void,
            c"@40@0:8@16@24^@32",
        );
        add_method(
            cls,
            c"newFunctionWithName:constantValues:completionHandler:",
            lib_new_function_constants_async as *const c_void,
            c"v40@0:8@16@24@?32",
        );
        add_method(
            cls,
            c"newFunctionWithDescriptor:error:",
            lib_new_function_desc as *const c_void,
            c"@32@0:8@16^@24",
        );
        add_method(
            cls,
            c"newFunctionWithDescriptor:completionHandler:",
            lib_new_function_desc_async as *const c_void,
            c"v32@0:8@16@?24",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &LIBRARY_IVAR_OFF);
        cls as *const AnyClass
    }
}
