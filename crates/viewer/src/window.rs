// SPDX-License-Identifier: GPL-2.0-only
//! The window: the frame drawn by egui on glow, at a whole-number zoom (the script's Tk scaled images by whole numbers
//! only), centred at the top as Tk packed its label; refreshed `1000 / fps` ms after the last refresh ended; the title
//! saying the rate every 5 s. Its winit events become the script's Tk events: keys by keysym (keys.rs), buttons by
//! X11 number, each wheel notch a press of button 4 to 7, the pointer's moves while it is over the frame or a button
//! pressed there is held (X's implicit grab), the focus lost. Keys come from winit itself, not egui: egui's events have
//! no modifier keys, and on Linux no Super at all.
use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

use crate::frames::{Frames, Geometry};
use crate::input::{Input, Wheel};
use crate::{keys, Devices, Options, Stop, PROG};

/// The zoom the script drew and mapped input with: `up` times the frame, or every `down`th pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zoom {
    pub up: u32,
    pub down: u32,
}

/// The largest window side this makes (X11's are 16-bit, GL's textures smaller still).
const MAX_SIDE: usize = 16384;

impl Zoom {
    /// `--scale`'s zoom: from 1 its whole part, below 1 the nearest whole divisor (halves to even).
    pub fn of(scale: f64) -> Result<Zoom, String> {
        let whole = |x: f64| {
            if x.is_nan() {
                Err("cannot convert float NaN to integer".to_string())
            } else if x.is_infinite() {
                Err("cannot convert float infinity to integer".to_string())
            } else {
                Ok(x)
            }
        };
        if scale >= 1.0 {
            let up = whole(scale)?.trunc();
            Ok(Zoom {
                up: up.min(u32::MAX as f64) as u32,
                down: 1,
            })
        } else {
            let down = whole(1.0 / scale)?.round_ties_even().max(1.0);
            Ok(Zoom {
                up: 1,
                down: down.min(u32::MAX as f64) as u32,
            })
        }
    }

    pub fn factor(&self) -> f64 {
        self.up as f64 / self.down as f64
    }

    /// A frame's size drawn: Tk's zoom, or its subsample (every `down`th pixel from the first).
    pub fn size(&self, width: usize, height: usize) -> (usize, usize) {
        let f = |n: usize| (n.saturating_mul(self.up as usize)).div_ceil(self.down as usize);
        (f(width), f(height))
    }
}

/// The gap after a refresh: `1000 / fps` ms, at least 1; None for one too long to wait.
pub fn refresh_delay(fps: f64) -> Result<Option<Duration>, String> {
    let ms = 1000.0 / fps;
    if ms.is_nan() {
        return Err("cannot convert float NaN to integer".into());
    }
    if ms.is_infinite() {
        return Err("cannot convert float infinity to integer".into());
    }
    let ms = ms.trunc().max(1.0);
    Ok((ms < 1e15).then(|| Duration::from_millis(ms as u64)))
}

pub fn title(g: Geometry, view_only: bool) -> String {
    format!(
        "Beringia {}x{}{}",
        g.width,
        g.height,
        if view_only { " (view only)" } else { "" }
    )
}

/// The title with the rate: `frames` refreshes in `secs`.
pub fn rate_title(g: Geometry, frames: u64, secs: f64) -> String {
    format!(
        "Beringia {}x{} - {} fps",
        g.width,
        g.height,
        beringia_perf::py::fixed(frames as f64 / secs, 1)
    )
}

/// What the window draws: the frame at its zoom, centred at the top.
pub struct View {
    pub width: usize,
    pub height: usize,
    pub zoom: Zoom,
    /// Whether the pointer is hidden over the frame (input on).
    pub hide_cursor: bool,
    texture: Option<egui::TextureHandle>,
    /// Where the frame was drawn, in the window's pixels.
    pub origin: (i64, i64),
}

/// The frame's name for screen readers (and tests).
pub const FRAME_LABEL: &str = "macOS screen";

