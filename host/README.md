# host/ — beringia_host.ko (GPL-2.0-only)

The only code that touches Linux internals.

| File | What |
|---|---|
| `main.c` | Module init/exit, parameters (`carve=`, `trace=`, `selftest=` and its options; `statecheck=` is in `world.c`) |
| `mem.c` | Carve-out claim and mapping, physical-address access for host services |
| `arch/x86_64/world_asm.S`, `world.c`, `world.h` | The world switch: enter, host call, forwarded interrupt, abort; capture and restore of Linux's CPU state, the state safety net |
| `cpu.c` | Pinned CPU threads, kicks, idle waits, one-shot timers |
| `fb.c` | `/dev/beringia-fb`: the hosted framebuffer for Linux readers (screenshots, the viewer) |
| `input.c` | `/dev/beringia-input`: a ring of keyboard and pointer records written by Linux, drained by `BeringiaInput` |
| `net.c` | `beringia0`: the Linux network device at the other end of `BeringiaNet` |
| `selftest.c`, `selftest_asm.S` | A minimal foreign world for testing the switch without XNU |
| `internal.h` | Declarations shared inside the module |
| `include/beringia/host.h` | The interface `beringia_xnu.ko` uses (MIT) |
