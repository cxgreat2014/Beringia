<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 0008 — A remote Metal device: each process's `xnu_m2v.h` calls run in a Linux daemon on dzn (`/dev/dxg`)

Status: proposed. Stage 0 is done (2026-12-01): the Linux half (`gpu/dxg`), and in macOS `client.c` over TCP from an
unsandboxed `metaltest` on dzn (runs `20261201-102728`, `20261201-104554`). Stage 1's macOS side is built: the ABI 5
kernel patch, `AGXDeviceUserClient` and `client.c`'s ring transport ([gpu/dxg/README.md](../../gpu/dxg/README.md#stage-1-the-ring-from-the-macos-side)).
So is its Linux half ([gpu/remote](../../gpu/remote/README.md)): `beringia-gpud` on the ring passes a loopback test on
Linux, and `/dev/beringia-gpu` (`host/gpu.c`) is in each instance's host module, with the loader's calls 39-41, tested
through a test module that stands in for the guest (`tests/gpu`). The two halves ran together first in run
`20261202-080606` (`gpu/dxg/scripts/ring-run.sh --expect-open`, with `beringia-gpud` serving the instance): rings
opened from a sandboxed process too, and `metaltest` with `XM2V_REMOTE=ring` ran on the RTX 3060 Ti with 0 failures.
Run `20261202-085728` repeated that with the guest freeing a ring only on its kernel-only state word (below): a
`CLOSED` forged in the ring's header left the pages alone. The joint tests (T4) are not done.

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
| 1 | Ring transport, process per device (macOS side built: ABI 5, `AGXDeviceUserClient`, the ring in `client.c`; against a loader without calls 39-41 the user client opens, sandboxed too, and `XM2V_REMOTE=ring` falls back to the CPU device, runs `20261201-231308`, `20261202-001127`; device events from the host reach the kext, run `20261202-030345`; with the Linux half, rings from a sandboxed process and `metaltest` on dzn, runs `20261202-080606`, `20261202-085728`; the joint tests (T4) are not done) | Tests pass sandboxed. An empty commit+wait takes under 100 µs median over 10,000 runs (target inferred). 0 host calls/s idle. A client killed with `-9` leaves nothing in the daemon. A daemon killed with `-9` fails its clients within 1 s, with no panic (Linux half, `gpu/remote` and `tests/gpu`: `t2` and `t3` pass on dzn and lavapipe, on a memfd ring and through `host/gpu.c` with a stand-in for the guest. Through `host/gpu.c`, with the machine to itself, an empty commit+wait took a median of 39.5-47.9 µs on dzn (p99 107-167 µs) in three runs, against 5-26 µs for the bridge in the process. No doorbell while idle. A close the daemon does not confirm is revoked after 1 s. The client fails 12-89 ms after the daemon's `kill -9` and 87-113 ms after its serving process's, and a killed client leaves no serving process. With macOS: runs `20261202-080606`, `20261202-085728`) |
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

## Stage 1 interface (decided 2026-12-01, before the implementation; amended the same day)

Fixed here so that the Linux side, the XNU side and the console channel can be built in parallel. Kexts poll their
host services today (BeringiaInput, BeringiaNet); stage 1 adds the first way for the host to wake a kext.

Amended after the Linux side's loopback test (`gpu/remote`): the sleeping words carry a reason, consumers ring too,
the padding between messages is spelled out, the guest's close sets `CLOSING`, `GPU_OPEN` fails while no daemon runs,
and on Linux the rings are `16 MiB` apart in the device's offsets and each has an eventfd. `gpu/remote/ring.h` (MIT,
no OS calls, C and C++) implements the ring for either side.

**Host calls.** These are kext-only calls, so the numbering does not change the ABI version: an older loader answers
`-ENOSYS`.

| Call | Number | Arguments | Result |
|---|---|---|---|
| `BERINGIA_CALL_GPU_OPEN` | 39 | a1 = PA of `struct beringia_gpu_open` | 0 or -errno; the host fills `id`. `-ENODEV` while no daemon has the device open: a daemon serves only devices opened after it started |
| `BERINGIA_CALL_GPU_KICK` | 40 | a1 = id | 0, or -errno (`-ENODEV`: the ring is dead or closing). The guest produced or consumed (Doorbells below). |
| `BERINGIA_CALL_GPU_CLOSE` | 41 | a1 = id | 0. Never blocks. The host sets `state` to `CLOSING` and tells the daemon, which confirms. Then the host revokes its mapping (forcibly after 1 s) and stores `CLOSED` in the open's state word (below), and only then may the guest free the pages |
| `BERINGIA_CALL_CHAN_WRITE` | 42 | a1 = PA, a2 = length (at most 4096, within one page) | bytes taken, `-EAGAIN` when Linux's buffer is full, or -errno. The console channel's guest-to-Linux bytes. a1 = a2 = 0: the guest's end restarted (below) |
| `BERINGIA_CALL_CHAN_READ` | 43 | a1 = PA, a2 = size (at most 4096, within one page) | bytes read (0: none) |
| (reserved) | 44-47 | | the host-call file system (its own ADR) |

