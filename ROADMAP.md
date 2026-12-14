# Roadmap

Beringia is built in public. Each milestone has an **exit criterion that can be checked** (a log line, a test, a
screenshot), and nothing is marked done without it. Status legend: ✅ done · 🔨 in progress · ⏳ next · ⬜ not started.
A run id that is not in the runs directory is listed, with where it is, in [docs/runs-archived.txt](docs/runs-archived.txt);
most such runs are archived whole in `/mnt/e/beringia-archive/runs/<id>/`. Those from before 2026-12-04 were found on
D: on 2026-12-07; what rests on them (screenshots, e2e results, console) is as recorded then and was not re-checked.

| | Milestone | Exit criterion | Status |
|---|---|---|---|
| M0 | Reproducible XNU build on Linux | `beringia xnu build` (until 2026-12-15 `scripts/xnu/build.sh`) produces `kernel.development` (x86_64; `xnu-12377.121.6` since 2026-12-14, [ADR 0016](docs/adr/0016-macos-26-5-1.md); `xnu-12377.1.9` before) from a pristine tag + `patches/xnu/series` | ✅ |
| M1 | Host foundation | Carve-outs claimed; world-switch self-test: enter a test world (own CR3/GDT/IDT/TSS), take and forward a Linux timer interrupt, return, 10⁶ round trips without a Linux warning | ✅ |
| M2 | XNU early boot | `vstart` → `i386_init` → `kernel_bootstrap_thread`; XNU's console and panics reach the host log | ✅ |
| M3 | Time, idle, CPUs | Scheduler runs with a host timer; idle sleeps in Linux; 1 then N hosted CPUs with IPIs; no RCU stall / soft lockup over 10 min | ✅ (1, 2 and 4 hosted CPUs boot to the desktop, 2.7x sooner on 4; a 10-minute 4-CPU soak with no RCU stall or soft lockup, run `20261130-101342`. NMIs are forwarded: one that arrives while XNU runs goes to Linux's handler as vector 2 unless it is the host's own recall NMI at the stop (`native/linux/loader/hostcalls.c:92-100`, the hand-over at `native/linux/loader/hostcalls.c:119`; `0ee4198`). Open, tracked in current-issues: a CPU that wedges while a run goes (since `85a5d31` a watch reports it, with no diagnostic NMI yet), and the thread dump refuses more than one CPU) |
| M4 | Platform & kernel collection | `BeringiaPlatform`/`BeringiaCPU` kexts; KC built on Linux from Beringia's kernel + 25A353 Apple kexts; IOKit reaches "waiting for root device" | 🔨 (the platform expert is linked into the kernel, and a legacy prelinked kernel is built on Linux by `beringia kc full` (63 kexts of 25F80's KDK and Beringia's; `scripts/kc/build-full.sh` until 2026-12-15); IOKit runs far past "waiting for root device", to the desktop. `BeringiaCPU` objects are made by the platform expert, also in the kernel. Open: a true `MH_FILESET` boot KC — not needed so far) |
| M5 | First macOS 26 userspace | `BeringiaDisk` + 25A353 recovery ramdisk as root; `launchd` (PID 1) starts and runs a shell | 🔨 (the full system (not the recovery ramdisk) boots from BeringiaDisk and launchd (PID 1) runs ~200 processes; shell scripts run as launchd jobs, but no interactive console shell — deferred to M6) |
| M6 | Full macOS 26 system | System volume built from the 25A353 OTA payload; multi-user boot; console login; network (`BeringiaNet`), `ssh` into macOS | 🔨 (network done: DHCP, DNS, HTTPS to the internet, run `20261129-185216`; a local user logs in, run `20261129-185759`; since 2026-12-14 the image is built from Apple's 26.5.1 (25F80) update by `beringia image build`, the System volume in the native layout and the cryptexes on Preboot ([docs/plan.md](docs/plan.md), the System image row), not yet sealed; `ssh` into macOS with a key, run `20261201-103204`) |
| M7 | Display & input | Framebuffer + input kexts; WindowServer and loginwindow on the CPU renderer; screenshot from the host | ✅ (the desktop: Finder's menu bar, Spotlight, Control Center, clock, run `20261129-201117`; keyboard and pointer from Linux; a CPU Metal device for applications; the desktop and the Dock's icons are drawn in the baseline run `20261207-012709`, `desktop-drawn` and `dock-icons` in its `e2e/result.txt`) |
| M8 | Productization | One `beringia` CLI (build, disk, boot, console); CI for modules + XNU; test suite; docs for non-WSL hosts | 🔨 (CI since 2026-12-02: `.github/workflows/build.yml` from `f4a7365`, macOS cross builds, the modules against the WSL2 kernel, sanitized user-space tests; whether it has run green is not verified. The `beringia` CLI in Rust builds, makes the image and boots (`start`, `stop`, `desktop`, `setup`, `image`, `kc`, `xnu`; migration steps 5 and 6); on Windows the control panel `beringia-ui.exe` and the watchdog `beringiad.exe` ([docs/control-panel.md](docs/control-panel.md)). No systemd service) |

## Now (2026-12-15)

Work happens on `main` ([ADR 0012](docs/adr/0012-trees-branches-and-run-locations.md)), in the order the user set on
2026-12-13 ([the work order](docs/superpowers/plans/2026-12-13-work-order.md)); every open problem with its evidence is
in [docs/current-issues.md](docs/current-issues.md), each task's state in [docs/plan.md](docs/plan.md).

- **The system:** macOS 26.5.1 (25F80) on XNU `12377.121.6` with Beringia's hosted patches since 2026-12-14
  ([ADR 0016](docs/adr/0016-macos-26-5-1.md)); a usable desktop about 18 s after the start (run `20261214-093724`).
  The image is built from Apple's update by `beringia image build` and warmed by `beringia image warm`.
- **Using it:** the control panel on Windows (`beringia-ui.exe`): power, the live picture and figures, the disk as a
  VHDX with grow, compact and snapshots, settings, macOS's and Beringia's updates; accepted on the machine 2026-12-14
  (runs `20261214-101435`, `20261214-101536`, `20261214-151351`); its look measured against the design (2026-12-15,
  `c29c1d0`). The desktop is a Windows window (`beringia-windows.exe`) with sound; the borderless mode
  (`display.mode borderless`) makes a window dragged out of it a Windows window of its own (`tests/acceptance/seamless.sh`
  all checks, runq `20261215-051228`: 115 frames/s on display 2).
- **The Rust migration** ([ADR 0015](docs/adr/0015-rust-first-layout.md),
  [plan](docs/superpowers/plans/2026-12-13-rust-migration.md)): steps 1 to 6 done (the layout, `beringia-gpud`, the
  Windows side, the daemons, the entries, the image and the kernel's and the kernel collection's build); steps 7 to 9
  not started.
- **Open, on the user's path:** a shutdown that stalls in the kernel now and then (4 of 36); the frame rate (27-38 a
  second, goal 144, below); the slow drag with trails in the user's try of the borderless mode (its two other faults fixed and checked); a logout that panics XNU; a gpud crash in dzn while the VM's
  memory doubled, and a window that never saw the relay's surface (both 2026-12-15, [current issues](docs/current-issues.md)).
  The windows-only mode is done (runq `20261215-081418`). The order (the user, 2026-12-15): the windows-only mode (done),
  migration steps 7 to 9, the rest of A (with these problems), then B (installing on a new machine, the release), C
  (sound's latency, the microphone), D (the rest).

### Goal: 144 Hz

The monitor here runs at 144 Hz. The goal is the macOS desktop at 1920x1080 shown on Windows at that rate: macOS
making a new frame every 6.944 ms and each one presented
([docs/research/2026-12-04-high-refresh.md](docs/research/2026-12-04-high-refresh.md)). Measured so far:

| Part | Measured | Evidence |
|---|---|---|
| macOS's frames: the display acceptance test's capture of one window, WindowServer on the remote Metal device, 1280x800 | 26.8 frames a second (phase A) and 36.8 (phase B); 34.3 and 37.8 in the next run; Route C's gate asks at least 55. On 2026-12-06: 6.8 and 12.6 | runs `20261209-115515` and `20261209-120701`: `summary.txt:9` and `:14` in `/home/solar/beringia-work/acceptance/display-<id>/`; `tests/gpu/route-c-e2e.py:409`; run `20261206-025613` |
| What a frame waits for in the guest | Of 1,909 samples of WindowServer's main thread: 742 in CoreDisplay's two waits a frame (the host finishing the frame, the scanout's readback), 464 in the window capture the display acceptance test itself runs, 188 hashing buffers at commit | run `20261209-115515`: `windowserver-sample.txt`; [docs/research/2026-12-09-display-frame-rate.md](docs/research/2026-12-09-display-frame-rate.md), section 6 |
| The first true-GPU baseline, 1280x800 | 4.949 display updates a second over 454 s; the daemon's readback 7.291 ms on average | run `20261204-214144`: `trial/frame-budget.md` |
| The Windows side alone: the VAIL relay and a D3D11 presenter, synthetic frames, no guest | 17,263 new frames uploaded in 120 s (143.86 a second), 143.98 presents a second | `build144-b4/vail/present-20261205-003/present.log` (since 2026-12-15 in `E:\beringia-archive\evidence\build144-20261215.tar`) |

So the Windows side carries 144 frames a second and macOS makes 27-38 of them at 1280x800. Three causes were fixed on
2026-12-09 (dzn's upload buffers, the display readback inside the daemon's serving loop, several remote textures for
one IOSurface); what is left is the guest waiting for the host twice a frame, and pixels and buffers copied between
the two sides. The plan: [display frame rate](docs/superpowers/plans/2026-12-09-display-frame-rate.md). Whether the
host can share GPU objects is still not known: [the VAIL re-check](docs/research/2026-12-06-vail-recheck.md).

## History

- 2026-12-01: **the halt that wedged or reset the VM: the mechanism fixed.** After XNU halted, the loader answered
  every host call with an abort, a forwarded interrupt among them: Linux's handler never ran, the vector most likely
  stayed in service in a Linux CPU's local APIC, that CPU took no more interrupts, and a TLB flush to it stalled until
  RCU reset the VM (inferred from one failure, which was not reproduced). The loader now hands every forwarded vector
  to Linux before it ends a CPU's run, the host hands a vector still in service to Linux's handler when a CPU leaves
  the foreign world, every host call after the stop ends the CPU's run, and a CPU that stays in XNU without a host call
  for 5 s is recalled with an NMI (runs `20261201-134702`, `20261201-135002`).
- 2026-12-01: **Metal from inside macOS on the host's GPU, the scroll wheel, ssh.** Stage 0 of ADR 0008 is done:
  `metaltest`, an unsandboxed macOS process with `XM2V_REMOTE` set, sends its Metal calls over TCP to xnulinux's
  `xm2v-server` on dzn and gets the RTX 3060 Ti; its blit, compute and render checks pass (runs `20261201-102728`,
  `20261201-104554`; `gpu/dxg/scripts/remote-run.sh`). No other process uses it yet. The wheel scrolls Chrome (scroll
  records through `inject.py scroll`; the native viewer forwards a real wheel, not yet tried), `ssh` into macOS works
  with a key, and the two agents that spun on a missing Bluetooth service are disabled for the user (run
  `20261201-105147`).
- 2026-12-01: **dozen on the host's GPU (stage 0 of [ADR 0008](docs/adr/0008-remote-metal-device.md), Linux
  side).** `gpu/dxg` builds Mesa's Vulkan-on-D3D12 driver for WSL2's `/dev/dxg` and runs metal2vulkan's tests on it:
  2838 of 3308 GPU device tests pass (35 only when run alone), and xnulinux's remote renderer passes `t2` and `t3`,
  drawing `t2`'s frames 4.6 times faster than on lavapipe. Nothing runs in macOS yet.
- 2026-12-01: **the Dock's icons, and applications that no longer hang.** iconservicesagent crashed in lavapipe each
  time it drew an icon, launchd delayed its restarts by up to ten minutes, and Chrome, asking it synchronously for the
  Share menu's icons, hung that long. xnulinux's two Mesa patches (`patches/mesa-lavapipe/`) fix it: in run
  `20261201-061639` the Dock shows its icons, Chrome's menus open at once, and iconservicesagent did not crash
  (17 crashes in a row before). The same run is the first of the end-to-end test `tests/e2e/chrome-desktop.sh`; it
  found a hosted CPU that did not come back after the halt, which reset the VM, and new connections from WSL to the
  internet that stall during a run. The evidence points to the host's internet path (a proxy's TUN adapter here), not
  the VM's device; it happens only while macOS runs, and the trigger is not measured yet. Through a
  reverse SOCKS proxy that leaves from Windows, Chrome in macOS opened YouTube (run `20261201-064340`).

