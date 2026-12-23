<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Architecture

This document describes how Beringia hosts an x86_64 XNU kernel inside a running x86_64 Linux kernel. It is the
reference for the code; decisions with alternatives worth recording are in [adr/](adr/).

## 1. Goals and non-goals

Goals:

- macOS 26 (x86_64) userspace runs **natively** on the host's CPUs: no hypervisor, no binary translation, no
  instruction emulation. A macOS process and a Linux process can run on the same core one after the other.
- The XNU that runs is built from Apple's published source (`xnu-12377.121.6`, the macOS 26.5.1 kernel; [ADR 0016](adr/0016-macos-26-5-1.md)) with a
  **small, reviewable** set of patches. XNU's native x86_64 machine layer (traps, syscalls, pmap, context switch)
  is used as-is wherever possible.
- Linux stays in charge of the machine: it owns interrupts, timers, devices and scheduling, and it survives a crash
  of the hosted kernel.
- First host: **WSL2** (Linux 6.18 under Hyper-V) on an Intel x86_64 PC. Bare-metal x86_64 Linux should work the
  same way.

Non-goals (for now): running on AMD-specific paths, sharing GPUs, Secure Boot / signed modules, macOS releases other
than 26.x x86_64.

## 2. Components

```
            ┌──────────────── XNU world ─────────────────┐
            │ macOS userspace (ring 3, XNU's user pmaps)  │
            │ XNU kernel (ring 0): native x86_64 layer +  │
            │   patches/xnu/hosted (BERINGIA machine glue)│
            │ native/macos/kexts/: Disk, SMC, Framebuffer, Input, Net  │
            └───────────────┬─────────────────────────────┘
                            │ beringia ABI: host calls, forwarded interrupts
            ┌───────────────┴─────────────────────────────┐
            │ beringia_xnu.ko (native/linux/loader/, APSL-2.0)         │
            │   Mach-O / KC loading, relocation, boot     │
            │   args, device tree, host-call dispatch     │
            └───────────────┬─────────────────────────────┘
                            │ host interface (native/linux/host/include/beringia/host.h)
            ┌───────────────┴─────────────────────────────┐
            │ beringia_host.ko (native/linux/host/, GPL-2.0-only)      │
            │   carve-out RAM, world switch, interrupt    │
            │   forwarding, CPU threads, timers, files    │
            └───────────────┬─────────────────────────────┘
                            │ Linux internals
                     Linux kernel (x86_64)
```

The two modules exist because of licensing, as in xnulinux: code that is derived from or links against XNU is APSL;
code that uses Linux internals is GPL. They meet only at `host.h`, a small, versioned C interface of plain integer
types and opaque handles.

End-to-end user-space and device data paths across Windows, WSL2 Linux, and hosted macOS:

```mermaid
flowchart LR
    subgraph WIN["Windows Host (C:\\Program Files\\Beringia\\; ADR 0020)"]
        CLI["beringia.exe\nCLI + wsl/watchdog + -- <cmd>\n(crates/cli)"]
        UI["beringia-ui.exe\nControl Panel GUI\n(crates/app)"]
        WND["beringia-ui.exe --window\nDisplay + Input + WASAPI\n(crates/windows in-binary)"]
        WGD["beringiad.exe\nWatchdog Daemon\n(crates/winhost)"]
    end

    subgraph WSL["WSL2 Linux"]
        RLY["beringia-relay\nVAIL v2 shared section\n(crates/relay)"]
        GPUD["beringia-gpud\nMesa dzn / D3D12\n(crates/gpud)"]
        DAEM["beringia-audiod / fsd / cli\n(crates/audiod, fsd, cli)"]
        HOST["beringia_host.ko\nGPL-2.0-only\n(native/linux/host)"]
        LDR["beringia_xnu.ko\nAPSL-2.0\n(native/linux/loader)"]
    end

    subgraph MAC["Hosted macOS (x86_64 XNU)"]
        KEXT["XNU + Paravirtual Kexts\nAPSL-2.0\n(patches/xnu, native/macos/kexts)"]
        MTL["XnuCpuMetal.bundle\n(crates/metal-plugin, m2v-bridge)"]
        GST["Guest Daemons\n(crates/guest-*, displays-agent)"]
    end

    CLI -->|CLI / exec| DAEM
    UI -->|CLI / status| DAEM
    WND <-->|VAIL v2 + Input| RLY
    WND <-->|AF_VSOCK audio| DAEM
    RLY <-->|viewer-link v2| GPUD
    GPUD <-->|/dev/beringia/N/gpu| HOST
    DAEM <-->|/dev/beringia-{audio,fs,chan,input}| HOST
    HOST <-->|host.h MIT| LDR
    LDR <-->|abi.h MIT hostcalls| KEXT
    KEXT <-->|IOKit rings| MTL
    KEXT <-->|char devs & IOKit| GST
```

