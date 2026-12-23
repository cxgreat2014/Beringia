<!-- SPDX-License-Identifier: GPL-2.0-only -->
# The control panel (beringia-ui.exe)

beringia-ui.exe is the Windows program that manages the one macOS Beringia runs on this PC: starting and stopping it,
what it is given (processor, memory, display, sound, keyboard and mouse), its system disk, installing and updating it.
It asks `beringia` in WSL for everything about macOS and keeps Windows' side (the disk file, `.wslconfig`, downloads,
starting at sign-in) itself. Its structure: ADR 0017; its code and tests: `crates/app/README.md`.

Build it with `cargo xtask windows` (`$BERINGIA_BUILD/windows/beringia-ui.exe`, which also serves the macOS
desktop/seamless display and WASAPI audio via internal `--window` child processes; see [ADR 0020](adr/0020-windows-binaries-and-install.md))
and start it on Windows. First-run install places the three-binary suite (`beringia-ui.exe`, `beringia.exe`,
`beringiad.exe`) in `C:\Program Files\Beringia\` (customizable) and registers System `PATH` and a Start Menu shortcut. A second start shows the window that is already open. Closing
the window while macOS runs hides it in the notification area (with macOS off, it ends the program); the icon's panel
shows the state and starts or stops macOS.

## First run

On a PC where Beringia is not installed the panel shows one page instead of its pages (`crates/app/src/ui/install.rs`):
the folder everything goes under (the drive's free room is shown against what Beringia needs, `install::NEED_FREE`),
the DSMOS key (`docs/setup/macos-assets.md`; **Get the key** opens a public page that shows it; the page counts its
64 characters and checks nothing else about it), and,
only when `.wslconfig` does not reserve 8 GiB for macOS yet, the lines of it that Install changes with a switch to
agree to WSL's restart. **Install** then runs six stages in order (`crates/app/src/backend/install.rs`), each skipped
when its work is there already:

| Stage | What it does |
|---|---|
| Get Beringia's runtime | The release of the panel's own version is asked for the runtime package of this PC's WSL kernel (`wsl.exe --version`); it is fetched into `<folder>\downloads` and checked against the release's `SHA256SUMS`. "Use a runtime package from a file…" takes one from this PC instead (refused when its name is for another kernel). |
| Add it to WSL | `wsl.exe --import Beringia <folder>\wsl <package>` (`BERINGIA_WSL_DISTRO` names another distribution); `<folder>\wsl\beringia-install.txt` records that the panel imported it. |
| Reserve memory | `.wslconfig` gets the reservation (the old file is kept beside it), WSL is shut down so that it reads it, the distribution's configuration is told. |
| Store your key | The key goes to the distribution on standard input and is kept in `~/beringia-work/secrets/dsmos-osk.txt` there (readable by its owner alone); the configuration's `paths.osk_file` names it. The panel keeps the key nowhere else: not in its settings, not in a log, not on a command line. |
| Download macOS 26.5.1 from Apple | Apple's full update package and the Kernel Debug Kit (`crates/app/src/manifest.rs`), resumable, each checked by size and digest; a whole file with the wrong digest is removed and fetched again. **Pause** stops it for now. |
| Build macOS for this PC | `beringia setup --json` with the two downloads; the page shows the step it is in. |

A stage that fails says why on its row; **Try again** runs the stages again, and those done are skipped (the key is
asked for again until a try has stored it). When the distribution is there and cannot be finished, **Remove and start
over…** removes it (asked twice). The panel
remembers an install that was begun (`prefs.json`: its folder and that it is pending, never the key), so closing it or
restarting the PC leaves a page with **Continue**. At the end **Start** boots macOS, whose own setup asks for a
language and an account (skip Apple Account sign-in and leave macOS's built-in **Automatic Updates** off — system
updates are installed from Beringia's **安装与更新** page, not inside macOS; see
[ADR 0018](adr/0018-the-user-sets-macos-up.md)).

The same install without the window, for scripts and for testing:
`beringia-ui.exe --install --dir <folder> --key-file <file> [--package <file>] [--distro <name>] [--log <file>]
[--reserve-memory]` writes each stage's lines as JSON and exits 0 when macOS is set up, 1 when a stage failed, 2 for
bad arguments; without `--reserve-memory` it fails at the memory stage rather than change `.wslconfig` and restart
WSL on a PC where the memory is not reserved yet;
`--uninstall --distro <name>` removes that distribution. `tests/acceptance/first-run-install.ps1` runs it and checks
the result.

Measured on the development PC (2026-12-18, `tests/acceptance/first-run-install.ps1` at `8ea3872d`, a runtime package
from a file, the memory reserved already, both downloads from the network at about 11 MB/s): 48 minutes in all —
import 5 s, the key under a second, the downloads 32 minutes, the build 16 minutes (the toolchain 3, XNU 3, the
cryptexes 5, the image 4) — and 94.7 GB in the folder afterwards, the 19.5 GB of downloads among them. Not measured
on a real machine: the runtime fetched from a release (none is published), the reservation made by the panel, a
folder with characters outside ASCII, and the changes made after that run (review fixes, `5268e4fa`).

安装与更新 has **Remove Beringia from this PC** (asked twice, only while macOS is off): the distribution is
unregistered with everything in it; the downloads and `.wslconfig`'s reservation stay. The row is there only when
this panel installed Beringia, the confirmation names the distribution, and only the one the panel itself imported
into its folder (the record above) is removed: never WSL's default one, nor one a development tree was pointed at.

Once `beringia` has answered on a PC (`prefs.json`: `installed`), a WSL that stops answering is shown as WSL being
down, not as Beringia missing.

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
2026-12-15, `8ea9afb`): the pages and the tray's panel match within 2 points (what differs more is demo data, and two
rows the canvas itself wraps for lack of room); at 150 % (Storage and Settings measured) within 1.4 points. The window has no
Alt+Space system menu (it would put Windows' caption buttons on the glass).

## When it cannot reach macOS's side

The panel runs `wsl.exe -- beringia status --json` every two seconds. "WSL 不可用" means WSL does not answer; it
updates by itself when WSL is back. A distribution that answers but has no `beringia` command, or no distribution
named `Beringia` while nothing answers from WSL's default one, brings the first-run page ("First run" above); on a
development tree run `cargo xtask install` (`BERINGIA_CLI` names another path, `BERINGIA_WSL_DISTRO` another
distribution).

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
| The program's own settings (language, theme, the pill, developer mode, the update switches, a first-run install's folder, whether it is pending, whether beringia has answered here) | `%APPDATA%\Beringia\prefs.json` |
| Starting at sign-in | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Beringia` |
| Downloads | `%LOCALAPPDATA%\Beringia\downloads` (安装与更新); a first-run install's are in `<its folder>\downloads` and stay there: `beringia setup` checks its steps against them |
| A first-run install's distribution | `<its folder>\wsl\ext4.vhdx` |
| The system disk and its snapshots | where you chose (`*.vhdx`, and `*.avhdx` beside it); the snapshot list in `<disk name>.snapshots.json` beside it |

## Not yet

- Scaling, refresh rate, and "put macOS to sleep" on close are kept in config but not applied yet
  (`docs/config.md` says which). Multi-instance UI and watchdog management in `beringia-ui.exe` / `beringiad.exe` are
  deferred (kernel/CLI dynamic multi-instance up to 64 instances is complete, [ADR 0019](adr/0019-dynamic-multi-instance.md)).
- Reinstalling writes the system image Beringia's builder made on this machine into the new disk. Building it from the
  downloaded package on a machine without one needs a booted macOS once (Apple's `RawImagePatch` restores the OS
  cryptex): a bootstrap stage, with the runtime package (r0 install plan B1, B3).
- A first-run install's downloads and 安装与更新's are kept in two places: the reinstall card does not find the
  first run's files and would fetch them again.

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
