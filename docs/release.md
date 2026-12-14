<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Beringia Release & Runtime Packaging

See [ADR 0014](adr/0014-distribution.md) for distribution boundaries (Decision D2: no Apple files or KDK-built XNU binaries).

## Artifacts

1. `beringia-runtime-<version>-wsl<kernel>.tar.zst`: WSL distro rootfs importable via `wsl --import Beringia ...`.
   Contains Beringia's Linux kernel modules (matched by `Module.symvers` CRC to the target Microsoft WSL2 kernel),
   `beringia-gpud`, `beringia-relay`, Mesa dzn, `beringia` CLI, CPU Metal bundle, and Darwin cross-toolchain;
   `beringia-windows.exe`, the desktop's window, runs on Windows beside it.
2. `beringia.exe`: the control panel (`crates/app`, Rust; `cargo xtask windows`). A running panel updates itself from the
   newest release (`crates/app/src/selfupdate.rs`, `docs/control-panel.md` "Updates"): the release's tag is `vX.Y.Z`,
   newer than the panel's version, and it carries the asset `beringia.exe` and a line for it in `SHA256SUMS`
   (`sha256sum`'s format). A release without both is not offered.
3. `SHA256SUMS` and `THIRD-PARTY-NOTICES.txt`.

Not yet (r0 install plan B1): `.github/workflows/release.yml` still builds the retired .NET launcher and stages only
`tools/beringia` and two files of `scripts/lib` for the runtime; no release has been published (2026-12-14: the
repository's releases list is empty).

## Building a Runtime Bundle Locally

```sh
scripts/release/bundle.sh \
  --version 0.1.0 \
  --kernel "$(uname -r)" \
  --staging /path/to/staged-rootfs \
  --out dist/runtime
```

`bundle.sh` runs a compliance scan over the staging tree and aborts if any Apple binary, KDK header/kext,
XNU binary, kernel collection, macOS disk image, or DSMOS key file is present.

## Known CI Gap

GitHub-hosted `ubuntu-24.04` runners are not WSL2 and cannot load `beringia_host.ko`. CI verifies packaging,
compliance scanning, `beringia config show --json`, `beringia doctor --json`, and `.NET` unit tests. Full
`scripts/run/selftest.sh` verification requires a self-hosted Windows 11 + WSL2 runner.
