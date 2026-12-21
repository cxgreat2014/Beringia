// SPDX-License-Identifier: GPL-2.0-or-later
//! `XcmSurfaceSync` and `XcmTexture` (bidirectional IOSurface sync, superseded-copy skipping,
//! Display 2 frame tracking, shared surface roots, and texture views).
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::{class, msg_send};

use crate::buffer::xcm_buffer_state;
use crate::command::{xcm_command_buffer_class, xcm_command_buffer_state};
use crate::format::{parse_display2_size, pixel_format_bpp, surface_root_key};
use crate::m2v::{
    xm2v_buffer_contents, xm2v_texture_display2_frame, xm2v_texture_display_readback, xm2v_texture_display_register,
    xm2v_texture_display_upload_register, xm2v_texture_get_bytes, xm2v_texture_gpu_resource_id, xm2v_texture_new_view,
    xm2v_texture_release, xm2v_texture_replace_region, Xm2vTexture, Xm2vTextureDesc,
};
use crate::mtl_types::{
    add_method, add_state_ivar, alloc_init_with_state, get_state, get_state_mut, is_kind_of_class, ns_utf8,
    objc_allocateClassPair, objc_registerClassPair, record_ivar_offset, super_dealloc, take_state, CFRelease, CFRetain,
    IOSurfaceGetAllocSize, IOSurfaceGetBaseAddress, IOSurfaceGetBaseAddressOfPlane, IOSurfaceGetBytesPerRow,
    IOSurfaceGetBytesPerRowOfPlane, IOSurfaceGetHeight, IOSurfaceGetID, IOSurfaceGetPixelFormat,
    IOSurfaceGetPlaneCount, IOSurfaceGetSeed, IOSurfaceGetWidth, IOSurfaceLock, IOSurfaceRef, IOSurfaceUnlock,
    MTLRegion, MTLResourceID, MTLTextureSwizzleChannels, NSRange, ObjCSync, StrongObj, WeakObj, K_IORETURN_SUCCESS,
    K_IOSURFACE_LOCK_READ_ONLY, MTL_PURGEABLE_STATE_KEEP_CURRENT, MTL_PURGEABLE_STATE_NON_VOLATILE,
    MTL_RESOURCE_CPU_CACHE_MODE_MASK, MTL_RESOURCE_CPU_CACHE_MODE_SHIFT, MTL_RESOURCE_HAZARD_TRACKING_MODE_MASK,
    MTL_RESOURCE_HAZARD_TRACKING_MODE_SHIFT, MTL_RESOURCE_STORAGE_MODE_MASK, MTL_RESOURCE_STORAGE_MODE_SHIFT,
    MTL_TEXTURE_SWIZZLE_ALPHA, MTL_TEXTURE_SWIZZLE_BLUE, MTL_TEXTURE_SWIZZLE_GREEN, MTL_TEXTURE_SWIZZLE_RED,
    MTL_TEXTURE_USAGE_PIXEL_FORMAT_VIEW, MTL_TEXTURE_USAGE_UNKNOWN,
};
use crate::object::xcm_object_class;
use crate::oslog::{last_m2v_error, os_log_error, perf_elapsed, perf_record, perf_start, trace_on};
use crate::perf::PerfKind;

// ---- XcmSurfaceSync ----

pub struct SurfaceSyncState {
    pub seed: u32,
    pub synced_in: bool,
    pub left_to_later: AtomicBool,
    pub composed_last: u64,
    pub composed_at: AtomicU64,
    pub gpu_consumed_seq: AtomicU64,
    pub ever_gpu_consumed: AtomicBool,
}

static XCM_SURFACE_SYNC_CLASS: OnceLock<usize> = OnceLock::new();
static SURFACE_SYNC_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_surface_sync_class() -> *const AnyClass {
    *XCM_SURFACE_SYNC_CLASS.get_or_init(|| register_xcm_surface_sync() as usize) as *const AnyClass
}

pub unsafe fn xcm_surface_sync_state(obj: *mut AnyObject) -> Option<&'static SurfaceSyncState> {
    get_state::<SurfaceSyncState>(obj, &SURFACE_SYNC_IVAR_OFF)
}

pub unsafe fn xcm_surface_sync_state_mut(obj: *mut AnyObject) -> Option<&'static mut SurfaceSyncState> {
    get_state_mut::<SurfaceSyncState>(obj, &SURFACE_SYNC_IVAR_OFF)
}

pub unsafe fn new_surface_sync() -> StrongObj {
    let state = SurfaceSyncState {
        seed: 0,
        synced_in: false,
        left_to_later: AtomicBool::new(false),
        composed_last: 0,
        composed_at: AtomicU64::new(0),
        gpu_consumed_seq: AtomicU64::new(0),
        ever_gpu_consumed: AtomicBool::new(false),
    };
    alloc_init_with_state(xcm_surface_sync_class(), &SURFACE_SYNC_IVAR_OFF, state)
}

unsafe extern "C" fn sync_dealloc(this: *mut AnyObject, _cmd: Sel) {
    let _ = take_state::<SurfaceSyncState>(this, &SURFACE_SYNC_IVAR_OFF);
    super_dealloc(this, class!(NSObject));
}

fn register_xcm_surface_sync() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(class!(NSObject), c"XcmSurfaceSync".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmSurfaceSync");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", sync_dealloc as *const c_void, c"v16@0:8");
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &SURFACE_SYNC_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ---- IOSurface Writer Tracking ----

struct SurfaceWriter {
    cmd_buf: WeakObj,
    sync: WeakObj,
}

static IOSURFACE_WRITERS: OnceLock<Mutex<HashMap<u32, SurfaceWriter>>> = OnceLock::new();

fn writer_map() -> &'static Mutex<HashMap<u32, SurfaceWriter>> {
    IOSURFACE_WRITERS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub unsafe fn xcm_record_iosurface_writer(surf: IOSurfaceRef, cmd_buf: *mut AnyObject, sync_obj: *mut AnyObject) {
    if surf.is_null() || cmd_buf.is_null() {
        return;
    }
    let sid = IOSurfaceGetID(surf);
    if sid == 0 {
        return;
    }
    let mut map = writer_map().lock().unwrap();
    if map.len() > 256 {
        map.retain(|_, w| !w.cmd_buf.load_strong().is_null());
    }
    if let Some(entry) = map.get_mut(&sid) {
        entry.cmd_buf.store(cmd_buf);
        entry.sync.store(sync_obj);
    } else {
        map.insert(
            sid,
            SurfaceWriter {
                cmd_buf: WeakObj::new(cmd_buf),
                sync: WeakObj::new(sync_obj),
            },
        );
    }
}

/// Whether a later command buffer (committed, still encoding, or already flushed) rendered into
/// the same remote texture after `cmd_buf`, superseding `cmd_buf`'s pixels.
pub unsafe fn xcm_later_writer_copies(surf: IOSurfaceRef, cmd_buf: *mut AnyObject, sync_obj: *mut AnyObject) -> bool {
    if surf.is_null() || cmd_buf.is_null() || sync_obj.is_null() {
        return false;
    }
    let sid = IOSurfaceGetID(surf);
    if sid == 0 {
        return false;
    }
    let Some(this_seq) = xcm_command_buffer_state(cmd_buf).map(|cb| cb.cb_seq) else {
        return false;
    };
    let (writer, writer_sync) = {
        let map = writer_map().lock().unwrap();
        match map.get(&sid) {
            Some(e) => (e.cmd_buf.load_strong(), e.sync.load_strong()),
            None => (StrongObj::null(), StrongObj::null()),
        }
    };
    if writer.is_null()
        || writer.as_ptr() == cmd_buf
        || writer_sync.as_ptr() != sync_obj
        || !is_kind_of_class(writer.as_ptr(), xcm_command_buffer_class())
    {
        return false;
    }
    xcm_command_buffer_state(writer.as_ptr())
        .map(|cb| cb.cb_seq > this_seq)
        .unwrap_or(false)
}

