<p align="center">
  <img src="docs/images/readme/bering-strait-little-diomede.jpg" alt="Little Diomede Island in the Bering Strait" width="100%">
</p>

<h1 align="center">Beringia</h1>

<p align="center">
  <b>macOS and Linux on the same CPUs, at the same time.</b><br>
  Apple's open-source XNU kernel runs <i>inside</i> Linux as a pair of kernel modules, so macOS programs execute
  directly on your x86_64 processor: no hypervisor for macOS, no emulation.
</p>

<p align="center">
  <a href="https://github.com/cxgreat2014/Beringia/actions/workflows/ci.yml"><img src="https://github.com/cxgreat2014/Beringia/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/host-WSL2%20on%20x86__64%20Windows-0078D6" alt="Host: WSL2 on x86_64 Windows">
  <img src="https://img.shields.io/badge/guest-macOS%2026.5.1%20(25F80)-555555" alt="Guest: macOS 26.5.1 (25F80)">
  <img src="https://img.shields.io/badge/stage-bring--up-orange" alt="Stage: bring-up">
  <img src="https://img.shields.io/badge/license-GPL--2.0%20%2F%20APSL--2.0-blue" alt="License: GPL-2.0 and APSL-2.0">
</p>

<p align="center">
  <a href="#what-it-looks-like">Screenshots</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#what-works-today">What works</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#documentation">Docs</a> ·
  <a href="docs/zh-CN/README.md">中文</a>
</p>

---

Beringia was the land bridge that once joined two continents across what is now the Bering Strait. Here the two
continents are two kernels, Linux and XNU, and the bridge is a **world switch**: a short stretch of assembly that hands a
CPU from one kernel to the other and back in about 1.4 microseconds.

## What it looks like

<p align="center">
  <img src="docs/images/readme/desktop.png" alt="The hosted macOS desktop after login: menu bar, widgets and the Dock" width="49%">
  <img src="docs/images/readme/lock-screen.png" alt="The hosted macOS lock screen, asking for the password of the account beringia" width="49%">
</p>
<p align="center"><sub>
  macOS 26 hosted in WSL2 on a Windows PC, 1280x800, drawn on the PC's GPU: the desktop after login (left) and the
  lock screen (right). Frames as the display server presented them in run <code>20261209-155152</code>, unedited.
</sub></p>

## Is this for me?

Beringia is **research software in bring-up**. It boots a real macOS 26 to its desktop and runs real applications, but
it is not a finished product yet. Before you start, check the list:

| You need | Why |
|---|---|
| An x86_64 Windows PC with WSL2 (developed on Ubuntu 24.04, an Intel CPU, 32 GiB of RAM) | The first and only host so far. Apple Silicon and arm64 are the business of [xnulinux](https://github.com/AFK-surf/xnulinux). |
| Permission to change your WSL setup | 8 GiB of RAM set aside for macOS at WSL's boot, and three options on its kernel command line; WSL keeps the kernel Microsoft ships ([docs/setup/wsl2.md](docs/setup/wsl2.md)). |
| **Your own** macOS 26.5.1 (25F80, Intel) files and Kernel Debug Kit | Beringia ships no Apple software. You bring it ([docs/setup/macos-assets.md](docs/setup/macos-assets.md)). |
| The DSMOS key (64 characters, the same on every Intel Mac) | macOS needs it to decrypt protected system binaries; it is Apple's, so it is never in this repository. The install page links to where it is shown. |
| A GPU that WSL2 exposes through D3D12 (optional) | For the GPU display path (developed with an RTX 3060 Ti). Without it macOS draws in software. |
| About 20 GB of downloads, 100 GB of disk and about 50 minutes | The control panel downloads Apple's update package and the Kernel Debug Kit and builds XNU and the system image on your PC ([docs/control-panel.md](docs/control-panel.md#first-run)). Building from source instead takes the command line and several more builds (LLVM, Mesa). |

If that is fine: welcome, and please tell us where the guide failed you ([CONTRIBUTING.md](CONTRIBUTING.md)).

## Quick start

### Install from a release

1. Download `beringia-ui.exe` from the [releases](https://github.com/cxgreat2014/Beringia/releases) and open it.
2. Choose a folder, paste the DSMOS key (**Get the key** on the page opens where it is shown;
   [what it is](docs/setup/macos-assets.md#the-dsmos-key-beringia_osk_file)), press **Install**.
3. The panel fetches Beringia's runtime into WSL, reserves the memory macOS needs (it shows the lines of
   `.wslconfig` it changes and asks before it restarts WSL), downloads macOS 26.5.1 from Apple and builds it for your
   PC. An install that fails or is closed goes on from where it stopped.
4. Press **Start**. The first start opens macOS's own setup: choose a language and make your account.

[docs/control-panel.md](docs/control-panel.md#first-run) describes each stage. No release is published yet
(v0.1.0 is the first): until then the page's "Use a runtime package from a file…" takes a package made with
`cargo xtask release` ([docs/release.md](docs/release.md)).

### Build from source

All commands run inside WSL, in a clone on the Linux file system (`~/…`, not `/mnt/c`). Each step links to the page
that explains it in full.

**1. Get the source**

```sh
git clone https://github.com/cxgreat2014/Beringia.git && cd Beringia
```

**2. Prepare the host** ([docs/setup/wsl2.md](docs/setup/wsl2.md))

```sh
scripts/host/wsl-kernel.sh     # builds the running WSL2 kernel's source: the tree the modules are built against
scripts/host/wslconfig.sh      # prints the memory reservation line for your .wslconfig
```

Put the printed line into `%USERPROFILE%\.wslconfig` (WSL's own kernel stays: no `kernel=` line), then restart WSL.

**3. Bring your macOS files and your key** ([docs/setup/macos-assets.md](docs/setup/macos-assets.md))

Place the macOS 26.5.1 (25F80) files under `~/beringia-work/assets/25F80`, and the 64-character DSMOS key in a file
that `local.env` names as `BERINGIA_OSK_FILE`.

**4. Build** ([docs/usage.md](docs/usage.md#build-once))

```sh
cargo xtask build --release && cargo xtask install   # the beringia command, linked as /usr/local/bin/beringia (sudo)
beringia toolchain setup                 # the Darwin cross toolchain, on Linux
beringia xnu prepare && beringia xnu fakeroot && beringia xnu build    # XNU from Apple's published sources
beringia kc full                   # Beringia's drivers + Apple's (from your KDK) -> the prelinked kernel
cargo xtask artifacts build --gate display-acceptance   # everything the desktop needs, in dependency order
```

**5. Make the system image, once** ([docs/usage.md](docs/usage.md#run), a few minutes)

```sh
beringia setup --only image.build    # the container, from Apple's update package (beringia image build)
beringia setup --only image.prepare  # the golden image: the container with Beringia's settings, no account (beringia image prepare)
```

`beringia setup` with no step runs every step from the KDK to the golden image, each skipped when it is done already.

**6. Run it**

```sh
sudo beringia selftest    # 10 seconds: the world switch alone, without macOS. Run this first.
sudo beringia desktop     # boots macOS to the desktop and opens a window with its screen
```

The first start shows macOS's own setup: choose a language, make your account (skip the Apple Account sign-in), and
you are at the desktop. It is your system from then on: every later start boots the same disk
(`$BERINGIA_WORK/system/macos.img`) and stops at macOS's login window. `beringia disk reset --yes` throws it away and
the next start begins the setup again. In the window the Windows key is Command and Alt is Option. Close the window,
or run `sudo beringia desktop --stop`, and macOS shuts down in order.

A machine that must reach the desktop with nobody at it (tests, the acceptance gates) uses the ready-made account
instead: `beringia setup --account ready` ends with `image.warm`, the account is `beringia` / `beringia`, and every
run starts from a copy-on-write snapshot of that image ([ADR 0018](docs/adr/0018-the-user-sets-macos-up.md)).

Something went wrong? [docs/debugging.md](docs/debugging.md) starts from the symptoms, and
[docs/current-issues.md](docs/current-issues.md) lists what is known to be broken.

## What works today

Status of 2026-12-15. Every line names the run or the page that shows it; what nobody has checked is said so.

| | State | Evidence |
|---|---|---|
| Boot to the desktop | macOS 26.5.1 (25F80) on 8 hosted CPUs; the desktop is usable about 18 s after the start (warm image) | run `20261214-093724`, [ADR 0016](docs/adr/0016-macos-26-5-1.md) |
| Control panel | `beringia-ui.exe` on Windows: start and stop, the live picture and figures, the disk as a VHDX (grow, compact, snapshots), settings, macOS's and Beringia's updates; translucent like a macOS window, its type and layout measured against the design text by text | runs `20261214-101435`, `20261214-101536`, `20261214-151351`; `crates/app/tests/fidelity.rs` (`8ea9afb`); [docs/control-panel.md](docs/control-panel.md) |
| Applications | Google Chrome takes typing, opens its menus and scrolls a page; Safari loads a page; Notes, System Settings, TextEdit and Calculator open and draw | the end-to-end test, 26 of 26 checks in run `20261214-192133` |
| Network | macOS gets its address by DHCP over a paravirtual Ethernet link; `ssh` into macOS; a Windows folder mounted in Finder; `beringia exec` runs a command in it | end-to-end runs `20261212-124954`, `20261214-192133` |
| Display | Rendered on the host's GPU through a remote Metal device into a Windows window: 27-38 frames a second at 1280x800. **Not smooth yet**; the goal is 144 at 1920x1080. A borderless mode makes a window dragged out of the desktop a Windows window of its own (115 frames a second there) | run `20261214-160759` (36.0 a second), [the display record](docs/research/2026-12-09-display-frame-rate.md); `tests/acceptance/seamless.sh` all checks (runq `20261215-051228`) |
| Sound | macOS's sound on Windows' speakers; no microphone yet | end-to-end `sound-plays` (run `20261212-185010`) |
| CPUs | 1 to 64 hosted CPUs can be configured; 8 by default. A host call's round trip takes 1.4 us in the self-test (it was 20 us) | [the boot record](docs/research/2026-12-09-boot-speed.md) |
| Two macOS at once | Two instances side by side, each with its own CPUs, memory, display, network and disk; memory runs short with two. Not a goal any more (2026-12-15) and no longer tested | [ADR 0009](docs/adr/0009-two-instances.md) |
| Shutdown | A run ends in order and unloads cleanly, except now and then: 4 of 36 shutdowns stalled in the kernel (2026-12-14/15) | [docs/current-issues.md](docs/current-issues.md) |

Known rough edges, with their evidence and plans, are in [docs/current-issues.md](docs/current-issues.md): the display
frame rate, a shutdown that stalls now and then, a logout that panics the kernel, a slow login, relaxed code-signing
checks (AMFI off, parts of SIP off), a System volume without Apple's seal. Where it is going: [ROADMAP.md](ROADMAP.md).

## How it works

```
 macOS processes (launchd, WindowServer, Finder, ...)   Linux processes (systemd, sshd, dnsmasq, beringia-gpud, ...)
 ─────────────────────────────────────────────────       ─────────────────────────────────────────────────────
 XNU, x86_64, hosted machine layer + Beringia kexts  │
   ↕ beringia ABI (native/include/beringia/abi.h): host calls, forwarded interrupts
 beringia_xnu.ko   (APSL-2.0)  loads XNU, builds its boot environment, dispatches host calls
   ↕ host interface (native/linux/host/include/beringia/host.h)
 beringia_host.ko  (GPL-2.0)   memory, world switch, interrupt forwarding, timers, CPUs, files, devices
 Linux kernel (x86_64; first target: WSL2)
```

- **One world per CPU at a time.** A hosted XNU CPU is a pinned Linux kernel thread. Entering XNU loads XNU's page
  tables, descriptor tables, GS bases and FPU state; returning to Linux restores Linux's. XNU's native x86_64 trap,
  system-call and context-switch code runs unmodified. The switch executes nothing a hypervisor intercepts, so it
  stays cheap inside WSL2's own virtual machine: the system-call MSRs are swapped lazily, the way KVM swaps a guest's.
- **Real physical memory.** XNU gets RAM that Linux never uses (reserved at boot with `memmap=`) and manages it with
  its own pmap, so the page tables it builds are walked by the hardware.
- **Interrupts stay Linux's.** A hardware interrupt that arrives while XNU runs enters XNU's IDT and is handed straight
  back to Linux's handler; XNU's own timer and IPIs are delivered by the host.
- **Devices are paravirtual kexts** talking to the host: a disk (`BeringiaDisk`, a file on the Linux side), a display
  (`BeringiaFramebuffer`, which Linux reads as `/dev/beringia-fb`), a keyboard and pointer (`BeringiaInput`), an
  Ethernet link that is the Linux network device `beringia0` (`BeringiaNet`), and an SMC for DSMOS (`BeringiaSMC`).
- **Metal, twice.** Applications get a Metal device that runs on the CPU (`gpu/cpu-metal`: Metal → metal2vulkan →
  Vulkan → Mesa lavapipe). WindowServer can instead render on the host's GPU through a remote Metal device
  (`crates/gpud`, `beringia-gpud`: Mesa's dozen on D3D12; [ADR 0008](docs/adr/0008-remote-metal-device.md)).
- **The desktop in a Windows window.** gpud hands the frames to `beringia-relay` in WSLg's system distribution, which
  writes them into a section Windows maps; `beringia-windows.exe` shows them in an ordinary window and sends the
  keyboard and pointer back, and plays macOS's sound ([crates/windows/README.md](crates/windows/README.md)).
- **Two at once.** The modules are built once per instance, so two hosted macOS can run side by side; each run's disk
  is a copy-on-write snapshot of the golden image.

The full story: [docs/architecture.md](docs/architecture.md).

## Documentation

| If you want to | Read |
|---|---|
| Set up the host | [docs/setup/wsl2.md](docs/setup/wsl2.md), [docs/setup/macos-assets.md](docs/setup/macos-assets.md) |
| Build, run and change it | [docs/usage.md](docs/usage.md), [CONTRIBUTING.md](CONTRIBUTING.md) |
| Understand the design | [docs/architecture.md](docs/architecture.md), the decisions in [docs/adr/](docs/adr/) |
| Find out why something fails | [docs/debugging.md](docs/debugging.md), [docs/current-issues.md](docs/current-issues.md) |
| Know how its macOS differs from a Mac's | [docs/image-deviations.md](docs/image-deviations.md) |
| See what is planned | [ROADMAP.md](ROADMAP.md), [docs/plan.md](docs/plan.md) |
| See what was done, day by day | [docs/history.md](docs/history.md) |
| Read the measurements and investigations | [docs/research/](docs/research/README.md) (records of their day) |
| 阅读中文说明 | [docs/zh-CN/README.md](docs/zh-CN/README.md) |

## Repository layout

| Path | License | What |
|---|---|---|
| `crates/`, `xtask/` | GPL-2.0-only (`crates/abi`: MIT; `crates/gpud`, `crates/gpud-loopclient`, `crates/m2v-bridge`, `crates/metal-plugin`, `crates/shots`: GPL-2.0-or-later, `crates/metal-plugin/src/shim.rs`: BSD-2-Clause-Patent; `crates/wire`: MIT AND GPL-2.0-or-later AND GPL-2.0-only, as the headers it is generated from) | The Rust workspace ([ADR 0015](docs/adr/0015-rust-first-layout.md)): the `beringia` command, the system-image builder, the Windows window (`beringia-windows`: the desktop, the captured windows, the sound) and its relay (`beringia-relay`), the configuration (`beringia-core`), the host <-> guest ABI (`beringia-abi`, generated from `native/include`), `beringia-gpud`, the remote Metal device's daemon on dzn ([crates/gpud/README.md](crates/gpud/README.md)), the CPU/remote Metal plugin (`beringia-metal-plugin`) and `m2v-bridge`, the macOS guest programs (`guest-*`), the artifact registry and its manifests (`beringia-artifacts`); `cargo xtask` builds ([crates/README.md](crates/README.md)) |
| `native/linux/host/` | GPL-2.0-only | `beringia_host.ko`: the only code that touches Linux internals (also `/dev/beringia-fb`, `/dev/beringia-input`, `beringia0`) |
| `native/linux/loader/` | APSL-2.0 | `beringia_xnu.ko`: Mach-O/prelinked-kernel loader, boot environment, host-call dispatch |
| `native/macos/kexts/` | APSL-2.0, BSD-2-Clause-Patent | Paravirtual device drivers for XNU (disk, SMC, framebuffer, input, network, sound, file sharing, console channel) ([native/macos/kexts/README.md](native/macos/kexts/README.md)) |
| `native/include/beringia/` | MIT (`link2.h`: GPL-2.0-or-later, `vail2.h`: GPL-2.0-only) | The formats that cross a boundary, one definition each: the host <-> guest ABI (`abi.h`), BeringiaFS's messages (`bfs.h`), the remote Metal device's ring (`ring.h`), display ring (`display.h`) and capture ring (`capture.h`), gpud's frame link to the relay (`link2.h`), the relay's section for Windows (`vail2.h`), gpud's loopback device (`gpu_loop.h`); `crates/abi` and `crates/wire` are generated from them |
| `patches/` | each upstream's | Patches to upstream projects: XNU (`patches/xnu`, applied in the order of its `series`), Mesa for dozen (`mesa-dzn`) and for lavapipe (`mesa-lavapipe`), metal2vulkan, xnulinux |
| `gpu/cpu-metal/` | GPL-2.0-or-later | Darwin cross-compilation wrappers (`darwin-cc`, `darwin-c++`, `darwin.cmake`) used by `cargo xtask metal` and `cargo xtask macos` |
| `gpu/dxg/` | GPL-2.0-or-later | Mesa's dozen (Vulkan on D3D12 through WSL2's `/dev/dxg`) and metal2vulkan's tests on it |
| `scripts/` | GPL-2.0-only | What is still shell: host setup (`scripts/host`), CI (`scripts/ci`), the environment every script sources (`scripts/lib/env.sh`), the kext list of the prelinked kernel, Chrome's fetch. The toolchain, XNU, kernel-collection and run scripts became `beringia` commands (migration steps 5 and 6), the artifact build `cargo xtask artifacts` (step 9) |
| `tools/` | GPL-2.0-only, BSD-3-Clause (`tools/kc`) | Prelinked-kernel, disk, debugging, performance, input, network and macOS-side tools |
| `tests/` | GPL-2.0-only | Tests and recorded results |
| `docs/` | GPL-2.0-only (pictures: see [NOTICE.md](NOTICE.md)) | Design, plan, ADRs, setup guides, research notes |

What is not Rust yet moves in the order of [the migration plan](docs/superpowers/plans/2026-12-13-rust-migration.md);
`native/` and `patches/` hold what the platforms require in other languages.

Interface headers shared across the license line (`native/linux/host/include/beringia/host.h`, `native/include/beringia/abi.h`) are
MIT. Every source file carries an `SPDX-License-Identifier`; see [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md).

## What this repository never contains

No Apple binaries: no kernels, kexts, kernel collections, trust caches, SDKs, KDKs or system disks, and no DSMOS key.
Scripts fetch or read them from your own sources at build time. Upstream sources the Metal path builds against
(metal2vulkan, Mesa, LLVM, the Vulkan loader) are fetched at pinned revisions and never committed. macOS is a
trademark of Apple Inc.; Beringia is not affiliated with Apple.

## Acknowledgements

- [xnulinux](https://github.com/AFK-surf/xnulinux) — the arm64 project that first ran macOS userspace this way (XNU as
  a Linux module on arm64). Beringia's design follows its split between a GPL host module and an APSL XNU-side module,
  and several parts are adapted from it (the CPU Metal plugin, the Ethernet driver, the test account tool); every such
  file says so and keeps its license. See [NOTICE.md](NOTICE.md).
- [macOS-DroidVM](https://github.com/Droid-VM/macOS-DroidVM) — the Linux-hosted Darwin toolchain and XNU build support.
- [metal2vulkan](https://github.com/steelbrain/metal2vulkan), [Mesa](https://mesa3d.org) and the Khronos Vulkan loader.
- Apple's open-source [XNU](https://github.com/apple-oss-distributions/xnu).
- The picture at the top: [Little Diomede Island, in the middle of the Bering Strait](https://commons.wikimedia.org/wiki/File:Little_Diomede_Island_2018_Drone_Photo.jpg),
  by Walter Holt Rose, [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0), cropped and scaled down. Big
  Diomede, in Russia, is about four kilometres away: two continents, one strait.
