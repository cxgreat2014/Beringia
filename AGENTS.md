<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Beringia Agent Engineering & Closed-Loop Verification Rules

This document defines non-negotiable engineering, deployment, and self-verification rules for any AI agent working on Beringia. **Never treat the user as a manual QA tester.** Every runtime change must be verified end-to-end by the agent on real hardware before handoff.

---

## 1. Zero-Bypass Build & Deployment Discipline

1. **Single Deployment Path Only**:
   - After modifying any runtime binary (`beringia-ui.exe`, `beringia`, `beringia-gpud`, `beringia-relay`, `beringia-agent`, `XnuCpuMetal.bundle`, `beringia_*.ko`, etc.), **always deploy via `cargo xtask deploy-local`** (or the equivalent atomic script that updates all 4 targets + `manifest.json` + `/usr/local/bin/beringia` symlink).
   - **Never** leave `/usr/local/bin/beringia` as a plain file copy; it MUST remain a symlink `-> /opt/beringia/target/release/beringia` so `beringia start` invoked from `C:\Program Files\Beringia` always resolves `BERINGIA_ROOT=/opt/beringia`.
   - **Always verify SHA-256 parity** across Windows (`C:\Program Files\Beringia\`), WSL (`/opt/beringia/prebuilt/...` & `/home/beringia/beringia-work/...`), `manifest.json`, and (after boot) inside the live macOS guest before claiming deployment succeeded.
2. **Disk Space Discipline**:
   - Keep `D:` clean: always set `CARGO_TARGET_DIR=C:\Windows\Temp\beringia-win-target` for Windows builds and `CARGO_TARGET_DIR=/tmp/beringia-linux-target` for WSL builds.
3. **Environment Constraints**:
   - **Never invoke `python` or `python3` inside the macOS guest**: fresh macOS installs lack Xcode CLT and pop up an interactive GUI prompt that hangs forever. Use `/bin/sh`, `osascript`, `sqlite3`, `defaults`, `ioreg`, `launchctl`, or Beringia's native Rust/ObjC binaries inside macOS.
   - **Never wait idly on `gh` uploads or GitHub Actions CI**: proceed with parallel coding/local testing while uploads run.

---

## 2. Change-to-Verification Gate Matrix (No Untested Handoff)

Unit tests alone are **never** sufficient to declare a runtime/UI/display/driver fix done. Every change MUST pass the matching real-hardware E2E probes **before** asking the user to test or cutting a release:

| Modified Subsystem | Mandatory Pre-Handoff Verification |
| --- | --- |
| `crates/windows/`, `crates/metal-plugin/`, `crates/displays*`, `crates/gpud/` | `E2E-01` (cold boot from `C:\Program Files\Beringia` + non-black first frame) + `E2E-02` (cursor mapping ≤ 2 px + resize latency) + **`E2E-04` (real hybrid detached-window drag 4-metric probe + visual screenshot self-audit)** |
| `crates/app/` (Control Panel UI, glass, storage, apps, settings) | **`E2E-05` (real DWM composited pixel translucency probe + storage + app icons + visual screenshot self-audit)** |
| `crates/cli/`, `native/`, `xtask/src/deploy.rs` | `E2E-01` full power lifecycle (cold boot from `C:\Program Files\Beringia` + pre/post-login reboot + clean shutdown) |
| `crates/guest-agent/`, `crates/input/`, clipboard / IME / BeringiaFS | `E2E-03` (32 KiB CJK/PNG clipboard + IME + BeringiaFS) + `E2E-08` (mutually exclusive IME / SSV / OTA) |
| Any Release (`vX.Y.Z`) | Full `cargo xtask e2e --tier full` generating a clean `target/e2e-receipt.json` bound to `HEAD` |

---

## 3. Perceptual & Temporal E2E Probes (Measuring What Human Eyes Feel)

Beringia is a cross-OS compositor. Counter checks (`published > 0`, `non_black >= 5%`, `blur_behind=true` in logs) are **insufficient**; E2E probes MUST assert real DWM-composited pixels and timing:

1. **Hybrid Detached-Window Drag 4-Metric Contract (`E2E-04`)**:
   - Launch a real high-contrast macOS window (e.g., System Settings / Calculator), switch to `borderless`, detach it onto Display 2 (`BeringiaSurface` HWND), and perform continuous real Win32 `SendInput` dragging across the Windows desktop + release.
   - Simultaneously sample `GetWindowRect`/`GetCursorPos` at ~120 Hz and capture a continuous sequence of real DWM desktop frames (`CopyFromScreen` / DXGI):
     1. **Smoothness (anti-choppy)**: effective window move cadence ≥ 50 Hz (target ≥ 60 Hz) and cursor-to-window tracking lag P95 ≤ 16 px during active drag.
     2. **Interior Stability (anti-jitter)**: cropped window interior across drag frames aligns with the pre-drag reference bitmap within ≤ 2 px shift and high pixel correlation (zero ±5–18 px interior shaking).
     3. **Edge & Trail Cleanliness (anti-ghosting / anti-flicker)**: window border band has zero anomalous wallpaper/black-strip flashes, and the vacated trail area matches the pre-drag desktop background with residual ghosting pixels < 0.5%.
     4. **Release Settle (anti-snapback)**: after mouse-up, window position settles without jumping back > 6 px and `WindowServer` `.ips` crash delta == 0.
2. **Real DWM Composited Translucency Contract (`E2E-05`)**:
   - Place a high-contrast solid backdrop window (e.g., `#FF00FF`) behind the real `beringia-ui.exe` Control Panel, capture the actual DWM-composited pixels over the overlap region, and assert measurable color bleed-through (proving true translucent blur-behind rather than 100% opaque rendering).
3. **Mandatory AI Visual Self-Audit**:
   - Visual E2E probes (`E2E-04`, `E2E-05`) write annotated contact-sheet PNGs (pre-drag, mid-drag frames, trail diff heatmap, post-release, control-panel backdrop bleed) to `C:\Users\Public\beringia-e2e\visual\`.
   - **Before reporting completion to the user, the agent MUST inspect the generated contact-sheet PNG(s) directly via `read_file`**. Any visible ghosting, flicker, clipping, tearing, blank frame, or wrong opacity MUST be fixed and re-verified before replying.

---

## 4. Invariants First & Bug-Fix Discipline (Red → Green → Lock)

1. **Define Joint Invariants Before Coding**:
   - Never optimize one symptom while breaking a sibling metric (e.g., fixing ghosting by dropping to 20 fps, or fixing 20 fps by introducing ±15 px jitter). Write down all joint SLOs up front and verify all of them together.
2. **Red → Green → Lock**:
   - For every reported bug: first reproduce or encode the failure invariant in unit/E2E tests, fix the root cause, verify on real hardware, and keep the regression test permanently.
3. **Session Takeover Etiquette**:
   - When the user asks to fix and self-verify a bug, take ownership of restarting macOS, running the real-hardware probes, visually auditing the captures, and restoring a clean running macOS desktop before handing back. Only pause to ask if taking over would discard unsaved user work in an unrequested context.
4. **Git Hygiene**:
   - Never commit `.claude/`, `CLAUDE.md`, temporary scratch files, or macOS credentials.
   - Never add AI co-author trailers to git commits.
