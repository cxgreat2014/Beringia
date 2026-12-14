<!-- SPDX-License-Identifier: GPL-2.0-only -->
# crates/app: beringia-ui.exe

The control panel of the macOS Beringia runs on this PC: its overview (power, the live picture, processor and
memory, the system log), its configuration, its storage (the system disk, a VHDX), installing and updating it, and in
developer mode the test queue. The design is the GUI v1.0 canvas (r0 plan `2026-12-14-gui-v1`).

- The window has no system frame: macOS's red, yellow and green lights (`src/chrome.rs`); Acrylic behind it on Windows
  11 22H2 and later (what is behind the window shows through, blurred) with the canvas's three color fields drawn under
  the translucent fill, the fields on a solid ground before that.
- Screens are placed with the canvas's own measures (`src/ui/kit.rs`: boxes at rects, shadows, text measured before it
  is put; `src/ui/form.rs`: grouped lists and their controls; `src/ui/icons.rs`: the canvas's SVG icons).
- What the user changes takes effect: the configuration is `beringia config`'s (`config show --json`, `config set`,
  `config limits`), read at the start and written at once; beringia-ui.exe's own settings (language, light or dark, the
  status pill, developer mode) are kept in `%APPDATA%\Beringia\prefs.json`; starting macOS at sign-in is the user's
  Run key; more memory than WSL reserves changes `.wslconfig` after the user agrees (`src/wslconfig.rs`).
- The system disk is a VHDX (`src/vhdx.rs`, virtdisk): made sparse or fixed, attached bare to WSL; snapshots are a chain
  of differencing VHDX files beside it (`src/snapshots.rs`); moved, grown and compacted while macOS is off.
- Installing fetches Apple's full update package and the KDK with Windows' own curl.exe, resumable, checked by size
  and digest (`src/download.rs`, `src/manifest.rs`); Beringia distributes neither.
- Light or dark follows Windows unless Settings pins one; colors and sizes only from `src/theme.rs`.
- Every string in `src/i18n/{zh,en}.rs` (简体中文, English).
- Built for Windows by `cargo xtask windows` (`$BERINGIA_BUILD/windows/beringia-ui.exe`); the library and its tests run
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
| `serde`, `serde_json` | 1 | MIT OR Apache-2.0 | The backend's JSON |
| `egui_extras` (svg) | 0.38 | MIT OR Apache-2.0 | The canvas's icons |
| `sha1`, `sha2` | 0.10 | MIT OR Apache-2.0 | Checking the downloads |
| `tray-icon` | 0.28 | MIT OR Apache-2.0 | The notification-area icon |

## Tests

- `cargo test -p beringia-app`: the screens through their accessibility tree with the scripted backend
  (`tests/screens.rs`, `tests/scripts/*.json`), the real backend against a stand-in `beringia` (`tests/wsl.rs`,
  `tests/fixtures/fake-beringia.sh`), kept preferences, downloads, `.wslconfig`, the snapshot chain's logic.
- `cargo xtask test-windows` (or a test program copied to Windows): VHDX files (`tests/vhdx.rs`: the snapshot chain,
  moves), downloads with curl.exe, the disk sheet's checks.
- `tests/shots.rs` (Windows, ignored): every screen rendered through wgpu, light and dark, English and 150 %, for review
  beside the design canvas.
