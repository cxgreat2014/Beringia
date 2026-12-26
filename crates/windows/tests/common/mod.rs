// SPDX-License-Identifier: GPL-2.0-only
//! What the Windows tests share: a stand-in for beringia-relay (a pagefile section in this session's
//! BaseNamedObjects, written as the relay writes it, and the control endpoint's TCP side), beringia-windows.exe started
//! with --section and --control-tcp, and its windows as Windows has them.
#![allow(dead_code)]
use beringia_windows::vail::fake::{self, Surface};
use std::io::{BufRead, BufReader, Read};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{BOOL, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetClientRect, GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, GWL_EXSTYLE, GWL_STYLE,
};

pub fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(secs), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A section written the way the relay does.
pub struct Producer {
    pub name: String,
    handle: HANDLE,
    pub base: *mut u8,
    pub bytes: u64,
}

/// This process sees windows and posts mouse messages in physical pixels, as beringia-windows.exe does (Per-Monitor
/// V2): otherwise Windows scales both by the display's factor.
pub fn dpi_aware() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    });
}

impl Producer {
    pub fn new(tag: &str, bytes: u64) -> Producer {
        dpi_aware();
        let name = format!("beringia-test-{tag}-{}", std::process::id());
        // SAFETY: a pagefile-backed section and a view of it
        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                bytes as u32,
                &HSTRING::from(name.as_str()),
            )
            .unwrap();
            let v = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, 0);
            assert!(!v.Value.is_null());
            let base = v.Value as *mut u8;
            fake::init(base, bytes);
            Producer {
                name,
                handle,
                base,
                bytes,
            }
        }
    }

    /// Frame `frame` of `s` into entry `i` (slots at `off`), in slot frame % 2; every pixel `frame` as its byte.
    pub fn publish(&self, i: usize, off: u64, s: &Surface, frame: u64) {
        // SAFETY: the section's view; the offsets are the tests' own layout inside it
        unsafe {
            fake::publish(self.base, i, off, s, frame, (frame % 2) as u32, &|p| {
                p.fill(frame as u8)
            })
        };
    }

    pub fn withdraw(&self, i: usize) {
        // SAFETY: as publish
        unsafe { fake::withdraw(self.base, i) };
    }

    pub fn stop(&self) {
        // SAFETY: as publish
        unsafe { fake::stop(self.base) };
    }
}

impl Drop for Producer {
    fn drop(&mut self) {
        // SAFETY: the view and the handle
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.base as *mut _,
            });
            let _ = CloseHandle(self.handle);
        }
    }
}

pub fn surface(id: u32, epoch: u64, w: u32, h: u32, origin: (i32, i32)) -> Surface {
    Surface {
        id,
        window_id: 7000u32.wrapping_add(id),
        window_x: origin.0,
        window_y: origin.1,
        epoch,
        width: w,
        height: h,
        time: 0,
    }
}

/// A record the program sent on its control connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rec {
    Ack(u32, u64, u64),
    Input {
        surface: u32,
        kind: u32,
        code: u32,
        x: i32,
        y: i32,
        buttons: u32,
        down: u32,
    },
    Other(u32),
}

fn u32at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn u64at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

/// The control endpoint: records as they come, from whichever connection.
pub struct Endpoint {
    pub port: u16,
    pub recs: Arc<Mutex<Vec<Rec>>>,
    pub conns: Arc<Mutex<u32>>,
}

fn reader(mut s: TcpStream, recs: Arc<Mutex<Vec<Rec>>>) {
    let mut b = [0u8; 64];
    loop {
        if s.read_exact(&mut b[..32]).is_err() {
            return;
        }
        let ty = u32at(&b, 0);
        let rec = if ty == 4 {
            if s.read_exact(&mut b[32..64]).is_err() {
                return;
            }
            Rec::Input {
                surface: u32at(&b, 4),
                kind: u32at(&b, 32),
                code: u32at(&b, 36),
                x: u32at(&b, 40) as i32,
                y: u32at(&b, 44) as i32,
                buttons: u32at(&b, 48),
                down: u32at(&b, 52),
            }
        } else if ty == 2 {
            Rec::Ack(u32at(&b, 4), u64at(&b, 16), u64at(&b, 24))
        } else {
            Rec::Other(ty)
        };
        recs.lock().unwrap().push(rec);
    }
}

impl Endpoint {
    pub fn on(port: u16) -> Endpoint {
        let l = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let port = l.local_addr().unwrap().port();
        let recs = Arc::new(Mutex::new(Vec::new()));
        let conns = Arc::new(Mutex::new(0));
        {
            let (recs, conns) = (recs.clone(), conns.clone());
            std::thread::spawn(move || {
                for s in l.incoming().flatten() {
                    *conns.lock().unwrap() += 1;
                    let r = recs.clone();
                    std::thread::spawn(move || reader(s, r));
                }
            });
        }
        Endpoint { port, recs, conns }
    }

