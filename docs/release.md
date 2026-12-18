<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Releases

See [ADR 0014](adr/0014-distribution.md) for what may be distributed (decision D2: nothing of Apple's, nothing built
from the KDK).

## What a release carries

1. `beringia-runtime-<version>-wsl<kernel>.tar.zst`: the WSL distribution a user's control panel imports on its
   first run (`wsl --import Beringia <folder>\wsl <package>`; `docs/control-panel.md` "First run": the panel asks the
   release of its own version, `releases/tags/vX.Y.Z`, for the package of the PC's WSL kernel and checks it against
   `SHA256SUMS`; without the window: `beringia-ui.exe --install`). Canonical's Ubuntu 24.04 WSL root file system with the packages
   Beringia's scripts and local builds need (no Python of its own: Ubuntu's `python3` stays in the base, Beringia adds
   neither it nor `pip`), `/opt/beringia` (the released commit's source without its `*.py`, the display path's prebuilt
   artifacts under `prebuilt/`, the WSL kernel's module build tree and `apfs.ko` under `kernel/<kernel>/`), a user
   `beringia` and systemd. `xtask/src/release.rs` says what goes in and why. XNU, the kernel collection and the system
   image are built on the user's machine from what it downloads (`beringia setup`, `crates/cli/src/install/setup.rs`).
   The package has no `aria2`: `beringia toolchain setup` fetches one pinned static aria2c with curl (aria2 1.37.0,
   abcfy2/aria2-static-build's release asset, its URL, size and sha256 in `crates/core/src/rules.rs`), checks it and
   keeps it under the toolchain directory (`aria2/aria2c`), then downloads the macOS SDK and the CommandLineTools
   package with it. It is a third-party program the user's machine downloads and runs, not one the release carries;
   its licence is in `NOTICE.md`.
2. `beringia-ui.exe`: the control panel (`crates/app`). A running panel takes a newer published release
   (`crates/app/src/selfupdate.rs`, `docs/control-panel.md` "Updates"): the tag is `vX.Y.Z`, newer than the panel's
   version; the release carries `beringia-ui.exe` and a line for it in `SHA256SUMS`. With the program it fetches the
   runtime package for the machine's WSL kernel, checks it against the same file, and replaces `/opt/beringia` with it.
3. `SHA256SUMS` over both (`sha256sum`'s format).

## Making one

1. On the machine where the display path's acceptance passed (the package's artifacts are the ones it checked), a clean
   tree at the commit to release, crates/app's version set to the release's:

   ```sh
   sudo -E env PATH="$PATH" cargo xtask release --version X.Y.Z    # [--fresh]: today's packages, not the cached layer
   ```

   It refuses without the display-acceptance gate, with a dirty tree, or when the scan finds an Apple file in the
   package. Output: `$BERINGIA_BUILD/release/` (the package, a local `beringia-ui.exe`, `SHA256SUMS`).
2. A draft release for the tag, with the package and that `SHA256SUMS`:

   ```sh
   gh release create vX.Y.Z --draft --title vX.Y.Z "$BERINGIA_BUILD"/release/beringia-runtime-*.tar.zst "$BERINGIA_BUILD"/release/SHA256SUMS
   ```

3. Push the tag. `.github/workflows/release.yml` builds `beringia-ui.exe` from the tag's source (refused when the tag is not
   crates/app's version), checks the package as a user's machine gets it — its digest, `cargo xtask release --check`
   (unpacked: the scan, no `*.py` of Beringia's under `/opt/beringia`, its `RELEASE` against its name, the kernel tree,
   Beringia's CLI in a chroot) — and attaches
   `beringia-ui.exe` and a `SHA256SUMS` over both.
4. Publish the draft. Until then no panel offers it.

`cargo xtask release --check PACKAGE` (as root) is the same check on any machine.

## Not yet

No release has been published (2026-12-14: the repository's releases list is empty). GitHub-hosted runners are not
WSL2: the pipeline cannot load Beringia's modules or boot macOS; that acceptance is the release machine's (step 1).
