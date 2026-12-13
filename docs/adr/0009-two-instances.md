<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 0009 — Two hosted instances at once: one pair of modules per instance

Status: accepted, implemented (2026-12-01; `tests/e2e/two-instances.sh`, runs `20261201-232004` and `-i1`)

## Context

The machine (20 Linux CPUs, 16 GiB for Linux, 7 GiB reserved for XNU) holds one macOS run at a time. Verification is
the bottleneck: every change waits for the one run slot. Two runs at once would double it. Everything is
single-instance today:

- **Memory**: one carve-out (`memmap=3G$0x20000000 memmap=4G$0x400000000`, `BERINGIA_CARVE`), claimed whole.
- **CPUs**: Linux CPUs 1-4 (`BERINGIA_LINUX_CPU`, `BERINGIA_NCPUS`), with the VMBus channels moved off them.
- **Devices**: `/dev/beringia-fb`, `/dev/beringia-input`, the network device `beringia0` on 192.168.77.0/24.
- **Run control**: one lock (`/run/beringia/run.lock` and `$BERINGIA_WIN_DIR/run.lock`), one marker for the
  watchdog (`run/armed`), one set of module parameters, `dmesg -C` at every boot.
- **Modules**: Linux loads a module once per name, and refuses a second module that exports a symbol another one
  already exports. `beringia_host.ko` exports the whole host interface (`host.h`).

What XNU needs below 4 GiB decides how the low reservation can be shared:

- The boot data must be below 4 GiB: `boot_args`' `kaddr`, `ksize`, `MemoryMap` and `deviceTreeP` are 32-bit fields.
- The kernel's range must start low enough for its early allocations to stay inside the bootstrap page tables.
  `Idle_PTs_init` maps physical memory from 0 up to `physfree` with 4 KiB pages from `KPTphys`, which has
  `NKPT` = 500 pages (`osfmk/i386/pmap.h`): 500 x 2 MiB = 1000 MiB. `physfree` is the kernel's slide plus the kernel,
  the boot data and those tables. With today's prelinked kernel (`ksize` 0x2f52000, about 48 MiB, run
  `20261201-132948`), a kernel range must start below about 940 MiB. Today's starts at 512 MiB.
- The framebuffer is at the top of the kernel's range. The other ranges, below or above 4 GiB, can be anywhere and in
  any number (ADR 0007).

## Decision

### An instance is a pair of modules built for it

Instance 0 is `beringia_host.ko` and `beringia_xnu.ko`, as today. Instance N (N >= 1) is `beringia_hostN.ko` and
`beringia_xnuN.ko`, next to them in `host/` and `loader/`: the same sources built with `BERINGIA_INSTANCE=N`. Kbuild
compiles them in `iN/` from generated one-line sources that define the number and include the real ones. `make -C
host` and `make -C loader` build instances 0 and 1. The instance number:

- **renames the host's exported symbols**: `bh_X` becomes `bhN_X` (a list in `host.h`), so both host modules load
  side by side, and a loader built for instance N links only against instance N's host;
- **names what the host creates**: devices, the network device, the log prefix (`beringia1:` in the kernel log), the
  CPU threads (`beringia1/0`), the NMI handler, the `/proc/iomem` claim;
- changes nothing else. Both copies run the same code, each with its own state, on disjoint Linux CPUs.

A run is still "load the instance's two modules, unload them at the end". Module parameters stay the run's
configuration, and the trace file stays the run's own.

Alternatives:

- **One host module and one loader that manage N instances**, chosen through a control device. This needs per-instance
  state behind every call of `host.h`, a control interface to start and stop instances, and a host and a loader that
  are never reloaded while any run goes. Both instances would have to run the same build. But the reason for a second
  slot is that two agents test two different trees at once, host and loader changes included.
- **One shared host module and a loader per instance.** It has the same shared-build problem for host changes. It also
  needs an instance argument on every logging and device call, and the last run to stop must unload the host.

What the chosen way costs: two copies of the world switch are loaded, each with its own IDTs, per-CPU areas and NMI
handler. They share nothing but Linux. A world switch saves and restores everything it changes on every entry, so a
CPU that runs one instance's thread is unaffected by the other's. Overlapping CPU sets are refused at boot: both XNUs
use the same kernel addresses, and a CPU that ran one would keep its global TLB entries for the other. A bug that
takes Linux down still ends both runs.

### Names

