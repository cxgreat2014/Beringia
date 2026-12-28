// SPDX-License-Identifier: GPL-2.0-only
//! The line protocol between beringia-windows (the presenter) and beringia-displays-agent (macOS, in the user's
//! session), over `beringia exec … beringia-displays-agent --ctl`. One message a line, fields split by spaces; a
//! window's title is the last field, with `%`, spaces and control characters written as `%XX`.
//!
//! The presenter sends:
//!   `layout VX VY VW VH DX DY DW DH DPI MODE` (the Windows virtual screen, the desktop window's client area or the
//!   windows-only mode's notional desktop, its DPI; MODE `borderless` or `windows`),
//!   `raise WID`, `move WID X Y` (macOS global points), `close WID`, `minimize WID`,
//!   `pointer X Y BUTTONS` (macOS global points, a bit per button), `menubar shown|hidden`, `scroll DX DY` (lines),
//!   `carry X Y` (a drag that began on display 1 left the desktop window at that display 1 point).
//! The agent sends:
//!   `display D2W D2H D2X D2Y ID` (display 2 as it was made),
//!   `clock HZ` (the rate of the machine's time-stamp counter, which the times below are counts of; not sent when
//!   macOS does not tell it),
//!   `windows SEQ N TIME`, then N lines `w WID PID LAYER X Y W H ORDER TITLE` (the windows on display 2, front to back;
//!   points within display 2; TIME: the counter just before they were read, 0 or left out when it is not known),
//!   `tick TIME` (the windows read at TIME were those of the last `windows`; sent while they move),
//!   `windows1 SEQ N`, then N `w` lines as for `windows` (windows-only mode: display 1's menu bar, its status items
//!   and the menus and popups open on display 1, in display 1's points),
//!   `gone` (the agent is ending: display 2 goes, and every window shown from it must close).
use crate::layout::{Mode, Rect};
use std::fmt;

/// A window on display 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win {
    pub wid: u32,
    pub pid: i32,
    pub layer: i32,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub order: u32,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Layout {
        win_virtual: Rect,
        desktop: Rect,
        dpi: u32,
        mode: Mode,
    },
    Raise(u32),
    Move {
        wid: u32,
        x: f64,
        y: f64,
    },
    Close(u32),
    Minimize(u32),
    Pointer {
        x: f64,
        y: f64,
        buttons: u32,
    },
    Menubar(bool),
    /// The wheel: lines, + up and right
    Scroll {
        dx: i32,
        dy: i32,
    },
    /// A drag that began on display 1 left the desktop window at this display 1 point: the window under it goes to
    /// display 2 at the same screen place and the drag goes on there
    Carry {
        x: f64,
        y: f64,
    },
    /// Request macOS Display 1 dynamic resolution change (VMware-style auto-fit, v0.3.0 / 6.1).
    Resize {
        w: u32,
        h: u32,
    },
    /// Release virtual display 2 and restore Dock auto-hide while keeping the `--ctl` link alive (for Window mode
    /// dynamic resolution auto-fit).
    Release,
    /// Bidirectional UTF-8 clipboard text sync (v0.4.0).
    ClipText(String),
    /// Bidirectional PNG clipboard image sync, base64-encoded (v0.4.0).
    ClipImage(String),
    /// Bidirectional clipboard file list (guest POSIX paths, e.g. `/Volumes/C/...` for zero-copy BeringiaFS, v0.4.0).
    ClipFiles(Vec<String>),
    /// Host -> guest zero-TCC UTF-8 / CJK / Emoji IME text injection (v0.4.0).
    TextInput(String),
    /// Host -> guest coordinate drag-and-drop of file paths at macOS global point `(x, y)` (v0.4.0).
    DropFiles {
        x: f64,
        y: f64,
        paths: Vec<String>,
    },
    /// Mutually exclusive IME ownership mode (v1.2.0 Option A): `true` = Windows host owns IME (lock macOS to ASCII);
    /// `false` = macOS owns IME (never override macOS input source).
    ImeWindows(bool),
    Display {
        w: u32,
        h: u32,
        x: i32,
        y: i32,
        id: u32,
    },
    /// The rate of the counter the times are counts of
    Clock {
        hz: u64,
    },
    Windows {
        seq: u64,
        /// the counter just before the windows were read (0: not known)
        time: u64,
        list: Vec<Win>,
    },
    /// The windows read at `time` were those of the last `Windows`
    Tick {
        time: u64,
    },
    /// Display 1's menus (windows-only mode)
    Windows1 {
        seq: u64,
        list: Vec<Win>,
    },
    /// Base64-encoded 64x64 RGBA PNG icon for a macOS app process (`pid`) so Windows displays each detached macOS
    /// window's own app icon on the Windows taskbar instead of Beringia's generic icon.
    AppIcon {
        pid: i32,
        png_b64: String,
    },
    Gone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtoError(pub String);

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "protocol: {}", self.0)
    }
}

