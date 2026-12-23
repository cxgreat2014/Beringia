<!-- SPDX-License-Identifier: GPL-2.0-only -->
# ADR 0020: Windows three-binary layout, standard installation, BeringiaFS default, and CLI command forwarding

Status: accepted (2026-12-22). Extends [ADR 0017](0017-beringia-exe.md) and reaffirms [ADR 0010](0010-host-filesystem.md)
and [ADR 0014](0014-distribution.md).

## Context

During the Rust migration (steps 3–6), the Windows side accumulated four separate executables: `beringia-windows.exe`
(`crates/windows`, created 2026-12-13 before the control panel), `beringia-ui.exe` (`crates/app`, 2026-12-14),
`beringia.exe` (`crates/cli`), and `beringiad.exe` (`crates/winhost`). Meanwhile, ad-hoc drafts proposed placing
installed programs under `%LOCALAPPDATA%` and temporarily exposed a Samba single-folder picker instead of the already
accepted native `BeringiaFS` all-drives mount ([ADR 0010](0010-host-filesystem.md)).

To prevent future design drift across sessions and contributors, this ADR locks the user-facing Windows binary
architecture, standard Windows installation directory, host filesystem integration, CLI ergonomics, and `v0.2.0`
control panel / release conventions as permanent project invariants.

## Decision

### 1. Exact Windows three-binary suite (no standalone `beringia-windows.exe`)

The installed Windows program suite consists of **exactly three executables** with fixed names and responsibilities:

| Executable | Role | Source |
|---|---|---|
| `beringia.exe` | Windows CLI: native Windows host operations (`wsl`, `watchdog`), full macOS management forwarding to WSL `beringia`, and WSL-style guest execution (`beringia -- <cmd>`) | `crates/cli` |
| `beringia-ui.exe` | Unified Windows GUI: control panel, tray icon, first-run installer, self-updater, **and** the macOS desktop / hybrid / coherence display, input, and WASAPI audio renderer | `crates/app` (links `crates/windows`) |
| `beringiad.exe` | Background watchdog daemon (optional, installed on demand via `beringia watchdog install`) | `crates/winhost` |

- `crates/windows` is merged into `beringia-ui.exe` as an internal child-process entry point (`beringia-ui.exe --window <args...>`, dispatched before the control panel's single-instance mutex).
- Running the 144 Hz Direct3D 11 / DirectComposition / WASAPI renderer as a child process of `beringia-ui.exe` preserves
  full frame-pacing isolation (control panel repaints or closing the panel to the tray never stall macOS video or audio)
  while eliminating `beringia-windows.exe` from shipped packages and user installation directories.
- Do **not** introduce a fourth user-facing Windows executable without a new ADR superseding this one.

### 2. Standard Windows installation layout & `PATH` integration

- **Program installation directory (default `C:\Program Files\Beringia\`, customizable in first-run setup)**:
  - Holds the three executables: `beringia-ui.exe`, `beringia.exe`, and `beringiad.exe`.
  - First-run install and in-app self-update perform a single standard Windows UAC elevation (`runas`, invoking an
    internal `beringia-ui.exe --install-program` helper) to copy/update the three executables, add the program
    directory to **System `PATH`**, create the Start Menu shortcut (`Beringia` → `beringia-ui.exe`), and register a
    standard Windows **Installed Apps / Uninstall** registry entry.
  - If the user chooses a non-protected directory (for example `D:\Apps\Beringia`), installation succeeds without UAC
    elevation and registers **User `PATH`** and a current-user Start Menu shortcut.
  - **Never** use `%LOCALAPPDATA%` as the default program installation directory.
- **VM & user data directory (user-chosen drive/folder, e.g. `D:\Beringia\`)**:
  - Strictly separated from `Program Files`; holds `wsl\ext4.vhdx`, `macos.vhdx` (default 256 GiB dynamic sparse VHDX),
    and `downloads\`. Reinstalling or upgrading the program never touches VM disks.
- **Preferences only**:
  - `%APPDATA%\Beringia\prefs.json` stores lightweight UI preferences only — never executables or VM disk images.

### 3. Native `BeringiaFS` all-drives mount by default (reaffirming ADR 0010)

- Accessing Windows files from macOS uses the paravirtual **`BeringiaFS`** stack (`BeringiaFS.kext` + `beringia-fsd` +
  `beringia-mount`, with `build/fs/beringia-mount` included in the runtime package), automatically mounting all Windows
  drives as `/Volumes/C`, `/Volumes/D`, … without networking or Samba — matching WSL's `/mnt/c`, `/mnt/d` ergonomics.
- Control Panel Settings exposes a single boolean toggle (**Mount Windows drives** / **自动挂载 Windows 磁盘**, default
  on). Do **not** replace this with a Samba single-folder picker UI.

### 4. WSL-style guest command execution from Windows CLI

- `beringia.exe` supports `beringia -- <command> [args...]` (mirroring `wsl -- <command>`), forwarding the command to
  the running macOS guest and streaming stdout, stderr, and exit code back to the Windows terminal, alongside
  interactive `beringia console` and explicit `beringia exec -- <command>`.

### 5. Control Panel UI & GitHub Release asset naming invariants

- **Control Panel Settings**: single unified macOS System Settings master-detail page (**设置 / Settings**, merging the
  former separate `配置` and `设置` pages and removing the redundant bottom sidebar tab), light-weight-compensated
  `Noto Sans SC` + `Inter` + `JetBrains Mono` typography, Acrylic glass translucency on Windows, and three user-facing
  display modes with live hot-switching: **窗口模式 / Window** (`desktop`), **半融合 / Hybrid** (`borderless`), and
  **融合模式 / Coherence** (`windows`).
- **GitHub Release assets**:
  - `Beringia-<version>-windows-x64.exe` (Windows GUI installer / control panel; installed as `beringia-ui.exe`)
  - `beringia-cli-<version>-windows-x64.exe` (standalone Windows CLI; installed as `beringia.exe`)
  - `beringia-wsl-runtime-<version>-<kernel_short>.tar.zst` (WSL runtime image, fetched automatically by the installer)
  - `SHA256SUMS`

## Consequences

- Users get a predictable, standard Windows installation (`C:\Program Files\Beringia\` on `PATH`), three clearly named
  binaries (`beringia.exe`, `beringia-ui.exe`, `beringiad.exe`), WSL-like drive access (`/Volumes/C`, `/Volumes/D`, …),
  and WSL-like command execution (`beringia -- <cmd>`).
- `docs/architecture.md`, `docs/control-panel.md`, `docs/release.md`, `docs/config.md`, and `README.md` must stay
  aligned with this ADR as implementation lands.
