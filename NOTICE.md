# Notices

## Upstream code Beringia builds or patches (fetched at pinned revisions, never committed)

| Project | License | Use |
|---|---|---|
| [XNU](https://github.com/apple-oss-distributions/xnu) `xnu-12377.121.6` | APSL-2.0 | The hosted kernel; `patches/xnu/` modify it |
| [macOS-DroidVM](https://github.com/Droid-VM/macOS-DroidVM) | see upstream | Linux-hosted Darwin toolchain support, XNU Linux build support (adapted in `patches/xnu/build/0001`), pre-generated iig output |
| [cctools-port](https://github.com/tpoechtrager/cctools-port), bootstrap_cmds (MIG) | APSL-2.0 | Mach-O linker and tools, MIG |
| LLVM | Apache-2.0 WITH LLVM-exception | Compiler |
| Linux (microsoft/WSL2-Linux-Kernel) | GPL-2.0 | The host kernel |
| [OpenCorePkg](https://github.com/acidanthera/OpenCorePkg) | BSD-3-Clause | OcAppleKernelLib links Apple's kexts into the prelinked kernel (`tools/kc`); `tools/kc/kcinject.c` is derived from its `Utilities/TestKextInject` (Copyright (C) 2018, vit9696) |
| [audk](https://github.com/acidanthera/audk) (acidanthera's EDK2) | BSD-2-Clause-Patent | Headers OpenCorePkg's userspace build needs |
| [metal2vulkan](https://github.com/steelbrain/metal2vulkan) | GPL-2.0-or-later OR LGPL-3.0-or-later | The CPU Metal plugin's Metal runtime (`gpu/cpu-metal`) |
| [Vulkan-Loader](https://github.com/KhronosGroup/Vulkan-Loader) | Apache-2.0 | The Vulkan loader inside the CPU Metal plugin |
| [Mesa](https://mesa3d.org) (lavapipe) | MIT | The CPU Vulkan driver inside the CPU Metal plugin |
| [apfsprogs](https://github.com/eafer/apfsprogs) v0.2.1 | GPL-2.0 | `mkapfs` and `apfsck` for the system image (`tools/disk/build-apfsprogs.sh`, patched by `tools/disk/apfsprogs/`); a runtime package carries them with their sources |
| [linux-apfs-rw](https://github.com/linux-apfs/linux-apfs-rw) v0.3.22 | GPL-2.0 | The APFS module the image tools mount with; a runtime package carries it built for its kernel |
| [macos-UnifiedLogs](https://github.com/mandiant/macos-UnifiedLogs) `8d543d9` | Apache-2.0 (`LICENSES/Apache-2.0.txt`) | `unifiedlog_iterator`, a program of its own that decodes the hosted macOS's unified log for the harvest and the warm-up (`tools/debug/build-unifiedlog.sh`); a runtime package carries it with its license |

## Programs `beringia setup` downloads and runs (pinned, neither committed nor in a release)

- aria2c: [aria2](https://github.com/aria2/aria2) 1.37.0 (Copyright (C) 2006, 2019 Tatsuhiro Tsujikawa), GPL-2.0-or-later
  with an exception for linking OpenSSL, as the static x86_64 Linux build of
  [abcfy2/aria2-static-build](https://github.com/abcfy2/aria2-static-build) (its release asset; URL, size and sha256 in
  `crates/core/src/rules.rs`). That build links in OpenSSL (Apache-2.0), zlib-ng (Zlib), libxml2 (MIT), SQLite (public
  domain), c-ares (MIT) and libssh2 (BSD-3-Clause), as its `aria2c --version` lists them. `beringia toolchain setup`
  keeps it under the toolchain directory and downloads the macOS SDK and the CommandLineTools package with it; aria2's
  source is at the URL above.

## Reference project

[xnulinux](https://github.com/AFK-surf/xnulinux) (Copyright (c) 2026 Heyang Zhou and contributors; GPL-2.0-only /
APSL-2.0 / others per file) runs arm64 XNU as a Linux kernel module. Beringia is an independent x86_64 project that
follows its architecture. Any file adapted from xnulinux states so in its header and keeps the original license and
copyright notice. `gpu/cpu-metal/src/` (the CPU Metal plugin, GPL-2.0-or-later, and its shim, BSD-2-Clause-Patent, which xnulinux
adapted from [UniXNU/AdrenoMetal](https://github.com/UniXNU/AdrenoMetal)), `patches/mesa-lavapipe/`, `patches/metal2vulkan/` and parts of
`gpu/cpu-metal/scripts/` come from `xnulinux:gpu/xnu-cpu-metal`; `native/macos/kexts/BeringiaNet` (BSD-2-Clause-Patent) from its Ethernet driver,
and `crates/image/src/account.rs` (`beringia image patch gui-user`) and parts of `crates/image/src/settings.rs` (`hosted-settings`) (GPL-2.0-only) from its tools and disk script.
`gpu/dxg/test/t2/*.ll` are its `xnulinux:gpu/xnu-m2v-remote/t2.metal` (GPL-2.0-or-later) written as AIR.

## Apple software

No Apple binaries are part of Beringia. macOS, its kernel collections, kexts, trust caches, SDKs and Kernel Debug Kits
are Apple's; users supply their own. macOS is a trademark of Apple Inc. Beringia is not affiliated with Apple.

## Fonts

The control panel's fonts in `crates/app/assets/fonts/` (Inter 4.1, Noto Sans SC and JetBrains Mono 2.304) are under the
SIL Open Font License 1.1, each with its license beside it (`Inter-OFL.txt`, `NotoSansSC-OFL.txt`,
`JetBrainsMono-OFL.txt`); where they come from and how they were cut is in `crates/app/README.md`.

## Pictures

- `crates/icon/assets/` (the programs' icon, PNG and ICO) are rendered by `cargo xtask icons` from
  `crates/icon/svg/` (GPL-2.0-only), under the same license.
- `docs/images/readme/bering-strait-little-diomede.jpg` is
  [Little Diomede Island 2018 Drone Photo](https://commons.wikimedia.org/wiki/File:Little_Diomede_Island_2018_Drone_Photo.jpg)
  by Walter Holt Rose, from Wikimedia Commons, licensed
  [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0). Changes: scaled to 1920 pixels wide and cropped to
  1920x864. The changed picture is under the same license.
- `docs/images/readme/desktop.webp` and `docs/images/readme/lock-screen.webp` are unedited frames of the hosted macOS as
  Beringia's display server presented them (run `20261209-155152`). The software shown in them is its owners' (macOS and its applications: Apple Inc.); the
  screenshots are here to show what the project does.