| | Instance 0 | Instance N (N >= 1) |
|---|---|---|
| Modules | `beringia_host`, `beringia_xnu` | `beringia_hostN`, `beringia_xnuN` |
| Exported symbols | `bh_*` | `bhN_*` |
| Framebuffer | `/dev/beringia-fb`, `/sys/class/misc/beringia-fb/geometry` | `/dev/beringia-fbN`, `/sys/class/misc/beringia-fbN/geometry` |
| Input | `/dev/beringia-input` | `/dev/beringia-inputN` |
| Network | `beringia0`, 192.168.77.0/24 | `beringiaN`, 192.168.(77+N).0/24 |
| Kernel log prefix | `beringia:` | `beringiaN:` |
| Linux-side state | `/run/beringia/` | `/run/beringiaN/` |
| Windows-side lock, marker | `$BERINGIA_WIN_DIR/run.lock`, `run/armed`, `run/last` | `runN.lock`, `runN/armed`, `runN/last` |
| Run id | `YYYYmmdd-HHMMSS` | `YYYYmmdd-HHMMSS-iN` |
| nftables table | `beringia` | `beringiaN` |

Instance 0 keeps every name it has today, so tools and habits that know only one instance still work.

### Selection

Scripts take `BERINGIA_INSTANCE`. Unset, a run is instance 0 with all of the machine, as before. Set to 0 or 1,
it is that instance with its share. Unset is not quite the old run in a few details: its disk is a snapshot by
default (`BERINGIA_DISK_MODE=copy` for the copy); `experiment.sh` no longer clears the kernel log before a thread dump
(it reads from a marker); `selftest.sh` starts at `BERINGIA_LINUX_CPU` (default 1, as before); summaries count only
lines with its own `beringia:` prefix as its panics; two log lines say "instance 0"; and `boot.sh` passes `kernel=`
explicitly. `scripts/lib/env.sh` derives every name above from it. The tools take the instance
from the same variable or from an option, and an explicit device path still wins.

### Memory

Each instance gets half of each reservation, with the kernel ranges first:

| Range | Instance 0 | Instance 1 |
|---|---|---|
| kernel range (below 1 GiB) | `0x20000000`, 256 MiB | `0x30000000`, 256 MiB |
| rest of the low reservation | `0x40000000`, 1280 MiB | `0x90000000`, 1280 MiB |
| high reservation | `0x400000000`, 2 GiB | `0x480000000`, 2 GiB |
| total | 3.5 GiB | 3.5 GiB |

- `env.sh` derives the shares from `BERINGIA_CARVE`: the first range below 4 GiB gives each instance 256 MiB from its
  start, in instance order, then its rest is halved; every other range is halved. The kernel range of instance 1
  starts 256 MiB after the reservation does, so the reservation must start below about 680 MiB.
  `BERINGIA_CARVE_0` and `BERINGIA_CARVE_1` override the shares.
- An instance's ranges are never neighbours of each other. XNU merges neighbouring EFI ranges into one region, and
  `bh_phys` cannot follow a buffer from one carve-out mapping into the next.
- A 256 MiB kernel range holds the kernel (staged at its top first: at most a quarter of the range, 64 MiB; today's is
  47 MiB), the boot data, XNU's bootstrap tables and the framebuffer (at most an eighth of the range, 32 MiB;
  1920x1080 takes 8 MiB).
- Optional, per run: more RAM for an instance from Linux (ADR 0007, `BERINGIA_RAM_N`, `ram=`), from
  `alloc_contig_pages()` when there is no CMA area. This needs no change to `.wslconfig`, but it did not work here:
  with 16 GB of Linux's memory free, after the cache was dropped and the VM had been up for 1.5 hours, not one
  256 MiB piece could be had for either instance (run `20261201-231054`). A CMA area (`cma=`, a change to `.wslconfig`)
  is the way to more memory per instance.
- `BERINGIA_RAM` is shared out like the reservation: with `BERINGIA_INSTANCE` set, each instance takes half of it
  (`ram=`) unless `BERINGIA_RAM_N` says otherwise. So the CMA variant of `.wslconfig` (only the low range in
  `BERINGIA_CARVE`, `BERINGIA_RAM=4G`) gives each instance 1.5 GiB of the reservation and 2 GiB from the CMA area.
- The loader refuses a kernel range that ends, with the kernel, its boot data and 16 MiB for XNU's first page tables,
  above 1000 MiB (`loader/boot.c`): XNU would die in `fillkpt` without a word. `env.sh` warns earlier for the shares it
  derives; this covers `BERINGIA_CARVE_N` given by hand and a large RAM disk.