impl std::error::Error for ProtoError {}

/// A title as one field: `%`, whitespace and control characters as `%XX` (UTF-8 bytes); everything else as it is.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '%' || c.is_whitespace() || c.is_control() {
            let mut b = [0u8; 4];
            for byte in c.encode_utf8(&mut b).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn unescape(s: &str) -> Result<String, ProtoError> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s
                .get(i + 1..i + 3)
                .ok_or_else(|| ProtoError(format!("bad escape in {s:?}")))?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| ProtoError(format!("bad escape in {s:?}")))?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ProtoError(format!("title not UTF-8: {s:?}")))
}

fn win_line(w: &Win) -> String {
    format!(
        "w {} {} {} {} {} {} {} {} {}",
        w.wid,
        w.pid,
        w.layer,
        w.x,
        w.y,
        w.w,
        w.h,
        w.order,
        escape(&w.title)
    )
}

/// The message's line, or lines for `windows` (each ends with a newline).
pub fn format(m: &Msg) -> String {
    match m {
        Msg::Layout {
            win_virtual: v,
            desktop: d,
            dpi,
            mode,
        } => {
            format!(
                "layout {} {} {} {} {} {} {} {} {dpi} {}\n",
                v.x,
                v.y,
                v.w,
                v.h,
                d.x,
                d.y,
                d.w,
                d.h,
                match mode {
                    Mode::Borderless => "borderless",
                    Mode::Windows => "windows",
                }
            )
        }
        Msg::Raise(w) => format!("raise {w}\n"),
        Msg::Move { wid, x, y } => format!("move {wid} {x} {y}\n"),
        Msg::Close(w) => format!("close {w}\n"),
        Msg::Minimize(w) => format!("minimize {w}\n"),
        Msg::Pointer { x, y, buttons } => format!("pointer {x} {y} {buttons}\n"),
        Msg::Menubar(shown) => format!("menubar {}\n", if *shown { "shown" } else { "hidden" }),
        Msg::Scroll { dx, dy } => format!("scroll {dx} {dy}\n"),
        Msg::Carry { x, y } => format!("carry {x} {y}\n"),
        Msg::Resize { w, h } => format!("resize {w} {h}\n"),
        Msg::Release => "release\n".into(),
        Msg::ClipText(text) => format!("cliptext {}\n", escape(text)),
        Msg::ClipImage(b64) => format!("clipimg {b64}\n"),
        Msg::ClipFiles(paths) => {
            let mut s = format!("clipfiles {}", paths.len());
            for p in paths {
                s.push(' ');
                s.push_str(&escape(p));
            }
            s.push('\n');
            s
        }
        Msg::TextInput(text) => format!("textinput {}\n", escape(text)),
        Msg::DropFiles { x, y, paths } => {
            let mut s = format!("dropfiles {x} {y} {}", paths.len());
            for p in paths {
                s.push(' ');
                s.push_str(&escape(p));
            }
            s.push('\n');
            s
        }
        Msg::ImeWindows(win) => format!("ime {}\n", if *win { "windows" } else { "macos" }),
        Msg::Display { w, h, x, y, id } => format!("display {w} {h} {x} {y} {id}\n"),
        Msg::Clock { hz } => format!("clock {hz}\n"),
        Msg::Tick { time } => format!("tick {time}\n"),
        Msg::Windows { seq, list, .. } | Msg::Windows1 { seq, list } => {
            let mut s = match m {
                Msg::Windows { time, .. } => format!("windows {seq} {} {time}\n", list.len()),
                _ => format!("windows1 {seq} {}\n", list.len()),
            };
            for w in list {
                s.push_str(&win_line(w));
                s.push('\n');
            }
            s
        }
        Msg::AppIcon { pid, png_b64 } => format!("appicon {pid} {png_b64}\n"),
        Msg::Gone => "gone\n".into(),
    }
}

