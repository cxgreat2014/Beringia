<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 0008 — A remote Metal device: each process's `xnu_m2v.h` calls run in a Linux daemon on dzn (`/dev/dxg`)

Status: proposed. Stage 0 is done (2026-12-01): the Linux half (`gpu/dxg`), and in macOS `client.c` over TCP from an
unsandboxed `metaltest` on dzn (runs `20261201-102728`, `20261201-104554`).

## Context

Metal today is the CPU plugin (`gpu/cpu-metal`). In each process, it runs metal2vulkan's bridge (`libxnu_m2v`, the
145 functions of `xnu_m2v.h`) on lavapipe. WindowServer cannot use it: its sandbox denies llvmpipe's JIT, and with
the JIT allowed one CPU was too slow to log in. WindowServer therefore composites into the VRAM on the CPU
([current-issues.md](../current-issues.md)).

Measured in WSL on this machine (Linux only, with ad-hoc programs that are not in the repository): Mesa's dzn (Vulkan
1.2 on D3D12, `/dev/dxg`) runs on the RTX 3060 Ti. A compute test runs about 540 times faster than on lavapipe,
host-device copies reach 14-17 GB/s, and vkcube runs at 60 fps (FIFO) or at least 275 fps (mailbox) on WSLg. WSLg has
`wl_shm` and `wp_presentation`, but not `linux-dmabuf`. dzn lacks `VK_EXT_external_memory_host`,
`VK_KHR_push_descriptor`, `robustness2` and `maintenance4`. Memory that dzn maps is `pf io` at a high physical offset
(likely Hyper-V I/O space; not verified).

Stage 0 on Linux ([gpu/dxg/README.md](../../gpu/dxg/README.md)): dzn builds from the pinned Mesa 26.3.1 in 39 s.
xnulinux's `t2` and `t3` pass on dzn, both in-process and through `xm2v-server` on 127.0.0.1. `t2`'s 1000 frames of
100 draws take 0.76 ms a frame on dzn against 3.5 ms on lavapipe. Of the 3308 GPU device tests metal2vulkan ran,
2838 (85.8%) pass on dzn, 35 of them only when run alone. 61 to 87 did not test dzn (this host's validation layer
lacks an extension), and the other 383 to 409 fail. The largest causes are no `VK_EXT_external_memory_host` (98), no
`D32_SFLOAT_S8_UINT` attachment (44), and values that differ from Metal's or from what the test expects (163). In the
conformance replay, 65.5% of cases are exact or announced on dzn against 72.1% on lavapipe; dzn lacks a feature for
120 cases, 65 of them framebuffer fetch. Making a device takes about 0.5 s. The whole replay in one process crashes in
NVIDIA's D3D12 driver (from `vkResetCommandPool`). Some tests make D3D12 remove the device, and device creation in
the processes after them was then refused for a while (seen, not explained).

