<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Gap analysis: Beringia against xnulinux and Darling

Date: 2026-12-01. Sources: xnulinux at `4a9ff2d` (its public repository was narrowed that day, #147; the removed tools
are still in its history), Darling's repository and documentation, and Beringia at the same date. A claim marked
*(inferred)* was not checked in source, documentation or a run.

## Summary

- **The blank Dock icons are probably a lavapipe bug, not missing binary archives.** xnulinux reports the same
  `unknown slice ... in binary archive` message with the same Mesa (26.3.1) and no binary-archive override, and its
  Dock has icons. Its iconservicesagent crashed in lavapipe 17-19 times per boot until Mesa patch 0002 (`826fb86`, a
  pushed descriptor set keeps its immutable samplers); patch 0003 fixed the same process spinning on faults.
  Beringia's `fetch-sources.sh` applies `patches/mesa/`, which does not exist. Port both (MIT) before anything else
  in the icon path.
- **What xnulinux has and Beringia does not:** Safari, `ssh` both ways, Screen Sharing, `xcodebuild`, a host-GPU
  bridge, a 30-minute stress run without a panic or crash report, a systemd service, 15 CI workflows, per-operation
  performance numbers and a real APFS container.
- **Where Beringia is ahead of xnulinux:** x86_64 hosts and WSL2, x86_64 applications (xnulinux has no Rosetta), the
  kernel source of the exact userland release (xnulinux runs a 27.2 userland on an older kernel and needs compatibility
  patches such as 0015), native 4K pages, a build chain that needs no Mac for the CPU Metal bundle or the image, host
  devices as character devices with a live viewer, and a state check after every world exit, a self-test, a watchdog
  and per-run evidence.
- **Darling** is a different design: no kernel module, its own frameworks and AppKit, per-application host windows.
  It is strong on command-line tools and packaging and weak on complex GUI applications. It is GPL-3.0, so none of its
  code can be used here; ideas only.

## Capabilities

| Capability | xnulinux (arm64, macOS 27.2.1) | Darling | Beringia (x86_64, macOS 26.0 25A353) |
|---|---|---|---|
| Host | stock arm64 Ubuntu; `mem=` or CMA; krunkit VMs and bare metal | userspace only (mldr, darlingserver); WSL2 works | a custom WSL2 kernel; `memmap=` 7 GiB; `nopti ibt=off` |
| CPUs | 1-6 to the desktop, up to 32; paravirtual ticket locks | host threads *(inferred)* | 1, 2 and 4 to the desktop; a 10-minute soak on 4; no NMI forwarding; thread dump on one CPU only |
| Metal | CPU Metal with 4 Mesa and 4 metal2vulkan patches; a DRM bridge to the host GPU (`GPU=auto`) | its own Metal on Vulkan | CPU Metal for applications; 3 metal2vulkan patches, no Mesa patches |
| WindowServer | composites on CPU Metal or the host GPU; `MAP_JIT` allowed while AMFI is off (XNU patch 0003) | none: its own AppKit on X11 or Wayland | the VRAM path; its sandbox denies JIT, lifted only on test images |
| Display and input | one 1280x800 panel; frames dumped to a file on a timer; keyboard, tablet and wheel | one host window per application window | 1280x800; `/dev/beringia-fb` and a live WSLg viewer; keyboard and absolute pointer, no wheel |
| Applications | Safari, Chrome, Notes, Calculator, TextEdit, System Settings, Spotlight | command-line tools, Homebrew, simple Cocoa GUIs; not the Xcode GUI | Terminal, TextEdit (freezes), Google Chrome (run `20261201-050757`) |
| Shell and Xcode | a console over `/dev/xnu-chan0`; `xcodebuild` builds a project | `darling shell`; the Command Line Tools | none (launchd jobs only); Xcode not tried |
| Network | `ssh` both ways, Screen Sharing | Linux sockets *(inferred)* | DHCP, DNS, NAT, HTTPS; IPv4 only; no `ssh` |
| System image | a real APFS container from Apple's installer (needs a Mac) | an overlayfs prefix | one hand-built APFS volume from the OTA; Preboot hidden by a patch |
| Kernel collection | `MH_FILESET` by `kclink`, reproducible | — | a legacy prelinked kernel of 55 kexts, linked on Linux |
| Audio | none | its own CoreAudio on PulseAudio | none |
| Tests and CI | modules per Ubuntu kernel series, XNU build, loader under ASan, scripts, the Metal plugin | more than 200 tests; DEB and RPM builds | SPDX, shellcheck, Python compile, patch apply, module build |
| Service | systemd with `Restart=on-failure`, per-run logs | DEB/RPM packages, binfmt_misc | `boot.sh`, `stop.sh`, `experiment.sh` |
| Performance | Dock 31 s after boot against 49 s in a native VM; getppid, pipe, fork and spawn timed against native | — | Dock and Finder 99, 65 and 36 s after launchd on 1, 2 and 4 CPUs; no microbenchmarks |
| Stability | 30 minutes, 40 rounds, no panic, no crash report | — | 10 minutes; iconservicesagent and distnoted restart loops |