fn num<T: std::str::FromStr>(f: &str, line: &str) -> Result<T, ProtoError> {
    f.parse()
        .map_err(|_| ProtoError(format!("bad number {f:?} in {line:?}")))
}

fn fields<'a>(line: &'a str, f: &[&'a str], n: usize) -> Result<(), ProtoError> {
    if f.len() == n {
        Ok(())
    } else {
        Err(ProtoError(format!(
            "{} fields where {n} were expected: {line:?}",
            f.len()
        )))
    }
}

fn parse_win(line: &str) -> Result<Win, ProtoError> {
    let mut it = line.splitn(10, ' ');
    let f: Vec<&str> = it.by_ref().take(9).collect();
    if f.len() != 9 || f[0] != "w" {
        return Err(ProtoError(format!("not a window line: {line:?}")));
    }
    Ok(Win {
        wid: num(f[1], line)?,
        pid: num(f[2], line)?,
        layer: num(f[3], line)?,
        x: num(f[4], line)?,
        y: num(f[5], line)?,
        w: num(f[6], line)?,
        h: num(f[7], line)?,
        order: num(f[8], line)?,
        title: unescape(it.next().unwrap_or(""))?,
    })
}

/// A `windows` (false) or `windows1` (true) block's message.
fn block_msg(d1: bool, seq: u64, time: u64, list: Vec<Win>) -> Msg {
    if d1 {
        Msg::Windows1 { seq, list }
    } else {
        Msg::Windows { seq, time, list }
    }
}

/// Lines in, messages out: a `windows` or `windows1` block is returned when its last `w` line has come.
#[derive(Default)]
pub struct Reader {
    block: Option<(bool, u64, u64, usize, Vec<Win>)>,
}

impl Reader {
    pub fn new() -> Reader {
        Reader::default()
    }