Stage 0 in macOS ([gpu/dxg/README.md](../../gpu/dxg/README.md#the-macos-half-verified)): xnulinux's `switch.c` and
`client.c` build for x86_64 macOS on Linux as the bundle's `libxnu_m2v.dylib`, with the real bridge beside it. A root
LaunchDaemon's `metaltest` with `XM2V_REMOTE` got the RTX 3060 Ti as its Metal device. Its blit, its compute kernel and
a 1280x800 triangle (mt.m's scene) gave correct results there. The other processes behaved as without the switch:
iconservicesagent and Spotlight kept the CPU device, and WindowServer's Metal device failed to open
(`OutOfMemory(Host)`) as it always does. Warm, 200 frames not waited for took 0.23 ms each against 2.43 ms on lavapipe.
A dispatch committed and waited for took 2.94 ms (median) against 1.47 ms, where the link's ping takes 1.04 ms. Moving 4
MB over TCP on `beringia0` took 120 ms each way, against 3.5 ms for lavapipe's read-back. The boot-arg path
(`xm2v-remote=1`) needs the user client of stage 1.

xnulinux's `GPU=remote` (`gpu/xnu-m2v-remote` at `4a9ff2d`, GPL-2.0-or-later) works like this. A stand-in
`libxnu_m2v.dylib` serializes the calls (`proto.h`: `xr_hdr {op, len, req}`; `gen.py`). Callers choose the object ids,
so only calls that return something are answered, and batches of up to 1 MB are flushed within 1 ms. The stream goes
through the XnuDrm kext's user client (APSL-2.0; sandboxes deny sockets) and a relay to `xm2v-server`, which forks one
process per device. Buffer contents stay in the client: changed 4 KB pages go at commit, and GPU-written buffers come
back with a wait. Waiting clients poll with a host call every 30-200 µs, and idle ones make 250 host calls a second.
On an NVIDIA L4, a moving window reached 57-59 frames a second, paced by the frame's pixels coming back.

Beringia's kexts make host calls with the physical addresses of XNU pages. Nothing lets the host wake a kext: the
pending word carries only the timer, IPI and stop bits.

## Decision

**1. Boundary: `xnu_m2v.h`, with xnulinux's protocol.**

- In the process, the plugin (unchanged) loads xnulinux's `switch.c` as `libxnu_m2v.dylib`. That is either the local
  bridge or `client.c`, which writes into a ring (2.) instead of TCP or XnuDrm.
- `BeringiaMetalAccelerator` gets a user client, named `AGXDeviceUserClient` because sandbox profiles admit that name
  (XnuDrm's finding). It owns the ring, the host calls and the sleeping waiters.
- New pieces elsewhere: an XNU patch for host-to-kext events, three host calls in the loader, and `/dev/beringia-gpu`
  in `beringia_host.ko` (`bh_gpu_*`).
- `beringia-gpud` (`gpu/remote/`, from `xm2v-server`) runs the bridge on Linux on dzn, unprivileged, on CPUs outside
  XNU's. `proto.h` is kept, so `client.c` and `server.c` change only where they move bytes, and TCP stays for tests.
- Why: the bridge already builds and runs on Linux, and shader translation runs in the daemon. No macOS process needs
  the JIT, and WindowServer's sandbox stays as it is.
- Rejected: Venus plus virglrenderer, because it needs host-guest shared memory that dzn cannot provide (inferred), and
  WSL has no DRM node. Running dzn in macOS behind forwarded `/dev/dxg` ioctls, because WSL's D3D12 runtime and vendor
  driver are Linux ELF libraries. The Objective-C Metal API, because it has thousands of methods.

**2. Transport: one shared ring per device, with doorbells both ways.**

- Ring: the kext allocates one per device (one per process, since the client opens one device) from wired,
  contiguous XNU RAM: a header page and two 1 MiB byte rings. It maps the ring into the process and registers its
  physical range (`BERINGIA_CALL_GPU_OPEN`, checked with `bh_phys`). The host reaches XNU's pages, as ADR 0004 has it,
  and XNU maps only memory the loader gave it.
- The daemon reads new rings from `/dev/beringia-gpu`, then `mmap`s a file per ring. The file is fault-filled and can
  be taken back, like `/dev/beringia-fb`. Both sides map write-back.
- Doorbells: `BERINGIA_CALL_GPU_KICK` wakes the daemon's `poll`. Toward macOS, the host sets a device bit in a CPU's
  pending word and kicks the CPU, and `interrupt()` passes the bit to the kext through a `BeringiaPlatform` interrupt
  controller (inferred IOKit shape; ABI 5). A side rings only if the header says the other sleeps.
- Clients spin for tens of µs before they sleep, so an idle device makes no host calls and an answer needs none.
- Batching and flow control: messages are written in place and published at xnulinux's flush points (an answer is
  wanted, 1 MB is written, or 1 ms has passed). A full ring makes the writer sleep, and longer messages stream through.
- A process dies: `clientDied` makes a non-blocking `GPU_CLOSE`. The daemon drops the client's objects and confirms,
  then the host revokes the daemon's mapping, forcibly after 1 s, and raises an event. Only then does the kext free
  the pages. Host calls never wait for user space: a CPU waiting there is deaf to IPIs (xnulinux `b87a1a9`).
- The daemon dies: the host marks every ring dead and raises the event. Those clients lose their Metal device, and a
  restarted daemon serves only devices opened after it.
- Security: processes never name physical addresses, only the kext makes host calls, and the host maps only
  registered rings. Ring contents are untrusted, so indexes are read once and checked (as `BLOCK_RW` does). The decoder
  must be hardened and fuzzed, since xnulinux's is "not hardened against a hostile client". Object ids are per client.
- Rejected: xnulinux's transport, where the hosted CPU waits while a Linux process answers its host call. TCP over
  `BeringiaNet`, which sandboxes deny and which polls every 1-10 ms; it stays for stage 0 tests. Linux pages mapped
  into XNU, because XNU would map memory whose lifetime it does not control.

**3. Memory: copies first.**

- Stages 1-3 copy: fingerprinted 4 KB pages go through the ring at commit, and written buffers come back with the
  wait. IOSurfaces go through the plugin's own syncs (`syncFromIOSurfaceIfNeeded`, `syncToIOSurface`), so an app frame
  crosses twice. A 1920x1080 frame (8.3 MB) costs 0.5-0.6 ms each way at 14-17 GB/s, plus about as much again for
  ring copies and fingerprints (inferred).
- Stage 4: MTLBuffer storage moves into registered XNU pages that the daemon uses in place. That saves the ring copy
  but not the upload, because dzn cannot import foreign pages. The pmap's modified bits could replace the fingerprints
  (inferred).
- Mapping dzn's `pf io` pages into processes, as XnuDrm maps virtio-gpu memory, would be zero copy. It is only an
  experiment for now.

**4. Display.**

- Stage 2: WindowServer runs Metal on the remote device on the VRAM path (`beringia_accel=0`), and the viewer and
  screenshots are unchanged. Each frame costs a read-back, a copy into VRAM that XNU maps UC- (Linux's PAT), and the
  viewer's compare.
- Stage 3: `BeringiaDisplayPipe::submitTransaction` (`beringia_accel=1`) sends the plane-0 IOSurface id to the daemon.
  The daemon copies the GPU image into a memfd-backed `wl_shm` buffer of the viewer's window, which the viewer commits.
  Pixels never enter XNU, and without `linux-dmabuf` this one copy (0.5-0.6 ms at 1080p) is the minimum. The viewer
  keeps the window and input.
- VBL: the pipe retires transactions on VBL, which it does not register today, so the fifth present waits forever
  (`BeringiaAccelerator.cpp`). Stage 3 adds a 60 Hz kext timer, and `wp_presentation` can drive it through the device
  event if the timer beats against WSLg.
- `BeringiaFramebuffer` keeps the mode, the EDID and the console, and `/dev/beringia-fb` stays for CPU Metal.
- Rejected: the daemon writing into `/dev/beringia-fb`, which is read-only to Linux and which the viewer would copy
  again. A daemon-owned window, which would split input across two windows.

**5. One daemon for all devices; the CPU device as the fallback.**

- Stages 1-2 keep the process per device: faults stay contained, and copies need no sharing.
- Stage 3 moves to one process with one Vulkan device and an object table per client. Each IOSurface then has a
  single GPU image keyed by its id (no WindowServer read-back), and a shared event is one counter, so
  `MTLSharedEventHandle` crosses processes. The D3D12 stack loads once (inferred). The cost is one fault domain.
- `beringia_metal=1` stays the CPU device, and a new value selects the remote one. `switch.c` reads it at boot, as
  xnulinux reads `xm2v-remote=1`. A process never switches devices on its own.

**6. Stages.**

| Stage | What | Exit criteria |
|---|---|---|
| 0 | Linux: bridge and `xm2v-server` on dzn | `t2` and `t3` pass on dzn, or each failure names the missing Vulkan feature (done). `client.c` over TCP from unsandboxed `metaltest` and `mt.m` (done: `metaltest`, with mt.m's scene, runs `20261201-102728` and `20261201-104554`) |
| 1 | Ring transport, process per device | Tests pass sandboxed. An empty commit+wait takes under 100 µs median over 10,000 runs (target inferred). 0 host calls/s idle. A client killed with `-9` leaves nothing in the daemon. A daemon killed with `-9` fails its clients within 1 s, with no panic |
| 2 | WindowServer and apps on the remote device, VRAM path | Desktop login. Frames/s during a 10 s window drag at 1920x1080 (`inject.py`, `beringia-viewer --seconds`) against the CPU device |
| 3 | Display pipe, VBL, one daemon | The same drag at ≥ 55 fps median, at the pipe and at the viewer. No stuck presents in 30 minutes |
| 4 | Buffers in daemon-mapped XNU pages | Half the bytes copied per frame of stage 3, at the same frame rate |

Each run records commit-to-start and commit-to-completion latency (median and p99), host calls/s, ring bytes per
frame, and the CPU time of WindowServer, the daemon and the viewer.

**Risks.**

- dzn's gaps: metal2vulkan runs without push descriptors (`t2`, `t3` and its examples pass on dzn), but host memory,
  `D32_SFLOAT_S8_UINT`, framebuffer fetch and programmable sample positions are refused, and 163 device tests get
  values that differ from Metal's or from what the test expects.
- dzn's stability: device removal and driver crashes under load (above). A daemon per device contains them; one
  daemon for all (5.) would lose every client's device at once.
- Shader refusals: dzn's DXIL path may refuse SPIR-V, and the pipeline then fails in its process with no CPU fallback.
- Latency: every answer is a round trip. xnulinux's WindowServer waited for answers 13% of the time.
- Drift in WSL's dzn, `libd3d12` and the Windows driver.

## Consequences

- WindowServer gets Metal without the JIT, and processes stop loading LLVM and lavapipe.
- New ABI pieces: three kext-only host calls, a device-event bit and word (ABI 5), an XNU patch, `/dev/beringia-gpu`
  and `bh_gpu_*`.
- A Linux daemon becomes part of each run. It sees the screen and parses input from every macOS process.
- Each device wires 2 MiB of XNU memory, about 40 MiB for 20 processes.
- From stage 3, the display pipe is the main display path.

## Open questions

- Which of the 163 differing device tests and the 311 divergent conformance cases matter to WindowServer and Chrome?
  (metal2vulkan works without push descriptors, `robustness2` and `maintenance4`; stage 0 answered that.)
- Can `pf io` pages be mapped into XNU? That needs stable frames, a matching memory type, translation of `VM_PFNMAP`
  mappings, and a lifetime held past XNU's mappings (perhaps by holding the daemon's `/dev/dxg` file; inferred).
- Does dzn export memory and semaphores? If it does, a process per device could share them.
- In stage 3, which CPU readers of GPU-resident IOSurfaces exist, and how would the plugin see one lock a surface?
- How does the kext vouch that a task holds an IOSurface or event it names, given that IOSurface ids are global?
- Does WindowServer survive a lost device, or does a daemon restart end the login?
- Where do screenshots and tests take frames in stage 3?
- Is 1 MiB the right ring size, and do contiguous allocations still succeed late in a run? If not, rings move to page
  lists.
