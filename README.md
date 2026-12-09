# Beringia

**Run macOS (x86_64) userspace natively on x86_64 Linux by hosting the XNU kernel inside Linux.**

Beringia builds XNU, the open-source kernel of macOS, from Apple's published sources and runs it as a pair of
loadable Linux kernel modules. The hosted XNU owns its CPU state while it runs — its own page tables, descriptor
tables and system-call entry — so macOS processes execute directly on the same x86_64 CPUs as Linux processes, with
no hypervisor and no emulation in between. Linux lends XNU memory, time, interrupts and devices.

The first target is **WSL2 on an x86_64 Windows PC**, validated with a **macOS 26.0 (build 25A353) x86_64 system
disk**: the last macOS release for Intel Macs, whose kernel is `xnu-12377.1.9`.

> Status (2026-12-07): **the hosted macOS 26 boots to the desktop on 4 hosted CPUs and runs Google Chrome; the screen
> is not smooth yet.** The pinned baseline run `20261207-012709` ([docs/baseline.md](docs/baseline.md); WindowServer
> composites into the framebuffer, applications get a Metal device on the CPU) passes 17 end-to-end checks with none
> failed: the desktop and the Dock's icons are drawn, macOS gets an address by DHCP, `beringia exec` runs a command in
> it, Chrome asks for `www.baidu.com`, takes typing, opens its menus and scrolls the page, and the run halts cleanly.
> On the GPU path WindowServer renders through a remote Metal device on the host's GPU (an RTX 3060 Ti through Mesa's
> dozen): in P1 run `20261209-115515` the display ring showed all 8,682 frames it was sent, and a capture of one window
> averaged 26.8 and 36.8 frames a second at 1280x800 (6.8 and 12.6 on 2026-12-06;
> [what was fixed](docs/research/2026-12-09-display-frame-rate.md)), where the goal is 144 at 1920x1080
> ([ROADMAP.md](ROADMAP.md#goal-144-hz)).
> Safari, Terminal and TextEdit windows and `ssh` into macOS rest on runs from before 2026-12-04, archived on E: and
> not re-checked since, and the baseline skips those checks for want of an ssh key
> ([docs/plan.md](docs/plan.md#goal-parity-with-xnulinux), the Applications and Network rows). It is still bring-up: a hand-built system image, AMFI relaxed, and open problems with plans: a
> hosted CPU that wedges during a run, a black screen during the boot, whether the host can share GPU objects
> ([docs/current-issues.md](docs/current-issues.md)). Milestones: [ROADMAP.md](ROADMAP.md); the plan:
> [docs/plan.md](docs/plan.md).
> 中文说明见 [docs/zh-CN/README.md](docs/zh-CN/README.md)。

The name: Beringia was the land bridge between two continents. Here the continents are two kernels, and the bridge is
a world switch.

## How it works (short version)

```
 macOS processes (launchd, WindowServer, Finder, ...)   Linux processes (systemd, sshd, dnsmasq, a viewer, ...)
 ─────────────────────────────────────────────────       ─────────────────────────────────────────────────────
 XNU, x86_64, hosted machine layer + Beringia kexts  │
   ↕ beringia ABI (xnu/include/beringia/abi.h): host calls, forwarded interrupts
 beringia_xnu.ko   (APSL-2.0)  loads XNU, builds its boot environment, dispatches host calls
   ↕ host interface (host/include/beringia/host.h)
 beringia_host.ko  (GPL-2.0)   memory, world switch, interrupt forwarding, timers, CPUs, files, devices
 Linux kernel (x86_64; first target: WSL2)
```

- **One world per CPU at a time.** A hosted XNU CPU is a pinned Linux kernel thread. Entering XNU loads XNU's CR3,
  GDT, IDT, TSS, GS bases, syscall MSRs, PAT and FPU state; returning to Linux restores Linux's. XNU's native x86_64
  trap, syscall and context-switch code runs unmodified.
- **Real physical memory.** XNU gets RAM that Linux never uses (reserved at boot with `memmap=`) and manages it with
  its own pmap, so the page tables it builds are walked by the hardware.
- **Interrupts stay Linux's.** A hardware interrupt that arrives while XNU runs enters XNU's IDT and is handed straight
  back to Linux's handler; XNU's own timer and IPIs are delivered by the host.
- **Devices are paravirtual kexts** talking to the host: a disk (a file on the Linux side, `BeringiaDisk`), a display
  (a framebuffer Linux reads as `/dev/beringia-fb`, `BeringiaFramebuffer`), a keyboard and pointer fed from
  `/dev/beringia-input` (`BeringiaInput`), an Ethernet link that is the Linux network device `beringia0`
  (`BeringiaNet`), and an SMC for DSMOS (`BeringiaSMC`).
- **Two at once.** The modules are built once per instance, so two hosted macOS instances can run side by side, each
  with half of the reserved memory and its own CPUs, display, input, network and disk
  ([ADR 0009](docs/adr/0009-two-instances.md)); each run's disk is a copy-on-write snapshot of the golden image.
- **Metal on the CPU.** `BeringiaMetalAccelerator` names a Metal plugin (`gpu/cpu-metal`, xnulinux's CPU Metal device:
  Metal → metal2vulkan → Vulkan → Mesa lavapipe), built for x86_64 macOS entirely on Linux.

Details: [docs/architecture.md](docs/architecture.md). How to build and run it: [docs/usage.md](docs/usage.md).

## Repository layout

| Path | License | What |
|---|---|---|
| `host/` | GPL-2.0-only | `beringia_host.ko`: the only code that touches Linux internals (also `/dev/beringia-fb`, `/dev/beringia-input`, `beringia0`) |
| `loader/` | APSL-2.0 | `beringia_xnu.ko`: Mach-O/prelinked-kernel loader, boot environment, host-call dispatch |
| `xnu/` | APSL-2.0 | Patches against `xnu-12377.1.9` (`xnu/series`) and the shared ABI header |
| `kexts/` | APSL-2.0, BSD-2-Clause-Patent | Paravirtual device drivers for XNU (disk, SMC, framebuffer, input, network) ([kexts/README.md](kexts/README.md)) |
| `gpu/cpu-metal/` | GPL-2.0-or-later | The CPU Metal plugin and its Linux-hosted build chain (from xnulinux) |
| `gpu/dxg/` | GPL-2.0-or-later | Mesa's dozen (Vulkan on D3D12 through WSL2's `/dev/dxg`) and metal2vulkan's tests on it, toward a remote Metal device ([ADR 0008](docs/adr/0008-remote-metal-device.md)) |
| `gpu/remote/` | GPL-2.0-or-later (`ring.h`: MIT) | `beringia-gpud`, the remote Metal device's daemon on dzn, and its shared-memory ring ([ADR 0008](docs/adr/0008-remote-metal-device.md) stage 1) |
| `scripts/` | GPL-2.0-only | Toolchain, XNU build, prelinked kernel, host setup, boot and experiment scripts |
| `tools/` | GPL-2.0-only, BSD-3-Clause (`tools/kc`) | Prelinked-kernel, disk, debugging, input, network and macOS-side probe tools |
| `tests/` | GPL-2.0-only | Tests and recorded results |
| `docs/` | GPL-2.0-only | Design, plan, ADRs, setup guides, research notes, audits |

Interface headers shared across the license line (`host/include/beringia/host.h`, `xnu/include/beringia/abi.h`) are
MIT. Every file carries an `SPDX-License-Identifier`; see [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md).

## Building

```sh
scripts/toolchain/setup.sh             # Darwin cross toolchain on Linux (cctools/ld64, MIG, SDK, KDK headers)
scripts/xnu/prepare.sh                 # fetch xnu-12377.1.9, apply xnu/series
scripts/xnu/fakeroot.sh                # header-only SDK root + libfirehose_kernel
scripts/xnu/build.sh                   # kernel.development for x86_64
scripts/kc/build-full.sh               # Beringia's kexts + Apple's kexts from your KDK -> the prelinked kernel
gpu/cpu-metal/scripts/fetch-sources.sh # then build-m2v, build-llvm, build-lavapipe, build-vkloader, build-bundle
```

The host modules are built by `scripts/run/boot.sh` against the running kernel. Host setup for WSL2 (custom kernel,
reserved memory): [docs/setup/wsl2.md](docs/setup/wsl2.md). Running the desktop: `sudo scripts/run/desktop.sh`
([docs/usage.md](docs/usage.md)); the tests that boot it are `scripts/run/p1/run-p1.sh` and `tests/e2e/chrome-desktop.sh`.

## What this repository never contains

No Apple binaries: no kernels, kexts, kernel collections, trust caches, SDKs, KDKs or system disks. Scripts fetch or
read them from your own sources at build time; see [docs/setup/macos-assets.md](docs/setup/macos-assets.md). Upstream
sources the CPU Metal plugin builds against (metal2vulkan, Mesa, LLVM, the Vulkan loader) are fetched at pinned
revisions and never committed.

## Acknowledgements

- [xnulinux](https://github.com/AFK-surf/xnulinux) — the arm64 project that first ran macOS userspace this way (XNU as
  a Linux module on arm64). Beringia's design follows its split between a GPL host module and an APSL XNU-side module,
  and several parts are adapted from it (the CPU Metal plugin, the Ethernet driver, the test account tool); every such
  file says so and keeps its license. See [NOTICE.md](NOTICE.md).
- [macOS-DroidVM](https://github.com/Droid-VM/macOS-DroidVM) — the Linux-hosted Darwin toolchain and XNU build support.
- [metal2vulkan](https://github.com/steelbrain/metal2vulkan), [Mesa](https://mesa3d.org) and the Khronos Vulkan loader.
- Apple's open-source [XNU](https://github.com/apple-oss-distributions/xnu).