    pub fn push(&mut self, line: &str) -> Result<Option<Msg>, ProtoError> {
        let line = line.trim_end_matches(['\r', '\n']);
        if let Some((d1, seq, time, n, mut list)) = self.block.take() {
            list.push(parse_win(line)?);
            if list.len() == n {
                return Ok(Some(block_msg(d1, seq, time, list)));
            }
            self.block = Some((d1, seq, time, n, list));
            return Ok(None);
        }
        let f: Vec<&str> = line.split(' ').collect();
        let m = match f[0] {
            "layout" => {
                fields(line, &f, 11)?;
                let r = |i: usize| -> Result<Rect, ProtoError> {
                    Ok(Rect {
                        x: num(f[i], line)?,
                        y: num(f[i + 1], line)?,
                        w: num(f[i + 2], line)?,
                        h: num(f[i + 3], line)?,
                    })
                };
                Msg::Layout {
                    win_virtual: r(1)?,
                    desktop: r(5)?,
                    dpi: num(f[9], line)?,
                    mode: match f[10] {
                        "borderless" => Mode::Borderless,
                        "windows" => Mode::Windows,
                        _ => return Err(ProtoError(format!("layout mode borderless|windows: {line:?}"))),
                    },
                }
            }
            "raise" | "close" | "minimize" => {
                fields(line, &f, 2)?;
                let w = num(f[1], line)?;
                match f[0] {
                    "raise" => Msg::Raise(w),
                    "close" => Msg::Close(w),
                    _ => Msg::Minimize(w),
                }
            }
            "move" => {
                fields(line, &f, 4)?;
                Msg::Move {
                    wid: num(f[1], line)?,
                    x: num(f[2], line)?,
                    y: num(f[3], line)?,
                }
            }
            "pointer" => {
                fields(line, &f, 4)?;
                Msg::Pointer {
                    x: num(f[1], line)?,
                    y: num(f[2], line)?,
                    buttons: num(f[3], line)?,
                }
            }
            "menubar" => {
                fields(line, &f, 2)?;
                match f[1] {
                    "shown" => Msg::Menubar(true),
                    "hidden" => Msg::Menubar(false),
                    _ => return Err(ProtoError(format!("menubar shown|hidden: {line:?}"))),
                }
            }
            "scroll" => {
                fields(line, &f, 3)?;
                Msg::Scroll {
                    dx: num(f[1], line)?,
                    dy: num(f[2], line)?,
                }
            }
            "carry" => {
                fields(line, &f, 3)?;
                Msg::Carry {
                    x: num(f[1], line)?,
                    y: num(f[2], line)?,
                }
            }
            "resize" => {
                fields(line, &f, 3)?;
                Msg::Resize {
                    w: num(f[1], line)?,
                    h: num(f[2], line)?,
                }
            }
            "release" => {
                fields(line, &f, 1)?;
                Msg::Release
            }
            "cliptext" => {
                let raw = line.strip_prefix("cliptext ").unwrap_or("");
                Msg::ClipText(unescape(raw)?)
            }
            "clipimg" => {
                fields(line, &f, 2)?;
                Msg::ClipImage(f[1].to_string())
            }
            "clipfiles" => {
                if f.len() < 2 {
                    return Err(ProtoError(format!("clipfiles needs count: {line:?}")));
                }
                let n: usize = num(f[1], line)?;
                fields(line, &f, 2 + n)?;
                let mut paths = Vec::with_capacity(n);
                for item in &f[2..] {
                    paths.push(unescape(item)?);
                }
                Msg::ClipFiles(paths)
            }
            "textinput" => {
                let raw = line.strip_prefix("textinput ").unwrap_or("");
                Msg::TextInput(unescape(raw)?)
            }
            "dropfiles" => {
                if f.len() < 4 {
                    return Err(ProtoError(format!("dropfiles needs x y count: {line:?}")));
                }
                let x: f64 = num(f[1], line)?;
                let y: f64 = num(f[2], line)?;
                let n: usize = num(f[3], line)?;
                fields(line, &f, 4 + n)?;
                let mut paths = Vec::with_capacity(n);
                for item in &f[4..] {
                    paths.push(unescape(item)?);
                }
                Msg::DropFiles { x, y, paths }
            }
            "ime" => {
                fields(line, &f, 2)?;
                match f[1] {
                    "windows" => Msg::ImeWindows(true),
                    "macos" => Msg::ImeWindows(false),
                    _ => return Err(ProtoError(format!("ime macos|windows: {line:?}"))),
                }
            }
            "display" => {
                fields(line, &f, 6)?;
                Msg::Display {
                    w: num(f[1], line)?,
                    h: num(f[2], line)?,
                    x: num(f[3], line)?,
                    y: num(f[4], line)?,
                    id: num(f[5], line)?,
                }
            }
            "windows" | "windows1" => {
                let d1 = f[0] == "windows1";
                // display 2's block may carry the time it was read at (an agent before that sends three fields)
                let timed = !d1 && f.len() == 4;
                fields(line, &f, if timed { 4 } else { 3 })?;
                let (seq, n): (u64, usize) = (num(f[1], line)?, num(f[2], line)?);
                let time = if timed { num(f[3], line)? } else { 0 };
                if n == 0 {
                    return Ok(Some(block_msg(d1, seq, time, vec![])));
                }
                self.block = Some((d1, seq, time, n, Vec::with_capacity(n)));
                return Ok(None);
            }
            "clock" => {
                fields(line, &f, 2)?;
                Msg::Clock { hz: num(f[1], line)? }
            }
            "appicon" => {
                fields(line, &f, 3)?;
                Msg::AppIcon {
                    pid: num(f[1], line)?,
                    png_b64: f[2].to_string(),
                }
            }
            "tick" => {
                fields(line, &f, 2)?;
                Msg::Tick { time: num(f[1], line)? }
            }
            "gone" => {
                fields(line, &f, 1)?;
                Msg::Gone
            }
            _ => return Err(ProtoError(format!("unknown message: {line:?}"))),
        };
        Ok(Some(m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(text: &str) -> Vec<Msg> {
        let mut r = Reader::new();
        text.lines().filter_map(|l| r.push(l).unwrap()).collect()
    }

    #[test]
    fn test_parse_layout() {
        let m = Reader::new()
            .push("layout 0 0 2560 1440 100 100 1280 800 96 borderless")
            .unwrap()
            .unwrap();
        assert_eq!(
            m,
            Msg::Layout {
                win_virtual: Rect {
                    x: 0,
                    y: 0,
                    w: 2560,
                    h: 1440
                },
                desktop: Rect {
                    x: 100,
                    y: 100,
                    w: 1280,
                    h: 800
                },
                dpi: 96,
                mode: Mode::Borderless,
            }
        );
        assert_eq!(format(&m), "layout 0 0 2560 1440 100 100 1280 800 96 borderless\n");
    }

    #[test]
    fn layout_carries_the_mode() {
        for mode in [Mode::Borderless, Mode::Windows] {
            let m = Msg::Layout {
                win_virtual: Rect {
                    x: -1920,
                    y: 0,
                    w: 3840,
                    h: 1080,
                },
                desktop: Rect {
                    x: 0,
                    y: 0,
                    w: 1280,
                    h: 800,
                },
                dpi: 120,
                mode,
            };
            assert_eq!(feed(&format(&m)), vec![m]);
        }
        assert!(format(&Msg::Layout {
            win_virtual: Rect::default(),
            desktop: Rect::default(),
            dpi: 96,
            mode: Mode::Windows
        })
        .ends_with(" windows\n"));
    }

    #[test]
    fn a_layout_without_its_mode_is_refused() {
        assert!(Reader::new().push("layout 0 0 2560 1440 100 100 1280 800 96").is_err());
        assert!(Reader::new()
            .push("layout 0 0 2560 1440 100 100 1280 800 96 desktop")
            .is_err());
    }

    #[test]
    fn test_windows_block_round_trip() {
        let w = |wid, title: &str| Win {
            wid,
            pid: 300 + wid as i32,
            layer: 0,
            x: -5,
            y: 40,
            w: 640,
            h: 480,
            order: wid,
            title: title.into(),
        };
        let m = Msg::Windows {
            seq: 7,
            time: 0,
            list: vec![w(1, "Untitled 2"), w(2, "100% done"), w(3, "文稿 — 编辑")],
        };
        let text = format(&m);
        assert_eq!(text.lines().count(), 4);
        assert_eq!(feed(&text), vec![m]);
    }

    #[test]
    fn test_every_message_round_trips() {
        let all = vec![
            Msg::Raise(9),
            Msg::Move {
                wid: 9,
                x: -1920.0,
                y: 22.5,
            },
            Msg::Close(9),
            Msg::Minimize(9),
            Msg::Pointer {
                x: 100.25,
                y: 200.0,
                buttons: 1,
            },
            Msg::Menubar(true),
            Msg::Menubar(false),
            Msg::Scroll { dx: -3, dy: 2 },
            Msg::Carry { x: 1279.5, y: 15.0 },
            Msg::Display {
                w: 4480,
                h: 1440,
                x: -1920,
                y: 0,
                id: 5,
            },
            Msg::Windows {
                seq: 1,
                time: 0,
                list: vec![],
            },
            Msg::Gone,
        ];
        let text: String = all.iter().map(format).collect();
        assert_eq!(feed(&text), all);
    }

    #[test]
    fn windows1_round_trips() {
        let w = Win {
            wid: 19,
            pid: 120,
            layer: 24,
            x: 0,
            y: 0,
            w: 1280,
            h: 24,
            order: 0,
            title: "Menubar".into(),
        };
        let all = vec![
            Msg::Windows1 {
                seq: 4,
                list: vec![
                    w.clone(),
                    Win {
                        wid: 90,
                        layer: 101,
                        ..w
                    },
                ],
            },
            Msg::Windows1 { seq: 5, list: vec![] },
            Msg::Windows {
                seq: 5,
                time: 0,
                list: vec![],
            },
        ];
        let text: String = all.iter().map(format).collect();
        assert!(text.starts_with("windows1 4 2\n"));
        assert_eq!(feed(&text), all);
    }

    #[test]
    fn test_rejects_garbage() {
        assert!(Reader::new().push("layout 1 2").is_err());
        assert!(Reader::new().push("w x").is_err());
        assert!(Reader::new().push("").is_err());
        assert!(Reader::new().push("menubar maybe").is_err());
        let mut r = Reader::new();
        assert_eq!(r.push("windows 3 1").unwrap(), None);
        assert!(r.push("gone").is_err(), "a block's line must be a window");
    }

    #[test]
    fn test_agent_gone_closes_the_windows() {
        assert_eq!(Reader::new().push("gone").unwrap(), Some(Msg::Gone));
    }

    #[test]
    fn a_windows_block_carries_the_time_it_was_read_at() {
        let m = Msg::Windows {
            seq: 7,
            time: 123,
            list: vec![Win {
                wid: 1,
                pid: 2,
                layer: 0,
                x: 3,
                y: 4,
                w: 5,
                h: 6,
                order: 0,
                title: "a".into(),
            }],
        };
        let text = format(&m);
        assert!(text.starts_with("windows 7 1 123\n"), "{text}");
        let mut r = Reader::new();
        let got: Vec<Msg> = text.lines().filter_map(|l| r.push(l).unwrap()).collect();
        assert_eq!(got, vec![m]);
        assert_eq!(
            Reader::new().push("windows 3 0 99").unwrap(),
            Some(Msg::Windows {
                seq: 3,
                time: 99,
                list: vec![]
            })
        );
    }

    #[test]
    fn a_windows_block_without_a_time_reads_as_zero() {
        assert_eq!(
            Reader::new().push("windows 3 0").unwrap(),
            Some(Msg::Windows {
                seq: 3,
                time: 0,
                list: vec![]
            })
        );
        assert!(
            Reader::new().push("windows1 3 0 5").is_err(),
            "display 1's block has no time"
        );
    }

    #[test]
    fn the_clock_and_tick_lines_round_trip() {
        for m in [Msg::Clock { hz: 2_904_000_000 }, Msg::Tick { time: 77 }] {
            assert_eq!(Reader::new().push(format(&m).trim_end()).unwrap(), Some(m));
        }
    }

    #[test]
    fn v040_interop_messages_round_trip() {
        let msgs = vec![
            Msg::ClipText("你好 Beringia 100%\nline2".into()),
            Msg::ClipImage("iVBORw0KGgo=".into()),
            Msg::ClipFiles(vec![
                "/Volumes/C/Users/me/My File.txt".into(),
                "/Volumes/D/a%20b".into(),
            ]),
            Msg::TextInput("中文输入 🎉".into()),
            Msg::DropFiles {
                x: 420.5,
                y: 310.25,
                paths: vec!["/Volumes/C/Temp/test.png".into()],
            },
            Msg::Resize { w: 1440, h: 900 },
            Msg::Release,
            Msg::ImeWindows(true),
            Msg::ImeWindows(false),
        ];
        let wire: String = msgs.iter().map(format).collect();
        assert_eq!(feed(&wire), msgs);
    }

    #[test]
    fn large_multiline_utf8_cliptext_and_clipimage_round_trip() {
        // Simulates copying a ~64 KiB macOS crash report (UTF-8 + CJK + newlines + `%`) and a ~128 KiB PNG image.
        let line = "2026-12-24 04:01:22 WindowServer[166] 测试 100% — MetalDevice OK\n";
        let big_text = line.repeat(1024);
        assert!(big_text.len() > 64 * 1024);
        let big_img = "A".repeat(128 * 1024);
        let msgs = vec![Msg::ClipText(big_text), Msg::ClipImage(big_img)];
        let wire: String = msgs.iter().map(format).collect();
        assert_eq!(feed(&wire), msgs);
    }

    #[test]
    fn appicon_message_round_trips() {
        let m = Msg::AppIcon {
            pid: 4242,
            png_b64: "iVBORw0KGgo=".into(),
        };
        let wire = format(&m);
        assert_eq!(wire, "appicon 4242 iVBORw0KGgo=\n");
        assert_eq!(feed(&wire), vec![m]);
    }
}
