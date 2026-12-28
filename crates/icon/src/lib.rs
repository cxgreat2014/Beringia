// SPDX-License-Identifier: GPL-2.0-only
//! The programs' icon (README.md): the files `cargo xtask icons` renders from svg/ into assets/, what the programs read
//! of them, and [`embed`], the build-script step that puts the ICO into a Windows program. The rendered files are
//! compiled in only with the feature `bytes` (the panel's), so xtask, which renders them, never needs them to exist.
use std::path::{Path, PathBuf};
use std::process::Command;

pub mod icns;

/// The sources: the master (beringia.svg, 1024 units), the small sizes' own drawings and the tray's.
pub const SVG: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/svg");
/// What `cargo xtask icons` renders from them.
pub const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets");

/// The ICO's images: their size in pixels and their source in svg/. Up to 48 px each size has a drawing of its own
/// (the master's cable and hangers would be under a pixel); from 64 px up the master.
pub const ICO_IMAGES: [(u32, &str); 8] = [
    (16, "beringia-16.svg"),
    (20, "beringia-20.svg"),
    (24, "beringia-24.svg"),
    (32, "beringia-32.svg"),
    (48, "beringia-48.svg"),
    (64, "beringia.svg"),
    (128, "beringia.svg"),
    (256, "beringia.svg"),
];

/// The windows' icon: the master at this size, as a PNG.
pub const WINDOW_SIZE: u32 = 256;
#[cfg(feature = "bytes")]
pub const WINDOW_PNG: &[u8] = include_bytes!("../assets/beringia-256.png");

/// The tray's sizes (Windows' small-icon size at 100, 125, 150 and 200 % scaling); each has an image for macOS
/// running (a green dot) and one for macOS stopped (a grey ring).
pub const TRAY_SIZES: [u32; 4] = [16, 20, 24, 32];
#[cfg(feature = "bytes")]
const TRAY: [[&[u8]; 2]; 4] = [
    [
        include_bytes!("../assets/tray-16-off.png"),
        include_bytes!("../assets/tray-16-on.png"),
    ],
    [
        include_bytes!("../assets/tray-20-off.png"),
        include_bytes!("../assets/tray-20-on.png"),
    ],
    [
        include_bytes!("../assets/tray-24-off.png"),
        include_bytes!("../assets/tray-24-on.png"),
    ],
    [
        include_bytes!("../assets/tray-32-off.png"),
        include_bytes!("../assets/tray-32-on.png"),
    ],
];

/// The tray image for a small icon `metric` pixels wide: the smallest size not smaller than it, else the largest
/// (Windows scales it down to fit).
pub fn tray_size(metric: u32) -> u32 {
    TRAY_SIZES
        .iter()
        .copied()
        .find(|&s| s >= metric)
        .unwrap_or(TRAY_SIZES[TRAY_SIZES.len() - 1])
}

/// The tray image's PNG for a small icon `metric` pixels wide; `on` while macOS runs.
#[cfg(feature = "bytes")]
pub fn tray_png(metric: u32, on: bool) -> &'static [u8] {
    let size = tray_size(metric);
    let i = TRAY_SIZES.iter().position(|&s| s == size).unwrap_or(0);
    TRAY[i][usize::from(on)]
}

/// The resource script that makes the ICO the program's icon 1 (windres takes forward slashes in the quoted path).
pub fn rc_text(ico: &Path) -> String {
    format!("1 ICON \"{}\"\n", ico.display().to_string().replace('\\', "/"))
}

/// The resource compiler: WINDRES if set, else windres on a Windows host, else MinGW-w64's
/// x86_64-w64-mingw32-windres (the cross linker's binutils; xtask::windows builds with that linker).
fn windres() -> String {
    match std::env::var("WINDRES") {
        Ok(w) if !w.is_empty() => w,
        _ if cfg!(windows) => "windres".into(),
        _ => "x86_64-w64-mingw32-windres".into(),
    }
}

