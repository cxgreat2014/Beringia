// SPDX-License-Identifier: GPL-2.0-only
//! beringia-windows.exe's loop (crates/windows/README.md): the section beringia-relay writes, opened when it is there
//! and again after the relay restarts; each round, every live surface's newest frame shown (surface 0 in the desktop
//! window, the others in their own windows) and ACKed once shown; the windows' input sent up the control connection;
//! the sound on threads of its own. Closing the desktop window ends it (0).
use crate::control::{Control, Target as ControlTarget};
use crate::desktop::Desktop;
use crate::dump::Dump;
use crate::events::{self, Ev, DESKTOP_CLASS, SURFACE_CLASS};
use crate::fps::end_line;
use crate::input::{self, Held};
use crate::keyhook::KeyHook;
use crate::render::Gpu;
use crate::section::{object_name, Section};
use crate::surfaces::Surfaces;
use crate::{hvsock, sound, vail};
use beringia_abi::beringia_input_event;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_NOREPEAT, VK_F11};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetClientRect, LoadCursorW, MsgWaitForMultipleObjectsEx, PeekMessageW, RegisterClassW,
    TranslateMessage, IDC_ARROW, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, WM_HOTKEY, WM_QUIT, WNDCLASSW,
};

const USAGE: &str = "usage: beringia-windows.exe --instance N --vm GUID [--view-only] [--fps] [--seconds N] \
[--title TEXT] [--no-sound] [--win-key command|windows] [--scroll natural|reverse] [--scroll-speed slow|medium|fast] [--sound-output NAME]
  tests: [--control-tcp HOST:PORT] [--section NAME] [--window-cap N]";

struct Options {
    instance: u32,
    vm: Option<String>,
    view_only: bool,
    fps: bool,
    seconds: u64,
    title: Option<String>,
    no_sound: bool,
    control_tcp: Option<String>,
    section: Option<String>,
    window_cap: usize,
    input: input::Prefs,
    sound_output: Option<String>,
}

fn options() -> Result<Options, String> {
    let mut o = Options {
        instance: 0,
        vm: None,
        view_only: false,
        fps: false,
        seconds: 0,
        title: None,
        no_sound: false,
        control_tcp: None,
        section: None,
        window_cap: 16,
        input: input::Prefs::default(),
        sound_output: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut val = || it.next().ok_or(format!("{a} needs a value"));
        let num = |v: String| v.parse::<u64>().map_err(|_| format!("{v}: not a number"));
        match a.as_str() {
            "--instance" => o.instance = num(val()?)? as u32,
            "--vm" => o.vm = Some(val()?),
            "--view-only" => o.view_only = true,
            "--fps" => o.fps = true,
            "--seconds" => o.seconds = num(val()?)?,
            "--title" => o.title = Some(val()?),
            "--no-sound" => o.no_sound = true,
            "--control-tcp" => o.control_tcp = Some(val()?),
            "--section" => o.section = Some(val()?),
            "--window-cap" => o.window_cap = num(val()?)? as usize,
            "--sound-output" => o.sound_output = Some(val()?).filter(|v| !v.is_empty()),
            "--win-key" => {
                o.input.win_key_command = match val()?.as_str() {
                    "command" => true,
                    "windows" => false,
                    v => return Err(format!("--win-key {v}: command or windows")),
                }
            }
            "--scroll" => {
                o.input.reverse_wheel = match val()?.as_str() {
                    "natural" => false,
                    "reverse" => true,
                    v => return Err(format!("--scroll {v}: natural or reverse")),
                }
            }
            "--scroll-speed" => {
                o.input.wheel_scale = match val()?.as_str() {
                    "slow" => 0.5,
                    "medium" => 1.0,
                    "fast" => 2.0,
                    v => return Err(format!("--scroll-speed {v}: slow, medium or fast")),
                }
            }
            _ => return Err(format!("{a}: unknown")),
        }
    }
    if o.instance > 999 || !(1..=16).contains(&o.window_cap) {
        return Err("--instance 0..999, --window-cap 1..16".into());
    }
    if o.vm.as_deref().is_some_and(|v| hvsock::parse_guid(v).is_none()) {
        return Err("--vm: not a GUID (wslinfo --vm-id)".into());
    }
    if o.control_tcp.is_none() && o.vm.is_none() {
        return Err("--vm is needed (or --control-tcp for a test)".into());
    }
    Ok(o)
}

fn register(instance: HINSTANCE) {
    // SAFETY: the two window classes and their procedures
    unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        for (name, proc_) in [
            (SURFACE_CLASS, events::surface_proc as _),
            (DESKTOP_CLASS, events::desktop_proc as _),
        ] {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc_),
                hInstance: instance,
                lpszClassName: name,
                hCursor: cursor,
                ..Default::default()
            };
            RegisterClassW(&wc);
        }
    }
}

fn client(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    // SAFETY: the window's client area
    let _ = unsafe { GetClientRect(hwnd, &mut r) };
    ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)
}

/// Input from the windows, as records for macOS.
struct Input {
    held: Held,
    hook: KeyHook,
    off: bool, // --view-only
    prefs: input::Prefs,
}

