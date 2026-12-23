<!-- SPDX-License-Identifier: GPL-2.0-only -->
# ADR 0017: beringia.exe, the control panel

Status: accepted (2026-12-14); extended by [ADR 0020](0020-windows-binaries-and-install.md) (2026-12-22: folds
`beringia-windows.exe` into `beringia-ui.exe --window`, locks `C:\Program Files\Beringia\` + `PATH` install, unified
Settings UI, native `BeringiaFS` toggle, and `beringia -- <cmd>`). Renamed the same day (user): the program is
`beringia-ui.exe`; `beringia.exe` is the command line on Windows, `beringiad.exe` the watchdog. Plan: r0's `2026-12-14-gui-v1` (GUI v1.0), design canvas
https://claude.ai/artifact/D3hXv6WrqJxoeBhRvtaZgH.

## Context

A user of Beringia runs one macOS on a Windows PC and manages it from Windows: power, the configuration, the system
disk, installing and updating. The work so far is driven from WSL (`beringia` CLI, scripts); a user needs a Windows
program that does not ask for a terminal.

## Decision

- One Rust program, `crates/app` (eframe/egui 0.38), built for Windows by `cargo xtask windows`; its library and tests
  build on Linux too. Rust as the rest of the project (ADR 0015).
- The program holds no state of macOS's own: it asks `beringia` in WSL (`wsl.exe -- beringia status|start|stop|stats|
  logs|doctor|config --json`) and shows the answers (`src/backend/wsl.rs`); a scripted backend stands in for it in
  tests (`src/backend/fake.rs`). Windows' side is the program's own: the VHDX (virtdisk), `wsl --mount`, `.wslconfig`,
  the Run key, downloads with curl.exe, the desktop window `beringia-windows.exe` (`crates/windows`) with flags for
  the input settings.
- The screens follow the canvas exactly (sizes, colors, light and dark, the macOS lights); differences carry a ruling
  in the plan's ledger. Every action that needs macOS off or changes the user's machine outside Beringia's files
  (`.wslconfig`, restoring a snapshot) asks first or is refused while it cannot be done.
- Configuration lives in `beringia config` (WSL); beringia.exe's own preferences in `%APPDATA%\Beringia`.

## Consequences

- Nothing is duplicated between the panel and the CLI: what the CLI cannot say yet, the panel does not invent (it shows
  "—").
- WSL must answer for most of the panel; when it does not, the panel says so and offers nothing that needs it.
- Steps that need a booted macOS (the guest's side of TRIM and of growing a disk) are verified at the next boot that is
  needed anyway (the project's boot policy), not by a boot of their own.
