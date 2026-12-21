# native/linux/loader/ — beringia_xnu.ko (APSL-2.0)

Loads XNU and runs hosted instances on `beringia_host.ko` through `native/linux/host/include/beringia/host.h`.

| File | What |
|---|---|
| `main.c` | Resident loader registration (`bh_loader_register`), per-instance `struct ldr` (`vzalloc`) lifecycle (`ldr_start`, `ldr_stop`, `ldr_shutdown`, `ldr_dump`, `ldr_status`) |
| `macho.c` | Mach-O and prelinked-kernel parsing, segment placement at `PA = VA - KERNEL_BASE + slide`, local relocations |
| `boot.c` | `boot_args` v2, the EFI memory map, the flattened device tree (per-instance platform UUID, `/display`), boot page tables for `vstart` |
| `hostcalls.c` | Dispatch of `enum beringia_call` (`native/include/beringia/abi.h`) to `struct bh_instance`-scoped host services: console, timers, idle, IPIs, starting CPUs, wall clock, random, disk, input, network, GPU rings, console channel, audio, filesystem; debug knobs (`debug_halt_*`, `debug_wedge`) |
| `loader.h`, `xnu_boot.h` | Per-instance `struct ldr` and XNU boot structures |

## Dynamic Multi-Instance (ADR 0019)

`make` builds a single resident `beringia_xnu.ko` that registers `struct bh_loader_ops` with `beringia_host.ko` at load
time. All mutable state lives inside each instance's `struct ldr` (attached via `bh_inst_set_priv(inst, l)`), so up to
64 XNU instances can boot, run, dump, shut down, and stop concurrently without loading extra kernel modules. Per-instance
controls live in `/sys/class/beringia/inst<N>/{state,cpus,mem,dump,shutdown,device_event}` and `/dev/beringia-ctl`.
See [docs/adr/0019-dynamic-multi-instance.md](../../../docs/adr/0019-dynamic-multi-instance.md).

## The kernel's ABI version

XNU writes the `BERINGIA_ABI_VERSION` of the header it was built with into `beringia_shared.kernel_abi` before its
first host call. The loader takes what each version brought from that number rather than from its own: `dump` needs
2 (`dump_filter`), `shutdown` needs 4 (STOP, ESTOP), and from 5 the first host call attaches `device_events` and CPU 0's
`BERINGIA_PENDING_DEVICE` to the host's device events (`bh_device_events_attach`, `native/linux/host/event.c`; detached on
instance stop). An older kernel's structure ends before that word, so it gets no events and its kexts poll.
`echo BIT > /sys/class/beringia/inst<N>/device_event` raises one by hand for tests.
