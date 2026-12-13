<!-- SPDX-License-Identifier: GPL-2.0-only -->
# crates/app: beringia.exe

The control panel of the macOS Beringia runs on this PC: its overview (power, the live picture, processor and
memory, the system log), its configuration, its storage (the system disk, a VHDX), installing and updating it, and in
developer mode the test queue. The design is the GUI v1.0 canvas (r0 plan `2026-12-14-gui-v1`).

- The window has no system frame: macOS's red, yellow and green lights (`src/chrome.rs`); Mica behind it on Windows 11
  22H2 and later, a solid background before that.
- Light or dark follows Windows unless Settings pins one; colors and sizes only from `src/theme.rs`.
- Every string in `src/i18n/{zh,en}.rs` (简体中文, English).
- After a boot it lives in the tray: the icon's dot follows macOS, a click opens the panel (the overview, compact);
  closing the window while macOS runs only hides it. One instance: a second launch brings the first to the front.
  The status pill is off unless Settings turns it on.
- Built for Windows by `cargo xtask windows` (`$BERINGIA_BUILD/windows/beringia.exe`); the library and its tests run
  on Linux as well: `cargo test -p beringia-app`.

## Fonts (bundled, `assets/fonts`)

| Font | Files | License |
|---|---|---|
| Inter 4.1 (rsms/inter) | Regular, SemiBold, Bold | SIL OFL 1.1, `Inter-OFL.txt` |
| Noto Sans SC (notofonts/noto-cjk, SubsetOTF) | Regular, Bold | SIL OFL 1.1, `NotoSansSC-OFL.txt` |
| JetBrains Mono 2.304 | Regular | SIL OFL 1.1, `JetBrainsMono-OFL.txt` |

Static weights: egui draws a variable font at its default instance only.

## Dependencies

| Crate | Version | License | For |
|---|---|---|---|
| `eframe`, `egui` | 0.38 | MIT OR Apache-2.0 | The window and its widgets |
| `egui_kittest` (tests) | 0.38 | MIT OR Apache-2.0 | Driving the screens in tests through their accessibility tree |
| `windows` | 0.62 | MIT OR Apache-2.0 | Mica (DWM) on Windows |
| `raw-window-handle` | 0.6 | MIT OR Apache-2.0 OR Zlib | The window's HWND |
| `tray-icon` | 0.28 | MIT OR Apache-2.0 | The tray icon and its menu (Windows) |
| `serde`, `serde_json` | 1 | MIT OR Apache-2.0 | The backend's JSON |
