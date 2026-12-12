<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Plan

Where Beringia is going and in what order. The architecture is in [architecture.md](architecture.md); milestones and
their exit criteria are in [../ROADMAP.md](../ROADMAP.md); open problems are in [current-issues.md](current-issues.md).
A run id that is not in the runs directory is listed, with where it is, in [runs-archived.txt](runs-archived.txt);
most such runs are archived whole in `/mnt/e/beringia-archive/runs/<id>/`. Those from before 2026-12-04 were found on
D: on 2026-12-07; what rests on them (screenshots, e2e results, console) is as recorded then and was not re-checked.

## Goal: parity with xnulinux

[xnulinux](https://github.com/AFK-surf/xnulinux) runs arm64 macOS 27 the same way on arm64 Linux, up to a desktop with
Safari and Chrome, a 30-minute stress run without a crash, and a systemd service. Beringia's goal is the same for
x86_64 macOS 26 on x86_64 Linux (first host WSL2). Each capability has a check:

| Capability | Check | State (2026-12-07, unless the cell names a later day) |
|---|---|---|
| Host modules, XNU, prelinked kernel | XNU from source boots with Apple's kexts | ✅ |
| Display | a WindowServer-composited screen in a host screenshot | ✅ the baseline run `20261207-012709` passes `desktop-drawn` ([baseline.md](baseline.md)) |
| Input | keys and clicks from Linux reach an app | ✅ the same run passes `chrome-takes-typing` and `chrome-file-menu` |
| Metal | `MTLCreateSystemDefaultDevice()` works, a compute kernel gives correct results | ✅ for applications (the CPU device). WindowServer on the remote device presents through the display ring: display acceptance run `20261206-025613` showed 2099 of 2099 frames (its `gpud.log`). From the 2026-12-03 rewrite, not re-checked: the remote device serves a sandboxed process (stage 1) |
| Desktop | automatic login, Dock and Finder, the desktop in a screenshot; five boots in a row | ✅ 2026-12-12: five boots in a row reached the desktop with no panic (runs `20261212-122620`, `20261212-122929`, `20261212-123253`, `20261212-123738`, `20261212-124054`; the usable desktop at 22 to 26 s of the timeline), and the e2e test passes `desktop-drawn` and `dock-icons` (run `20261212-124954`). Each is a whole boot of the golden image, which has logged in once when it was built (`tools/disk/warm-golden.sh`) |
| Network | DHCP, DNS, HTTPS from macOS; `ssh` both ways; Screen Sharing | 🔨 2026-12-12 (e2e run `20261212-124954`): a DHCP lease, `ssh` into macOS with a key and password logins refused, Safari loading an HTTPS page, a Windows folder mounted over the network both ways. Open: WSL's own new connections stall while macOS runs ([current-issues.md](current-issues.md)); `ssh` out and Screen Sharing not tried |
| Applications | Safari and Chrome load a page (screenshot compare) | 🔨 2026-12-12 (e2e run `20261212-124954`): Chrome loads the requested page and takes typing, menus and scrolling; Safari loads a page and runs its script; Notes, Calculator, TextEdit and System Settings open their windows. Xcode, CLT, Homebrew and pkg/DMG installs not started (`tests/e2e/developer-tools.sh` has not run) |
| System image | built by one script from the user's inputs; whole OS cryptex; no crash loops | 🔨 scripts build it: `tools/disk/build-container.sh` writes the four-volume APFS container ([ADR 0011](adr/0011-apfs-container-image.md)) and `tools/disk/warm-golden.sh` the image every entry boots ([the root-fix plan](superpowers/plans/2026-12-07-system-image-root-fix.md), [the warm golden plan](superpowers/plans/2026-12-08-warm-golden.md)). Not yet as a Mac has it: the OS cryptex's content is merged into the System volume and not grafted, the System volume has no seal, and the tree the scripts copy from was made by hand ([research/2026-12-12-image-audit.md](research/2026-12-12-image-audit.md)); a builder that starts from Apple's update alone is [the image builder plan](superpowers/plans/2026-12-12-image-builder.md). One crash loop is open: three Control Center extensions in some boots ([current-issues.md](current-issues.md)) |
| CPUs | 2-4 hosted CPUs; 10 min without RCU stall or soft lockup | ✅ 2 and 4 CPUs boot to the desktop; a 10-minute 4-CPU soak was clean (run `20261130-101342`); the baseline runs on 4. Open: a hosted CPU wedged during run `20261206-145440` ([current-issues.md](current-issues.md)) |
| Stability | a 30-minute stress run (Safari, Notes, Calculator, TextEdit, System Settings, Spotlight, a disk walk) with no panic and no crash report | ⬜ the stress script is `tests/stress/desktop-30min.sh` ([tests/README.md](../tests/README.md#stress-30-minutes-on-the-desktop)); no run has completed it yet. Its default lists leave out Safari and Notes (tests/README.md says why); for this row add them with `BERINGIA_STRESS_MORE` |
| Service | a `beringia` CLI; a systemd service that restarts after a panic and keeps each run's logs | ⬜ no service. `scripts/run/desktop.sh` boots the desktop for use and `tools/beringia` gives a console and `beringia exec`; a launcher for Windows and the management commands are planned ([the launcher plan](superpowers/plans/2026-12-09-one-click-launcher.md), [the image builder plan](superpowers/plans/2026-12-12-image-builder.md)) |
| CI and tests | modules and tools built in CI, SPDX checked; tests with expected results | 🔨 `.github/workflows/build.yml` since `f4a7365` (2026-12-02), whether it has run green is not verified; the unit tests in `tests/tools/` and the e2e test `tests/e2e/chrome-desktop.sh` are in the tree |
| Hardware GPU | the host's GPU through a DRM bridge (on WSL: `/dev/dxg`) | 🔨 the remote Metal device on Mesa's dozen over `/dev/dxg`: stage 1's ring committed on 2026-12-02 (`be0bbd8`, `1346fdf`); WindowServer uses it in the GPU runs (row Metal) |

## Phases

| Phase | What | State |
|---|---|---|
| Experiment discipline | one run at a time, per-run logs, review before push | ✅ |
| Display | the VRAM-mapped path that WindowServer composites into (`beringia_pci=1 beringia_accel=0`), and a CPU Metal device (`gpu/cpu-metal`, `beringia_metal=1`) | ✅ (WindowServer on Metal came through the remote device instead: the host GPU phase) |
| Input | `BeringiaInput`, `/dev/beringia-input`, `tools/input/inject.py`, `tools/input/viewer.py`; the scroll wheel | ✅ |
| System image | `tools/disk/` builds it from the OTA; a real APFS container (System, Data, Preboot, VM); the OS cryptex as a Mac has it; `CSR_ALLOW_UNRESTRICTED_FS` goes only once the image also carries the SIP flags (`SF_RESTRICTED`) macOS's files have (run `20261207-124923`; [current-issues.md](current-issues.md)) | 🔨 the container and the warm golden image are what every entry boots; the cryptexes, the seal and a builder that needs no hand-made tree are open (the capability table's row) |
| Desktop | the test account and automatic login (`tools/disk/gui-user.py`), hosted settings; the Dock and the wallpaper; Setup Assistant out of the way | ✅ the golden image carries them (`tools/disk/warm-golden.sh`); open: how long the login takes and the busy CPUs after it ([current-issues.md](current-issues.md)) |
| Network | `BeringiaNet`, `beringia0`, DHCP/DNS/NAT; `ssh` both ways; Screen Sharing from Windows; `beringia-net.sh` started by the boot | 🔨 (the capability table's row) |
| Several CPUs and stability | IPIs, per-CPU worlds, locking in the thread dump; NMI/#MC forwarding; the 30-minute stress run; every crash loop fixed or disabled with a reason | 🔨 several CPUs run (`8c2b82d`, 2026-11-30); a CPU stuck at the stop is recalled with an NMI (`0ee4198`); NMIs that sample a running CPU, #MC and the stress run not yet |
| Service, CLI and CI | a `beringia` CLI, a systemd service in WSL, CI, a test suite, a setup guide from zero, performance numbers measured as xnulinux does | 🔨 CI: `.github/workflows/build.yml` and `scripts/ci/` (`f4a7365`, 2026-12-02); `tools/beringia` gives a console and `beringia exec` (`fb4bd95`); the unit tests in `tests/tools/`; the service, the rest of the CLI and the setup guide not started |
| Host GPU and other hosts | the host GPU (`/dev/dxg` + Mesa dzn), bare-metal x86_64 Linux hosts | 🔨 the host GPU: stage 1's ring committed on 2026-12-02 (`be0bbd8`, `1346fdf`), and WindowServer presents through it (display acceptance run `20261206-025613`); bare-metal hosts not started |

The phase order follows what blocks what: the desktop first, then applications, which also need the system image's cryptex
content (WebKit, Safari's App cryptex), then several CPUs, because CPU rendering on one CPU is slow; the service, the CLI and CI last. Until 2026-12-12 the
phases were numbered P0 to P8 in the table's order, and documents from before use the numbers. This is the
historical build order; the current, user-facing order is the Next steps section below. A phase ends when its check
is observed and recorded in a run directory, and its work is reviewed by someone (or an agent) who did not write it
before it is pushed.

## Next steps: what a user feels first

This section merges the 2026-12-03 rewrite made in the Windows checkout (kept in git:
`git show rescue/windows-20261206/wip:docs/plan.md`); the table is of 2026-12-07 and the cells that name a later day
were brought up to it. Work happens on `main` in `/home/solar/wt/gpu-main`
([ADR 0012](adr/0012-trees-branches-and-run-locations.md)). The order is by what a user notices first, then by what
makes the next capability cheaper. The baseline to compare against is [baseline.md](baseline.md); each open problem's
evidence is in [current-issues.md](current-issues.md).

| # | Capability a user feels | Check | State (2026-12-07, unless the cell names a later day) |
|---|---|---|---|
| 1 | A smooth desktop: 144 Hz, drag and scroll, input | presents > 0; at least 55 capture frames a second for 60 s on the way (`tests/gpu/route-c-e2e.py`, the capture-agent gate); then 144 new frames a second at 1920x1080 ([../ROADMAP.md](../ROADMAP.md#goal-144-hz)); input to pixels < 50 ms | 🔨 presents flow, and the capture averages 27 to 38 frames a second (display acceptance runs `20261209-115515`, `20261209-120701` and, on 2026-12-12, `20261212-124404`: 35.6 and 36.9); on 2026-12-06 it was 6.8 and 12.6 (`/home/solar/beringia-work/p1/evidence-20261206-025613/summary.txt:5`, `:10`) |
| 2 | Spotlight and desktop services do not crash | no mds crash loop with a Windows folder mounted; Spotlight up | 🔨 2026-12-12: with a Windows folder mounted over the network the e2e run `20261212-124954` passes `desktop-services-stable` and its crash reports are of three Control Center extensions alone, none of mds; it fails `no-crash-loops` on one of the three ([current-issues.md](current-issues.md)). A volume mounted after the boot, where mds crash-looped on the single-volume image (job `20261202-024912-apps-674187`), has not been tried on the container image; Spotlight itself not checked |
| 3 | Install and run real apps: Xcode, CLT, Homebrew, pkg, DMG | `xcodebuild`; `brew install`; a pkg and a DMG install | ⬜ depends on 2 |
| 4 | Sound | macOS's sound on Windows' speakers, clean | ✅ 2026-12-13 for output: e2e run `20261212-185010` `sound-plays`; the user listened on the customer entry (run `20261213-000911`): WSLg's PulseAudio crackled, the Windows player (`beringia-sound.exe`, WASAPI) played clean, 0 underruns; no microphone |
| 5 | Windows folders and Finder | Finder browses `/Volumes`; no mds loop | 🔨 2026-12-12: a Windows folder mounted over the network at `/Volumes/Desktop`, read 141.8 MB/s and write 193.0 MB/s (e2e run `20261212-124954`, `windows-share`). BeringiaFS, Windows folders without the network, is in git (`c561afe`, 2026-12-02); its speeds (85-92 MB/s in, 44-48 MB/s out) are from the 2026-12-03 rewrite, not re-checked. Finder not verified |
| 6 | Remote: `ssh` out, Screen Sharing | `ssh` from macOS; Windows connects | 🔨 `ssh` in works (e2e run `20261212-124954`); out and Screen Sharing not tried |
| 7 | Two instances at once (throughput for every test) | five boots, 4/4 CPUs each, no failed CPU start | ✅ for the boots and the CPUs: the job's log (`/home/solar/beringia-work/runq/logs/20261203-123212-tboot-fix-5boots-76667.log`, runs `20261203-123215` to `20261203-131923`) has `boot-0` and `boot-1` PASS 5 of 5, `cpus-0` and `cpus-1` 10 of 10, `cpus-disjoint` 5 of 5, and no `Failed to start CPU`. The full test passed only in boot 4 (run `20261203-130745`, `passed 21, failed 0`): boots 1, 2, 3 and 5 ended rc=1 on Chrome checks (`chrome-share-submenu` and others), and boot 1 also had `FAIL nothing-left ip_forward`. On the container image the two-instance test's Safari check fails and each 3.5 GiB guest is at critical memory pressure ([current-issues.md](current-issues.md)) |
| 8 | A service and a CLI, a 30-minute stress run, CI | the service restarts after a panic; 30 minutes with no panic or crash report; CI green | 🔨 CI since `f4a7365`, green not verified; `tools/beringia` (console, `beringia exec`) and the desktop entry `scripts/run/desktop.sh`; the stress script (`tests/stress/desktop-30min.sh`) has not completed a run yet; no service |

**Now (2026-12-12).** The three problem plans this section began with are closed or handed on: the hosted-CPU wedge
watch and the boot black screen are done ([the plan index](superpowers/plans/INDEX.md)), and the last step of the VAIL re-check went to
the display frame rate plan (its Task 12; the host still refuses `ShareWithHost`). The consolidation is done: one tree,
one branch.
**The open work and its order (the user, 2026-12-12).** The first four are done one after the other, in this order (the Launchpad, sound, the eight CPUs, the windows);
the rest follows in the order of the table, which is a proposal the user has not confirmed. The table is brought up to
date each time one of its tasks is finished; the evidence of each problem is in [current-issues.md](current-issues.md).

| Order | Task | State on 2026-12-12 | Where |
|---|---|---|---|
| 1 | The Launchpad (Apps) window goes away on a wheel scroll or a click | Fixed on 2026-12-12 (`866e12d`, run `20261212-194352`): the published XNU asked a privilege for AppKit's CA_CLIENT work interval that macOS's shipping kernel does not; hosted patch 0071 does as the shipping kernel, and the e2e test scrolls the Apps window | [current-issues.md](current-issues.md) |
| 2 | Sound | Done for output (runs `20261212-185010`, `20261213-000911`): a sound card plug-in in user space, the kext `BeringiaAudio` and host call 48, beringia-audiod, and since 2026-12-13 a player on Windows (WASAPI), because WSLg's sound path crackles. The customer entry starts the Windows player (run `20261213-005444`). Left: measuring the latency; a microphone (later) | [the sound plan](superpowers/plans/2026-12-12-sound.md) |
| 3 | Eight hosted CPUs start macOS no faster than four: find what holds them back, and tune | Eight is the default (`fe817cb`). Found so far: with eight the CPUs are not full before the login and all full for 10 s after it; and one start of the day's sixteen with eight CPUs failed because a CPU did not come up within XNU's 10 s (run `20261212-154017`). Kernel traces put the long waits on the critical path on WindowServer waiting for beringia-gpud: opening its GPU device (gone with a warm serving process, `37064cf`: in macOS the desktop usable 18.75 → 16.73 s, run `20261213-015815`) and the NVIDIA driver compiling its first pipelines (next, Task 5.10) | [the boot speed plan](superpowers/plans/2026-12-08-boot-speed.md), Task 5 |
| 4 | Every macOS window a Windows window, as WSLg shows Linux's | A plan; its phase 0 (what exists of the capture route on the real machine, and five design questions for the user) starts after 3 | [the seamless windows plan](superpowers/plans/2026-12-12-seamless-windows.md) |
| 5 | A start spends about 33 s on the disk before the kernel starts | ✅ 2026-12-13: 29 of the 33 s were the preflight reading the 40 GiB golden image for its digest at every start; now once per image (`fea88f3`). From `desktop.sh` to the desktop 17.4 and 17.8 s, from 46 to 52 (runs `20261213-020905`, `20261213-021034`) | the boot speed plan, Task 5.4 |
| 6 | Windows is short of memory while macOS runs | The disk now bypasses Linux's page cache (`878618c`) and WSL has 16 GB with 8 GiB for macOS; on the Windows side the VM still takes more than `memory=` says. One measurement, not explained yet | the boot speed plan, Task 5.5 |
| 7 | A run takes long to end: the shutdown hangs | Reported by the user on 2026-12-12; no stack of the hang yet | none yet |
| 8 | The customer entry refuses to start after a commit that changes only documentation | Fixed on 2026-12-13: an artifact is stale only when what it is built from changed; the commit is provenance | [current-issues.md](current-issues.md) |
| 9 | The display's frame rate | About 40 capture frames a second (run `20261212-144330`) where the capture route asks 55 and the goal is 144; the host shares no GPU objects with the guest (`vail_supported=0`). Tasks 5 to 11 and 13 of the plan are open | [the display frame rate plan](superpowers/plans/2026-12-09-display-frame-rate.md) |
| 10 | After the login every CPU is busy for about 20 s; what a page fault costs; the paths between CPUs | The items of section 8 of the boot record, open | the boot speed plan |
| 11 | The applications, one by one, on the current image | TextEdit's freeze, the share-menu icons, the welcome screen's lettering, mds with a volume mounted after the boot, Safari: all as recorded before 2026-12-04, not re-checked | [current-issues.md](current-issues.md) |
| 12 | The network: WSL's own new connections stall while macOS runs | Open | [current-issues.md](current-issues.md) |
| 13 | What a new user starts: one download, a window to configure and start | Phase 0: I3 has offline evidence only, I4 and I5 not started. Tasks 4, 6 and 8 have first code that never ran on the machine; Tasks 5 (preparing Windows) and 7 (the window, `Beringia.exe`) not started. The plan's text still names C# where the user chose Rust; the bundle the release workflow uploads has no runtime; no plan yet for a user's data that outlives a run | [the one-click launcher plan](superpowers/plans/2026-12-09-one-click-launcher.md) |
| 14 | The system image as a Mac has it, built by one Rust program from Apple's update alone | Phase 0 lacks the graft of the cryptexes (an NVRAM experiment with a kernel of its own), S5, and the table of deviations for the user to confirm; phases 1 to 5 not started | [the image builder plan](superpowers/plans/2026-12-12-image-builder.md) |
| 15 | Housekeeping | The push of `main`; the reports owed to the user; the deletions that wait for the user's word; the small low-level problems of [current-issues.md](current-issues.md) | |
| 16 | Later | `ssh` out of macOS and Screen Sharing; the 30-minute stress run; CI; the developer tools' test; two instances at once | rows 3 and 6 to 8 of the table above |

On hold by the user's decisions: SIP's file system protection (`csrActiveConfig` 0x6d), the debug boot arguments of the
customer entry, the license questions (with the user's lawyer), the code signing certificate (before a release).

The 2026-12-03 rewrite's "Now" listed the two-instance boot fix (recorded done in row 7), the display pipe's
transactions (T13; presents now flow, row 1, and what is left at boot is the black screen) and a merge of three trees
onto `4364d17` (replaced by the consolidation). Its long T13 reasoning is in the rescue branch above; the 2026-12-07
audit withdrew parts of it ([research/2026-12-06-problem-audit.md](research/2026-12-06-problem-audit.md)).

**The two tracks behind that order** (they touch disjoint files; the run queue serializes their boots).
- **A. Display and smoothness** (`kexts/BeringiaFramebuffer`, `gpu/`, `host/gpu.c`): the display frame rate plan (the
  waits on WindowServer's main thread, the readbacks nobody reads, the buffer hashing), then Chrome's GPU
  rasterization. One chain; do not measure Chrome's GPU path before the display path is settled.
- **B. Image and applications** (`tools/disk`, `scripts/run`, the image build): the container and the warm golden
  image are in; next the image builder, then mds, Spotlight and Finder with a volume mounted after the boot, then
  Xcode, CLT, Homebrew, pkg and DMG. One image build serves all of it; do not install Xcode on a throwaway image.

**Later, as slots free** (sound moved up: it is the second task of the table above).
- Remote: `ssh` out of macOS, Screen Sharing from Windows.
- The 30-minute stress run (`tests/stress/desktop-30min.sh`) after A and B settle; a stress run before them would be
  redone.
- CI in the background (it needs no machine): a green `build.yml`, then a self-hosted WSL end-to-end runner.
- The `beringia` CLI and the systemd service once the capabilities are stable.
- Then stage 4 (buffers in the XNU pages the daemon maps), binfmt_misc, and the linux-apfs-rw oops upstream report.

**Why this order.** Smoothness is the most visible gap and the remote Metal chain is the only path to it; the image's
Data volume is what makes Spotlight, Finder and app installs work at all; Xcode and sound are what make it a Mac
someone can work on; the service, the stress run and CI are what make those capabilities repeatable and keep them from
regressing. Tracks A and B are independent on disk, so two agents can run them; the run queue serializes the boots.

**Carried over from 2026-12-01** (details in [current-issues.md](current-issues.md)): the halt and NMI work (NMIs
that sample a stuck CPU, #MC); the host-call cost and the lazy timer (T15, in `4364d17`; next a cheaper switch,
IPIs without the host, a paravirtual ticket lock, T18); the icon caches (folded into T6/T22); WindowServer's sandbox
JIT (replaced by xnulinux's MAP_JIT patch). In git: the scroll wheel (`f37218f`), the console channel and
`beringia exec` (`fb4bd95`), BeringiaFS (`c561afe`); `ssh` in rests on run `20261201-103204`.

The desktop's end-to-end test is `tests/e2e/chrome-desktop.sh`, two instances at once `tests/e2e/two-instances.sh`,
the 30-minute desktop stress test `tests/stress/desktop-30min.sh` (not run to the end yet), and the developer tools
(row 3's Command Line Tools, git and Homebrew) `tests/e2e/developer-tools.sh` (not run yet).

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
| `amfi_get_out_of_my_way=1` and `CSR_ALLOW_UNRESTRICTED_FS` | a trust cache of our own for Beringia's binaries; an image built with the SIP flags (`SF_RESTRICTED`) macOS's files carry: the APFS container alone is not enough (run `20261207-124923`; [current-issues.md](current-issues.md)) |
| The OS cryptex's content merged into the System volume, a System volume without a seal, a source tree made by hand | the image builder ([the plan](superpowers/plans/2026-12-12-image-builder.md)): Apple's files in their native places, and every deviation that stays written down with its reason |
| Experiments driven by `scripts/run/experiment.sh` | the `beringia` CLI and service |

Gone since 2026-12-07: the Preboot-hide patch (the image has a real Preboot volume; the root-fix plan's Task 5) and the
hand-built single-volume image patched per run (the container and the warm golden image).

## Verification assets

- macOS 26.0 build 25A353 x86_64: the full OTA payload, its trust caches and the recovery image; fetched by
  `scripts/assets/` into `BERINGIA_ASSETS`, never committed.
- Kernel Debug Kit 25A353 (headers, symbols, Apple's kexts for the prelinked kernel).

## Risks

| Risk | Mitigation |
|---|---|
| A world-switch bug takes the WSL VM down | Self-test first; the watchdog keeps evidence; `wsl --shutdown --force` |
| CPU rendering is slow | several CPUs (now working); a persistent shader cache; WindowServer off Metal meanwhile |
| The host runs out of memory (WSL's page cache after copying 30 GB images) | `autoMemoryReclaim=dropCache` in `.wslconfig`; `experiment.sh` drops the cache; builds at `-j4`, never during a run |
| Apple kexts or daemons expect real Intel hardware (SMC, Bluetooth, sensors) | Minimal stand-ins (BeringiaSMC) or disabling the daemon with a reason |
| Upstream LLVM vs Apple clang differences (kalloc_type, iig) | Documented compat patches; a clang plugin if zone behaviour diverges |