- 2026-12-01: **Google Chrome.** `scripts/apps/fetch-chrome.sh` fetches Google's universal DMG and extracts the app
  (7-Zip 25; the framework's `Versions/Current` symlink and the x86_64 slice checked). `beringia demo chrome` boots the cryptex image on 4 CPUs and opens
  Chrome 158 on an offline test page: user agent `Chrome/158 (Macintosh; Intel Mac OS X)`, its script running. It took
  keyboard input and was shown live on the Windows desktop through the WSLg viewer at about 13 fps (run
  `20261201-050757`). A network page timed out: with XNU on Linux CPUs 1-4, Linux's `eth0` stopped receiving, because
  four of netvsc's VMBus channels were bound to those CPUs. `boot.sh` now moves them first, and Chrome loads
  `https://www.baidu.com` while XNU runs on 4 CPUs (run `20261201-054038`).
- 2026-12-01: **a gap analysis against xnulinux and Darling**
  ([docs/research/2026-12-01-gap-analysis.md](docs/research/2026-12-01-gap-analysis.md)). The likely cause of the
  blank Dock icons is a lavapipe bug that xnulinux fixed with Mesa patches Beringia does not apply yet.
- 2026-12-01: **a fresh environment from the repository's scripts.** Setting up a new WSL distribution from scratch
  found and fixed the WSL kernel tree's release string and configuration (BTF), the missing reference sources, the
  need for gawk, glslang-tools and pahole, and a run lock shared by the distributions that use the same evidence directory. The baseline run reproduced
  run `20261130-011526` (run `20261201-031831`). The same day a full Windows drive (one 31 GB image copy per run)
  broke that distribution. `disk-copy.sh` now keeps at most two copies, deletes before it copies, and trims.

- 2026-11-30: **applications.** `tools/macos/launch-app.sh` (an Aqua LaunchAgent) runs `open -a`; Terminal and
  TextEdit both launch and open real on-screen windows — CGWindowList lists Terminal 877x499 and TextEdit 603x509 at
  layer 0, and the framebuffer shows their pixels (run `20261130-011526`). The Dock now composites its backdrop bar,
  but its icons are still placeholders.
- 2026-11-29: **the desktop.** `tools/disk/gui-user.py` (from xnulinux) makes a local administrator (`beringia` /
  `beringia`, a test account) with automatic login, and `tools/disk/hosted-settings.py` the system settings a hosted
  machine needs. The user logs in, Finder's menu bar, Spotlight, Control Center and the clock are drawn, and Dock,
  Finder, SystemUIServer, ControlCenter and WallpaperAgent run (runs `20261129-185759`, `20261129-201117`). Keyboard
  Setup Assistant stays away once BeringiaInput reports its identity through IOHIDDevice's getters.
- 2026-11-29: **the network.** `native/macos/kexts/BeringiaNet` (adapted from xnulinux's XnuEthernet) is `en0`; frames go through
  host calls 37/38 to the Linux device `beringia0` (`native/linux/host/net.c`), where `beringia net` runs DHCP, DNS and
  NAT. macOS gets 192.168.77.42, pings the host and 1.1.1.1, resolves names and fetches https://kernel.org/ (run
  `20261129-185216`).
- 2026-11-29: **Metal, on the CPU (WindowServer excepted).** WindowServer loads the plugin once it is signed, but its
  sandbox denies run-time code generation, so llvmpipe cannot JIT there; a per-run patch of the sandbox profile
  (`sandbox-allow-jit.py`, removed 2026-12-07) lifts that, and WindowServer then translates its pipelines, but on one
  CPU the login did not finish in 200 s (run `20261129-190732`). The desktop configuration leaves WindowServer
  without Metal for now.
- 2026-11-29: **Metal, on the CPU.** xnulinux's CPU Metal plugin (metal2vulkan → Vulkan → Mesa lavapipe) is built for
  x86_64 macOS entirely on Linux (`gpu/cpu-metal`) and named by `BeringiaMetalAccelerator` (`beringia_metal=1`). In
  run `20261129-171848` `MTLCreateSystemDefaultDevice` is `llvmpipe (LLVM 22.1.8, 256 bits)`, a blit and a compute
  kernel compiled at run time give correct results, and the first-boot welcome screen draws (white, with its
  "Continue" button cycling through languages); without Metal it stayed black.

- 2026-11-29: **keyboard and pointer.** `native/macos/kexts/BeringiaInput` is a synthetic HID keyboard + absolute pointer; Linux
  writes records to `/dev/beringia-input` (`native/linux/host/input.c`, `tools/input/inject.py`) and the kext takes them with host
  call 36. The cursor follows injected moves (run `20261129-132938`), and a probe app with a text field receives a
  click and the typed text "Beringia 26" with the menu bar drawn (run `20261129-133424`, `tools/macos/inputprobe.m`).
  `experiment.sh --do SECS:COMMAND` drives input during a run.

- 2026-11-29: **the first app window on screen.** A probe app (`tools/macos/redwindow.m`), run as a LaunchAgent in the
  loginwindow session, opens a red/green window and it appears in the host's screenshot, composited by WindowServer
  into the framebuffer through CoreDisplay's VRAM-mapped path (`beringia_pci=1 beringia_accel=0`, no Metal, run
  `20261129-000838`; the boot-progress screen with the wait cursor at 70 s, the window at 100 s). The earlier reading
  that "the software compositor does not present" was wrong: WindowServer presents, and Language Chooser's two
  full-screen windows are simply black (no chooser panel yet). CoreDisplay takes the IOPresentment/display-pipe path
  only for framebuffer class names containing Intel, AMD, NVDA or AppleParavirt; a pipe display additionally needs a
  Metal device, which the accelerator work (`beringia_accel=1`, the default with `beringia_pci=1`) still lacks. Probes
  that run inside macOS are built on Linux (`tools/macos/`, clang + the SDK + `ld64.lld`) and installed per run
  (`tools/disk/probe-daemon.py`, `tools/disk/tcc-grant.py`, `tools/debug/run-files.sh`).

