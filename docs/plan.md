<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Plan

Where Beringia is going and in what order. The architecture is in [architecture.md](architecture.md); milestones and
their exit criteria are in [../ROADMAP.md](../ROADMAP.md); open problems are in [current-issues.md](current-issues.md).

## Goal: parity with xnulinux

[xnulinux](https://github.com/AFK-surf/xnulinux) runs arm64 macOS 27 the same way on arm64 Linux, up to a desktop with
Safari and Chrome, a 30-minute stress run without a crash, and a systemd service. Beringia's goal is the same for
x86_64 macOS 26 on x86_64 Linux (first host WSL2). Each capability has a check:

| Capability | Check | State (2026-12-01) |
|---|---|---|
| Host modules, XNU, prelinked kernel | XNU from source boots with Apple's kexts | ✅ |
| Display | a WindowServer-composited screen in a host screenshot | ✅ |
| Input | keys and clicks from Linux reach an app | ✅ |
| Metal | `MTLCreateSystemDefaultDevice()` works, a compute kernel gives correct results | ✅ for applications; WindowServer too slow on one CPU |
| Desktop | automatic login, Dock and Finder, the desktop in a screenshot; five cold boots in a row | 🔨 menu bar, Finder, the wallpaper and the Dock with its icons (run `20261201-061639`, after xnulinux's Mesa patches); five cold boots not yet |
| Network | DHCP, DNS, HTTPS from macOS; `ssh` both ways; Screen Sharing | 🔨 DHCP, DNS, HTTPS done; `ssh` into macOS with a key (run `20261201-103204`) |
| Applications | Safari and Chrome load a page (screenshot compare) | 🔨 Chrome loads pages from the internet on 4 CPUs (run `20261201-054038`); Safari, from the App cryptex, loads a page served from Linux and runs its script, and `www.baidu.com` through the reverse SOCKS proxy; Notes, Calculator, TextEdit and System Settings open their windows (runs `20261201-130437`, `20261201-233146`) |
| System image | built by one script from the user's inputs; whole OS cryptex; no crash loops | ⬜ hand-built image; per run: the App cryptex and the OS cryptex's lost framework links (`tools/disk/app-cryptex.sh`, `framework-links.py`), which also ended remotemanagementd's crash loop (run `20261201-130437`) |
| CPUs | 2-4 hosted CPUs; 10 min without RCU stall or soft lockup | ✅ 2 and 4 CPUs boot to the desktop; 10-minute 4-CPU soak clean (run `20261130-101342`) |
| Stability | a 30-minute stress run (Safari, Notes, Calculator, TextEdit, System Settings, Spotlight, a disk walk) with no panic and no crash report | ⬜ |
| Service | a `beringia` CLI; a systemd service that restarts after a panic and keeps each run's logs | ⬜ (`scripts/run/experiment.sh` for development) |
| CI and tests | modules and tools built in CI, SPDX checked; tests with expected results | ⬜ |
| Hardware GPU | the host's GPU through a DRM bridge (on WSL: `/dev/dxg`) | later |

## Phases

| Phase | What | State |
|---|---|---|
| P0 | Experiment discipline: one run at a time, per-run logs, review before push | ✅ |
| P1 | Display: the VRAM-mapped path that WindowServer composites into (`beringia_pci=1 beringia_accel=0`), and a CPU Metal device (`gpu/cpu-metal`, `beringia_metal=1`) | ✅ (WindowServer on Metal waits for P6) |
| P2 | Input: `BeringiaInput`, `/dev/beringia-input`, `tools/input/inject.py`, `tools/input/viewer.py`; the scroll wheel | ✅ |
| P3 | System image: `tools/disk/` builds it from the OTA; the whole OS cryptex; later a real APFS container (System, Data, Preboot, VM) so the Preboot hide and `CSR_ALLOW_UNRESTRICTED_FS` can go | ⬜ next after the desktop |
| P4 | Desktop: the test account and automatic login (`tools/disk/gui-user.py`), hosted settings; the Dock and the wallpaper; Setup Assistant out of the way | 🔨 |
| P5 | Network: `BeringiaNet`, `beringia0`, DHCP/DNS/NAT; `ssh` both ways; Screen Sharing from Windows; `beringia-net.sh` started by the boot | 🔨 |
| P6 | Several CPUs (IPIs, per-CPU worlds, locking in the thread dump), NMI/#MC forwarding, the 30-minute stress run, every crash loop fixed or disabled with a reason | ⬜ |
| P7 | A `beringia` CLI, a systemd service in WSL, CI, a test suite, a setup guide from zero, performance numbers measured as xnulinux does | ⬜ |
| P8 | Later: the host GPU (`/dev/dxg` + Mesa dzn), bare-metal x86_64 Linux hosts | — |

The order follows what blocks what: the desktop (P4) first, then applications, which also need P3's cryptex content
(WebKit, Safari's App cryptex), then P6, because CPU rendering on one CPU is slow; P7 last. A phase ends when its check
is observed and recorded in a run directory, and its work is reviewed by someone (or an agent) who did not write it
before it is pushed.

## Next steps (2026-12-01)

From the [gap analysis against xnulinux and Darling](research/2026-12-01-gap-analysis.md) and today's runs, by value
for effort:

1. A hosted CPU that did not come back after the halt (docs/current-issues.md): the mechanism is fixed, the natural
   failure was not reproduced. The CPU had come back, but its Linux CPU most likely took no more interrupts: after
   the halt the loader ended a CPU's run on a `FORWARD_IRQ` without handing the vector to Linux, so its EOI was never
   sent. Now the loader forwards first; the host hands anything left in service to Linux's handler when a CPU leaves
   the foreign world; every host call after the stop ends the CPU's run; and a CPU that stays in XNU without a host
   call for 5 s is recalled with an NMI, which XNU's NMI handler forwards (runs `20261201-134702`, `20261201-135002`). Left for P6:
   NMIs to sample a CPU that is stuck while the run goes on (a backtrace before the RCU stall), a world switch that
   survives an NMI anywhere, and #MC.
2. GPU acceleration through `/dev/dxg` early, as [ADR 0008](adr/0008-remote-metal-device.md) lays out. Stage 0's
   Linux half is done (`gpu/dxg`): dozen (Mesa's Vulkan on D3D12) builds from the pinned Mesa, xnulinux's remote
   renderer passes its tests on it (0.76 ms a frame for `t2` against 3.5 ms on lavapipe), and 85.8% of
   metal2vulkan's GPU device tests pass (some only when run alone). The macOS half is done too
   (`gpu/dxg/scripts/remote-run.sh`): `metaltest`, unsandboxed and with `XM2V_REMOTE` set, gets the RTX 3060 Ti
   through dzn and every check passes (runs `20261201-102728`, `20261201-104554`). Over TCP a frame not waited for
   takes 0.23 ms against 2.43 ms on the CPU device, but a 4 MB read-back takes 119 ms (about 34 MB/s) and sandboxes
   deny the socket, so next is the ring transport (stage 1), then WindowServer (stage 2) and the display pipe
   (stage 3).
3. Performance: at least 60 frames per second at 1920x1080 on the Windows desktop, macOS itself making 60 new frames
   a second while a window is dragged and while Chrome scrolls, and input reaching the pixels in under 50 ms. The
   native viewer (`tools/viewer`) reaches WSLg's 59-60 fps; a 1920x1080 framebuffer works (`BERINGIA_FB=1920x1080`).
   Done (2026-12-01): the measurements (`tools/perf`: macOS's new frames from a compare of the framebuffer at 240
   looks a second, the hosted CPUs' load, input-to-pixel latency; numbers into the run directory) and a 60 Hz VBL
   (BeringiaFramebuffer). Built but not exercised: the display pipe retiring its transactions at the VBL (nothing
   presents through the pipe until WindowServer runs on Metal). Measured at 1920x1080 on 4 CPUs
   ([current-issues.md](current-issues.md#performance)): macOS makes 7-30 frames a second while dragging or scrolling,
   with the four hosted CPUs 88-97% busy; the viewer presented every frame macOS made; the cursor follows in
   15-19 ms, Chrome's page in 50-80 ms. On the VRAM path the VBL bought nothing (IOFramebuffer derives the period
   from the mode's timing with or without it, and throttles it to one VBL every five seconds), and in two of three
   runs with it Chrome scrolled at half the rate of the two runs without, so it is on by default only with the
   display pipe (`beringia_vbl=1` elsewhere).
   `top` inside macOS (`tools/perf/macos-top.sh`) names the load: iconservicesagent 1.2-1.9 CPUs for minutes after
   every boot (icon caches on the CPU Metal device, for a fresh image copy), WindowServer 1.4-1.8 CPUs while a window
   is dragged. Done since: (b) a cacheable framebuffer: hosted patch 0063 maps the framebuffer's pages write-back
   (`beringia_fbwb`, on by default), so a copy-back mapping stores at 5.6-7.3 GB/s instead of 0.12; with
   `beringia_fbcache=1` WindowServer's frames land in memory within a look, but macOS made no more of them (drag 20,
   scroll 30 a second), so the flag stays off until the CPUs are free; the readers must not flush with it
   (`BERINGIA_PERF_NO_FLUSH=1`). The VBL's grid now starts at absolute time 0, IOFramebuffer's own grid; neither grid
   halved the scroll in its one run, so the VBL stays off on the VRAM path. Open: (a) the icon caches:
   `tools/disk/icon-caches.sh` harvests them and installs them into a run's copy, but iconservicesagent throws them
   away and renders everything again (1.5 CPUs for the first 7-8 minutes, then BackgroundShortcutRunner about one CPU
   for 1-2 more); next the LaunchServices database with them, or one copy of the golden image booted once and used as
   the image every run copies; (c) WindowServer and Chrome on the GPU (step 2). More CPUs (T17): 6 and 8 hosted
   CPUs made Chrome slower than 4 (scroll 11-16 a second against 31, Page Down 95-134 ms against 50), with the CPUs
   less busy, so the default stays 4; an idle hosted CPU already sleeps in Linux (its Linux CPU 2.8-4.4% busy once
   macOS is quiet). Polling before an idle CPU sleeps (`idle_poll_us`, off by default) brought the 8-CPU scroll back to
   31 a second but made the default 4 slower to answer Page Down. Where the time goes (T15): a host call's round trip
   costs about 25 us, 20 of them the world switch, and a busy CPU makes about 10,000 a second; the lazy timer (on by
   default) cut the timer calls by 55-61% and halved a pipe or thread round trip in macOS, and the state safety net
   costs 5.5 us of each switch (`statecheck_every`). Next: a cheaper switch, IPIs without the host, fewer host
   calls (2,700-15,000 a second per busy CPU, mostly timer programming, IPIs and the interrupts they bring) and a
   paravirtual ticket lock (T18). Numbers:
   [current-issues.md](current-issues.md#a-write-back-framebuffer-icon-caches-and-the-vbl-grid-2026-12-01-evening).
4. ~~The scroll wheel in `BeringiaInput`, the viewer and `inject.py`~~ (done: scroll records, `inject.py scroll`,
   `tests/e2e` `chrome-scrolls`; the native viewer forwards Wayland's wheel but has not met a real wheel yet, and
   horizontal scrolling is untested). Pixel-precise scrolling and gestures for touchpads would need a digitizer or a
   scroll event with phases.
5. ~~`ssh` into macOS~~ (done: `tools/disk/remote-login.py`, `BERINGIA_SSH_KEY`, `tests/e2e` `ssh-into-macos`).
   ~~A byte channel for a console and `beringia exec`~~ (done: `tools/beringia`, `kexts/BeringiaChannel`,
   `host/chan.c`, calls 42-43, both instances; run `20261202-002732`; `tests/chan`; the `tests/e2e` check
   `beringia-exec`, which passed in the merged batch's full test, run `20261202-073851`).
   Then the Windows drives as `/Volumes/C` without the network ([ADR 0010](adr/0010-host-filesystem.md), proposed).
6. WindowServer on Metal: `MAP_JIT` allowed while AMFI is off (xnulinux's XNU patch 0003) in place of
   `sandbox-allow-jit.py`; the CPU Metal plugin brought up to xnulinux's current one.
7. The service and CLI (P7), the image builder (P3), then the 30-minute stress run, which needs `ssh`.

Every run is checked by `tests/e2e/chrome-desktop.sh`.

## Principles

1. **Native XNU first.** Use XNU's own x86_64 machine layer (traps, syscalls, pmap, context switch). Patch XNU only
   where it would touch hardware Linux owns (LAPIC, IOAPIC, MTRR/PAT, serial ports, ACPI, power management MSRs) or
   where it needs a host service. Every hosted patch is small, has one topic and is guarded by `beringia_hosted()`.
2. **Real resources.** Real physical memory, real page tables, real descriptor tables. No shadow page tables, no fake
   physical addresses, no trapping of XNU's normal operations.
3. **Linux stays in control.** Interrupts are forwarded to Linux immediately; the host can always end a run.
4. **Verified steps.** A step is done when its check is observed and recorded (a run directory, a log line, a test).
5. **Reproducible from public inputs.** Pinned upstreams, scripts for every step, no Apple binaries in the
   repository; the user's own macOS assets are read from `BERINGIA_ASSETS`.
6. **Prefer what xnulinux proved.** Where xnulinux solved a problem the same way Beringia can (the CPU Metal device, the
   Ethernet driver, the test account, hosted settings), adapt its code with its license and say so in the file.

## Stopgaps to remove

What the bring-up does now and what replaces it; each is recorded where it is set.

| Now | Replace with |
|---|---|
| `amfi_get_out_of_my_way=1` and `CSR_ALLOW_UNRESTRICTED_FS` | a trust cache of our own for Beringia's binaries; a real APFS container (P3) |
| `beringia_hide_preboot=1` (patch 0039) | a real Preboot volume (P3 step 2) |
| WindowServer's sandbox opened for JIT (`tools/disk/sandbox-allow-jit.py`), test images only | a hardware Vulkan driver (P8), or none if WindowServer stays off Metal |
| A hand-built single-volume image, patched per run (`--image-patch`) | `tools/disk/` builds the image, settings and account included (P3) |
| Experiments driven by `scripts/run/experiment.sh` | the `beringia` CLI and service (P7) |

## Verification assets

- macOS 26.0 build 25A353 x86_64: the full OTA payload, its trust caches and the recovery image; fetched by
  `scripts/assets/` into `BERINGIA_ASSETS`, never committed.
- Kernel Debug Kit 25A353 (headers, symbols, Apple's kexts for the prelinked kernel).

## Risks

| Risk | Mitigation |
|---|---|
| A world-switch bug takes the WSL VM down | Self-test first; the watchdog keeps evidence; `wsl --shutdown --force` |
| CPU rendering is slow | P6 (several CPUs, now working); a persistent shader cache; WindowServer off Metal meanwhile |
| The host runs out of memory (WSL's page cache after copying 30 GB images) | `autoMemoryReclaim=dropCache` in `.wslconfig`; `experiment.sh` drops the cache; builds at `-j4`, never during a run |
| Apple kexts or daemons expect real Intel hardware (SMC, Bluetooth, sensors) | Minimal stand-ins (BeringiaSMC) or disabling the daemon with a reason |
| Upstream LLVM vs Apple clang differences (kalloc_type, iig) | Documented compat patches; a clang plugin if zone behaviour diverges |
