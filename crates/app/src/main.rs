// SPDX-License-Identifier: GPL-2.0-only
//! beringia-ui.exe: the window. Everything it shows is the library's (lib.rs); here only the window's creation, the
//! system backdrop (the glass), one instance at a time, the tray icon with its panel, the status pill and the window
//! commands of the title area.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use beringia_app::app::App;
use beringia_app::backend::wsl::{WslBackend, WslCommand};
use beringia_app::chrome::WindowCmd;
use beringia_app::instance::{claim, Claim};
use beringia_app::model::machine::Power;
use beringia_app::theme;
use beringia_app::tray::pill;
use egui::{ViewportBuilder, ViewportCommand, ViewportId};

struct Window {
    app: App,
    maximised: bool,
    /// a second launch asked for the window
    raise: Arc<AtomicBool>,
    /// the backend addresses WSL's default distribution, as on a machine without the runtime's own; once the
    /// first-run install has made that one, a new backend addresses it (`follow_install`)
    default_distro: bool,
    /// wakes the window from the backend's threads
    ctx: egui::Context,
    #[cfg(windows)]
    tray: Option<beringia_app::tray::icon::Tray>,
    /// the tray panel is open, anchored at this point (logical pixels)
    panel_at: Option<egui::Pos2>,
}

impl Window {
    fn new(cc: &eframe::CreationContext<'_>, raise: Arc<AtomicBool>) -> Self {
        // beringia in WSL: BERINGIA_WSL_DISTRO, else the runtime's distribution (Beringia) when there is one, else WSL's
        // default distribution (a development machine); BERINGIA_CLI (default: beringia)
        #[cfg(windows)]
        let runtime = || {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("wsl.exe")
                .args(["-l", "-q"])
                .creation_flags(0x0800_0000)
                .output()
                .ok()
                .filter(|o| beringia_app::backend::wsl::lists_runtime_distro(&o.stdout))
                .map(|_| beringia_app::backend::wsl::RUNTIME_DISTRO.to_string())
        };
        #[cfg(not(windows))]
        let runtime = || None::<String>;
        let cmd = WslCommand {
            distro: std::env::var("BERINGIA_WSL_DISTRO")
                .ok()
                .filter(|d| !d.is_empty())
                .or_else(runtime),
            cli: std::env::var("BERINGIA_CLI").unwrap_or_else(|_| "beringia".into()),
        };
        let default_distro = cmd.distro.is_none();
        let backend = WslBackend::new(cmd);
        // the backend's threads wake the window when they have news
        let ctx = cc.egui_ctx.clone();
        backend.set_waker(move || ctx.request_repaint());
        let mut app = App::new(Box::new(backend));
        app.state.start_at_sign_in = beringia_app::autostart::launched_at_sign_in(std::env::args().skip(1));
        // language, light or dark, the pill, developer mode: as the user left them
        if let Some(p) = beringia_app::prefs_file::path() {
            app.keep_prefs(p);
        }
        // the last picture of macOS, for the off state
        app.model.preview = beringia_app::preview::last_screen_path().and_then(|p| beringia_app::preview::load_png(&p));
        #[cfg(windows)]
        configure_win32_taskbar_icon(cc);
        app.state.backdrop = backdrop(cc);
        #[cfg(windows)]
        let tray = {
            let s = beringia_app::i18n::t(app.state.lang);
            beringia_app::tray::icon::Tray::new("Beringia", s.tray_open, s.quit)
        };
        Window {
            app,
            maximised: false,
            raise,
            default_distro,
            ctx: cc.egui_ctx.clone(),
            #[cfg(windows)]
            tray,
            panel_at: None,
        }
    }

