// SPDX-License-Identifier: GPL-2.0-only
//! beringia-capture — Route C V1: the guest capture agent (ScreenCaptureKit -> the capture ring).
//! Replaces tools/macos/beringia-capture.m (migration step 7).

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("beringia-capture: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
mod macos {
    use beringia_guest_capture::ring::{attach, mono_ns, send_frame, write_hello, write_unmap};
    use beringia_guest_capture::sck::mac::*;
    use beringia_guest_capture::sck::{
        status_name, SelectOptions, SC_FRAME_STATUS_BLANK, SC_FRAME_STATUS_COMPLETE, SC_FRAME_STATUS_STOPPED,
        SC_STREAM_OUTPUT_TYPE_SCREEN,
    };
    use beringia_wire::{bgr, capture_frame_meta, BGR_CAPTURE_CHUNK_MAX, BGR_DATA_MAX};
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, NSObject};
    use objc2::{class, define_class, msg_send, AnyThread, DefinedClass};
    use std::collections::VecDeque;
    use std::ffi::{c_char, c_void};
    use std::io::Write;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex};

    const CAPTURE_CONNECT_TYPE: u32 = 0x4247_524e; // 'BGRN'
    const CAPTURE_MEMORY_RING: u32 = 0;
    const CAPTURE_OPEN_FLAGS_CAPTURE: u64 = 2;
    const CAPTURE_METHOD_KICK: u32 = 1;
    const CAPTURE_METHOD_OPEN_FLAGS: u32 = 3;

    const CAPTURE_SEND_DEADLINE_NS: u64 = 2_000_000_000;
    const CAPTURE_QUEUE_BYTES: usize = 64 << 20;
    const CAPTURE_MAX_WINDOWS: usize = 16;
    const CAPTURE_FRAME_MAX: u64 = 256 << 20;
    const CAPTURE_SYNTH_WIDTH: u32 = 1280;
    const CAPTURE_SYNTH_HEIGHT: u32 = 720;
    const CAPTURE_SYNTH_SURFACE: u32 = 0x4247_0001;
    const CAPTURE_SYNTH_FORMAT: u32 = 0x4247_5241; // 'BGRA'

    const KERN_SUCCESS: i32 = 0;
    const KIO_RETURN_UNSUPPORTED: i32 = -536_870_201; // 0xe00002c7
    const KIO_RETURN_NOT_ATTACHED: i32 = -536_870_183; // 0xe00002d9
    const KIO_MAP_ANYWHERE: u32 = 1;
    const KCF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: Ref;
        fn CFStringCreateWithCString(alloc: Ref, s: *const c_char, enc: u32) -> Ref;
        fn CFDictionarySetValue(dict: *mut c_void, key: Ref, val: Ref);
    }

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        static kIOMainPortDefault: u32;
        fn IOServiceMatching(name: *const c_char) -> *mut c_void;
        fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
        fn IOServiceOpen(service: u32, owning_task: u32, kind: u32, connect: *mut u32) -> i32;
        fn IOServiceClose(connect: u32) -> i32;
        fn IOObjectRelease(obj: u32) -> i32;
        fn IOConnectCallScalarMethod(
            conn: u32,
            selector: u32,
            input: *const u64,
            input_cnt: u32,
            output: *mut u64,
            output_cnt: *mut u32,
        ) -> i32;
        fn IOConnectMapMemory64(
            conn: u32,
            mem_type: u32,
            into_task: u32,
            at_addr: *mut u64,
            of_size: *mut u64,
            options: u32,
        ) -> i32;
    }

    extern "C" {
        static mach_task_self_: u32;
        fn mach_vm_deallocate(target: u32, addr: u64, size: u64) -> i32;
    }

    static STOP: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_signal(_sig: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }

    struct AgentRing {
        conn: u32,
        base: u64,
        map_size: u64,
        ring_size: u64,
        data_size: u64,
        id: u64,
        r: Option<bgr>,
    }

    unsafe impl Send for AgentRing {}

    impl AgentRing {
        fn open(verbose: bool) -> Result<Self, ()> {
            unsafe {
                let matching = IOServiceMatching(c"IOAccelerator".as_ptr());
                if !matching.is_null() {
                    let key = CFStringCreateWithCString(
                        ptr::null(),
                        c"BeringiaRingDevice".as_ptr(),
                        KCF_STRING_ENCODING_UTF8,
                    );
                    CFDictionarySetValue(matching, key, kCFBooleanTrue);
                    CFRelease(key);
                }
                let service = if !matching.is_null() {
                    IOServiceGetMatchingService(kIOMainPortDefault, matching)
                } else {
                    0
                };
                if service == 0 {
                    eprintln!(
                        "beringia-capture: no IOAccelerator with BeringiaRingDevice (a run with the remote device loaded)"
                    );
                    return Err(());
                }
                let mut conn: u32 = 0;
                let kr = IOServiceOpen(service, mach_task_self_, CAPTURE_CONNECT_TYPE, &mut conn);
                IOObjectRelease(service);
                if kr != KERN_SUCCESS {
                    eprintln!("beringia-capture: IOServiceOpen(the ring device): {kr:#x}");
                    return Err(());
                }
                let inp = [BGR_DATA_MAX as u64, CAPTURE_OPEN_FLAGS_CAPTURE];
                let mut out = [0u64; 4];
                let mut nout: u32 = 4;
                let kr = IOConnectCallScalarMethod(
                    conn,
                    CAPTURE_METHOD_OPEN_FLAGS,
                    inp.as_ptr(),
                    2,
                    out.as_mut_ptr(),
                    &mut nout,
                );
                if kr != KERN_SUCCESS {
                    if kr == KIO_RETURN_UNSUPPORTED {
                        eprintln!("beringia-capture: capture ring: the host has no remote device (OPEN_FLAGS {kr:#x})");
                    } else if kr == KIO_RETURN_NOT_ATTACHED {
                        eprintln!("beringia-capture: capture ring: no beringia-gpud on the host ({kr:#x})");
                    } else {
                        eprintln!(
                            "beringia-capture: capture ring: OPEN_FLAGS({BGR_DATA_MAX}, {CAPTURE_OPEN_FLAGS_CAPTURE}): {kr:#x}"
                        );
                    }
                    IOServiceClose(conn);
                    return Err(());
                }
                let (id, data_size, ring_size) = (out[0], out[1], out[2]);
                let mut addr: u64 = 0;
                let mut size: u64 = 0;
                let kr = IOConnectMapMemory64(
                    conn,
                    CAPTURE_MEMORY_RING,
                    mach_task_self_,
                    &mut addr,
                    &mut size,
                    KIO_MAP_ANYWHERE,
                );
                if kr != KERN_SUCCESS || size < ring_size {
                    eprintln!("beringia-capture: capture ring {id}: mapping: {kr:#x} ({size} of {ring_size} bytes)");
                    IOServiceClose(conn);
                    return Err(());
                }
                let Some(r) = attach(addr as *mut u8, ring_size, true) else {
                    eprintln!("beringia-capture: capture ring {id} ({ring_size} bytes): not a version 1 ring");
                    mach_vm_deallocate(mach_task_self_, addr, size);
                    IOServiceClose(conn);
                    return Err(());
                };
                if verbose || data_size != BGR_DATA_MAX as u64 {
                    println!(
                        "beringia-capture: capture ring {id}: data_size={data_size} ring_size={ring_size} flags={:#x}",
                        out[3]
                    );
                }
                Ok(Self {
                    conn,
                    base: addr,
                    map_size: size,
                    ring_size,
                    data_size,
                    id,
                    r: Some(r),
                })
            }
        }

        fn kick(&self) -> bool {
            if self.r.is_none() {
                return false;
            }
            unsafe {
                IOConnectCallScalarMethod(
                    self.conn,
                    CAPTURE_METHOD_KICK,
                    ptr::null(),
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                ) == KERN_SUCCESS
            }
        }

        fn send_hello(&mut self) -> i32 {
            let conn = self.conn;
            let Some(ref mut r) = self.r else {
                return -libc::EPIPE;
            };
            unsafe {
                write_hello(
                    r,
                    mono_ns() + CAPTURE_SEND_DEADLINE_NS,
                    || {
                        libc::usleep(200);
                    },
                    || {
                        IOConnectCallScalarMethod(
                            conn,
                            CAPTURE_METHOD_KICK,
                            ptr::null(),
                            0,
                            ptr::null_mut(),
                            ptr::null_mut(),
                        );
                    },
                )
            }
        }

        fn send_unmap(&mut self, surface_id: u32, epoch: u64) -> i32 {
            let conn = self.conn;
            let Some(ref mut r) = self.r else {
                return -libc::EPIPE;
            };
            unsafe {
                write_unmap(
                    r,
                    surface_id,
                    epoch,
                    mono_ns() + CAPTURE_SEND_DEADLINE_NS,
                    || {
                        libc::usleep(200);
                    },
                    || {
                        IOConnectCallScalarMethod(
                            conn,
                            CAPTURE_METHOD_KICK,
                            ptr::null(),
                            0,
                            ptr::null_mut(),
                            ptr::null_mut(),
                        );
                    },
                )
            }
        }

        fn close(&mut self) {
            if self.r.take().is_some() {
                unsafe {
                    mach_vm_deallocate(mach_task_self_, self.base, self.map_size);
                    IOServiceClose(self.conn);
                }
                self.conn = 0;
                self.base = 0;
                self.map_size = 0;
                self.ring_size = 0;
                self.data_size = 0;
                self.id = 0;
            }
        }
    }

    impl Drop for AgentRing {
        fn drop(&mut self) {
            self.close();
        }
    }

    enum SendItem {
        Frame {
            meta: capture_frame_meta,
            max_chunk: u32,
            pixels: Vec<u8>,
        },
        Unmap {
            surface_id: u32,
            epoch: u64,
        },
    }

    struct QueueInner {
        items: VecDeque<SendItem>,
        queued_bytes: usize,
        closed: bool,
    }

    struct Sender {
        q: Mutex<QueueInner>,
        cv: Condvar,
        verbose: bool,
        sent: AtomicU64,
        send_drops: AtomicU64,
        send_errors: AtomicU64,
        reopens: AtomicU64,
        bytes_sent: AtomicU64,
        queue_drops: AtomicU64,
        kicks: AtomicU64,
        ring_dead: AtomicBool,
    }

    impl Sender {
        fn new(verbose: bool) -> Arc<Self> {
            Arc::new(Self {
                q: Mutex::new(QueueInner {
                    items: VecDeque::new(),
                    queued_bytes: 0,
                    closed: false,
                }),
                cv: Condvar::new(),
                verbose,
                sent: AtomicU64::new(0),
                send_drops: AtomicU64::new(0),
                send_errors: AtomicU64::new(0),
                reopens: AtomicU64::new(0),
                bytes_sent: AtomicU64::new(0),
                queue_drops: AtomicU64::new(0),
                kicks: AtomicU64::new(0),
                ring_dead: AtomicBool::new(false),
            })
        }

        fn push_frame(&self, meta: capture_frame_meta, pixels: Vec<u8>, max_chunk: u32) -> bool {
            let mut g = self.q.lock().unwrap();
            if g.closed || g.queued_bytes + pixels.len() > CAPTURE_QUEUE_BYTES {
                self.queue_drops.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            g.queued_bytes += pixels.len();
            g.items.push_back(SendItem::Frame {
                meta,
                max_chunk,
                pixels,
            });
            self.cv.notify_one();
            true
        }

        fn push_unmap(&self, surface_id: u32, epoch: u64) {
            let mut g = self.q.lock().unwrap();
            if g.closed {
                return;
            }
            g.items.push_back(SendItem::Unmap { surface_id, epoch });
            self.cv.notify_one();
        }

        fn close(&self) {
            let mut g = self.q.lock().unwrap();
            g.closed = true;
            self.cv.notify_all();
        }

        fn is_closed(&self) -> bool {
            self.q.lock().unwrap().closed
        }

        fn pop(&self) -> Option<SendItem> {
            let mut g = self.q.lock().unwrap();
            while g.items.is_empty() && !g.closed {
                g = self.cv.wait(g).unwrap();
            }
            let item = g.items.pop_front()?;
            if let SendItem::Frame { ref pixels, .. } = item {
                g.queued_bytes = g.queued_bytes.saturating_sub(pixels.len());
            }
            Some(item)
        }
    }

    fn err_str(code: i32) -> String {
        std::io::Error::from_raw_os_error(-code).to_string()
    }

    fn reopen_ring(s: &Sender, ring: &mut Option<AgentRing>) {
        s.reopens.fetch_add(1, Ordering::Relaxed);
        if let Some(mut r) = ring.take() {
            r.close();
        }
        if s.is_closed() {
            return;
        }
        for _ in 0..3 {
            unsafe { libc::usleep(100_000) };
            if let Ok(mut nr) = AgentRing::open(s.verbose) {
                if nr.send_hello() == 0 {
                    eprintln!(
                        "beringia-capture: capture ring re-opened: id={} data_size={}",
                        nr.id, nr.data_size
                    );
                    *ring = Some(nr);
                    return;
                }
                nr.close();
            }
        }
        eprintln!("beringia-capture: capture ring: no new ring after 3 attempts; frames are dropped");
        s.ring_dead.store(true, Ordering::Release);
    }

    fn sender_loop(s: Arc<Sender>, mut ring: Option<AgentRing>) {
        while let Some(item) = s.pop() {
            match item {
                SendItem::Unmap { surface_id, epoch } => {
                    if let Some(ref mut r) = ring {
                        let rc = r.send_unmap(surface_id, epoch);
                        if rc != 0 {
                            eprintln!(
                                "beringia-capture: capture ring: UNMAP surface {surface_id}: {}",
                                err_str(rc)
                            );
                            if rc == -libc::EPIPE || rc == -libc::ETIMEDOUT {
                                reopen_ring(&s, &mut ring);
                            }
                        }
                    }
                }
                SendItem::Frame {
                    meta,
                    max_chunk,
                    pixels,
                } => {
                    if let Some(ref mut r) = ring {
                        let dl = mono_ns() + CAPTURE_SEND_DEADLINE_NS;
                        let ring_id = r.id;
                        let conn = r.conn;
                        let rc = if let Some(ref mut raw_r) = r.r {
                            unsafe {
                                send_frame(
                                    raw_r,
                                    &meta,
                                    &pixels,
                                    max_chunk,
                                    dl,
                                    || {
                                        libc::usleep(200);
                                    },
                                    || {
                                        if IOConnectCallScalarMethod(
                                            conn,
                                            CAPTURE_METHOD_KICK,
                                            ptr::null(),
                                            0,
                                            ptr::null_mut(),
                                            ptr::null_mut(),
                                        ) == KERN_SUCCESS
                                        {
                                            s.kicks.fetch_add(1, Ordering::Relaxed);
                                        }
                                    },
                                )
                            }
                        } else {
                            -libc::EPIPE
                        };
                        if rc == 0 {
                            s.sent.fetch_add(1, Ordering::Relaxed);
                            s.bytes_sent.fetch_add(pixels.len() as u64, Ordering::Relaxed);
                        } else {
                            s.send_drops.fetch_add(1, Ordering::Relaxed);
                            s.send_errors.fetch_add(1, Ordering::Relaxed);
                            let note = if rc == -libc::EPIPE || rc == -libc::ETIMEDOUT {
                                "; reopening the ring"
                            } else {
                                ""
                            };
                            eprintln!(
                                "beringia-capture: capture ring {ring_id}: frame {} of surface {}: {}{note}",
                                meta.frame,
                                meta.surface_id,
                                err_str(rc)
                            );
                            if rc == -libc::EPIPE || rc == -libc::ETIMEDOUT {
                                reopen_ring(&s, &mut ring);
                            }
                        }
                    } else {
                        s.send_drops.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
        if let Some(mut r) = ring {
            r.close();
        }
    }

    // ---- ScreenCaptureKit stream delegate ----

    struct StreamSurface {
        surface_id: u32,
        epoch: u64,
        frame: u64,
        last_width: u32,
        last_height: u32,
        last_stride: u32,
        last_status: i32,
    }

    struct StreamState {
        sender: Arc<Sender>,
        window_id: u32,
        window_x: AtomicI32,
        window_y: AtomicI32,
        fps: i32,
        scale: f32,
        verbose: bool,
        label: String,
        accepting: AtomicBool,
        closed: AtomicBool,
        configured_width: AtomicUsize,
        configured_height: AtomicUsize,
        surface: Mutex<StreamSurface>,
        complete_frames: AtomicU64,
        other_frames: AtomicU64,
        bad_frames: AtomicU64,
        lock_failures: AtomicU64,
        queued: AtomicU64,
        queue_drops: AtomicU64,
    }

    impl StreamState {
        fn unmap_surface(&self) {
            let mut sf = self.surface.lock().unwrap();
            if sf.surface_id == 0 {
                return;
            }
            let surf = sf.surface_id;
            let ep = sf.epoch;
            self.sender.push_unmap(surf, ep);
            sf.epoch = ep + 1;
            sf.surface_id = 0;
            sf.frame = 0;
        }

        fn stop_and_unmap(&self) {
            self.accepting.store(false, Ordering::SeqCst);
            self.unmap_surface();
        }
    }

    struct StreamIvars {
        state: Arc<StreamState>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[ivars = StreamIvars]
        struct CaptureStream;

        impl CaptureStream {
            #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
            fn did_output(&self, _stream: *mut AnyObject, sample: Ref, kind: isize) {
                let st = &self.ivars().state;
                if kind != SC_STREAM_OUTPUT_TYPE_SCREEN || !st.accepting.load(Ordering::SeqCst) {
                    return;
                }
                let attachments = unsafe { CMSampleBufferGetSampleAttachmentsArray(sample, false) };
                let info = if !attachments.is_null() && unsafe { CFArrayGetCount(attachments) } > 0 {
                    unsafe { CFArrayGetValueAtIndex(attachments, 0) }
                } else {
                    ptr::null()
                };
                let status = unsafe { sample_status(info) };
                if status == SC_FRAME_STATUS_STOPPED {
                    st.surface.lock().unwrap().last_status = status;
                    st.closed.store(true, Ordering::SeqCst);
                    st.stop_and_unmap();
                    return;
                }
                if status == SC_FRAME_STATUS_BLANK {
                    let prev = {
                        let mut sf = st.surface.lock().unwrap();
                        let p = sf.last_status;
                        sf.last_status = status;
                        p
                    };
                    if prev != SC_FRAME_STATUS_BLANK {
                        st.unmap_surface();
                    }
                    return;
                }
                st.surface.lock().unwrap().last_status = status;
                if status != SC_FRAME_STATUS_COMPLETE {
                    st.other_frames.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                let pixels = unsafe { CMSampleBufferGetImageBuffer(sample) };
                let surface = if !pixels.is_null() {
                    unsafe { CVPixelBufferGetIOSurface(pixels) }
                } else {
                    ptr::null()
                };
                if surface.is_null() {
                    st.bad_frames.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                let (surface_id, width, height, stride, mut format) = unsafe {
                    (
                        IOSurfaceGetID(surface),
                        IOSurfaceGetWidth(surface) as u32,
                        IOSurfaceGetHeight(surface) as u32,
                        IOSurfaceGetBytesPerRow(surface) as u32,
                        IOSurfaceGetPixelFormat(surface),
                    )
                };
                if format == 0 {
                    format = CAPTURE_SYNTH_FORMAT;
                }
                let total = stride as u64 * height as u64;
                if width == 0 || height == 0 || stride == 0 || total > CAPTURE_FRAME_MAX {
                    st.bad_frames.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                let len = total as usize;
                let base = unsafe { IOSurfaceGetBaseAddress(surface) };
                if base.is_null() {
                    st.bad_frames.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                if unsafe { IOSurfaceLock(surface, KIOSURFACE_LOCK_READ_ONLY, ptr::null_mut()) } != 0 {
                    st.lock_failures.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                let copy = unsafe { std::slice::from_raw_parts(base, len).to_vec() };
                unsafe {
                    IOSurfaceUnlock(surface, KIOSURFACE_LOCK_READ_ONLY, ptr::null_mut());
                }

                let dirty = unsafe { sample_dirty_rect(info, width, height) };
                let mut meta: capture_frame_meta = unsafe { std::mem::zeroed() };
                meta.window_id = st.window_id;
                meta.window_x = st.window_x.load(Ordering::Relaxed);
                meta.window_y = st.window_y.load(Ordering::Relaxed);
                meta.display_time = unsafe { sample_display_time(info) };
                meta.width = width;
                meta.height = height;
                meta.stride = stride;
                meta.format = format;
                meta.dirty_x = dirty.x;
                meta.dirty_y = dirty.y;
                meta.dirty_w = dirty.width;
                meta.dirty_h = dirty.height;

                let prev_complete = st.complete_frames.fetch_add(1, Ordering::Relaxed);
                let log_frame = st.verbose || prev_complete < 3;
                let (frame_now, epoch_now) = {
                    let mut sf = st.surface.lock().unwrap();
                    if !st.accepting.load(Ordering::SeqCst) {
                        st.queue_drops.fetch_add(1, Ordering::Relaxed);
                        return;
                    }
                    let old_epoch = sf.epoch;
                    let old_surface = sf.surface_id;
                    let changed = old_surface != 0
                        && (surface_id != old_surface
                            || width != sf.last_width
                            || height != sf.last_height
                            || stride != sf.last_stride);
                    if changed {
                        sf.epoch = old_epoch + 1;
                        st.sender.push_unmap(old_surface, old_epoch);
                    }
                    if surface_id != sf.surface_id {
                        sf.surface_id = surface_id;
                        sf.frame = 0;
                    }
                    sf.frame += 1;
                    meta.surface_id = surface_id;
                    meta.frame = sf.frame;
                    meta.epoch = sf.epoch;
                    if st.sender.push_frame(meta, copy, BGR_CAPTURE_CHUNK_MAX) {
                        st.queued.fetch_add(1, Ordering::Relaxed);
                    } else {
                        st.queue_drops.fetch_add(1, Ordering::Relaxed);
                    }
                    sf.last_width = width;
                    sf.last_height = height;
                    sf.last_stride = stride;
                    (sf.frame, sf.epoch)
                };
                if log_frame {
                    println!(
                        "beringia-capture: {}: frame {frame_now} status={} ios={surface_id} {width}x{height} bpr={stride} epoch={epoch_now} display={} dirty={},{} {}x{} origin={},{}",
                        st.label,
                        status_name(status),
                        meta.display_time,
                        meta.dirty_x,
                        meta.dirty_y,
                        meta.dirty_w,
                        meta.dirty_h,
                        meta.window_x,
                        meta.window_y
                    );
                }
            }

            #[unsafe(method(stream:didStopWithError:))]
            fn did_stop(&self, _stream: *mut AnyObject, error: *mut AnyObject) {
                let st = &self.ivars().state;
                st.closed.store(true, Ordering::SeqCst);
                st.stop_and_unmap();
                let (d, dom, code) = unsafe { format_nserror(error) };
                eprintln!("beringia-capture: {}: stream stopped: {d} ({dom} {code})", st.label);
            }
        }
    );

    impl CaptureStream {
        fn new(state: Arc<StreamState>) -> Retained<Self> {
            let this = Self::alloc().set_ivars(StreamIvars { state });
            unsafe { msg_send![super(this), init] }
        }
    }

    struct StreamSlot {
        stream: RetainedPtr,
        _delegate: Retained<CaptureStream>,
        state: Arc<StreamState>,
        queue: *mut c_void,
    }

    impl Drop for StreamSlot {
        fn drop(&mut self) {
            if !self.queue.is_null() {
                unsafe { dispatch_release(self.queue) };
                self.queue = ptr::null_mut();
            }
        }
    }

    struct Options {
        window_id: u32,
        owner: Option<String>,
        title: Option<String>,
        all: bool,
        seconds: i32,
        delay: i32,
        fps: i32,
        fps_given: bool,
        synthetic: bool,
        list_only: bool,
        request: bool,
        verbose: bool,
    }

    fn fps_for_window(o: &Options, w: &ScWindowInfo, front_pid: i32) -> i32 {
        if o.all && !o.fps_given && front_pid > 0 && w.pid == front_pid {
            120
        } else {
            o.fps
        }
    }

    fn start_stream(w: &ScWindowInfo, fps: i32, sender: Arc<Sender>, verbose: bool) -> Option<StreamSlot> {
        let Some(setup) = (unsafe { stream_setup(w, fps, 0, 0) }) else {
            eprintln!(
                "beringia-capture: window {}: cannot build the stream setup",
                w.window_id
            );
            return None;
        };
        let wx = w.frame.origin.x.round() as i32;
        let wy = w.frame.origin.y.round() as i32;
        let label = format!("window {} ('{}': '{}')", w.window_id, w.owner, w.title);
        let state = Arc::new(StreamState {
            sender,
            window_id: w.window_id,
            window_x: AtomicI32::new(wx),
            window_y: AtomicI32::new(wy),
            fps,
            scale: setup.scale,
            verbose,
            label: label.clone(),
            accepting: AtomicBool::new(true),
            closed: AtomicBool::new(false),
            configured_width: AtomicUsize::new(setup.width),
            configured_height: AtomicUsize::new(setup.height),
            surface: Mutex::new(StreamSurface {
                surface_id: 0,
                epoch: 1,
                frame: 0,
                last_width: 0,
                last_height: 0,
                last_stride: 0,
                last_status: -1,
            }),
            complete_frames: AtomicU64::new(0),
            other_frames: AtomicU64::new(0),
            bad_frames: AtomicU64::new(0),
            lock_failures: AtomicU64::new(0),
            queued: AtomicU64::new(0),
            queue_drops: AtomicU64::new(0),
        });
        let delegate = CaptureStream::new(state.clone());
        let del_ptr = Retained::as_ptr(&delegate) as *mut AnyObject;
        let stream = unsafe {
            let alloc: *mut AnyObject = msg_send![class!(SCStream), alloc];
            let s: *mut AnyObject = msg_send![
                alloc,
                initWithFilter: setup.filter.as_ptr(),
                configuration: setup.config.as_ptr(),
                delegate: del_ptr
            ];
            if s.is_null() {
                eprintln!("beringia-capture: {label}: SCStream init returned nil");
                return None;
            }
            RetainedPtr(s)
        };
        let queue = create_serial_queue("org.beringia.capture.stream");
        let mut err: *mut AnyObject = ptr::null_mut();
        let added: Bool = unsafe {
            msg_send![
                stream.as_ptr(),
                addStreamOutput: del_ptr,
                type: SC_STREAM_OUTPUT_TYPE_SCREEN,
                sampleHandlerQueue: queue,
                error: &mut err
            ]
        };
        if !added.as_bool() {
            let (d, dom, code) = unsafe { format_nserror(err) };
            eprintln!("beringia-capture: {label}: addStreamOutput: {d} ({dom} {code})");
            unsafe { dispatch_release(queue) };
            return None;
        }
        let sema = unsafe { dispatch_semaphore_create(0) };
        let err_box: Arc<Mutex<Option<(String, String, isize)>>> = Arc::new(Mutex::new(None));
        let err_cb = err_box.clone();
        let sa = sema as usize;
        let block = RcBlock::new(move |e: *mut AnyObject| {
            if !e.is_null() {
                *err_cb.lock().unwrap() = Some(unsafe { format_nserror(e) });
            }
            unsafe {
                dispatch_semaphore_signal(sa as *mut c_void);
            }
        });
        let timed_out = unsafe {
            let _: () = msg_send![stream.as_ptr(), startCaptureWithCompletionHandler: &*block];
            let rc = dispatch_semaphore_wait(sema, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC));
            dispatch_release(sema);
            rc != 0
        };
        if timed_out {
            eprintln!("beringia-capture: {label}: startCapture timed out");
            let nil_block: *const c_void = ptr::null();
            unsafe {
                let _: () = msg_send![stream.as_ptr(), stopCaptureWithCompletionHandler: nil_block];
                dispatch_release(queue);
            }
            return None;
        }
        if let Some((d, dom, code)) = err_box.lock().unwrap().take() {
            eprintln!("beringia-capture: {label}: startCapture: {d} ({dom} {code})");
            let nil_block: *const c_void = ptr::null();
            unsafe {
                let _: () = msg_send![stream.as_ptr(), stopCaptureWithCompletionHandler: nil_block];
                dispatch_release(queue);
            }
            return None;
        }
        println!(
            "beringia-capture: {label} started: {}x{} @ {fps} fps (pointPixelScale {:.2}, origin {wx},{wy})",
            setup.width, setup.height, setup.scale
        );
        Some(StreamSlot {
            stream,
            _delegate: delegate,
            state,
            queue,
        })
    }

    fn stop_stream(slot: &StreamSlot) {
        slot.state.accepting.store(false, Ordering::SeqCst);
        let sema = unsafe { dispatch_semaphore_create(0) };
        let err_box: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let err_cb = err_box.clone();
        let sa = sema as usize;
        let block = RcBlock::new(move |e: *mut AnyObject| {
            if !e.is_null() {
                let (d, _, _) = unsafe { format_nserror(e) };
                *err_cb.lock().unwrap() = Some(d);
            }
            unsafe {
                dispatch_semaphore_signal(sa as *mut c_void);
            }
        });
        let timed_out = unsafe {
            let _: () = msg_send![slot.stream.as_ptr(), stopCaptureWithCompletionHandler: &*block];
            let rc = dispatch_semaphore_wait(sema, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
            dispatch_release(sema);
            rc != 0
        };
        if timed_out {
            eprintln!("beringia-capture: {}: stopCapture timed out", slot.state.label);
        } else if let Some(d) = err_box.lock().unwrap().take() {
            eprintln!("beringia-capture: {}: stopCapture: {d}", slot.state.label);
        }
    }

    fn update_stream_size(slot: &StreamSlot, width: usize, height: usize) {
        let cfg = unsafe { stream_configuration(slot.state.fps, width, height) };
        let sema = unsafe { dispatch_semaphore_create(0) };
        let err_box: Arc<Mutex<Option<(String, String, isize)>>> = Arc::new(Mutex::new(None));
        let err_cb = err_box.clone();
        let sa = sema as usize;
        let block = RcBlock::new(move |e: *mut AnyObject| {
            if !e.is_null() {
                *err_cb.lock().unwrap() = Some(unsafe { format_nserror(e) });
            }
            unsafe {
                dispatch_semaphore_signal(sa as *mut c_void);
            }
        });
        let timed_out = unsafe {
            let _: () = msg_send![
                slot.stream.as_ptr(),
                updateConfiguration: cfg.as_ptr(),
                completionHandler: &*block
            ];
            let rc = dispatch_semaphore_wait(sema, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
            dispatch_release(sema);
            rc != 0
        };
        if timed_out {
            eprintln!(
                "beringia-capture: {}: updateConfiguration({width}x{height}) timed out",
                slot.state.label
            );
            return;
        }
        if let Some((d, dom, code)) = err_box.lock().unwrap().take() {
            eprintln!(
                "beringia-capture: {}: updateConfiguration({width}x{height}): {d} ({dom} {code})",
                slot.state.label
            );
            return;
        }
        slot.state.configured_width.store(width, Ordering::Relaxed);
        slot.state.configured_height.store(height, Ordering::Relaxed);
        println!(
            "beringia-capture: {}: resized to {width}x{height}; the next frame starts a new epoch",
            slot.state.label
        );
    }

    fn watch_windows(slots: &[StreamSlot]) {
        let content = match get_shareable_content(5) {
            Ok(c) => c,
            Err(e) if e == "timed out" => {
                eprintln!("beringia-capture: window watch: shareable content timed out");
                return;
            }
            Err(e) => {
                eprintln!("beringia-capture: window watch: shareable content failed: {e}");
                return;
            }
        };
        let wins = unsafe { content_windows(content.as_ptr()) };
        for slot in slots {
            if slot.state.closed.load(Ordering::SeqCst) {
                continue;
            }
            let Some(win) = wins.iter().find(|w| w.window_id == slot.state.window_id) else {
                println!(
                    "beringia-capture: {}: the window is gone; withdrawing its surface and stopping the stream",
                    slot.state.label
                );
                slot.state.stop_and_unmap();
                stop_stream(slot);
                slot.state.closed.store(true, Ordering::SeqCst);
                continue;
            };
            slot.state
                .window_x
                .store(win.frame.origin.x.round() as i32, Ordering::Relaxed);
            slot.state
                .window_y
                .store(win.frame.origin.y.round() as i32, Ordering::Relaxed);
            if !win.on_screen || win.frame.size.width <= 0.0 || win.frame.size.height <= 0.0 {
                continue;
            }
            let mut w = (win.frame.size.width * slot.state.scale as f64).round().max(0.0) as usize;
            let mut h = (win.frame.size.height * slot.state.scale as f64).round().max(0.0) as usize;
            if w == 0 {
                w = 640;
            }
            if h == 0 {
                h = 360;
            }
            if w != slot.state.configured_width.load(Ordering::Relaxed)
                || h != slot.state.configured_height.load(Ordering::Relaxed)
            {
                update_stream_size(slot, w, h);
            }
        }
    }

    fn synth_fill(pixels: &mut [u8], width: u32, height: u32, stride: u32, frame: u64) {
        let f = frame as u32;
        for y in 0..height {
            let row_off = y as usize * stride as usize;
            if y.wrapping_add(f) % 32 < 4 {
                pixels[row_off..row_off + (width as usize * 4)].fill(0xff);
                continue;
            }
            for x in 0..width {
                let r = x.wrapping_add(f.wrapping_mul(3)) & 0xff;
                let g = y.wrapping_add(f.wrapping_mul(5)) & 0xff;
                let b = x.wrapping_add(y).wrapping_add(f.wrapping_mul(7)) & 0xff;
                let px = 0xff00_0000u32 | (r << 16) | (g << 8) | b;
                let off = row_off + x as usize * 4;
                pixels[off..off + 4].copy_from_slice(&px.to_ne_bytes());
            }
        }
    }

    fn synthetic_run(sender: &Sender, o: &Options) -> u64 {
        let width = CAPTURE_SYNTH_WIDTH;
        let height = CAPTURE_SYNTH_HEIGHT;
        let stride = width * 4;
        let len = stride as usize * height as usize;
        let mut frame = 0u64;
        let period = 1_000_000_000u64 / o.fps as u64;
        let deadline = if o.seconds > 0 {
            mono_ns() + o.seconds as u64 * 1_000_000_000
        } else {
            0
        };
        let mut last_report = now_sec();
        println!(
            "beringia-capture: synthetic {width}x{height} BGRA surface={CAPTURE_SYNTH_SURFACE} for {} at {} fps",
            if o.seconds > 0 {
                "the requested time"
            } else {
                "until a signal"
            },
            o.fps
        );
        let mut next = mono_ns();
        while !STOP.load(Ordering::Relaxed)
            && (o.seconds == 0 || mono_ns() < deadline)
            && !sender.ring_dead.load(Ordering::Acquire)
        {
            let mut pixels = vec![0u8; len];
            frame += 1;
            synth_fill(&mut pixels, width, height, stride, frame);
            let mut meta: capture_frame_meta = unsafe { std::mem::zeroed() };
            meta.surface_id = CAPTURE_SYNTH_SURFACE;
            meta.frame = frame;
            meta.epoch = 1;
            meta.width = width;
            meta.height = height;
            meta.stride = stride;
            meta.format = CAPTURE_SYNTH_FORMAT;
            meta.dirty_w = width;
            meta.dirty_h = height;
            sender.push_frame(meta, pixels, BGR_CAPTURE_CHUNK_MAX);

            next += period;
            let now = mono_ns();
            if next > now {
                let d = next - now;
                let ts = libc::timespec {
                    tv_sec: (d / 1_000_000_000) as libc::time_t,
                    tv_nsec: (d % 1_000_000_000) as libc::c_long,
                };
                unsafe { libc::nanosleep(&ts, ptr::null_mut()) };
            } else {
                next = now;
            }
            let rep = now_sec();
            if rep - last_report >= 1.0 {
                println!(
                    "beringia-capture: synthetic: frame={frame} sent={} queue_drops={} send_drops={}",
                    sender.sent.load(Ordering::Relaxed),
                    sender.queue_drops.load(Ordering::Relaxed),
                    sender.send_drops.load(Ordering::Relaxed)
                );
                let _ = std::io::stdout().flush();
                last_report = rep;
            }
        }
        sender.push_unmap(CAPTURE_SYNTH_SURFACE, 1);
        frame
    }

    fn usage() -> &'static str {
        "usage: beringia-capture [--owner SUBSTR | --window-id ID | --title SUBSTR | --all]\n\
                        [--fps N] [--seconds N] [--delay N] [--synthetic] [--list] [--request]\n\
                        [--verbose]\n\
  --all       one stream per on-screen layer-0 window (up to 16 by area); with no --fps the frontmost\n\
              application's windows run at 120 fps and the rest at 60\n\
  --seconds 0 keep capturing until SIGINT/SIGTERM (the product mode); N > 0 runs N seconds\n\
  --delay N   wait N seconds before enumerating windows (a RunAtLoad agent beside its test windows)\n\
  --synthetic patterned frames without ScreenCaptureKit (the ring and the agent only)\n\
  Values outside fps 1..240 or seconds 1..3600 (except 0) fall back to 60.\n\
  exit 0 when at least one frame reached the capture ring"
    }

    fn parse_u32_auto(s: &str) -> u32 {
        if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16).unwrap_or(0)
        } else {
            s.parse().unwrap_or(0)
        }
    }

    pub fn run() -> i32 {
        let mut o = Options {
            window_id: 0,
            owner: None,
            title: None,
            all: false,
            seconds: 60,
            delay: 0,
            fps: 60,
            fps_given: false,
            synthetic: false,
            list_only: false,
            request: false,
            verbose: false,
        };
        let args: Vec<String> = std::env::args().collect();
        let mut i = 1;
        while i < args.len() {
            let a = args[i].as_str();
            match a {
                "--all" => o.all = true,
                "--synthetic" => o.synthetic = true,
                "--list" => o.list_only = true,
                "--request" => o.request = true,
                "--verbose" => o.verbose = true,
                "--help" => {
                    println!("{}", usage());
                    return 0;
                }
                "--window-id" if i + 1 < args.len() => {
                    i += 1;
                    o.window_id = parse_u32_auto(&args[i]);
                }
                "--owner" if i + 1 < args.len() => {
                    i += 1;
                    o.owner = Some(args[i].clone());
                }
                "--title" if i + 1 < args.len() => {
                    i += 1;
                    o.title = Some(args[i].clone());
                }
                "--seconds" if i + 1 < args.len() => {
                    i += 1;
                    o.seconds = args[i].parse().unwrap_or(0);
                }
                "--delay" if i + 1 < args.len() => {
                    i += 1;
                    o.delay = args[i].parse().unwrap_or(0);
                }
                "--fps" if i + 1 < args.len() => {
                    i += 1;
                    o.fps = args[i].parse().unwrap_or(0);
                    o.fps_given = true;
                }
                _ => {
                    eprintln!("beringia-capture: unknown argument {a}");
                    eprintln!("{}", usage());
                    return 2;
                }
            }
            i += 1;
        }
        if o.fps <= 0 || o.fps > 240 {
            o.fps = 60;
        }
        if o.seconds < 0 || o.seconds > 3600 {
            o.seconds = 60;
        }
        if o.delay < 0 || o.delay > 600 {
            o.delay = 0;
        }

        unsafe {
            libc::signal(libc::SIGINT, on_signal as *const () as usize);
            libc::signal(libc::SIGTERM, on_signal as *const () as usize);
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }

        let mode = if o.synthetic {
            "synthetic"
        } else if o.all {
            "all-windows"
        } else {
            "one-window"
        };
        println!(
            "beringia-capture: pid={} user={} exe={} seconds={} fps={} mode={mode}",
            unsafe { libc::getpid() },
            unsafe { libc::geteuid() },
            exe_path(),
            o.seconds,
            o.fps
        );
        let _ = std::io::stdout().flush();

        if o.synthetic {
            let Ok(mut ring) = AgentRing::open(o.verbose) else {
                eprintln!("beringia-capture: no capture ring; --synthetic has nothing to send to");
                return 8;
            };
            if ring.send_hello() != 0 {
                eprintln!("beringia-capture: capture ring {}: HELLO failed", ring.id);
                return 8;
            }
            let sender = Sender::new(o.verbose);
            let s_thr = sender.clone();
            let thr = std::thread::spawn(move || sender_loop(s_thr, Some(ring)));
            let produced = synthetic_run(&sender, &o);
            sender.close();
            let _ = thr.join();
            let sent = sender.sent.load(Ordering::Relaxed);
            println!(
                "beringia-capture: SUMMARY synthetic frames={produced} sent={sent} bytes={} queue_drops={} send_drops={} send_errors={} reopens={} kicks={}",
                sender.bytes_sent.load(Ordering::Relaxed),
                sender.queue_drops.load(Ordering::Relaxed),
                sender.send_drops.load(Ordering::Relaxed),
                sender.send_errors.load(Ordering::Relaxed),
                sender.reopens.load(Ordering::Relaxed),
                sender.kicks.load(Ordering::Relaxed)
            );
            return if sent > 0 { 0 } else { 6 };
        }

        let preflight = i32::from(unsafe { CGPreflightScreenCaptureAccess() });
        let request = if o.request && preflight == 0 {
            i32::from(unsafe { CGRequestScreenCaptureAccess() })
        } else {
            -1
        };
        println!("beringia-capture: TCC preflight={preflight} request={request}");
        if preflight == 0 && request != 1 {
            eprintln!(
                "beringia-capture: no screen recording permission: grant it by path (beringia image patch tcc-grant kTCCServiceScreenCapture ...) or run once with --request"
            );
            return 3;
        }

        if o.delay > 0 {
            let until = now_sec() + o.delay as f64;
            println!("beringia-capture: delaying {} s before enumerating windows", o.delay);
            let _ = std::io::stdout().flush();
            while !STOP.load(Ordering::Relaxed) && now_sec() < until {
                run_loop_slice(0.25);
            }
            if STOP.load(Ordering::Relaxed) {
                return 0;
            }
        }

        let content = match get_shareable_content(10) {
            Ok(c) => c,
            Err(e) if e == "timed out" => {
                eprintln!("beringia-capture: shareable content timed out");
                return 3;
            }
            Err(e) => {
                eprintln!("beringia-capture: shareable content failed: {e}");
                return 3;
            }
        };

        let sel = SelectOptions {
            window_id: o.window_id,
            owner: o.owner.clone(),
            title: o.title.clone(),
            all: o.all,
            cap: CAPTURE_MAX_WINDOWS,
        };
        let windows = unsafe { select_windows(content.as_ptr(), &sel, "beringia-capture") };
        if o.list_only {
            return 0;
        }
        if windows.is_empty() {
            eprintln!("beringia-capture: no matching on-screen layer-0 window");
            return 4;
        }

        let Ok(mut ring) = AgentRing::open(o.verbose) else {
            eprintln!("beringia-capture: no capture ring; the window surfaces cannot be shown");
            return 8;
        };
        if ring.send_hello() != 0 {
            eprintln!("beringia-capture: capture ring {}: HELLO failed", ring.id);
            return 8;
        }
        let sender = Sender::new(o.verbose);
        let front_pid = unsafe { frontmost_pid() };

        let mut slots = Vec::new();
        let mut stream_failures = 0;
        for w in &windows {
            let fps = fps_for_window(&o, w, front_pid);
            if let Some(slot) = start_stream(w, fps, sender.clone(), o.verbose) {
                slots.push(slot);
            } else {
                stream_failures += 1;
            }
        }
        if slots.is_empty() {
            eprintln!("beringia-capture: no stream could start");
            sender.close();
            ring.close();
            return 5;
        }

        let s_thr = sender.clone();
        let thr = std::thread::spawn(move || sender_loop(s_thr, Some(ring)));
        let started = now_sec();
        let deadline = started + o.seconds as f64;
        let mut last_report = started;
        println!(
            "beringia-capture: capturing {} window(s) {}",
            slots.len(),
            if o.seconds > 0 {
                "for the requested time"
            } else {
                "until a signal"
            }
        );
        let _ = std::io::stdout().flush();

        while !STOP.load(Ordering::Relaxed)
            && (o.seconds == 0 || now_sec() < deadline)
            && !sender.ring_dead.load(Ordering::Acquire)
        {
            run_loop_slice(0.25);
            if now_sec() - last_report >= 1.0 {
                watch_windows(&slots);
                let (mut complete, mut other, mut bad) = (0u64, 0u64, 0u64);
                for slot in &slots {
                    complete += slot.state.complete_frames.load(Ordering::Relaxed);
                    other += slot.state.other_frames.load(Ordering::Relaxed);
                    bad += slot.state.bad_frames.load(Ordering::Relaxed);
                }
                println!(
                    "beringia-capture: t={:.0}s sent={} queue_drops={} send_drops={} complete={complete} other={other} bad={bad}",
                    now_sec() - started,
                    sender.sent.load(Ordering::Relaxed),
                    sender.queue_drops.load(Ordering::Relaxed),
                    sender.send_drops.load(Ordering::Relaxed)
                );
                let _ = std::io::stdout().flush();
                last_report = now_sec();
            }
        }

        for slot in &slots {
            if !slot.state.closed.load(Ordering::SeqCst) {
                stop_stream(slot);
            }
        }
        for slot in &slots {
            slot.state.unmap_surface();
        }
        sender.close();
        let _ = thr.join();

        let elapsed = (now_sec() - started).max(0.001);
        let sent = sender.sent.load(Ordering::Relaxed);
        println!(
            "beringia-capture: SUMMARY windows={} sent={sent} bytes={} queue_drops={} send_drops={} send_errors={} reopens={} kicks={} stream_failures={stream_failures} elapsed={elapsed:.1}s avg_fps={:.1}",
            slots.len(),
            sender.bytes_sent.load(Ordering::Relaxed),
            sender.queue_drops.load(Ordering::Relaxed),
            sender.send_drops.load(Ordering::Relaxed),
            sender.send_errors.load(Ordering::Relaxed),
            sender.reopens.load(Ordering::Relaxed),
            sender.kicks.load(Ordering::Relaxed),
            sent as f64 / elapsed
        );
        for slot in &slots {
            println!(
                "beringia-capture: {}: complete={} other={} bad={} lock_failed={} queued={} queue_drops={}",
                slot.state.label,
                slot.state.complete_frames.load(Ordering::Relaxed),
                slot.state.other_frames.load(Ordering::Relaxed),
                slot.state.bad_frames.load(Ordering::Relaxed),
                slot.state.lock_failures.load(Ordering::Relaxed),
                slot.state.queued.load(Ordering::Relaxed),
                slot.state.queue_drops.load(Ordering::Relaxed)
            );
        }
        let _ = AgentRing::kick; // keep helper used in case of future diagnostics
        if sent > 0 {
            0
        } else {
            6
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(macos::run());
}