impl View {
    pub fn new(width: usize, height: usize, zoom: Zoom, hide_cursor: bool) -> View {
        View {
            width,
            height,
            zoom,
            hide_cursor,
            texture: None,
            origin: (0, 0),
        }
    }

    /// A new frame (R, G, B bytes).
    pub fn show(&mut self, ctx: &egui::Context, rgb: &[u8]) {
        let image = egui::ColorImage::from_rgb([self.width, self.height], rgb);
        match &mut self.texture {
            Some(t) => t.set(image, egui::TextureOptions::NEAREST),
            None => self.texture = Some(ctx.load_texture("framebuffer", image, egui::TextureOptions::NEAREST)),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let area = ui.max_rect();
        ui.painter().rect_filled(area, 0.0, egui::Color32::BLACK);
        let Some(texture) = &self.texture else {
            return;
        };
        let ppp = ui.ctx().pixels_per_point();
        let (w, h) = self.zoom.size(self.width, self.height);
        let left = (area.left() * ppp).round() as i64;
        let top = (area.top() * ppp).round() as i64;
        let room = (area.width() * ppp).round() as i64;
        // pack's centring: half the difference, rounded towards zero
        self.origin = (left + (room - w as i64) / 2, top);
        let rect = egui::Rect::from_min_size(
            egui::pos2(self.origin.0 as f32 / ppp, self.origin.1 as f32 / ppp),
            egui::vec2(w as f32 / ppp, h as f32 / ppp),
        );
        let image =
            egui::Image::from_texture(egui::load::SizedTexture::new(texture.id(), rect.size())).alt_text(FRAME_LABEL);
        let r = ui.put(rect, image);
        if self.hide_cursor && r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        }
    }

    /// Whether window pixel (x, y) is on the frame.
    pub fn on_frame(&self, x: f64, y: f64) -> bool {
        let (w, h) = self.zoom.size(self.width, self.height);
        let (x, y) = (x.floor() as i64 - self.origin.0, y.floor() as i64 - self.origin.1);
        (0..w as i64).contains(&x) && (0..h as i64).contains(&y)
    }

    /// Window pixel (x, y) as the frame's pixel (unclamped).
    pub fn frame_pixel(&self, x: f64, y: f64) -> (i64, i64) {
        let z = self.zoom.factor();
        let (x, y) = (x.floor() as i64 - self.origin.0, y.floor() as i64 - self.origin.1);
        ((x as f64 / z).trunc() as i64, (y as f64 / z).trunc() as i64)
    }
}

/// X11's number for a button.
pub fn button_number(b: MouseButton) -> u32 {
    match b {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
        MouseButton::Back => 8,
        MouseButton::Forward => 9,
        MouseButton::Other(n) => n as u32,
    }
}

/// The window's input side: the view's geometry, the device, and the pointer's state.
pub struct Session {
    pub view: View,
    pub input: Input,
    /// Whether input is sent (not --view-only).
    pub enabled: bool,
    pointer: Option<(f64, f64)>,
    held: BTreeSet<u32>,
    /// While buttons are held: whether the first was pressed on the frame (it then gets the pointer's events).
    grab: Option<bool>,
    wheel: Wheel,
    /// A smooth (touchpad) scroll's pixels per notch.
    pub pixels_per_notch: f64,
}

impl Session {
    pub fn new(view: View, input: Input, enabled: bool) -> Session {
        Session {
            view,
            input,
            enabled,
            pointer: None,
            held: BTreeSet::new(),
            grab: None,
            wheel: Wheel::default(),
            pixels_per_notch: 15.0,
        }
    }

    fn report(r: Result<(), String>) {
        if let Err(e) = r {
            eprintln!("{PROG}: {e}");
        }
    }

    fn goes_to_frame(&self) -> bool {
        self.grab
            .unwrap_or_else(|| self.pointer.is_some_and(|(x, y)| self.view.on_frame(x, y)))
    }