    fn show_main(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Tray clicks and menu choices; the icon's dot follows macOS's state.
    #[cfg(windows)]
    fn tray(&mut self, ctx: &egui::Context) {
        use beringia_app::tray::icon::TrayCmd;
        let s = beringia_app::i18n::t(self.app.state.lang);
        let (state, lit) = beringia_app::app::power_text(s, &self.app.model);
        let Some(tray) = self.tray.as_mut() else { return };
        tray.update(lit, &format!("Beringia · {state}"));
        for cmd in tray.poll() {
            match cmd {
                TrayCmd::Panel { x, y } => {
                    let ppp = ctx.pixels_per_point();
                    self.panel_at = match self.panel_at {
                        Some(_) => None,
                        None => {
                            let [w, h] = beringia_app::tray::panel::SIZE;
                            Some(egui::pos2(x as f32 / ppp - w, y as f32 / ppp - h - 10.0))
                        }
                    }
                }
                TrayCmd::OpenWindow => self.show_main(ctx),
                TrayCmd::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
    }
}

/// Bind the Control Panel HWND to explicit `Beringia.App` AppUserModelID and apply the embedded `beringia.ico`
/// (with PNG fallback) via `WM_SETICON` + `GCLP_HICON` so Windows 11 Taskbar always displays the crisp Beringia icon
/// directly instead of any stale Explorer `.exe` icon cache entry.
#[cfg(windows)]
fn configure_win32_taskbar_icon(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HINSTANCE, HWND};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{LoadIconW, SetClassLongPtrW, GCLP_HICON, GCLP_HICONSM};

    let Ok(handle) = cc.window_handle() else { return };
    let RawWindowHandle::Win32(w) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(w.hwnd.get() as *mut _);
    beringia_windows::pieces::set_window_app_user_model_id(hwnd, "Beringia.App");
    // SAFETY: load our embedded resource icon (id 1) or decode WINDOW_PNG and bind it to our own HWND/class.
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        let hicon = match LoadIconW(Some(inst), PCWSTR(1 as _)) {
            Ok(h) if !h.is_invalid() => h,
            _ => match beringia_windows::pieces::hicon_from_png(beringia_icon::WINDOW_PNG) {
                Some(owned) => {
                    let h = owned.0;
                    std::mem::forget(owned); // process-lifetime window icon
                    h
                }
                None => return,
            },
        };
        beringia_windows::pieces::apply_window_icon(hwnd, hicon);
        SetClassLongPtrW(hwnd, GCLP_HICON, hicon.0 as isize);
        SetClassLongPtrW(hwnd, GCLP_HICONSM, hicon.0 as isize);
    }
}

/// The glass behind the window: the desktop blurred under the system's tint (Acrylic), the window's own translucent
/// fill over it (the canvas's rgba(246,247,250,.72) window over a blurred desktop, as macOS draws it). It needs a
/// window whose pixels keep their alpha: OpenGL's (winit makes the window's alpha count with DWM's blur-behind).
/// wgpu's DX12 swapchain from the window is opaque (wgpu-hal 30 dx12/adapter.rs), and the one from a DirectComposition
/// visual was measured opaque white underneath on 2026-12-15 (r0 fidelity-plan.md task 1); with wgpu the window
/// paints the canvas's solid ground instead (false).
#[cfg(windows)]
fn backdrop(cc: &eframe::CreationContext<'_>) -> bool {
    if cc.gl.is_none() {
        log::warn!("not OpenGL: no glass, the window paints its ground");
        return false;
    }
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };
    use windows::Win32::UI::Controls::MARGINS;
    use windows::Win32::UI::Shell::SetWindowSubclass;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, WS_SYSMENU,
    };
    let Ok(handle) = cc.window_handle() else { return false };
    let RawWindowHandle::Win32(w) = handle.as_raw() else {
        return false;
    };
    let hwnd = HWND(w.hwnd.get() as *mut _);
    // Acrylic: what is behind the window shows through, blurred, under the system's own tint; Mica only takes the
    // wallpaper's tint. The system rounds the window (and so its backdrop) itself.
    let kind = DWMSBT_TRANSIENTWINDOW;
    let corners = DWMWCP_ROUND;
    // SAFETY: hwnd is this process's live window; the attributes' values are a DWM_WINDOW_CORNER_PREFERENCE and a
    // DWM_SYSTEMBACKDROP_TYPE; the style is the window's own less one bit.
    unsafe {
        // winit keeps WS_SYSMENU on a window without decorations (aero snap), and puts it back whenever it sets the
        // window's style; over a frame extended into the whole window DWM draws the system's minimise, maximise and
        // close buttons on the glass. The canvas's own traffic lights do those: the bit is kept off for good.
        let _ = SetWindowSubclass(hwnd, Some(no_system_menu), 1, 0);
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_SYSMENU.0 as isize));
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corners as *const _ as *const _,
            std::mem::size_of_val(&corners) as u32,
        );
        let extend = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let blur_ok = apply_blur_behind(hwnd);
        let set = if blur_ok {
            Ok(())
        } else {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &kind as *const _ as *const _,
                std::mem::size_of_val(&kind) as u32,
            )
        };
        log::info!("glass: the frame extended {extend:?}, blur_behind={blur_ok}, the system backdrop {set:?}");
        extend.is_ok() && set.is_ok()
    }
}