impl Input {
    /// One event's records, with the surface they were aimed at.
    fn event(&mut self, e: &Ev, desktop: &Desktop, surfaces: &mut Surfaces) -> Vec<(u32, beringia_input_event)> {
        let display = desktop.guest.unwrap_or((1920, 1080));
        // where a client point of `hwnd` is on the HID axes, and which surface it is
        let place = |hwnd: HWND, x: i32, y: i32| -> Option<(u32, (u32, u32))> {
            if hwnd == desktop.hwnd {
                let g = desktop.guest?;
                Some((0, input::map_pointer((x, y), client(hwnd), g)))
            } else {
                let w = surfaces.by_hwnd(hwnd).filter(|w| !w.closed)?;
                Some((w.id, input::map_surface_point((x, y), w.origin, display)))
            }
        };
        let surface_of = |hwnd: HWND| -> Option<u32> {
            if hwnd == desktop.hwnd {
                Some(0)
            } else {
                surfaces.by_hwnd(hwnd).filter(|w| !w.closed).map(|w| w.id)
            }
        };
        let mut out = Vec::new();
        match *e {
            Ev::Pointer { hwnd, x, y } => {
                if let Some((s, xy)) = place(hwnd, x, y) {
                    out.push((s, input::pointer(Some(xy), Some(self.held.buttons()))));
                }
            }
            Ev::Button { hwnd, x, y, bit, down } => {
                let b = self.held.button(bit, down);
                if let Some((s, xy)) = place(hwnd, x, y) {
                    out.push((s, input::pointer(Some(xy), Some(b))));
                }
            }
            Ev::Poke { hwnd, kind, x, y } => {
                let b = match kind {
                    1 => self.held.button(1, true),
                    2 => self.held.button(1, false),
                    _ => self.held.buttons(),
                };
                if let Some((s, xy)) = place(hwnd, x, y) {
                    return vec![(s, input::pointer(Some(xy), Some(b)))]; // even with --view-only
                }
            }
            Ev::Wheel { hwnd, dx, dy } => {
                if let Some(s) = surface_of(hwnd) {
                    let (dx, dy) = self.prefs.wheel(dx, dy);
                    out.push((s, input::scroll(dx, dy)));
                }
            }
            Ev::Key {
                hwnd, scan, ext, down, ..
            } => {
                let usage = input::hid_usage(scan, ext);
                if !self.prefs.passes(usage) {
                    return out;
                }
                if let (Some(s), Some(r)) = (surface_of(hwnd), self.held.key(usage, down)) {
                    out.push((s, r));
                }
            }
            Ev::Focus { hwnd, on } => {
                if hwnd == desktop.hwnd && self.prefs.win_key_command {
                    self.hook.focus(on.then_some(hwnd));
                }
                if !on {
                    let s = surface_of(hwnd).unwrap_or(0);
                    out.extend(self.held.release_all().into_iter().map(|r| (s, r)));
                }
            }
            _ => {}
        }
        if self.off {
            out.clear();
        }
        out
    }
}

fn now_s(t0: Instant) -> f64 {
    t0.elapsed().as_secs_f64()
}

