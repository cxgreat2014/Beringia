<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# CPU Metal for the hosted macOS

`XnuCpuMetal.bundle` gives the hosted macOS a Metal device that runs on the CPU, built entirely on Linux for x86_64:
Metal API → `XnuCpuMetalDevice` (an `IOGPUMetalDevice` subclass) → metal2vulkan (AIR → SPIR-V, the Metal runtime on
Vulkan) → the Khronos Vulkan loader → Mesa lavapipe (llvmpipe, LLVM's JIT). The plugin and its bridge are xnulinux's
`xnulinux:gpu/xnu-cpu-metal` (github.com/AFK-surf/xnulinux, at `dc8b093`), rebuilt for x86_64; the kernel side is
`BeringiaMetalAccelerator` in `native/macos/kexts/BeringiaFramebuffer` (boot argument `beringia_metal=1`), an `IOAccelerator` that
names the plugin. Here the plugin is loaded only with `CSR_ALLOW_UNRESTRICTED_FS` (`csrActiveConfig` 0x6f): at 0x6d
no process logged a line of it (runs `20261207-235719`, `20261208-012807`), at 0x6f it did (display acceptance run
`20261208-021740`); which check refuses it without that bit (Metal's own, AMFI's library validation, or the
unprotected `/Library/GPUBundles`) is not verified. Platform processes (WindowServer, Setup Assistant) load an
ad-hoc-signed plugin only with `amfi_get_out_of_my_way=1`, as on xnulinux.

Run `20261129-171848` (`beringia_pci=1 beringia_accel=0 beringia_metal=1 amfi_get_out_of_my_way=1`):
`MTLCreateSystemDefaultDevice` is `llvmpipe (LLVM 22.1.8, 256 bits)`, a blit and a compute kernel compiled at run time
give correct results (`crates/guest-probes/src/bin/metaltest.rs`), and the first-boot welcome screen draws (it needs Metal).

## Build (on the Linux host)

The plugin (`crates/metal-plugin`) and bridge (`crates/m2v-bridge`) are built by `cargo xtask metal` (`xtask/src/metal.rs`):

    cargo xtask metal fetch     # pinned upstream sources into $BERINGIA_WORK/gpu/src (never committed)
    cargo xtask metal m2v       # metal2vulkan bridge (crates/m2v-bridge, target x86_64-apple-darwin)
    cargo xtask metal llvm      # LLVM 22 static libraries (X86) + an llvm-config for the cross build
    cargo xtask metal lavapipe  # Mesa lavapipe (meson cross build; meson from a venv)
    cargo xtask metal vkloader  # the Vulkan loader
    cargo xtask metal bundle    # -> $BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle
    cargo xtask metal all       # run all steps in order (skips llvm if already cached)

`BERINGIA_JOBS` (default 4) sets the parallelism; LLVM at -j12 ran the Windows host out of memory once. The C/C++ side
uses `scripts/darwin-cc`/`darwin-c++` (host clang-21, the macOS SDK, ld64.lld) and `scripts/darwin.cmake`; Rust needs
rustup with the `x86_64-apple-darwin` target; Mesa's meson setup needs `glslangValidator` on the host (Debian/Ubuntu:
`glslang-tools`). Install into a run's disk copy:

    experiment.sh --image-patch "beringia image patch copy-into $BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle /Library/GPUBundles/XnuCpuMetal.bundle"

## Upstream, fetched at pinned revisions and never committed

| Project | Revision | License |
|---|---|---|
| metal2vulkan | `d9236a8` (v0.2.0) | GPL-2.0-or-later OR LGPL-3.0-or-later |
| Vulkan-Loader | vulkan-sdk-1.4.363.0 | Apache-2.0 |
| Mesa (lavapipe) | 26.3.1 | MIT |
| LLVM | 22.1.8 | Apache-2.0 WITH LLVM-exception |

`patches/metal2vulkan/0001-0003` are xnulinux's (under metal2vulkan's license); its arm64e and Venus patches are not
needed here. `0004` is Beringia's (under the same license): `BGR10A2Unorm` as a render target on a device that renders
no `A2R10G10B10_UNORM_PACK32`, dzn among them ([crates/gpud](../../crates/gpud/README.md#bgr10a2unorm-on-dzn)); it changes
nothing on lavapipe, which renders that format.

`patches/mesa/0001` and `0002` are xnulinux's Mesa patches 0002 and 0003 (MIT, each says where it comes from); its
arm64-only Mesa patches 0001 and 0004 are not needed here.
- 0001: a pushed descriptor set keeps its immutable samplers. Without it, iconservicesagent crashes in lavapipe when it
  draws icons (SIGSEGV, 17 times in a row in run `20261201-054038`). launchd then delays its next start by more than
  ten minutes, the Dock's icons stay blank, and an application that asks iconservices for an icon synchronously (Chrome
  building its Share menu) hangs until then. With the patch the Dock shows its icons, and Chrome's menus open at once
  (run `20261201-061639`).
- 0002: the threads Mesa starts leave SIGBUS, SIGILL, SIGFPE and SIGTRAP unblocked. On Darwin a fault whose signal is
  blocked on the faulting thread is not delivered, so the thread faults forever at full CPU instead of crashing.