## 3. The two worlds

At any instant a CPU runs in exactly one **world**:

| State | Linux world | XNU world |
|---|---|---|
| CR3 | Linux's (`loaded_mm`) | XNU's (`IdlePML4` or a user pmap) |
| GDTR / TR | Linux per-CPU GDT, Linux TSS | XNU's GDT and TSS (`cpu_desc_load`) |
| IDTR | Linux IDT | XNU IDT (`idt64.s`, via the double map) |
| CS / SS | `__KERNEL_CS` (0x10) / `__KERNEL_DS` | `KERNEL64_CS` (0x08) / `KERNEL64_SS` |
| GS_BASE / KERNEL_GS_BASE / FS_BASE | Linux per-CPU / user | XNU `cpu_data` / user TSD |
| LSTAR / STAR / SFMASK / CSTAR, the SYSENTER MSRs | Linux's syscall entry whenever the CPU is in user mode (switched lazily, below) | XNU's (`hi64_syscall`) |
| TSC_AUX | Linux's CPU number, as the syscall MSRs | the host's: a magic and the hosted CPU's index, read with `rdpid` by the host-call trampoline |
| IA32_PAT | Linux's | Linux's (XNU does not reprogram it) |
| XCR0, FPU/XSAVE state | Linux's | XNU's (saved/restored with XSAVE) |
| CR0 / CR4 | Linux's | CR0: XNU's (switched). CR4: Linux's less UMIP (macOS reads the IDT in user mode); XNU must not change it, and the switch puts Linux's back if it did |
| S_CET / PL0_SSP | Linux's | 0 (XNU has no CET support) |