pub fn main() -> i32 {
    let o = match options() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("beringia-windows: {e}\n{USAGE}");
            return 2;
        }
    };
    if !hvsock::start() {
        eprintln!("beringia-windows: WSAStartup failed");
        return 1;
    }
    // SAFETY: process-wide settings: 1 ms timer resolution, Per-Monitor V2 DPI awareness (client coordinates in pixels)
    unsafe {
        timeBeginPeriod(1);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    // SAFETY: this module's handle
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map(|m| m.into()).unwrap_or_default();
    register(instance);
    let n = o.instance;
    let name = o.section.clone().unwrap_or_else(|| {
        let s = if n > 0 {
            format!("beringia-vail2-{n}")
        } else {
            "beringia-vail2".into()
        };
        object_name(o.vm.as_deref().unwrap_or(""), &s)
    });
    let title = o.title.clone().unwrap_or(if n > 0 {
        format!("Beringia {n}")
    } else {
        "Beringia".into()
    });
    let gpu = match Gpu::new() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("beringia-windows: {e}");
            return 1;
        }
    };
    let mut desktop = match Desktop::create(instance, &title, n, !o.view_only) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("beringia-windows: {e}");
            return 1;
        }
    };
    let target = match (&o.control_tcp, &o.vm) {
        (Some(t), _) => ControlTarget::Tcp(t.clone()),
        (None, Some(vm)) => ControlTarget::Hv {
            vm: hvsock::parse_guid(vm).unwrap(),
            port: 47839 + n,
        },
        (None, None) => unreachable!(),
    };
    let mut control = Control::start(target);
    let quit = Arc::new(AtomicBool::new(false));
    if let (false, Some(vm)) = (o.no_sound, o.vm.as_deref()) {
        let so = sound::win::Options {
            vm: hvsock::parse_guid(vm).unwrap(),
            port: 47851 + n,
            target_ms: 40,
            max_ms: 150,
            idle_exit: 10,
            device: o.sound_output.clone(),
        };
        let q = quit.clone();
        std::thread::spawn(move || sound::win::run(so, q));
    }
    // SAFETY: Alt+F11 for this thread (the window surfaces are hidden then; it must still reach the program)
    let hotkey = unsafe { RegisterHotKey(None, 1, MOD_ALT | MOD_NOREPEAT, VK_F11.0 as u32) }.is_ok();
    println!(
        "beringia-windows: section {name}, instance {n}, {}",
        if o.view_only { "view only" } else { "input on" }
    );

    let mut surfaces = Surfaces::new(instance, o.window_cap);
    let mut inp = Input {
        held: Held::default(),
        hook: KeyHook::default(),
        off: o.view_only,
        prefs: o.input,
    };
    let mut dump = Dump::from_env();
    let mut section: Option<Section> = None;
    let mut next_open = Instant::now();
    let mut said = String::new();
    let t0 = Instant::now();
    let mut result = 0;
    'run: loop {
        // SAFETY: this thread's messages
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'run;
                }
                if msg.message == WM_HOTKEY && msg.wParam.0 == 1 {
                    surfaces.toggle();
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        for e in events::take() {
            match e {
                Ev::AltF11 => surfaces.toggle(),
                Ev::Close { hwnd } => surfaces.close(hwnd),
                Ev::Size { hwnd } if hwnd == desktop.hwnd => desktop.resized(&gpu),
                _ => {
                    for (s, r) in inp.event(&e, &desktop, &mut surfaces) {
                        control.input(s, r);
                    }
                }
            }
        }
        if section.as_ref().is_some_and(|s| s.view().stopped()) {
            println!("beringia-windows: the section was stopped (the relay ended)");
            section = None;
            surfaces.retain(&[]);
            // the next relay takes the same section over (crates/relay/src/section.rs): open it again later, not on
            // every frame, so that a stopped section is not held open in a loop
            next_open = Instant::now() + Duration::from_millis(500);
        }
        if section.is_none() && Instant::now() >= next_open {
            match Section::open(&name) {
                Ok(s) => {
                    println!(
                        "beringia-windows: section open: {} bytes, {} surfaces",
                        s.view().bytes(),
                        s.view().live().len()
                    );
                    section = Some(s);
                    said.clear();
                }
                Err(e) => {
                    if e != said {
                        eprintln!("beringia-windows: waiting for the section: {e}");
                        said = e;
                    }
                    next_open = Instant::now() + Duration::from_millis(250);
                }
            }
        }
        if let Some(sec) = section.as_ref() {
            let view = sec.view();
            let live = view.live();
            for &(i, id) in &live {
                let Some(s) = view.latest(i) else { continue };
                let shown = if id == vail::DESKTOP {
                    desktop.show(&gpu, view, &s, now_s(t0)).inspect(|&ok| {
                        if let (true, Some(d)) = (ok, dump.as_mut()) {
                            d.shown(view.pixels(&s), s.width, s.height, s.stride);
                        }
                    })
                } else {
                    match surfaces.ensure(&gpu, &s) {
                        Ok(Some(k)) => surfaces.show(&gpu, k, view, &s),
                        Ok(None) => Ok(false),
                        Err(e) => Err(e),
                    }
                };
                match shown {
                    Ok(true) => {
                        // ACK only what was presented, once
                        control.ack(id, s.frame, s.epoch);
                    }
                    Ok(false) => {}
                    Err(e) => {
                        eprintln!("beringia-windows: surface {id}: {e}");
                        result = 1;
                        break 'run;
                    }
                }
            }
            let ids: Vec<u32> = live.iter().map(|&(_, id)| id).filter(|&id| id != 0).collect();
            surfaces.retain(&ids);
        }
        if let Some(d) = dump.as_mut() {
            d.tick();
        }
        if let Some(r) = desktop.tick(now_s(t0)) {
            if o.fps {
                println!("beringia-windows: {r:.1} fps");
            }
        }
        if o.seconds > 0 && t0.elapsed() >= Duration::from_secs(o.seconds) {
            break;
        }
        // SAFETY: wait for a message or 1 ms (the section has no doorbell: it is looked at every millisecond)
        unsafe { MsgWaitForMultipleObjectsEx(None, 1, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    }
    let now = now_s(t0);
    println!("{}", end_line(desktop.meter.frames, desktop.meter.seconds(now)));
    for w in surfaces.wins() {
        println!(
            "beringia-windows: surface {} shown {} closed {}",
            w.id, w.shown, w.closed as u32
        );
    }
    println!(
        "beringia-windows: summary created={} rebuilt={} evicted={} rejected={} closed={} acks={} inputs={} dropped={} \
         control_connects={} hidden={}",
        surfaces.created,
        surfaces.rebuilt,
        surfaces.evicted,
        surfaces.rejected,
        surfaces.closed,
        control.acks,
        control.inputs,
        control.dropped,
        control.connects.load(Ordering::Relaxed),
        surfaces.hidden as u32
    );
    quit.store(true, Ordering::Relaxed);
    // SAFETY: undo the process-wide settings
    unsafe {
        if hotkey {
            let _ = UnregisterHotKey(None, 1);
        }
        timeEndPeriod(1);
    }
    result
}
