<!-- SPDX-License-Identifier: GPL-2.0-only -->
# ADR 0014: Distribution Boundaries and Stock WSL2 Kernel Compatibility

Status: Accepted (2026-12-09, Decisions D1–D5; Phase 0 I1/I2/I6).
Amended 2026-12-12: the user chose Rust for the Windows launcher too (one code base with the image builder and the
management command; `docs/superpowers/plans/2026-12-12-image-builder.md`). Item 4's C#/.NET 8 no longer holds; an ADR
of its own follows with that plan's phase 4.


Amended 2026-12-23 (`v1.1.0`, Option A): clean-room ABI stand-in headers (`patches/xnu/build/0004-zero-kdk-open-source-abi-stand-ins.patch`)
eliminated all 14 Apple KDK header dependencies from the hosted XNU build (`KDKROOT=""`, verified 0 `.d` files referencing KDK).
Consequently, the pure open-source APSL-2.0 `kernel.development{,.unstripped}` binary and Beringia's own self-authored kexts
contain zero Apple closed-source bytes and are pre-packaged in `beringia-wsl-runtime` under `prebuilt/build/xnu/` and `prebuilt/build/kexts/`,
reducing first-time setup on user machines by skipping local LLVM toolchain and XNU compilation (`--from-source` override retained).
All Apple closed-source binaries (`Apple*.kext`, `*.kc`, `*.pkg`, `*.dmg`, `*.ipsw`, `*.osk`, KDK trees) remain strictly forbidden.

## Context

New users previously had to compile a custom WSL2 kernel, cross-toolchain, LLVM/Mesa, XNU, and kernel collection
manually. Phase 0 research (`docs/research/2026-12-09-launcher-phase0.md`) established:

- **I1 (Stock WSL2 kernel):** Microsoft's stock WSL2 kernel (`6.18.58.1-microsoft-standard-WSL2`) differs from our
  custom kernel only by `CONFIG_CMA`. Modules built against the stock tag + extracted config match 12,117/12,117
  symbol CRCs and vermagic (`6bcf7d2`), and `host/mem.c` builds cleanly without CMA (`067a81f`). On Microsoft's kernel itself (2026-12-12) these modules
  load and pass the self-test, and macOS boots to the desktop (run `20261212-031326`) once linux-apfs-rw's `apfs.ko`
  is built against the same tree too: a runtime bundle carries three kinds of modules per kernel release
  (`host/`, `loader/`, `apfs.ko`). A second experiment the same day ran the whole round there (the self-test, three
  recorded boots, the display acceptance test, the e2e with 23 checks passed and none failed; runs `20261212-143242`,
  `20261212-144330`, `20261212-144908`), and Microsoft's kernel ships its own modules, `dm-snapshot.ko` among them.
  Since then the development machine runs on Microsoft's kernel too (the user's decision, 2026-12-12: no kernel of
  our own without a need for it); `docs/research/2026-12-09-launcher-phase0.md` has both experiments.
- **I2 (KDK required):** macOS OTA packages ship kext bundles without executables; KDK remains user-supplied.
- **I6 (Redistribution / D2):** Apple's KDK license forbids redistributing any portion of the KDK, and our current
  XNU build includes 14 KDK private headers.

## Decision

1. **No Apple material in release bundles (D2):** Prebuilt runtime archives contain only Beringia's own code and
   redistributable open-source components (modules, `beringia-gpud`, Mesa, viewer, tools, CPU Metal bundle, cross-toolchain).
   XNU and the kernel collection are always built/linked locally on the user's machine from user-supplied materials.
2. **Per-kernel runtime bundles (D3):** Runtime archives are keyed by Microsoft WSL2 kernel release
   (`beringia-runtime-<ver>-wsl<kver>.tar.zst`) so users do not replace their WSL2 kernel. When Windows Update
   upgrades the WSL2 kernel, `beringia doctor` detects the vermagic mismatch and prompts for the matching bundle.
3. **Dedicated WSL distro (D4):** Installed into a dedicated `Beringia` WSL distribution via `wsl --import`,
   leaving the user's existing Linux distributions untouched.
4. **Windows GUI launcher (D1/D5):** Single-file self-contained C#/.NET 8 WinForms `Beringia.exe`, code-signed
   before public release.