pub unsafe fn xcm_settle_iosurface_writer(surf: IOSurfaceRef, reader_sync: *mut AnyObject) -> bool {
    if surf.is_null() {
        return false;
    }
    let sid = IOSurfaceGetID(surf);
    if sid == 0 {
        return false;
    }
    let (writer, writer_sync) = {
        let map = writer_map().lock().unwrap();
        match map.get(&sid) {
            Some(e) => (e.cmd_buf.load_strong(), e.sync.load_strong()),
            None => (StrongObj::null(), StrongObj::null()),
        }
    };
    if writer.is_null() || !is_kind_of_class(writer.as_ptr(), xcm_command_buffer_class()) {
        return false;
    }
    let Some(cb) = xcm_command_buffer_state(writer.as_ptr()) else {
        return false;
    };
    if cb.iosurface_flush_done.load(Ordering::SeqCst) || !cb.committed.load(Ordering::SeqCst) {
        return false;
    }
    if !reader_sync.is_null() && writer_sync.as_ptr() == reader_sync {
        if let Some(ss) = xcm_surface_sync_state(reader_sync) {
            ss.gpu_consumed_seq.store(cb.cb_seq, Ordering::Release);
            ss.ever_gpu_consumed.store(true, Ordering::Release);
        }
        perf_record(PerfKind::WriterSame, 1);
        return true;
    }
    let perf = perf_start();
    let _: () = msg_send![writer.as_ptr(), waitUntilCompleted];
    perf_record(PerfKind::WriterWait, perf_elapsed(perf));
    false
}

// ---- Shared Surface Roots ----

static SURFACE_ROOTS: OnceLock<Mutex<HashMap<u64, WeakObj>>> = OnceLock::new();

fn surface_roots() -> &'static Mutex<HashMap<u64, WeakObj>> {
    SURFACE_ROOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub unsafe fn xcm_new_shared_surface_texture(surface: IOSurfaceRef, plane: usize, desc: *mut AnyObject) -> StrongObj {
    let sid = IOSurfaceGetID(surface);
    if sid == 0 {
        return StrongObj::null();
    }
    let root = {
        let map = surface_roots().lock().unwrap();
        map.get(&surface_root_key(sid, plane))
            .map(|w| w.load_strong())
            .unwrap_or_else(StrongObj::null)
    };
    if root.is_null() {
        return StrongObj::null();
    }
    let Some(rst) = xcm_texture_state(root.as_ptr()) else {
        return StrongObj::null();
    };
    if rst.handle.is_null() || rst.sync.is_null() || rst.iosurface.is_null() {
        return StrongObj::null();
    }
    let d_type: usize = msg_send![desc, textureType];
    let d_w: usize = msg_send![desc, width];
    let d_h: usize = msg_send![desc, height];
    let d_d: usize = msg_send![desc, depth];
    let d_mip: usize = msg_send![desc, mipmapLevelCount];
    let d_samp: usize = msg_send![desc, sampleCount];
    let d_arr: usize = msg_send![desc, arrayLength];
    let d_usage: usize = msg_send![desc, usage];
    let d_fmt: usize = msg_send![desc, pixelFormat];

    if rst.texture_type != d_type
        || rst.width != d_w
        || rst.height != d_h
        || rst.depth != d_d
        || rst.mip_levels != d_mip
        || rst.sample_count != d_samp
        || rst.array_length != d_arr
    {
        return StrongObj::null();
    }
    if d_usage != rst.usage && (rst.usage == MTL_TEXTURE_USAGE_UNKNOWN || (d_usage & !rst.usage) != 0) {
        return StrongObj::null();
    }
    if d_fmt != rst.pixel_format && (rst.usage & MTL_TEXTURE_USAGE_PIXEL_FORMAT_VIEW) == 0 {
        return StrongObj::null();
    }

    let levels = NSRange {
        location: 0,
        length: rst.mip_levels,
    };
    let slices = NSRange {
        location: 0,
        length: rst.array_length,
    };
    let view_raw: *mut AnyObject = msg_send![
        root.as_ptr(),
        newTextureViewWithPixelFormat: d_fmt,
        textureType: d_type,
        levels: levels,
        slices: slices
    ];
    let view = StrongObj::from_owned(view_raw);
    if view.is_null() {
        return StrongObj::null();
    }
    let Some(vst) = xcm_texture_state_mut(view.as_ptr()) else {
        return StrongObj::null();
    };
    if vst.sync.is_null() {
        return StrongObj::null();
    }
    vst.usage = d_usage;
    vst.surface_root = root;
    view
}

pub unsafe fn xcm_record_surface_root(surface: IOSurfaceRef, plane: usize, tex: *mut AnyObject) {
    let sid = IOSurfaceGetID(surface);
    if sid == 0 || tex.is_null() {
        return;
    }
    let Some(tst) = xcm_texture_state(tex) else {
        return;
    };
    let mut map = surface_roots().lock().unwrap();
    if map.len() > 256 {
        map.retain(|_, w| !w.load_strong().is_null());
    }
    let key = surface_root_key(sid, plane);
    if let Some(slot) = map.get_mut(&key) {
        let old = slot.load_strong();
        let replace = if old.is_null() {
            true
        } else if let Some(ost) = xcm_texture_state(old.as_ptr()) {
            tst.usage == MTL_TEXTURE_USAGE_UNKNOWN || (ost.usage & !tst.usage) == 0
        } else {
            true
        };
        if replace {
            slot.store(tex);
        }
    } else {
        map.insert(key, WeakObj::new(tex));
    }
}

struct RecycledSurface {
    device_ptr: usize,
    sid: u32,
    plane: usize,
    alloc_size: usize,
    bpr: usize,
    texture_type: usize,
    pixel_format: usize,
    width: usize,
    height: usize,
    depth: usize,
    mip_levels: usize,
    sample_count: usize,
    array_length: usize,
    usage: usize,
    seed: u32,
    content_hash: u64,
    handle: *mut Xm2vTexture,
    last_used: u64,
}

// SAFETY: Xm2vTexture handles are process-global remote handle pointers synchronized by client.c's xr_mu.
unsafe impl Send for RecycledSurface {}

#[derive(Default)]
struct SurfaceRecycleCache {
    entries: Vec<RecycledSurface>,
    total_bytes: usize,
    tick: u64,
}

const RECYCLE_MAX_ENTRIES: usize = 16;
const RECYCLE_MAX_BYTES: usize = 64 << 20;
const RECYCLE_MAX_SINGLE: usize = 16 << 20;

static SURFACE_RECYCLE: OnceLock<Mutex<SurfaceRecycleCache>> = OnceLock::new();

fn surface_recycle() -> &'static Mutex<SurfaceRecycleCache> {
    SURFACE_RECYCLE.get_or_init(|| Mutex::new(SurfaceRecycleCache::default()))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.2")]
unsafe fn fast_surface_hash_sse42(mut p: *const u8, mut n: usize) -> u64 {
    use core::arch::x86_64::{_mm_crc32_u64, _mm_crc32_u8};
    let mut h0: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut h1: u64 = 0xc2b2_ae3d_27d4_eb4f;
    let mut h2: u64 = 0x1656_67b1_9e37_79f9;
    let mut h3: u64 = 0x27d4_eb2f_1656_67c5;
    while n >= 32 {
        h0 = _mm_crc32_u64(h0, (p as *const u64).read_unaligned());
        h1 = _mm_crc32_u64(h1, (p.add(8) as *const u64).read_unaligned());
        h2 = _mm_crc32_u64(h2, (p.add(16) as *const u64).read_unaligned());
        h3 = _mm_crc32_u64(h3, (p.add(24) as *const u64).read_unaligned());
        p = p.add(32);
        n -= 32;
    }
    while n >= 8 {
        h0 = _mm_crc32_u64(h0, (p as *const u64).read_unaligned());
        p = p.add(8);
        n -= 8;
    }
    while n > 0 {
        h0 = _mm_crc32_u8(h0 as u32, *p) as u64;
        p = p.add(1);
        n -= 1;
    }
    let mut r = (h0 ^ (h2 << 32)) ^ ((h1 << 13) | (h3 << 45)) ^ (h1 >> 19) ^ (h3 >> 7);
    r ^= r >> 32;
    r = r.wrapping_mul(0xd6e8_feb8_6659_fd93);
    r ^= r >> 32;
    r
}

unsafe fn fast_surface_hash(mut p: *const u8, mut n: usize) -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("sse4.2") {
            return fast_surface_hash_sse42(p, n);
        }
    }
    let mut h0: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut h1: u64 = 0xc2b2_ae3d_27d4_eb4f;
    while n >= 16 {
        h0 = (h0 ^ (p as *const u64).read_unaligned()).wrapping_mul(0x9fb2_1c65_1e98_df25);
        h0 ^= h0 >> 29;
        h1 = (h1 ^ (p.add(8) as *const u64).read_unaligned()).wrapping_mul(0x9fb2_1c65_1e98_df25);
        h1 ^= h1 >> 29;
        p = p.add(16);
        n -= 16;
    }
    while n > 0 {
        h0 = (h0 ^ (*p as u64)).wrapping_mul(0x0100_0000_01b3);
        p = p.add(1);
        n -= 1;
    }
    let mut r = h0 ^ h1.rotate_left(19);
    r ^= r >> 32;
    r = r.wrapping_mul(0xd6e8_feb8_6659_fd93);
    r ^= r >> 32;
    r
}

