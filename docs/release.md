<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Releases

See [ADR 0014](adr/0014-distribution.md) for what may be distributed (decision D2: nothing of Apple's, nothing built
from the KDK).

## What a release carries

1. `Beringia-<version>-windows-x64.exe`: the unified Windows GUI (`crates/app` + `crates/windows`, installed into
   `C:\Program Files\Beringia\beringia-ui.exe` per [ADR 0020](adr/0020-windows-binaries-and-install.md)). A running panel takes a newer
   published release (`crates/app/src/selfupdate.rs`, `docs/control-panel.md` "Updates"): the tag is `vX.Y.Z`, newer
   than the panel's version; the release carries `Beringia-<version>-windows-x64.exe` (or legacy `beringia-ui.exe`) and
   a line for it in `SHA256SUMS`. With the program it fetches the runtime package for the machine's WSL kernel, checks
   it against the same file, and replaces `/opt/beringia` with it.
2. `beringia-cli-<version>-windows-x64.exe`: the unified Windows CLI (`crates/cli`, renamed `beringia.exe` locally).
   Runs Windows host commands (`wsl restart`, `watchdog`) natively and forwards all macOS management commands
   (`start`, `stop`, `status`, `desktop`, `config`, `exec`, `-- <cmd>`, `console`, `logs`, `stats`, `disk`, `doctor`, `-i <N>`)
   directly into the `Beringia` WSL distribution (installed automatically beside `beringia-ui.exe` and added to `PATH`).
3. `beringia-wsl-runtime-<version>-<kernel_short>.tar.zst`: the WSL distribution a user's control panel imports on its
   first run (`wsl --import Beringia <folder>\wsl <package>`; `docs/control-panel.md` "First run": the panel asks the
   release of its own version, `releases/tags/vX.Y.Z`, for the package of the PC's WSL kernel — falling back to another
   kernel's package in the same release and building the kernel tree + `apfs.ko` during `runtime.link` — and checks it
   against `SHA256SUMS`; without the window: `Beringia-<version>-windows-x64.exe --install`). Canonical's Ubuntu 24.04
   WSL root file system with the packages Beringia's scripts and local builds need (no Python of its own: Ubuntu's
   `python3` stays in the base, Beringia adds neither it nor `pip`), `/opt/beringia` (the released commit's source
   without its `*.py`, the display path's prebuilt artifacts under `prebuilt/`, the WSL kernel's module build tree and
   `apfs.ko` under `kernel/<kernel>/`), a user `beringia` and systemd. `xtask/src/release.rs` says what goes in and why.
   XNU, the kernel collection and the system image are built on the user's machine from what it downloads (`beringia
   setup`, `crates/cli/src/install/setup.rs`). The package has no `aria2`: `beringia toolchain setup` fetches one pinned
   static aria2c with curl (aria2 1.37.0, abcfy2/aria2-static-build's release asset, its URL, size and sha256 in
   `crates/core/src/rules.rs`), checks it and keeps it under the toolchain directory (`aria2/aria2c`), then downloads
   the macOS SDK and the CommandLineTools package with it. It is a third-party program the user's machine downloads and
   runs, not one the release carries; its licence is in `NOTICE.md`.
4. `SHA256SUMS` over all release files (`sha256sum`'s format).

## Making one

0. Deploy and SHA-256 verify all local runtime artifacts against the exact commit to release, then run the real-hardware
   Tier B full E2E gate (`E2E-01`..`E2E-07`: power/reboot/shutdown + pre-login auto-fit, cursor accuracy & resize
   latency, 32 KiB bidirectional clipboard/IME/BeringiaFS, Desktop/Borderless/Windows live mode switching, Control Panel
   DWM glass/Storage/Apps/Icons, Metal CoreImage reflection + full app launch/drag/quit sweep with 0 new `.ips` crashes,
   and Windows/WSL CLI installation parity):

   ```sh
   cargo xtask deploy-local
   BERINGIA_E2E_USER=<user> BERINGIA_E2E_PASS=<pass> cargo xtask e2e --tier full --skip-deploy
   ```

   This writes a signed `target/e2e-receipt.json` bound to `git HEAD` (clean tree) and all 7 suite results. For quick
   pre-commit smoke checks during development, run `--tier core` (`E2E-01`..`E2E-03`); on a locked/CI Windows session,
   pass `--headless`. Never cut or publish a release if `cargo xtask e2e --tier full` fails or reports any kernel panic
   or new `.ips` crash.

1. On the machine where the Tier B E2E gate passed (with a clean git tree at the commit to release and `Cargo.toml`
   `[workspace.package].version` set to the release's):

   ```sh
   sudo -E env PATH="$PATH" cargo xtask release --version X.Y.Z    # [--fresh]: today's packages, not the cached layer
   ```

   It refuses without a matching clean-HEAD Tier B `target/e2e-receipt.json` (`--allow-unverified` is reserved for dev
   dry-runs only), without the display-acceptance gate, with a dirty tree, or when the scan finds an Apple file in the
   package. Output: `$BERINGIA_BUILD/release/` (the runtime package, local `Beringia-X.Y.Z-windows-x64.exe` and
   `beringia-cli-X.Y.Z-windows-x64.exe`, `SHA256SUMS`).
2. A draft release for the tag, with the runtime package and that `SHA256SUMS`:

   ```sh
   gh release create vX.Y.Z --draft --title vX.Y.Z "$BERINGIA_BUILD"/release/beringia-wsl-runtime-*.tar.zst "$BERINGIA_BUILD"/release/SHA256SUMS
   ```

3. Push the tag. `.github/workflows/release.yml` builds `Beringia-X.Y.Z-windows-x64.exe` and
   `beringia-cli-X.Y.Z-windows-x64.exe` from the tag's source (refused when the tag is not crates/app's version), checks
   the package as a user's machine gets it — its digest, `cargo xtask release --check` (unpacked: the scan, no `*.py` of
   Beringia's under `/opt/beringia`, its `RELEASE` against its name, the kernel tree, Beringia's CLI in a chroot) — and
   attaches both executables plus a unified `SHA256SUMS`.
4. Publish the draft. Until then no panel offers it.

`cargo xtask release --check PACKAGE` (as root) is the same check on any machine.

## CI runners

GitHub-hosted runners are not WSL2: the pipeline cannot load Beringia's modules or boot macOS; that acceptance is the
release machine's (step 1).
