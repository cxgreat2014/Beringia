# native/linux/loader/ — beringia_xnu.ko (APSL-2.0)

Loads XNU and runs it on the host through `beringia_host.ko`'s interface (`native/linux/host/include/beringia/host.h`).

| File | What |
|---|---|
| `main.c` | Module init/exit and parameters (`kernel=`, `boot_args=`, `disk=`, `boot_uuid=`, `ramdisk=`, `fb=`, `osk=`, `linux_cpu=`, `ncpus=`; at run time `dump`, `shutdown`, `state`, `device_event`), the run's lifecycle |
| `macho.c` | Mach-O and prelinked-kernel parsing, segment placement at `PA = VA - KERNEL_BASE + slide`, local relocations |
| `boot.c` | `boot_args` v2, the EFI memory map, the flattened device tree (platform UUID, `/display`), boot page tables for `vstart` |
| `hostcalls.c` | Dispatch of `enum beringia_call` (`native/include/beringia/abi.h`) to host services: console, timers, idle, IPIs, starting CPUs, wall clock, random, the disk, input, network, the remote Metal devices' rings (calls 39-41, `native/linux/host/gpu.c`; the device events once the kernel has ABI 5); the debug knobs `debug_halt_spin`, `debug_halt_drop`, `debug_halt_calls` and `debug_halt_block` (docs/debugging.md) |
| `loader.h`, `xnu_boot.h` | Internal declarations; the XNU boot structures the loader builds |

## Instances

`make` builds `beringia_xnu.ko` (instance 0) and `beringia_xnu1.ko` (instance 1) from these sources, each linked
against its own instance's host module (`../host/Module.symvers` has both: instance 1's loader needs `bh1_*`, which
only `beringia_host1.ko` exports). Nothing else in the loader knows the instance: its state, its host calls and its
run-time parameters (`/sys/module/beringia_xnu1/parameters/`) are its own. See docs/adr/0009-two-instances.md.

## The kernel's ABI version

XNU writes the `BERINGIA_ABI_VERSION` of the header it was built with into `beringia_shared.kernel_abi` before its
first host call. The loader takes what each version brought from that number rather than from its own: `dump` needs
2 (`dump_filter`), `shutdown` needs 4 (STOP, ESTOP), and from 5 the first host call attaches `device_events` and CPU 0's
`BERINGIA_PENDING_DEVICE` to the host's device events (`bh_device_events_attach`, `native/linux/host/event.c`; detached at unload).
An older kernel's structure ends before that word, so it gets no events and its kexts poll. `echo BIT >
/sys/module/beringia_xnu/parameters/device_event` raises one by hand for tests (`-ENXIO` before the attachment).
