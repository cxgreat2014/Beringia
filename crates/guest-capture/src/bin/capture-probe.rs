// SPDX-License-Identifier: GPL-2.0-only
//! capture-probe — Route C's first gate: one-window ScreenCaptureKit stream inside the hosted macOS.
//! Replaces tools/macos/capture-probe.m (migration step 7).

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("capture-probe: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
mod macos {
    use beringia_guest_capture::ring::{fnv1a, FNV_BASIS};
    use beringia_guest_capture::sck::mac::*;
    use beringia_guest_capture::sck::{
        status_name, SelectOptions, SC_FRAME_STATUS_BLANK, SC_FRAME_STATUS_COMPLETE, SC_FRAME_STATUS_IDLE,
        SC_FRAME_STATUS_STARTED, SC_FRAME_STATUS_STOPPED, SC_STREAM_OUTPUT_TYPE_SCREEN,
    };
    use beringia_guest_capture::start::{capture_start_with_retries, CaptureStartResult};
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, NSObject};
    use objc2::{class, define_class, msg_send, AnyThread, DefinedClass};
    use std::ffi::c_void;
    use std::io::Write;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Default, Clone)]
    struct ProbeStats {
        frames: i64,
        complete: i64,
        idle: i64,
        blank: i64,
        started: i64,
        stopped: i64,
        other: i64,
        no_surface: i64,
        lock_failed: i64,
        last_seed: u64,
        seed_changes: i64,
        last_dirty: i64,
        sampled: bool,
        last_report: f64,
        last_report_frames: i64,
        best_fps: f64,
    }

    struct DelegateState {
        stats: Mutex<ProbeStats>,
        verbose: bool,
        stopped_with_error: AtomicBool,
    }

    struct DelegateIvars {
        state: Arc<DelegateState>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[ivars = DelegateIvars]
        struct ProbeOutput;

        impl ProbeOutput {
            #[unsafe(method(stream:didStopWithError:))]
            fn stream_did_stop(&self, _stream: *mut AnyObject, error: *mut AnyObject) {
                self.ivars().state.stopped_with_error.store(true, Ordering::SeqCst);
                let (d, dom, code) = unsafe { format_nserror(error) };
                eprintln!("capture-probe: stream stopped: {d} ({dom} {code})");
            }

            #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
            fn stream_did_output(&self, _stream: *mut AnyObject, sample: Ref, kind: isize) {
                if kind != SC_STREAM_OUTPUT_TYPE_SCREEN {
                    return;
                }
                let st = &self.ivars().state;
                let mut s = st.stats.lock().unwrap();
                s.frames += 1;

                let attachments = unsafe { CMSampleBufferGetSampleAttachmentsArray(sample, false) };
                let info = if !attachments.is_null() && unsafe { CFArrayGetCount(attachments) } > 0 {
                    unsafe { CFArrayGetValueAtIndex(attachments, 0) }
                } else {
                    ptr::null()
                };
                let status = unsafe { sample_status(info) };
                match status {
                    SC_FRAME_STATUS_COMPLETE => s.complete += 1,
                    SC_FRAME_STATUS_IDLE => s.idle += 1,
                    SC_FRAME_STATUS_BLANK => s.blank += 1,
                    SC_FRAME_STATUS_STARTED => s.started += 1,
                    SC_FRAME_STATUS_STOPPED => s.stopped += 1,
                    _ => s.other += 1,
                }
                let dirty = unsafe { sample_dirty_rect_count(info) };

                let pixels = unsafe { CMSampleBufferGetImageBuffer(sample) };
                let surface = if !pixels.is_null() {
                    unsafe { CVPixelBufferGetIOSurface(pixels) }
                } else {
                    ptr::null()
                };
                let (mut width, mut height, mut bpr, mut seed, mut sid) = (0u32, 0u32, 0u32, 0u32, 0u32);
                let mut row_hash = 0u64;
                let mut locked: i32 = -1;

                if surface.is_null() {
                    s.no_surface += 1;
                } else {
                    unsafe {
                        sid = IOSurfaceGetID(surface);
                        seed = IOSurfaceGetSeed(surface);
                        width = IOSurfaceGetWidth(surface) as u32;
                        height = IOSurfaceGetHeight(surface) as u32;
                        bpr = IOSurfaceGetBytesPerRow(surface) as u32;
                    }
                    if seed as u64 != s.last_seed {
                        s.seed_changes += 1;
                        s.last_seed = seed as u64;
                    }
                    let r = unsafe { IOSurfaceLock(surface, KIOSURFACE_LOCK_READ_ONLY, ptr::null_mut()) };
                    if r != 0 {
                        s.lock_failed += 1;
                        locked = r;
                    } else {
                        let base = unsafe { IOSurfaceGetBaseAddress(surface) };
                        let span = (bpr as usize).min(256);
                        if !base.is_null() && span > 0 && height > 0 {
                            let row0 = unsafe { std::slice::from_raw_parts(base, span) };
                            let rowm = unsafe {
                                std::slice::from_raw_parts(base.add((height / 2) as usize * bpr as usize), span)
                            };
                            let h0 = fnv1a(FNV_BASIS, row0);
                            let h1 = fnv1a(FNV_BASIS, rowm);
                            row_hash = h0 ^ h1.wrapping_mul(31);
                            if status == SC_FRAME_STATUS_COMPLETE && !s.sampled && width >= 16 {
                                let a = unsafe { std::slice::from_raw_parts(base, 4) };
                                let b = unsafe { std::slice::from_raw_parts(base.add(40), 4) };
                                let m = unsafe {
                                    std::slice::from_raw_parts(
                                        base.add((height / 2) as usize * bpr as usize + (width / 2) as usize * 4),
                                        8,
                                    )
                                };
                                println!(
                                    "capture-probe: sample (0,0)={:02x}{:02x}{:02x}{:02x} (10,0)={:02x}{:02x}{:02x}{:02x} mid={:02x}{:02x}{:02x}{:02x} mid+1={:02x}{:02x}{:02x}{:02x}",
                                    a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3],
                                    m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7]
                                );
                                s.sampled = true;
                            }
                        }
                        unsafe {
                            IOSurfaceUnlock(surface, KIOSURFACE_LOCK_READ_ONLY, ptr::null_mut());
                        }
                        locked = 0;
                    }
                }
                s.last_dirty = dirty;
                if st.verbose || s.complete <= 3 {
                    println!(
                        "capture-probe: frame {} status={} ios={sid} seed={seed} {width}x{height} bpr={bpr} rows={row_hash:016x} dirty={dirty} lock={locked}",
                        s.frames,
                        status_name(status)
                    );
                }
                let t = now_sec();
                if s.last_report == 0.0 {
                    s.last_report = t;
                }
                if t - s.last_report >= 1.0 {
                    let fps = (s.frames - s.last_report_frames) as f64 / (t - s.last_report);
                    if fps > s.best_fps {
                        s.best_fps = fps;
                    }
                    println!(
                        "capture-probe: t={t:.0}s fps={fps:.1} frames={} complete={} idle={} blank={} started={} stopped={} other={} seed_changes={}",
                        s.frames, s.complete, s.idle, s.blank, s.started, s.stopped, s.other, s.seed_changes
                    );
                    s.last_report = t;
                    s.last_report_frames = s.frames;
                }
                let _ = std::io::stdout().flush();
            }
        }
    );

    impl ProbeOutput {
        fn new(state: Arc<DelegateState>) -> Retained<Self> {
            let this = Self::alloc().set_ivars(DelegateIvars { state });
            unsafe { msg_send![super(this), init] }
        }
    }

    struct Options {
        window_id: u32,
        owner: Option<String>,
        title: Option<String>,
        seconds: i32,
        fps: i32,
        width: usize,
        height: usize,
        list_only: bool,
        request: bool,
        verbose: bool,
        delay: i32,
        start_timeout: i32,
        start_attempts: i32,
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
            seconds: 60,
            fps: 60,
            width: 0,
            height: 0,
            list_only: false,
            request: false,
            verbose: false,
            delay: 0,
            start_timeout: 45,
            start_attempts: 2,
        };
        let args: Vec<String> = std::env::args().collect();
        let mut i = 1;
        while i < args.len() {
            let a = args[i].as_str();
            match a {
                "--list" => o.list_only = true,
                "--request" => o.request = true,
                "--verbose" => o.verbose = true,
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
                "--fps" if i + 1 < args.len() => {
                    i += 1;
                    o.fps = args[i].parse().unwrap_or(0);
                }
                "--width" if i + 1 < args.len() => {
                    i += 1;
                    o.width = parse_u32_auto(&args[i]) as usize;
                }
                "--height" if i + 1 < args.len() => {
                    i += 1;
                    o.height = parse_u32_auto(&args[i]) as usize;
                }
                "--delay" if i + 1 < args.len() => {
                    i += 1;
                    o.delay = args[i].parse().unwrap_or(0);
                }
                "--start-timeout" if i + 1 < args.len() => {
                    i += 1;
                    o.start_timeout = args[i].parse().unwrap_or(0);
                }
                "--start-attempts" if i + 1 < args.len() => {
                    i += 1;
                    o.start_attempts = args[i].parse().unwrap_or(0);
                }
                _ => {
                    eprintln!("capture-probe: unknown argument {a}");
                    return 2;
                }
            }
            i += 1;
        }
        if o.fps <= 0 || o.fps > 240 {
            o.fps = 60;
        }
        if o.seconds <= 0 || o.seconds > 3600 {
            o.seconds = 60;
        }
        if o.start_timeout < 1 || o.start_timeout > 300 {
            o.start_timeout = 45;
        }
        if o.start_attempts < 1 || o.start_attempts > 5 {
            o.start_attempts = 2;
        }

        let pid = unsafe { libc::getpid() };
        let uid = unsafe { libc::geteuid() };
        println!(
            "capture-probe: pid={pid} user={uid} exe={} seconds={} fps={}",
            exe_path(),
            o.seconds,
            o.fps
        );
        let preflight = i32::from(unsafe { CGPreflightScreenCaptureAccess() });
        let req = if o.request {
            i32::from(unsafe { CGRequestScreenCaptureAccess() })
        } else {
            -1
        };
        println!("capture-probe: TCC preflight={preflight} request={req}");
        let _ = std::io::stdout().flush();

        if o.delay > 0 {
            println!("capture-probe: delay {} s", o.delay);
            let _ = std::io::stdout().flush();
            unsafe { libc::sleep(o.delay as u32) };
        }

        let content = match get_shareable_content(10) {
            Ok(c) => c,
            Err(e) if e == "timed out" => {
                eprintln!("capture-probe: shareable content timed out");
                return 3;
            }
            Err(e) => {
                eprintln!("capture-probe: shareable content failed: {e}");
                return 3;
            }
        };

        let sel = SelectOptions {
            window_id: o.window_id,
            owner: o.owner.clone(),
            title: o.title.clone(),
            all: false,
            cap: 1,
        };
        let matches = unsafe { select_windows(content.as_ptr(), &sel, "capture-probe") };
        if o.list_only {
            return 0;
        }
        let Some(window) = matches.into_iter().next() else {
            eprintln!("capture-probe: no matching window");
            return 4;
        };
        println!(
            "capture-probe: selected id={} owner='{}' title='{}' {:.0}x{:.0}",
            window.window_id, window.owner, window.title, window.frame.size.width, window.frame.size.height
        );

        let Some(setup) = (unsafe { stream_setup(&window, o.fps, o.width, o.height) }) else {
            eprintln!("capture-probe: cannot build the stream setup");
            return 5;
        };
        println!(
            "capture-probe: filter scale={:.2} content={:.0}x{:.0} output={}x{} format=BGRA",
            setup.scale, setup.content_rect.size.width, setup.content_rect.size.height, setup.width, setup.height
        );

        unsafe {
            let mode = CGDisplayCopyDisplayMode(CGMainDisplayID());
            if !mode.is_null() {
                println!(
                    "capture-probe: display {}x{} refresh={:.2} Hz",
                    CGDisplayModeGetWidth(mode),
                    CGDisplayModeGetHeight(mode),
                    CGDisplayModeGetRefreshRate(mode)
                );
                CFRelease(mode);
            }
        }
        let _ = std::io::stdout().flush();

        let queue = create_serial_queue("org.beringia.capture-probe");
        let mut live_stream: Option<RetainedPtr> = None;
        let mut live_output: Option<(Retained<ProbeOutput>, Arc<DelegateState>)> = None;
        let mut last_attempt = 0;

        let start_result = capture_start_with_retries(
            || {
                let state = Arc::new(DelegateState {
                    stats: Mutex::new(ProbeStats::default()),
                    verbose: o.verbose,
                    stopped_with_error: AtomicBool::new(false),
                });
                let output = ProbeOutput::new(state.clone());
                let out_ptr = Retained::as_ptr(&output) as *mut AnyObject;
                let stream = unsafe {
                    let alloc: *mut AnyObject = msg_send![class!(SCStream), alloc];
                    let s: *mut AnyObject = msg_send![
                        alloc,
                        initWithFilter: setup.filter.as_ptr(),
                        configuration: setup.config.as_ptr(),
                        delegate: out_ptr
                    ];
                    if s.is_null() {
                        eprintln!("capture-probe: SCStream init returned nil");
                        return CaptureStartResult::Error;
                    }
                    RetainedPtr(s)
                };
                let mut err: *mut AnyObject = ptr::null_mut();
                let added: Bool = unsafe {
                    msg_send![
                        stream.as_ptr(),
                        addStreamOutput: out_ptr,
                        type: SC_STREAM_OUTPUT_TYPE_SCREEN,
                        sampleHandlerQueue: queue,
                        error: &mut err
                    ]
                };
                if !added.as_bool() {
                    let (d, dom, code) = unsafe { format_nserror(err) };
                    eprintln!("capture-probe: addStreamOutput failed: {d} ({dom} {code})");
                    return CaptureStartResult::Error;
                }
                let sema = unsafe { dispatch_semaphore_create(0) };
                let err_box: Arc<Mutex<Option<(String, String, isize)>>> = Arc::new(Mutex::new(None));
                let err_cb = err_box.clone();
                let sema_addr = sema as usize;
                let block = RcBlock::new(move |e: *mut AnyObject| {
                    if !e.is_null() {
                        *err_cb.lock().unwrap() = Some(unsafe { format_nserror(e) });
                    }
                    unsafe {
                        dispatch_semaphore_signal(sema_addr as *mut c_void);
                    }
                });
                let timed_out = unsafe {
                    let _: () = msg_send![stream.as_ptr(), startCaptureWithCompletionHandler: &*block];
                    let rc = dispatch_semaphore_wait(
                        sema,
                        dispatch_time(DISPATCH_TIME_NOW, o.start_timeout as i64 * NSEC_PER_SEC),
                    );
                    dispatch_release(sema);
                    rc != 0
                };
                if timed_out {
                    let stop_sema = unsafe { dispatch_semaphore_create(0) };
                    let sa = stop_sema as usize;
                    let sb = RcBlock::new(move |_e: *mut AnyObject| unsafe {
                        dispatch_semaphore_signal(sa as *mut c_void);
                    });
                    unsafe {
                        let _: () = msg_send![stream.as_ptr(), stopCaptureWithCompletionHandler: &*sb];
                        dispatch_semaphore_wait(stop_sema, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
                        dispatch_release(stop_sema);
                    }
                    return CaptureStartResult::Timeout;
                }
                if let Some((d, dom, code)) = err_box.lock().unwrap().take() {
                    eprintln!("capture-probe: startCapture failed: {d} ({dom} {code})");
                    return CaptureStartResult::Error;
                }
                live_stream = Some(stream);
                live_output = Some((output, state));
                CaptureStartResult::Ok
            },
            |attempt, res| {
                last_attempt = attempt;
                let name = match res {
                    CaptureStartResult::Ok => "started",
                    CaptureStartResult::Timeout => "timed out",
                    CaptureStartResult::Error => "failed",
                };
                println!(
                    "capture-probe: start attempt {attempt}/{}: {name} ({}s)",
                    o.start_attempts, o.start_timeout
                );
                let _ = std::io::stdout().flush();
            },
            o.start_attempts,
        );

        if start_result == CaptureStartResult::Timeout {
            eprintln!(
                "capture-probe: startCapture failed: timed out after {} attempts",
                o.start_attempts
            );
            return 5;
        }
        if start_result != CaptureStartResult::Ok {
            return 5;
        }

        let stream = live_stream.unwrap();
        let (_output, state) = live_output.unwrap();
        println!(
            "capture-probe: capture started (attempt {last_attempt}), running {} s",
            o.seconds
        );
        let _ = std::io::stdout().flush();

        let run_started = now_sec();
        let deadline = run_started + o.seconds as f64;
        while now_sec() < deadline && !state.stopped_with_error.load(Ordering::SeqCst) {
            run_loop_slice(0.25);
        }

        let stop_sema = unsafe { dispatch_semaphore_create(0) };
        let sa = stop_sema as usize;
        let stop_block = RcBlock::new(move |e: *mut AnyObject| {
            if !e.is_null() {
                let (d, _, _) = unsafe { format_nserror(e) };
                eprintln!("capture-probe: stopCapture: {d}");
            }
            unsafe {
                dispatch_semaphore_signal(sa as *mut c_void);
            }
        });
        unsafe {
            let _: () = msg_send![stream.as_ptr(), stopCaptureWithCompletionHandler: &*stop_block];
            if dispatch_semaphore_wait(stop_sema, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) != 0 {
                eprintln!("capture-probe: stopCapture timed out");
            }
            dispatch_release(stop_sema);
            dispatch_release(queue);
        }

        let s = state.stats.lock().unwrap().clone();
        let elapsed = (now_sec() - run_started).max(0.001);
        println!(
            "capture-probe: SUMMARY frames={} complete={} idle={} blank={} started={} stopped={} other={} seed_changes={} no_surface={} lock_failed={} avg_fps={:.1} best_fps={:.1} last_dirty={} stoppedWithError={}",
            s.frames,
            s.complete,
            s.idle,
            s.blank,
            s.started,
            s.stopped,
            s.other,
            s.seed_changes,
            s.no_surface,
            s.lock_failed,
            s.frames as f64 / elapsed,
            s.best_fps,
            s.last_dirty,
            i32::from(state.stopped_with_error.load(Ordering::SeqCst))
        );
        if s.frames > 0 {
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