### CPUs

`BERINGIA_NCPUS` is the machine's hosted CPUs, as `BERINGIA_CARVE` is its memory: 8 by default since 2026-12-12 (half
of Linux's CPUs where that is fewer; `scripts/lib/env.sh`, `tools/beringia/config.py`). A whole-machine run (no
`BERINGIA_INSTANCE`) has all of them, Linux CPUs 1-8: that leaves Linux 12 here (CPU 0 and 9-19, for the VMBus
channels, `beringia-gpud` and the other daemons). Each instance has an equal part of them, one part after the other
(`beringia_instance_cpus`): instance 0 runs on Linux CPUs 1-4 and instance 1 on 5-8, as before; `BERINGIA_NCPUS_N`
and `BERINGIA_LINUX_CPU_N` say otherwise. A whole-machine run overlaps instance 1's CPUs, so `boot.sh` refuses it while
instance 1 runs.

Eight is the user's decision (2026-12-12), not a measured gain: eight hosted CPUs boot and draw no faster than four
(T17 on 2026-12-02 for Chrome; the boots and the display acceptance test of 2026-12-12). What holds them back is an
open problem with its own row in docs/current-issues.md.

- `boot.sh` moves the VMBus channels off the CPUs of both instances, and of any instance that runs.
- It refuses a CPU range that overlaps one a running instance uses. It reads that from the instance loader's module
  parameters (`linux_cpu`, `ncpus`), under the machine's boot lock (below), so the other instance is never between
  its two insmods. `selftest.sh` does the same check.
- From that check through both insmods, one `boot.sh` at a time holds the boot lock, whatever the instance or the
  WSL distribution: `$BERINGIA_MACHINE_STATE/boot.lock`, in the tmpfs all WSL2 distributions share (`/mnt/wsl/beringia`;
  `/run/beringia` where there is none). It covers the channel moves too. Linux matches Hyper-V's
  answers to ModifyChannel by channel, so two moves of the same channel at once can complete the same request twice,
  and the other writer then waits uninterruptibly for good. Instance 0's `boot.sh` waited like this when both instances
  booted at the same moment (run `20261201-221042`), until a third move of that channel, made by hand 11 minutes later,
  completed its request (and then waited itself).

### Run control

- **Locks and markers**: each instance has its own lock, its own marker for the watchdog, and its own experiment
  lock.
- **Machine-wide state**: the boot lock, the saved host settings and IPv4 forwarding's saved value are the machine's,
  so they live in `$BERINGIA_MACHINE_STATE` (`/mnt/wsl/beringia`, shared by all WSL2 distributions), not in one
  distribution's `/run`.
- **Shared host settings**: the fail-fast settings and the console log level are saved by the first run and put back
  only by the last one to stop, both under `host-settings.lock`; a stop while another instance holds the boot lock
  leaves them for that instance.
- **The kernel log**: `boot.sh` clears it, under the boot lock, only when no other instance is loaded, booting or
  stopping. Tools that look for a panic in it
  match their own instance's prefix. The trace file has only the instance's own lines.
- **The watchdog** (v3) watches every `run*/armed` marker. Each run is mirrored and expires on its own: its stop
  script runs with its `BERINGIA_INSTANCE`. A dead or hung VM is an incident for every armed run, and the VM is
  stopped once.
- **The network**: each instance has its own dnsmasq, leases and NAT table. IPv4 forwarding is host-wide: the first
  `up` saves it and the last `down` puts it back.
- **The disks**: each run has its own disk. Pruning counts each instance's disks on their own, and never touches a disk
  that a loaded loader has.

### How a device joins an instance (ADR 0008 stage 1 and later)

A device is part of its instance's modules, so it gets the instance's number and nothing else to manage. For
`/dev/beringia-gpu` and `/dev/beringia-chan` (`host/gpu.c`, `host/chan.c`, calls 39-43), and any device after them:

- **Sources**: the file goes into `host/Kbuild`'s `bh-c` list (or the loader's `ldr-objs`). Instance 1's module gets
  it from there: Kbuild compiles it again in `i1/` with `BERINGIA_INSTANCE=1`.
- **State**: plain `static` variables, as in `fb.c`. Each instance's module has its own copy, so no per-instance
  arrays or instance arguments are needed.