- 2026-11-28: WindowServer runs and draws. Its own unified log (now readable on Linux) said `IOHIDSystem not found`;
  user-space backtraces in the thread dump then showed each next wait (GPU wrangler, IOSurface, Bluetooth, FSKit's
  LiveFS) and the loader gained a boot framebuffer that `BeringiaFramebuffer` drives (an IOFramebuffer with one fully
  described mode and an EDID; IONDRVSupport's own framebuffer leaves the display offline). The image had lost 23 427
  hard-linked names in extraction, powerd's launchd plist among them; `tools/disk/mtree.py` restores them from the
  OTA's mtree. The first-boot Language Chooser runs and waits for input; its window is ordered front but only the
  cursor reaches the screen, because the software compositor does not present to the framebuffer yet
  ([docs/research/m5-userspace-bringup.md](docs/research/m5-userspace-bringup.md), section 7).
- 2026-11-27 (audit): the full 25A353 system boots from a 40 GiB APFS image on BeringiaDisk past launchd's early
  boot; kernelmanagerd checks in and ~130 Apple daemons run without a kernel panic. That took the CSR flag, the
  platform UUID from `/efi/platform/system-id`, BeringiaSMC for DSMOS, and removing a registry nub without a property
  table (patch 0044), plus IOUserSerial for a dext that kept the registry busy. WindowServer now launches and exits
  at once (`exit(1)`): there is no framebuffer or input yet, and the image still lacks most of the OS cryptex. The
  audit of the M4/M5 work and its fixes: [docs/audit/2026-11-27-m5-session-audit.md](docs/audit/2026-11-27-m5-session-audit.md).
- 2026-11-27: BeringiaDisk mounts the APFS recovery image as `disk0`. Clearing CR4.UMIP on foreign entry fixes
  launchd's `sidt` #GP, and patch 0038 fixes property-table-less registry nubs; launchd now starts ramrod and
  syslogd and shuts down only because the target System volume is absent. The current runtime gap, evidence and
  reproduction steps are in [docs/research/m5-userspace-bringup.md](docs/research/m5-userspace-bringup.md).
- M0 is done: a clean `xnu-12377.1.9` plus three build patches (`patches/xnu/build/`) links a 23.6 MB
  `kernel.development` on WSL2.
- M1 is done: `beringia_host.ko`'s self-test runs a minimal foreign kernel (own CR3, GDT, IDT with IST, TSS,
  selectors, MSRs, XSAVE state) on 6 CPUs for 30 s: 10.9 M world round trips, 10.9 M exceptions taken by the foreign
  IDT, 23 649 Linux interrupts (Hyper-V timer, VMBus, IPIs) forwarded to Linux, no kernel warning
  ([tests/results/m1-selftest.log](tests/results/m1-selftest.log), `sudo beringia selftest 30 6`).
