<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Architecture decision records

One file per decision that had a real alternative. Format: context, decision, consequences. Status is one of
*accepted*, *superseded by NNNN*, *proposed*.

| ADR | Decision | Status |
|---|---|---|
| [0001](0001-real-physical-memory.md) | XNU manages real, reserved physical memory | accepted |
| [0002](0002-full-world-switch.md) | XNU owns the CPU state (CR3, GDT, IDT, TSS, MSRs) while it runs | accepted |
| [0003](0003-interrupt-forwarding.md) | Hardware interrupts are forwarded to Linux with `int $vector` | accepted |
| [0004](0004-address-space-sharing.md) | Kernel-half sharing: PDPT-level in slot 511, physical addresses across the ABI | accepted |
| [0005](0005-own-platform-kexts.md) | Own platform kexts instead of AppleACPIPlatform | accepted |
| [0006](0006-target-macos-26-25A353.md) | Target macOS 26.0 (25A353) and xnu-12377.1.9 | accepted |
| [0007](0007-ram-from-cma.md) | Only the kernel's range is reserved; the rest of XNU's RAM is taken from Linux per run (CMA, `alloc_contig_pages`) | proposed |
| [0008](0008-remote-metal-device.md) | A remote Metal device: each process's `xnu_m2v.h` calls go through a shared ring to a Linux daemon on Mesa dzn (`/dev/dxg`) | proposed |
| [0009](0009-two-instances.md) | Two hosted instances at once: one pair of modules per instance, the reservation shared out, a snapshot disk per run | superseded by 0019 |
| [0010](0010-host-filesystem.md) | Windows drives as `/Volumes/C`, `/Volumes/D`: a vnode-ops file system kext whose requests (FUSE messages on an ADR 0008-style ring, calls 44-46) a Linux user-space server carries out on drvfs | accepted |
| [0011](0011-apfs-container-image.md) | The system image as an APFS container with a volume group (System, Data, Preboot, VM), built by a script from the OTA; the System volume booted unsealed | proposed |
| [0012](0012-trees-branches-and-run-locations.md) | Which trees and branches are current (gpu-main on work-144hz, main integrates, gpu12 frozen), where builds and runs live, and who owns which status document | accepted |
| [0013](0013-warm-golden.md) | The golden image is a warm one: the container booted and logged in to once at build time (`beringia image warm`), so that no run is a first boot and a first login |
| [0014](0014-distribution.md) | Distribution boundaries and stock WSL2 kernel compatibility | accepted |
| [0015](0015-rust-first-layout.md) | Rust first: one Cargo workspace at the root (`crates/`, `xtask/`), only what the platform requires in other languages (`native/`, `patches/`), each wire format and the configuration defined once | accepted |
| [0016](0016-macos-26-5-1.md) | macOS 26.5.1 (25F80) is the guest: XNU 12377.121.6 with the hosted series, the golden image in the native layout (the cryptexes in Preboot, grafted at boot), built from the full update package | accepted |
| [0017](0017-beringia-exe.md) | beringia.exe, the control panel: asks `beringia` in WSL, keeps Windows' side (VHDX, `.wslconfig`, downloads) its own, follows the design canvas | accepted |
| [0018](0018-the-user-sets-macos-up.md) | The user sets macOS up: a new install has no account, macOS's own Setup Assistant runs at the first start on the user's own system disk; the ready-made account stays as a mode | accepted |
| [0019](0019-dynamic-multi-instance.md) | Dynamic multi-instance architecture: single `beringia_host.ko` + `beringia_xnu.ko` managing N instances via `/dev/beringia-ctl`, `/dev/beringia/<N>/*`, central RAM/CPU pool, and expanded XNU `NKPT` | accepted |
| [0020](0020-windows-binaries-and-install.md) | Windows three-binary layout (`beringia.exe` CLI, `beringia-ui.exe` GUI with merged `--window` renderer, `beringiad.exe` daemon), standard `C:\Program Files\Beringia\` install + `PATH`, native `BeringiaFS` all-drives mount, and `beringia -- <cmd>` | accepted |