/// Attempts to reuse a recently-released remote `Xm2vTexture` handle for a pooled IOSurface
/// without retaining the `IOSurfaceRef` while idle. Content identity is verified with both
/// `IOSurfaceGetSeed` and a full 64-bit CRC32 hash so recycled kernel IOSurface IDs can never
/// alias stale pixels.
pub unsafe fn xcm_take_recycled_surface_texture(
    device: *mut AnyObject,
    surface: IOSurfaceRef,
    plane: usize,
    desc: *mut AnyObject,
) -> StrongObj {
    if surface.is_null() || plane != 0 {
        return StrongObj::null();
    }
    let sid = IOSurfaceGetID(surface);
    if sid == 0 {
        return StrongObj::null();
    }
    let alloc_size = IOSurfaceGetAllocSize(surface);
    let bpr = IOSurfaceGetBytesPerRow(surface);
    let d_type: usize = msg_send![desc, textureType];
    let d_fmt: usize = msg_send![desc, pixelFormat];
    let d_w: usize = msg_send![desc, width];
    let d_h: usize = msg_send![desc, height];
    let d_d: usize = msg_send![desc, depth];
    let d_mip: usize = msg_send![desc, mipmapLevelCount];
    let d_samp: usize = msg_send![desc, sampleCount];
    let d_arr: usize = msg_send![desc, arrayLength];
    let d_usage: usize = msg_send![desc, usage];
    let dev_ptr = device as usize;

    let popped = {
        let mut cache = surface_recycle().lock().unwrap();
        let idx = cache.entries.iter().position(|e| {
            e.device_ptr == dev_ptr
                && e.sid == sid
                && e.plane == plane
                && e.alloc_size == alloc_size
                && e.bpr == bpr
                && e.texture_type == d_type
                && e.pixel_format == d_fmt
                && e.width == d_w
                && e.height == d_h
                && e.depth == d_d
                && e.mip_levels == d_mip
                && e.sample_count == d_samp
                && e.array_length == d_arr
                && e.usage == d_usage
        });
        idx.map(|i| {
            let e = cache.entries.swap_remove(i);
            cache.total_bytes = cache.total_bytes.saturating_sub(e.alloc_size);
            e
        })
    };
    let Some(entry) = popped else {
        return StrongObj::null();
    };

    let tex = new_xcm_texture(entry.handle, device, desc);
    if tex.is_null() {
        xm2v_texture_release(entry.handle);
        return StrongObj::null();
    }
    let mut verified = false;
    let mut verified_seed = 0u32;
    let cur_seed = IOSurfaceGetSeed(surface);
    if cur_seed != 0 && cur_seed == entry.seed {
        if IOSurfaceLock(surface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut()) == K_IORETURN_SUCCESS {
            if let Some((base, plane_bpr)) = xcm_iosurface_plane_layout(surface, plane, d_w, d_h, d_fmt) {
                let total = plane_bpr.saturating_mul(d_h);
                if !base.is_null() && total > 0 && fast_surface_hash(base as *const u8, total) == entry.content_hash {
                    let s2 = IOSurfaceGetSeed(surface);
                    if s2 == entry.seed {
                        verified = true;
                        verified_seed = s2;
                    }
                }
            }
            IOSurfaceUnlock(surface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut());
        }
    }
    if let Some(tst) = xcm_texture_state_mut(tex.as_ptr()) {
        CFRetain(surface);
        tst.iosurface = surface;
        tst.iosurface_plane = plane;
        tst.sync = new_surface_sync();
        if verified {
            if let Some(ss) = xcm_surface_sync_state_mut(tst.sync.as_ptr()) {
                ss.seed = verified_seed;
                ss.synced_in = true;
            }
        }
    }
    xcm_record_surface_root(surface, plane, tex.as_ptr());
    tex
}

unsafe fn park_recycled_surface_handle(st: &mut TextureState) -> bool {
    if st.handle.is_null()
        || st.iosurface.is_null()
        || !st.surface_root.is_null()
        || st.iosurface_is_ycbcr_backing
        || st.iosurface_plane != 0
        || st.sync.is_null()
    {
        return false;
    }
    let sid = IOSurfaceGetID(st.iosurface);
    let alloc_size = IOSurfaceGetAllocSize(st.iosurface);
    let bpr = IOSurfaceGetBytesPerRow(st.iosurface);
    if sid == 0 || alloc_size == 0 || alloc_size > RECYCLE_MAX_SINGLE || bpr == 0 {
        return false;
    }
    let Some(sync_st) = xcm_surface_sync_state(st.sync.as_ptr()) else {
        return false;
    };
    let mut parked_seed = 0u32;
    let mut content_hash = 0u64;
    if sync_st.synced_in && sync_st.seed != 0 && IOSurfaceGetSeed(st.iosurface) == sync_st.seed {
        if IOSurfaceLock(st.iosurface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut()) == K_IORETURN_SUCCESS {
            if let Some((base, plane_bpr)) =
                xcm_iosurface_plane_layout(st.iosurface, st.iosurface_plane, st.width, st.height, st.pixel_format)
            {
                let total = plane_bpr.saturating_mul(st.height);
                if !base.is_null() && total > 0 {
                    let h = fast_surface_hash(base as *const u8, total);
                    if IOSurfaceGetSeed(st.iosurface) == sync_st.seed {
                        parked_seed = sync_st.seed;
                        content_hash = h;
                    }
                }
            }
            IOSurfaceUnlock(st.iosurface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut());
        }
    }
    let handle = st.handle;
    st.handle = ptr::null_mut();
    let mut evicted: Vec<*mut Xm2vTexture> = Vec::new();
    {
        let mut cache = surface_recycle().lock().unwrap();
        // Drop any older entry for the same (device, sid, plane) before inserting.
        let dev_ptr = st.device.as_ptr() as usize;
        let mut i = 0;
        while i < cache.entries.len() {
            if cache.entries[i].device_ptr == dev_ptr
                && cache.entries[i].sid == sid
                && cache.entries[i].plane == st.iosurface_plane
            {
                let old = cache.entries.swap_remove(i);
                cache.total_bytes = cache.total_bytes.saturating_sub(old.alloc_size);
                evicted.push(old.handle);
            } else {
                i += 1;
            }
        }
        while cache.entries.len() >= RECYCLE_MAX_ENTRIES
            || cache.total_bytes.saturating_add(alloc_size) > RECYCLE_MAX_BYTES
        {
            let Some((lru_idx, _)) = cache.entries.iter().enumerate().min_by_key(|(_, e)| e.last_used) else {
                break;
            };
            let old = cache.entries.swap_remove(lru_idx);
            cache.total_bytes = cache.total_bytes.saturating_sub(old.alloc_size);
            evicted.push(old.handle);
        }
        cache.tick += 1;
        let tick = cache.tick;
        cache.total_bytes += alloc_size;
        cache.entries.push(RecycledSurface {
            device_ptr: dev_ptr,
            sid,
            plane: st.iosurface_plane,
            alloc_size,
            bpr,
            texture_type: st.texture_type,
            pixel_format: st.pixel_format,
            width: st.width,
            height: st.height,
            depth: st.depth,
            mip_levels: st.mip_levels,
            sample_count: st.sample_count,
            array_length: st.array_length,
            usage: st.usage,
            seed: parked_seed,
            content_hash,
            handle,
            last_used: tick,
        });
    }
    for h in evicted {
        xm2v_texture_release(h);
    }
    true
}

/// Whether the hosted kernel booted with `beringia_present=2` (host supervisor reads scanout
/// pixels from its own registered memfd table rather than guest scanout RAM).
pub fn present_v2_active() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    *ACTIVE.get_or_init(|| unsafe {
        let mut buf = [0u8; 1024];
        let mut len = buf.len() - 1;
        if crate::mtl_types::sysctlbyname(
            c"kern.bootargs".as_ptr(),
            buf.as_mut_ptr() as *mut c_void,
            &mut len,
            ptr::null_mut(),
            0,
        ) == 0
        {
            let s = std::str::from_utf8(&buf[..len]).unwrap_or("");
            s.split_whitespace().any(|tok| tok == "beringia_present=2")
        } else {
            false
        }
    })
}

