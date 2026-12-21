# Contributing

Beringia is developed in the open; issues and pull requests are welcome.

## Ground rules

- **No Apple binaries** in the repository or in pull requests (kernels, kexts, KCs, trust caches, SDK/KDK content,
  disk images, screenshots with private data are fine to discuss but not to commit as assets).
- **Respect the license line.** `native/linux/host/` (GPL-2.0-only) may use Linux internals and must not include XNU code.
  `native/linux/loader/`, `native/macos/kexts/` and `patches/xnu/` (APSL-2.0) must not include Linux code or headers beyond `native/linux/host/include/beringia/host.h`.
- **Every file has an `SPDX-License-Identifier`** (`scripts/check-spdx.sh` runs in CI).
- **XNU changes are patches** in `patches/xnu/`, one topic per patch, generated with `git format-patch` from a tree
  prepared by `beringia xnu prepare` (`beringia xnu export` regenerates them). Hosted changes are guarded by
  `beringia_hosted()` so that the patched tree still builds and behaves as a stock kernel when not hosted.
- **Evidence for claims.** A milestone or a fix is "done" when its effect is observed (log excerpt, test output) and
  the evidence is linked in the pull request.
- Decisions with real alternatives get an ADR in `docs/adr/`.

## CI

`.github/workflows/ci.yml` checks the SPDX lines, shellcheck, that no Python files remain, that `patches/xnu/series` applies, that the
modules build against the runner's own kernel, and the Rust workspace: `cargo xtask bindings --check`, `cargo xtask docs` (the Markdown files' links and anchors, and
no machine's paths in the current documents), `cargo fmt --check`,
`cargo clippy -D warnings` and `cargo test`. `.github/workflows/build.yml` runs one script of `scripts/ci/` per
job, and each runs the same way on a developer's machine:

| Job | Script | What |
|---|---|---|
| `macos-cross` | `scripts/ci/macos-cross.sh` | the CPU Metal plugin, the remote client and the macOS-side programs, cross-compiled for x86_64 macOS with the repository's scripts. It needs the macOS SDK, which is Apple's and not redistributable: CI takes it only from the `BERINGIA_MACOS_SDK_URL` secret (a private tarball), never caches or uploads it, and skips with a notice without it. Caches hold open source only (the fetched sources, LLVM built for macOS, cargo's registry) |
| `modules-wsl` | `scripts/ci/modules.sh [KDIR]` | the host and loader modules of both instances and the test modules (`tests/*/kmod`) with `W=1` against the WSL2 kernel (`microsoft/WSL2-Linux-Kernel` at the pinned tag, `Microsoft/config-wsl` plus `scripts/ci/wsl-kernel.config`, vmlinux's symbols for modpost); any warning but objtool's fails. It cleans the module directories first: run it on a copy |
| `userspace` | `scripts/ci/userspace.sh [OUT]` | the tests that need no hardware, under ASan and UBSan: `ring.h` as C++ and C11, `gpu/dxg/test/ring`, the console channel's tests (`crates/cli/tests/chan.rs`) over a Unix socket |

`scripts/ci/shellcheck.sh` (the lint job's shellcheck) checks every shell script in the tree, bash or POSIX sh by its
first line.

## Style

- Rust: `cargo fmt` (`rustfmt.toml`, 120-column lines) and `cargo clippy --workspace --all-targets -- -D warnings`.
- C: Linux kernel style in `native/linux/host/`; XNU style (tabs, XNU's brace style) in `patches/xnu` and `native/linux/loader/`.
- Shell: `bash`, `set -euo pipefail`, source `scripts/lib/env.sh`, no hard-coded user paths.

## Commit messages

`type(scope): summary`, body explaining why. Types: `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `chore`, `ci`.
The scope is the part touched, by its directory or crate (`host`, `loader`, `xnu`, `kexts`, `gpud`, `app`, `windows`,
`image`, `cli`, ...); several are separated by commas (`feat(app, windows): ...`).
