<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Current Open Issues

Active open problems in Beringia, grouped by user impact. Each entry summarizes the current state and points to its detailed evidence or investigation record.

For milestones and priorities see [../ROADMAP.md](../ROADMAP.md); for closed issues and older bring-up logs see [history.md](history.md#problems-removed-from-current-issuesmd) and [research/2026-12-02-performance-and-limits.md](research/2026-12-02-performance-and-limits.md). Archived run IDs are indexed in [runs-archived.txt](runs-archived.txt).

---

## 1. Display smoothness: 35–38 fps at 1280x800 (target: 144 Hz at 1920x1080)
- **State**: Display acceptance runs at ~35.8 / 35.6 fps with the Rust Metal plugin (run `20261220-184957`, 105% of the ObjC++ baseline; Route C's gate asks >=55 fps, `xtask/src/route_c_e2e.rs:477`).
- **Bottleneck**: WindowServer's main thread spends most frame time in CoreDisplay's two synchronous `waitUntilCompleted` waits per frame, capture overhead, and commit-time buffer hashing (`docs/research/2026-12-09-display-frame-rate.md`). Host zero-copy (`ShareWithHost` / `vail_supported`) is `0` on the current WSLg host (`docs/research/2026-12-06-vail-recheck.md`).
- **Plan**: [2026-12-09-display-frame-rate.md](superpowers/plans/2026-12-09-display-frame-rate.md).

## 2. Occasional kernel stall during shutdown (`IOFramebuffer` paging-off gate)
- **State**: In ~4 of 36 shutdowns (e.g., runs `20261214-114758`, `20261215-032444`, `20261217-090431`), `launchd` finishes quiesce and `IOPMrootDomain` sends `kPEPagingOff` (`0xe0000255`), then `IOFramebuffer::systemPowerChange` blocks before `syncing disks`, requiring escalation.
- **Hypothesis**: `BeringiaDisplayPipe` waits in `transaction_queue_idle_gated` for a VBL tick on the same graphics work loop whose gate the shutdown thread already holds (`stall-threads.txt` captured by `beringia stop` since `2c86576` for confirmation).

## 3. Rare XNU panic at shutdown or logout (`is_ept_pmap`)
- **State**: Seen occasionally during macOS-initiated shutdown or user logout (`pmap.h:624`, `pm_eptp != 0`). Needs dedicated root-cause capture and fix.

## 4. Early-boot hosted CPU RCU stall / VM reset (intermittent)
- **State**: Cross-world deadlock during trace logging (`8c67f65`) and post-halt spin (`71722be`) are fixed, and normal runs complete cleanly (`20261220-183007`, `20261220-190136`). However, rare early-boot RCU stalls on rapid back-to-back starts were still observed on 2026-12-18 (`desktop/20261218-001811`, `BeringiaWalk`).
- **Background**: [2026-12-08-cpu-wedge-cross-world-deadlock.md](research/2026-12-08-cpu-wedge-cross-world-deadlock.md).

## 5. High-speed drag edge offset in borderless / windows-only modes
- **State**: Shake/flash during drag is fixed (`docs/research/2026-12-18-drag-shake.md`). At 500 px/s all 278 frames stay within 4 px (run `20261219-015758`); at 1500 px/s, 61/164 frames exceed 4 px (max 18 px). Corner resizing and real hand-drag testing are still pending.

## 6. Renderer process recovery & dzn memory growth under display 2 load
- **State**: The `dzn_cmd_buffer_reset` crash in Setup Assistant is fixed (`patches/mesa-dzn/0004`). Two gaps remain:
  - When a `beringia-gpud` serving process dies, the affected macOS app's Metal device cannot automatically reconnect and stops drawing (`2026-12-18-renderer-death.md`).
  - Under animated display 2 load, `dzn` once grew `vmmemWSL` private bytes by ~20 GB and hit a NULL map (`run 20261215-083006`, guarded by `patches/mesa-dzn/0003`, root cause of growth not yet profiled).

## 7. Occasional app launch timeouts & lavapipe teardown crash in 30-min stress
- **State**: Core desktop services (`WindowServer`, `Dock`, `Finder`, `Chrome`, `iconservicesagent`) stay crash-free with flat memory over 30 min (run `20261220-190136`, 37 rounds), but occasional `Terminal` launch timeouts occur and `Font Book` hit a quit-time crash in upstream `libvulkan_lvp.dylib` (`llvm::PassBuilder::~PassBuilder()`).

## 8. Post-login CPU saturation & 8-CPU scaling
- **State**: All hosted CPUs remain busy for ~20 s after login ([2026-12-12-boot-record.md](research/2026-12-12-boot-record.md)), and 8 hosted CPUs currently boot/render no faster than 4.
- **Plan**: [2026-12-08-boot-speed.md](superpowers/plans/2026-12-08-boot-speed.md).

## 9. Sound microphone & output latency; integrated/no-dGPU fallback
- **State**: Audio output works cleanly on Windows WASAPI; microphone input is not implemented yet ([2026-12-12-sound.md](superpowers/plans/2026-12-12-sound.md)). Systems without a discrete D3D12 GPU do not automatically switch to software rendering in `beringia desktop`, and integrated GPUs are untested.

## 10. System image & security posture (on hold / lower priority)
- **Unsealed System volume & SIP `0x6f`**: Keeping `CSR_ALLOW_UNRESTRICTED_FS` (`0x6f`) and `amfi_get_out_of_my_way=1` is currently on hold by user decision (`docs/research/2026-12-07-system-image-root-fix.md` §9.10); enabling SIP `0x6d` blocks loading the ad-hoc-signed `XnuCpuMetal.bundle` and triggers Data-volume SIP alerts.
- **Developer tools & Finder/Spotlight verification**: `tests/e2e/developer-tools.sh` (Xcode CLT / Homebrew / pkg / DMG) has not been run yet; `mds`/Spotlight stability with post-boot mounts on the container image needs a fresh check.
- **WSL proxy TUN interaction**: On hosts using a Windows TUN proxy (`mihomo`), WSL's own new TCP connections can stall while macOS runs unless `tun.stack` is set to `gVisor` ([2026-12-04-high-refresh.md](research/2026-12-04-high-refresh.md)).
- **Window stays open after macOS shutdown** ([issue #1](https://github.com/cxgreat2014/Beringia/issues/1)): Fixed in `beringia desktop` (`15857c95`); verify all launch modes from `beringia-ui.exe`.