pub unsafe fn texture_is_coredisplay_surface(this: *mut AnyObject) -> bool {
    let Some(st) = xcm_texture_state(this) else {
        return false;
    };
    if st.iosurface.is_null() || st.handle.is_null() || st.iosurface_plane != 0 {
        return false;
    }
    let label: *mut AnyObject = msg_send![this, label];
    ns_utf8(label).is_some_and(|ls| ls.starts_with("com.apple.CoreDisplay"))
}

// ---- Plane Layout & Display 2 ----

pub unsafe fn xcm_iosurface_plane_layout(
    surf: IOSurfaceRef,
    plane: usize,
    width: usize,
    height: usize,
    fmt: usize,
) -> Option<(*mut c_void, usize)> {
    if surf.is_null() || width == 0 || height == 0 {
        return None;
    }
    let root_base = IOSurfaceGetBaseAddress(surf);
    let alloc_sz = IOSurfaceGetAllocSize(surf);
    let plane_count = IOSurfaceGetPlaneCount(surf);
    let use_plane = plane_count > 0 && plane < plane_count;
    let mut base = if use_plane {
        IOSurfaceGetBaseAddressOfPlane(surf, plane)
    } else {
        root_base
    };
    let mut bpr = if use_plane {
        IOSurfaceGetBytesPerRowOfPlane(surf, plane)
    } else {
        IOSurfaceGetBytesPerRow(surf)
    };

    if bpr == 0 {
        let pf = IOSurfaceGetPixelFormat(surf);
        if (pf == 0x6233_6138 || pf == 0x2662_3361) && plane < 2 && !root_base.is_null() {
            let sw = IOSurfaceGetWidth(surf);
            let sh = IOSurfaceGetHeight(surf);
            let row0 = (sw * 4 + 63) & !63usize;
            let row1 = (sw + 63) & !63usize;
            if sw > 0 && sh > 0 && row0 * sh + row1 * sh <= alloc_sz {
                base = if plane == 0 {
                    root_base
                } else {
                    (root_base as *mut u8).add(row0 * sh) as *mut c_void
                };
                bpr = if plane == 0 { row0 } else { row1 };
            }
        }
        if bpr == 0 {
            if base.is_null() {
                base = root_base;
            }
            bpr = IOSurfaceGetBytesPerRow(surf);
        }
        if bpr == 0 {
            bpr = (width * pixel_format_bpp(fmt as u64) + 63) & !63usize;
        }
    }
    if base.is_null() || bpr == 0 {
        return None;
    }
    if !root_base.is_null() && alloc_sz > 0 {
        let r = root_base as usize;
        let b = base as usize;
        if b < r || (b - r) + bpr * height > alloc_sz {
            let min_bpr = width * pixel_format_bpp(fmt as u64);
            if b < r || (b - r) + min_bpr * height > alloc_sz {
                return None;
            }
        }
    }
    Some((base, bpr))
}

fn xcm_display2_size(w: u32, h: u32) -> bool {
    struct Cache {
        dw: u32,
        dh: u32,
        checked: libc::time_t,
    }
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let mut c = CACHE
        .get_or_init(|| {
            Mutex::new(Cache {
                dw: 0,
                dh: 0,
                checked: 0,
            })
        })
        .lock()
        .unwrap();
    let now = unsafe { libc::time(ptr::null_mut()) };
    if now != c.checked {
        c.checked = now;
        c.dw = 0;
        c.dh = 0;
        if let Ok(text) = std::fs::read_to_string("/var/tmp/beringia-displays") {
            if let Some((a, b)) = parse_display2_size(&text) {
                c.dw = a;
                c.dh = b;
            }
        }
    }
    c.dw != 0 && w == c.dw && h == c.dh
}

// ---- XcmTexture ----

pub struct TextureState {
    pub handle: *mut Xm2vTexture,
    pub device: StrongObj,
    pub texture_type: usize,
    pub pixel_format: usize,
    pub width: usize,
    pub height: usize,
    pub depth: usize,
    pub mip_levels: usize,
    pub sample_count: usize,
    pub array_length: usize,
    pub usage: usize,
    pub options: usize,
    pub purgeable: usize,
    pub iosurface: IOSurfaceRef,
    pub iosurface_plane: usize,
    pub sync: StrongObj,
    pub surface_root: StrongObj,
    pub iosurface_is_ycbcr_backing: bool,
    pub buffer: StrongObj,
    pub buffer_offset: usize,
    pub buffer_bytes_per_row: usize,
    pub sync_asked: AtomicU64,
}

static XCM_TEXTURE_CLASS: OnceLock<usize> = OnceLock::new();
static TEXTURE_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_texture_class() -> *const AnyClass {
    *XCM_TEXTURE_CLASS.get_or_init(|| register_xcm_texture() as usize) as *const AnyClass
}

pub unsafe fn xcm_texture_state(obj: *mut AnyObject) -> Option<&'static TextureState> {
    get_state::<TextureState>(obj, &TEXTURE_IVAR_OFF)
}

pub unsafe fn xcm_texture_state_mut(obj: *mut AnyObject) -> Option<&'static mut TextureState> {
    get_state_mut::<TextureState>(obj, &TEXTURE_IVAR_OFF)
}

pub unsafe fn fill_texture_desc(desc: *mut AnyObject, td: &mut Xm2vTextureDesc) {
    *td = Xm2vTextureDesc::default();
    let texture_type: usize = msg_send![desc, textureType];
    let pixel_format: usize = msg_send![desc, pixelFormat];
    let width: usize = msg_send![desc, width];
    let height: usize = msg_send![desc, height];
    let depth: usize = msg_send![desc, depth];
    let mip: usize = msg_send![desc, mipmapLevelCount];
    let samp: usize = msg_send![desc, sampleCount];
    let arr: usize = msg_send![desc, arrayLength];
    let opts: usize = msg_send![desc, resourceOptions];
    let usage: usize = msg_send![desc, usage];
    td.texture_type = texture_type as u64;
    td.pixel_format = pixel_format as u64;
    td.width = width as u64;
    td.height = height as u64;
    td.depth = depth as u64;
    td.mipmap_level_count = mip as u64;
    td.sample_count = samp as u64;
    td.array_length = arr as u64;
    td.resource_options = opts as u64;
    td.usage = usage as u64;
}

pub unsafe fn new_xcm_texture(handle: *mut Xm2vTexture, device: *mut AnyObject, desc: *mut AnyObject) -> StrongObj {
    let texture_type: usize = msg_send![desc, textureType];
    let pixel_format: usize = msg_send![desc, pixelFormat];
    let width: usize = msg_send![desc, width];
    let height: usize = msg_send![desc, height];
    let depth: usize = msg_send![desc, depth];
    let mip_levels: usize = msg_send![desc, mipmapLevelCount];
    let sample_count: usize = msg_send![desc, sampleCount];
    let array_length: usize = msg_send![desc, arrayLength];
    let usage: usize = msg_send![desc, usage];
    let options: usize = msg_send![desc, resourceOptions];
    let state = TextureState {
        handle,
        device: StrongObj::retain(device),
        texture_type,
        pixel_format,
        width,
        height,
        depth,
        mip_levels,
        sample_count,
        array_length,
        usage,
        options,
        purgeable: MTL_PURGEABLE_STATE_NON_VOLATILE,
        iosurface: ptr::null_mut(),
        iosurface_plane: 0,
        sync: StrongObj::null(),
        surface_root: StrongObj::null(),
        iosurface_is_ycbcr_backing: false,
        buffer: StrongObj::null(),
        buffer_offset: 0,
        buffer_bytes_per_row: 0,
        sync_asked: AtomicU64::new(0),
    };
    alloc_init_with_state(xcm_texture_class(), &TEXTURE_IVAR_OFF, state)
}

unsafe fn bytes_all_zero(ptr: *const u8, len: usize) -> bool {
    let words = len / 8;
    let wp = ptr as *const u64;
    let mut i = 0usize;
    while i < words {
        if wp.add(i).read_unaligned() != 0 {
            return false;
        }
        i += 1;
    }
    let mut b = words * 8;
    while b < len {
        if *ptr.add(b) != 0 {
            return false;
        }
        b += 1;
    }
    true
}

