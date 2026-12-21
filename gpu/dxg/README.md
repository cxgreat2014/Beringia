<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# dzn: Vulkan on the host GPU through WSL2's /dev/dxg (D0, feasibility)

The CPU Metal plugin (`gpu/cpu-metal`) runs Metal as metal2vulkan → Vulkan → lavapipe inside the hosted macOS. The
plan is to run that Vulkan on the Windows host's GPU instead: WSL2 gives Linux D3D12 through `/dev/dxg` (the
paravirtualized GPU of `dxgkrnl`, with Microsoft's `libd3d12.so`/`libdxcore.so` and the GPU vendor's user-mode driver
in `/usr/lib/wsl`), and Mesa's **dozen** (dzn, `-Dvulkan-drivers=microsoft-experimental`) is a Vulkan driver over
D3D12. In later stages the macOS side sends metal2vulkan's calls to a Linux process that makes them on dzn. This stage
answers whether dzn builds reproducibly here and how metal2vulkan's own tests fare on it, and makes the first such
calls from inside the hosted macOS, over TCP from an unsandboxed process ([the macOS half](#the-macos-half-verified)).
Everything below was
measured on 2026-12-01 in the WSL distribution Ubuntu-24.04 (kernel 6.18.58.1-microsoft-standard-WSL2, 20 CPUs) on an
NVIDIA GeForce RTX 3060 Ti (driver 610.88, `nvidia-smi`), while a hosted macOS run used the same machine.

## Build

    gpu/dxg/scripts/build-dzn.sh             # -> $BERINGIA_WORK/gpu/dzn/{install/lib/libvulkan_dzn.so,dzn_icd.json}
    VK_DRIVER_FILES=$BERINGIA_WORK/gpu/dzn/dzn_icd.json vulkaninfo --summary

`build-dzn.sh` checks the tarball against fetch-sources.sh's sha256 (fetching it if it is missing), extracts it again
under `$BERINGIA_WORK/gpu/dzn/src` (the lavapipe tree carries the CPU Metal patches and is not written to), puts
DirectX-Headers v1.619.1 (commit `9e393d6`, the version Mesa's wrap names) where the wrap expects it, builds with
`--wrap-mode=nodownload` (Vulkan only: no window system, no Gallium, no LLVM), copies meson's ICD manifest to
`dzn_icd.json` and checks that the loader, given that manifest alone, finds a `DRIVER_ID_MESA_DOZEN` device. Meson comes
from the venv `build-lavapipe.sh` uses (meson 1.12.1). This is a native build with the host's gcc 13.3; meson found
libdrm 2.4.125, zlib 1.3, libelf 0.190, libudev, SPIRV-Tools 2025.1.1, bison and flex among the distribution's packages,
all already installed here. `vulkaninfo` (vulkan-tools) does the check.

| Step (verified) | Time |
|---|---|
| clean build, -j8, no ccache (534 ninja steps), DirectX-Headers already fetched | 39 s (meson setup 15 s, ninja 24 s) |
| first run, ccache warm from an earlier build of the same tree | 192 s, of which 134 s a GitHub connect that timed out and was retried |
| second run (nothing to do) | 1 s |

## The device (verified, `vulkaninfo`)

`Microsoft Direct3D12 (NVIDIA GeForce RTX 3060 Ti)`, `DISCRETE_GPU`, apiVersion 1.2.363, driverVersion 26.3.1,
`DRIVER_ID_MESA_DOZEN`, conformanceVersion 0.0.0.0 (dzn prints "not a conformant Vulkan implementation"). Memory: a
15.93 GiB host-visible system heap and a 7.84 GiB device-local heap that the host cannot map (no ReBAR type).
`maxMemoryAllocationCount` 4096, `maxComputeSharedMemorySize` 32768, `maxBoundDescriptorSets` 8,
`maxPushConstantsSize` 128, subgroup size 32. 47 device extensions (Ubuntu's lavapipe: 161). It has
`bufferDeviceAddress`, `timelineSemaphore`, descriptor indexing, dynamic rendering, synchronization2,
`VK_KHR_external_memory_fd`/`external_semaphore_fd`, `shaderFloat16`, `shaderInt16`, `shaderInt64`, `shaderFloat64`,
`geometryShader`, BC textures.

### What it lacks that metal2vulkan uses or asks for

Absent on dzn and present on lavapipe (from the two `vulkaninfo` dumps): `VK_EXT_external_memory_host`,
`VK_KHR_push_descriptor`, `VK_EXT_robustness2`, `VK_EXT_image_robustness`, `VK_EXT_extended_dynamic_state`,
`VK_KHR_maintenance4`/`5`, `VK_EXT_shader_demote_to_helper_invocation`, `VK_KHR_shader_terminate_invocation`,
`VK_KHR_8bit_storage`, `VK_KHR_vulkan_memory_model`, `VK_KHR_shader_quad_control`, `VK_EXT_4444_formats`,
`VK_EXT_custom_border_color`, `VK_EXT_graphics_pipeline_library`, `VK_EXT_host_image_copy`, `VK_EXT_mesh_shader`,
`VK_EXT_transform_feedback`, `VK_EXT_fragment_shader_interlock`, `VK_EXT_line_rasterization`,
`VK_EXT_depth_clip_enable`, `VK_EXT_shader_atomic_float`, `VK_KHR_shader_atomic_int64`, `VK_KHR_index_type_uint8`,
`VK_KHR_sampler_ycbcr_conversion`, `VK_EXT_external_memory_dma_buf`, `VK_EXT_conditional_rendering`,
`VK_EXT_provoking_vertex`. Features off:
`tessellationShader`, `shaderInt8`, `storageBuffer8BitAccess`, `dualSrcBlend`, `logicOp`, `wideLines`,
`largePoints`, `multiViewport`, `shaderOutputLayer`, `shaderOutputViewportIndex`, `sparseBinding`,
`variableMultisampleRate`. Neither has `VK_KHR_pipeline_binary`.

What metal2vulkan's runs (below) showed it refuses or works around on this device:

- **Host memory** (`Unsupported { feature: HostMemory, needs: ExtExternalMemoryHost }`): no-copy buffers over the
  caller's pages (`newBufferWithBytesNoCopy`), host-page textures and the runtime's host-RAM paths. The largest single
  cause of failures; in the remote design the caller's pages are in another machine anyway, but the daemon will have
  to copy.
- **Formats**: `D32_SFLOAT_S8_UINT` as a depth/stencil attachment (Metal's `Depth32Float_Stencil8`),
  `R5G5B5A1_UNORM_PACK16` sampled, the 4444 formats, `A2B10G10R10_UNORM_PACK32` as a colour attachment; linear
  (row-pitched) images, so a texture over a buffer's bytes is a shadow copy rather than in place.
- **Render features**: framebuffer fetch (needs `fragmentShaderPixelInterlock` or rasterization-order attachment
  access), programmable sample positions, stencil export, alpha-to-one, dual-source blending, border-colour swizzle.
- **Shaders**: `ShaderQuadControl` (simdgroup counts around a discard). The lane's logs show tessellation drawn
  emulated (`emulated-tessellation-draws`), amplified draws through a synthesized geometry stage
  (`synthesized-geometry-stage`), and `implementation-defined-reconvergence` ("the device does not reconverge
  maximally": simdgroup operations after divergent control flow), which lavapipe did not announce for t2's shaders.
- **Placement**: a 16x16 RGBA8 texture in a heap takes 0x10000 bytes at an alignment of 0x10000 (D3D12's 64 KiB
  placement) where Metal answers 0x400 at 0x80 (`heap_placement` example, `heap-texture-larger-than-metal`).

## Tests

Scripts (run from the repository, outputs in `$BERINGIA_WORK/gpu/dzn/results`):

    gpu/dxg/scripts/test-m2v.sh setup          # rustup + the tree's nightly + cargo-nextest in $BERINGIA_WORK/gpu/dzn/rust,
                                               # a copy of $BERINGIA_WORK/gpu/src/metal2vulkan in $BERINGIA_WORK/gpu/dzn
    gpu/dxg/scripts/test-m2v.sh examples       # the runtime's five documented examples, dzn and lavapipe
    gpu/dxg/scripts/test-m2v.sh lane           # metal2vulkan's --cfg m2v_gpu device lane on dzn
    gpu/dxg/scripts/test-m2v.sh conformance    # the conformance replay, each case in its own process: dzn, lavapipe
    gpu/dxg/scripts/test-m2v-remote.sh         # xnulinux's xnu-m2v-remote server and its t2/t3 tests, dzn and lavapipe

The tree is metal2vulkan `d9236a8` (v0.2.0) with `patches/metal2vulkan` applied, built with its pinned
`nightly-2026-11-03` (rustc 1.101.0-nightly 1c3a65069), cargo-nextest 0.9.152, and the crates in
`gpu/dxg/metal2vulkan.Cargo.lock` (66 packages; the tree keeps no lock file). Two things about this host: the
workspace's `metal2vulkan:scripts/rustc-wrapper` is a `#!/bin/sh` script, and Ubuntu's dash drops `CARGO_BIN_EXE_scratch-holder`
(a name with a hyphen) from the environment it passes on, so a conformance test does not compile: the scripts set
`RUSTC_WRAPPER=` (the tree's documented way to run rustc directly). The lane's engine and L4 tests need
`VK_LAYER_KHRONOS_validation` with `VK_EXT_layer_settings`; Ubuntu 24.04's `vulkan-validationlayers` (1.3.275,
installed for this) has the layer but not the extension.

### Runtime examples (verified)

| Example | dzn | lavapipe (Mesa 25.2.8, LLVM 20.1.2) |
|---|---|---|
| compute_dispatch | pass, 0.76 s | pass, 0.17 s |
| render_to_texture | pass, 0.67 s | pass, 0.12 s |
| indirect_command_buffer | pass, 0.63 s | pass, 0.11 s |
| heap_placement | pass, 0.64 s | pass, 0.10 s |
| adopted_buffer | pass, 0.65 s | pass, 0.10 s |

Each is one process (`test-m2v.sh examples`, a second run; the first took 0.68 to 1.64 s on dzn); on dzn about
0.5 s of it is making the device.

### The device lane (verified)

`metal2vulkan:scripts/device-lane/device-lane --profile debug`, everything `--cfg m2v_gpu` adds: 3529 tests (2270 validation,
1245 runtime, 14 conformance), 221 of them `#[ignore]`d, 3308 run in 27 shards of 4 test threads. 2393 s with the
build (346 s for the plain and cfg builds before it, at -j8).

| | tests |
|---|---|
| pass | 2803 (84.7%) |
| fail | 476 |
| SIGSEGV | 29 |

Shards that passed whole: `conformance-cases.buffer_target_clears` (14), `validation-runtime_lane.ycbcr_srgb_twins`
(41); `results/lane-dzn-failures.tsv` has each failure's message. The validation layer was installed while the lane
ran (the engine shard ran without it), and 10 tests met the driver refusing a device (`ERROR_INITIALIZATION_FAILED`
with 5 queues, then with 2) while other test processes held devices.

Every one of the 505 was run again alone (by hand, not by these scripts: `cargo nextest run -j 1` with a filter
naming them, 1036 s, the layer installed; a test still running after 150 s was killed): 24 passed, and a stretch of
validation tests met the driver refusing devices again (133) and crashing (171). The first refusal came right after
a commit-work test that, run alone later, printed "D3D12: Removing Device." (its device removed) and failed with
`OutOfMemory(Host)`. Those 171 were run once more, alone, five seconds apart (`results/lane-dzn-paced`, 1577 s):
11 passed, 150 failed, 9 crashed, 1 ran past 180 s, none met a refused device, and 12 printed "D3D12: Removing
Device.". Taking each test's last run (`results/lane-dzn-final.tsv`):

| Final cause of the 505 | Tests |
|---|---|
| passed when run alone (24 in the `-j 1` run, 11 in the paced one): likely contention between test processes (not shown) | 35 |
| no `VK_EXT_external_memory_host` | 98 |
| this host's validation layer: Ubuntu's 1.3.275 does not provide `VK_EXT_layer_settings`, which the engine and L4 tests require (not about dzn) | 61 |
| `VK_ERROR_EXTENSION_NOT_PRESENT` making the instance or device (24 of the 26 configure the validation layer, likely the same cause; not checked) | 26 |
| `D32_SFLOAT_S8_UINT` depth/stencil attachment | 44 |
| a degrade notice the test does not expect (`implementation-defined-reconvergence`, `synthesized-geometry-stage`, ...) | 30 |
| other formats, no linear images | 14 |
| `OutOfMemory` (host, device or heap) | 11 |
| the validation layer reported an error | 8 |
| `ShaderQuadControl` and other typed refusals | 4 |
| other Vulkan errors (`ERROR_INVALID_EXTERNAL_HANDLE` importing exported memory into a second device) | 1 |
| crashes: `SIGSEGV` (8), and one that spun at 100% of a CPU past 60 s and was killed | 9 |
| ran past 180 s (`host_memory::remaps_reported_from_any_thread_change_no_answer`) | 1 |
| other assertions: values or paths that differ from Metal's or from what the test expects | 163 |

So of the 3308 tests, 2838 (85.8%) passed in the lane or alone, 61 to 87 did not test dzn (this host's validation
layer), and the rest (383 to 409) fail on dzn for the causes above. The 163 assertions are spread over many areas; the
largest are `runtime_lane::kernel_textures` (16, kernels with textures and samplers whose results differ from Metal's
recorded ones), `predication` (14), `view_attachments` (11), `queue_share_device` (8, the queue-sharing self-check
answers `Adaptive` where the tests expect another plan), `parity::sequences` (8, command sequences whose results differ
from Metal's) and `provoking` (4: flat varyings take the first vertex where Metal takes the last; dzn has no
`VK_EXT_provoking_vertex`). The crashes (causes not looked into): `icb_carry_race` (the one that spun),
`memoryless_fresh`, two in `presenting` (a test swapchain; dzn here is built with no window system), two in
`triangle_points`, `color_writes::draws_store_metals_codes`, `int_attributes`, and one engine test
(`the_formats_capture_...`).

The NVIDIA driver logged 14 GPU errors in the Windows System log during the lane (nvlddmkm event 153, "Error
occurred on GPUID: 100", 07:24 to 07:31, while the engine, attachment-read, commit-work, device-recovery and exit
shards ran with four test processes at a time) and none during the two single-test reruns; no display driver reset
(event 4101).

A crash seen under a debugger (the conformance replay below, all cases in one process): `SIGSEGV` in NVIDIA's
`libnvwgf2umx.so`, called from `libd3d12core.so` from `dzn_cmd_buffer_reset`, from `vkResetCommandPool` as the
runtime reused a command pool (`Spares::command_pool`), in the `surface_fills` case's texture fill, after some
hundred cases had run in the process. Run alone, that case does not crash; only `integer-vertex-attributes` does
(below).

The same fault ended beringia-gpud's process for Setup Assistant on 2026-12-18 (`docs/current-issues.md`): the call
under `dzn_cmd_buffer_reset` is the `Close` of a D3D12 list that was still recording when its pool was reset.
`patches/mesa-dzn/0004` takes the `Close` away: the recording list is released and a new one made. Its test is a
walk of Setup Assistant (`tests/acceptance/setup-walk.sh --transfer mac`), which reaches the reset some seconds
after "Transfer Your Data": without the patch the process died in 3 walks of 3, with it in none of 7
(with the `Close` only moved to the top of the reset, in 1 of 6; the faulting call is no longer made, which is
what the count alone would not show). `crates/gpud/scripts/test-abandon.sh` abandons command buffers in the three
ways Metal allows and does not reach the fault (200 rounds of each, with and without the patch; at 2,000 rounds
its `unended` and `freed` variants fail near round 1,800 either way, from what the test itself piles up); it
stays as the guard of that sequence.

### Conformance replay (verified)

`conformance replay` compares each case's observations against the committed Metal recordings. All cases in one
process crashed on dzn (the `SIGSEGV` above) and aborted on lavapipe ("the runtime's thread metal2vulkan-handlers
reached the device outside an exit-guard section"), so `test-m2v.sh conformance` replays each of the 1277 cases in a
process of its own (`results/conformance-{dzn,lvp}-cases`, `results/conformance-verdicts.tsv`). `llvm-as` must be
on `PATH`: a first pass without it reported most cases exact while their counters showed no translation and no
device work (the case had assembled nothing), so those numbers are not used.

| Verdict | dzn | lavapipe |
|---|---|---|
| exact | 281 | 435 |
| announced (differs where a degrade notice says it may) | 555 | 486 |
| divergent | 311 | 310 |
| lacks-feature (the venue cannot run it) | 120 | 40 |
| refused | 5 | 1 |
| never-returned (Metal's own answer) | 4 | 4 |
| crash | 1 (`SIGSEGV`, `integer-vertex-attributes`) | 1 (abort, `detach-in-a-completed-handler`) |
| exact or announced | 836 (65.5%) | 921 (72.1%) |
| summed time | 806 s | 178 s |

Neither venue is in metal2vulkan's `known-gaps.tsv` as it stands for dzn (its lavapipe rows name another LLVM and
host), so the exit status is not the measure; the verdicts are. 803 cases are exact or announced on both and 214
divergent on both. 118 cases fall short on dzn alone and 33 on lavapipe alone. dzn's gaps by kind (all of them /
those where lavapipe is exact or announced; `results/conformance-dzn-gaps.txt` has each case's first line):

| Kind | dzn | dzn alone |
|---|---|---|
| divergent: values differ (elements, digests, lines, texels) | 238 | 30 |
| lacks framebuffer fetch (`FragmentShaderPixelInterlock` or `RasterizationOrderColorAttachmentAccess`) | 65 | 4 |
| divergent only by a degrade notice the case does not declare: `implementation-defined-reconvergence` (26), `device-signed-zero-inf-nan` (29), `unordered-fetch-within-draw` (11), `shadowed-texture` (3), `staged-texture-buffer` (2), others (2) | 73 | 51 |
| lacks programmable sample positions (`SampleLocationSampleCount`) | 17 | 0 |
| lacks `D32_SFLOAT_S8_UINT` attachments | 13 | 11 |
| lacks `VK_EXT_external_memory_host` | 5 | 4 |
| lacks other formats (R4G4B4A4/R5G5B5A1, the 4444 formats), texture sizes, border-colour swizzle, stencil export, alpha-to-one, dual-source blend, quad control, imageblocks, a depth sample count | 20 | 16 |
| refused (`OutOfMemory` making events; `EncoderAbandoned`; `MultisampledBufferCopy` not implemented; a two-plane format) | 5 | 2 |

Making a device costs about 0.5 s on dzn against 0.1 s on lavapipe, which is most of the summed time.

### xnulinux's remote renderer (verified)

`xnulinux:gpu/xnu-m2v-remote` at xnulinux `4a9ff2d` is the cut the later stages need: the plugin's C interface (`xnu_m2v.h`)
as messages over TCP to `xm2v-server`, which makes the calls on the bridge library on the machine with the GPU. Its
server, client library and tests build unchanged on Linux against the bridge (Beringia's `crates/m2v-bridge`,
the same source) built for Linux (`libxnu_m2v.so`, 4 min 6 s at -j4, release with thin LTO). Its tests read
`t2.metal`'s library, which needs Apple's compiler: `gpu/dxg/test/t2/*.ll` are its three functions (a kernel, a
vertex function with stage-in attributes, a fragment function with a constant buffer, a texture and a sampler)
written as AIR by hand, put in a metallib by `gpu/dxg/test/mkmetallib` with metal2vulkan-devtools' writer.

| Test | dzn | lavapipe |
|---|---|---|
| t2-local (buffers both ways, a render pass, 1000 frames of 100 draws) | all as expected, 1.9 s | all as expected, 3.8 s |
| t3-local (status before the wait, partial read-backs, BC1 blocks, null unbind) | all as expected, 0.8 s | all as expected, 0.4 s |
| t2-remote (the same through `xm2v-server` on 127.0.0.1) | all as expected, 1.3 s | all as expected, 3.6 s |
| t3-remote (and the renderer killed mid-command-buffer: status 5) | all as expected, 0.9 s | all as expected, 0.4 s |

t2's 1000 frames of 100 draws into a 256x256 target, not waited for: 0.758 ms a frame on dzn and 3.502 ms on
lavapipe in-process, 0.748 and 3.498 ms through the server (9.3 MB sent for the 1000 frames). dzn reports at most
1024x1024x64 threads per threadgroup (D3D12's z limit) where lavapipe reports 1024 in each.

## The macOS half (verified)

    gpu/dxg/scripts/build-remote-client.sh   # -> $BERINGIA_WORK/gpu/dzn/remote-client/
    sudo gpu/dxg/scripts/remote-run.sh       # one run: xm2v-server on dzn, metaltest in macOS on both devices
    gpu/dxg/scripts/remote-server.sh         # the server alone, on 192.168.77.1:17001 (it waits for the run's network)

`build-remote-client.sh` builds xnulinux's stand-in `libxnu_m2v.dylib` for x86_64 macOS: `switch.c`, `client.c` and
`gen.py`'s output, copied out of the checkout `xnulinux.sh` pins (GPL-2.0-or-later; nothing of it is committed here).
It uses the flags of xnulinux's `into-bundle.sh` (`-DXR_SWITCH`, IOKit, CoreFoundation) and `gpu/cpu-metal`'s
`darwin-cc`, which sets the install name `@rpath/libxnu_m2v.dylib` and signs ad hoc at link time: 130 KB, in 1.7 s
with nothing to fetch. `gen.py` reads Beringia's `xnu_m2v.h`, the header the bundle's bridge and the Linux server are
built from. The library exports the 145 functions (and five counters of the client), and the script checks with
`llvm-nm` that the 142 the plugin imports are among them. Its output, in `$BERINGIA_WORK/gpu/dzn/remote-client/`, is
the library, `XnuCpuMetal.bundle` and `macos/metaltest`. The bundle is a copy of `build-bundle.sh`'s: the real bridge
is renamed `libxnu_m2v_local.dylib` (its install name and signature unchanged) and the switch takes its place. It is
installed with `--image-patch`, as the CPU bundle is.

A process chooses at its first call (`switch.c`):

- With `XM2V_REMOTE=host:port` in its environment, every call goes to xm2v-server over TCP. That is what stage 0 uses.
- Otherwise, with `xm2v-remote=` (any value but 0) in `kern.bootargs`, it chooses the remote device too. In stage 0
  `client.c` then looked for the user client of xnulinux's `XnuCpuMetalAccelerator` or `XnuDrm` service, which Beringia
  does not have, and every process was left without a Metal device. Since stage 1 that is the ring, and the CPU device
  when the ring does not open ([below](#stage-1-the-ring-from-the-macos-side)). It reads `/etc/xnu-m2v-remote` only
  off macOS.
- Otherwise it gets the real bridge beside it (`dlopen` by path, then a `dlsym` per function): the CPU device, as
  before. The remote device is therefore not the default (checked below).

`remote-run.sh` (as root) boots the desktop configuration as `chrome-demo.sh` does: the image with the OS cryptex, 4
CPUs, `beringia_metal=1 amfi_get_out_of_my_way=1`, and the remote-capable bundle. Before the boot it starts
`remote-server.sh` as the tree's owner: `xm2v-server` on dzn, listening on the Linux end of `beringia0` once
`beringia net up` has put 192.168.77.1 there (`XM2V_STATS=1`, each line time-stamped). In macOS a root
LaunchDaemon, `tools/macos/metal-remote.sh`, is not sandboxed and may open sockets. It waits for `en0`'s address, 90 s
of uptime (the login's own Metal work) and the server's port, pings the server, then runs `metaltest` in rounds. Each
round runs once on the CPU device and once with `XM2V_REMOTE=192.168.77.1:17001` on the remote one, each under
`/usr/bin/time -p`. `metaltest` now times each step and has `--repeat` (dispatches, each committed and waited for),
`--render` (mt.m's scene: a triangle into a 1280x800 BGRA8 target, compiled from source because mt.m's library needs
Apple's compiler) and `--hold`. The remote turns hold the device 11 s, so that the server's 10-second statistics
include them. The daemon sends its log to a listener on 192.168.77.1:17002 after each turn, and the run ends once the
log says it has finished. Everything lands in the run directory's `remote/`.

Runs `20261201-102728` and `20261201-104554` (dzn on the RTX 3060 Ti, metaltest's default rounds): every check passed
on both devices in both runs. The blit read back 0x5a. The kernel `out[i] = in[i] * 2 + 1` gave `out[5]=11` with 0
mismatches of 1024 (and of 1048576). The frame read back the triangle's colour in the centre and the clear colour in
the corner. `MTLCreateSystemDefaultDevice` named `Microsoft Direct3D12 (NVIDIA GeForce RTX 3060 Ti)` in the remote
turns and `llvmpipe (LLVM 22.1.8, 256 bits)` in the CPU turns. The server opened three dzn devices per run, one per
remote turn, and its statistics name the calls. One remote turn of the second run, for example: `2949 messages, 309528
bytes in, 422 answers: command_buffer_wait_until_completed 404 command_buffer_new 302 command_buffer_commit 302 ...
render_encoder_draw_primitives 200 ...; read back 4000 of 4000 KB`. Pinging the server from macOS took 1.04 ms on
average (0.28 to 2.05). The second run's warm round, and its round with 4 MB buffers:

| metaltest step (round 2: 4 KB buffers; round 3: 4 MB) | CPU device (lavapipe) | remote device (dzn, TCP) |
|---|---|---|
| making the device (`MTLCopyAllDevices`) | 324 ms | 1075 ms |
| blit (fill and copy), committed and waited for | 3.3 ms | 21.5 ms |
| `newLibraryWithSource` (MTLCompiler, in macOS either way) | 23.4 ms | 27.7 ms |
| first dispatch of the kernel | 19.0 ms | 12.1 ms |
| a dispatch committed and waited for: median (min, max) of 100 | 1.47 ms (1.12, 3.1) | 2.94 ms (1.91, 55) |
| 200 frames, the last waited for | 2.43 ms a frame | 0.23 ms a frame |
| the 4 MB frame read back (`getBytes`) | 3.5 ms | 119 ms |
| the process's CPU time (`time -p` user + sys) | 1.25 s | 0.54 s |
| round 3: blit of 4 MB | 10.8 ms | 266 ms |
| round 3: first dispatch over 4 MB (the input goes up, the output comes back) | 13.2 ms | 222 ms |
| round 3: a dispatch over 4 MB, input and output unchanged: median of 10 | 3.8 ms | 6.2 ms |

- Frames that are not waited for are ten times cheaper on the remote device (0.23-0.32 ms against 2.4-3.4 ms in both
  runs). A frame's calls are a few hundred bytes of messages, and the GPU's time is not the caller's. xnulinux measured
  0.10 ms against 6.1 ms on lavapipe on its own hosts.
- A dispatch that is waited for costs about twice as much remotely (medians 2.8-3.3 ms against 1.5-2.0 ms), a little
  under three of the link's round trips.
- Bytes that cross are dear: 4 MB take 120 ms each way (34 MB/s over TCP on `beringia0`; 120-290 ms in the first
  run). Unchanged pages do not cross again (`client.c` compares page fingerprints), which is why round 3's repeated
  dispatch costs 6 ms and not a quarter of a second. The ring of stage 1 is meant to remove this cost. `BeringiaNet`'s
  throughput was not measured apart from this.
- Making the remote device took 2.1 s in the first remote turn of each run and 0.8-1.1 s after: a connection, a
  server process and a dzn device per process. The CPU device took 0.3-0.5 s.
- What is paid once: in the first run, the first round ran during the login (16 s after the modules loaded: a bug
  in the daemon's wait, fixed for the second run). There `newLibraryWithSource` took 19.8 s on the CPU device and 5.6 s
  in the remote turn; in the second run's first round it took 0.53 s. The first remote pipeline took 1.0 s in the
  first run (translation and a dzn pipeline on the server, with its caches cold) and 4.5 ms in the second, whose
  server found its caches under `$BERINGIA_WORK/gpu/dzn/cache`. One dispatch of the first run's first remote turn
  took 6.3 s (seen once, during the login, not explained), which made their mean 156 ms against a median of 6.7 ms.
- `time -p`'s user and sys are what the hosted macOS reports, not checked against the host.
- In the remote turn the plugin still loads lavapipe into the process: it loads the driver (`xcmLoadDirectDriver`)
  before `xm2v_device_open_direct`, whose driver argument `client.c` ignores. MTLCompiler still compiles Metal source
  in macOS, and buffer contents still live in the process.
- The CPU device stays everyone else's:
  - WindowServer's attempt failed exactly as it does without the switch (`device open: OutOfMemory(Host)`: its
    sandbox denies llvmpipe's JIT).
  - iconservicesagent and Spotlight, both sandboxed, logged Metal's binary-archive message, as in a run without the
    switch (20261201-103204). They log it only with a device.
  - No other process logged a failure of the plugin.
  - The screenshot taken after the rounds (named 240 s; the wait holds experiment.sh's timeline, so it came later)
    showed the menu bar and the widgets, as the CPU-bundle run's 240 s screenshot did (neither had the wallpaper or
    the Dock yet).
  - The Dock's icons were not checked; `tests/e2e` checks them later in a run.
- Not tried: a sandboxed process on the remote device (sockets are denied there; stage 1's ring is the answer), a
  second device in one process (`client.c` allows one), xnulinux's `mt.m` itself, and WindowServer or an application
  on the remote device.

## Stage 1: the ring, from the macOS side

ADR 0008's stage 1 moves the byte stream from TCP into a ring of wired XNU memory that `beringia-gpud` maps on Linux
([the interface](../../docs/adr/0008-remote-metal-device.md#stage-1-interface-decided-2026-12-01-before-the-implementation-amended-the-same-day)).
The macOS side is three pieces, plus the loader's half of ABI 5 (`native/linux/loader/README.md`: the attachment of
`device_events` to `native/linux/host/event.c`'s `bh_device_event`, and a `device_event` parameter for tests). The rest of the host
side (`/dev/beringia-gpu`, calls 39-41 in the loader, `beringia-gpud` and its loopback test on Linux) is in
[crates/gpud](../../crates/gpud/README.md).

- **Device events (ABI 5)**, the hosted XNU patch `patches/xnu/hosted/0060-device-events-for-hosted-kexts-abi-5.patch`
  (with `0059`, which syncs the tree's copy of `abi.h` with T1's and the console channel's lines): `BERINGIA_PENDING_DEVICE`, the
  `device_events` word at the end of `beringia_shared`, the exchange and dispatch in `interrupt()`, and
  `beringia_device_event_register`, which kexts reach through `callPlatformFunction` (they cannot import non-KPI
  kernel symbols).
- **`AGXDeviceUserClient`** on `BeringiaMetalAccelerator` ([native/macos/kexts/BeringiaFramebuffer](../../native/macos/kexts/BeringiaFramebuffer/README.md#the-metal-device-and-the-remote-devices-user-client-beringiametalaccelerator-beringia_metal1-or-2)):
  the ring, calls 39-41, sleeping waiters woken by device event bit 0, and the close that frees the pages only once
  the host says CLOSED.
- **The client library's ring transport**: `src/xr_ring.c` (spinning, sleeping in the kernel, the doorbell) on
  `native/include/beringia/ring.h` (gpu-linux's, shared with `beringia-gpud` and the kext: the counters, the padding, when to
  ring), and `patches/xnulinux/0001-xnu-m2v-remote-the-beringia-ring-transport.patch`, which makes xnulinux's
  `client.c` move its bytes through it and `switch.c` choose it. `build-remote-client.sh` applies the patch to its
  copies of the sources; nothing of xnulinux is committed.

How a process chooses its device, once, at its first call (`switch.c`):

| The process's environment and the boot arguments | Device |
|---|---|
| `XM2V_REMOTE=host:port` | remote, over TCP (stage 0's tests) |
| `XM2V_REMOTE=ring` | remote, through the ring |
| no `XM2V_REMOTE`, and `beringia_metal=2` (or xnulinux's `xm2v-remote=1`) | remote, through the ring, for every process |
| otherwise (`beringia_metal=1`) | the CPU device, as before |

The ring is opened when the process chooses. If it does not open (a loader without calls 39-41 answers `-ENOSYS`,
a host without `beringia-gpud` `-ENODEV`, or there is no contiguous memory), the process gets the CPU device and
stderr says why (`libxnu_m2v: no remote device (the host has no remote device (0xe00002c7)): the CPU device`). A ring
that dies later is a lost device, not a switch. The boot argument makes the ring the remote mode's default: on
Beringia there is no XnuDrm for `client.c`'s other macOS path.

The transport, as built (ADR 0008's stage 1 interface as amended on 2026-12-01):

- `client.c`'s messages and buffering are unchanged (flush points: an answer wanted, 1 MB written, 1 ms passed).
  `ring.h` pads every message to 8 bytes in the ring and drops the padding on the way out (`len` excludes it), so
  `client.c` sees its TCP stream. A flush copies what fits and publishes; a message longer than the ring streams.
- Doorbells: the sleeping words say why a side sleeps (1 for data, 2 for room). After publishing, the client rings
  (KICK) only if the daemon's word has the data bit; after consuming, only if it has the room bit. A side out of work
  spins 50 µs, then sleeps in WAIT, which sets the bit of what it waits for (an answer: at most 1 s at a time, then a
  look at the ring's state; room: 10 ms). An idle device makes no host calls, and one WAIT a second.
- Counters are read once per pass and checked (`head - tail <= data_size`); a broken ring, or a state other than
  OPEN, ends the device (`xr_die`).

Tests:

    gpu/dxg/test/ring/run.sh                 # Linux: the transport against a stand-in kext and daemon
    sudo gpu/dxg/scripts/ring-run.sh --expect-unsupported   # one run: the kernel, the user client, the fallback

`test/ring/run.sh` (verified 2026-12-01, gcc 14 and Ubuntu's cc): `xr_ring.c` built on Linux against `fake_iokit.h`
(its WAIT as the kext's, with `ring.h`'s sleeping bits) and a stand-in daemon thread on `ring.h`'s host side that
sleeps after 30 µs. 3000 messages of 0 to 3 rings' length, written in random pieces, and 1000 answers of up to 1.5
rings arrived intact and in order through 64 KiB rings (7.4 MB) and 1 MiB rings (103 MB), also under AddressSanitizer
and UBSan, each message 8-byte aligned in the ring. An idle second rang nobody; an `rx_head` set past the ring
stopped the reader ("the ring is broken") and every later write; OPEN refused as an older loader and as a host
without the daemon refuse it gave the fallback's message. Device events went only to a guest asleep for what the
daemon had done (142 to 527 a run, at most 1 after the guest had woken). Kicks were many (3387 to 10127): the test
writes each message in random pieces, and every publish while the daemon is still marked asleep for data rings it.

`ring-run.sh` boots the desktop as `remote-run.sh` does, with the remote-capable bundle, `gpuring` and `metaltest`
from build-remote-client.sh (`BERINGIA_REMOTE_CLIENT_OUT` for a tree's own copy), and a root LaunchDaemon
(`tools/macos/metal-ring.sh`). It runs `gpuring` (`crates/guest-probes/src/bin/gpuring.rs`, the user client without Metal: refusals before OPEN,
OPEN, the mapping, a WAIT that times out, KICK; also in a sandbox that admits only `AGXDeviceUserClient`, and in one
that admits no user client), then `metaltest` on the CPU device and with `XM2V_REMOTE=ring`. Results:

- Run `20261201-231308` (this tree's ABI 5 kernel and KC, a loader built from the same `abi.h`, which has no calls
  39-41): the loader logged "ABI 5"; `BeringiaMetalAccelerator` logged "remote device user client ready (host calls on,
  device events on)", so `callPlatformFunction("beringia_device_event_register")` reached the kernel's registration;
  the orderly stop worked ("shutdown requested (stop)", "halt (1): the run ended itself").
- `gpuring`, plain and in a sandbox that admits only `AGXDeviceUserClient`: every check passed (type 0 refused,
  KICK, WAIT and the mapping refused before OPEN, a bad selector and a bad size refused, OPEN `kIOReturnUnsupported`,
  the close). In a sandbox that denies every user client the open was refused (`0xe00002e2`, kernel: "IOUC
  AGXDeviceUserClient failed MACF"), so a profile's `iokit-user-client-class` rule is what admits it (the real
  profiles of WindowServer and applications are not tried yet). The kext logged its `-38` once.
- `metaltest` on the CPU device passed (blit, compute). With `XM2V_REMOTE=ring` stderr said `libxnu_m2v: no remote
  device (the host has no remote device (0xe00002c7)): the CPU device`, and every check passed on llvmpipe.
- Run `20261202-001127` (the same, with the kext asking the host once, by a `GPU_KICK` of no ring, before it allocates
  a ring): the kext logged the `-ENOSYS` once; `gpuring`'s OPEN took 1.05 ms the first time and 0.00 ms after; the
  sandbox that denies every user client refused the open (`--expect-denied` passed). `MTLCreateSystemDefaultDevice`
  took 1664 ms in the first process (a CPU turn), then 289 and 267 ms with `XM2V_REMOTE=ring` and 285 ms on the CPU
  device: the fallback costs nothing measurable, and the first Metal process after the login is the slow one (in the
  first run that was the ring turn, 1477 ms).
- Run `20261202-030345` (on `draft6t1`, ADR 0009's two instances, with the loader's half of ABI 5): the loader logged
  "kernel ABI 5: device events on CPU 0" at XNU's first host call. At 130 s the loader's `device_event` parameter
  raised bit 0 three times and bit 5 (nobody's) once; `BeringiaMetalAccelerator`'s `BeringiaDeviceEvents` read 0
  before and 3 after (uptime 163 s): the host's word and pending bit, CPU 0's kick, `interrupt()`'s exchange and
  dispatch, and the kext's handler all work. The other checks passed as in the second run.
- The desktop drew as without the change: the 300 s screenshot shows the menu bar, the widgets and the Dock's icons;
  the kernel log was clean, in all three runs. The full e2e was not run here.

## Notes

- `/tmp` in this distribution goes when the distribution stops (it stopped once during this work). The scripts keep
  everything under `$BERINGIA_WORK`, Mesa's shader cache (`MESA_SHADER_CACHE_DIR`) and `xm2v-server`'s cache
  included, except `/tmp/m2v-cache`, which xnulinux's `t2.c` and `t3.c` hard-code for their in-process runs. The runs
  above still used `~/.cache/mesa_shader_cache` and the server's default `/tmp/m2v-cache`, shared between runs, so
  the timings mix cold and warm caches. Disk: `$BERINGIA_WORK/gpu/dzn` took 74 GB, of which the tree's two debug target directories
  (the lane's `--cfg m2v_gpu` and plain builds) 37 and 34 GB, the toolchain 0.9 GB, Mesa's source and build 0.6 GB.
- While a hosted macOS run was going, WSL's eth0 dropped new connections for minutes at a time (that run's own
  network monitor saw its probes fail too); the downloads of this stage went through a local SOCKS proxy that leaves
  from Windows (`ALL_PROXY=socks5h://127.0.0.1:1080`, `CARGO_HTTP_PROXY` for cargo, apt's `Acquire::https::Proxy`).
  The scripts honour those variables and set none.
- Nothing here loads a kernel module or touches the hosted run; the GPU is shared with the Windows desktop.
- The retry and paced reruns and the files `results/lane-dzn-failures.tsv`, `lane-dzn-final.tsv`,
  `conformance-verdicts.tsv` and `conformance-dzn-gaps.txt` were made by hand (ad-hoc scripts over the scripts'
  output), not by the scripts here.
- The crates: `metal2vulkan.Cargo.lock` for the tree, `m2v-bridge.Cargo.lock` for the bridge built on Linux and
  `test/mkmetallib/Cargo.lock`, which the scripts copy into place; their builds take `--locked`, except the lane's
  runner, which calls cargo itself (the script warns if it changed the lock file).
- Not done in D0: the m2v_cpu_icd lane on lavapipe (metal2vulkan's own CI runs it), a validation layer with
  `VK_EXT_layer_settings`, and any look into the causes of the crashes and of the 163 assertions.
