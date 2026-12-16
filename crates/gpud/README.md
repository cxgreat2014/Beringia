<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# beringia-gpud: the Linux side of a remote Metal device (ADR 0008, stage 1)

Stage 0 ([gpu/dxg](../../gpu/dxg/README.md)) sent a macOS process's Metal calls (`xnu_m2v.h`) to xnulinux's `xm2v-server`
over TCP. Stage 1 replaces TCP with one shared-memory ring per Metal device, with doorbells both ways, so that a
sandboxed process (which may not open sockets) can use it. This crate is the Linux half:

- `beringia-gpud`: `xm2v-server` on the ring, one process per device on dzn, unprivileged; it also serves the display
  pipe's ring and the capture agent's ring itself, and hands their frames to the viewer and the relay;
- the ring itself (`native/include/beringia/ring.h`), shared by both sides, and its Rust reading (`src/ring.rs`);
- a loopback test that needs no host module and no macOS: the ring in a memfd shared by the daemon and xnulinux's
  `client.c` built for Linux (`../gpud-loopclient`);
- the same test through the host module's code: `tests/gpu`, where a test module builds `native/linux/host/gpu.c` with a stand-in
  for the guest's end.

The host module's half is `native/linux/host/gpu.c` ([below](#devberingia-gpu-nativelinuxhostgpuc)): `/dev/beringia-gpu` for each instance and
the guest's calls 39-41, which the loader dispatches. The macOS half (the kext's user client, the XNU device events,
`client.c`'s ring transport on macOS) is not here. Everything below was measured on 2026-12-01 and 02 in WSL
(Ubuntu-24.04, 20 CPUs) on the RTX 3060 Ti, with the daemon then written in C; where a hosted macOS run used 4 of the
CPUs meanwhile, it says so. The daemon has been Rust since the migration's step 2 (ADR 0015), measured against the C one
by the same tests.

## Build and test

    gpu/dxg/scripts/build-dzn.sh                 # dzn, once
    gpu/dxg/scripts/test-m2v-remote.sh           # the bridge for Linux and t2.metallib, once
    cargo xtask gpud                             # -> $BERINGIA_GPUD_OUT/ (scripts/lib/env.sh: $BERINGIA_BUILD/gpud/)
    cargo test -p beringia-gpud                  # the ring, the display and capture paths, the links, the dumps
    crates/gpud/scripts/test-loopback.sh [dzn|lvp ...]   # -> $BERINGIA_GPUD_OUT/results/summary.txt
    crates/gpud/scripts/test-alloc-churn.sh      # dzn: the D3D12 allocations of the bench's steady state (at most 60)
    make -C tests/gpu/kmod KDIR=$LINUX_KDIR      # the test module (tests/gpu/run.sh builds it too)
    sudo tests/gpu/run.sh                        # as root, alone on the machine (the run queue)

