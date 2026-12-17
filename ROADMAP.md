# Roadmap

Beringia is built in public. Each milestone has an **exit criterion that can be checked** (a log line, a test, a
screenshot), and nothing is marked done without it. Status legend: ✅ done · 🔨 in progress · ⏳ next · ⬜ not started.
A run id that is not in the runs directory is listed, with where it is, in [docs/runs-archived.txt](docs/runs-archived.txt);
most such runs are archived whole in `$BERINGIA_ARCHIVE/runs/<id>/`. Those from before 2026-12-04 were found on
D: on 2026-12-07; what rests on them (screenshots, e2e results, console) is as recorded then and was not re-checked.

| | Milestone | Exit criterion | Status |
|---|---|---|---|
| M0 | Reproducible XNU build on Linux | `beringia xnu build` (until 2026-12-15 `scripts/xnu/build.sh`) produces `kernel.development` (x86_64; `xnu-12377.121.6` since 2026-12-14, [ADR 0016](docs/adr/0016-macos-26-5-1.md); `xnu-12377.1.9` before) from a pristine tag + `patches/xnu/series` | ✅ |
| M1 | Host foundation | Carve-outs claimed; world-switch self-test: enter a test world (own CR3/GDT/IDT/TSS), take and forward a Linux timer interrupt, return, 10⁶ round trips without a Linux warning | ✅ |
| M2 | XNU early boot | `vstart` → `i386_init` → `kernel_bootstrap_thread`; XNU's console and panics reach the host log | ✅ |
| M3 | Time, idle, CPUs | Scheduler runs with a host timer; idle sleeps in Linux; 1 then N hosted CPUs with IPIs; no RCU stall / soft lockup over 10 min | ✅ (1, 2 and 4 hosted CPUs boot to the desktop, 2.7x sooner on 4; a 10-minute 4-CPU soak with no RCU stall or soft lockup, run `20261130-101342`. NMIs are forwarded: one that arrives while XNU runs goes to Linux's handler as vector 2 unless it is the host's own recall NMI at the stop (`native/linux/loader/hostcalls.c:92-100`, the hand-over at `native/linux/loader/hostcalls.c:119`; `0ee4198`). Open, tracked in current-issues: a CPU that wedges while a run goes (since `2b69177` a watch reports it, with no diagnostic NMI yet), and the thread dump refuses more than one CPU) |
| M4 | Platform & kernel collection | `BeringiaPlatform`/`BeringiaCPU` kexts; KC built on Linux from Beringia's kernel + 25A353 Apple kexts; IOKit reaches "waiting for root device" | 🔨 (the platform expert is linked into the kernel, and a legacy prelinked kernel is built on Linux by `beringia kc full` (63 kexts of 25F80's KDK and Beringia's; `scripts/kc/build-full.sh` until 2026-12-15); IOKit runs far past "waiting for root device", to the desktop. `BeringiaCPU` objects are made by the platform expert, also in the kernel. Open: a true `MH_FILESET` boot KC — not needed so far) |
| M5 | First macOS 26 userspace | `BeringiaDisk` + 25A353 recovery ramdisk as root; `launchd` (PID 1) starts and runs a shell | 🔨 (the full system (not the recovery ramdisk) boots from BeringiaDisk and launchd (PID 1) runs ~200 processes; shell scripts run as launchd jobs, but no interactive console shell — deferred to M6) |
| M6 | Full macOS 26 system | System volume built from the 25A353 OTA payload; multi-user boot; console login; network (`BeringiaNet`), `ssh` into macOS | 🔨 (network done: DHCP, DNS, HTTPS to the internet, run `20261129-185216`; a local user logs in, run `20261129-185759`; since 2026-12-14 the image is built from Apple's 26.5.1 (25F80) update by `beringia image build`, the System volume in the native layout and the cryptexes on Preboot ([docs/plan.md](docs/plan.md), the System image row), not yet sealed; `ssh` into macOS with a key, run `20261201-103204`) |
| M7 | Display & input | Framebuffer + input kexts; WindowServer and loginwindow on the CPU renderer; screenshot from the host | ✅ (the desktop: Finder's menu bar, Spotlight, Control Center, clock, run `20261129-201117`; keyboard and pointer from Linux; a CPU Metal device for applications; the desktop and the Dock's icons are drawn in the baseline run `20261207-012709`, `desktop-drawn` and `dock-icons` in its `e2e/result.txt`) |
| M8 | Productization | One `beringia` CLI (build, disk, boot, console); CI for modules + XNU; test suite; docs for non-WSL hosts | 🔨 (CI since 2026-12-02: `.github/workflows/build.yml` from `f4a7365`, macOS cross builds, the modules against the WSL2 kernel, sanitized user-space tests; whether it has run green is not verified. The `beringia` CLI in Rust builds, makes the image and boots (`start`, `stop`, `desktop`, `setup`, `image`, `kc`, `xnu`; migration steps 5 and 6); on Windows the control panel `beringia-ui.exe` and the watchdog `beringiad.exe` ([docs/control-panel.md](docs/control-panel.md)). No systemd service) |

## Now (2026-12-15)

Work happens on `main` ([ADR 0012](docs/adr/0012-trees-branches-and-run-locations.md)), in the order the user set on
2026-12-13 ([the work order](docs/superpowers/plans/2026-12-13-work-order.md)); every open problem with its evidence is
in [docs/current-issues.md](docs/current-issues.md), each task's state in [docs/plan.md](docs/plan.md).

- **What works**, with the run or page that shows each line: [README.md](README.md#what-works-today). In short:
  macOS 26.5.1 (25F80) on XNU `12377.121.6` ([ADR 0016](docs/adr/0016-macos-26-5-1.md)), a usable desktop about
  18 s after the start, the control panel and the desktop as Windows windows, with sound.
- **The Rust migration** ([ADR 0015](docs/adr/0015-rust-first-layout.md),
  [plan](docs/superpowers/plans/2026-12-13-rust-migration.md)): steps 1 to 6 done (the layout, `beringia-gpud`, the
  Windows side, the daemons, the entries, the image and the kernel's and the kernel collection's build); step 9 under
  way (2026-12-16: the docs' evidence check and the run archiver in `crates/runs`, the offline analysers in
  `crates/perf`; step 9b's evidence checkers in `crates/checks` and
  debug tools as `beringia debug`, the input injector as `beringia input` and the viewer as `beringia-viewer`, tests/tools' Python tests as Rust tests); steps 7 and 8 not started.
  debug tools as `beringia debug`, the input injector as `beringia input`, tests/tools' Python tests as Rust tests, Route C's runner as `cargo xtask route-c-e2e`; only `tools/build/gen_ioaf2_aux.py` is still Python; the artifact registry and the gate
  preflight in `crates/artifacts`, checked in three boots on the user's PC on 2026-12-16); steps 7 and 8 not started.
- **Open, on the user's path:** a shutdown that stalls in the kernel now and then (4 of 36); the frame rate (27-38 a
  second, goal 144, below); the slow drag with trails in the user's try of the borderless mode (its two other faults fixed and checked); a logout that panics XNU; a gpud crash in dzn while the VM's
  memory doubled, and a window that never saw the relay's surface (both 2026-12-15, [current issues](docs/current-issues.md)).
  A PC without a discrete GPU: nothing switches to the software display path by itself, that path shows no window
  through `beringia desktop`, and integrated GPUs are untested (work order, item 14).
  The windows-only mode is done (runq `20261215-081418`). The order (the user, 2026-12-16,
  [work order](docs/superpowers/plans/2026-12-13-work-order.md)): migration step 9 and the
  [no-Python install](docs/superpowers/plans/2026-12-15-no-python-install.md) (done 2026-12-17: a fresh install from
  the 0.1.0 package runs no Python at all), boot checks driven on the user's machine (no CI runner), the problems that would hurt first users (the shutdown stall, the logout panic, the gpud crash), then B
  (installing on a new machine, the first release), migration steps 7 and 8, the frame rate, C (sound's latency, the
  microphone), D (the rest).

### Goal: 144 Hz

The monitor here runs at 144 Hz. The goal is the macOS desktop at 1920x1080 shown on Windows at that rate: macOS
making a new frame every 6.944 ms and each one presented
([docs/research/2026-12-04-high-refresh.md](docs/research/2026-12-04-high-refresh.md)). Measured so far:

| Part | Measured | Evidence |
|---|---|---|
| macOS's frames: the display acceptance test's capture of one window, WindowServer on the remote Metal device, 1280x800 | 26.8 frames a second (phase A) and 36.8 (phase B); 34.3 and 37.8 in the next run; Route C's gate asks at least 55. On 2026-12-06: 6.8 and 12.6 | runs `20261209-115515` and `20261209-120701`: `summary.txt:9` and `:14` in `$BERINGIA_WORK/acceptance/display-<id>/`; `xtask/src/route_c_e2e.rs:477`; run `20261206-025613` |
| What a frame waits for in the guest | Of 1,909 samples of WindowServer's main thread: 742 in CoreDisplay's two waits a frame (the host finishing the frame, the scanout's readback), 464 in the window capture the display acceptance test itself runs, 188 hashing buffers at commit | run `20261209-115515`: `windowserver-sample.txt`; [docs/research/2026-12-09-display-frame-rate.md](docs/research/2026-12-09-display-frame-rate.md), section 6 |
| The first true-GPU baseline, 1280x800 | 4.949 display updates a second over 454 s; the daemon's readback 7.291 ms on average | run `20261204-214144`: `trial/frame-budget.md` |
| The Windows side alone: the VAIL relay and a D3D11 presenter, synthetic frames, no guest | 17,263 new frames uploaded in 120 s (143.86 a second), 143.98 presents a second | `build144-b4/vail/present-20261205-003/present.log` (since 2026-12-15 in `$BERINGIA_ARCHIVE/evidence/build144-20261215.tar`) |

So the Windows side carries 144 frames a second and macOS makes 27-38 of them at 1280x800. Three causes were fixed on
2026-12-09 (dzn's upload buffers, the display readback inside the daemon's serving loop, several remote textures for
one IOSurface); what is left is the guest waiting for the host twice a frame, and pixels and buffers copied between
the two sides. The plan: [display frame rate](docs/superpowers/plans/2026-12-09-display-frame-rate.md). Whether the
host can share GPU objects is still not known: [the VAIL re-check](docs/research/2026-12-06-vail-recheck.md).

## History

What was done, milestone by milestone and day by day: [docs/history.md](docs/history.md).

## Known open questions

Tracked as issues once the repository is public; listed here so they are not forgotten.

- **kalloc_type on upstream LLVM.** Apple's `__builtin_xnu_type_summary` does not exist in upstream LLVM; the build
  patch currently classifies every type as data. That changes zone segregation and may matter for zone-check panics.
  A faithful replacement (a clang plugin or a pass computing the summary) may be needed.
- **iig output.** DriverKit interface code is pre-generated for a later XNU and adapted by `beringia xnu prepare`
  (`crates/cli/src/install/xnu.rs`; `tools/build/iig_fixup.py` until 2026-12-15).
- **Hyper-V specifics.** TSC frequency, x2APIC, synthetic timers and MSRs that Hyper-V refuses (#GP) on paths XNU
  takes at boot (power management, MCA, microcode).
- **Code signing.** The desktop runs with `amfi_get_out_of_my_way=1` (platform processes load the ad-hoc-signed CPU
  Metal plugin only with library validation off, as on xnulinux) and `CSR_ALLOW_UNRESTRICTED_FS`. Keeping AMFI on
  would need our own trust cache for Beringia's binaries.
- **Sandbox and JIT.** WindowServer's sandbox denies run-time code generation, which the CPU Metal device needs, and
  stays as macOS ships it: WindowServer gets Metal from the remote device (`beringia_metal=2`, ADR 0008), which
  compiles no shaders in the process (display acceptance run `20261207-155131`: WindowServer's ring open, no device-open failure);
  with the CPU device (`beringia_metal=1`) it composites in software.
- **Kernel collection on Linux.** The legacy prelinked kernel works (`crates/kc`, `beringia kc`); an x86_64 `MH_FILESET` boot KC
  without `kmutil` is not needed so far.

The previous, abandoned approach and why: [docs/audit/2026-11-prior-x86-attempt.md](docs/audit/2026-11-prior-x86-attempt.md).
