# native/linux/host/ — beringia_host.ko (GPL-2.0-only)

The only code that touches Linux internals.

| File | What |
|---|---|
| `main.c` | Module init/exit, parameters (`carve=`, `ram=`, `trace=`, `selftest=` and its options; `statecheck=` and `statecheck_us=` are in `world.c`) |
| `mem.c` | XNU's RAM: carve-out claim and mapping, pieces taken from Linux for `ram=` (CMA area, `alloc_contig_pages`; ADR 0007), physical-address access for host services |
| `arch/x86_64/world_asm.S`, `world.c`, `world.h` | The world switch: enter, host call, forwarded interrupt, abort (and the re-delivery of any vector still in service then); capture and restore of Linux's CPU state, the lazily switched syscall MSRs (a user return notifier), the state safety net |
| `cpu.c` | Pinned CPU threads, kicks, idle waits, one-shot timers; the stop, which recalls a CPU that does not come back with NMIs (`recall_secs=`) |
| `fb.c` | `/dev/beringia-fb`: the hosted framebuffer for Linux readers (screenshots, the viewers): `read`, and a read-only shared `mmap` that unpublishing revokes |
| `input.c` | `/dev/beringia-input`: a ring of keyboard and pointer records written by Linux, drained by `BeringiaInput` |
| `net.c` | `beringia0`: the Linux network device at the other end of `BeringiaNet` |
| `fs.c` | `/dev/beringia-fs`: BeringiaFS's ring (calls 44-46) as a byte stream for `beringia-fsd`; the server never maps XNU's memory ([tools/fs/README.md](../../../tools/fs/README.md)) |
| `chan.c` | `/dev/beringia-chan`: the console channel, a byte stream with `BeringiaChannel` (calls 42-43); its resets, and the hangup at the run's end ([crates/guest-chand/README.md](../../../crates/guest-chand/README.md)) |
| `gpu.c` | `/dev/beringia-gpu`: the rings of the remote Metal devices (ADR 0008 stage 1) for `beringia-gpud`, and the guest's calls 39-41 (`bh_gpu_*`); interface in `include/beringia/gpu_dev.h` |
| `event.c` | Device events (ABI 5): `bh_device_event(bit)` wakes a hosted kext through `beringia_shared.device_events` and CPU 0's `BERINGIA_PENDING_DEVICE`, once the loader has attached them |
| `selftest.c`, `selftest_asm.S` | A minimal foreign world for testing the switch without XNU |
| `internal.h` | Declarations shared inside the module |
| `include/beringia/host.h` | The interface `beringia_xnu.ko` uses (MIT) |

## Instances

`make` builds two modules from these sources (docs/adr/0009-two-instances.md): `beringia_host.ko` for instance 0 and
`beringia_host1.ko` for instance 1, whose objects Kbuild compiles in `i1/` from generated one-line sources that define
`BERINGIA_INSTANCE=1` and include the real ones (`BERINGIA_EXTRA_INSTANCES=` builds instance 0 only). Instance 1:

- exports every function of `host.h` as `bh1_...` (the list in `host.h`), so both host modules load side by side. A
  new export needs a line there: `make` fails when instance 1 exports a name without the `bh1_` prefix;
- names what it creates with its number (`internal.h`'s `BH_NAME` and `BH_DEV_NAME`): `/dev/beringia-fb1`,
  `/dev/beringia-input1`, `/dev/beringia-chan1`, `/dev/beringia-gpu1`, `/dev/beringia-fs1`, `beringia1`, the
  `beringia1:` prefix in the kernel log, the threads `beringia1/N`, the NMI handler, the `/proc/iomem` claims.
  Instance 0 keeps the names it always had;
- is otherwise the same code with its own state, its CPUs on other Linux CPUs than instance 0's.

`bh_file_open` takes a file's size from its mapping, so a disk can also be a block device (a run's snapshot,
`beringia disk copy`). `selftest_cpu=N` runs the self-test from Linux CPU N (default 1), away from another
instance's CPUs.
