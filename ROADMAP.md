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
| M6 | Full macOS 26 system | System volume built from the OTA payload; multi-user boot; console login; network (`BeringiaNet`), `ssh` into macOS | 🔨 (network done: DHCP, DNS, HTTPS to the internet, run `20261129-185216`; a local user logs in, run `20261129-185759`; since 2026-12-14 the image is built from Apple's 26.5.1 (25F80) update by `beringia image build`, the System volume in the native layout and the cryptexes on Preboot, not yet sealed; `ssh` into macOS with a key, run `20261201-103204`) |
| M7 | Display & input | Framebuffer + input kexts; WindowServer and loginwindow on the CPU renderer; screenshot from the host | ✅ (the desktop: Finder's menu bar, Spotlight, Control Center, clock, run `20261129-201117`; keyboard and pointer from Linux; a CPU Metal device for applications; the desktop and the Dock's icons are drawn in the baseline run `20261207-012709`, `desktop-drawn` and `dock-icons` in its `e2e/result.txt`) |
| M8 | Productization | One `beringia` CLI (build, disk, boot, console); CI for modules + XNU; test suite; docs for non-WSL hosts | 🔨 (CI since 2026-12-02: `.github/workflows/build.yml` from `f4a7365`, macOS cross builds, the modules against the WSL2 kernel, sanitized user-space tests; whether it has run green is not verified. The `beringia` CLI in Rust builds, makes the image and boots (`start`, `stop`, `desktop`, `setup`, `image`, `kc`, `xnu`; migration steps 5 and 6); on Windows the control panel `beringia-ui.exe` and the watchdog `beringiad.exe` ([docs/control-panel.md](docs/control-panel.md)). No systemd service) |

## Now (2026-12-21)

Every open problem with its evidence is in [docs/current-issues.md](docs/current-issues.md); active and completed
engineering plans are tracked in [docs/superpowers/plans/INDEX.md](docs/superpowers/plans/INDEX.md).

- **What works**, with the run or page that shows each line: [README.md](README.md#what-works-today). In short:
  macOS 26.5.1 (25F80) on XNU `12377.121.6` ([ADR 0016](docs/adr/0016-macos-26-5-1.md)), a usable desktop ~10 s after
  kernel start (8 hosted CPUs, ABI 6), 61–71 fps display acceptance, native Windows desktop/borderless/windows-only
  modes with macOS traffic-light hover glyphs, bidirectional sound + on-demand microphone, automatic no-dGPU software
  fallback, and 30-min stress passing 48 rounds / 624 steps with 0 failures and 0 crash reports.
- **The Rust migration** ([ADR 0015](docs/adr/0015-rust-first-layout.md),
  [plan](docs/superpowers/plans/2026-12-13-rust-migration.md)): all 9 steps done (2026-12-21): steps 1 to 6 (the
  layout, `beringia-gpud`, the Windows side, the daemons, the entries, the image and the kernel's and kernel
  collection's build), step 7 (`crates/guest-{chand,mount,audio,capture,probes}`, `cargo xtask macos`), step 8
  (`crates/m2v-bridge`, `crates/metal-plugin`, `cargo xtask metal`, verified on real hardware at `6d561f76`: e2e 27/27,
  display acceptance 35.8/35.6 fps, metaltest CPU + remote dzn, 30 min stress), and step 9 (`crates/{runs,perf,artifacts,
  checks,shots,input,viewer}`, 29 Python tests ported to Rust, `cargo xtask route-c-e2e` and `cargo xtask ioaf2-aux`;
  zero Python files remain in the repository).
- **`v0.3.0` UX & architecture upgrades (implemented):**
  1. **Dynamic macOS window resolution auto-fit (VMware-style):** `BeringiaFramebuffer.kext` `'BRNG'` `IOUserClient`
     alternating custom-mode slots (`kModeCustomA`/`kModeCustomB`) + 34 MiB loader VRAM aperture +
     `raiseConnectChange()` + `CGConfigureDisplayWithDisplayMode` + VAIL2 dynamic epoch rebuilds; unlocked manual
     resize & maximize in both Window and Hybrid modes with 250 ms debounce and zero black bars.
  2. **Unified single-binary macOS guest agent (`beringia-agent`):** consolidated the five legacy `launchd` background
     items (`beringia-chand`, `beringia-mount`, `beringia-displays-agent`, `pmset`, `defaults`) into one
     `beringia-agent` binary wrapped in `BeringiaAgent.app` (with `BeringiaAgent.icns` and
     `AssociatedBundleIdentifiers`) + 2 plists (`org.beringia.agent` LaunchDaemon + `org.beringia.agent.gui`
     LaunchAgent), automatically cleaning up legacy plists on image patch.
  3. **Hybrid mode detached-window re-dock ergonomics:** default **full-bounds** re-dock with click-through translucent
     blue drop-zone highlight (`dropzone.rs`), plus `display.redock = explicit` (hold `Alt` to re-dock) with live
     hot-switch in Settings → Display.
  4. **Hybrid → Coherence live-switch fix & E2E:** fixed `displays-agent` early-return when switching modes with
     unchanged `Arrangement`, ensuring Display 1 windows migrate immediately onto Display 2 and materialize as
     Windows windows; covered by unit tests and real-Windows integration tests.
- **`v0.4.0` daily-driver interop & storage fix (implemented):**
  1. **Storage panel auto-installed disk fix:** `WSL_DISK_PROBE` in `crates/app/src/backend/wsl.rs` probes both
     `$BERINGIA_WORK` and the runtime user's `beringia-work/system/macos.img` so the Storage panel accurately displays
     size/usage even when `wsl.exe` runs as `root`.
  2. **Bidirectional clipboard & zero-copy file sync:** `Msg::ClipText`, `Msg::ClipImage`, and `Msg::ClipFiles`
     between Windows (`crates/windows/src/clipboard.rs` with `GetClipboardSequenceNumber` loop guard) and macOS
     (`NSPasteboard` in `crates/displays-agent/src/mac.rs` with `changeCount` guard), translating Windows paths to
     `/Volumes/<Drive>/...` over `BeringiaFS`.
  3. **Zero-TCC Windows CJK IME injection & Windows→macOS drag-and-drop:** non-ASCII `WM_CHAR` (including UTF-16
     surrogates) injected via `NSPasteboard` + `CGEvent` `Cmd+V` with pasteboard restore; `DragAcceptFiles` /
     `WM_DROPFILES` coordinate-mapped into macOS Finder or target app windows.
  4. **Guest trim, host DNS, timezone sync, multi-GPU & diagnostics:** versioned idempotent `beringia-trim`
     (`--trim`), host IANA timezone sync (`--tz`), `network.host_dns` upstream forwarding in `dnsmasq`, `beringia gpus`
     + `display.gpu` adapter selection (`MESA_VK_DEVICE_SELECT`), and `beringia diagnostics export` redacted ZIP
     bundles, all wired into Settings UI + i18n + rebuilt `NotoSansSC` font subsets.
- **`v0.5.0` App-level subsystem, multi-kernel fallback & full E2E (implemented):**
  1. **Native macOS `.app` subsystem & Start Menu sync:** pure-Rust Apple `.icns`→`.ico` converter (`crates/icon/src/icns.rs`),
     zero-Python guest app discovery/launch/install (`beringia-agent --list-apps/--launch/--install-app`), CLI commands
     (`beringia apps list|icon`, `beringia launch`, `beringia install-app`), Windows Start Menu shortcut syncer
     (`crates/app/src/apps_sync.rs`), Explorer `.dmg`/`.pkg` context menu registration (`crates/app/src/program.rs`), and
     the Control Panel `Apps` page (`crates/app/src/ui/apps.rs`).
  2. **Multi-WSL2-kernel generic fallback:** `native/linux/host/compat.h` KABI compatibility layer covering Linux
     6.6–6.19+ (`file_bdev` vs `I_BDEV`, `alloc_contig_pages_noprof` vs `alloc_contig_pages`, `timer_delete_sync`), plus
     `beringia host ensure-modules` vermagic verification and automatic header/module rebuild fallback.
  3. **Full E2E automated test suite:** end-to-end automated coverage (`crates/app/tests/v050_e2e.rs`) verifying Storage
     panel disk detection, interop settings, app subsystem & Start Menu sync, and clean uninstall → reinstall journey.
- **`v0.6.0` Pro developer workstation (implemented):**
  1. **Warm RAM-resident suspend/resume & detached jobs:** `BERINGIA_CTL_SUSPEND` / `BERINGIA_CTL_RESUME` ioctls and
     `BERINGIA_STATE_SUSPENDED` in `beringia_host.ko` (`native/linux/host/{ctl,cpu}.c` + `crates/abi`) park hosted
     CPUs to ~0% host CPU while keeping RAM warm for sub-second / ~2 s resume (`beringia suspend` / `beringia resume`,
     `startup.idle_suspend_mins`, and live Control Panel Sleep action); plus `beringia run --detach` / `beringia jobs`
     (`crates/cli/src/jobs.rs`) for terminal-independent background builds.
  2. **iPhone / iPad USB passthrough:** `usbipd-win` bridge with Apple VID/PID (`05ac:*`) cross-re-enumeration tracker
     (`crates/winhost/src/usb.rs`, `crates/cli/src/usb.rs`, `beringia usb list|attach|detach`) and Settings → USB UI.
  3. **Multi-instance GUI & watchdog support:** `beringia-ui.exe --instance <0..63>` with per-instance locks, VAIL2
     section/window targeting, and multi-instance `beringiad.exe` arm-marker verification across all 64 ADR 0019 slots.
- **`v1.0.0` GA (144 Hz pipeline across all 3 desktop modes, 34/34 unit-test gate & production release — shipped):**
  1. **144 Hz display pipeline across Window / Hybrid / Coherence modes:** `IDXGIFactory5` `ALLOW_TEARING` +
     triple-buffered `DXGI_SWAP_EFFECT_FLIP_DISCARD` swap chains (for both HWND and DirectComposition rounded-corner
     pieces), adaptive high-refresh loop pacing (`--refresh 60|120|144`), automatic 4 ms `gpud` pending-frame deadline
     (`BERINGIA_DISPLAY_PENDING_MS=4`) under high refresh, and 144 Hz 3-mode frame-pairing verification.
  2. **34/34 workspace unit-test coverage gate & `v1.0.0` GA E2E suite:** every crate in the workspace ships passing
     unit tests (including `guest-probes`, `m2v-bridge`, and `testdata`), plus `crates/app/tests/v100_ga.rs` covering
     all 3 modes at 144 Hz, warm suspend/resume, USB passthrough, and bilingual Control Panel rendering.
- **`v1.1.0`–`v1.1.2` Zero-touch OTA / Static TrustCache, Real-Hardware E2E Gate & Stability (shipped):**
  1. **Zero-KDK clean-room XNU build, Static TrustCache & persistent NVRAM (`v1.1.0`–`v1.1.1`):** clean-room ABI
     stand-ins ([ADR 0014](docs/adr/0014-distribution.md)), automatic in-guest reboot/shutdown lifecycle, DWM rounded
     acrylic Control Panel, and full Apps icon + search UI.
  2. **Real-hardware Tier A/B E2E gate & critical fixes (`v1.1.2`):** unified `cargo xtask deploy-local` SHA-256
     manifest, pure-Rust `cargo xtask e2e --tier core|full [--headless]` (`E2E-01`..`E2E-07`), enforced
     `target/e2e-receipt.json` release gate, 10 s post-fullscreen mouse freeze fix (`CGVirtualDisplayDescriptor` serial
     GCD queue + AppKit event pumping in `displays-agent`), and fast clean shutdown (skipping 120 s / 1 GiB
     `unifiedlog` harvest on normal exit).
- **`v1.2.0` — Single-Owner Mutually Exclusive IME + Default `Sealed: Yes` SSV & Native Built-In Apple Software Update (shipped):**
  1. **Single-Owner Mutually Exclusive IME (Option A):** replaced the dual-active `input.ime_passthrough` toggle with a
     strictly mutually exclusive `input.ime_mode` setting (`macos` default | `windows`, live hot-switchable in
     Settings → Input with zero double-IME collisions):
     - **`macos` (default, macOS native IME):** all Beringia desktop/borderless/coherence windows force
       `ImmAssociateContextEx(hwnd, NULL, 0)` on creation and focus (`WM_SETFOCUS`) so Windows IME never activates
       inside macOS windows (automatically restoring host Windows IME when returning to Windows apps).
     - **`windows` (optional, Windows IME only):** `beringia-agent` locks macOS to an ASCII-capable input source
       (`ABC` / `U.S.`) on connect, focus, and periodic 250 ms enforcement, so only Windows IME composes and macOS never
       pops a second candidate box.
  2. **Real Apple Built-In Software Update (Native OTA `26.5.1 / 25F80 -> 26.7.5 / 25G450` + Default `Sealed: Yes` SSV End-to-End):**
     - **Apple Intel VMM DeviceTree identity (`VMM-x86_64`):** advertise `model = "x86_64"`, `board-id = "VMM-x86_64"`,
       and `/rom@0` in `native/linux/loader/boot.c` (keeping `compatible = "Beringia1,1"` for `BeringiaPlatform`) with
       default `csrActiveConfig = 0x86f` (non-internal, `CSR_ALLOW_UNAUTHENTICATED_ROOT` enabled) + kernel-only
       `kern_csr.c` exemption (`0084`) so `softwareupdate -l` and System Settings → Software Update natively query
       public `gdmf.apple.com` and discover official macOS Tahoe 26.x releases (`26.7.5 / 25G450`).
     - **True Apple Sealed System Volume (`Sealed: Yes`) & bit-exact SSV root hashes by default:** eliminated all
       post-extract `/System` mutations (`BTAudioHALPlugin.driver`), raised default sparse container size to `128G`,
       normalized Linux `mkapfs` hidden `private-dir` (`inode 3`) mode (`0o40755 -> 0o40644`, matching Apple
       `newfs_apfs` so `apfs_sealvolume` produces bit-exact Apple SSV root hashes), and wired Apple's `apfs_sealvolume`
       (extracted at runtime from Apple's `x86_64SURamDisk.dmg`, zero Apple bytes shipped per ADR 0014) + `Recovery`
       volume + `bless --create-snapshot` into `beringia setup`.
     - **Legacy disk migration (`beringia image reseal`):** migrates existing `Sealed: No` macOS disks in-place into
       `Sealed: Yes` + `Recovery` + `128G` sparse while preserving 100% of the `Data` volume user data, including
       automatic Pallas ZIP64 HTTP-Range fetch of `x86_64SURamDisk.dmg` (~260 MiB) when the legacy install no longer
       keeps the full 18 GB update archive locally.
     - **16 KiB × 2-bank Persistent NV3 NVRAM, `BeringiaRamDisk` (`IOMedia`), Split `root-matching`/`boot-uuid` & Post-OTA Reconciliation:**
       upgraded persistent NV3 NVRAM to 16 KiB × 2 banks (`0083`); `beringia desktop` detects active Apple OTA boot
       markers (`nvram_requests_ota_ramdisk` / `Preboot/.../com.apple.installer/com.apple.Boot.plist`), stages
       `Data/com.apple.installer/x86_64SURamDisk.dmg`, and boots it through `BeringiaRamDisk` (`IOBlockStorageDevice` →
       real `IOMedia`) + `tmpfs.kext` with split `/chosen/root-matching` (ramdisk UUID) vs `/chosen/boot-uuid` (target
       Data volume UUID) so Apple's `ramrod`, `patchd`, `mtree`, and `apfs_sealvolume` complete cleanly
       (`CHECKPOINT FINAL-MONITOR:(SUCCESS)`). On reboot, `beringia desktop` automatically arms `apfs_root_to_xid` on
       the newly sealed `com.apple.os.update-<HASH>` snapshot (`ensure_sealed_root_snapshot_xid`), runs
       `beringia kc ota-reconcile` (static KPI ABI verification + automatic Apple-signed build-matched KDK extensions
       relink with XNU patch `0085-mac-vnode-notify-end-rename-swap.patch` for macOS 26.7+ `Sandbox.kext`), and confirms
       first-boot health on WindowServer with instant previous-KC rollback on panic or pre-desktop failure.
- **`v1.2.1` — Desktop Polish, Native Icons & Control Panel UX (in progress):**
  1. **Apps list & taskbar polish (implemented):** macOS Tahoe `Assets.car` (`CoreUI` `CUICatalog`) icon extraction for
     `Books.app` + blank-PNG rejection, in-process `InfoPlist.loctable` / `.lproj` i18n app names, MSVC Windows SDK
     `rc.exe` icon embedding + explicit `Beringia.App` `AppUserModelID` taskbar icon binding, per-app macOS taskbar
     icons (`Msg::AppIcon` + `Beringia.MacApp.<pid>`), and GPU premultiplied-alpha rounded-corner SDF masking (22.5 pt
     Tahoe radius) eliminating macOS desktop wallpaper bleed at all 4 corners of detached windows.
  2. **Control Panel live-preview state accuracy (scheduled):** track `preview_live: bool` in `Model` (resetting on
     `Off`/`Starting`/`Stopping` and VAIL disconnect; set true only after receiving a real frame from the current boot)
     so pre-boot / waiting-for-macOS states dim the previous shutdown's `last-screen.png` with a "Waiting for display"
     badge instead of displaying a false green `实时` ("Live") tag.
  3. **Plan B — `com.apple.WebKit.GPU` Metal Sandbox Fix & `XnuCpuMetal.bundle` Sync Parity (implemented & verified):**
     - **XNU narrow `file-map-executable` allow-list (`0086-allow-beringia-metal-bundle-mmap.patch`):** permit
       `VM_PROT_EXECUTE` `mmap()` in `mac_file_check_mmap` specifically for `/Library/GPUBundles/XnuCpuMetal.bundle/`
       (preserving Sealed SSV, SIP, AMFI/TrustCache, and all other Sandbox.kext restrictions) so Safari's
       `com.apple.WebKit.GPU` process loads Beringia's GPU-accelerated Metal driver instead of hitting
       `file system sandbox blocked mmap()` and falling back to software rasterization.
     - **Single-source `XnuCpuMetal.bundle` staging (`crates/cli/src/desktop/desktop.rs`):** fix
       `image_patch_unified_ext` to sync the built `XnuCpuMetal.bundle` directly to
       `/Library/GPUBundles/XnuCpuMetal.bundle` (where `Metal.framework` actually loads it), eliminating silent stale
       bundle drift between `/Library/Application Support/Beringia/XnuCpuMetal.bundle` and `/Library/GPUBundles/`.
- **`v1.3.0` — Plan A: Host GPU Hardware Video Decode Passthrough (Native VideoToolbox Paravirtualization, implemented & verified):**
  1. **Clean-room `BeringiaVideoDecoder.kext` (`AppleVideoToolboxParavirtualizationDriver`):** implements macOS 26.7.5's
     native x86_64 `VideoToolboxParavirtualizationSupport` 5-method `AppleVideoToolboxParavirtualizationUserClient`
     interface (already whitelisted in `VTDecoderSandboxProfile.sb` — zero `/System` changes, zero `/Library/Video`
     plugins, 100% `Sealed: Yes` APFS SSV + SIP + Apple OTA compatible) with kernel `IOSurface` physical page-list
     extraction and `IOSurface::lockSurface`/`unlockSurface` seed invalidation before frame emission (`Demt`).
  2. **Dedicated `BERINGIA_GPU_OPEN_VDEC` ring & `beringia-gpud` VDEC engine (`native/include/beringia/vdec.h`, `native/linux/host/gpu.c`, `crates/gpud/src/vdec/`):**
     reuses Beringia's existing `BERINGIA_GPU_GUEST_MAP_BASE` scatter-gather guest `IOSurface` `mmap` path to serve
     Apple's `'vtpv'` v6 Atom TLV wire protocol (`decs`, `+dec`, `dsta`, `Dpba`, `dfrm`, `Dbuf`, `Demt`, `dfin`, `dinv`,
     `-dec`), backed by runtime-`dlopen` NVIDIA NVDEC (`libcuda.so.1` + `libnvcuvid.so.1`) with FIFO `CurrPicIdx` B-frame
     tracking, AUD access-unit termination, non-blocking session cancel on `dinv`/`-dec`, and `BERINGIA_VDEC=0` /
     `beringia_vdec=0` software fallback toggles (D3D12 VA-API / FFmpeg multi-core fallback tracked for non-NVIDIA hosts).
  3. **Full hardware codec coverage & Bilibili green-screen fix (real-hardware verified on macOS 26.7.5):** advertises
     `VTIsHardwareDecodeSupported = 1` and `IsHardwareAccelerated = 1` for H.264 (`avc1`), HEVC 8/10-bit (`hvc1`), VP9
     (`vp09`), and AV1 8/10-bit (`av01`); Bilibili `BV1ppSYzgERX` broken H.264 (`ram_avc.mp4`, previously 50/60 green
     all-zero frames on `AppleH264SW`) now decodes 60/60 frames with 0 all-zero frames and bit-exact ground-truth luma
     (`avgY=58.3 -> 59.6`), and live dual-window Safari playback of `BV1ppSYzgERX` runs smoothly at 61 fps with 0 crashes
     and `Sealed: Yes`.
- **`v1.4.0` — Unified Windows `.vhdx` System Disk Architecture (GUI + CLI, removing runtime `.img` user disks):**
  1. **Shared `virtdisk.dll` VHDX engine in `beringia-winhost` (`crates/winhost/src/{vhdx,disk}.rs`) & `beringia.exe win-disk`:**
     consolidated Windows NTFS dynamic/fixed `.vhdx` creation, validation, resize, compact, attach (`wsl --mount --vhd --bare`),
     and detach into `crates/winhost` shared by both `beringia-ui.exe` and `beringia.exe`.
  2. **Unified CLI + GUI `.vhdx` lifecycle & auto-attach:** `beringia setup` (CLI) and `beringia-ui.exe` (GUI) both create
     and configure a Windows `.vhdx` system disk (`disk.vhdx` + APFS container `disk.uuid`, 256 GiB dynamic sparse by
     default); `beringia start` / `beringia desktop` / `beringia macos install` / `beringia image reseal` automatically
     attach `disk.vhdx` via Windows interop and locate `/dev/sdX` via direct APFS `NXSB` container UUID probing without
     depending on `udev` or `blkid`.
  3. **Runtime `.img` user-disk removal & lossless `beringia disk migrate-vhdx`:** removed `BERINGIA_DISK_MODE=file`
     (`$BERINGIA_WORK/system/macos.img`) and `WSL_DISK_PROBE` dual-track fallbacks across CLI and Control Panel so
     Storage Location / Move / Grow / Compact / Snapshots / Show-in-Explorer are first-class on every install; added
     lossless `beringia disk migrate-vhdx` preserving 100% of user Data, APFS UUID, and `Sealed: Yes` SSV while
     reclaiming legacy WSL ext4 space via `fstrim`.
- **Next-gen roadmap (`v2.0.0`):**
  - **`v2.0.0` (Next-gen platform epoch):** ARM64 world-switch (`fki_arm64` / `kclink`) + Windows on ARM64 + macOS 27
    (Golden Gate) on a dedicated next-gen track.
- **Remaining platform notes:** host zero-copy (`ShareWithHost`) remains unavailable on current WSLg, and physical
  Intel/AMD integrated D3D12 GPU testing remains hardware-dependent (systems without a WSL dGPU fall back automatically
  to software rendering). See [current issues](docs/current-issues.md) for full status.

### Goal: 144 Hz

The monitor here runs at 144 Hz. The goal is the macOS desktop at 1920x1080 shown on Windows at that rate: macOS
making a new frame every 6.944 ms and each one presented
([docs/research/2026-12-04-high-refresh.md](docs/research/2026-12-04-high-refresh.md)). Measured so far:

| Part | Measured | Evidence |
|---|---|---|
| macOS's frames: the display acceptance test's capture of one window, WindowServer on the remote Metal device, 1280x800 | **61.4–67.6 fps (Phase A)** and **65.3–71.0 fps (Phase B)**, passing Route C's >= 55 fps gate (up from 26.8/36.8 on 2026-12-09 and 6.8/12.6 on 2026-12-06) | runs `20261221-173303`, `20261221-173956`, `20261221-174645` (`7dbde5ae`); [docs/research/2026-12-09-display-frame-rate.md](docs/research/2026-12-09-display-frame-rate.md) §8 |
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
- **Code signing, SIP & SSV (accepted posture, 2026-12-22).** The desktop intentionally runs with
  `amfi_get_out_of_my_way=1`, `csrActiveConfig = 0x6f` (`CSR_ALLOW_UNRESTRICTED_FS`), and an unsealed read-only System
  volume for personal/developer and self-setup (`own` mode) installs: platform processes load the ad-hoc-signed
  `XnuCpuMetal.bundle` only with relaxed SIP/AMFI, and macOS system updates go through Beringia rather than Apple's
  in-guest OTA. Revisit SIP tightening (`0x6d` + Data-volume `rootless.conf` flags + a custom trust cache) only if
  future enterprise/compliance requirements demand it; SSV remains a long-term non-goal ([docs/current-issues.md](docs/current-issues.md)).
- **Sandbox and JIT.** WindowServer's sandbox denies run-time code generation, which the CPU Metal device needs, and
  stays as macOS ships it: WindowServer gets Metal from the remote device (`beringia_metal=2`, ADR 0008), which
  compiles no shaders in the process (display acceptance run `20261207-155131`: WindowServer's ring open, no device-open failure);
  with the CPU device (`beringia_metal=1`) it composites in software.
- **Kernel collection on Linux.** The legacy prelinked kernel works (`crates/kc`, `beringia kc`); an x86_64 `MH_FILESET` boot KC
  without `kmutil` is not needed so far.

The previous, abandoned approach and why: [docs/audit/2026-11-prior-x86-attempt.md](docs/audit/2026-11-prior-x86-attempt.md).
