# native/linux/host/ — beringia_host.ko (GPL-2.0-only)

The only code that touches Linux internals.

| File | What |
|---|---|
| `main.c` | Module init/exit, global pool parameters (`carve=`, `ram=`, `selftest=`, `selftest_instances=`; `statecheck=` and `statecheck_us=` are in `world.c`), direct-I/O disk helpers (`bh_disk_*`) |
| `ctl.c` | `/dev/beringia-ctl` ioctl interface (`native/include/beringia/ctl.h`), `class "beringia"`, dynamic per-instance char devices `/dev/beringia/<N>/{fb,input,chan,gpu,fs,audio}`, `/sys/class/beringia/inst<N>/`, loader registration (`bh_loader_register`) |
| `mem.c` | Global RAM pool (`carve=` / `ram=`, ADR 0007 + ADR 0019) and per-instance low/high extent allocator with zero-on-alloc and adjacent-extent coalescing on free |
| `arch/x86_64/world_asm.S`, `world.c`, `world.h` | The world switch across 64 global world slots: enter, host call, forwarded interrupt, abort, lazy MSRs (`TSC_AUX` encodes `0xbe \| (wslot << 16) \| guest_cpu`), state safety net |
| `cpu.c` | Global Linux CPU & world-slot pool, pinned CPU threads, kicks, idle waits, one-shot timers, per-instance stop with NMI recall (`recall_secs=`), and run-time wedge watch (`wedge_secs=`) |
| `fb.c` | `/dev/beringia/<N>/fb`: per-instance hosted framebuffer (`read` and read-only shared `mmap` revoked on unpublish) |
| `input.c` | `/dev/beringia/<N>/input`: per-instance keyboard and pointer event ring drained by `BeringiaInput` |
| `net.c` | `beringia<N>`: per-instance Linux network device paired with `BeringiaNet` |
| `fs.c` | `/dev/beringia/<N>/fs`: BeringiaFS ring (calls 44-46) as a byte stream for `beringia-fsd` ([tools/fs/README.md](../../../tools/fs/README.md)) |
| `chan.c` | `/dev/beringia/<N>/chan`: console channel byte stream with `BeringiaChannel` (calls 42-43) ([crates/guest-chand/README.md](../../../crates/guest-chand/README.md)) |
| `audio.c` | `/dev/beringia/<N>/audio`: PCM audio ring (call 48) read by `beringia-audiod` |
| `gpu.c` | `/dev/beringia/<N>/gpu`: remote Metal device rings (calls 39-41, ADR 0008) for `beringia-gpud`; interface in `include/beringia/gpu_dev.h` |
| `event.c` | Per-instance device events (ABI 5): `bh_device_event(inst, bit)` |
| `selftest.c`, `selftest_asm.S` | Multi-instance world-switch self-test (`selftest_instances=1..4` or `BERINGIA_CTL_SELFTEST`) without XNU |
| `internal.h` | Declarations shared inside the module |
| `include/beringia/host.h` | The `struct bh_instance`-scoped interface `beringia_xnu.ko` uses (MIT) |

## Dynamic Multi-Instance (ADR 0019)

`make` builds a single `beringia_host.ko` supporting up to 64 concurrent instances (`BERINGIA_MAX_INSTANCES`):

- Loads once with the machine's RAM pool (`carve=` / `ram=`) and exposes `/dev/beringia-ctl`.
- Every `BERINGIA_CTL_CREATE` allocates a `struct bh_instance`, carves disjoint low/high RAM chunks and Linux CPUs from
  the global pools, registers `/dev/beringia/<N>/{fb,input,chan,gpu,fs,audio}`, `beringia<N>`, and
  `/sys/class/beringia/inst<N>/`, and calls the registered loader's `start(inst, req)` callback.
- Every `BERINGIA_CTL_DESTROY` stops only that instance's CPUs, tears down its devices, and returns its CPUs and RAM
  chunks to the global pools while all other instances continue uninterrupted.
- Standalone test kmods (`tests/{chan,fs,gpu}/kmod`) compile with `-DBH_STANDALONE_TEST` so subsystem files can still be
  exercised in isolation via `miscdevice`.

`bh_file_open` takes a file's size from its mapping, so a disk can also be a block device (a run's snapshot,
`beringia disk copy`). `selftest_cpu=N` runs the self-test starting from Linux CPU N (default 1).
