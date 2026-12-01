# loader/ — beringia_xnu.ko (APSL-2.0)

Loads XNU and runs it on the host through `beringia_host.ko`'s interface (`host/include/beringia/host.h`).

| File | What |
|---|---|
| `main.c` | Module init/exit and parameters (`kernel=`, `boot_args=`, `disk=`, `ramdisk=`, `fb=`, `osk=`, `linux_cpu=`, `ncpus=`; at run time `dump`, `shutdown`, `state`), the run's lifecycle |
| `macho.c` | Mach-O and prelinked-kernel parsing, segment placement at `PA = VA - KERNEL_BASE + slide`, local relocations |
| `boot.c` | `boot_args` v2, the EFI memory map, the flattened device tree (platform UUID, `/display`), boot page tables for `vstart` |
| `hostcalls.c` | Dispatch of `enum beringia_call` (`xnu/include/beringia/abi.h`) to host services: console, timers, idle, IPIs, starting CPUs, wall clock, random, the disk, input, network; the debug knobs `debug_halt_spin`, `debug_halt_drop`, `debug_halt_calls` and `debug_halt_block` (docs/debugging.md) |
| `loader.h`, `xnu_boot.h` | Internal declarations; the XNU boot structures the loader builds |