/// Enable hardware-accelerated DWM Gaussian blur-behind via `SetWindowCompositionAttribute(ACCENT_ENABLE_BLURBEHIND)`.
/// Unlike `ACCENT_ENABLE_ACRYLICBLURBEHIND` (state 4, which renders 100% opaque on Win11+OpenGL) or
/// `DWMSBT_TRANSIENTWINDOW` (which adds a fixed ~66% opaque system tint and turns solid grey when unfocused),
/// `ACCENT_ENABLE_BLURBEHIND` (state 3) delivers 0%-tint frosted glass that stays blurred when unfocused, works cleanly
/// with `DWMWCP_ROUND` and OpenGL alpha, and lets `theme::over_acrylic` hit exact 45% final transparency in both Light
/// and Dark modes.
#[cfg(windows)]
fn apply_blur_behind(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use std::ffi::c_void;
    use windows::core::{s, BOOL};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }
    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut c_void,
        cb_data: usize,
    }
    type SetWca = unsafe extern "system" fn(windows::Win32::Foundation::HWND, *mut WindowCompositionAttribData) -> BOOL;

    unsafe {
        let Ok(user32) = GetModuleHandleA(s!("user32.dll")) else {
            return false;
        };
        let Some(proc_fn) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) else {
            return false;
        };
        let set_wca: SetWca = std::mem::transmute(proc_fn);
        let mut policy = AccentPolicy {
            accent_state: 3, // ACCENT_ENABLE_BLURBEHIND (pure DWM Gaussian blur, 0% forced tint)
            accent_flags: 0,
            gradient_color: 0,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: 19, // WCA_ACCENT_POLICY
            pv_data: &mut policy as *mut _ as *mut c_void,
            cb_data: std::mem::size_of::<AccentPolicy>(),
        };
        set_wca(hwnd, &mut data).as_bool()
    }
}

/// The window's subclass: no style change brings WS_SYSMENU back (backdrop()).
#[cfg(windows)]
unsafe extern "system" fn no_system_menu(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Shell::DefSubclassProc;
    use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, STYLESTRUCT, WM_STYLECHANGING, WS_SYSMENU};
    if msg == WM_STYLECHANGING && wparam.0 as i32 == GWL_STYLE.0 {
        // SAFETY: WM_STYLECHANGING's lparam is the STYLESTRUCT of the change, writable until it returns
        unsafe { (*(lparam.0 as *mut STYLESTRUCT)).styleNew &= !WS_SYSMENU.0 };
    }
    // SAFETY: the rest goes on to winit's procedure, as if there were no subclass
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

#[cfg(not(windows))]
fn backdrop(_: &eframe::CreationContext<'_>) -> bool {
    false
}

impl Window {
    /// The first-run install made the runtime's distribution: from here on beringia is asked there. Not while the
    /// install runs: its lines come through the backend that started it.
    fn follow_install(&mut self) {
        let made = self.app.model.host.as_ref().is_some_and(|h| h.distro);
        if !self.default_distro || !made || self.app.model.install.busy() {
            return;
        }
        self.default_distro = false;
        let backend = WslBackend::new(WslCommand {
            distro: Some(beringia_app::backend::wsl::RUNTIME_DISTRO.to_string()),
            cli: std::env::var("BERINGIA_CLI").unwrap_or_else(|_| "beringia".into()),
        });
        let ctx = self.ctx.clone();
        backend.set_waker(move || ctx.request_repaint());
        self.app.backend = Box::new(backend);
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.follow_install();
        if self.raise.swap(false, Ordering::SeqCst) || std::mem::take(&mut self.app.state.show_main) {
            self.panel_at = None;
            self.show_main(&ctx);
        }
        #[cfg(windows)]
        self.tray(&ctx);
        // closing the window while macOS runs puts it in the tray (user 2026-12-14)
        if ctx.input(|i| i.viewport().close_requested()) && !matches!(self.app.model.machine.power, Power::Off { .. }) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        match self.app.frame(ui) {
            Some(WindowCmd::Close) => ctx.send_viewport_cmd(ViewportCommand::Close),
            Some(WindowCmd::Minimise) => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
            Some(WindowCmd::Zoom) => {
                self.maximised = !self.maximised;
                ctx.send_viewport_cmd(ViewportCommand::Maximized(self.maximised));
            }
            Some(WindowCmd::Drag) => ctx.send_viewport_cmd(ViewportCommand::StartDrag),
            None => {}
        }
        if let Some(at) = self.panel_at {
            let app = &mut self.app;
            let mut close = false;
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of("beringia-tray-panel"),
                ViewportBuilder::default()
                    .with_title("Beringia")
                    .with_decorations(false)
                    .with_always_on_top()
                    .with_taskbar(false)
                    .with_transparent(true)
                    .with_inner_size(beringia_app::tray::panel::SIZE)
                    .with_position(at),
                |ctx, _| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| app.panel_frame(ui));
                    close = ctx.input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape));
                },
            );
            if close {
                self.panel_at = None;
            }
        }
        if pill::visible(&self.app.state) {
            let app = &mut self.app;
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of("beringia-status-pill"),
                ViewportBuilder::default()
                    .with_title("Beringia")
                    .with_decorations(false)
                    .with_always_on_top()
                    .with_taskbar(false)
                    .with_transparent(true)
                    .with_inner_size([220.0, 36.0]),
                |ctx, _| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| pill::show(ui, app));
                },
            );
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }
}