The selector clash alone (XNU's `KERNEL64_CS` 0x08 is a 32-bit code segment in Linux's GDT; XNU's `USER64_CS` 0x2b is
Linux's `__USER_DS`) rules out running XNU on Linux's descriptor tables. A full switch is the price of running XNU's
native trap and syscall code unchanged.

**What a round trip costs.** About 1.4 us out and back (the self-test's yield, in a Hyper-V guest), because it executes
no instruction a hypervisor intercepts: each of those costs 0.3 us or more, and a busy hosted CPU makes thousands of
host calls a second ([the measurement](research/2026-12-09-boot-speed.md); `tools/perf/hvcost.sh` prints the price
list of the machine at hand). Three rules follow, all in `native/linux/host/arch/x86_64/world_asm.S` and `world.c`:

- The syscall MSRs and TSC_AUX are **switched lazily**, as KVM switches a guest's. Linux needs its own only in user
  mode. XNU's stay loaded while a hosted CPU's thread is in Linux for a host call, and a user return notifier puts
  Linux's back before anything returns to user mode on that Linux CPU (a task that ran there while the thread slept);
  the thread loads XNU's again before its next entry. On a CPU where nothing else runs, neither happens. A hosted CPU
  therefore needs a Linux CPU of its own: a second one on the same Linux CPU is refused.
- XCR0 is written only when the two worlds' differ; the TR is loaded from a writable copy of its descriptor instead of
  clearing the busy bit in a read-only GDT with CR0.WP off; CR4.UMIP, which must be clear for macOS, is cleared once
  and returns with the lazy MSRs.
- The state safety net (section 5) compares at every exit only what costs nothing to read, and its MSRs at most once a
  millisecond.

**Transitions** happen in exactly three places, all in `native/linux/host/` assembly:

1. **Entry** — a hosted CPU's kernel thread enters XNU (`vstart` for the boot CPU, the AP entry for others) and does
   not return; the thread *is* that XNU CPU from then on.
2. **Host call** — XNU calls `beringia_hook(call, arg)`. The trampoline saves XNU's state, loads Linux's, switches to
   the CPU thread's own Linux stack, runs the call with interrupts and preemption off (a service that waits, such as
   the idle wait, turns them on while it sleeps), and switches back. The switch runs on the host's own transition GDT
   and IDTs, where an NMI at any instruction is held and handed to Linux afterwards ([debugging.md](debugging.md),
   "NMIs in a host call").
3. **Forwarded interrupt** — a hardware interrupt that arrives in the XNU world enters XNU's IDT;
   XNU's (patched) `interrupt()` immediately makes a host call that switches to the Linux world and re-delivers the
   vector there with `int $vector`, so Linux's own handler runs and sends the EOI. Back in the XNU world, XNU delivers
   whatever the host marked pending for it (its timer, IPIs from other XNU CPUs), in a real interrupt context, and its
   normal return path handles ASTs and preemption.

Every Linux→XNU transition re-captures the Linux state at that moment (Linux may have changed CR3 or the FPU owner
while it ran), so nothing is assumed stable across a host call.

## 4. Memory

### 4.1 Physical memory

XNU's RAM is **real physical memory that Linux never uses**: ranges reserved on the kernel command line with
`memmap=SIZE$BASE` (see [setup/wsl2.md](setup/wsl2.md)). `beringia_host.ko` verifies that a range is absent from
Linux's System RAM, maps it write-back for host-side access, and hands it to the loader. XNU's pmap manages it with its
own physical addresses: the page tables it builds are walked by the MMU as they are.

Native x86_64 XNU assumes its kernel image sits at `physical = virtual - KERNEL_BASE` in the low 4 GiB (booter KASLR
slides both by the same amount). The loader keeps that invariant: it places the kernel at physical `0x200000 + S` and
virtual `0xffffff8000200000 + S` with the slide `S` = the low carve-out's base, applies the kernel's local
relocations, and reports `kslide = S` in the boot arguments. The low carve-out must therefore be below 4 GiB and its
kernel + early allocations below 1000 MiB: XNU's bootstrap `KPTphys` (`NKPT` = 500 page tables) maps physical memory
from 0 up to the end of those allocations with 4 KiB pages. Further carve-outs can be anywhere.

More RAM can come from Linux for the length of a run (ADR 0007, `beringia_host.ko ram=SIZE`): physically contiguous
pieces above 4 GiB from the default CMA area (`cma=` on the Linux command line), or else from `alloc_contig_pages()`.
They are zeroed before XNU sees them, and given back to Linux when the host module unloads. The kernel's range is
always a carve-out.

The EFI memory map given to XNU lists every range as conventional memory, in ascending order; everything else is
absent.

### 4.2 Virtual address space

x86_64 has one kernel half shared by both kernels. Linux randomizes its regions (direct map, vmalloc, vmemmap) within
PML4 slots 273–507 and uses 508 (cpu_entry_area), 510 (espfix) and 511 (kernel image, modules, fixmap at PDPT
entries 510–511). XNU uses slot 511 (kernel, PDPT entries 0–509), 510 (kext "basement"), the physmap slots just below
510 and a double-map slot.

- **Slot 511 is shared at PDPT granularity.** XNU's `IdlePDPT` carries Linux's PDPT entries 510 and 511, so module
  code (the trampolines) and module data (the per-CPU world structures) are mapped in every XNU address space. XNU's
  kernel VA ceiling is lowered below `0xffffffff80000000` so it never allocates there.
- **Slot 510** means the XNU kext basement in XNU's page tables and Linux's espfix in Linux's. The two are never live
  in the same world. XNU's mappings there are made non-global so they cannot survive a switch in the TLB.
- **Physmap / double map** slots are chosen at boot from slots Linux does not use, and passed to XNU.
- **Linux's view of XNU memory** is through physical addresses only (the carve-out mapping). Host calls exchange
  physical addresses, like DMA from a device: no XNU virtual address needs to be valid in Linux's page tables.
- **PCID**: XNU runs with its PCID support disabled (PCID 0 only, full flush on its CR3 writes); Linux's PCIDs are
  never used by XNU's translations.

## 5. Time, interrupts, idle and scheduling

- **Clock**: XNU's timebase is the TSC (shared, invariant under Hyper-V). Its frequency comes from the host (`tsc_khz`)
  because CPUID leaves 0x15/0x16 are not reliable in a VM.
- **Timer**: XNU never touches the LAPIC. Its deadline (`rtclock` / `setPop`) is a host call that arms a pinned
  high-resolution timer on the CPU's Linux side. The hrtimer's interrupt is forwarded like any other; afterwards XNU
  runs `rtclock_intr` if its deadline has passed.
- **Idle**: `machine_idle` calls the host, which sleeps the CPU thread until XNU's next deadline or an IPI kick. Linux
  runs other work on that CPU meanwhile.
- **Fairness**: while XNU is busy, Linux's tick still interrupts it (when XNU has interrupts enabled). After forwarding,
  if Linux wants to reschedule and the interrupted XNU context is preemptible, the host yields the CPU thread (an RCU
  quiescent state, other Linux tasks run).
- **IPIs between XNU CPUs**: the sender sets the target's pending word and asks the host to kick the target's Linux
  CPU (wake its idle wait or send a reschedule IPI, which is forwarded and followed by XNU's `cpu_signal_handler`).
- **Device events (ABI 5)**: the way the host wakes a hosted kext. The host ORs a bit into
  `beringia_shared.device_events`, sets `BERINGIA_PENDING_DEVICE` in CPU 0's pending word and kicks that CPU;
  `interrupt()` (and the idle path) takes the word with an atomic exchange and calls the handler registered for each
  bit (`beringia_device_event_register`, which kexts reach through the platform expert's `callPlatformFunction`).
  Handlers run in interrupt context and only wake a thread. Bit 0 is the remote Metal device's rings (ADR 0008), bit 1
  the console channel. The loader attaches the word and the pending bit to the host's `bh_device_event`
  (`native/linux/host/event.c`) at XNU's first host call, when `kernel_abi` is at least 5. BeringiaInput and BeringiaNet still poll.
- **NMI / #MC** are meant to be forwarded to Linux (XNU's own NMI-based facilities, panic NMIs, are then
  unavailable). An NMI in the foreign world enters XNU's NMI handler, whose hosted path (hosted 0068) forwards it as
  vector 2 like any other vector; the host uses that to recall a CPU that does not stop (section 6). One that lands in
  a host call's switch is held there and handed to Linux. A #MC still enters XNU's own handler.
- **Every forwarded vector reaches Linux**, also when the host call then ends the run: until Linux's handler sends
  the EOI, the vector stays in service and that Linux CPU takes no interrupt of its priority class or below, and
  what the handler would have done is not done (the timer's handler programs the next timer interrupt). When a CPU
  leaves the foreign world for good, the host hands anything still in service to Linux's handler and logs it.
- **State XNU must leave alone.** CR4, CR8, DR7, IA32_PAT, EFER, IA32_APIC_BASE, DEBUGCTL, MTRRs, MISC_ENABLE and
  the PMU are not switched. XNU's code paths that program them (LAPIC init, PAT/MTRR, MCA, CPU errata workarounds,
  monotonic) are disabled when hosted, and the host checks after foreign-world exits that they are
  unchanged (`statecheck`: CR4, CR8 and DR7 at every exit, the MSRs at most once in `statecheck_us`, 1 ms, and when
  the CPU's run ends): differences are restored and logged; a changed IA32_APIC_BASE ends the run, because
  a local APIC that was disabled has lost its configuration and the CPU no longer takes interrupts.

## 6. CPUs

Each hosted XNU CPU is a kernel thread bound to one Linux CPU: hosted CPU *i* runs on Linux CPU `linux_cpu + i`
(`beringia_xnu.ko linux_cpu=N ncpus=M`; `beringia boot` takes `BERINGIA_LINUX_CPU` and `BERINGIA_NCPUS`). The boot CPU
enters `vstart`. The platform expert registers every CPU with XNU the way AppleACPICPU does on a Mac, then announces
the count (`ml_set_max_cpus`) and starts them; starting a secondary CPU goes through `i386_start_cpu`, which asks the
host (`BERINGIA_CALL_CPU_START`) to run a thread for it, and that thread enters `vstart` in long mode on XNU's slave
path (kernel CR3, `mp_slave_stack`). The order matters: the count unblocks `vm_commpage_init`, and the commpage
records the CPU counts registration built up (libmalloc sizes its per-CPU magazines from them).

- **AP threads are prepared, not created at start.** XNU's `start_cpu` polls `cpu_running` for 10 s
  (`mp_wait_for_cpu_up`, 1000 × 100 µs) and reboots if the AP does not come up — a hardware timeout. The host used to
  call `kthread_create` inside that window (`BERINGIA_CALL_CPU_START`); on a busy host, kthreadd/scheduler delay could
  push the AP thread's first instruction past 10 s (observed: CPU3's thread entered right after `Failed to start CPU
  03`, 33 serial lines late). `beringia_host.ko` now takes the same `linux_cpu=`/`ncpus=` (beringia boot passes them) and
  creates and binds every AP thread at module load (`bh_cpu_prepare`), not running; `CPU_START` only fills the start
  state and wakes it. The thread logs wake-to-run latency: 6–22 µs on the same loaded host. A prepared thread that is
  never started is woken with `stop` by `bh_cpu_stop_all`, so it leaves at its entry.

- **Topology.** The APIC ids are the CPU numbers, 0..M-1. CPUID describes the host's package, and under Hyper-V
  `MSR_CORE_THREAD_COUNT` reads 0, so the hosted kernel overrides both: one package of M single-thread cores sharing
  the last-level cache.
- **IPIs.** The LAPIC is a RAM page, so its ICR reaches nobody. `lapic_send_ipi` sets `BERINGIA_PENDING_IPI` in the
  target's pending word and makes `BERINGIA_CALL_IPI`; the host wakes the target from its idle wait or, if it is
  running, interrupts its Linux CPU (`smp_call_function_single_async`), and the target runs `cpu_signal_handler` from
  its interrupt path.
- **Linux's view.** A CPU busy in the foreign world takes Linux's tick through `FORWARD_IRQ`; the host runs Linux's
  handler with preemption enabled (so RCU sees quiescent states) and yields when Linux wants the CPU, like any
  CPU-bound kernel thread. A CPU must not stay in the foreign world with interrupts off for long: the WSL kernel panics
  on an RCU stall or soft lockup. CPUs parked by another CPU's panic (`mp_kdp_wait`) therefore call the host while they
  wait, and every host call ends the CPU once the run is over.
- **The stop.** `bh_cpu_stop_all` asks every CPU to stop and kicks it, also one started meanwhile; every host call
  after that ends the CPU's run. One that stays in the foreign world without a host call for `recall_secs` (default
  5 s; its host-call count is taken in the foreign world before any switch) is sent an NMI, up to three. XNU
  forwards it (above), and the loader, claiming the host's NMI (`bh_cpu_claim_recall_nmi`), ends the run on that CPU.
  No NMI goes to a CPU that still makes host calls or is in Linux: it leaves at its next host call anyway. If that
  fails too, the stop waits as before.
- **Not done.** A CPU stuck with interrupts off while the run goes on cannot be sampled (the NMI is only sent at the
  stop); the thread dump refuses to run with more than one CPU (see [current-issues.md](current-issues.md)).

## 7. Platform and devices

x86 XNU normally gets its platform expert, interrupt controller and timers from `AppleACPIPlatform`. Beringia
replaces that whole layer with its own code (the platform expert in `patches/xnu/hosted/`, the device drivers in `native/macos/kexts/`):

- `BeringiaPlatform` — an `IOPlatformExpert` for the hosted machine (no ACPI, no SMC), linked into the kernel by the
  hosted patches. It registers and starts the CPUs (section 6), and publishes the RTC and NVRAM services and the
  platform UUID.
- `BeringiaCPU` — one `IOCPU` per hosted CPU, made by `BeringiaPlatform` (in the kernel, not a kext): the `cpu_id`
  XNU's per-CPU platform hooks expect (`PE_cpu_machine_init` panics without one). It only keeps its state; starting
  and signalling CPUs is the machine layer's work through the host.
- `BeringiaDisk` — `disk0`, a paravirtual block device backed by a host file (the macOS 26 system disk image; host calls
  `BLOCK_RW`/`BLOCK_INFO`).
- `BeringiaSMC` — a minimal `AppleSMC` stand-in that gives DSMOS (`Dont Steal Mac OS X.kext`) its key.
- `BeringiaFramebuffer` — the display. The loader reserves a framebuffer (`fb=`, default 1280x800) and describes it in
  the device tree as `/display`; Linux reads it as `/dev/beringia/<N>/fb`. CoreDisplay drives a framebuffer in one of two
  ways: through a display pipe, which needs a PCI GPU with an `IOAccelerator` and a Metal device, or by mapping its
  VRAM, which it does for a framebuffer whose class is not one of the vendor drivers'. With `beringia_pci=1` the kext
  puts the framebuffer under a virtual PCI GPU (`BeringiaPCI`, 106b:0be1, with an AGDC service, `BeringiaGPUControl`),
  so AppleGPUWrangler accepts it; with `beringia_accel=0` WindowServer composites into the VRAM (the configuration in
  use); with `beringia_accel=1` the kext adds an accelerator with a display pipe (`BeringiaAccelerator`), kept for a
  hardware Metal device later.
- `BeringiaMetalAccelerator` (`beringia_metal=1`) — names the Metal plugin (`MetalPluginName`) so Metal finds a device:
  the CPU Metal plugin from `gpu/cpu-metal` (xnulinux's: Metal → metal2vulkan → Vulkan → Mesa lavapipe, whose shaders
  llvmpipe compiles at run time), installed in the image as `/Library/GPUBundles/XnuCpuMetal.bundle`. Applications
  get Metal this way; WindowServer stays on the VRAM path, because its sandbox forbids the JIT and one CPU is too slow
  for it.
- `BeringiaInput` — an `IOHIDDevice` with a keyboard and an absolute pointer (the shape of QEMU's tablet), so Apple's
  HID drivers and the HID system treat it as real hardware. Linux writes records into `/dev/beringia/<N>/input`; the kext
  takes them with `BERINGIA_CALL_INPUT_READ` and turns them into reports.
- `BeringiaNet` — `en0`, an `IOEthernetController` (adapted from xnulinux). Frames macOS sends go to the Linux network
  device `beringia0` (`BERINGIA_CALL_NET_SEND`); frames Linux sends on it are queued until the kext takes them
  (`BERINGIA_CALL_NET_RECV`). On the Linux side `beringia net` gives `beringia0` an address, DHCP and DNS
  (dnsmasq) and NAT.
- `BeringiaFS` — the file system `beringiafs`: Windows folders as `/Volumes/NAME`. Every vnode operation is a FUSE
  request on a ring in XNU's RAM (`BERINGIA_CALL_FS_OPEN`), which `native/linux/host/fs.c` gives Linux's `beringia-fsd` (`crates/fsd`)
  as a byte stream; the server carries it out on drvfs, confined to the folder (ADR 0010).
- `BeringiaChannel` — the console channel: `/dev/beringia-chan` in macOS, a byte stream with Linux's
  `/dev/beringia/<N>/chan` (`native/linux/host/chan.c`) through `BERINGIA_CALL_CHAN_WRITE`/`_CHAN_READ`, polled like `BeringiaNet`.
  `beringia-chand` holds it and runs what `beringia exec` and `console` ask for, without the network.
- `BeringiaAudio` — the sound card's driver end. The card itself is a plug-in in user space,
  `/Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver` (`crates/guest-audio`, an AudioServerPlugIn), which coreaudiod loads
  once the kext has registered its service: one output device, "Beringia Audio", 48 000 Hz, two 32-bit floats a frame.
  It hands the mixed sound to the kext's user client a page at a time, and the kext passes it to Linux with
  `BERINGIA_CALL_AUDIO_WRITE`; the host never makes macOS wait for it (a reader that is behind loses the piece).
  Linux's `/dev/beringia/<N>/audio` (`native/linux/host/audio.c`) gives it to `beringia-audiod` (`crates/audiod`), which sends it over an
  AF_VSOCK socket to the desktop's window on Windows (`beringia-windows.exe`, `crates/windows/src/sound`, WASAPI), so
  to the Windows machine's speakers (audiod can still play on WSLg's PulseAudio, whose RDP path crackles; the entries
  do not). No microphone yet.

Apple's own kexts (corecrypto, AMFI, Sandbox, APFS, IOStorageFamily, IOGraphics, HID, IONetworkingFamily, ...) come
from the user's Kernel Debug Kit for 25F80 and are linked with Beringia's kernel and kexts into a legacy prelinked
kernel by `tools/kc/` (`beringia kc full`, the list in `scripts/kc/full-system.kexts`).

## 8. Boot sequence

1. Linux boots with the carve-outs reserved (`memmap=`).
2. `insmod beringia_host.ko carve=...` — claims the carve-outs, sets up per-CPU world areas.
3. `insmod beringia_xnu.ko kernel=... boot_args=... disk=...` — loads and relocates the kernel (the prelinked kernel
   with its kexts), builds `boot_args`, the EFI memory map, the device tree and the boot page tables, then starts CPU 0's
   thread, which enters `vstart` in the XNU world.
4. XNU boots natively: `vstart` → `i386_init` → `kernel_bootstrap` → IOKit → `launchd`.
5. Stopping: XNU halts or panics → host call → every CPU thread leaves the XNU world through its abort path; the
   modules unload and the carve-outs are free again.

## 9. Failure containment

- A panic or failed assertion in XNU is a host call that ends the run cleanly.
- An exception XNU cannot handle ends in XNU's own panic path (it owns its IDT), not in a Linux oops.
- A world-switch bug, by contrast, can take Linux down; the world-switch code is small, written in assembly with
  explicit invariants, and covered by a self-test (`native/linux/host/` selftest mode) that runs it against a tiny test payload
  before any XNU code is executed.
- WSL2 recovery: `beringia.exe wsl restart --force` (`wsl --shutdown --force`, the console log rotated, WSL
  started again; see [debugging.md](debugging/wsl.md#restarting-wsl-and-the-console-log)).

## 10. Dynamic multi-instance

Multiple hosted kernels (up to 64, `BERINGIA_MAX_INSTANCES`) can run concurrently on a single resident pair of kernel
modules, `beringia_host.ko` and `beringia_xnu.ko` ([ADR 0019](adr/0019-dynamic-multi-instance.md), superseding
[ADR 0009](adr/0009-two-instances.md)).

- `beringia_host.ko` claims the host's physical RAM pool (`carve=` / `ram=`) and CPU pool once at load time and exposes
  `/dev/beringia-ctl`.
- `beringia_xnu.ko` registers its lifecycle callbacks (`bh_loader_register`) once and allocates a per-instance `struct ldr`
  for every running instance.
- `BERINGIA_CTL_CREATE` atomically allocates a disjoint low-RAM slab (< 4 GiB), optional high-RAM chunks (>= 4 GiB),
  disjoint Linux CPUs and world slots (encoded into `MSR_TSC_AUX` bits 23..16 while keeping `guest_cpu` in bits 15..0
  for XNU's `rdpid`), and creates uniform per-instance devices `/dev/beringia/<N>/{fb,input,chan,gpu,fs,audio}`,
  network interface `beringia<N>`, sysfs control node `/sys/class/beringia/inst<N>/`, and `beringia<N>:` kernel logs.
- Instances start and stop independently (`beringia -i N boot ...`, `beringia -i N stop --run`, `beringia ps`,
  `beringia host load|unload`); destroying one instance returns its CPUs and RAM chunks to the pool with adjacent-extent
  coalescing without disturbing any other running instance.
- XNU hosted patch `0079-expand-nkpt-for-multi-instance.patch` expands `NKPT` from 500 to 2048 so bootstrap page tables
  (`IdlePTD`, 4 GiB) cover low-RAM slabs placed above 1000 MiB.

## 11. Relation to xnulinux

[xnulinux](https://github.com/AFK-surf/xnulinux) runs arm64 XNU inside arm64 Linux. Beringia follows its overall
design (GPL host module + APSL XNU module, host calls, kernel threads as CPUs, paravirtual kexts) but not its
mechanisms, which are arm64-specific (banked TTBR0/TTBR1, VBAR swapping for EL0, PAC keys). The x86_64 equivalents are
described above; the reasons are in [adr/](adr/).
