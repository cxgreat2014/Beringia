<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Plan

Where Beringia is going and in what order. The architecture is in [architecture.md](architecture.md); milestones and
their exit criteria are in [../ROADMAP.md](../ROADMAP.md); open problems are in [current-issues.md](current-issues.md).
A run id that is not in the runs directory is listed, with where it is, in [runs-archived.txt](runs-archived.txt);
most such runs are archived whole in `$BERINGIA_ARCHIVE/runs/<id>/`. Those from before 2026-12-04 were found on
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
| Desktop | automatic login, Dock and Finder, the desktop in a screenshot; five boots in a row | ✅ 2026-12-12: five boots in a row reached the desktop with no panic (runs `20261212-122620`, `20261212-122929`, `20261212-123253`, `20261212-123738`, `20261212-124054`; the usable desktop at 22 to 26 s of the timeline), and the e2e test passes `desktop-drawn` and `dock-icons` (run `20261212-124954`). Each is a whole boot of the golden image, which has logged in once when it was built (`beringia image warm`) |
| Network | DHCP, DNS, HTTPS from macOS; `ssh` into macOS | 🔨 2026-12-12 (e2e run `20261212-124954`): a DHCP lease, `ssh` into macOS with a key and password logins refused, Safari loading an HTTPS page, a Windows folder mounted over the network both ways. Open: WSL's own new connections stall while macOS runs ([current-issues.md](current-issues.md)) |
| Applications | Safari and Chrome load a page (screenshot compare) | 🔨 2026-12-12 (e2e run `20261212-124954`): Chrome loads the requested page and takes typing, menus and scrolling; Safari loads a page and runs its script; Notes, Calculator, TextEdit and System Settings open their windows. Xcode, CLT, Homebrew and pkg/DMG installs not started (`tests/e2e/developer-tools.sh` has not run) |
| System image | built by one script from the user's inputs; whole OS cryptex; no crash loops | 🔨 `beringia setup` builds it from Apple's update alone: `beringia image build` writes the four-volume APFS container in the native layout (the System volume from the update's archive through `beringia image extract`, the cryptexes on Preboot restored by macOS's own RawImagePatch; [ADR 0016](adr/0016-macos-26-5-1.md)) and `beringia image warm` the image every entry boots ([the warm golden plan](superpowers/plans/2026-12-08-warm-golden.md)); the old container builder is removed (migration step 6). Not yet as a Mac has it: the System volume has no seal ([the image builder plan](superpowers/plans/2026-12-12-image-builder.md)). One crash loop is open: three Control Center extensions in some boots ([current-issues.md](current-issues.md)) |
| CPUs | 2-4 hosted CPUs; 10 min without RCU stall or soft lockup | ✅ 2 and 4 CPUs boot to the desktop; a 10-minute 4-CPU soak was clean (run `20261130-101342`); the baseline runs on 4. Open: a hosted CPU wedged during run `20261206-145440` ([current-issues.md](current-issues.md)) |
| Stability | a 30-minute stress run (Safari, Notes, Calculator, TextEdit, System Settings, Spotlight, a disk walk) with no panic and no crash report | ⬜ the stress script is `tests/stress/desktop-30min.sh` ([tests/README.md](../tests/README.md#stress-30-minutes-on-the-desktop)); no run has completed it yet. Its default lists leave out Safari and Notes (tests/README.md says why); for this row add them with `BERINGIA_STRESS_MORE` |
| Service | a `beringia` CLI; a systemd service that restarts after a panic and keeps each run's logs | 🔨 2026-12-15: the `beringia` CLI is in Rust (migration step 5: `start`, `stop`, `desktop`, `setup`, `image`, `exec`, `net`, `debug`; the Python CLI is gone) and on Windows the control panel `beringia-ui.exe` and the watchdog `beringiad.exe` ([control-panel.md](control-panel.md); the panel's real-machine check in run `20261214-151351`). No systemd service in WSL; the watchdog on Windows ends an expired run and restarts WSL through `beringia.exe wsl restart` |
| CI and tests | modules and tools built in CI, SPDX checked; tests with expected results | 🔨 `.github/workflows/build.yml` since `f4a7365` (2026-12-02), whether it has run green is not verified; the workspace's `cargo test` (the scripts' and sources' checks in `xtask/tests/` and `crates/cli/tests/`) and the e2e test `tests/e2e/chrome-desktop.sh` are in the tree |
| Hardware GPU | the host's GPU through a DRM bridge (on WSL: `/dev/dxg`) | 🔨 the remote Metal device on Mesa's dozen over `/dev/dxg`: stage 1's ring committed on 2026-12-02 (`be0bbd8`, `1346fdf`); WindowServer uses it in the GPU runs (row Metal) |

## Phases

| Phase | What | State |
|---|---|---|
| Experiment discipline | one run at a time, per-run logs, review before push | ✅ |
| Display | the VRAM-mapped path that WindowServer composites into (`beringia_pci=1 beringia_accel=0`), and a CPU Metal device (`gpu/cpu-metal`, `beringia_metal=1`) | ✅ (WindowServer on Metal came through the remote device instead: the host GPU phase) |
| Input | `BeringiaInput`, `/dev/beringia-input`, `beringia input`, `beringia-viewer`; the scroll wheel | ✅ |
| System image | `tools/disk/` builds it from the OTA; a real APFS container (System, Data, Preboot, VM); the OS cryptex as a Mac has it; `CSR_ALLOW_UNRESTRICTED_FS` goes only once the image also carries the SIP flags (`SF_RESTRICTED`) macOS's files have (run `20261207-124923`; [current-issues.md](current-issues.md)) | 🔨 the container and the warm golden image are what every entry boots; the cryptexes, the seal and a builder that needs no hand-made tree are open (the capability table's row) |
| Desktop | the test account and automatic login (`beringia image patch gui-user`), hosted settings; the Dock and the wallpaper; Setup Assistant out of the way | ✅ the warmed golden image carries them (`beringia image warm`, the ready-made account); a new install has no account and the user makes it in macOS's own Setup Assistant at the first start ([ADR 0018](adr/0018-the-user-sets-macos-up.md), runs `20261217-162339`, `20261217-163705`); open: how long the login takes and the busy CPUs after it ([current-issues.md](current-issues.md)) |
| Network | `BeringiaNet`, `beringia0`, DHCP/DNS/NAT; `ssh` into macOS; `beringia net` started by the boot | 🔨 (the capability table's row) |
| Several CPUs and stability | IPIs, per-CPU worlds, locking in the thread dump; NMI/#MC forwarding; the 30-minute stress run; every crash loop fixed or disabled with a reason | 🔨 several CPUs run (`8c2b82d`, 2026-11-30); a CPU stuck at the stop is recalled with an NMI (`0ee4198`); NMIs that sample a running CPU, #MC and the stress run not yet |
| Service, CLI and CI | a `beringia` CLI, a systemd service in WSL, CI, a test suite, a setup guide from zero, performance numbers measured as xnulinux does | 🔨 CI: `.github/workflows/build.yml` and `scripts/ci/` (`f4a7365`, 2026-12-02); the `beringia` CLI in Rust (migration step 5) and the control panel (the Service row); the workspace's `cargo test` (the scripts' and sources' checks in `xtask/tests/` and `crates/cli/tests/`); the systemd service and a setup guide from zero not started |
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
were brought up to it. Work happens on `main` in `~/wt/gpu-main`
([ADR 0012](adr/0012-trees-branches-and-run-locations.md)). The order is by what a user notices first, then by what
makes the next capability cheaper. The baseline to compare against is [baseline.md](baseline.md); each open problem's
evidence is in [current-issues.md](current-issues.md).

| # | Capability a user feels | Check | State (2026-12-07, unless the cell names a later day) |
|---|---|---|---|
| 1 | A smooth desktop: 144 Hz, drag and scroll, input | presents > 0; at least 55 capture frames a second for 60 s on the way (`cargo xtask route-c-e2e --real`, the capture-agent gate); then 144 new frames a second at 1920x1080 ([../ROADMAP.md](../ROADMAP.md#goal-144-hz)); input to pixels < 50 ms | 🔨 presents flow, and the capture averages 27 to 38 frames a second (display acceptance runs `20261209-115515`, `20261209-120701` and, on 2026-12-12, `20261212-124404`: 35.6 and 36.9); on 2026-12-06 it was 6.8 and 12.6 (`$BERINGIA_WORK/p1/evidence-20261206-025613/summary.txt:5`, `:10`) |
| 2 | Spotlight and desktop services do not crash | no mds crash loop with a Windows folder mounted; Spotlight up | 🔨 2026-12-12: with a Windows folder mounted over the network the e2e run `20261212-124954` passes `desktop-services-stable` and its crash reports are of three Control Center extensions alone, none of mds; it fails `no-crash-loops` on one of the three ([current-issues.md](current-issues.md)). A volume mounted after the boot, where mds crash-looped on the single-volume image (job `20261202-024912-apps-674187`), has not been tried on the container image; Spotlight itself not checked |
| 3 | Install and run real apps: Xcode, CLT, Homebrew, pkg, DMG | `xcodebuild`; `brew install`; a pkg and a DMG install | ⬜ depends on 2 |
| 4 | Sound | macOS's sound on Windows' speakers, clean | ✅ 2026-12-13 for output: e2e run `20261212-185010` `sound-plays`; the user listened on the customer entry (run `20261213-000911`): WSLg's PulseAudio crackled, the Windows player (`beringia-sound.exe`, WASAPI) played clean, 0 underruns; no microphone |
| 5 | Windows folders and Finder | Finder browses `/Volumes`; no mds loop | 🔨 2026-12-12: a Windows folder mounted over the network at `/Volumes/Desktop`, read 141.8 MB/s and write 193.0 MB/s (e2e run `20261212-124954`, `windows-share`). BeringiaFS, Windows folders without the network, is in git (`c561afe`, 2026-12-02); its speeds (85-92 MB/s in, 44-48 MB/s out) are from the 2026-12-03 rewrite, not re-checked. Finder not verified |
| 7 | Two instances at once (throughput for every test); not needed any more (the user, 2026-12-15), no longer tested | five boots, 4/4 CPUs each, no failed CPU start | ✅ for the boots and the CPUs: the job's log (`$BERINGIA_WORK/runq/logs/20261203-123212-tboot-fix-5boots-76667.log`, runs `20261203-123215` to `20261203-131923`) has `boot-0` and `boot-1` PASS 5 of 5, `cpus-0` and `cpus-1` 10 of 10, `cpus-disjoint` 5 of 5, and no `Failed to start CPU`. The full test passed only in boot 4 (run `20261203-130745`, `passed 21, failed 0`): boots 1, 2, 3 and 5 ended rc=1 on Chrome checks (`chrome-share-submenu` and others), and boot 1 also had `FAIL nothing-left ip_forward`. On the container image the two-instance test's Safari check fails and each 3.5 GiB guest is at critical memory pressure ([current-issues.md](current-issues.md)) |
| 8 | A service and a CLI, a 30-minute stress run, CI | the service restarts after a panic; 30 minutes with no panic or crash report; CI green | 🔨 CI since `f4a7365`, green not verified; the `beringia` CLI and the control panel (the capability table's Service row); the stress script (`tests/stress/desktop-30min.sh`) has not completed a run yet; no service |

**Now (2026-12-15).** macOS 26.5.1 (25F80) is the system every entry boots ([ADR 0016](adr/0016-macos-26-5-1.md)),
to a usable desktop in about 18 s (run `20261214-093724`). The control panel is in (row B11; its look measured against the design,
`8ea9afb`) and the borderless windows too (row A5-A8, the user's try's faults fixed and checked). The Rust migration has steps 1 to 6 on `main` (row R). Found on
the way and open: a shutdown that stalls in the kernel now and then (row A4b). The user's order (2026-12-15): the windows-only mode, migration steps 7 to 9,
the rest of A (the logout panic, the slow borderless drag, WSL's hv_sock restart and the console channel's reset joined
it), then B, C and D below.

**Now (2026-12-12).** The three problem plans this section began with are closed or handed on: the hosted-CPU wedge
watch and the boot black screen are done ([the plan index](superpowers/plans/INDEX.md)), and the last step of the VAIL re-check went to
the display frame rate plan (its Task 12; the host still refuses `ShareWithHost`). The consolidation is done: one tree,
one branch.
**The open work and its order (the user, 2026-12-13).** In four parts: A first (items 1-10), then B (the
launcher, the image builder, the graft of the cryptexes), then C (sound's latency and the microphone; `ssh` out and
Screen Sharing left the work, the user, 2026-12-13), then D, in this order. Each item, its steps and its state: [the work order](superpowers/plans/2026-12-13-work-order.md).
The same day the user put one thing before all of it: the whole project in Rust first, new features after
([ADR 0015](adr/0015-rust-first-layout.md), row R).
The table is brought up to date each time one of its tasks is finished; the evidence of each problem is in
[current-issues.md](current-issues.md). Done before this order: the Launchpad (`3f2b985`), sound's output (a player on
Windows), eight CPUs faster than four (`90f9731`, `22c5648`), the 33 s before a start (`3509b73`), the customer entry
after a commit of documentation (`c3e47a8`), the Control Center extensions (the golden image of `10e7ef0`).

| Order | Task | State on 2026-12-15 (unless a cell names another day) | Where |
|---|---|---|---|
| R | The whole project in Rust where nothing requires another language ([ADR 0015](adr/0015-rust-first-layout.md)): nine steps, then the borderless windows | Step 1 done (the repository's layout, `beringia-core`, `beringia-abi`, `xtask`; `b92af15`, e2e 26/26 in run `20261213-071506`); step 2 done (`beringia-gpud` in Rust, xnulinux's protocol code kept as C; `7d7fe9d`, e2e 26/26 in run `20261213-140542`, display acceptance at or above the C daemon's rates in run `20261213-141835`); step 3 done (the desktop in a Windows window, `beringia-windows.exe`, and `beringia-relay` in Rust; the WSLg viewer and the C/C++ relay and presenter retired; `8498c51`, e2e 26/26 in run `20261213-193310`, display acceptance in run `20261213-203838`: window 42.0 new frames/s, the input through the window to macOS); step 4 done (`beringia-audiod`, `beringia-fsd` in Rust; `f340b16`, e2e 27/27 in run `20261214-161455`, display acceptance in run `20261214-160759`: input and sound pass, window 36.0 new frames/s, below step 3, cause unverified); step 5 done (the entries in Rust: `beringia start`, `stop`, `desktop`, `demo`, `experiment`, `setup`, the watchdog `beringiad.exe` and `beringia.exe wsl restart`; `336fd06`, `91b06c4`; e2e 26/26 in run `20261214-192133`, `beringia start` in run `20261214-194125`, display acceptance in run `20261214-193511`: input and sound pass, window 38.0); step 6 (the image tools, the kernel's and the kernel collection's build, the toolchain's setup in Rust; `54a9be1`, `255d24c`, `8153a28`, `e77fab4`, `2c86576`); the Rust builder's container and the old builder's are the same against Apple's manifest (`beringia image audit`, evidence `rust-step6-final-202612150304`); done: verification job runq `20261215-041013` (evidence `rust-step6-final-202612150410`): the Rust builder's container and the old builder's the same against Apple's manifest (`beringia image audit`); the warm-up's three boots; e2e 27/27 in run `20261215-043408`; display acceptance in run `20261215-044808` (window 38.0, probes 35.6 and 36.8); `beringia start` in run `20261215-045733` (the first try, run `20261215-045431`, ended on the hosted-CPU start timeout of [current issues](current-issues.md)); the golden it warmed is the live one since 2026-12-15; two earlier tries stopped on problems older than step 6 (the shutdown stall of row A4b; linux-apfs-rw's allocation failure, fixed by moving to upstream `756ccb7`, see [setup/wsl2.md](setup/wsl2.md)) | [migration plan](superpowers/plans/2026-12-13-rust-migration.md) |
| A1 | Merged job: the e2e after the boot-speed work; real applications' windows on the GPU path; AX on TextEdit | Done: e2e 26/26 on the rebuilt golden image; real windows reach WindowServer as IOSurfaces | the work order |
| A2 | The golden image rebuilt without the audit's rows 1-4 and 10 (`f840f0f`) | Done | [image audit](research/2026-12-12-image-audit.md) |
| A3 | Windows is short of memory while macOS runs | Open: 12 GB held while idle, likely the touched 8 GiB carve (未核实); the user (2026-12-15): find out first, in the next boot that must happen anyway | [current-issues.md](current-issues.md) |
| A4 | A run takes long to end: the shutdown hangs | Done: the network went down before macOS stopped; now stop first (`a9d4a27`), 7 s | |
| A4b | A shutdown that stalls in the kernel now and then (found 2026-12-15) | Open: 4 of 36 shutdowns of 2026-12-14/15 stopped before `syncing disks`, three in IOFramebuffer's handling of the paging-off message; who holds the gate it waits for is not known | [current-issues.md](current-issues.md) |
| A5-A8 | Every macOS window a Windows window | Phase 0 done ([research](research/2026-12-13-seamless-windows-phase0.md)); the borderless mode done (`display.mode borderless`: windows dragged out of the desktop window are Windows windows; `tests/acceptance/seamless.sh` 8/8 in the run of runq `20261215-011253`, display 2 at 119 frames/s); the windows-only mode done the user's option A way ([plan](superpowers/plans/2026-12-15-windows-only-mode.md): display 1 main and hidden, every window carried to display 2, display 1's menus windows of their own, the Dock not shown in this first version; runq `20261215-081418`: `seamless.sh` windows-only all PASS, display 2 at 104.6 frames/s; 独立窗口 in the panel); A8: Accessibility allowed in the image by path, not MDM ([plan](superpowers/plans/2026-12-13-borderless-windows.md)). The user's own try (run `20261215-023247`) found three faults: a quick drag of a Finder window out of the desktop window was not carried, a shutdown from inside macOS left the window open, and the drag felt slow with trails; the first two are fixed (`40e6615a`, `15857c95`) and checked on main (runq `20261215-051228`: carry-finder and shutdown PASS, display 2 at 115.3 frames/s, display 1 at 59.8); the slow drag is open ([current issues](current-issues.md)) | the work order |
| A9 | The applications, one by one, on the new golden image | TextEdit, the share menu, the welcome screen, mds (recorded on the single-volume image, gone since), Safari: as recorded before 2026-12-04; re-checked in the next boot that must happen anyway | [current-issues.md](current-issues.md) |
| A10 | Push | Done: GitHub main at `a30e95e` (2026-12-15), pushed after every landing | |
| B11 | The one-click launcher in Rust; a release with a runtime | The control panel took the launcher's place (`beringia-ui.exe`, [control-panel.md](control-panel.md)): power, the live picture and figures, the disk as a VHDX with grow, compact and snapshots, settings that take effect, macOS's and Beringia's updates; accepted on the machine 2026-12-14 (runs `20261214-101435`, `20261214-101536`, `20261214-151351`); 2026-12-15 its look against the design (glass `00739f4`, layout `8ea9afb`) and "找不到 beringia" apart from WSL being down (`7bb6e44`). Left: installing on a machine that has no system yet, a macOS update over the user's data, the release pipeline | [launcher plan](superpowers/plans/2026-12-09-one-click-launcher.md) |
| B12-B13 | The image builder's phase 0; the graft of the cryptexes | The graft done with macOS 26.5.1 (ADR 0016, run `20261214-044823`), the NVRAM bank with it; left: S5's full list of Preboot's files, and the user's word on the deviations ([image-deviations.md](image-deviations.md), 2026-12-15) | [image builder plan](superpowers/plans/2026-12-12-image-builder.md) |
| C14-C15 | Sound's latency; the microphone | Output done | [sound plan](superpowers/plans/2026-12-12-sound.md) |
| D17-D24 | (The name table: dropped by the user 2026-12-15; the cryptex report: answered by B12-B13; the deletions: done 2026-12-15, [cleanup record](research/2026-12-07-cleanup-record.md)); the frame rate (27 to 38 a second, goal 144; the desktop window 36.0 in run `20261214-160759`); WSL's own connections; the rest of boot speed; small low-level problems; later items | Open | the work order |

On hold by the user's decisions: SIP's file system protection (`csrActiveConfig` 0x6d), the debug boot arguments of the
customer entry, the license questions (with the user's lawyer), the code signing certificate (before a release).

The 2026-12-03 rewrite's "Now" listed the two-instance boot fix (recorded done in row 7), the display pipe's
transactions (T13; presents now flow, row 1, and what is left at boot is the black screen) and a merge of three trees
onto `4364d17` (replaced by the consolidation). Its long T13 reasoning is in the rescue branch above; the 2026-12-07
audit withdrew parts of it ([research/2026-12-06-problem-audit.md](research/2026-12-06-problem-audit.md)).

**The two tracks behind that order** (they touch disjoint files; the run queue serializes their boots).
- **A. Display and smoothness** (`native/macos/kexts/BeringiaFramebuffer`, `gpu/`, `native/linux/host/gpu.c`): the display frame rate plan (the
  waits on WindowServer's main thread, the readbacks nobody reads, the buffer hashing), then Chrome's GPU
  rasterization. One chain; do not measure Chrome's GPU path before the display path is settled.
- **B. Image and applications** (`crates/image`, `crates/cli`, the image build): the container and the warm golden
  image are in; next the image builder, then mds, Spotlight and Finder with a volume mounted after the boot, then
  Xcode, CLT, Homebrew, pkg and DMG. One image build serves all of it; do not install Xcode on a throwaway image.

**Later, as slots free** (sound moved up: it is the second task of the table above).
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
| Experiments driven by `beringia experiment` | the `beringia` CLI and service |

Gone since 2026-12-07: the Preboot-hide patch (the image has a real Preboot volume; the root-fix plan's Task 5) and the
hand-built single-volume image patched per run (the container and the warm golden image).

## Verification assets

- macOS 26.5.1 build 25F80 x86_64 (since 2026-12-14, [ADR 0016](adr/0016-macos-26-5-1.md)): fetched by `beringia setup`
  from the package `crates/app/src/manifest.rs` names into `BERINGIA_ASSETS`, never committed. 26.0 (25A353), the
  build before it, is archived on E: (`assets-25A353`, with its SHA256SUMS).
- Kernel Debug Kit 25F80 (headers, symbols, Apple's kexts for the prelinked kernel).

## Risks

| Risk | Mitigation |
|---|---|
| A world-switch bug takes the WSL VM down | Self-test first; the watchdog keeps evidence; `wsl --shutdown --force` |
| CPU rendering is slow | several CPUs (now working); a persistent shader cache; WindowServer off Metal meanwhile |
| The host runs out of memory (WSL's page cache after copying 30 GB images) | `autoMemoryReclaim=dropCache` in `.wslconfig`; `beringia experiment` drops the cache; builds at `-j4`, never during a run (nor while the user has an instance up: run `20261215-023247`). linux-apfs-rw before upstream `0318712` asked for its block buffers without reclaim and failed under page-cache pressure (an image build's EIO, 2026-12-15): use `756ccb7` or later ([setup/wsl2.md](setup/wsl2.md)) |
| Apple kexts or daemons expect real Intel hardware (SMC, Bluetooth, sensors) | Minimal stand-ins (BeringiaSMC) or disabling the daemon with a reason |
| Upstream LLVM vs Apple clang differences (kalloc_type, iig) | Documented compat patches; a clang plugin if zone behaviour diverges |