/// BERINGIA_UI_LOG=<file>: the window's log (eframe's, wgpu's, the backdrop's) appended there, info and up (the window
/// has no console).
struct FileLog(std::sync::Mutex<std::fs::File>);

impl log::Log for FileLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            use std::io::Write;
            if let Ok(mut f) = self.0.lock() {
                let _ = writeln!(f, "{} {}: {}", r.level(), r.target(), r.args());
            }
        }
    }
    fn flush(&self) {}
}

fn log_to_file() {
    let Some(path) = std::env::var_os("BERINGIA_UI_LOG") else {
        return;
    };
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        if log::set_boxed_logger(Box::new(FileLog(std::sync::Mutex::new(f)))).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
    }
}

/// The install without the window (`--install …`, `--uninstall …`): its lines as JSON on standard output and in
/// the log file; the exit code says how it ended (0 done, 1 failed, 2 bad arguments).
fn headless(h: beringia_app::install::Headless) -> i32 {
    #[cfg(windows)]
    {
        use beringia_app::backend::install::{run, unregister, Request, Windows};
        use beringia_app::backend::wsl::RUNTIME_DISTRO;
        use beringia_app::install::Headless;
        use beringia_app::model::install::Line;
        use std::io::Write;
        match h {
            Headless::Install {
                dir,
                key_file,
                package,
                distro,
                log,
                reserve,
            } => {
                let mut log = log.and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok());
                let mut say = |l: Line| {
                    let j = beringia_app::install::line_json(&l);
                    // a program without a console may have no standard output: the log file is the record
                    let _ = writeln!(std::io::stdout(), "{j}");
                    if let Some(f) = log.as_mut() {
                        let _ = writeln!(f, "{j}");
                    }
                };
                let key = match key_file {
                    Some(p) => {
                        let parsed = std::fs::read_to_string(&p)
                            .map_err(|e| format!("{p}: {e}"))
                            .and_then(|t| beringia_app::install::Key::parse(&t).map_err(|e| format!("{p}: {e:?}")));
                        match parsed {
                            Ok(k) => Some(k),
                            Err(e) => {
                                say(Line::new("key", "failed", 0.0, e));
                                return 1;
                            }
                        }
                    }
                    None => None,
                };
                let req = Request {
                    dir: dir.into(),
                    program_dir: None,
                    add_to_path: false,
                    distro: distro
                        .or_else(|| std::env::var("BERINGIA_WSL_DISTRO").ok().filter(|d| !d.is_empty()))
                        .unwrap_or_else(|| RUNTIME_DISTRO.to_string()),
                    key,
                    package: package.map(Into::into),
                    reserve,
                };
                let host = Windows {
                    pause: Arc::new(AtomicBool::new(false)),
                    cli: std::env::var("BERINGIA_CLI").unwrap_or_else(|_| "beringia".into()),
                };
                if run(&req, &host, &mut say) {
                    0
                } else {
                    1
                }
            }
            Headless::Uninstall { distro } => match unregister(&distro) {
                Ok(()) => 0,
                Err(e) => {
                    log::warn!("{e}");
                    1
                }
            },
        }
    }
    #[cfg(not(windows))]
    {
        let _ = h;
        eprintln!("beringia-ui: an install is done on Windows");
        2
    }
}