`cargo xtask gpud` (`xtask/src/gpud.rs`) fetches xnulinux at the commit
[`xnulinux.sh`](../../gpu/dxg/scripts/xnulinux.sh) pins (`4a9ff2d`, GPL-2.0-or-later) and compiles its `server.c` and
`client.c` from that checkout with the patches of [`../../patches/xnulinux/`](../../patches/xnulinux/) applied (the
ring transport, the fused display operations, the readbacks on threads of their own, the meters): nothing of xnulinux
is copied here, and that C is the only C of the daemon (the user's choice, ADR 0015). `c/server_glue.c` includes
`server.c` with its socket reads and writes, its threads, its `device_open`, its display hooks and the 44 bridge calls
the trace notes renamed to Rust (`c/hooks.h` and `c/trace.h`, made by `cargo xtask bindings` from `src/hooks.rs` and
`src/trace.rs`); `../gpud-loopclient` includes `client.c` with `recv`, `send` and `connect` renamed likewise. Outside a
ring those functions are the socket calls. The bridge's Rust layouts (`src/m2v.rs`) are generated from `xnu_m2v.h`.
The test programs that drive the daemon as the guest's Metal API would are C against that API, built by the same
command.

| File | What |
|---|---|
| `native/include/beringia/ring.h` (MIT) | The ring as either side sees it: counters, the framing of the messages, when to ring. No OS calls; compiles as C and C++ |
| `src/ring.rs`, `src/ringio.rs` | The ring in Rust; blocking reads and writes for Linux user space: spin, then sleep on an eventfd |
| `src/device.rs`, `src/loopdev.rs` | The daemon's view of `/dev/beringia-gpu`, and the loopback stand-in for it (`loop:PATH`, `native/include/beringia/gpu_loop.h`); the guest's side of a ring for tests |
| `src/supervisor.rs`, `src/serving.rs`, `src/hooks.rs` | The supervisor and the per-ring processes around `server.c`'s `serve()` |
| `src/display/` | The display ring: PRESENT answers, the image table and channels, the viewer link's daemon end, the framebuffer source |
| `src/capture/` | The capture ring: the parser and the surface registry; `src/display/link2.rs`: viewer link v2's daemon end |
| `src/revoke.rs` | The rings the host takes back before their close (SIGBUS) |
| `src/trace.rs`, `src/budget.rs`, `src/metrics.rs` | Debugging aids in each serving process: the library dump, the trace, the snapshots (below); the frame budgets |
| `src/present_dump.rs`, `src/shots.rs` | A debugging aid in the supervisor: the presented images as PNGs on the guest's clock (below), and the PNG and `frames.tsv` writer (the format: `../shots/src/lib.rs`) |
| `src/trace_summary.rs`, `src/snap.rs` | A trace's summary; PNGs of a snapshot's textures (`beringia debug trace-summary`, `beringia debug snap2png`) |
| `tests/` | The Rust tests: the ring alone, the device, the display and capture paths, both links, the present dump, TCP |
| `../gpud-loopclient/tests/c/bench.c`, `bgr10.c`, `display_readback.c`, `readback_offload.c`, `capture_*_test.c` | The stage 1 measurements and the C programs that drive the daemon, through any `libxnu_m2v` |
| `scripts/test-loopback.sh` | The loopback test, on the daemon's loopback device or (`--kmod`) through the test module |
| `../../native/linux/host/gpu.c`, `../../native/include/beringia/gpu_dev.h` | `/dev/beringia-gpu` and `bh_gpu_*` |
| `../../tests/gpu/kmod/`, `../../tests/gpu/run.sh` | The test module (`native/linux/host/gpu.c` as instance 9 and a stand-in for the guest's end) and its test |

    beringia-gpud [-i N] [-d DEVICE] LOADER ICD_JSON [CACHE_DIR]   # the rings of a hosted macOS
    beringia-gpud [ADDRESS:]PORT LOADER ICD_JSON [CACHE_DIR]        # TCP, as xm2v-server

The rings are instance N's (`-i`, else `BERINGIA_INSTANCE`, else 0): `/dev/beringia-gpu` for instance 0,
`/dev/beringia-gpuN` for instance N ([ADR 0009](../../docs/adr/0009-two-instances.md)). `-d` names another device:
a path, or `loop:PATH` for the loopback device on a unix socket. Environment: `XM2V_STATS` (each serving process
prints `server.c`'s and the ring's counters and its frame budgets every 10 s, and the counters when its ring closes),
`BERINGIA_GPU_SPIN_US` (default 50), `BERINGIA_GPUD_WARM=0` (no warm process: a serving process is forked per ring,
below), `BERINGIA_GPUD_PIPELINES=0` (no journal of the first ring's pipeline states, below),
and for debugging (`src/trace.rs`, and `src/present_dump.rs` in the supervisor; the files hold the guest's libraries and
pixels, Apple's among them, and stay on the machine):
- `BERINGIA_GPUD_DUMP_LIBS=DIR`: each library a guest hands a serving process is written to DIR once, as
  `LENGTH-HASH.metallib`, and logged as `[pid] library LENGTH-HASH`, so that a failing lookup or compile can be
  repeated on Linux.
- `BERINGIA_GPUD_TRACE=DIR` (`BERINGIA_GPUD_TRACE_RINGS=0,17` for some rings): `DIR/ringN-PID.trace`, a line for each
  texture made, upload, read-back, pipeline, render pass, texture bound, draw, dispatch, blit and commit;
  `beringia debug trace-summary TRACE [--passes]` sums it up.
- `BERINGIA_GPUD_SNAP=SECONDS,COUNT` with the trace: the textures of COUNT command buffers from SECONDS on, read back
  once each completes, into `DIR/snapN-PID/`; `beringia debug snap2png SNAPDIR [OUTDIR]` makes PNGs.
- `BERINGIA_GPUD_PRESENT_DUMP=DIR`: the registered image each PRESENT shows (the one the display ring's lookup finds, also
  for a held PRESENT published later), before it goes to the viewer, as
  `DIR/present-gMS-sidSID-seedSEED-WxH.png` (`present-g%08llu-sid%u-seed%08x-%ux%u.png`; 8-bit RGBA, lossless: the
  surface's B, G, R, A bytes reordered, the A byte kept, `src/shots.rs`) with a line in `DIR/frames.tsv` (time column
  `guest_ms`), logged as `present-dump: g=MS sid=SID seed=SEED file=PATH`. An image with the pixels and size of the
  last one recorded, whatever its surface, is its `frames.tsv` line alone (`=prev`) and logged `file==prev`; the format
  is described in `../shots/src/lib.rs`. MS is the
  PRESENT's `guest_ns` in ms: the guest's `mach_absolute_time()`, zero at XNU's `rtclock_early_init` early in boot, the
  clock of the `FRAME` lines' `guest_ns` (`src/present_dump.rs` traces it; `kern.boottime` is later than that zero by the
  uptime when the calendar was set). `BERINGIA_GPUD_PRESENT_DUMP_WINDOW=FROM_MS-TO_MS` (default `0-120000`, the end
  not included), `BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS` (default 250: the least guest time after the last frame recorded)
  and `BERINGIA_GPUD_PRESENT_DUMP_MAX` (default 240 files; a repeated frame's line is not one; a 1280x800 boot or desktop
  frame is 6-160 KB as PNG) bound it. Recording is synchronous: each recorded frame delays that PRESENT's answer by its
  SHA-256 (13-17 ms at 1280x800) and, when it is new, its PNG (14-33 ms; measured 2026-12-07 on boot and desktop
  frames), at most once every EVERY_MS; unset, the path does nothing but test a NULL. Frames from the framebuffer copy
  (a lookup miss) are not written. A DIR used before is appended to, but no file in it is written over: the next boot
  starts `g` again, and a frame whose name is an earlier boot's is not recorded (`present-dump: PATH: exists, not
  written over`), so give each boot its own DIR.
- `BERINGIA_GPUD_ICD`: another driver's manifest in place of the command line's (lavapipe's, to tell dzn's part in a
  rendering from the path's; T12 used it that way, `docs/adr/0008-remote-metal-device.md`).
The daemon and the `-local` tests load the bridge `cargo xtask gpud` built them against
(`$BERINGIA_WORK/gpu/dzn/m2v-bridge/target/release`).
The loopback client takes `XM2V_RING=PATH` (the loopback device) or `XM2V_RING=dev:PATH` (the test module's stand-in
for the guest), `XM2V_REMOTE=host:port` (any; `client.c` wants one) and `XM2V_RING_DATA` (data_size in bytes, default
1 MiB).

## The ring as built

ADR 0008's [stage 1 interface](../../docs/adr/0008-remote-metal-device.md) (T1) fixes the layout. It was amended after
the loopback test below; `ring.h` does what the amended text says, and these are the choices behind it:

- **Framing.** T1 puts every message at an 8-byte boundary, while `proto.h`'s messages have arbitrary lengths (a raw
  tail, a string). The writer adds zeros after a message whose payload length (the u64 at offset 8 of its header) is
  not a multiple of 8, and the reader drops them. Guest-to-host messages have the 24-byte `xr_hdr`, host-to-guest
  ones the 16-byte `xr_ans`. `bgr_read` and `bgr_write` do this on the fly, so `server.c` and `client.c` see exactly
  their TCP stream. A header is parsed from the reader's private copy, never from the ring.
- **Counters.** Each side keeps its own counters in private memory and only stores them to the ring. It loads the
  other side's once per pass, and `head - tail > data_size` breaks the ring: the daemon marks it `DEAD` and rings the
  guest, and the guest stops using it.
- **Publishing.** A writer publishes when its stream is between two messages (`client.c` writes at its flush points,
  `server.c` an answer in up to three pieces, published once) or when the ring is full. Longer messages stream
  through; a 4 MB texture goes through a 1 MiB ring.
- **Sleeping.** A side spins 50 µs, then sets its `*_sleeping` word, issues a full barrier, checks once more and
  sleeps. Two threads of a side may sleep at once (the reader for data, the writer for room). The first one polls the
  eventfd and wakes the other after every doorbell.
- **Ringing.** T1 first had only producers ring. A writer that sleeps on a full ring then never wakes, so consumers
  ring too (as `GPU_KICK`'s "produced or consumed" says). With one flag per side, though, a consumer cannot tell a
  writer waiting for room from a reader waiting for data, and both sides would ring whenever the other side sleeps at
  all. `client.c`'s reader thread sleeps whenever no answer is due, so the daemon would ring it after consuming each
  batch, and it would wake for nothing. So a side writes why it sleeps into its word: 1 for data, 2 for room, 3 for
  both. A producer rings only a consumer whose word has 1, and a consumer only a producer whose word has 2 (the
  amended T1). The loopback results below compare the two rules: "T1 doorbells" is the first one.

## The daemon

One supervisor reads the device's records. For each `OPEN` it registers an eventfd for that ring
(`BERINGIA_GPU_IOC_EVENTFD`) and hands the ring to a serving process, which maps it, opens one Vulkan device on dzn
and runs `server.c`'s `serve()` on it, as `xm2v-server` forks one per connection.

- The serving process is the warm one: the supervisor keeps one forked ahead of the next ring, which opens its device
  at once and waits. An `OPEN` sends it the ring's number and size and the descriptors it needs (the ring's eventfd,
  or on the loopback device its memfd and both eventfds, and the image channel's end) over a socket (`SCM_RIGHTS`),
  and the next warm process is forked; its log line ends `(warm)`. Opening the device took every Metal process
  0.9-1.0 s before its first answer, WindowServer's at boot included
  ([boot-speed plan](../../docs/superpowers/plans/2026-12-08-boot-speed.md), Task 5.9). A warm process that dies
  before its ring is forked again; after three, and with `BERINGIA_GPUD_WARM=0`, each `OPEN` forks its own process.
  Tests find a ring's serving process in the log (`ring N (...): process P`), not as the daemon's only child.
- The first warm process of a daemon serves WindowServer (macOS opens its ring before any application's). It keeps the
  journal of the D3D12 pipeline states it makes, `CACHE.d3d12-pipelines` beside the cache directory (the third
  argument), and makes the states of the journal again on a thread right after its device opens, before its ring
  comes (dzn's `DZN_PSO_JOURNAL` and `DZN_PSO_PREWARM`, `patches/mesa-dzn/0002`): the D3D12 driver compiles every
  state again in every process and cannot hand one out, and those compiles were 1.75-2.0 s of WindowServer's first
  frames at boot. Its log has `dzn: prewarmed N pipeline states`. The other warm processes keep no journal and make
  nothing ahead.

- A `CLOSE` ends that process: `SIGTERM`, which prints its counters, then `SIGKILL` after 500 ms. The client's
  objects die with it. Once it has been reaped, the supervisor confirms (`BERINGIA_GPU_IOC_CLOSED`).
- A process that dies by itself (a driver crash, a broken ring) leaves its ring `DEAD`, unless it was closing
  already, and the guest is rung. The confirmation then waits for the guest's `CLOSE`.
- `SIGTERM` or `SIGINT` to the supervisor ends and reaps its serving processes first, so that once it is gone nothing
  of the daemon holds the device and the next daemon may open it. Killed with `-9`, its serving processes die after
  it (`PR_SET_PDEATHSIG`). The device's release (`native/linux/host/gpu.c`), once every process and mapping is gone, marks the rest
  `DEAD`.
- Waits: `server.c` runs every wait on a thread it creates for it, so that what the wait needs can still arrive.
  gpud's `pthread_create` (`src/hooks.rs`, `gpud_spawn`) answers the wait of a command buffer that is done already at once, and gives the others
  to threads that stay (one per wait in progress).
- It warns if run as root. It needs `/dev/dxg` and the device (0600; `beringia boot` gives it to the tree's owner), nothing
  else. Keeping it off XNU's CPUs is the launcher's job (`taskset`).

## /dev/beringia-gpu (native/linux/host/gpu.c)

Part of each instance's host module ([ADR 0009](../../docs/adr/0009-two-instances.md)): `gpu.o` is in `native/linux/host/Kbuild`'s
list, so `beringia_host.ko` has `/dev/beringia-gpu` and `beringia_host1.ko` `/dev/beringia-gpu1`, and the exports are
in `host.h`'s rename list (`bh1_gpu_*`, `bh1_device_event*` for instance 1). The loader dispatches calls 39-41 to its
own host, and resets the rings when it unloads. `beringia boot` gives the device to the tree's owner, and `beringia stop --run` ends a
daemon that still holds it before it unloads the host module (which its open file holds). The user-space interface
is [`gpu_dev.h`](../../native/include/beringia/gpu_dev.h). What it adds to T1 as first written (all in the amended text):

- `mmap` offsets are `id * 16 MiB`: the largest ring (data_size 4 MiB) is 8 MiB + 4 KiB, and rings must not share
  offsets, or revoking one would take the next one's first page too.
- `BERINGIA_GPU_IOC_EVENTFD {id, fd}`: the guest's kicks of that ring signal the serving process's eventfd straight
  from the host call (`eventfd_signal`, safe with interrupts off). That saves a hop through the process reading the
  records. A ring with no eventfd gets `KICK` records instead (T1's "poll reports a kick").
- `GPU_CLOSE` sets the header's state to `CLOSING`. A ring revoked after 1 s without the daemon's confirmation is
  `CLOSED` for the guest, but its id stays taken until the confirmation or the daemon's exit. A late confirmation
  can then not close a new ring with the same id.
- `GPU_OPEN` fails with `-ENODEV` while no daemon has the device open (a daemon serves only devices opened after it),
  with `-EBUSY` for pages that overlap a registered ring, and with `-ENOSPC` past 64 rings.
- Host calls only change state, queue records, signal eventfds and queue work. Revoking a mapping sleeps, so it runs
  as a work item under the lock that the fault handler holds while it fills a page.
- `bh_device_event(bit)` ORs the bit into the word the loader attaches with `bh_device_events_attach()`, sets the
  attached CPU's pending bit and kicks that CPU. The loader attaches once the kernel reports ABI 5. That code
  compiles in when `abi.h` defines `BERINGIA_PENDING_DEVICE` and `device_events` (gpu-xnu's patch). Until then the
  host only counts events, and the kexts poll.
- `bh_gpu_reset()`, for the end of a run, revokes every ring at once and sends the daemon a `CLOSE` for each. The
  supervisor's own rings (display, capture) can so be gone before it reads their `CLOSE`: a touch of one is SIGBUS,
  which the supervisor takes by putting anonymous pages where the ring was; it stops serving it and confirms the
  `CLOSE` as usual (`src/revoke.rs`). Until 2026-12-07 that SIGBUS ended the daemon at the end of display acceptance and
  T12 trial runs (root-fix Task 7: four of WSL's core dumps read, all in the display ring's `bgr_sleep_end`).
- `/sys/class/misc/beringia-gpu/stats`: `daemon N open N closing-or-dead N events N dropped N forced N kicks N rung N`
  (whether a daemon has the device; rings open, and closing or dead; device events raised, and counted before the
  attach; rings revoked by force; the guest's doorbells, `BERINGIA_CALL_GPU_KICK`; the daemon's, `IOC_KICK`).

## Loopback results

`test-loopback.sh dzn lvp`, three runs on 2026-12-01 before T1 was amended, with both doorbell rules and the daemon's
handling of waits as it is here, every check passing in each:

- `ringtest`: the ring alone passes. 20,000 messages of 0-300,000 bytes (most not a multiple of 8, some longer than
  the ring) went through a 64 KiB ring with every byte checked, 460 MB in 0.43 s. A round trip takes 0.3 µs while
  both sides spin, and 24-25 µs median (p99 73-82 µs) through eventfd sleeps. A guest head past the ring's size makes
  the host's read fail and the ring `DEAD`.
- xnulinux's `t2` and `t3` through the ring: all as expected on dzn and on lavapipe. `t3`'s last part kills the
  daemon with `-9`, and its command buffers then end in error, as it expects.
- `kill -9`: of a client, its serving process is gone and the close confirmed; of the serving process, the client's
  next wait fails 87-113 ms later (six runs); of the supervisor, 12 ms later. No daemon process is left.

`../gpud-loopclient/tests/c/bench.c` on dzn, the median of each measurement (the lowest and highest of the three runs):

| | ring, T1 doorbells | ring, exact doorbells | ring, 4 MiB | ring, no spinning | TCP, 127.0.0.1 | the bridge in the process |
|---|---|---|---|---|---|---|
| an answered call (`device_name`), 2000 | 7.6-12.2 µs | 7.3-13.2 µs | 10.7-19.0 µs | 68-104 µs | 51-80 µs | 0.0 µs |
| an empty command buffer committed and waited for, 10,000 | 51-93 µs | 44-141 µs | 44-98 µs | 118-136 µs | 76-131 µs | 5-26 µs |
| its p99 | 201-214 µs | 177-232 µs | 182-214 µs | 223-238 µs | 182-235 µs | 32-78 µs |
| a 1024-thread dispatch committed and waited for, 1000 | 1.46-1.48 ms | 1.31-1.96 ms | 1.31-1.57 ms | 1.39-1.66 ms | 1.30-1.86 ms | 1.06-1.37 ms |
| a 4 MB texture read back (`get_bytes`), 20 | 4.0-5.3 ms | 4.3-6.8 ms | 4.2-4.3 ms | 3.7-5.0 ms | 3.0-5.6 ms | 0.8-1.4 ms |
| a 4 MB buffer filled by a blit, committed and waited for | 5.6-7.0 ms | 5.5-9.0 ms | 5.0-6.5 ms | 5.6-6.4 ms | 4.2-7.1 ms | 1.9-2.9 ms |
| 4 MB written into the texture, then an answered call | 2.0-2.4 ms | 2.1-2.7 ms | 1.5-1.8 ms | 1.7-1.9 ms | 1.2-1.8 ms | 0.5-1.4 ms |

- The ADR's target, an empty commit+wait under 100 µs median over 10,000, was met in 8 of the 9 spinning benches. The
  miss was one run's exact bench, slow in every measurement while a new hosted run had just started. No bench without
  spinning met it. The noise is that of a shared machine: the same bench's median moved by up to 3 times between
  runs.
- What is left is not the ring. The ring's own round trip is 0.3 µs, and TCP on the loopback interface is in the same
  range as the ring. The bridge alone does an empty commit+wait in 5-26 µs. The rest is a thread handing over to
  another on each side: `client.c`'s reader thread wakes the caller with a condition variable, and `server.c` waits on
  a thread of its own.
- `server.c` created that thread for every wait. Before gpud answered a finished command buffer's wait at once and
  kept threads for the others, the T1 bench's median was 84-158 µs (four runs).
- A 4 MB read-back takes 4-5 ms (about 1 GB/s), against 119 ms over TCP from macOS on `beringia0` in stage 0 (which was
  `BeringiaNet`). TCP on the loopback interface is no faster, and the bridge alone takes about 1 ms. From the code,
  the rest is xnulinux's protocol: both ends fingerprint every 4 KB page, and the frame is copied several times.
- Spinning matters. Without it, every answer costs two eventfd wake-ups: 68-104 µs for an answered call, against
  8-19 µs.
- Exact doorbells: over the 12,000 round trips, a guest sleeping under T1's rule woke 811-2226 times with nothing to
  do, about a quarter of its wake-ups. With exact doorbells it did 2-6 times. Their latency is within the noise
  above.
- Idle, the device open for 10 s: no doorbell either way, and the client used 0.0-0.1 ms of CPU. The serving
  process used 13-18 ms in 7 s, nearly all in one unnamed thread the Vulkan stack starts. The bridge alone in a
  process uses 18-23 ms in 10 s idle.

With the amended defaults (one run, 2026-12-02, a hosted run of instance 0 using 4 CPUs meanwhile): every check
passed, on dzn and lavapipe. On dzn, an empty commit+wait took 105.5 µs median (p99 207 µs), an answered call 8.4 µs,
and the 4 MB read-back 4.6 ms. Over the whole bench the serving process woke 7853 times, 264 of them with nothing
to do.

### Through native/linux/host/gpu.c (tests/gpu)

`tests/gpu/run.sh` (as root, through the run queue, so with the machine to itself): the host modules of both
instances, then `test-loopback.sh --kmod dzn` and the checks only the module has, through `beringia_gputest.ko`. That
is `native/linux/host/gpu.c` built as instance 9, with a stand-in for the guest's end. The stand-in makes each ring in pages from
the page allocator, writes the header as the kext does, and makes the host calls with interrupts off.
`beringia-gpud` and the clients run as the tree's owner.

- The host modules of instances 0 and 1 load side by side (no loader, so no XNU runs) with `/dev/beringia-gpu` and
  `/dev/beringia-gpu1`, and instance 1's exports are `bh1_gpu_*` and `bh1_device_*`. `beringia-gpud -i 1` opens
  instance 1's device, a second daemon gets `EBUSY`, and both modules unload once it is stopped.
- Through `native/linux/host/gpu.c`, t2 and t3 pass, and so do the bench and the three `kill -9` cases. A client fails 88 ms after
  its serving process is killed, and 76-89 ms after the daemon is.
- A ring opened while no daemon runs fails with `ENODEV` (`renderer ...: No such device`). With the supervisor
  stopped, a client's close is revoked by force: Linux's log has `ring 0 revoked after 1 s without the daemon's
  confirmation`, then the stand-in's `ring 0 CLOSED 1036 ms after its close: pages freed`, and the device's
  `forced` counter is 1. Continued, the supervisor confirms late (`ring 0 closed`). The test module unloads, and
  Linux's log has no warning over the whole test.
- After each section no process held a device, and the script unloaded what it loaded (job `20261202-022936`, every
  check passing).

The bench through the kernel ring, medians (the lowest and highest of three runs, jobs `20261201-235820`,
`20261202-022655` and `20261202-022936`; without spinning, of the last two):

| | ring (1 MiB) | ring, no spinning |
|---|---|---|
| an answered call (`device_name`), 2000 | 11.3-14.4 µs | 43.4-45.3 µs |
| an empty command buffer committed and waited for, 10,000 | 39.5-47.9 µs (p99 107-167 µs) | 64.6-68.2 µs (p99 142-167 µs) |
| a 1024-thread dispatch committed and waited for, 1000 | 1.09-1.40 ms | 1.08-1.17 ms |
| a 4 MB texture read back | 2.2-2.8 ms (1.5-1.9 GB/s) | 2.3-3.3 ms |
| a 4 MB buffer filled by a blit, committed and waited for | 3.3-4.5 ms | 3.7-4.8 ms |
| 4 MB written into the texture, then an answered call | 1.37-2.28 ms | 1.22-1.64 ms |

- The ADR's target (under 100 µs median) holds with room to spare in all three runs, spinning or not.
- The kernel ring had the machine to itself in these runs, the memfd ring above did not, so the two sets of numbers
  are not a comparison of the transports.
- Idle for 10 s: the client used 0.1-0.3 ms of CPU, and no doorbell was rung either way.

## BGR10A2Unorm on dzn

CoreDisplay's GPU pass renders into `MTLPixelFormatBGR10A2Unorm` (blue in bits 0-9, green 10-19, red 20-29, alpha
30-31): Vulkan's `A2R10G10B10_UNORM_PACK32`. Direct3D 12 has no such format and dzn reports no feature of it at all
(`A2B10G10R10_UNORM_PACK32`, red in bits 0-9, has every one), so WindowServer's GPU pass pipeline was refused in the
first trial of stage 2 (`newRenderPSO failed (... fmt0=94)`, run `20261202-091312`).
[`patches/metal2vulkan/0004`](../../patches/metal2vulkan/) emulates it: the image is `A2B10G10R10` holding
Metal's bytes exactly (red in the image's blue field), as the sampled twin's image already did, so copies, `getBytes`
and `replaceRegion` are unchanged and sampling keeps the twin's swizzle; a fragment output to such an attachment, a
colour input from it, its clear colour, its write mask and the blend constant are exchanged. A device that renders
`A2R10G10B10` (lavapipe, the CPU device) keeps the direct format.

`../gpud-loopclient/tests/c/bgr10.c` checks it through the bridge interface; each case reads the texels back with `get_bytes` (a code may
differ by 1 where a device rounds a half its own way). On 2026-12-02 (`bgr10-local` in the process, `bgr10-ring`
through `beringia-gpud`'s loopback ring):

| Case | lavapipe, unpatched | dzn, unpatched | dzn, patched (both ways) |
|---|---|---|---|
| clear (0.25, 0.5, 0.75, 1) | `0xd00802ff` | the render pass refused (`Unsupported`: needs `A2B10G10R10_UNORM_PACK32` as a colour attachment); the test stops there | `0xd007feff` (green 511) |
| draw (0.2, 0.4, 0.6, 1) | `0xccc66666` | | `0xccd66666` |
| sampled into RGBA8 | 51 102 153 255 | | the same |
| write mask red and alpha; blue | `0xccc00000`; `0x00000266` | | `0xccd00000`; `0x00000266` |
| One + One; SourceAlpha over, alpha 0.5 | `0xdcda6766`; `0x8e6531b3` | | `0xdcda6766`; `0x4e7531b3` (alpha 1) |
| BlendColor (0.25, 0.5, 1, 1) | `0xd00803ff` | | `0xd007ffff` |
| replaceRegion, get_bytes, sampled | `0xfff00000`, red | | the same |

On the machine (run `20261202-122233`, gpu-xnu's `ws-metal-trial.sh res` with this daemon, 1920x1080): WindowServer
still logs `Metal compositor activated`, 19 rings open, and neither the daemon's log nor WindowServer's lines have a
refused pipeline (`newRenderPSO failed`, `GetGPUPassRenderPipelineState`) any more. The desktop's defects stay as they
were without the patch (run `20261202-094552`): the menu bar's text nearly invisible, no Dock or notification
background, the widgets and the area a moved window left black; the screenshots' lit fraction is 0.9325, 0.9325 and
0.9372 at 120, 240 and 480 s, against 0.9325, 0.9325 and 0.9371 unpatched and 0.9998, 0.9998 and 0.9944 on the CPU
device (`beringia_metal=1`, run `20261202-093633`). So the GPU pass's format was not their cause.

A scan of metal2vulkan's representation of every Metal pixel format on both devices (sampling, filtering, rendering,
blending, storage) finds, with the patch, these gaps on dzn that lavapipe does not have: `A1BGR5Unorm` (no
`R5G5B5A1`), `BGRA4Unorm` (no `VK_EXT_4444_formats`) and linear filtering of the stencil-bearing depth formats.
`BGRA8Unorm`, `RGBA16Float`, `BGR10A2Unorm` and the extended-range formats render and blend as on lavapipe.

## Measuring the display path

What a frame costs is measured at four places; [the 2026-12-09 record](../../docs/research/2026-12-09-display-frame-rate.md)
shows them in use.

- **In the guest**, the Metal plugin's `XCM PERF` lines in the unified log, one per kind every 15 s (a bundle built
  with `BERINGIA_XCM_PERF_DEFAULT=1`, or `XNU_CPU_METAL_PERF` in the process's environment): `wait_async` and
  `wait_explicit` (a command buffer's completion, awaited by the plugin or by the caller), `writer_wait` and
  `writer_same` (a read of an IOSurface texture that had to wait for the surface's writer, or had not),
  `surface_shared` and `surface_new` (a texture over an IOSurface that shares the surface's remote texture, or got
  its own), `display_fused` and `display_upload` (a surface read back or uploaded), `flush_iosurfaces`, the four
  `hop_*` of a waited request, and a `buffers` line (buffers by storage mode, `didModifyRange:`, megabytes hashed
  and sent at commit).
- **In a serving process**, with `XM2V_STATS`: every 10 s the counters, the budgets (`loop_busy`, `fused_total`,
  `fused_readback`, `wait_completed`, ...), the loop's time by operation, and the ring's line, where `for room`
  counts the sleeps of a writer that found the ring full.
- **In the supervisor**, the `FRAME` line of each present (`shown`, `unknown`, `dropped`) and the `FUSED` and
  `UPLOAD` acknowledgements (`ack_fail` must stay 0).
- **Two tests without a guest**: `display-readback-offload` in `test-loopback.sh` (a light request during a
  4096x4096 display readback answers within 5 ms) and `test-alloc-churn.sh`.

## Not done here

- ADR 0008's latency target from macOS. The joint test with the kext and `client.c`'s macOS ring transport (T4) is
  `tests/gpu/joint.sh`. In batch 8's merged run its part a passed (run `20261202-144744`), and part b passed every check
  but that one (run `20261202-145412`): an empty commit+wait from a sandboxed macOS process took a median of 345.7 µs
  (p99 2947.5 µs) over 10,000, against the target of 100 µs. Through `native/linux/host/gpu.c` with the stand-in guest it is 40-48 µs
  (above), so the rest is in the macOS side or the hosted CPUs (inferred).
- `server.c`'s decoder is xnulinux's, "not hardened against a hostile client". The ring's counters are checked; the
  messages are not fuzzed.
- In stage 1 a Metal device still costs its process a dzn device and the D3D12 runtime's threads.