## Gaps, by value for effort

S is days, M weeks, L more than a month.

| # | Gap | Value / effort | Next step, and what can be reused |
|---|---|---|---|
| 1 | Dock icons | high / S | xnulinux's Mesa 0002 and 0003 in `gpu/cpu-metal/patches/mesa/` (MIT); pass: icons drawn and no iconservicesagent restart |
| 2 | Scroll wheel | high / S | a wheel in `BeringiaInput`'s HID descriptor and `/dev/beringia-input`; the viewer and `inject.py scroll` (XnuInput, BSD-2-Clause-Patent) |
| 3 | `ssh`, then a byte channel | high / S-M | sshd and a key in `hosted-settings.py`; then a host channel and a kext for a console and `beringia exec` (xnulinux's channel code; its exec agent is in history at `157c7e6`, GPL-2.0) |
| 4 | WindowServer on Metal | high / M | xnulinux's `kern_mman.c` change (APSL) behind `beringia_hosted()`; the plugin brought up to xnulinux's current one (about 365 changed lines, including a `supportsFamily` cache) |
| 5 | Service and CLI | medium-high / S-M | `/etc/beringia.conf`, a systemd unit, a `beringia` CLI over the scripts (xnulinux's install and boot scripts, GPL-2.0) |
| 6 | Image builder | high / M-L | one script over the existing `tools/disk/` steps, with a manifest; xnulinux's disk script as the checklist |
| 7 | 30-minute stress run | high / M | needs #3; 40 rounds of applications, Spotlight and a disk walk |
| 8 | CI | medium / M | the Metal bundle cross-built on Linux; the loader in userspace under ASan; script tests with stand-in commands; later a self-hosted boot smoke test |
| 9 | NMI forwarding, SMP thread dump | medium / M | x86-only, nothing to reuse (ADR 0003) |
| 10 | Microbenchmarks | medium / S | xnulinux's set, on 1 and 4 CPUs, and per-host-call accounting |
| 11 | Host GPU on WSL | high / L | a Metal-to-Vulkan server on Mesa's dozen (`/dev/dxg`) *(inferred: untested on dozen)* |

Later: Screen Sharing, Xcode and the Command Line Tools *(whether Xcode 26 runs on Intel is unchecked)*, a trust cache
of Beringia's own binaries, audio, more display modes, a boot with no Apple binaries.

## Licences for reuse

- Beringia's GPL-2.0-only host side can take xnulinux's host module, scripts, tools and tests (GPL-2.0-only).
- Beringia's APSL XNU side can take xnulinux's XNU patches and kexts (APSL; its input, display and Ethernet kexts are
  BSD-2-Clause-Patent).
- `gpu/` (GPL-2.0-or-later) can take xnulinux's `gpu/` code; the Mesa patches are MIT.
- Darling is GPL-3.0: no code.

## Darling, in short

It runs without a kernel module, installs packages and DMGs, runs Homebrew and the Command Line Tools' clang, and
ships as DEB and RPM packages. Its frameworks are rebuilt from source, so an application works only as far as those
reimplementations go; its documentation says complex GUI applications and the Xcode GUI do not run. Beringia runs
Apple's own binaries on Apple's kernel, so its coverage is not limited by reimplementation, but it needs the user's
Apple assets, root, a custom kernel and reserved memory, puts XNU in ring 0 next to Linux, and shows the whole desktop
in one viewer.