    fn move_here(&mut self) -> Result<(), String> {
        let Some((x, y)) = self.pointer else {
            return Ok(());
        };
        let (fx, fy) = self.view.frame_pixel(x, y);
        self.input.move_to(fx, fy)
    }

    /// A key by position.
    pub fn key(&mut self, code: KeyCode, down: bool) {
        if !self.enabled {
            return;
        }
        if let Some(k) = keys::keysym(code) {
            Self::report(self.input.key(k, down));
        }
    }

    /// The pointer at window pixel (x, y). Where it already was is no move: winit says so again when the pointer
    /// enters and when the window gets the focus, where X11 sent Tk no motion.
    pub fn cursor(&mut self, x: f64, y: f64) {
        if self.pointer == Some((x, y)) {
            return;
        }
        self.pointer = Some((x, y));
        if self.enabled && self.goes_to_frame() {
            Self::report(self.move_here());
        }
    }

    /// Button `number` (X11's) pressed or released.
    pub fn button(&mut self, number: u32, down: bool) {
        if !self.enabled {
            return;
        }
        if down {
            let on = self.goes_to_frame();
            self.grab.get_or_insert(on);
            self.held.insert(number);
            if on {
                // the press's own position first, as the script's binding moved then pressed
                Self::report(self.move_here().and_then(|()| self.input.button(number, true)));
            }
        } else {
            if self.grab == Some(true) {
                Self::report(self.input.button(number, false));
            }
            self.held.remove(&number);
            if self.held.is_empty() {
                self.grab = None;
            }
        }
    }

    /// The wheel turned (winit's delta: lines, or a touchpad's pixels; positive left and up).
    pub fn scroll(&mut self, delta: MouseScrollDelta) {
        let (x, y) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x as f64, y as f64),
            MouseScrollDelta::PixelDelta(p) => (p.x / self.pixels_per_notch, p.y / self.pixels_per_notch),
        };
        for n in self.wheel.turn(x, y) {
            self.button(n, true);
            self.button(n, false);
        }
    }

    /// The window lost the focus: everything held let go.
    pub fn focus_lost(&mut self) {
        Self::report(self.input.release_all());
    }

    /// A winit event for the input side.
    pub fn event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::KeyboardInput {
                event, is_synthetic, ..
            } => {
                // winit's own presses and releases of the keys held when the focus came or went: Tk had none
                if *is_synthetic {
                    return;
                }
                if let PhysicalKey::Code(code) = event.physical_key {
                    self.key(code, event.state == ElementState::Pressed);
                }
            }
            WindowEvent::CursorMoved { position, .. } => self.cursor(position.x, position.y),
            WindowEvent::CursorLeft { .. } => self.pointer = None,
            WindowEvent::MouseInput { state, button, .. } => {
                self.button(button_number(*button), *state == ElementState::Pressed)
            }
            WindowEvent::MouseWheel { delta, .. } => self.scroll(*delta),
            WindowEvent::Focused(false) => self.focus_lost(),
            _ => {}
        }
    }
}

/// The GL window (glutin on winit, as eframe makes it).
struct GlWindow {
    window: winit::window::Window,
    context: glutin::context::PossiblyCurrentContext,
    surface: glutin::surface::Surface<glutin::surface::WindowSurface>,
    gl: Arc<glow::Context>,
}