- M2 is done: `beringia_xnu.ko` loads the kernel (Mach-O, slid headers, local relocations), and hosted XNU boots
  through `vstart`, `i386_init`, the whole memory subsystem (pmap, VM bootstrap, zones) and the scheduler into
  **IOKit platform matching** (`PE_init_iokit` → phase 17). Console output and full panic backtraces reach the host
  log (`dmesg` and the synchronous `/mnt/c` trace). Hosted patches cover: the shared kernel half, TSC frequency from
  the host, a fake LAPIC page, interrupt forwarding, host timer + idle, a host CSPRNG fallback for early boot, and
  ending the run on panic instead of resetting the VM.
- 2026-11-26: the whole-VM hang at XNU's first idle was XNU resetting the host's local APIC (`lapic_reinit` →
  `legacy_init`). With that and the other hosted guards fixed, the bare kernel boots through IOKit, `trust_cache_init`
  (stubbed), `machine_lockdown` and into `bsd_init`, where it stops at "pthread kernel extension not loaded": the
  kernel collection (M4) is next. Details and run directories: [docs/current-issues.md](docs/current-issues.md).
- 2026-11-26 (late): M5 begins. The loader boots a RAM-disk root (`ramdisk=`); HFS.kext and apfs.kext from the
  KDK mount filesystems; Apple's recovery ramdisk runs its real launchd (ignition banner), the first Apple userland
  on Beringia. Next: the ignition stall and a real system volume.
- 2026-11-26 (night): M4-c and the M4 exit. The security stack (28 kexts) loads: AppleImage4, AMFI, Sandbox,
  Quarantine, AppleSystemPolicy, AppleKeyStore; `trust_cache_init` passes; 14 minutes at the root-device wait with
  no Linux warnings. `tools/kc/deps.py` computes the kext closure (honouring `OSBundleLibraries_x86_64`).
- 2026-11-26 (evening): M4 spike. Apple's kexts link on Linux with OpenCorePkg's OcAppleKernelLib into a legacy
  prelinked kernel; with corecrypto (FIPS self-test passes) and pthread, XNU boots to "Still waiting for root device"
  and idles there cleanly for 10 minutes. Same C++ ABI as Apple's kernel (all 348 vtables, slot by slot).
  [docs/research/m4-spike.md](docs/research/m4-spike.md).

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