fn main() -> eframe::Result {
    #[cfg(windows)]
    {
        let mut args = std::env::args().skip(1);
        match args.next().as_deref() {
            Some("--window") => {
                std::process::exit(beringia_windows::app::main_with_args(args));
            }
            Some("--close-window") => {
                let inst = args.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
                let force = args.any(|s| s == "--force");
                std::process::exit(beringia_windows::app::close_window(inst, force));
            }
            Some("--install-program") => {
                let rc = match beringia_app::program::parse_install_program_args(args) {
                    Ok(a) => match beringia_app::program::install_maybe_elevated(&a) {
                        Ok(()) => 0,
                        Err(e) => {
                            eprintln!("beringia-ui --install-program: {e}");
                            1
                        }
                    },
                    Err(e) => {
                        eprintln!("beringia-ui --install-program: {e}");
                        2
                    }
                };
                std::process::exit(rc);
            }
            Some("--install-program-direct") => {
                let rc = match beringia_app::program::parse_install_program_args(args) {
                    Ok(a) => match beringia_app::program::install_direct(&a) {
                        Ok(()) => 0,
                        Err(e) => {
                            eprintln!("beringia-ui --install-program-direct: {e}");
                            1
                        }
                    },
                    Err(e) => {
                        eprintln!("beringia-ui --install-program-direct: {e}");
                        2
                    }
                };
                std::process::exit(rc);
            }
            Some("--uninstall-program") => {
                let rc = match beringia_app::program::parse_uninstall_program_args(args) {
                    Ok(dir) => match beringia_app::program::uninstall_maybe_elevated(&dir) {
                        Ok(()) => 0,
                        Err(e) => {
                            eprintln!("beringia-ui --uninstall-program: {e}");
                            1
                        }
                    },
                    Err(e) => {
                        eprintln!("beringia-ui --uninstall-program: {e}");
                        2
                    }
                };
                std::process::exit(rc);
            }
            _ => {}
        }
    }
    log_to_file();
    match beringia_app::install::parse_args(std::env::args().skip(1)) {
        Ok(None) => {}
        Ok(Some(h)) => std::process::exit(headless(h)),
        Err(e) => {
            log::warn!("{e}");
            eprintln!("beringia-ui: {e}");
            std::process::exit(2);
        }
    }
    // Multi-instance GUI support (v0.6.0): `beringia-ui.exe --instance <0..63>` runs its own control panel
    // alongside instance 0, with per-instance single-instance mutex (`Beringia` vs `Beringia-iN`).
    let inst = beringia_app::instance::parse_instance_arg(std::env::args().skip(1));
    if inst > 0 {
        std::env::set_var("BERINGIA_INSTANCE", inst.to_string());
    }
    let claim_id = beringia_app::instance::claim_name(inst);
    let title = if inst == 0 {
        "Beringia".to_string()
    } else {
        format!("Beringia #{inst}")
    };
    let raise = Arc::new(AtomicBool::new(false));
    match claim(&claim_id) {
        Ok(Claim::Second) => return Ok(()),
        Ok(Claim::First(waiter)) => {
            let raise = raise.clone();
            std::thread::spawn(move || loop {
                if waiter.wait(std::time::Duration::from_secs(3600)) {
                    raise.store(true, Ordering::SeqCst);
                }
            });
        }
        Err(_) => {} // without the claim the window still works
    }
    // the program an update replaced ran until this start (selfupdate.rs); only the first instance gets here
    if let Ok(exe) = std::env::current_exe() {
        beringia_app::selfupdate::clean_old(&exe);
    }
    let m = theme::metrics();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(&title)
            .with_icon(Arc::new(beringia_app::icon::window()))
            .with_inner_size(m.default_size)
            .with_min_inner_size(m.min_size)
            .with_decorations(false)
            .with_transparent(true)
            // the sign-in launch stays in the tray
            .with_visible(!beringia_app::autostart::launched_at_sign_in(std::env::args().skip(1))),
        // OpenGL: its window keeps its alpha, so the glass shows through (backdrop())
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let title_for_run = title.clone();
    let run = |options: eframe::NativeOptions, raise: Arc<AtomicBool>| {
        eframe::run_native(
            &title_for_run,
            options,
            Box::new(move |cc| Ok(Box::new(Window::new(cc, raise)))),
        )
    };
    let fallback = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: options.viewport.clone(),
        ..Default::default()
    };
    match run(options, raise.clone()) {
        // no OpenGL to be had (a remote session, a bare driver): wgpu, without the glass
        Err(e @ (eframe::Error::Glutin(_) | eframe::Error::NoGlutinConfigs(..) | eframe::Error::OpenGL(_))) => {
            log::warn!("OpenGL: {e}; wgpu instead");
            run(fallback, raise)
        }
        r => r,
    }
}
