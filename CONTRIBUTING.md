<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Contributing to Beringia

Beringia is developed in the open; issues and pull requests are welcome.

## You do NOT need macOS assets or a WSL2 test rig to contribute

Over half of Beringia is pure Rust and compiles/tests on any standard Linux (or Windows) machine with just `rustup` and `libclang-dev`—no Apple binaries, no KDK, no `.wslconfig` changes, and no kernel modules required.

| What you have | Where you can work right away | How to test locally |
|---|---|---|
| **Any Linux / WSL / macOS with Rust** | `crates/app` (GUI control panel), `crates/windows` (protocol/pairing/sound logic), `crates/formats` (Apple archive/pkg/im4p/pbzx parsers), `crates/image`, `crates/kc`, `crates/cli`, `crates/core`, `crates/artifacts`, `crates/perf`, `crates/checks`, `crates/shots`, `crates/runs`, `crates/viewer`, `crates/input`, `xtask` | `cargo xtask check` |
| **Linux + `gcc-mingw-w64-x86-64`** | Everything above + Windows cross-compile checks (`beringia-ui.exe`, `beringia-windows.exe`, `beringia.exe`, `beringiad.exe`) | `cargo clippy --locked --target x86_64-pc-windows-gnu -p beringia-windows -p beringia-app -p beringia -p beringia-winhost --all-targets -- -D warnings` |
| **Linux + kernel headers (`linux-headers-*`)** | `native/linux/host/`, `native/linux/loader/`, `native/include/beringia/` | `make -C native/linux/host KDIR=/lib/modules/$(uname -r)/build` and `make -C native/linux/loader ...` |
| **WSL2 + macOS 26.5.1 (25F80) assets + KDK** | Full real-machine boot, `native/macos/kexts/`, `crates/metal-plugin`, `crates/guest-*`, `patches/xnu/`, acceptance & e2e gates | `docs/setup/wsl2.md` & `docs/development/testing.md` |

See [crates/README.md](crates/README.md) for the full 5-domain map of every crate and [docs/architecture.md](docs/architecture.md) for how the pieces connect.

## Quick local verification

Before opening a PR, run the single local preflight command from the repository root:

```sh
cargo xtask check
```

This runs `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo xtask bindings --check`, `cargo xtask docs`, `scripts/check-spdx.sh`, `scripts/ci/shellcheck.sh`, and verifies zero `.py` files exist.

## Ground rules

- **No Apple binaries** in the repository or in pull requests (kernels, kexts, KCs, trust caches, SDK/KDK content, disk images, or the DSMOS key).
- **Respect the license line.** `native/linux/host/` (`GPL-2.0-only`) may use Linux internals and must not include XNU code. `native/linux/loader/`, `native/macos/kexts/` and `patches/xnu/` (`APSL-2.0`) must not include Linux code or headers beyond `native/linux/host/include/beringia/host.h`. Interface headers in `native/include/beringia/` that cross the line are `MIT`.
- **Every file has an `SPDX-License-Identifier`** (`scripts/check-spdx.sh` runs in CI).
- **XNU changes are patches** in `patches/xnu/`, one topic per patch, generated with `git format-patch` from a tree prepared by `beringia xnu prepare` (`beringia xnu export` regenerates them). Hosted changes are guarded by `beringia_hosted()` so the patched tree still builds and behaves as a stock kernel when not hosted.
- **Evidence for claims.** A milestone or real-machine fix is "done" when its effect is observed (log excerpt, test output, or run ID) and linked in the PR.
- **Decisions with real alternatives** get an ADR in [docs/adr/](docs/adr/README.md).

## CI workflows

`.github/workflows/ci.yml` runs on every push and PR:
- **lint**: SPDX headers, `shellcheck` (`scripts/ci/shellcheck.sh`), and no-Python guard.
- **xnu-patches**: verifies `patches/xnu/series` applies cleanly to the pinned XNU tag (`crates/core/src/rules.rs`).
- **modules**: builds `native/linux/host` and `native/linux/loader` against the runner's kernel headers.
- **rust**: `cargo xtask bindings --check`, `cargo xtask docs`, `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, and `cargo test --workspace --locked`.
- **windows-cross**: cross-lints `beringia-windows`, `beringia-app`, `beringia`, and `beringia-winhost` for `x86_64-pc-windows-gnu`.

`.github/workflows/build.yml` runs deeper builds via scripts under `scripts/ci/` (each runnable locally):

| Job | Script | What |
|---|---|---|
| `macos-cross` | `scripts/ci/macos-cross.sh` | Cross-compiles `XnuCpuMetal.bundle`, remote client, and `crates/guest-*` for `x86_64-apple-darwin` (skips with a notice on forks without the private `BERINGIA_MACOS_SDK_URL` secret). |
| `modules-wsl` | `scripts/ci/modules.sh [KDIR]` | Builds host, loader, and `tests/*/kmod` with `W=1` against the pinned WSL2 kernel (`microsoft/WSL2-Linux-Kernel`). |
| `userspace` | `scripts/ci/userspace.sh [OUT]` | Runs C/C++ ring and channel tests under ASan and UBSan without hardware. |

## Style

- **Rust**: `cargo fmt` (`rustfmt.toml`, 120-column max width) and `cargo clippy --workspace --all-targets -- -D warnings`.
- **C / C++**: Linux kernel style in `native/linux/host/`; XNU style (tabs, XNU brace style) in `patches/xnu/` and `native/linux/loader/`.
- **Shell**: `bash`, `set -euo pipefail`, source `scripts/lib/env.sh`, no hard-coded machine paths, clean under `shellcheck`.

## Commit messages

Use Conventional Commits: `type(scope): summary`, with a body explaining *why* and how it was verified.
- **Types**: `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `chore`, `ci`.
- **Scope**: crate or directory touched (`host`, `loader`, `xnu`, `kexts`, `gpud`, `metal-plugin`, `app`, `windows`, `image`, `cli`, `xtask`, ...); separate multiple scopes with commas.