/// Syncs an IOSurface-backed color attachment before a render pass with `MTLLoadActionLoad`.
/// Returns `true` when the surface is freshly created and guaranteed all-zero, allowing the
/// caller to substitute `MTLLoadActionClear(0, 0, 0, 0)` on the GPU instead of streaming 4 MiB
/// of zero pixels over the ring. When `will_store` is true and the surface is non-zero, uploads
/// asynchronously via `xm2v_texture_replace_region` instead of blocking on a synchronous display
/// upload+register (this render pass will render into the surface and register it on completion).
pub unsafe fn texture_sync_for_render_load(this: *mut AnyObject, will_store: bool) -> bool {
    let Some(st) = xcm_texture_state(this) else {
        return false;
    };
    if st.iosurface.is_null() || st.handle.is_null() || st.sync.is_null() {
        return false;
    }
    if xcm_settle_iosurface_writer(st.iosurface, st.sync.as_ptr()) {
        return false;
    }
    let _lock = ObjCSync::lock(st.sync.as_ptr());
    if st.iosurface.is_null() || st.handle.is_null() {
        return false;
    }
    let Some(sync_st) = xcm_surface_sync_state_mut(st.sync.as_ptr()) else {
        return false;
    };
    let seed = IOSurfaceGetSeed(st.iosurface);
    if sync_st.synced_in && seed == sync_st.seed {
        return false;
    }
    if !st.iosurface_is_ycbcr_backing {
        if !sync_st.synced_in && seed == 0 {
            // Freshly allocated IOSurface never locked for write: pages are kernel demand-zero.
            sync_st.seed = 0;
            sync_st.synced_in = true;
            return true;
        }
        if IOSurfaceLock(st.iosurface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut()) == K_IORETURN_SUCCESS {
            if let Some((base, bpr)) =
                xcm_iosurface_plane_layout(st.iosurface, st.iosurface_plane, st.width, st.height, st.pixel_format)
            {
                let total = bpr.saturating_mul(st.height);
                if !sync_st.synced_in && !base.is_null() && total > 0 && bytes_all_zero(base as *const u8, total) {
                    let cur_seed = IOSurfaceGetSeed(st.iosurface);
                    IOSurfaceUnlock(st.iosurface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut());
                    sync_st.seed = cur_seed;
                    sync_st.synced_in = true;
                    return true;
                }
                if will_store && !base.is_null() && bpr > 0 {
                    xm2v_texture_replace_region(
                        st.handle,
                        0,
                        0,
                        0,
                        st.width as u64,
                        st.height as u64,
                        1,
                        0,
                        0,
                        base,
                        bpr as u64,
                        0,
                    );
                    let cur_seed = IOSurfaceGetSeed(st.iosurface);
                    IOSurfaceUnlock(st.iosurface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut());
                    sync_st.seed = cur_seed;
                    sync_st.synced_in = true;
                    return false;
                }
            }
            IOSurfaceUnlock(st.iosurface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut());
        }
    }
    drop(_lock);
    texture_sync_from_iosurface_if_needed(this);
    false
}

pub unsafe fn texture_sync_from_iosurface_if_needed(this: *mut AnyObject) {
    let Some(st) = xcm_texture_state(this) else {
        return;
    };
    if st.iosurface.is_null() || st.handle.is_null() || st.sync.is_null() {
        return;
    }
    if xcm_settle_iosurface_writer(st.iosurface, st.sync.as_ptr()) {
        return;
    }
    let _lock = ObjCSync::lock(st.sync.as_ptr());
    if st.iosurface.is_null() || st.handle.is_null() {
        return;
    }
    let Some(sync_st) = xcm_surface_sync_state_mut(st.sync.as_ptr()) else {
        return;
    };
    let seed = IOSurfaceGetSeed(st.iosurface);
    if sync_st.synced_in && seed == sync_st.seed {
        return;
    }
    if IOSurfaceLock(st.iosurface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut()) == K_IORETURN_SUCCESS {
        let mut uploaded = false;
        if st.iosurface_is_ycbcr_backing && !st.buffer.is_null() {
            if let Some(bst) = xcm_buffer_state(st.buffer.as_ptr()) {
                if !bst.handle.is_null() {
                    let src = IOSurfaceGetBaseAddress(st.iosurface);
                    let alloc_sz = IOSurfaceGetAllocSize(st.iosurface);
                    let dst = xm2v_buffer_contents(bst.handle);
                    let copy_sz = alloc_sz.min(bst.length as usize);
                    if !src.is_null() && !dst.is_null() && copy_sz > 0 {
                        ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, copy_sz);
                    }
                }
            }
        } else if let Some((base, bpr)) =
            xcm_iosurface_plane_layout(st.iosurface, st.iosurface_plane, st.width, st.height, st.pixel_format)
        {
            let sid = IOSurfaceGetID(st.iosurface);
            let pf = IOSurfaceGetPixelFormat(st.iosurface);
            let w = IOSurfaceGetWidth(st.iosurface) as u32;
            let h = IOSurfaceGetHeight(st.iosurface) as u32;
            let surface_bpr = IOSurfaceGetBytesPerRow(st.iosurface);
            if st.iosurface_plane == 0
                && sid != 0
                && pf == 0x4247_5241
                && w as usize == st.width
                && h as usize == st.height
                && w > 0
                && h > 0
                && surface_bpr == bpr
                && bpr <= u32::MAX as usize
            {
                let perf = perf_start();
                uploaded =
                    xm2v_texture_display_upload_register(st.handle, base, sid, seed as u64, w, h, pf, bpr as u32);
                perf_record(PerfKind::DisplayUpload, perf_elapsed(perf));
                if !uploaded {
                    static FALLBACK_LOGS: AtomicU32 = AtomicU32::new(0);
                    if FALLBACK_LOGS.fetch_add(1, Ordering::Relaxed) < 10 {
                        os_log_error(&format!(
                            "XnuCpuMetal: fused display upload failed; legacy fallback (sid=0x{sid:x})"
                        ));
                    }
                }
            }
            if !uploaded {
                xm2v_texture_replace_region(
                    st.handle,
                    0,
                    0,
                    0,
                    st.width as u64,
                    st.height as u64,
                    1,
                    0,
                    0,
                    base,
                    bpr as u64,
                    0,
                );
            }
        }
        IOSurfaceUnlock(st.iosurface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut());
        sync_st.seed = IOSurfaceGetSeed(st.iosurface);
        sync_st.synced_in = true;
    }
}