impl GlWindow {
    fn new(
        event_loop: &winit::event_loop::ActiveEventLoop,
        attrs: winit::window::WindowAttributes,
    ) -> Result<GlWindow, String> {
        use glutin::context::NotCurrentGlContext as _;
        use glutin::display::{GetGlDisplay as _, GlDisplay as _};
        use glutin::prelude::GlSurface as _;
        use winit::raw_window_handle::HasWindowHandle as _;

        let template = glutin::config::ConfigTemplateBuilder::new()
            .prefer_hardware_accelerated(None)
            .with_depth_size(0)
            .with_stencil_size(0)
            .with_transparency(false);
        let (window, config) = glutin_winit::DisplayBuilder::new()
            .with_preference(glutin_winit::ApiPreference::FallbackEgl)
            .with_window_attributes(Some(attrs.clone()))
            .build(event_loop, template, |mut configs| {
                configs.next().expect("a GL configuration")
            })
            .map_err(|e| format!("no OpenGL configuration: {e}"))?;
        let display = config.display();
        let handle = window.as_ref().and_then(|w| w.window_handle().ok()).map(|h| h.as_raw());
        let attributes = glutin::context::ContextAttributesBuilder::new().build(handle);
        let gles = glutin::context::ContextAttributesBuilder::new()
            .with_context_api(glutin::context::ContextApi::Gles(None))
            .build(handle);
        // SAFETY: the configuration and the window handle are this display's.
        let context = unsafe {
            display
                .create_context(&config, &attributes)
                .or_else(|_| display.create_context(&config, &gles))
        }
        .map_err(|e| format!("no OpenGL context: {e}"))?;
        let window = match window {
            Some(w) => w,
            None => glutin_winit::finalize_window(event_loop, attrs, &config).map_err(|e| e.to_string())?,
        };
        let (w, h): (u32, u32) = window.inner_size().into();
        let handle = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        let surface_attributes = glutin::surface::SurfaceAttributesBuilder::<glutin::surface::WindowSurface>::new()
            .build(
                handle,
                NonZeroU32::new(w).unwrap_or(NonZeroU32::MIN),
                NonZeroU32::new(h).unwrap_or(NonZeroU32::MIN),
            );
        // SAFETY: the window outlives the surface (both are this GlWindow's, dropped together).
        let surface = unsafe { display.create_window_surface(&config, &surface_attributes) }
            .map_err(|e| format!("no OpenGL surface: {e}"))?;
        let context = context.make_current(&surface).map_err(|e| e.to_string())?;
        // vsync where there is one; the refresh is the timer's
        let _ = surface.set_swap_interval(&context, glutin::surface::SwapInterval::Wait(NonZeroU32::MIN));
        // SAFETY: the context is current on this thread.
        let gl = unsafe {
            glow::Context::from_loader_function(|s| {
                let s = std::ffi::CString::new(s).unwrap_or_default();
                display.get_proc_address(&s)
            })
        };
        Ok(GlWindow {
            window,
            context,
            surface,
            gl: Arc::new(gl),
        })
    }

    fn resize(&self, size: winit::dpi::PhysicalSize<u32>) {
        use glutin::surface::GlSurface as _;
        if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
            self.surface.resize(&self.context, w, h);
        }
    }
}

/// The running window.
struct App {
    frames: Frames,
    session: Session,
    geometry: Geometry,
    view_only: bool,
    delay: Option<Duration>,
    next: Option<Instant>,
    shown: u64,
    since: Instant,
    gl: Option<GlWindow>,
    egui: Option<egui_glow::EguiGlow>,
    /// Why the window could not be made.
    failed: Option<Stop>,
}

impl App {
    /// A frame grabbed and shown, the next one timed; false when the framebuffer went away.
    fn refresh(&mut self) -> bool {
        let (Some(gl), Some(egui)) = (&self.gl, &self.egui) else {
            return true;
        };
        match self.frames.grab() {
            Ok(rgb) => self.session.view.show(&egui.egui_ctx, rgb),
            Err(e) => {
                eprintln!("{PROG}: the framebuffer went away ({}); closing", e.text());
                return false;
            }
        }
        gl.window.request_redraw();
        self.shown += 1;
        let now = Instant::now();
        let secs = now.duration_since(self.since).as_secs_f64();
        if secs >= 5.0 {
            gl.window.set_title(&rate_title(self.geometry, self.shown, secs));
            self.shown = 0;
            self.since = now;
        }
        self.next = self.delay.and_then(|d| Instant::now().checked_add(d));
        true
    }