/// Locate Windows SDK `rc.exe` for MSVC builds (checks `RC`, `PATH`, then standard Windows Kits 10 bin dirs).
fn find_msvc_rc() -> Option<PathBuf> {
    if let Ok(rc) = std::env::var("RC") {
        let p = PathBuf::from(&rc);
        if !rc.is_empty() && p.is_file() {
            return Some(p);
        }
    }
    if Command::new("rc.exe")
        .arg("/?")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
    {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(rd) = std::fs::read_dir(kits) {
        let mut versions: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        versions.sort();
        for dir in versions.into_iter().rev() {
            let cand = dir.join("x64").join("rc.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// For a build script: when the target is Windows (GNU via `windres` or MSVC via Windows SDK `rc.exe`), compile the
/// resource script and link it into the package's programs (`cargo:rustc-link-arg-bins`), so Explorer, the taskbar
/// and Alt+Tab show the Beringia icon. For other targets it does nothing.
pub fn embed() {
    let ico = Path::new(ASSETS).join("beringia.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    println!("cargo:rerun-if-env-changed=WINDRES");
    println!("cargo:rerun-if-env-changed=RC");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR, set for a build script"));
    let rc = out.join("beringia-icon.rc");
    std::fs::write(&rc, rc_text(&ico)).unwrap_or_else(|e| panic!("{}: {e}", rc.display()));
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let Some(rc_exe) = find_msvc_rc() else {
            println!("cargo:warning=beringia-icon: rc.exe not found; executable will rely on runtime WM_SETICON");
            return;
        };
        let res = out.join("beringia-icon.res");
        let status = Command::new(&rc_exe)
            .arg("/nologo")
            .arg("/fo")
            .arg(&res)
            .arg(&rc)
            .status()
            .unwrap_or_else(|e| panic!("{}: {e}", rc_exe.display()));
        assert!(status.success(), "{} {}: {status}", rc_exe.display(), rc.display());
        println!("cargo:rustc-link-arg-bins={}", res.display());
        return;
    }
    let obj = out.join("beringia-icon.o");
    let windres = windres();
    let status = Command::new(&windres)
        .arg("--input")
        .arg(&rc)
        .arg("--output")
        .arg(&obj)
        .arg("--output-format=coff")
        .status()
        .unwrap_or_else(|e| panic!("{windres}: {e} (MinGW-w64's binutils: apt install binutils-mingw-w64-x86-64)"));
    assert!(status.success(), "{windres} {}: {status}", rc.display());
    println!("cargo:rustc-link-arg-bins={}", obj.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG's width and height (its IHDR chunk follows the signature).
    fn dims(png: &[u8]) -> (u32, u32) {
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "a PNG");
        assert_eq!(&png[12..16], b"IHDR");
        let be = |i: usize| u32::from_be_bytes(png[i..i + 4].try_into().unwrap());
        (be(16), be(20))
    }

    #[test]
    fn the_tray_takes_the_smallest_size_that_is_not_smaller() {
        for (metric, size) in [
            (0, 16),
            (16, 16),
            (17, 20),
            (20, 20),
            (24, 24),
            (25, 32),
            (32, 32),
            (40, 32),
        ] {
            assert_eq!(tray_size(metric), size, "metric {metric}");
        }
    }

    #[cfg(feature = "bytes")]
    #[test]
    fn each_tray_image_has_its_size_and_the_states_differ() {
        for s in TRAY_SIZES {
            assert_eq!(dims(tray_png(s, true)), (s, s));
            assert_eq!(dims(tray_png(s, false)), (s, s));
            assert_ne!(tray_png(s, true), tray_png(s, false), "size {s}");
        }
    }

    #[cfg(feature = "bytes")]
    #[test]
    fn the_window_icon_is_the_master_at_256() {
        assert_eq!(dims(WINDOW_PNG), (WINDOW_SIZE, WINDOW_SIZE));
    }

    #[test]
    fn the_ico_holds_each_size_as_a_png() {
        let ico = std::fs::read(Path::new(ASSETS).join("beringia.ico")).unwrap();
        let le16 = |i: usize| u16::from_le_bytes(ico[i..i + 2].try_into().unwrap());
        let le32 = |i: usize| u32::from_le_bytes(ico[i..i + 4].try_into().unwrap()) as usize;
        assert_eq!((le16(0), le16(2), le16(4)), (0, 1, ICO_IMAGES.len() as u16));
        for (n, (size, _)) in ICO_IMAGES.iter().enumerate() {
            let e = 6 + 16 * n;
            let byte = if *size >= 256 { 0 } else { *size as u8 };
            assert_eq!((ico[e], ico[e + 1]), (byte, byte), "entry {n}");
            let (len, off) = (le32(e + 8), le32(e + 12));
            assert_eq!(dims(&ico[off..off + len]), (*size, *size), "entry {n}");
        }
    }

    #[test]
    fn the_resource_script_names_the_ico_as_icon_1() {
        assert_eq!(rc_text(Path::new("/a/b.ico")), "1 ICON \"/a/b.ico\"\n");
        assert_eq!(rc_text(Path::new(r"C:\a\b.ico")), "1 ICON \"C:/a/b.ico\"\n");
    }
}
