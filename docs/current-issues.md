<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Current Open Issues

Active open problems in Beringia, grouped by user impact. Each entry summarizes the current state and points to its detailed evidence or investigation record.

For milestones and priorities see [../ROADMAP.md](../ROADMAP.md); for closed issues and older bring-up logs see [history.md](history.md#problems-removed-from-current-issuesmd) and [research/2026-12-02-performance-and-limits.md](research/2026-12-02-performance-and-limits.md). Archived run IDs are indexed in [runs-archived.txt](runs-archived.txt).

---

## 1. Display smoothness beyond 60 fps (target: 144 Hz at 1920x1080)
- **State**: Route C's >= 55 fps display acceptance gate is **passed** (`7dbde5ae`, 3 consecutive PASS runs: Phase A 61.4–67.6 fps, Phase B 65.3–71.0 fps, `metaltest --iosurface` 5/5 ok, `unknown=0 dropped=0 ack_fail=0`; [2026-12-09-display-frame-rate.md](research/2026-12-09-display-frame-rate.md) §8).
- **Remaining gap to 144 Hz at 1080p**: Host zero-copy (`ShareWithHost` / `vail_supported`) is `0` on the current WSLg host ([2026-12-06-vail-recheck.md](research/2026-12-06-vail-recheck.md)), so pixel copies remain on the display path.

## 2. Integrated GPU hardware validation & multi-instance Windows UI
- **Integrated GPUs**: Systems without `/dev/dxg`, `dzn_icd.json`, or `beringia-gpud` now automatically fall back to the software display path (`beringia_metal=0 beringia_present=0` + `beringia-viewer`) in `beringia desktop` (`78887382`). Intel/AMD integrated D3D12 GPUs remain untested on physical hardware.
- **Control panel multi-instance UI**: Dynamic multi-instance kernel/CLI support (up to 64 instances, [ADR 0019](adr/0019-dynamic-multi-instance.md)) is complete (`855405bb`); adding multi-instance UI & watchdog support to `beringia-ui.exe` / `beringiad.exe` is deferred.

## 3. System image & security posture (accepted design posture)
- **Unsealed System volume, SIP `0x6f` & AMFI off (pragmatic decision, 2026-12-22)**: Keeping `csrActiveConfig = 0x6f` (`CSR_ALLOW_UNRESTRICTED_FS`), `amfi_get_out_of_my_way=1`, and an unsealed read-only System volume (`Sealed: No`) is an **accepted design posture** for personal and developer installs — including self-setup (`own` mode, [ADR 0018](adr/0018-the-user-sets-macos-up.md)) — rather than a release blocker:
  - **Self-setup does not need them**: `beringia setup` → `image.prepare` → macOS Setup Assistant works cleanly as-is, and `0x6f` avoids the Data-volume `XProtect` alerts seen under partial SIP tightening.
  - **macOS built-in OTA updates do not apply**: Native SSV exists primarily to verify Apple OTA updates, which cannot be used under Beringia because XNU and the kernel collection are host-supplied. Users should leave macOS's own **Automatic Updates** off during Setup Assistant and apply updates through Beringia (`beringia macos install` / `beringia image build --update`); if the guest disk ever needs recovery, `beringia disk reset` recreates it cleanly from the immutable golden image.
  - **Why SIP `0x6d` is deferred**: Enabling `0x6d` blocks loading the ad-hoc-signed `/Library/GPUBundles/XnuCpuMetal.bundle` (causing WindowServer aborts / losing GPU acceleration) and fails on unflagged Data-volume SIP paths (`XProtect`, `mobileassetd`; [2026-12-07-system-image-root-fix.md](research/2026-12-07-system-image-root-fix.md) §9.7–9.10). Revisit **SIP tightening (`0x6d` + Data-volume `rootless.conf` flags + AMFI/Metal trust cache)** only if future enterprise/compliance use cases require `csrutil status` enabled or guest-root tamper prevention.
  - **Why SSV is a long-term non-goal**: On x86_64, XNU does not enforce `require_rootauth` and `apfs.kext` mounts an unsealed root read-only without kernel patches ([2026-12-12-image-builder-phase0.md](research/2026-12-12-image-builder-phase0.md) S4). No Linux APFS tool can generate Apple's `fext`/integrity hash tree to match Apple's signed `root_hash`, so implementing SSV for local user builds has prohibitive cost and fragility with no functional payoff.
- **WSL proxy TUN interaction**: On hosts using a Windows TUN proxy (`mihomo`), WSL's own new TCP connections can stall while macOS runs unless `tun.stack` is set to `gVisor` ([2026-12-04-high-refresh.md](research/2026-12-04-high-refresh.md)).

---

## Recently Resolved (2026-12-21)

- **Shutdown stall (`IOFramebuffer` paging-off gate), `is_ept_pmap` panic & early-boot RCU stall** (`d4235902`): Dedicated `fVBLWorkLoop` in `BeringiaFramebuffer`, XNU RCU spin-yield (`0080`), and `pmap_destroy` leaked PTE scrub (`0081`).
- **Display acceptance >= 55 fps Route C gate** (`7dbde5ae`): Managed buffer dirty tracking (`0013`), fast shared hash & wait dedup (`0014`), SSE4.2 CRC32 hash (`0015`), register-only display mode (`0016`), fused wait+display register (`0017`), staging buffer pooling (`0005`), and 1 ms deferred utility waiter (`crates/metal-plugin`).
- **8-CPU scaling & post-login CPU saturation** (`4eb60479`): ABI 6 `polling_mask`, batched mask `BERINGIA_CALL_IPI`, adaptive `idle_poll_us=100`, lockless `bh_kick`/`bh_timer_set` hot paths; `modules -> desktop` dropped from 24.55 s (4-CPU) / 21.31 s (8-CPU) to **18.81 s**, timer handling `-88%`, post-login saturation from 26 s to 3 s with zero 0%-idle seconds ([2026-12-12-boot-record.md](research/2026-12-12-boot-record.md) §11).
- **Microphone input, no-dGPU software fallback & developer tools E2E** (`78887382`): End-to-end on-demand microphone input (`BERINGIA_CALL_AUDIO_READ`, full-duplex `/dev/beringia/<N>/audio`, `BeringiaAudio` kext + HAL `OBJ_IN_STREAM`, `beringia-audiod` mic vsock/unix, Windows WASAPI `eCapture` on port `47951 + inst`; verified 1 kHz synthetic loopback `rms=0.3510 peak=0.5000 in_dropped=0`, state `[0, 1, 0]`); automatic software display fallback; CLT + `clang` 21 + `git` + `brew` verified; `mds`/Spotlight 0 crashes; [issue #1](https://github.com/cxgreat2014/Beringia/issues/1) verified clean shutdown.
- **Traffic-light hover glyphs, drag/corner-resize pairing, GPU renderer reconnect & 30-min stress**: Native macOS `×` / `−` / zoom hover glyphs in `beringia-windows.exe` (`chrome.rs` + `events.rs`); 3 ms active drag polling + interactive corner-resize interpolation (`displays-agent` + `pairing.rs`); same-process dead-renderer detection & warm reconnect (`0018`, `xr_ring.c`, `metal-plugin`, `gpud`; verified `PHASE1_OK -> DEATH_DETECTED -> RECONNECT_OK` on `dzn` loopback and flat `gpud` RSS on real hardware); `Terminal` quit hang & `Font Book` lavapipe `PassBuilder` exit crash fixed (30-min stress run `20261221-194802`: **48 rounds / 624 steps / 0 failures / 0 `.ips` crash reports**, `WindowServer`/`Dock`/`Finder`/`Chrome`/`iconservicesagent` 0/0 crashes).
