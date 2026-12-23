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
- On a PC without Beringia the window is the installer (`src/ui/install.rs`, `docs/control-panel.md` "First run"):
  the stages are `backend::install::run` over the trait `Host`, so the tests drive them with a scripted host
  (`tests/install.rs`) and Windows' one (`wsl.exe`, curl.exe, `.wslconfig`) is `backend::install::win`; the key is a
  `install::Key`, whose `Debug` prints no character of it. `--install` runs the same stages without a window
  (`install::parse_args`, `main.rs`).
- Light or dark follows Windows unless Settings pins one; colors and sizes only from `src/theme.rs`.
- Every string in `src/i18n/{zh,en}.rs` (简体中文, English).
- Built for Windows by `cargo xtask windows` (`$BERINGIA_BUILD/windows/beringia-ui.exe`); the library and its tests run
  on Linux as well: `cargo test -p beringia-app`.

## Fonts (bundled, `assets/fonts`)

| Font | Files | License |
|---|---|---|
| Inter 4.1 (rsms/inter, `extras/ttf`) | Regular, Medium, SemiBold, Bold, ExtraBold; `InterTnum-*`: Regular, SemiBold, Bold, ExtraBold with the tabular figures made the default (the canvas's `tabular-nums`) | SIL OFL 1.1, `Inter-OFL.txt` |
| Noto Sans SC (google/fonts `ofl/notosanssc`, the variable font) | Regular (whole); Medium, SemiBold, Bold, ExtraBold with only the window's own characters (the rest falls back to Regular) | SIL OFL 1.1, `NotoSansSC-OFL.txt` |
| JetBrains Mono 2.304 | Regular | SIL OFL 1.1, `JetBrainsMono-OFL.txt` |

Static instances: egui draws a variable font at its default instance only. The canvas's weights are 400 to 800, so
each has its own file (`src/fonts.rs`). Lines with Chinese take Noto Sans SC's height, as Chromium lays out the
canvas: `fonts::with_metrics_of` gives Inter Noto's vertical metrics at start-up (no file of its own).

A new Chinese character in `src/i18n/zh.rs` needs the four subsets made again (`cargo test -p beringia-app --test
fonts` fails until then; last made 2026-12-18 for the first-run page's strings).

How the files were made (fontTools 4.69, opentype-feature-freezer 1.32), from
`https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip` (sha256 `9883fdd4…6b11e`) and
`https://github.com/google/fonts/raw/main/ofl/notosanssc/NotoSansSC%5Bwght%5D.ttf` (sha256 `a3041811…af0da`):

```sh
cat src/i18n/zh.rs src/i18n/en.rs > ui-text.txt
U='U+0020-007E,U+00A0-00FF,U+2000-206F,U+2190-21FF,U+2212,U+2260-2265,U+3000-303F,U+FF00-FFEF'
for w in 320:Regular 450:Medium 560:SemiBold 680:Bold 780:ExtraBold; do
  fonttools varLib.instancer 'NotoSansSC[wght].ttf' wght=${w%%:*} -o NotoSansSC-${w#*:}-full.ttf
done
mv NotoSansSC-Regular-full.ttf NotoSansSC-Regular.ttf
for n in Medium SemiBold Bold ExtraBold; do
  pyftsubset NotoSansSC-$n-full.ttf --text-file=ui-text.txt --unicodes="$U" --layout-features='*' --output-file=NotoSansSC-$n.ttf
done
for n in Regular SemiBold Bold ExtraBold; do pyftfeatfreeze -f tnum -S -U Tnum Inter-$n.ttf InterTnum-$n.ttf; done
```

A new string with a character the subsets lack fails `tests/fonts.rs` (`every_weight_has_the_windows_own_characters`):
make the subsets again. (Last rebuilt 2026-12-15 for the window mode 独立窗口, with fontTools 4.68.)

## Dependencies

| Crate | Version | License | For |
|---|---|---|---|
| `eframe` (glow), `egui` | 0.38 | MIT OR Apache-2.0 | The window and its widgets; OpenGL draws the window, so its translucent parts show the glass (wgpu only when OpenGL cannot start) |
| `log` | 0.4 | MIT OR Apache-2.0 | `BERINGIA_UI_LOG=<file>`: the window's log |
| `egui_kittest` (tests) | 0.38 | MIT OR Apache-2.0 | Driving the screens in tests through their accessibility tree |
| `windows` | 0.62 | MIT OR Apache-2.0 | The glass (DWM's Acrylic backdrop) and the rest of Win32 |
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
- `tests/fidelity.rs` (ignored): `FID_DIR=<dir> cargo test --test fidelity -- --ignored` writes every text each screen
  and the tray's panel draw (box, size, family, colour) as `<dir>/<Screen>[Dark].json`, at the canvas's window size;
  `FID_PPP=1.5` at 150 %. They are compared with the same texts of the design canvas rendered in Edge with the same
  font files (kept outside the repository with the canvas).