**`struct beringia_gpu_open`.**

    unsigned long long ring_pa;   /* page aligned, physically contiguous, wired, inside XNU's RAM (the host checks) */
    unsigned int ring_size;       /* 4096 + 2 * data_size; data_size a power of two, 64 KiB to 4 MiB (default 1 MiB) */
    unsigned int flags;           /* 0 */
    unsigned int id;              /* out: the device's id, small, not reused while the daemon still maps it */
    int status;                   /* out: 0 or -errno, as the call's result */
    unsigned long long state_pa;  /* the guest's state word: 8-byte aligned, inside XNU's RAM, outside the ring; or 0 */
    unsigned long long reserved;

The guest's process maps the whole ring, header included, so the header's `state` is only information: a process can
write `CLOSED` there while the daemon still maps the pages. The guest frees a ring's pages only on its state word, a
32-bit word in kernel memory that no process maps (the kext's: next to the open request). The host checks its address
as it checks the ring's, and stores `BERINGIA_GPU_CLOSED` there with release order, once, when it is done with the pages
for good: after the daemon's mapping is revoked (confirmed or forced), when the guest closes a ring whose daemon is gone,
when the daemon's file goes while the ring is closing, and when the run ends. A guest that passes 0 can never free its
rings early (decided 2026-12-02, after the batch 7 review found the kext freeing on the forgeable header).

**The ring.** One header page, then two byte rings of `data_size` bytes each. The guest-to-host ring is at
`4096`; the host-to-guest ring is at `4096 + data_size`.

    struct beringia_gpu_ring_hdr {          /* every counter on its own 64-byte line */
        unsigned int magic;                 /* 0x4e524742, "BGRN" */
        unsigned int version;               /* 1 */
        unsigned int data_size;
        volatile unsigned int state;        /* 1 OPEN, 2 CLOSING, 3 CLOSED, 4 DEAD (the daemon died or the ring broke) */
        volatile unsigned long long tx_head __attribute__((aligned(64)));  /* guest: bytes produced, ever */
        volatile unsigned long long tx_tail __attribute__((aligned(64)));  /* daemon: bytes consumed */
        volatile unsigned long long rx_head __attribute__((aligned(64)));  /* daemon: bytes produced */
        volatile unsigned long long rx_tail __attribute__((aligned(64)));  /* guest: bytes consumed */
        volatile unsigned int guest_sleeping __attribute__((aligned(64)));
        volatile unsigned int host_sleeping __attribute__((aligned(64)));
    };

**Messages and counters.**
- The messages are xnulinux's `proto.h` messages, back to back and 8-byte aligned. One may straddle the end of the
  ring. Guest-to-host messages start with the 24-byte `xr_hdr {op, pad, len, req}`, host-to-guest answers with the
  16-byte `xr_ans {req, len}`. `len` is the payload's length after the header, without padding. After a payload
  whose length is not a multiple of 8, the writer adds zero bytes up to the next multiple of 8, and the reader skips
  them.
- A writer publishes at xnulinux's flush points: when its stream is between two messages, or when the ring is full
  (a longer message streams through).
- The counters only grow; a position is the counter modulo `data_size`.
- A writer stores the data, then the head with release order. A reader loads the head with acquire order.
- Both sides read the other side's counters once per pass and check `head - tail <= data_size`. If the check fails,
  the ring is broken: the host sets `DEAD`, and the guest stops using it.

**Doorbells.**
- A `*_sleeping` word holds why its side sleeps, as a bitmask: bit 0 (`1`), for data in the ring it consumes; bit 1
  (`2`), for room in the ring it produces. Two threads of a side may sleep at once, one for each. A side sets its bit
  with an atomic OR and clears it with an atomic AND.
- A side that runs out of work spins for tens of µs (50 in `ring.h`'s users). Then it sets its bit, issues a full
  barrier, checks the other side's counter once more, and sleeps.
- A producer issues a full barrier after publishing its head, then rings only if the consumer's word has bit 0. A
  consumer issues a full barrier after storing its tail, then rings only if the producer's word has bit 1. The guest
  rings with `GPU_KICK`, the daemon with the device event below.
- Why both: with only producers ringing, a writer asleep on a full ring never wakes (a 4 MB answer through a 1 MiB
  ring). With one "asleep" flag, a consumer cannot tell that writer from a reader waiting for data. In the loopback
  test, about a quarter of the guest's wake-ups then found nothing to do; with the bits, 2-6 in 12,000 round trips.
- So an idle device makes no host calls, and a busy one makes few.

**Host-to-guest events (ABI 5).**
- A new pending bit, `BERINGIA_PENDING_DEVICE (1u << 5)`.
- A word appended at the end of `struct beringia_shared`: `volatile unsigned long long device_events`.
  - bit 0: GPU. The kext scans its open rings: `rx_head`, `state`.
  - bit 1: the console channel.
  - bit 2: reserved for the file system.
- **Host side.** The host ORs the bit in atomically, sets `BERINGIA_PENDING_DEVICE` in CPU 0's pending word, and
  kicks that CPU: `bh_device_event(bit)` in `host.h`. The host module does not know `struct beringia_shared`, so the
  loader attaches the two words (`bh_device_events_attach`) once the kernel's `kernel_abi` is 5 or more; before that,
  events are only counted.
- **XNU side.**
  - XNU's interrupt path takes the word with an atomic exchange and calls the handlers registered for its bits.
  - Registration goes through a hosted patch's `beringia_device_event_register(bit, handler, refcon)`. The handlers
    run in interrupt context, so they only wake a thread or a work loop.
  - Appending the word raises `BERINGIA_ABI_VERSION` to 5. A kernel whose `kernel_abi` is below 5 gets no events, and
    its kexts poll as they do now.

**On Linux.** These devices are created by `beringia_host.ko`. Each is owned by the run tree's owner with mode 0600,
and opened by one process at a time.
- `/dev/beringia-gpu` (instance N: `/dev/beringia-gpuN`, ADR 0009), opened by `beringia-gpud`; its interface is
  `host/include/beringia/gpu_dev.h`:
  - `read` returns fixed-size records `{type, id, ring_size, reserved}`: `OPEN`, `CLOSE`, or `KICK` for a ring with
    no eventfd.
  - An ioctl `EVENTFD(id, fd)`: the guest's kicks of that ring signal the eventfd from the host call itself, so the
    process serving the ring wakes directly. `poll` reports records.
  - `mmap` with offset `id * 16 MiB` maps that ring (the largest ring is 8 MiB + 4 KiB, and rings must not share
    offsets). The mapping is filled on fault and revocable, like `/dev/beringia-fb`.
  - An ioctl `KICK(id)` raises device event bit 0.
  - An ioctl `CLOSED(id)` confirms a close. A ring revoked by force keeps its id until then.
  - When the daemon exits, every ring is marked `DEAD` and the event is raised.
- `/dev/beringia-chan`: the console channel as a byte stream, with `read`, `write` and `poll`. A write raises device
  event bit 1. Until then, the guest polls `CHAN_READ` as BeringiaNet polls its frames: 1 ms while busy, 10 ms idle.
  - Resets (added with the implementation, `host/chan.c`, `kexts/BeringiaChannel`): either end restarts on its own,
    a Linux process by opening or closing the device, the guest's user of the channel by opening or closing its end,
    which the guest reports as `CHAN_WRITE(0, 0)`. A restart empties both directions and fails the other end's next
    call once with `ECONNRESET` (`-ECONNRESET` for the guest); its writes are refused until then. So every byte after
    a reset belongs to the new stream, and neither end has to find a message boundary in the middle of a stream.
  - With nobody holding Linux's end, `CHAN_WRITE` takes the guest's bytes and drops them.

**As built on the macOS side** (gpu-xnu, 2026-12-01, with the amendments of that day: the sleeping words say why a
side sleeps, every message is padded to 8 bytes, both sides use `gpu/remote/ring.h`):
- The kext fills the header before `GPU_OPEN` (`bgr_init_header`: `magic`, `version`, `data_size`, `state = OPEN`,
  the rest 0). The open request lives in a kernel-only page, never in the ring.
- A guest thread sleeps in the kext's WAIT, which sets `BGR_WAIT_DATA` or `BGR_WAIT_SPACE` in `guest_sleeping` while
  any thread of the client sleeps for it. The client rings (`GPU_KICK`) after publishing only if `host_sleeping` has
  the data bit, after consuming only if it has the room bit.
- `GPU_OPEN` answering `-ENOSYS` (an older loader) or `-ENODEV` (no daemon) leaves the process on the CPU device.
- Kexts reach `beringia_device_event_register` through `callPlatformFunction("beringia_device_event_register")` on the
  platform expert (they cannot import non-KPI kernel symbols). The host must write `device_events` only when
  `kernel_abi >= 5`.

**Who builds what.**
- **gpu-linux**:
  - `/dev/beringia-gpu`, `bh_gpu_*`, `bh_device_event`, and the loader's dispatch of calls 39-41;
  - `beringia-gpud` (in `gpu/remote/`, from `xm2v-server`), with TCP kept for tests.
- **gpu-xnu**:
  - the hosted XNU patch for device events (ABI 5);
  - the user client named `AGXDeviceUserClient` in `BeringiaMetalAccelerator`, which allocates the ring, makes calls
    39-41 and puts waiters to sleep;
  - `client.c`'s ring transport in the macOS client library.
- **console**:
  - `/dev/beringia-chan`, calls 42-43 and the loader's dispatch of them;
  - a macOS-side daemon that runs a shell or a command on the channel;
  - `beringia exec` and `beringia console` on Linux.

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