    pub fn new() -> Endpoint {
        Endpoint::on(0)
    }

    pub fn acks(&self, sid: u32) -> Vec<(u64, u64)> {
        self.recs
            .lock()
            .unwrap()
            .iter()
            .filter_map(|r| match *r {
                Rec::Ack(s, f, e) if s == sid => Some((f, e)),
                _ => None,
            })
            .collect()
    }

    pub fn inputs(&self) -> Vec<Rec> {
        self.recs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| matches!(r, Rec::Input { .. }))
            .copied()
            .collect()
    }
}

/// A port nothing listens on yet.
pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

pub struct App {
    pub child: Child,
    pub out: Arc<Mutex<Vec<String>>>,
}

pub fn bin_exe(name: &str) -> std::path::PathBuf {
    let cur = std::env::current_exe().unwrap();
    let beside = cur.with_file_name(name);
    if beside.is_file() {
        return beside;
    }
    for anc in cur.ancestors().skip(1) {
        let cand = anc.join(name);
        if cand.is_file() {
            return cand;
        }
        let ex = anc.join("examples").join(name);
        if ex.is_file() {
            return ex;
        }
    }
    beside
}

pub fn ui_exe() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("BERINGIA_UI_EXE") {
        let pb = std::path::PathBuf::from(p);
        if pb.is_file() {
            return pb;
        }
    }
    bin_exe("beringia-ui.exe")
}

impl App {
    pub fn start(p: &Producer, port: u16, extra: &[&str]) -> App {
        App::start_env(p, port, extra, &[])
    }

    pub fn start_env(p: &Producer, port: u16, extra: &[&str], env: &[(&str, &str)]) -> App {
        let exe = ui_exe();
        let mut child = Command::new(&exe)
            .envs(env.iter().copied())
            .args([
                "--window",
                "--section",
                &p.name,
                "--control-tcp",
                &format!("127.0.0.1:{port}"),
                "--no-sound",
            ])
            .args(["--title", &format!("Beringia test {}", p.name)])
            .args(extra)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap_or_else(|e| panic!("{}: {e}", exe.display()));
        let out = Arc::new(Mutex::new(Vec::new()));
        {
            let out = out.clone();
            let r = child.stdout.take().unwrap();
            std::thread::spawn(move || {
                for l in BufReader::new(r).lines().map_while(Result::ok) {
                    out.lock().unwrap().push(l);
                }
            });
        }
        App { child, out }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Waits for it to end (--seconds) and gives its summary's fields.
    pub fn finish(mut self) -> std::collections::HashMap<String, String> {
        let _ = self.child.wait();
        std::thread::sleep(Duration::from_millis(100));
        let out = self.out.lock().unwrap();
        let line = out.iter().find(|l| l.contains("summary")).cloned().unwrap_or_default();
        line.split_whitespace()
            .filter_map(|w| w.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug, Clone)]
pub struct Win {
    pub hwnd: HWND,
    pub class: String,
    pub title: String,
    pub style: u32,
    pub exstyle: u32,
    pub client: (i32, i32),
    pub visible: bool,
}

/// The process's top-level windows.
pub fn windows_of(pid: u32) -> Vec<Win> {
    struct Ctx {
        pid: u32,
        out: Vec<Win>,
    }
    extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: the context passed below; queries of a window
        unsafe {
            let ctx = &mut *(lp.0 as *mut Ctx);
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == ctx.pid {
                let mut c = [0u16; 64];
                let n = GetClassNameW(hwnd, &mut c);
                let mut t = [0u16; 128];
                let m = GetWindowTextW(hwnd, &mut t);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                ctx.out.push(Win {
                    hwnd,
                    class: String::from_utf16_lossy(&c[..n as usize]),
                    title: String::from_utf16_lossy(&t[..m as usize]),
                    style: GetWindowLongW(hwnd, GWL_STYLE) as u32,
                    exstyle: GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
                    client: (r.right - r.left, r.bottom - r.top),
                    visible: IsWindowVisible(hwnd).as_bool(),
                });
            }
        }
        BOOL(1)
    }
    let mut ctx = Ctx { pid, out: Vec::new() };
    // SAFETY: the enumeration with the context above
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

/// The process's window surfaces (class BeringiaSurface), visible or not.
pub fn surface_windows(pid: u32) -> Vec<Win> {
    windows_of(pid)
        .into_iter()
        .filter(|w| w.class == "BeringiaSurface")
        .collect()
}

pub fn desktop_window(pid: u32) -> Option<Win> {
    windows_of(pid).into_iter().find(|w| w.class == "BeringiaDesktop")
}

pub fn window_for(pid: u32, id: u32) -> Option<Win> {
    surface_windows(pid)
        .into_iter()
        .find(|w| w.title == format!("Beringia surface {id}"))
}