    fn paint(&mut self) {
        let (Some(gl), Some(egui)) = (&self.gl, &mut self.egui) else {
            return;
        };
        let view = &mut self.session.view;
        egui.run(&gl.window, |ui| view.ui(ui));
        // SAFETY: the context is current on this thread.
        unsafe {
            use glow::HasContext as _;
            gl.gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.gl.clear(glow::COLOR_BUFFER_BIT);
        }
        egui.paint(&gl.window);
        use glutin::surface::GlSurface as _;
        let _ = gl.surface.swap_buffers(&gl.context);
        gl.window.set_visible(true);
    }
}

impl winit::application::ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        if self.gl.is_some() {
            return;
        }
        let (w, h) = self.session.view.zoom.size(self.geometry.width, self.geometry.height);
        let attrs = winit::window::WindowAttributes::default()
            .with_title(title(self.geometry, self.view_only))
            .with_inner_size(winit::dpi::PhysicalSize::new(w.max(1) as u32, h.max(1) as u32))
            .with_visible(false);
        let gl = match GlWindow::new(event_loop, attrs) {
            Ok(gl) => gl,
            Err(e) => {
                self.failed = Some(Stop::Named(e));
                event_loop.exit();
                return;
            }
        };
        let egui = egui_glow::EguiGlow::new(
            event_loop,
            gl.gl.clone(),
            None,
            Some(gl.window.scale_factor() as f32),
            true,
        );
        self.gl = Some(gl);
        self.egui = Some(egui);
        if !self.refresh() {
            event_loop.exit();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        _: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match &event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => {
                event_loop.exit();
                return;
            }
            WindowEvent::RedrawRequested => {
                self.paint();
                return;
            }
            _ => {}
        }
        let (Some(gl), Some(egui)) = (&self.gl, &mut self.egui) else {
            return;
        };
        if let WindowEvent::Resized(size) = &event {
            gl.resize(*size);
        }
        if egui.on_window_event(&gl.window, &event).repaint {
            gl.window.request_redraw();
        }
        self.session.event(&event);
    }

    fn new_events(&mut self, event_loop: &winit::event_loop::ActiveEventLoop, cause: winit::event::StartCause) {
        if let winit::event::StartCause::ResumeTimeReached { .. } = cause {
            if !self.refresh() {
                event_loop.exit();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        event_loop.set_control_flow(match self.next {
            Some(t) => winit::event_loop::ControlFlow::WaitUntil(t),
            None => winit::event_loop::ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _: &winit::event_loop::ActiveEventLoop) {
        if let Some(mut egui) = self.egui.take() {
            egui.destroy();
        }
    }
}

/// The window until it is closed or the framebuffer goes away; then whatever is still held is let go.
pub fn run(dev: &Devices, opts: &Options) -> Result<(), Stop> {
    let frames = Frames::open(dev)?;
    let g = frames.geometry;
    let input = Input::open(dev, g.width, g.height, !opts.view_only)?;
    let zoom = Zoom::of(opts.scale).map_err(Stop::Named)?;
    let delay = refresh_delay(opts.fps).map_err(Stop::Named)?;
    let (w, h) = zoom.size(g.width, g.height);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(Stop::Named(format!("a window of {w}x{h} pixels cannot be made")));
    }
    let view = View::new(g.width, g.height, zoom, !opts.view_only);
    let mut app = App {
        frames,
        session: Session::new(view, input, !opts.view_only),
        geometry: g,
        view_only: opts.view_only,
        delay,
        next: None,
        shown: 0,
        since: Instant::now(),
        gl: None,
        egui: None,
        failed: None,
    };
    // winit panics where X11 or a library fails it (a window destroyed under it, libxkbcommon-x11 missing): what is
    // held is let go all the same
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let event_loop = winit::event_loop::EventLoop::new().map_err(|e| Stop::Named(winit_error(&e)))?;
        event_loop.run_app(&mut app).map_err(|e| Stop::Named(winit_error(&e)))
    }));
    let released = app.session.input.release_all().map_err(Stop::Named);
    match ran {
        Err(_) => Err(Stop::Named(crate::panicked())),
        Ok(Err(stop)) => Err(stop),
        Ok(Ok(())) => match app.failed.take() {
            Some(stop) => Err(stop),
            None => released,
        },
    }
}