- **Names**: everything visible system-wide is named with the instance's suffix, through `host/internal.h`:
  `BH_DEV_NAME("beringia-gpu")` gives `/dev/beringia-gpu` for instance 0 and `/dev/beringia-gpu1` for instance 1, and
  `BH_NAME` gives `beringia` or `beringia1` (threads, workqueues, IRQ or NMI handler names, `/proc/iomem` claims,
  sysfs classes). Misc devices, network devices and handler names must be unique, or the second instance's module
  fails to load. Unregistering by name (an NMI handler) would remove the other instance's.
- **Exports**: every new export (`bh_device_event`, `bh_gpu_*`, ...) gets a line in `host.h`'s rename list. Instance
  1 then exports it as `bh1_...`, and its loader calls that one. `make -C host` fails if `beringia_host1` exports a
  name without the `bh1_` prefix (`Module.symvers`).
- **Host calls**: nothing to do. Each loader's dispatch reaches its own host's devices.
- **A module of its own** (if a device ever needs one): build it once per instance the same way (generated `i1/`
  sources, the suffix in its name), link it against instance N's `bhN_*`, and load and unload it with that instance's
  run (`boot.sh`, `stop.sh` with `$BERINGIA_SFX`).
- **Linux programs**: `beringia-gpud`, `beringia exec` and `beringia console` take the instance from
  `BERINGIA_INSTANCE` (or an option), and open that instance's device: `/dev/beringia-gpu` plus `${BERINGIA_SFX}` in
  scripts (`scripts/lib/env.sh`), the same rule in programs. Their sockets, ports and run-time files are per instance
  too: `/run/beringia$SFX/`, a TCP test port of 17001 + N, a server on 192.168.(77+N).1.

### Disks: a copy-on-write snapshot per run

Today each run copies the 31 GB golden image (`disk-copy.sh`), which takes about a minute and 31 GB of space per kept
copy. Instead, each run gets a device-mapper snapshot of the golden image, made in under a second:

- **The snapshot**: the golden image goes on a read-only loop device, shared by all runs. Each run has a sparse
  copy-on-write file, `$BERINGIA_WORK/runs/ID/disk.cow`, as big as the image. Over the two goes a persistent
  `snapshot` target, `/dev/mapper/beringia-ID`.
- **The module**: the WSL kernel has `dm-snapshot` only as a module that it does not ship, so
  `scripts/host/dm-snapshot.sh` builds it out of tree from `LINUX_KDIR`'s own sources (`BERINGIA_DM_SNAPSHOT_KO`).
- **BeringiaDisk**: its host side opens `disk=PATH` with `filp_open` and does positional `kernel_read` and
  `kernel_write`, which work on a block device. Only the size changes: `bh_file_open` takes it from the file's mapping,
  because a device node's own inode has size 0. linux-apfs-rw mounts the block device directly, without `loop`.
- **After a WSL restart**: the copy-on-write file stays, and `disk-copy.sh --attach RUN_ID` puts the snapshot together
  again over the image it was made of (`disk.table`), for a harvest after the fact; `harvest.sh` and `run-files.sh` do
  this by themselves.
- **Space**: no disk is made with less than `BERINGIA_DISK_FREE_GIB` (16) GiB free on the file system of the runs: a
  copy-on-write file that cannot grow invalidates the snapshot, and the run's disk fails with I/O errors. A run wrote
  3.6 GB (run `20261201-213950`).
- **Pruning**: `BERINGIA_KEEP_COPIES` (2) disks per instance, besides any disk a loaded loader has (compared as a device
  or a file, not as a path). The golden image's read-only loop is detached once no snapshot uses it.
- **The fallback**: `BERINGIA_DISK_MODE=copy`, or no `dm-snapshot` module, keeps today's copy.

## Consequences

- Two runs at once, each with 3.5 GiB, 4 CPUs, its own display, input, network and disk. A single run keeps all
  7 GiB, as before. In 3.5 GiB macOS logs in more slowly: the Dock was not drawn yet six minutes after both
  booted, and was ten minutes after (runs `20261201-225436`, `20261201-232004`).
- Twice the module builds: each `make` builds both instances, which takes seconds.
- New exports must be added to the rename list, or instance 1's build fails.
- Both macOS instances have the same platform UUID (`/efi/platform/system-id`) and the same en0 MAC address. They are on
  separate links, so neither matters.
- The run queue can run two jobs at once: one per instance, each with its `BERINGIA_INSTANCE`.
