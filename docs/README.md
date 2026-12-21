<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Beringia Documentation

Start with the **Active Guides** below. Everything under **Historical Archive** is preserved for traceability and evidence checks—new contributors can safely skip it.

## Active Guides (Start here)

| Document | Audience | What it covers |
|---|---|---|
| [../README.md](../README.md) ([中文](zh-CN/README.md)) | Everyone | Overview, screenshots, release install & source build quick start |
| [architecture.md](architecture.md) | Developers | Two-world execution model, memory & interrupt design, display/GPU/audio/FS data paths, GPL/APSL boundaries |
| [../CONTRIBUTING.md](../CONTRIBUTING.md) | Contributors | Zero-hardware contribution guide, `cargo xtask check`, CI jobs, style & commit rules |
| [setup/wsl2.md](setup/wsl2.md) | Host setup | WSL2 kernel headers, `.wslconfig` memory reservation, disk space |
| [setup/macos-assets.md](setup/macos-assets.md) | Host setup | Obtaining macOS 26.5.1 (25F80) assets, KDK, and the DSMOS key |
| [usage.md](usage.md) | Daily use & dev | Building, running, display modes ([usage/display.md](usage/display.md)), apps & sound ([usage/applications.md](usage/applications.md)), networking & shares ([usage/network-and-folders.md](usage/network-and-folders.md)) |
| [control-panel.md](control-panel.md) | Windows users | `beringia-ui.exe` desktop control panel & first-run installer |
| [config.md](config.md) | Users & devs | `~/.config/beringia/config.toml` keys, `beringia config` CLI, precedence over `local.env` |
| [debugging.md](debugging.md) | Developers | Booting, reading panics & logs, symbolizing backtraces, [stopping & wedges](debugging/stopping-and-wedges.md), [WSL recovery](debugging/wsl.md) |
| [development/layout.md](development/layout.md) & [development/testing.md](development/testing.md) | Maintainers | Four-layer directory boundaries, build artifact manifests, real-machine acceptance gates |
| [release.md](release.md) | Maintainers | Building and verifying release packages (`cargo xtask release`) |
| [image-deviations.md](image-deviations.md) | Maintainers | Where Beringia's macOS system image still differs from a real Mac |

## Status & Decisions

- [../ROADMAP.md](../ROADMAP.md) — Milestones, 144 Hz target, and current priorities.
- [current-issues.md](current-issues.md) — Active open problems with concise evidence.
- [adr/](adr/README.md) — Architecture Decision Records (`0001`–`0018+`), recording why key design choices were made.

## Historical Archive (Newcomers can skip)

These files preserve historical measurements, finished implementation plans, and evidence registries checked by `cargo xtask docs evidence`:

- [research/](research/README.md) — Dated engineering investigations and performance records (point-in-time snapshots, not updated when code changes).
- [superpowers/plans/INDEX.md](superpowers/plans/INDEX.md) — Ledger of historical and active engineering plans.
- [history.md](history.md) — Day-by-day development log and closed issues.
- [baseline.md](baseline.md) — Pinned early bring-up baseline record.
- [audit/](audit/2026-11-prior-x86-attempt.md) — Post-mortem of the abandoned prior x86 bring-up attempt.
- [paths-moved.txt](paths-moved.txt), [runs-archived.txt](runs-archived.txt), [commits-elsewhere.txt](commits-elsewhere.txt) — Machine-readable registries used by `cargo xtask docs evidence`.