pub unsafe fn texture_sync_to_iosurface_unless_superseded(this: *mut AnyObject, may_skip: bool) -> bool {
    let Some(st) = xcm_texture_state(this) else {
        return true;
    };
    if st.sync.is_null() {
        return true;
    }
    let ticket = st.sync_asked.fetch_add(1, Ordering::SeqCst) + 1;
    let _lock = ObjCSync::lock(st.sync.as_ptr());
    if st.iosurface.is_null() || st.handle.is_null() {
        return true;
    }
    if may_skip && st.sync_asked.load(Ordering::SeqCst) != ticket {
        return false;
    }
    let Some(sync_st) = xcm_surface_sync_state_mut(st.sync.as_ptr()) else {
        return true;
    };
    let mut composed = sync_st.composed_at.swap(0, Ordering::SeqCst);
    if composed != 0 {
        sync_st.composed_last = composed;
    } else {
        composed = sync_st.composed_last;
    }
    sync_st.left_to_later.store(false, Ordering::SeqCst);

    if IOSurfaceLock(st.iosurface, 0, ptr::null_mut()) == K_IORETURN_SUCCESS {
        let mut ok = false;
        let mut fused = false;
        let mut reg_seed = 0u32;
        if let Some((base, bpr)) =
            xcm_iosurface_plane_layout(st.iosurface, st.iosurface_plane, st.width, st.height, st.pixel_format)
        {
            let sid = IOSurfaceGetID(st.iosurface);
            let pf = IOSurfaceGetPixelFormat(st.iosurface);
            let w = IOSurfaceGetWidth(st.iosurface) as u32;
            let h = IOSurfaceGetHeight(st.iosurface) as u32;
            let surface_bpr = IOSurfaceGetBytesPerRow(st.iosurface);
            if st.iosurface_plane == 0
                && sid != 0
                && pf == 0x4247_5241
                && w as usize == st.width
                && h as usize == st.height
                && w > 0
                && h > 0
                && surface_bpr == bpr
                && bpr <= u32::MAX as usize
            {
                let perf = perf_start();
                reg_seed = IOSurfaceGetSeed(st.iosurface);
                if present_v2_active() && texture_is_coredisplay_surface(this) {
                    fused = xm2v_texture_display_readback(
                        st.handle,
                        ptr::null_mut(),
                        sid,
                        reg_seed as u64,
                        w,
                        h,
                        pf,
                        bpr as u32,
                    );
                }
                if !fused {
                    fused = xm2v_texture_display_readback(st.handle, base, sid, reg_seed as u64, w, h, pf, bpr as u32);
                }
                perf_record(PerfKind::DisplayFused, perf_elapsed(perf));
                ok = fused;
                if !fused {
                    static FUSED_FALLBACK: AtomicU32 = AtomicU32::new(0);
                    if FUSED_FALLBACK.fetch_add(1, Ordering::Relaxed) < 10 {
                        os_log_error(&format!(
                            "XnuCpuMetal: fused display readback failed; legacy fallback (sid=0x{sid:x})"
                        ));
                    }
                }
            }
            if !fused {
                let perf = perf_start();
                ok = xm2v_texture_get_bytes(
                    st.handle,
                    base,
                    bpr as u64,
                    0,
                    0,
                    0,
                    0,
                    st.width as u64,
                    st.height as u64,
                    1,
                    0,
                    0,
                );
                perf_record(PerfKind::GetBytes, perf_elapsed(perf));
            }
            if !ok {
                static SYNC_FAIL: AtomicU32 = AtomicU32::new(0);
                if SYNC_FAIL.fetch_add(1, Ordering::Relaxed) < 10 {
                    os_log_error(&format!(
                        "XnuCpuMetal: syncToIOSurface failed (sid=0x{:x} surfFmt=0x{:x} fmt={} {}x{} bpr={}): {}",
                        IOSurfaceGetID(st.iosurface),
                        IOSurfaceGetPixelFormat(st.iosurface),
                        st.pixel_format,
                        st.width,
                        st.height,
                        bpr,
                        last_m2v_error()
                    ));
                }
            }
            if trace_on() || !ok {
                let slice = std::slice::from_raw_parts(base as *const u8, bpr * st.height);
                let nz = slice.iter().filter(|&&b| b != 0).count();
                eprintln!(
                    "XCM syncToIOSurface({this:p} surf={:p} fmt={} {}x{} bpr={bpr}) ok={} fused={} nz={nz}/{} err={}",
                    st.iosurface,
                    st.pixel_format,
                    st.width,
                    st.height,
                    ok as i32,
                    fused as i32,
                    bpr * st.height,
                    if ok { "ok".to_string() } else { last_m2v_error() }
                );
            }
        } else {
            static LAYOUT_FAIL: AtomicU32 = AtomicU32::new(0);
            if LAYOUT_FAIL.fetch_add(1, Ordering::Relaxed) < 5 {
                os_log_error(&format!(
                    "XnuCpuMetal: syncToIOSurface plane layout failed (sid=0x{:x} plane={} planeCount={} rootBase={:p} alloc={} bpr={} {}x{} fmt={} surfFmt=0x{:x})",
                    IOSurfaceGetID(st.iosurface),
                    st.iosurface_plane,
                    IOSurfaceGetPlaneCount(st.iosurface),
                    IOSurfaceGetBaseAddress(st.iosurface),
                    IOSurfaceGetAllocSize(st.iosurface),
                    IOSurfaceGetBytesPerRow(st.iosurface),
                    st.width,
                    st.height,
                    st.pixel_format,
                    IOSurfaceGetPixelFormat(st.iosurface)
                ));
            }
        }
        IOSurfaceUnlock(st.iosurface, 0, ptr::null_mut());
        sync_st.seed = IOSurfaceGetSeed(st.iosurface);
        sync_st.synced_in = true;
        if ok && !fused {
            reg_seed = sync_st.seed;
        }
        if ok {
            texture_note_display2_frame(this, reg_seed, composed);
        }
    }
    true
}

pub unsafe fn texture_is_display2_canvas(this: *mut AnyObject) -> bool {
    let Some(st) = xcm_texture_state(this) else {
        return false;
    };
    if st.iosurface.is_null() || st.handle.is_null() || st.sync.is_null() || st.iosurface_plane != 0 {
        return false;
    }
    let label: *mut AnyObject = msg_send![this, label];
    let Some(ls) = ns_utf8(label) else {
        return false;
    };
    if !ls.starts_with("com.apple.CoreDisplay") {
        return false;
    }
    xcm_display2_size(
        IOSurfaceGetWidth(st.iosurface) as u32,
        IOSurfaceGetHeight(st.iosurface) as u32,
    )
}

pub unsafe fn texture_note_display2_frame(this: *mut AnyObject, seed: u32, composed: u64) {
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static MARKED: AtomicU64 = AtomicU64::new(0);
    static SENT: AtomicU64 = AtomicU64::new(0);
    let n = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
    let Some(st) = xcm_texture_state(this) else {
        return;
    };
    if st.iosurface.is_null() || st.handle.is_null() || st.iosurface_plane != 0 {
        return;
    }
    let label: *mut AnyObject = msg_send![this, label];
    let Some(ls) = ns_utf8(label) else {
        return;
    };
    if !ls.starts_with("com.apple.CoreDisplay") {
        return;
    }
    let w = IOSurfaceGetWidth(st.iosurface) as u32;
    let h = IOSurfaceGetHeight(st.iosurface) as u32;
    let d2 = texture_is_display2_canvas(this);
    let ok = d2 && xm2v_texture_display2_frame(st.handle, IOSurfaceGetID(st.iosurface), seed as u64, composed);
    let m = if d2 {
        MARKED.fetch_add(1, Ordering::Relaxed) + 1
    } else {
        MARKED.load(Ordering::Relaxed)
    };
    let s = if ok {
        SENT.fetch_add(1, Ordering::Relaxed) + 1
    } else {
        SENT.load(Ordering::Relaxed)
    };
    if n <= 20 || n.is_multiple_of(1000) {
        os_log_error(&format!(
            "XCM D2 calls={n} display2={m} sent={s} last sid=0x{:x} {w}x{h} seed=0x{seed:x}",
            IOSurfaceGetID(st.iosurface)
        ));
    }
}

pub unsafe fn texture_register_display_image(this: *mut AnyObject, seed: u32) {
    let Some(st) = xcm_texture_state(this) else {
        return;
    };
    if st.iosurface.is_null() || st.handle.is_null() || st.iosurface_plane != 0 {
        return;
    }
    let sid = IOSurfaceGetID(st.iosurface);
    let pf = IOSurfaceGetPixelFormat(st.iosurface);
    let w = IOSurfaceGetWidth(st.iosurface) as u32;
    let h = IOSurfaceGetHeight(st.iosurface) as u32;
    let bpr = IOSurfaceGetBytesPerRow(st.iosurface);
    if sid == 0
        || pf != 0x4247_5241
        || w == 0
        || h == 0
        || bpr == 0
        || w as usize != st.width
        || h as usize != st.height
    {
        return;
    }
    let _ = xm2v_texture_display_register(st.handle, sid, seed as u64, w, h, pf, bpr as u32);
}

// ---- ObjC IMPs for XcmTexture ----

unsafe extern "C" fn tex_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<TextureState>(this, &TEXTURE_IVAR_OFF) {
        if !st.handle.is_null() && !park_recycled_surface_handle(&mut st) {
            xm2v_texture_release(st.handle);
            st.handle = ptr::null_mut();
        }
        if !st.iosurface.is_null() {
            CFRelease(st.iosurface);
            st.iosurface = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}

unsafe extern "C" fn tex_sync_from_iosurface(this: *mut AnyObject, _cmd: Sel) {
    texture_sync_from_iosurface_if_needed(this);
}
unsafe extern "C" fn tex_sync_to_iosurface(this: *mut AnyObject, _cmd: Sel) {
    texture_sync_to_iosurface_unless_superseded(this, false);
}
unsafe extern "C" fn tex_sync_to_iosurface_unless_superseded(this: *mut AnyObject, _cmd: Sel, may_skip: Bool) -> Bool {
    Bool::new(texture_sync_to_iosurface_unless_superseded(this, may_skip.as_bool()))
}
unsafe extern "C" fn tex_is_display2_canvas(this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::new(texture_is_display2_canvas(this))
}
unsafe extern "C" fn tex_iosurface_id(this: *mut AnyObject, _cmd: Sel) -> u32 {
    xcm_texture_state(this)
        .filter(|st| !st.iosurface.is_null())
        .map(|st| IOSurfaceGetID(st.iosurface))
        .unwrap_or(0)
}
unsafe extern "C" fn tex_iosurface_alloc_size(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this)
        .filter(|st| !st.iosurface.is_null())
        .map(|st| IOSurfaceGetAllocSize(st.iosurface))
        .unwrap_or(0)
}
unsafe extern "C" fn tex_register_display_image(this: *mut AnyObject, _cmd: Sel, seed: u32) {
    texture_register_display_image(this, seed);
}
unsafe extern "C" fn tex_note_display2_frame(this: *mut AnyObject, _cmd: Sel, seed: u32, composed: u64) {
    texture_note_display2_frame(this, seed, composed);
}

