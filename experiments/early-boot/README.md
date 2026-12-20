<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Early-boot bring-up tools (archived)

Archived from `tools/init/` and `scripts/ramdisk/` in Rust migration step 7
([ADR 0015](../../docs/adr/0015-rust-first-layout.md)).

## What these are

- `init/` (`hello.s`, `launchd.s`, `build.sh`): hand-assembled static x86_64
  Mach-O programs used during milestone M5 to verify that the hosted XNU kernel
  could enter user space, invoke BSD/Mach traps, and execute `/sbin/launchd`.
- `ramdisk/` (`build.sh`): builds a minimal HFS+ memory-disk root image
  (`memdev` boot argument, XNU hosted patch 0033) containing the static init
  binaries above.

## Status

Superseded by full macOS APFS golden-image boots (`beringia image build` and
`beringia experiment`). Kept here for historical reference only; see
[docs/research/m5-userspace-bringup.md](../../docs/research/m5-userspace-bringup.md).

Last commit where they lived at `tools/init/` and `scripts/ramdisk/`: `1f4c68f3`.