/// winit's error without the place in winit's source it names ("os error at src/...rs:765: ...").
fn winit_error(e: &dyn std::fmt::Display) -> String {
    let s = e.to_string();
    match s.strip_prefix("os error at ").and_then(|r| r.split_once(": ")) {
        Some((_, rest)) => rest.to_string(),
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_as_the_script_rounded_it() {
        assert_eq!(Zoom::of(1.0), Ok(Zoom { up: 1, down: 1 }));
        assert_eq!(Zoom::of(2.9), Ok(Zoom { up: 2, down: 1 }));
        assert_eq!(Zoom::of(0.5), Ok(Zoom { up: 1, down: 2 }));
        assert_eq!(Zoom::of(0.4), Ok(Zoom { up: 1, down: 2 }), "2.5 to even");
        assert_eq!(Zoom::of(0.3), Ok(Zoom { up: 1, down: 3 }));
        assert_eq!(Zoom::of(0.9), Ok(Zoom { up: 1, down: 1 }));
        assert_eq!(Zoom::of(f64::NAN), Err("cannot convert float NaN to integer".into()));
        assert_eq!(
            Zoom::of(f64::INFINITY),
            Err("cannot convert float infinity to integer".into())
        );
        assert_eq!(Zoom::of(1e-320), Err("cannot convert float infinity to integer".into()));
        assert_eq!(Zoom { up: 1, down: 2 }.size(1025, 768), (513, 384));
        assert_eq!(Zoom { up: 3, down: 1 }.size(10, 20), (30, 60));
    }

    #[test]
    fn refreshes_are_whole_milliseconds_apart() {
        assert_eq!(refresh_delay(15.0), Ok(Some(Duration::from_millis(66))));
        assert_eq!(refresh_delay(2000.0), Ok(Some(Duration::from_millis(1))));
        assert_eq!(refresh_delay(f64::INFINITY), Ok(Some(Duration::from_millis(1))));
        assert_eq!(refresh_delay(1e-300), Ok(None));
        assert_eq!(
            refresh_delay(f64::NAN),
            Err("cannot convert float NaN to integer".into())
        );
    }

    #[test]
    fn titles() {
        let g = Geometry {
            width: 1024,
            height: 768,
            stride: 4096,
        };
        assert_eq!(title(g, false), "Beringia 1024x768");
        assert_eq!(title(g, true), "Beringia 1024x768 (view only)");
        assert_eq!(rate_title(g, 75, 5.0), "Beringia 1024x768 - 15.0 fps");
    }

    #[test]
    fn window_pixels_to_frame_pixels() {
        let mut v = View::new(100, 50, Zoom { up: 2, down: 1 }, true);
        v.origin = (10, 0);
        assert_eq!(v.frame_pixel(10.0, 0.0), (0, 0));
        assert_eq!(v.frame_pixel(13.7, 5.0), (1, 2));
        assert_eq!(v.frame_pixel(9.0, -3.0), (0, -1), "truncated towards zero, as int()");
        assert!(v.on_frame(10.0, 0.0));
        assert!(v.on_frame(209.9, 99.0));
        assert!(!v.on_frame(210.0, 0.0));
        assert!(!v.on_frame(9.5, 0.0));
        let v = View::new(100, 50, Zoom { up: 1, down: 3 }, true);
        assert_eq!(v.frame_pixel(2.0, 1.0), (6, 3));
    }

    #[test]
    fn button_numbers() {
        assert_eq!(button_number(MouseButton::Left), 1);
        assert_eq!(button_number(MouseButton::Middle), 2);
        assert_eq!(button_number(MouseButton::Right), 3);
        assert_eq!(button_number(MouseButton::Back), 8);
        assert_eq!(button_number(MouseButton::Other(12)), 12);
    }
}