unsafe extern "C" fn tex_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_texture_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn tex_type(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.texture_type).unwrap_or(0)
}
unsafe extern "C" fn tex_pixel_format(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.pixel_format).unwrap_or(0)
}
unsafe extern "C" fn tex_width(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.width).unwrap_or(0)
}
unsafe extern "C" fn tex_height(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.height).unwrap_or(0)
}
unsafe extern "C" fn tex_depth(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.depth).unwrap_or(0)
}
unsafe extern "C" fn tex_mip_levels(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.mip_levels).unwrap_or(0)
}
unsafe extern "C" fn tex_sample_count(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.sample_count).unwrap_or(0)
}
unsafe extern "C" fn tex_array_length(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.array_length).unwrap_or(0)
}
unsafe extern "C" fn tex_usage(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.usage).unwrap_or(0)
}
unsafe extern "C" fn tex_resource_options(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.options).unwrap_or(0)
}
unsafe extern "C" fn tex_storage_mode(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this)
        .map(|st| (st.options & MTL_RESOURCE_STORAGE_MODE_MASK) >> MTL_RESOURCE_STORAGE_MODE_SHIFT)
        .unwrap_or(0)
}
unsafe extern "C" fn tex_cpu_cache_mode(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this)
        .map(|st| (st.options & MTL_RESOURCE_CPU_CACHE_MODE_MASK) >> MTL_RESOURCE_CPU_CACHE_MODE_SHIFT)
        .unwrap_or(0)
}
unsafe extern "C" fn tex_hazard_tracking_mode(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this)
        .map(|st| (st.options & MTL_RESOURCE_HAZARD_TRACKING_MODE_MASK) >> MTL_RESOURCE_HAZARD_TRACKING_MODE_SHIFT)
        .unwrap_or(0)
}
unsafe extern "C" fn tex_no(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::NO
}
unsafe extern "C" fn tex_yes(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::YES
}
unsafe extern "C" fn tex_zero(_this: *mut AnyObject, _cmd: Sel) -> usize {
    0
}
unsafe extern "C" fn tex_nil(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    ptr::null_mut()
}
unsafe extern "C" fn tex_allocated_size(this: *mut AnyObject, _cmd: Sel) -> usize {
    let Some(st) = xcm_texture_state(this) else {
        return 0;
    };
    let bpp = pixel_format_bpp(st.pixel_format as u64);
    let sz =
        st.width.max(1) * st.height.max(1) * st.depth.max(1) * st.array_length.max(1) * st.sample_count.max(1) * bpp;
    (sz + 255) & !255usize
}
unsafe extern "C" fn tex_buffer(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_texture_state(this)
        .map(|st| st.buffer.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn tex_buffer_offset(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.buffer_offset).unwrap_or(0)
}
unsafe extern "C" fn tex_buffer_bpr(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.buffer_bytes_per_row).unwrap_or(0)
}
unsafe extern "C" fn tex_iosurface(this: *mut AnyObject, _cmd: Sel) -> IOSurfaceRef {
    xcm_texture_state(this)
        .map(|st| st.iosurface)
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn tex_iosurface_plane(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_texture_state(this).map(|st| st.iosurface_plane).unwrap_or(0)
}
unsafe extern "C" fn tex_set_purgeable(this: *mut AnyObject, _cmd: Sel, state: usize) -> usize {
    let Some(st) = xcm_texture_state_mut(this) else {
        return MTL_PURGEABLE_STATE_NON_VOLATILE;
    };
    let prev = st.purgeable;
    if state != MTL_PURGEABLE_STATE_KEEP_CURRENT {
        st.purgeable = state;
    }
    prev
}
unsafe extern "C" fn tex_replace_region_slice(
    this: *mut AnyObject,
    _cmd: Sel,
    region: MTLRegion,
    level: usize,
    slice: usize,
    pixel_bytes: *const c_void,
    bytes_per_row: usize,
    bytes_per_image: usize,
) {
    let Some(st) = xcm_texture_state(this) else {
        return;
    };
    if !st.handle.is_null() {
        let partial = region.origin.x != 0
            || region.origin.y != 0
            || region.origin.z != 0
            || region.size.width < st.width
            || region.size.height < st.height;
        if !st.iosurface.is_null() && level == 0 && slice == 0 && partial {
            texture_sync_from_iosurface_if_needed(this);
        }
        xm2v_texture_replace_region(
            st.handle,
            region.origin.x as u64,
            region.origin.y as u64,
            region.origin.z as u64,
            region.size.width as u64,
            region.size.height as u64,
            region.size.depth as u64,
            level as u64,
            slice as u64,
            pixel_bytes,
            bytes_per_row as u64,
            bytes_per_image as u64,
        );
        if !st.iosurface.is_null() && level == 0 && slice == 0 {
            texture_sync_to_iosurface_unless_superseded(this, false);
        }
    }
}
unsafe extern "C" fn tex_replace_region(
    this: *mut AnyObject,
    cmd: Sel,
    region: MTLRegion,
    level: usize,
    pixel_bytes: *const c_void,
    bytes_per_row: usize,
) {
    tex_replace_region_slice(this, cmd, region, level, 0, pixel_bytes, bytes_per_row, 0);
}
unsafe extern "C" fn tex_get_bytes_slice(
    this: *mut AnyObject,
    _cmd: Sel,
    pixel_bytes: *mut c_void,
    bytes_per_row: usize,
    bytes_per_image: usize,
    region: MTLRegion,
    level: usize,
    slice: usize,
) {
    let Some(st) = xcm_texture_state(this) else {
        return;
    };
    if !st.handle.is_null() {
        if !st.iosurface.is_null() && level == 0 && slice == 0 {
            texture_sync_from_iosurface_if_needed(this);
        }
        xm2v_texture_get_bytes(
            st.handle,
            pixel_bytes,
            bytes_per_row as u64,
            bytes_per_image as u64,
            region.origin.x as u64,
            region.origin.y as u64,
            region.origin.z as u64,
            region.size.width as u64,
            region.size.height as u64,
            region.size.depth as u64,
            level as u64,
            slice as u64,
        );
    }
}
unsafe extern "C" fn tex_get_bytes(
    this: *mut AnyObject,
    cmd: Sel,
    pixel_bytes: *mut c_void,
    bytes_per_row: usize,
    region: MTLRegion,
    level: usize,
) {
    tex_get_bytes_slice(this, cmd, pixel_bytes, bytes_per_row, 0, region, level, 0);
}
unsafe extern "C" fn tex_new_view_full(
    this: *mut AnyObject,
    _cmd: Sel,
    pixel_format: usize,
    texture_type: usize,
    level_range: NSRange,
    slice_range: NSRange,
) -> *mut AnyObject {
    let Some(st) = xcm_texture_state(this) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() {
        return ptr::null_mut();
    }
    let vh = xm2v_texture_new_view(
        st.handle,
        pixel_format as u64,
        texture_type as u64,
        level_range.location as u64,
        level_range.length as u64,
        slice_range.location as u64,
        slice_range.length as u64,
    );
    if vh.is_null() {
        return ptr::null_mut();
    }
    let desc_alloc: *mut AnyObject = msg_send![class!(MTLTextureDescriptor), alloc];
    let desc_raw: *mut AnyObject = msg_send![desc_alloc, init];
    let desc = StrongObj::from_owned(desc_raw);
    let _: () = msg_send![desc.as_ptr(), setTextureType: texture_type];
    let _: () = msg_send![desc.as_ptr(), setPixelFormat: pixel_format];
    let shift = level_range.location.min(usize::BITS as usize - 1);
    let _: () = msg_send![desc.as_ptr(), setWidth: (st.width >> shift).max(1)];
    let _: () = msg_send![desc.as_ptr(), setHeight: (st.height >> shift).max(1)];
    let _: () = msg_send![desc.as_ptr(), setDepth: (st.depth >> shift).max(1)];
    let _: () = msg_send![desc.as_ptr(), setMipmapLevelCount: level_range.length];
    let _: () = msg_send![desc.as_ptr(), setSampleCount: st.sample_count];
    let _: () = msg_send![desc.as_ptr(), setArrayLength: slice_range.length];
    let _: () = msg_send![desc.as_ptr(), setUsage: st.usage];
    let _: () = msg_send![desc.as_ptr(), setResourceOptions: st.options];

    let view = new_xcm_texture(vh, st.device.as_ptr(), desc.as_ptr());
    if let Some(vst) = xcm_texture_state_mut(view.as_ptr()) {
        if !st.iosurface.is_null() && level_range.location == 0 && slice_range.location == 0 {
            CFRetain(st.iosurface);
            vst.iosurface = st.iosurface;
            vst.iosurface_plane = st.iosurface_plane;
            vst.sync = st.sync.clone();
        }
        if !st.buffer.is_null() && level_range.location == 0 && slice_range.location == 0 {
            vst.buffer = st.buffer.clone();
            vst.buffer_offset = st.buffer_offset;
            vst.buffer_bytes_per_row = st.buffer_bytes_per_row;
        }
    }
    view.into_raw_owned()
}
unsafe extern "C" fn tex_new_view_fmt(this: *mut AnyObject, cmd: Sel, pixel_format: usize) -> *mut AnyObject {
    let Some(st) = xcm_texture_state(this) else {
        return ptr::null_mut();
    };
    tex_new_view_full(
        this,
        cmd,
        pixel_format,
        st.texture_type,
        NSRange {
            location: 0,
            length: st.mip_levels,
        },
        NSRange {
            location: 0,
            length: st.array_length,
        },
    )
}
unsafe extern "C" fn tex_new_view_swizzle(
    this: *mut AnyObject,
    cmd: Sel,
    pixel_format: usize,
    texture_type: usize,
    level_range: NSRange,
    slice_range: NSRange,
    _swizzle: MTLTextureSwizzleChannels,
) -> *mut AnyObject {
    tex_new_view_full(this, cmd, pixel_format, texture_type, level_range, slice_range)
}
unsafe extern "C" fn tex_swizzle(_this: *mut AnyObject, _cmd: Sel) -> MTLTextureSwizzleChannels {
    MTLTextureSwizzleChannels {
        red: MTL_TEXTURE_SWIZZLE_RED,
        green: MTL_TEXTURE_SWIZZLE_GREEN,
        blue: MTL_TEXTURE_SWIZZLE_BLUE,
        alpha: MTL_TEXTURE_SWIZZLE_ALPHA,
    }
}
unsafe extern "C" fn tex_gpu_resource_id(this: *mut AnyObject, _cmd: Sel) -> MTLResourceID {
    let id = xcm_texture_state(this)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_texture_gpu_resource_id(st.handle))
        .unwrap_or(0);
    MTLResourceID { _impl: id }
}

