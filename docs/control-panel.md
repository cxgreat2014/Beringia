<!-- SPDX-License-Identifier: GPL-2.0-only -->
# The control panel (beringia-ui.exe)

beringia-ui.exe is the Windows program that manages the one macOS Beringia runs on this PC: starting and stopping it,
what it is given (processor, memory, display, sound, keyboard and mouse), its system disk, installing and updating it.
It asks `beringia` in WSL for everything about macOS and keeps Windows' side (the disk file, `.wslconfig`, downloads,
starting at sign-in) itself. Its structure: ADR 0017; its code and tests: `crates/app/README.md`.

Build it with `cargo xtask windows` (`$BERINGIA_BUILD/windows/beringia-ui.exe`, with the desktop window
`beringia-windows.exe` beside it) and start it on Windows. A second start shows the window that is already open. Closing
the window while macOS runs hides it in the notification area (with macOS off, it ends the program); the icon's panel
shows the state and starts or stops macOS.

## Pages

| Page | What it shows and does |
|---|---|
| 概览 Overview | Power (启动, 打开桌面, sleep, restart, shut down), the window mode (整窗, 无边框 or 独立窗口: the configuration's `display.mode`, which the next start takes), the last screen or the live one, processor and memory (macOS's own figures, once a second), the system log; when macOS is off, the checks before a start and what the last run ended with |
| 配置 Configuration | Processor and memory, resolution, scaling and refresh rate, the window mode (整窗, 无边框 or 独立窗口), sound output and input, the microphone on demand, the Windows key as Command, natural scrolling and scroll speed, starting at sign-in, what closing the desktop window does. Changes are written at once (`beringia config`); those that need a restart are counted in the chip at the top |
| 存储 Storage | The system disk (a VHDX): where it is, sparse or fixed, its size and how much of it is used, the drive's room; moving it, enlarging it, compacting it (giving back to Windows what macOS freed); snapshots (taken, restored, deleted — 删除 is in a snapshot's right-click menu; one a day when automatic snapshots are on, the newest seven kept); a new system disk |
| 安装与更新 Install & Update | Beringia's and macOS's versions; reinstalling macOS: Apple's update package and the KDK downloaded (resumable, checked), a new system disk with macOS written into it, its first start and a snapshot after it |
| 设置 Settings | The program's own: language (简体中文, English), light or dark (or as Windows), the status pill, developer mode |
| 测试队列 Test queue | Developer mode only: the run queue (`r0/runq.sh`), what runs, what waits, the machine's events |

## How it looks

