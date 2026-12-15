# beringia-icon

The icon of Beringia's Windows programs (`beringia-ui.exe`, `beringia.exe`, `beringiad.exe`, `beringia-windows.exe`):
a suspension bridge between two snowy shores, after the land bridge the name comes from. The user chose it on
2026-12-15 (design record: `docs/superpowers/specs/2026-12-15-app-icon-design.md`).

## Files

- `svg/` — the sources, edited by hand:
  - `beringia.svg`: the master, 1024 units, Apple's icon grid (an 824-unit superellipse body with a drop shadow).
  - `beringia-16.svg` … `beringia-48.svg`: the small sizes' own drawings. Below 64 px the master's cable and hangers
    fall under a pixel, so these keep the towers, the cable, the deck, the water and the shores on a pixel grid.
  - `tray-<size>-on.svg`, `tray-<size>-off.svg`: the tray's images at 16, 20, 24 and 32 px. The scene fills the square;
    a green dot (macOS running) or a grey ring (stopped) sits at the lower right, with a transparent gap around it.
- `assets/` — rendered from `svg/` by `cargo xtask icons` (resvg). Don't edit these by hand:
  - `beringia.ico`: 16, 20, 24, 32 and 48 px from their own drawings; 64, 128 and 256 px from the master. Each image
    is a PNG.
  - `beringia-256.png`: the windows' icon.
  - `tray-<size>-<on|off>.png`.

`cargo xtask icons --check` renders everything in memory and names any file in `assets/` that no longer matches its
source. xtask's test `the_committed_icons_match_their_sources` runs the same check in `cargo test`.

## Where the programs use it

- The exe icon: each program's `build.rs` calls `beringia_icon::embed()`. For a Windows target it compiles
  `1 ICON "…/beringia.ico"` with MinGW-w64's `windres` and links the object into the package's programs. For other
  targets it does nothing.
- `beringia-ui.exe`'s window: `ViewportBuilder::with_icon` with `WINDOW_PNG`.
- `beringia-ui.exe`'s tray: `tray_png(small icon size, running)`. The small icon size is `GetSystemMetrics(SM_CXSMICON)`.
- `beringia-windows.exe`'s window classes: `LoadIconW(instance, 1)`, the icon `embed` put into the program.