fn register_xcm_texture() -> *const AnyClass {
    let _ = xcm_surface_sync_class();
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmTexture".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmTexture");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", tex_dealloc as *const c_void, c"v16@0:8");
        add_method(
            cls,
            c"syncFromIOSurfaceIfNeeded",
            tex_sync_from_iosurface as *const c_void,
            c"v16@0:8",
        );
        add_method(
            cls,
            c"syncToIOSurface",
            tex_sync_to_iosurface as *const c_void,
            c"v16@0:8",
        );
        add_method(
            cls,
            c"syncToIOSurfaceUnlessSuperseded:",
            tex_sync_to_iosurface_unless_superseded as *const c_void,
            c"B20@0:8B16",
        );
        add_method(
            cls,
            c"isDisplay2Canvas",
            tex_is_display2_canvas as *const c_void,
            c"B16@0:8",
        );
        add_method(cls, c"iosurfaceID", tex_iosurface_id as *const c_void, c"I16@0:8");
        add_method(
            cls,
            c"iosurfaceAllocSize",
            tex_iosurface_alloc_size as *const c_void,
            c"Q16@0:8",
        );
        add_method(
            cls,
            c"registerDisplayImage:",
            tex_register_display_image as *const c_void,
            c"v20@0:8I16",
        );
        add_method(
            cls,
            c"noteDisplay2Frame:composedAt:",
            tex_note_display2_frame as *const c_void,
            c"v28@0:8I16Q20",
        );
        add_method(cls, c"device", tex_device as *const c_void, c"@16@0:8");
        add_method(cls, c"textureType", tex_type as *const c_void, c"Q16@0:8");
        add_method(cls, c"pixelFormat", tex_pixel_format as *const c_void, c"Q16@0:8");
        add_method(cls, c"width", tex_width as *const c_void, c"Q16@0:8");
        add_method(cls, c"height", tex_height as *const c_void, c"Q16@0:8");
        add_method(cls, c"depth", tex_depth as *const c_void, c"Q16@0:8");
        add_method(cls, c"mipmapLevelCount", tex_mip_levels as *const c_void, c"Q16@0:8");
        add_method(cls, c"sampleCount", tex_sample_count as *const c_void, c"Q16@0:8");
        add_method(cls, c"arrayLength", tex_array_length as *const c_void, c"Q16@0:8");
        add_method(cls, c"usage", tex_usage as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"resourceOptions",
            tex_resource_options as *const c_void,
            c"Q16@0:8",
        );
        add_method(cls, c"storageMode", tex_storage_mode as *const c_void, c"Q16@0:8");
        add_method(cls, c"cpuCacheMode", tex_cpu_cache_mode as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"hazardTrackingMode",
            tex_hazard_tracking_mode as *const c_void,
            c"Q16@0:8",
        );
        add_method(cls, c"isFramebufferOnly", tex_no as *const c_void, c"B16@0:8");
        add_method(cls, c"allowGPUOptimizedContents", tex_yes as *const c_void, c"B16@0:8");
        add_method(cls, c"isDrawable", tex_no as *const c_void, c"B16@0:8");
        add_method(cls, c"protectionOptions", tex_zero as *const c_void, c"Q16@0:8");
        add_method(cls, c"allocatedSize", tex_allocated_size as *const c_void, c"Q16@0:8");
        add_method(cls, c"parentTexture", tex_nil as *const c_void, c"@16@0:8");
        add_method(cls, c"buffer", tex_buffer as *const c_void, c"@16@0:8");
        add_method(cls, c"bufferOffset", tex_buffer_offset as *const c_void, c"Q16@0:8");
        add_method(cls, c"bufferBytesPerRow", tex_buffer_bpr as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"iosurface",
            tex_iosurface as *const c_void,
            c"^{__IOSurface=}16@0:8",
        );
        add_method(cls, c"iosurfacePlane", tex_iosurface_plane as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"setPurgeableState:",
            tex_set_purgeable as *const c_void,
            c"Q24@0:8Q16",
        );
        add_method(
            cls,
            c"replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:",
            tex_replace_region_slice as *const c_void,
            c"v104@0:8{?={?=QQQ}{?=QQQ}}16Q64Q72r^v80Q88Q96",
        );
        add_method(
            cls,
            c"replaceRegion:mipmapLevel:withBytes:bytesPerRow:",
            tex_replace_region as *const c_void,
            c"v88@0:8{?={?=QQQ}{?=QQQ}}16Q64r^v72Q80",
        );
        add_method(
            cls,
            c"getBytes:bytesPerRow:bytesPerImage:fromRegion:mipmapLevel:slice:",
            tex_get_bytes_slice as *const c_void,
            c"v104@0:8^v16Q24Q32{?={?=QQQ}{?=QQQ}}40Q88Q96",
        );
        add_method(
            cls,
            c"getBytes:bytesPerRow:fromRegion:mipmapLevel:",
            tex_get_bytes as *const c_void,
            c"v88@0:8^v16Q24{?={?=QQQ}{?=QQQ}}32Q80",
        );
        add_method(
            cls,
            c"newTextureViewWithPixelFormat:textureType:levels:slices:",
            tex_new_view_full as *const c_void,
            c"@64@0:8Q16Q24{_NSRange=QQ}32{_NSRange=QQ}48",
        );
        add_method(
            cls,
            c"newTextureViewWithPixelFormat:",
            tex_new_view_fmt as *const c_void,
            c"@24@0:8Q16",
        );
        add_method(
            cls,
            c"newTextureViewWithPixelFormat:textureType:levels:slices:swizzle:",
            tex_new_view_swizzle as *const c_void,
            c"@68@0:8Q16Q24{_NSRange=QQ}32{_NSRange=QQ}48{?=CCCC}64",
        );
        add_method(cls, c"heap", tex_nil as *const c_void, c"@16@0:8");
        add_method(cls, c"heapOffset", tex_zero as *const c_void, c"Q16@0:8");
        add_method(cls, c"isAliasable", tex_no as *const c_void, c"B16@0:8");
        add_method(cls, c"swizzle", tex_swizzle as *const c_void, c"{?=CCCC}16@0:8");
        add_method(
            cls,
            c"gpuResourceID",
            tex_gpu_resource_id as *const c_void,
            c"{MTLResourceID=Q}16@0:8",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &TEXTURE_IVAR_OFF);
        cls as *const AnyClass
    }
}