The window follows the design canvas "Beringia GUI v1.0" (light and dark). It is translucent like a macOS window:
Windows' Acrylic backdrop under a fill made lighter by what Acrylic itself adds (`theme::over_acrylic`), drawn through
OpenGL (Direct3D 12 swapchains of a window cannot be translucent here); where OpenGL fails it falls back to an opaque
window. Its type is Inter and Noto Sans SC at five weights with Chromium's line heights (`crates/app/README.md`). The
place of every text was measured against the canvas rendered by Edge with the same font files (`crates/app/tests/fidelity.rs`;
2026-12-15, `c29c1d0`): the pages and the tray's panel match within 2 points (what differs more is demo data, and two
rows the canvas itself wraps for lack of room); at 150 % (Storage and Settings measured) within 1.4 points. The window has no
Alt+Space system menu (it would put Windows' caption buttons on the glass).

## When it cannot reach macOS's side

The panel runs `wsl.exe -- beringia status --json` every two seconds. "WSL 不可用" means WSL does not answer; it
updates by itself when WSL is back. "找不到 beringia" means WSL answers but has no `beringia` command: the runtime is
not installed (reinstall it), or, on a development tree, `cargo xtask install` was not run (`BERINGIA_CLI` names
another path, `BERINGIA_WSL_DISTRO` another distribution).

## What asks first, and what waits for macOS to be off

- Restoring a snapshot discards what was written since; the panel asks first.
- More memory than WSL reserves for macOS changes `%USERPROFILE%\.wslconfig` (the `memmap` reservation and WSL's
  `memory`); the panel shows the lines that change, keeps the old file as `.wslconfig.beringia-<time>`, and restarts
  WSL only after you agree. Other keys of `.wslconfig` are left as they are.
- Moving, enlarging and compacting the disk, taking or restoring a snapshot, a new disk: only while macOS is off.

## Compacting

macOS gives the blocks it frees back to the disk itself (TRIM): BeringiaDisk passes APFS's unmaps to the host, which
discards them on the attached VHDX, and at every mount APFS also trims all of its free space. 压缩 Compact then has
Windows compact the files, which gives that room back to the drive. On the acceptance disk (2026-12-14, run
20261214-091436) 1 GiB written and deleted in macOS made a snapshot's file 1.06 GB smaller after compaction. With
snapshots only the newest file gets back what it holds: the files below it are read-only until the snapshots are
deleted.
  Enlarging is refused while snapshots exist (Windows cannot resize a VHDX that has snapshot files on top of it).

## Where things are kept

| What | Where |
|---|---|
| The configuration of macOS | `~/.config/beringia/config.toml` in WSL (`docs/config.md`) |
| The program's own settings (language, theme, the pill, developer mode, the update switches) | `%APPDATA%\Beringia\prefs.json` |
| Starting at sign-in | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Beringia` |
| Downloads | `%LOCALAPPDATA%\Beringia\downloads` |
| The system disk and its snapshots | where you chose (`*.vhdx`, and `*.avhdx` beside it); the snapshot list in `<disk name>.snapshots.json` beside it |

## Not yet

- Scaling, refresh rate, the microphone on demand and "put macOS to sleep" on close are kept but not applied yet
  (`docs/config.md` says which).
- Reinstalling writes the system image Beringia's builder made on this machine into the new disk. Building it from the
  downloaded package on a machine without one needs a booted macOS once (Apple's `RawImagePatch` restores the OS
  cryptex): a bootstrap stage, with the runtime package (r0 install plan B1, B3).
- Importing the runtime package on a machine that has no Beringia distribution yet (`wsl --import Beringia ...`,
  `docs/release.md`) is not a button yet (r0 install plan B2, host preparation).

## Updates

安装与更新 shows this program's version and asks Beringia's releases on GitHub for a newer one: at start when
自动检查更新 is on, and on 检查更新. A release offers itself when its tag (`vX.Y.Z`) is newer and it carries
`beringia-ui.exe` and `SHA256SUMS` (`docs/release.md`). 更新 fetches the program next to the running one, checks its
SHA-256 against the release's line, renames the running program to `beringia-ui.exe.old` and puts the new one in its place
(Windows lets a running program be renamed, not overwritten); it runs from the next start, which removes the `.old`.
What runs in WSL comes with it: the release's runtime package for this machine's WSL kernel
(`beringia-runtime-<version>-wsl<kernel>.tar.zst`, its SHA-256 from the same `SHA256SUMS`) replaces `/opt/beringia` in
the distribution as root, refused while macOS runs, and `beringia setup --only runtime.link` links its artifacts again.
A release without a runtime for the kernel updates the program alone and says so in the log. The panel works with the
distribution named `Beringia` when there is one (`BERINGIA_WSL_DISTRO` names another; else WSL's default).
The three switches are this program's settings, kept with the others: 自动检查更新 (the check at start), 自动下载更新
(a macOS update's package starts downloading by itself, once a run of the panel, when one is offered; off by default:
it is 18 GB), 安装前自动建快照 (a snapshot of the system disk, kind "update", before a macOS update is installed).

A macOS update is offered when the running build is older than the one Beringia supports (26.5.1, 25F80). Its card
shows the package's download with 暂停 or 继续下载, and 安装 once it is whole; macOS must be off. 安装 takes the snapshot
when the switch is on, attaches the disk, and runs `beringia macos install` in WSL (through sudo): it unpacks what the
image builder reads of Apple's package, restores the OS and App cryptexes in one boot of a bootstrap system
(`beringia image cryptexes`: macOS's own RawImagePatch), and writes the update into the user's disk
(`beringia image build --update`: the System volume and Preboot's cryptexes anew, the Data volume kept, the
update's own entries under the firmlinks replaced). The card shows each step; the next start boots the new system.
