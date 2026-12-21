<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 0019 — Dynamic multi-instance architecture: single host/loader module pair and `/dev/beringia-ctl`

Status: accepted (2026-12-21; supersedes [ADR 0009](0009-two-instances.md))

## Context

[ADR 0009](0009-two-instances.md) enabled two simultaneous macOS instances by compiling a second copy of both kernel
modules (`beringia_host1.ko`, `beringia_xnu1.ko`) in `i1/` with compile-time symbol renaming (`bh1_*`), hardcoded
`INSTANCES = 2` halving in `crates/core/src/rules.rs`, and a fixed 256 MiB low-memory slot per instance constrained by
XNU's stock `NKPT = 500` bootstrap page-table ceiling (`1000 MiB`).

That approach has four structural limits:

1. **Static build duplication**: Every extra instance required another compiled `.ko` pair, duplicate `world_asm.S`
   and NMI handlers, and an error-prone symbol rename list in `host.h`.
2. **Hard 2-instance ceiling**: Starting at 512 MiB (`0x20000000`), only two 256 MiB low kernel ranges fit below
   XNU's 1000 MiB `NKPT` limit, and `crates/core/src/rules.rs` rejected any `BERINGIA_INSTANCE` other than `0` or `1`.
3. **Coarse lifecycle**: Starting or stopping an instance required `insmod` / `rmmod`, relying on user-space lock files
   and polling module parameters to avoid CPU/memory overlap.
4. **Inconsistent device namespace**: Instance 0 used unsuffixed names (`/dev/beringia-fb`) while instance 1 appended
   a suffix (`/dev/beringia-fb1`), complicating uniform N-instance management.

## Decision

### 1. Single resident module pair (`beringia_host.ko` + `beringia_xnu.ko`)

- `beringia_host.ko` (GPL-2.0-only) and `beringia_xnu.ko` (APSL-2.0) are built **once** and stay loaded while any
  number of instances (`0..BERINGIA_MAX_INSTANCES-1`, default cap 64) are created, run, and destroyed dynamically.
- The `BERINGIA_INSTANCE` compile-time macro, `BH_RENAME` / `bhN_*` symbol table, `i[1-9]/` Kbuild subdirectories,
  `beringia_host1.ko`, and `beringia_xnu1.ko` are **removed**.
- `host.h` (`BH_VERSION = 2`) passes an opaque `struct bh_instance *inst` handle to every per-instance host call.
  `beringia_host.ko` owns a single `world_asm.S`, a single NMI handler, a global physical memory pool, and a global
  `bh_cpu_owner[NR_CPUS]` ownership table for O(1) CPU-to-instance routing.
- To preserve the GPL / APSL license boundary, `beringia_host.ko` owns `/dev/beringia-ctl` and the sysfs class;
  `beringia_xnu.ko` registers a plain C callback table (`struct bh_loader_ops`) via `bh_loader_register()`.

### 2. Uniform per-instance device directory layout (Option B)

| Resource | Path / Name |
|---|---|
| Global control device | `/dev/beringia-ctl` |
| Instance device nodes | `/dev/beringia/<N>/{fb,input,chan,gpu,fs,audio}` |
| Instance sysfs | `/sys/class/beringia/inst<N>/{state,cpus,mem,geometry,stats,dump,shutdown,device_event}` |
| Instance network interface | `beringia<N>` (`192.168.(77+N).0/24` for `N <= 63`) |
| Instance kernel log prefix | `beringia<N>:` |
| Instance Linux runtime state | `/run/beringia/<N>/` |

All per-instance character devices and the `beringia<N>` netdev are created dynamically on `BERINGIA_CTL_CREATE` and
torn down (with EOF hangup to readers/daemons) on `BERINGIA_CTL_DESTROY`.

### 3. Kernel-managed memory pool, exclusive CPUs, and XNU `NKPT` expansion

- `beringia_host.ko` claims the host's `carve=` (and optional `ram=` CMA) ranges once at load time into a central
  interval pool.
- Each `BERINGIA_CTL_CREATE` request specifies `ncpus` (and optional `first_linux_cpu`), `ram_mb` (optional: `0` takes
  all free pool memory for single-instance convenience), and `low_mb` (default 128 MiB, 2 MiB-aligned).
- The host pool allocates:
  1. One `< 4 GiB` 2 MiB-aligned kernel range (`low_mb`) for XNU's Mach-O, boot data, bootstrap page tables, and
     framebuffer;
  2. Remaining RAM from free non-adjacent low/high intervals (never adjacent to the same instance's kernel range, so
     XNU does not merge EFI descriptors across separate mappings);
  3. `ncpus` exclusive Linux CPUs (excluding CPU 0), claimed atomically in `bh_cpu_owner[NR_CPUS]`.
- A hosted XNU patch (`patches/xnu/hosted/`) increases `NKPT` from `500` (`1000 MiB`) to `2048` (`4096 MiB`) under
  `beringia_hosted()`, allowing multiple 128–256 MiB kernel ranges anywhere below 4 GiB.

### 4. Control interface (`native/include/beringia/ctl.h`, MIT)

Fixed-size, pointer-free ioctl structs shared with Rust via `cargo xtask bindings` (`crates/abi`):
- `BERINGIA_CTL_INFO`: query host pool capacity, free low/high RAM, online/free CPUs, active instance count.
- `BERINGIA_CTL_CREATE`: allocate resources, load XNU via registered loader ops, publish devices, and start CPU 0.
- `BERINGIA_CTL_STATUS` / `BERINGIA_CTL_LIST`: inspect one or all live instances.
- `BERINGIA_CTL_SHUTDOWN` (`0`: orderly, `1`: escalate), `BERINGIA_CTL_DUMP`, `BERINGIA_CTL_DEVICE_EVENT`.
- `BERINGIA_CTL_DESTROY`: stop CPUs, hang up devices, unpublish framebuffer, close disk, and return RAM + CPUs to pool.
- `BERINGIA_CTL_SELFTEST`: run single- or multi-instance world-switch self-test on demand.

## Consequences

- `scripts/ci/modules.sh` builds one host and one loader module instead of two pairs.
- `beringia start` / `stop` / `boot` / `ps` / `desktop` / `exec` / `net` operate uniformly on instance `0..63`.
- A crash in Linux still affects all hosted instances on the same host kernel, as before.
- Running N full macOS 26 desktops simultaneously still requires ~6–8 GiB RAM and 2–4 exclusive CPUs per desktop on
  the host machine.
