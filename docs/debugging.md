<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Debugging Beringia

How to boot the hosted XNU, read its console and panics, symbolize a backtrace, and recover a wedged WSL VM.

## Booting

```sh
# build the modules as your normal user (NOT root: mixing root/user builds corrupts the objects):
make -C native/linux/host    KDIR=$LINUX_KDIR
make -C native/linux/loader  KDIR=$LINUX_KDIR
# boot as root (wsl -u root), watch the console for N seconds (default 10):
BERINGIA_NO_BUILD=1 bash beringia boot [N]
# end the run: save dmesg, unload, disarm the watchdog
bash beringia stop --run
```

`beringia boot` installs the unstripped kernel to `/lib/firmware/beringia/kernel`, creates a run directory (below), arms the
watchdog, loads `beringia_host.ko` with the carve-outs, then `beringia_xnu.ko`, and prints XNU's console. XNU keeps
running after the command returns. Settings (in `local.env` or the environment; see `crates/cli/src/run/boot.rs`):

| Variable | Effect |
|---|---|
| `BERINGIA_BOOT_ARGS` | XNU boot-args. Passed quoted (`boot_args="..."`), so the kernel does not split them at spaces. |
| `BERINGIA_KERNEL` | kernel/prelinked-kernel image to install and boot (default: the XNU build output). |
| `BERINGIA_RAMDISK` | optional HFS+/APFS image loaded as memdev `pmd0`, with `rd=md0` appended. |
| `BERINGIA_DISK` | optional raw host file exposed through BeringiaDisk as block unit 0. For the recovery container, add `rd=disk0` to `BERINGIA_BOOT_ARGS`. |
| `BERINGIA_GOLDEN` | with no `BERINGIA_DISK`: boot a fresh copy of this image, made by `beringia disk copy` (see "Experiments" below). Default `$BERINGIA_ASSETS/system.container.img`, set in `scripts/lib/env.sh` for every entry point; local.env may name another image; empty: no copy. |
| `BERINGIA_RUN_ID`, `BERINGIA_NOTE` | the run's id (default: the date and time) and a note for `meta.txt`; `beringia experiment` sets both. |
| `BERINGIA_OSK_FILE` | the DSMOS key from your own Mac, for BeringiaSMC ([setup/macos-assets.md](setup/macos-assets.md)); `meta.txt` records only whether one was supplied. |
| `BERINGIA_FB` | the boot framebuffer, `WIDTHxHEIGHT` at 32 bpp (default: the loader's, 1280x800; empty: none). See "The screen" below. |
| `BERINGIA_WIN_DIR` | e.g. `/mnt/c/Users/<you>/xnu-work`: per-run directories and the watchdog's marker live here. |
| `BERINGIA_WATCH_MINUTES` | how long the watchdog stays armed for the run (default 60). |
| `BERINGIA_FAILFAST` | default 1: `softlockup_panic`, `panic_on_rcu_stall` and an RCU stall timeout of `BERINGIA_STALL_SECS` (20). A wedged CPU then ends in a panic with backtraces on the console instead of a silent hang. |
| `BERINGIA_LINUX_CPU` | the Linux CPU that runs hosted CPU 0 (default 1). |

It also sets `kernel.panic_on_oops=0` (an oops in a module thread does not reset the VM) and the console log level to
7, so Beringia's `pr_info` lines reach the console and therefore the host-side console log. The values these settings
had before the first boot are saved in `/mnt/wsl/beringia/host-settings` (`/run/beringia/` outside WSL2: the machine's
state, shared by all distributions), and `beringia stop --run` puts them back (otherwise a later,
unrelated stall would still reset the whole VM); with two instances running, the last one to stop does. `beringia boot` builds the modules as the owner of the tree even when it
runs as root.

One XNU per instance at a time ([ADR 0009](adr/0009-two-instances.md): instance 1's paths below have a 1 added,
`/run/beringia1/`, `run1.lock`, `run1/armed`): `beringia boot` and `beringia stop --run` serialize on `/run/beringia/run.lock`
(`BERINGIA_LOCK_WAIT` seconds, default 600), and `beringia boot` refuses to start while the modules of an earlier run of
the instance are still loaded, or while another instance holds memory or CPUs the run needs. End that run with
`beringia stop --run` first; its evidence stays in its own run directory. From that check through both insmods, every `beringia boot`
(and `beringia selftest`), of either instance and in any distribution, takes its turn under `/mnt/wsl/beringia/boot.lock`.
The WSL distributions of one VM share its kernel and
its carve-outs but each has its own `/run`, so with `BERINGIA_WIN_DIR` a run also holds `$BERINGIA_WIN_DIR/run.lock`,
a directory on the Windows side, from `beringia boot` until `beringia stop --run`. Its `owner` file names the distribution, the run and
the VM's boot. A lock from an earlier boot of the VM is stale and taken over; `beringia stop --run` removes the lock when it ends
a loaded run, or when its own distribution took it. This works across distributions that use the same
`BERINGIA_WIN_DIR`.

`beringia stop --run` ends a run the way a power key would, not by pulling the plug: it writes `1` to the module parameter
`shutdown`, the kernel sends launchd SIGTERM (patch 0047), launchd shuts the system down — logd flushes its buffer,
the volumes are unmounted — and calls `reboot(2)`, which reaches `halt_all_cpus`; the module's `state` parameter then
reads `halted`. If that does not happen in `BERINGIA_SHUTDOWN_WAIT` seconds (default 60), `beringia stop --run` writes
`escalate`, and the kernel runs the BSD shutdown itself (`reboot_kernel`, `BERINGIA_ESTOP_WAIT`, default 30), before
it unloads the modules anyway. `BERINGIA_SHUTDOWN=0` unloads at once, for a run that is known to be wedged.

### Stopping a run

Unloading `beringia_xnu.ko` asks every hosted CPU that still runs to stop, also one that another CPU starts while the
stop goes on: every host call it makes from then on ends its run, and its thread logs `cpu N: left the foreign world
(-4096)`. A forwarded interrupt is handed to Linux first, also after XNU's halt, because the vector stays in service
in the local APIC until Linux's handler sends the EOI. When a CPU leaves the foreign world the host checks for that
too, and hands any vector still in service to Linux's handler, as forwarding would have, logging `cpu N: vector(s)
0x.. in service when it left the foreign world: handed to Linux's handler`. That is expected after a recall (below)
or the debug knob `debug_halt_drop`, and a bug otherwise. Run `20261201-061639` most likely lost an IPI vector that
way (the cause is inferred, the natural failure not reproduced), and that Linux CPU never took another interrupt. A
bare EOI is not enough: in run `20261201-111713` a lost timer interrupt left that CPU's next timer interrupt
unprogrammed, its RCU callbacks never ran, and `rmmod beringia_host` hung in `rcu_barrier`.

A CPU that is in the foreign world and has made no host call for `recall_secs` seconds after the stop
(`beringia_host.ko`, default 5, writable; 0 turns the recall off) is wedged there with interrupts off. The host sends
its Linux CPU an NMI, up to three, two seconds apart, then waits as before (a line every 10 s). In the foreign world
the NMI enters XNU's own NMI handler, whose hosted path forwards it as vector 2 like any other interrupt; the loader
claims the host's NMI (`bh_cpu_claim_recall_nmi`) and ends the run on that CPU instead of handing it to Linux:

```
beringia: xnu: debug: cpu 3 makes host calls in a loop with interrupts off (debug_halt_calls)
beringia: xnu: debug: cpu 1 spins in the foreign world with interrupts off (debug_halt_spin)
beringia: xnu: debug: cpu 3 leaves its host-call loop at the stop, after 24524 calls
beringia: cpu 3: left the foreign world (-4096)
beringia: cpu 1: in the foreign world and no host call for 5 s, 5100 ms after the stop: sending an NMI to Linux CPU 2
beringia: xnu: cpu 1 recalled by the host's NMI (it was at kernel 0xffffffffc062514e)
beringia: cpu 1: left the foreign world (-4096)
beringia: cpu 1: back after 1 NMI(s), 5100 ms after the stop
```

(run `20261201-134702`, with the debug knobs below; the address is the host's spin stub. CPU 3, which kept making
host calls, left at its first one after the stop and was sent no NMI.)

What the recall cannot do:

- It only reaches a CPU that makes no host calls. A CPU whose host-call count still moves, or that is in Linux, is
  never sent one: it leaves at its next host call anyway. (An NMI that lands in a host call after all is held there
  and handed to Linux: [NMIs in a host call](#nmis-in-a-host-call).)
- It does nothing for a CPU that XNU's NMI handler cannot get past: XNU already in its NMI handler (NMIs blocked), a
  CPU lost in the world switch's `bh_tidt_other`, a corrupt XNU stack or per-CPU area. The stop then waits as before.
- An NMI that finds the CPU in Linux after all (it just left the foreign world) is claimed by the host's NMI handler
  and logged with where it was (`cpu N: an NMI found Linux CPU M in Linux, at SYMBOL with interrupts on|off`).

Four debug knobs of `beringia_xnu.ko` reproduce the failures (all `-1`, off, by default; read at the halt, so they
can be written while the run goes). From the halt on, hosted CPU N:

- `debug_halt_spin=N` spins in the foreign world with interrupts off (on XNU's stack and tables, a host stub that
  never returns to XNU), which the run-time watch's first diagnostic NMI brings back (`wedge_secs` after the halt: the
  host call it brings ends the run, as every host call after the halt does), or else the stop's recall;
- `debug_halt_drop=N` drops the next interrupt it forwards, as host calls did before the fix, which the host's
  re-delivery repairs;
- `debug_halt_calls=N` keeps making host calls with interrupts off, as XNU spinning on console output would; it must
  leave at its first host call after the stop and get no NMI.
- `debug_halt_block=N` spends its next host call 15 s asleep in Linux, stop or not, as a slow block flush would; a
  CPU wedged in XNU meanwhile must still be recalled after 5 s (the stop samples every CPU each second, not only the
  one it waits for).

For example, with a run going:

```sh
echo 1 | sudo tee /sys/module/beringia_xnu/parameters/debug_halt_spin
echo 2 | sudo tee /sys/module/beringia_xnu/parameters/debug_halt_drop
echo 3 | sudo tee /sys/module/beringia_xnu/parameters/debug_halt_calls
sudo beringia stop --run
```

Without the watch's diagnostic NMIs (`wedge_nmis=0`) and the recall (`recall_secs=0`) `debug_halt_spin` wedges rmmod
and that Linux CPU for good.

With the run-time watch on (below), a CPU that `debug_halt_spin` keeps spinning, or that `debug_halt_block` keeps
asleep in its host call, for `wedge_secs` or more before the stop also gets the watch's lines: A and M, and its
diagnostic NMI, for the spin (which that NMI ends); B for the block. `sudo tests/host/halt-spin-check.sh N` checks the
spin's end without a stop: it halts the running XNU with `debug_halt_spin=N` and wants CPU N out of the foreign world
within `wedge_secs` + 5 s. Before the fix a diagnostic NMI went in and out of XNU, and a CPU spinning on a spin lock
after a real halt (run `20261213-200519`) stayed until Linux's RCU stall detector panicked WSL, 21 s after the halt,
before `beringia stop --run` came.

### The run-time wedge watch

The recall only looks once a stop has begun. A hosted CPU that wedges in XNU with interrupts off while the run goes on
is otherwise seen by nothing but the RCU stall, which only says that its Linux CPU took no tick (run
`20261206-145440`). So `beringia_host.ko` looks at every running hosted CPU once a second, from a timer pinned to
Linux CPU 0 (a timer on a hosted CPU's own Linux CPU would stop with it), and judges it as the recall judges a stopping
one: in the foreign world, with a host-call count that has not moved. A stop stops the watch first, so the watch and
the recall never act on a CPU at once.

| Parameter | Effect |
|---|---|
| `beringia_host.ko wedge_secs=3` | (default; writable) seconds in a row in the foreign world without a host call before a running CPU is reported; 0: no watch. |
| `beringia_host.ko wedge_nmis=3` | (default; writable) diagnostic NMIs sent to a reported CPU, one a second while it stays wedged, to learn where XNU is; 0: none. |
| `beringia_xnu.ko debug_wedge=N` | (debug; writable, default -1) from its next forwarded interrupt on (after Linux's handler has had it), hosted CPU N spins in the foreign world with interrupts off, as `debug_halt_spin` does, but while the run goes on. Once per load. |
| `beringia_host.ko debug_early_nmis=K`, `debug_early_nmis_cpu=N`, `debug_early_nmis_from=C` | (debug; writable; defaults 0, -1, 0) fault injection into the foreign kernel's early NMI path. Each CPU (or only CPU N) gets K NMIs, claimed as diagnostic NMIs (D lines), from its first host call seen off the host's boot IDT on (an XNU AP's first console line, CPU 0's first in `i386_init`), or from host call C on. Write N and C before K. Each NMI goes at a 250 µs sample that finds the CPU in the foreign world, once the one before it was claimed; one that lands in a host call is held there and claimed in Linux ([NMIs in a host call](#nmis-in-a-host-call)). It logs its first three NMIs and its last on each CPU, its first three never claimed, and a summary when the CPU's K are done: a line for each, from its hard-interrupt timer, made Linux CPU 0 print the whole console until a soft lockup (runs `20261207-122456`, `20261207-122552`). Its 2 ms expiry and the watch's one-tick expiry share the CPU's pending-diagnostic count, so each can drop the other's claim, and an NMI that arrives more than 2 ms after it was sent is then taken for Linux's own (run `20261207-173048`: six; debug only). |

The lines (`beringia: ` first):

| Line | Meaning |
|---|---|
| `cpu N: in the foreign world and no host call for S s while running (Linux CPU L)` (A) | N reached `wedge_secs`; once a stretch, counted. |
| `cpu M:   meanwhile in the foreign world` / `in Linux, in a host call`, `C host call(s) in the last second` (M) | right after an A, one for every other running CPU, the same second. C is the raw count: forwarded diagnostic NMIs included. |
| `cpu N: in Linux in one host call (nr X) for S s while running` (B) | N stayed in Linux in one host call that long, not idle in `bh_idle`; once a stretch, no NMI. |
| `cpu N: host calls again after S s in the foreign world without one` (R) | a reported CPU makes host calls of its own again. |
| `cpu N: no longer watched after S s in the foreign world without a host call` | a reported CPU stopped running while still wedged. |
| `cpu N: sent a diagnostic NMI to Linux CPU L (I of J)` (N) | one diagnostic NMI, under the recall's guard. |
| `cpu N: moved just before its diagnostic NMI: not sent` (N′) | the guard's re-check found a host call: none sent. |
| `cpu N: its diagnostic NMI was never claimed` (L) | the one sent at the last tick was claimed by no one: given up, so a later NMI of Linux's own is never taken for it. |
| `cpu N: still on the host's boot IDT: no diagnostic NMI` | held back, once a stretch (below). |
| `cpu N: an NMI found Linux CPU L in Linux, at SYMBOL with interrupts on\|off` | a diagnostic (or recall) NMI arrived just after N left the foreign world; the host's NMI handler took it. |
| `xnu: cpu N: diagnostic NMI: it was at kernel\|user ADDR` (D) | the loader claimed one (`bh_cpu_claim_diag_nmi`): where XNU was; XNU goes on. An `0xffffff80…` address is XNU's (`tools/debug/symbolize.py KERNEL --slide 0x20000000`), an `0xffffffffc…` one the host's (`/proc/kallsyms`). At most three a second per CPU (below). |
| `xnu: cpu N: Linux's NMI, forwarded (it was at kernel\|user ADDR)` (F) | an NMI that is neither the recall's nor a diagnostic one: Linux's own (a backtrace request after an RCU stall or a soft lockup), then handed to Linux. At most three a second per CPU. |
| `xnu: cpu N: M more diagnostic NMIs\|NMIs of Linux's forwarded in one second were not printed; the last, T ms ago, was at kernel\|user ADDR` | the rest of a second's D or F lines, printed at the next one after that second or at the stop: an NMI storm costs a few lines a second, not one an NMI, which, printed with interrupts off, made a Linux CPU print the console until a soft lockup (runs `20261207-122456`, `20261207-122552`, `20261207-123157`). |
| `cpu N: H NMI(s) held in its host calls' switches (...)` | at the CPU's end: NMIs that landed in a host call's switch and were handed to Linux ([NMIs in a host call](#nmis-in-a-host-call)). |
| `xnu: debug: cpu N spins in the foreign world with interrupts off while running (debug_wedge)` (W) | the knob took. |

The diagnostic NMIs go out after exactly the recall's test (`bh_cpu_send_nmi`): the CPU must still be in the foreign
world with the same host-call count, re-checked with interrupts off right before the NMI, so that the NMI finds the
wedge and not a CPU that has just moved on. A CPU that makes host calls with interrupts off (XNU printing,
`debug_halt_calls`) is never sent one. The count test has one difference: XNU forwards each NMI as a host call, so a
CPU counts as moved only when its count grew by more than the diagnostic NMIs its loader claimed. Linux's own NMIs
(fail-fast's backtrace request) have none of this test and can land anywhere: in XNU, where F lines say where they
found it, and in a host call, where they are held and handed to Linux ([NMIs in a host call](#nmis-in-a-host-call)).

What the diagnostic NMIs must not reach, and what holds them back:

- A CPU whose IDT at its last host call was the host's boot IDT (`bh_boot_idt`; an XNU CPU from its entry until its
  first host call). There an NMI is an exception (`BH_HC_TRAP`) that ends the CPU's run, so the watch sends none and
  logs `still on the host's boot IDT: no diagnostic NMI`.

XNU's NMI path itself must be valid wherever an NMI can land. Stock XNU's NMIs return only after the debugger
(`NMIInterruptHandler`, `osfmk/i386/mp.c:579-667`); a hosted CPU's always return. This is read from XNU's source (the
hosted tree, `xnu-12377.1.9` with the patches before hosted 0066; the line numbers are from before 0066):

- The NMI entry loads CR3 from the CPU's `cpu_shadowtask_cr3` (`osfmk/x86_64/idt64.s:472-476`), which starts at 0
  (`osfmk/i386/mp_desc.c:176`) and is written only at the first switch to a user map (`osfmk/i386/pmap.h:656`,
  `osfmk/i386/pcb.c:446`). XNU maps nothing global, so with CR3 = 0 the next fetch has no translation.
- The way back, `ks_64bit_return` (`idt64.s:719`), builds the `iretq` frame at the top of the CPU's exception stack
  (`:736`; the stack is set only at the CPU's first thread, `osfmk/i386/pcb_native.c:580`). Every return builds its
  frame there, and every entry from user mode puts its state there (the syscall entry, `:551`; the TSS's RSP0). An
  NMI in such a window, between `:736` and the `iretq` (`:808-809`) or in an entry before the state moves on,
  overwrites what the interrupted code keeps there. The interrupted return then goes to the NMI's own return point,
  an `iretq` that loops with interrupts off and no host call (a wedge), or to garbage.
- When the interrupted stack is neither the thread's kernel stack nor the interrupt stack (the exception stack in
  those windows, or a CPU's boot stacks), the state is saved at the top of the kernel stack (`CPU_KERNEL_STACK`,
  `idt64.s:481-498`): over live frames when the interrupted return was to kernel code, and at 0 before the CPU's first
  thread.
- The dispatch writes through the current thread (`L_set_act`, `idt64.s:1370-1373`), and `hndl_allintrs` and
  `return_to_iret` read it and its task. That thread is NULL on CPU 0 until `i386_init.c:1061` and a fake id (the CPU
  number, `mp_desc.c:660`) on an AP until `load_context` (`osfmk/kern/startup.c:1017`). `init_thread`, which CPU 0
  runs until `load_context`, never has a task: only created threads get one (`osfmk/kern/thread.c:357`, from
  `:1376`), and `init_thread` is filled from the template (`:389`).
- CPU 0's IST2, the NMI stack, is `low_eintstack` (`mp_desc.c:410`), the top of the stack CPU 0 runs on until its
  first thread.
- On `master_boot_idt64` vector 2 is `vstart_trap_handler`'s `hlt` (`locore.s:500-502`), and CPU 0 already prints
  there.

So an NMI (the watch's, the stop's recall, Linux's own backtrace request) could reset the VM before a CPU's first user
thread, and wedge or crash a CPU at any time later. Hosted patches 0066-0068 make the path valid from the moment a
CPU loads XNU's IDT (the instructions between that `lidt` and XNU's `ltr` run on the host's boot TSS, which has an NMI
stack, and a host call made there leaves the TR and XNU's TSS descriptor as it found them: [NMIs in a host
call](#nmis-in-a-host-call)):

- A hosted NMI takes a path of its own in `idt64_nmi` (0068). It stays on the CPU's NMI stack (IST2, 2 KB,
  doublemapped). Below the frame the CPU pushed there it saves the registers, GS and CR3, takes the kernel's GS and
  CR3, and calls `beringia_nmi`, which only forwards the NMI to the host. Then it restores all of it and `iretq`s from
  its copy of the frame. It writes nowhere else: no exception stack, no kernel or interrupt stack, no thread, task,
  CR0.TS or interrupt count. The pending timer and IPI work is left to the next interrupt: inside the NMI it would run
  on a CPU that may hold, with interrupts off, the locks it takes (`osfmk/kern/timer_call.c:74-75`,
  `osfmk/i386/mp.c:1070`).
- The forward's host call can let NMIs in again (any `iretq` on the Linux side ends the NMI blocking). The CPU then
  pushes another NMI's frame at the top of the same stack, which the first no longer uses, and that NMI saves its
  state below the first one's RSP. It is dropped if less than 0x300 bytes are left below. What the host does with an
  NMI that lands in the forward's host call itself: [NMIs in a host call](#nmis-in-a-host-call).
- From `cpu_desc_init` on, CPU 0's IST2 is the fault stack `cpu_data_realloc` gives it later, not `low_eintstack`
  (0067).
- `cpu_desc_load` sets the shadow task CR3 to the kernel's, which the new path loads (0066).
- A hosted CPU keeps the host's boot IDT until `cpu_desc_load` (0066).

0066 and 0067 first patched the stock path: guards for the missing thread and task, the stack fallback, the CR0.TS
handling and an exception-stack seed. 0068 replaced all of that with the path above.

`beringia_host.ko debug_early_nmis=K` checks this on real runs:

- Run `20261207-044506` (0066 only; a normal display acceptance run with `debug_early_nmis=3`). Provably before any user task
  existed: CPU 0's three NMIs, in `vm_page_bootstrap` during `kernel_bootstrap`, 2.3 s before the APs started, and
  CPU 2's first, in `ast_pending` at 636.587, before the root volume was mounted (`BSD root: disk0` at 636.597). On
  the old kernel each of these four would have loaded CR3 = 0. CPU 2's other two (`bzero`, `bcopy`) and CPU 1's first
  (a kext) were at kernel addresses after that mount; the other five D lines were at user addresses. All twelve were
  claimed, the desktop came up, and the run shut down orderly. CPU 0 was armed at host call 17, its first off the
  host's boot IDT: its prints in `vstart` now come on that IDT.
- Run `20261207-111959` (0067) aimed at CPU 0 between `cpu_data_realloc` and its first thread: `debug_early_nmis=3
  debug_early_nmis_cpu=0 debug_early_nmis_from=1199 debug_early_nmis_quiet=2` (the last one is gone since
  `aa5c42a`). Host call 1199 is CPU 0's
  `Reallocated master cpu data` line, the end of `cpu_data_realloc`. All three NMIs landed in `bzero`, after that line
  and before `kernel_bootstrap: load_context - done`, on the old boot stack with `CPU_KERNEL_STACK` 0 and a thread
  without a task. All were claimed, the desktop came up, and the run shut down orderly. With 0067's first version
  (no task check) run `20261207-110516` panicked there: `hndl_allintrs+0x7b`, CR2 0x34.
- Run `20261207-123157` (0068, a boot without the display acceptance test). Three NMIs aimed as in run `20261207-111959`: two landed between
  `Reallocated master cpu data` and `load_context - done`. From 60 s after the APs started, `debug_early_nmis` was
  raised by 20 every 0.5 s on every CPU: 2,991 more D lines, 162 at user addresses and 7 in the doublemapped entry and
  exit trampolines. One was in `ks_64bit_return` on the exception stack, between the switch to it and the `iretq`
  (`+0x4e`, after the first push); two in the dispatch from user mode after its CR3 switch, also on the exception
  stack; two at `idt64_page_fault`'s first instruction; two in the syscall entry before its switch to the exception
  stack. The CPUs went on, and none of the 2,994 left an XNU panic line. (A D line's address has bit 0 cleared: that
  bit carries the user-mode flag.)
- The same run then reset the VM, through the host. At 388.459 a diagnostic NMI landed in the host-call trampoline
  (its D line at `0xffffffffc04115c6`, the host module) while XNU's IDT was still loaded. Its forward is a host call
  nested in the one the trampoline was setting up, which then ran with the nested call's arguments: 43,521
  `Linux's NMI, forwarded` lines at that address followed (43,524 F lines in all), then a soft lockup and the fail-fast
  panic. The other three F lines are Linux's own, the soft lockup's backtrace request at 437.476, forwarded by XNU CPUs
  2, 3 and 1 from `mp_kdp_wait+0x72`, `mp_kdp_wait+0x72` and `mp_kdp_enter+0x3b4` (`console.log:147601`, `:147603`,
  `:147606`). XNU had printed `Interrupt watchdog, cpu: 0 interrupt: 0xed` from `console.log:13253` (388.481) on, the
  watch's diagnostic NMIs found CPU 1 in `mp_kdp_enter+0x2b0` (`:117412`), and XNU printed nothing more: it was
  entering its debugger rendezvous, waiting for CPU 0, which was stuck in that host-call loop. The host-call path is
  NMI-safe since `aa5c42a` ([NMIs in a host call](#nmis-in-a-host-call)).
- Run `20261207-124823` (0068, a boot without the display acceptance test, `debug_early_nmis=1 debug_early_nmis_cpu=0`). CPU 0's NMI landed
  in `vm_page_bootstrap` (`+0xb93`), between `cpu_desc_load` and `cpu_data_realloc`: on the IST2 0067 gives CPU 0, its
  fault stack, not the top of its boot stack. It was claimed. Then `wedge-check.sh 1` passed (three D lines in
  `bh_hostcall_trampoline`, no L, no `Uhhuh`), and `BERINGIA_SHUTDOWN=0 beringia stop --run` brought CPU 1 back after
  one NMI.

`tests/host/wedge-check.sh N` (root) sets `debug_wedge=N` and `wedge_nmis` (`WEDGE_CHECK_NMIS`, 3) for
`wedge_secs` + 5 s (the old values are put back, also when it is interrupted), and checks the W, A and D lines (each D inside `bh_hostcall_trampoline`, where the spin is), that
there is no L line and no NMI Linux did not know: its `Uhhuh`, `NMI: PCI system error (SERR)` or `NMI: IOCK error`
line (on this host the SERR one, below). It leaves the CPU wedged, its Linux CPU taking no tick: boot such a run with
`BERINGIA_STALL_SECS=60`, or stop it right after the check (in the run below the wedge lasted 13.9 s, against the
20 s fail-fast stall timeout). End it with `BERINGIA_SHUTDOWN=0 beringia stop --run` (XNU cannot shut down orderly
with a CPU gone), whose recall brings the CPU back:

```
beringia: xnu: debug: cpu 1 spins in the foreign world with interrupts off while running (debug_wedge)
beringia: cpu 1: in the foreign world and no host call for 3 s while running (Linux CPU 2)
beringia: cpu 0:   meanwhile in Linux, in a host call, 865 host call(s) in the last second
beringia: cpu 2:   meanwhile in Linux, in a host call, 856 host call(s) in the last second
beringia: cpu 3:   meanwhile in Linux, in a host call, 862 host call(s) in the last second
beringia: cpu 1: sent a diagnostic NMI to Linux CPU 2 (1 of 3)
beringia: xnu: cpu 1: diagnostic NMI: it was at kernel 0xffffffffc063127e
...                                       (2 of 3, 3 of 3: the same address)
beringia: cpu 1: in the foreign world and no host call for 5 s, 5124 ms after the stop: sent an NMI to Linux CPU 2
beringia: xnu: cpu 1 recalled by the host's NMI (it was at kernel 0xffffffffc063127e)
beringia: cpu 1: left the foreign world (-4096)
beringia: cpu 1: back after 1 NMI(s), 5124 ms after the stop
```

(run `20261207-033735`, a display acceptance boot, `wedge-check.sh 1` 31 s after `start cpu 3`; the address is the spin in
`bh_hostcall_trampoline`. The other CPUs went on, idle in Linux, and were never reported.)

F was seen in run `20261207-123157`: three of Linux's own backtrace NMIs, forwarded by XNU CPUs 2, 3 and 1 (above).
B was seen in run `20261207-162831` ([current-issues.md](current-issues.md), the wedge row). Verified only by reading
the code so far: N′, L, the `no longer watched` line, and a diagnostic NMI that found Linux at the watch's last tick
before a stop (the stop reports it); the self-test (`selftest_wedge`, `selftest_boot_idt`, `selftest_restart`, each
with `wedge_nmis=3`) and the run above cover the rest.

### NMIs in a host call

A hosted CPU takes NMIs at any time: the host's (the stop's recall, the watch's diagnostic NMIs, `debug_early_nmis`) and
Linux's own (a backtrace request after a stall or a soft lockup, perf). In XNU they enter XNU's hosted NMI path
(hosted 0068, above), which forwards each in a host call (`FORWARD_IRQ` 2). Until 2026-12-07 the host-call path itself
was not safe against them (`native/linux/host/arch/x86_64/world_asm.S` at `cc16bbb`):

- From the trampoline's entry until `to_linux` loaded a transition IDT (`:259-322`, `:93`), XNU's IDT was live while the
  call was half stored in the CPU's `struct bh_world`. An NMI there was forwarded in a host call nested in this one,
  which overwrote its number, arguments and stack pointer (`BHW_NR`, `_A1`, `_A2`, `_X_RSP`, `:276-279`). The same on
  the way back, from `to_foreign`'s load of XNU's IDT (`:220`) to the reads of `BHW_X_RSP` and `BHW_RESULT`
  (`:336-337`). There the stack was the transition stack, so in a host call that was itself an NMI's forward, a second
  NMI saved its state at the top of XNU's NMI stack, over the first one's frame copy.
- Inside the switch the transition IDT's handler returned at once, dropping the NMI. Around each descriptor-table load
  the gate's code segment, or the interrupted one, was not 64-bit code in the loaded GDT (XNU's 0x08 is 32-bit code
  in Linux's GDT, Linux's 0x10 is data in XNU's), and between a CR3 load and the next GDT load the loaded GDT was not
  mapped: a #GP, a #DF or a triple fault.

Run `20261207-123157` hit the first window (above). Since `aa5c42a` a host call (`bh_round_trip`) has two commit
points:

- Before the first, its `lidt` of a transition IDT, it has stored nothing in its world but the call count and the IDT
  register (`sidt`, which any host call on this CPU stores with the same value). After the second, its `lidt` of the
  foreign IDT on the way back, it uses only its registers and the foreign stack. An NMI outside them is forwarded by
  XNU in a whole host call of its own, nested in nothing of this one's.
- Between them every NMI goes through a transition IDT whose handler (`bh_tidt_nmi_in`, `bh_tidt_nmi_back`) only counts
  it in the world (`BHW_NMI_HELD`, where it landed, which way the call was going) and returns. Once Linux's IDT is back,
  `bh_world_dispatch` sends a self-NMI for each one held (`bh_world_hand_over`, `native/linux/host/arch/x86_64/world.c`, at most 16
  a host call): Linux's own reach Linux's handlers, the host's reach `bh_cpu_nmi`'s claim, one host NMI per NMI. What is held after Linux's IDT is gone makes the
  trampoline go to Linux once more, right after the second commit point, in a host call of the host's own
  (`BH_HC_NMI`, 0xfff2, never passed to the loader). In a host call that forwards an XNU NMI, NMIs stay blocked until
  the next `iretq`: on the Linux side for one of Linux's own (its reinjection), else `L_hosted_nmi`'s own, after which
  the self-NMI comes in XNU and is forwarded again. The CPU merges what it cannot take yet, as with any NMI that comes
  while one is pending; Linux's handlers lose nothing by that, but a merged host NMI (recall, diagnostic,
  `debug_hc_nmi`) leaves its count pending, to be given up or taken for a later NMI of Linux's. That needs two NMIs
  held in one host call, or more than 16.
- The switch runs on a transition GDT (`bh_tgdt`, module memory, mapped in both worlds) in which both kernel code
  selectors, 0x08 and 0x10, are 64-bit code, with SS null. CR3 changes only while it is loaded, CS is reloaded on it,
  and each world's GDT is loaded only with that world's CS and a transition IDT whose gates use that CS. So the handler
  can be entered, and can return, at every instruction in between.
- XNU's IDT is now live in a host call only while XNU's stack is loaded, so a second NMI in an NMI's forward finds its
  interrupted RSP on XNU's NMI stack and saves below it (0068's rule).
- The trampoline runs the call with DF and AC clear: an NMI from code with AC set (user code, or XNU in `copyio`)
  used to keep it through the forward, so Linux ran the host call with SMAP off (XNU's own few instructions on the
  way, `beringia_nmi` and `beringia_call`, touch no user memory).
- The host's boot TSS has an NMI stack of its own (IST2, and IST1 when the caller gives none: `bh_world_boot_tables`),
  so an NMI between XNU's `lidt` and `ltr` (`osfmk/i386/mp_desc.c:519`, `:523`), while the boot TSS is still loaded,
  takes XNU's hosted path there. Before, its IST2 was 0 (a fault, then a double fault).
- A host call leaves the TR as it found it. `to_foreign` used to load TR from the foreign GDT's descriptor at the TR's
  selector, marking it busy; in that window the GDT is XNU's (loaded at `mp_desc.c:517`, its `KERNEL_TSS` 0x40
  descriptor made available at `:496`, `osfmk/i386/seg.h:282`) while the TR still holds the boot TSS, so the forward's
  host call left XNU's TSS loaded and busy, and XNU's own `ltr` (`set_tr`, `:523`, `osfmk/i386/proc_reg.h:370-373`)
  would take a #GP (read from the source: no run hits that window; the self-test's copy of it did, below). Now
  `bh_round_trip` keeps a copy of the TR's TSS descriptor whenever the loaded GDT shows it (a busy TSS at the TR's
  selector); when it finds an available one there instead (a GDT loaded, its TR not yet), `to_foreign` puts the copy
  back into TR through a GDT of the world's own (`tr_gdt`) and leaves the foreign descriptor available. The copy is the
  TR's own unless a foreign kernel loads a TR and then another GDT with no host call in between. XNU's `ltr`s
  (`mp_desc.c:523`, and `osfmk/x86_64/start.s:505` on wake) each follow their own `lgdt` (`mp_desc.c:517`,
  `start.s:476`). Every CPU, CPU 0 included, loads its descriptors once, on the host's boot tables: `cpu_desc_load` is
  called only at `osfmk/i386/i386_init.c:855` (CPU 0, in `vstart`) and `:874` (APs), and `cpu_data_realloc`
  (`mp_desc.c:791-832`) loads no GDT or TR. `selftest_tr` checks it (below); XNU's window itself is two instructions
  that no knob can aim at.

The CPU's end logs `cpu N: H NMI(s) held in its host calls' switches (I on the way in, B on the way back; the last at
SYMBOL), handed to Linux with S self-NMI(s), R round trip(s) for them`. `debug_hc_nmi` puts software NMIs (`int $2`)
at four points of a host call ([Useful module parameters](#useful-module-parameters)): 1 after the call's number,
arguments and stack pointer are stored, 2 after the switch back before they are read, 4 in the switch to Linux on
Linux's CR3 with XNU's CS, 8 in the switch back on XNU's CR3 with Linux's CS. A software NMI goes through the IDT as a
real one does but does not block NMIs. `selftest_nmi=N` checks the four points without XNU.

- Before (host `cf7ed91`, `red3d.sh` in `/home/solar/beringia-work/evidence/wedge-t3d/`). Run `20261207-162150`: one
  software NMI at point 1 of XNU CPU 1's next host call. Its D line is at `bh_dbg_nmi+0x70`; then 302 `Linux's NMI,
  forwarded` lines at that address in 0.32 s, each followed by Linux's `NMI: PCI system error (SERR) ... Dazed and
  confused`: the outer call ran as the nested call's `FORWARD_IRQ` 2, again and again (run `20261207-123157`'s
  pattern). The stop ended it, each round being a host call. Run `20261207-163213`: one at point 2. CPU 1 made no host
  call any more (the watch's A line 3.2 s later), its three diagnostic NMIs found it at `bh_dbg_nmi+0x72`, and the
  stop's recall brought it back. (The injection's own call frame is on the transition stack
  there, which the nested call reused, so the loop goes through the helper's `ret`; with a real NMI the outer call
  would take the nested call's `BHW_X_RSP` instead: a loop either way.)
- After (`aa5c42a`, `098876c`, `197c56e`; `green3d.sh`, same directory). Runs `20261207-163818` and `20261207-164605`:
  700 software NMIs each at the four points (200 into CPU 1's host calls, 400 into every CPU's, then 100 only into host
  calls that forward an XNU NMI, while `debug_early_nmis=300` sent real NMIs into XNU on every CPU), every one held and
  claimed (`0 not claimed`). Real NMIs landed in the switches too: the runs held 1,159 and 971 in all, 459 and 271 more
  than they injected, the last of them at `to_linux+0x17f`, `to_linux+0x1bc`, `to_linux+0x28`, `to_linux+0x194`,
  `bh_round_trip+0x117` and others. (Run `20261207-163818` and the first self-tests ran the uncommitted tree that became
  `aa5c42a` and `098876c`; run `20261207-164605` ran `197c56e`.) `debug_early_nmis`' 1,200 were
  all claimed, `wedge-check.sh 1` passed, and the stop's recall brought CPU 1 back; no `Uhhuh`, F line, soft lockup or
  stall. The self-tests `selftest_nmi=2000` (2 CPUs) and `selftest_nmi=4000` (4 CPUs, with a wedge and sleeps) held
  and claimed every one (the run queue's logs of jobs `wedge-3d-nmi-st` and `wedge-3d-nmi4-st`, 2026-12-07 16:35 and
  16:36, in `/home/solar/beringia-work/runq/logs/`).
- 3c's first configuration again, `debug_early_nmis=20000` on every CPU from insmod (runs `20261207-163942` and
  `20261207-173048`, `v13d.sh` in `/home/solar/beringia-work/evidence/wedge-t3d/`): 80,000 NMIs each, 8,400-8,800 of
  them held in host calls' switches (all on the way in), 13,700-13,900 kernel lines in about 104 s (3c's attempt had
  23,772 D lines alone in its first 40 s and reset the VM), no soft lockup or stall, an orderly halt. In the second
  run six of the knob's NMIs came more than 2 ms after they were sent, were given up, and then reached XNU or Linux
  unclaimed: five F lines and six of Linux's `NMI: PCI system error (SERR)` lines, five of them with `Dazed and
  confused` (debug only; its table row above). On this host every NMI Linux does not claim prints that SERR line (port
  0x61 reads 0xff) and never reaches `Uhhuh`, so a test for unknown NMIs must count both.

What is left:

- XNU's IST1 is 64 bytes below IST2 on the same 2 KB stack (`osfmk/i386/mp_desc.c:412`, `:422`, `:470`), and #DB, #DF,
  #NP, #SS, #GP and #MC use it (`osfmk/x86_64/idt_table.h:30-47`). A hosted NMI stays on IST2 while it runs XNU code
  (`L_hosted_nmi`, `beringia_nmi`, the trampoline outside its commit points), so one of those there would overwrite its
  frame copy. None comes in a run: that code loads no segment (#NP, #SS), touches no user memory, where XNU's own debug
  registers can point (`osfmk/i386/pcb.c:243-283` allows user addresses only), and takes no #GP; a #DF is fatal by
  itself. A debugger's breakpoint in that code (XNU's, or one Linux leaves in DR7, which the host does not switch, on
  memory both worlds map) or a recoverable #MC could. Not changed.
- An NMI while a CPU is still on the host's boot IDT (every XNU CPU from its entry until its `cpu_desc_load`) is an
  exception there (`BH_HC_TRAP`) and ends that CPU's run; the watch sends none there, Linux's own can still come. Not
  in a host call; not changed.
- `selftest_tr=1` (since the fix of the TR): each test CPU loads a second GDT whose TSS descriptor is available, makes a
  host call, probes which TSS the TR holds (an IST1 gate's stack), then loads that TSS itself. Before the fix both
  CPUs took a #GP at their `ltr` and the probe found the second TSS already in TR; after it, the boot TSS until the
  test's own `ltr`, then the second (the run queue's logs of jobs `wedge-3d-f1-tr-red-st` and `wedge-3d-f1-tr-st`,
  2026-12-07 18:37 and 18:38, in `/home/solar/beringia-work/runq/logs/`).

`LINUX_KDIR` is the WSL2 kernel tree you built (`scripts/host/wsl-kernel.sh`). Paths are in `local.env` (git-ignored;
absolute paths so they also work under sudo/root).

A BeringiaDisk recovery boot looks like this (use your own image; do not add `ramdisk=` at the same time):

```sh
sudo env BERINGIA_NO_BUILD=1 \
  BERINGIA_KERNEL="$BERINGIA_BUILD/kc/prelinkedkernel" \
  BERINGIA_DISK=/absolute/path/to/x86_64SURamDisk.dmg \
  BERINGIA_BOOT_ARGS="-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 cpus=1 startup_debug=1 rd=disk0" \
  beringia boot 90
sudo beringia stop --run
```

Expected evidence includes `BeringiaDisk: ... blocks of 512 bytes`, `Got boot device`, `BSD root: disk0`, and an
APFS `mount-complete` line. The M5 experiment log and KC build commands are in
[research/m5-userspace-bringup.md](research/m5-userspace-bringup.md).

## Experiments: one command per run

macOS writes to its system disk, so a run changes the image (logs, caches, first-boot state) and the next run would
start from different conditions. Keep one **golden image** that is never booted, and boot a copy of it each time:

```sh
sudo chattr +i "$BERINGIA_GOLDEN"           # once; not even root writes to it by accident
# per run (beringia boot does this itself when BERINGIA_GOLDEN is set and BERINGIA_DISK is not):
sudo beringia disk copy RUN_ID        # a snapshot, /dev/mapper/beringia-RUN_ID (BERINGIA_DISK_MODE=copy: a
                                            # sparse copy, $BERINGIA_WORK/runs/RUN_ID/system.img); prints the path
sudo beringia disk attach RUN_ID   # a kept run's disk, its snapshot made again after a WSL restart
```

`beringia disk copy` keeps at most `BERINGIA_KEEP_COPIES` (2) disks per instance (snapshots by default, copies with
`BERINGIA_DISK_MODE=copy`): it deletes older ones before it makes the new one, then trims the file system. The evidence of every run stays in its run directory. Each copy is about 31 GB on WSL's virtual disk,
which grows on the Windows drive and gives space back only when it is sparse (`wsl --manage DISTRO --set-sparse true`);
when that drive fills up, the whole distribution fails with I/O errors (2026-12-01). To change the image, change the golden one deliberately (`chattr -i`, mount, change,
`chattr +i`) and say so in the next run's note.

`beringia experiment` runs a whole experiment as one command (as root): copy the golden image, optionally patch
the copy, boot, take screenshots, dump the threads of chosen processes with their user stacks, stop, harvest macOS's
own logs and summarize:

```sh
sudo beringia experiment --note "what this run tests" --shots 60,120,180 \
  --dump WindowServer,loginwindow --grep 'CARenderServer|Mode has dimensions'
sudo beringia experiment --image-patch ./my-change.sh ...   # runs "./my-change.sh MOUNTPOINT" on the copy
```

Everything lands in the run directory: the screenshots, `fb-<T>s.png` and a `frames.tsv` line each (a shot with the
pixels of the one before is its line alone, `=prev`: [tools/debug/shots.py](../tools/debug/shots.py)), `dump-<P>.txt`
(and `dump-<P>-sym.txt`, named from the dyld shared cache), `macos-logs/`, and `summary.txt` / `summary.json` from
`crates/cli/src/run/summary.rs`: the share of lit pixels and the colour count of each screenshot, kernel panics and Linux
warnings, watchdog incidents, crash reports by process, launchd's exits by service, the unified log's top writers and
the messages matching `--grep`. A panic ends the screenshot loop early. `--keep-running` leaves XNU up for interactive
work.

## The end-to-end test

`tests/e2e/chrome-desktop.sh` checks a whole run: it boots the Chrome demo (or, with `--attach`, takes the run that
is going), checks XNU, the VMBus channels, the network, the desktop, the Dock's icons and Chrome's input and menus,
then stops the run, harvests macOS's logs and checks the halt, Linux's log and the desktop services' crashes. Each
check is a line in `<run dir>/e2e/result.txt`. See [tests/README.md](../tests/README.md#end-to-end-the-desktop-and-google-chrome).

## Where the console output goes

- **The host-side console log** (`.wslconfig`: `debugConsoleLogFile`, see [setup/wsl2.md](setup/wsl2.md)). Written by
  Windows from the guest's `hvc0` console, so it keeps everything up to the last instruction of a wedged or panicking
  guest, including the RCU-stall and soft-lockup backtraces. WSL appends to it at every VM start and never truncates
  it, so it holds every boot since its last rotation (gigabytes after a few days; see
  [Restarting WSL and the console log](#restarting-wsl-and-the-console-log)). **This is the primary crash record.**
  While a run is armed the watchdog copies the run's part of it into the run directory (see
  [The watchdog](#the-watchdog)).
- **The run directory** `$BERINGIA_WIN_DIR/runs/<YYYYmmdd-HHMMSS>/`: `meta.txt` (revisions of both trees, kernel
  SHA-256, boot-args, host command line), `trace.txt` (the host module's trace file), `dmesg.txt` / `dmesg-stop.txt`,
  `console.log` (the run's part of the console log, its first 64 MB), `console-tail.log` (a run past 64 MB that ended in
  order: its last 64 MB) and, after an incident, `incident-*.txt`, `console-<time>.log` (the run's part, its last
  64 MB), `watchdog-*.log`. A run directory is never reused, so the next run cannot overwrite the evidence of the
  previous one.
- **`dmesg`**: every XNU console line and panic, prefixed `beringia:`. Lost with the VM.
- **The module trace file** (`beringia_host.ko trace=`, by default the run directory's `trace.txt`): flushed by an
  unbound workqueue through drvfs. It needs a working Linux to run that workqueue, so on a whole-VM hang its last
  lines are usually missing; prefer the console log.

The host interface for logging is `bh_log`/`bh_logf` (kernel log + trace ring) and `bh_console` (a console line from a
host call). Console output from the foreign kernel reaches the host through the `CONSOLE`/`PANIC` hostcalls.

## Reading a panic

XNU prints a full register dump and backtrace on its console (they reach `dmesg` and the trace file). The run then
ends cleanly (`halt_all_cpus` is patched to end the hosted run rather than reset the VM).

To symbolize a backtrace address: XNU runs **slid** (by the low carve-out base, usually `0x20000000`). Subtract the
slide, then look up the symbol in the unstripped kernel:

```sh
NM=~/w/dvm/toolchains/linux-x86/toolchain/bin/x86_64-apple-darwin-nm
K=~/beringia-work/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped
$NM $K | grep ' [Tt] ' | sort > /tmp/syms.txt
python3 - <<'EOF'
import bisect
syms=[]
for l in open('/tmp/syms.txt'):
    p=l.split()
    if len(p)>=3:
        try: syms.append((int(p[0],16),p[2]))
        except: pass
syms.sort(); addrs=[s[0] for s in syms]
for r in [0xffffff8020c77601]:           # a backtrace return address
    u=r-0x20000000                        # subtract the slide
    i=bisect.bisect_right(addrs,u)-1
    print(hex(r), syms[i][1] if i>=0 else None)
EOF
```

Disassemble at an address with `llvm-objdump -d --start-address=0x... --stop-address=0x... $K` (same slide rule).
**Note that adding debug code shifts symbol addresses** — re-run `nm` after each build rather than reusing an old map.

## Userspace exceptions

Hosted patch 0036 prints `BERINGIA: user exception ...` for `EXC_BAD_ACCESS`, `EXC_BAD_INSTRUCTION` and
`EXC_ARITHMETIC`, including the two Mach code words. For example, launchd's post-ignition failure showed code
`0xd 0`: `0xd` is #GP from userspace `sidt` with CR4.UMIP set, not a NULL-pointer memcpy. The world switch now
clears UMIP on every foreign entry; Linux's CR4 is restored on exit.

For a userspace crash, also record the RIP, the `uuid info` image map, and the exception code before disassembling
the corresponding library. See [research/m5-userspace-bringup.md](research/m5-userspace-bringup.md) for the worked
example.

## Where is XNU stuck? The thread dump

When XNU stops making progress without a panic (it idles with a far deadline), ask it for its threads:

```sh
echo 1 > /sys/module/beringia_xnu/parameters/dump        # as root, while beringia_xnu.ko is loaded (instance 1:
                                                         # beringia_xnu1, its lines prefixed beringia1:)
dmesg | grep 'BERINGIA dump' | sed 's/^.*BERINGIA dump: //' |
	python3 tools/debug/symbolize.py ~/beringia-work/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped
```

Every thread is printed with its name, state, priority, wait event, continuation and a frame-pointer backtrace;
`symbolize.py` annotates every slid kernel address (`0xffffff80...`) with `symbol+offset`. Wait events are usually the
address of the object waited on, so they symbolize too (e.g. `_max_cpus_initialized`). The same script works on panic
backtraces. The walk takes no lock, so it refuses to run with more than one hosted CPU.

## Where is a user process stuck?

Write a process name (a substring, or `*` for all) instead of `1`: the dump then also prints, for each thread of the
matching processes, its saved user RIP/RSP and a frame-pointer walk of its user stack, and per process the main
image's address and the dyld shared cache slide. `tools/debug/dyldsym.py` names the frames from the shared cache
itself (its `.map` and the images' symbol tables; the cache must be the one on the booted image, e.g. from the tree
the image was built from):

```sh
echo WindowServer > /sys/module/beringia_xnu/parameters/dump
dmesg | grep 'BERINGIA dump' | sed 's/^.*BERINGIA dump: //' > dump.txt
python3 -I tools/debug/dyldsym.py "$ROOT/System/Library/dyld/dyld_shared_cache_x86_64h" < dump.txt
#   0x7ff802eba5c6 libsystem_kernel.dylib`___semwait_signal+0xa
#   0x7ff802d991c4 libsystem_c.dylib`_usleep+0x35
#   0x7ff81547aa8f GPUWrangler`_GPUWranglerOpenWithTimeout+0x19f      <- what it waits for
#   0x1085406d1 main+0x6d1
```

The cache's local symbols are not in the OTA, so a frame in a static function shows the nearest preceding global
symbol. Frames in the main executable show as `main+offset` (offset from its Mach-O header). The block hint in the
thread line says how the kernel side waits (2 a Mach receive, 6 a semaphore, 15 an idle workqueue thread).

`peek:PID:ADDR:LEN` (at most 4096 bytes; the whole string at most 31 characters) prints that process's mapped memory
instead of a dump, so a function can be disassembled at the address it runs at:

```sh
echo 'peek:142:0x10dbe4a00:0x300' > /sys/module/beringia_xnu/parameters/dump
dmesg | python3 -I tools/debug/peek2bin.py code.bin          # prints the base address
objdump -D -b binary -m i386:x86-64 --adjust-vma=0x10dbe4a00 code.bin
```

## macOS's own logs

macOS keeps its unified log (tracev3), launchd's log and its crash reports on the system image. After a run (the
image is in use while XNU runs), copy them out as root (`beringia experiment` does this itself):

```sh
sudo env BERINGIA_UNIFIEDLOG=/path/to/unifiedlog_iterator BERINGIA_APFS_KO=/path/to/linux-apfs-rw/apfs.ko \
  tools/debug/harvest.sh            # the newest run's disk (its meta.txt) into its macos-logs/
```

It mounts the image read-only with linux-apfs-rw inside a private mount namespace (a mount in the shared namespace
also appears in WSL's own service namespaces, where it outlives `umount` and keeps the loop device and the module
busy). With `BERINGIA_UNIFIEDLOG` pointing at Mandiant's `unifiedlog_iterator` (macos-UnifiedLogs, Apache-2.0; build
it yourself: `cargo build --release` in `examples/unifiedlog_iterator` of a checkout of its main branch, for example
`8d543d9`; the v1.0.0 tag does not have it) it also writes `unifiedlog.jsonl.gz`, one JSON object per log entry with `process`, `pid`, `subsystem`,
`message` and `boot_uuid` (decoded on a Linux scratch directory, which is much faster than on `/mnt/c`). A per-run
copy of the golden image holds one boot; on an image booted again, filter by the newest `boot_uuid`, or empty the logs
after harvesting with `--clear`.

`beringia stop --run` ends a run with a real shutdown (patch 0047) and logd flushes on the way, but its newest entries still live
in memory until then; `beringia experiment` waits `--settle` seconds (default 30) before stopping for that reason.

### Migrated log archives (`refs.tsv`)

`harvest.sh` now stores the archive's files by SHA-256 under `<runs>/../shared/uuidtext/` and leaves
`logarchive/refs.tsv` in the run (`path<TAB>sha256` per line; `dsc/` and the uuidtext directories). To decode such a
run, assemble a symlink tree first:

```sh
python3 -I tools/archive/logarchive_cas.py assemble RUN/macos-logs/logarchive /tmp/decoded \
  --store "$(dirname "$BERINGIA_RUNS_DIR")/shared/uuidtext"
sudo env BERINGIA_UNIFIEDLOG=/path/to/unifiedlog_iterator \
  "$BERINGIA_UNIFIEDLOG" -m log-archive -i /tmp/decoded -o /tmp/unifiedlog.jsonl
```

A missing hash is an error, never a silent skip. The decoder writes the assembled directory's absolute path into each
entry's `evidence` field, so compare two decodes only after normalizing that prefix (or decode both from the same
path).

## The screen

The loader gives XNU a boot framebuffer (`fb=WxH`, default 1280x800, XRGB8888) at the top of the low carve-out, outside
XNU's RAM, and a device-tree node `/display` whose `reg` covers it. `BeringiaFramebuffer`
([../native/macos/kexts/BeringiaFramebuffer](../native/macos/kexts/BeringiaFramebuffer)) matches that node and describes one 60 Hz mode and an
EDID, so CoreDisplay accepts it (IONDRVSupport's `IONDRVFramebuffer` matches the node too, but CoreDisplay keeps its
display offline). Linux reads the same memory through `/dev/beringia-fb` (root only; the geometry is in
`/sys/class/misc/beringia-fb/geometry`):

```sh
sudo tools/debug/fbshot.py shot.png                   # one PNG
sudo tools/debug/fbshot.py --every 5 shots/           # a series: one every 5 s until interrupted
sudo tools/debug/fbshot.py --series shots/ NAME.png   # one more in a series
```

The PNGs are lossless (8-bit RGBA, the framebuffer's X byte kept as alpha). A series keeps `frames.tsv`, a line per
screenshot, and a screenshot with the pixels of the series' last one is its line alone (`=prev`), not a file; a name
that exists is not written over ([tools/debug/shots.py](../tools/debug/shots.py) has the format and reads it).

Old screenshot series are migrated in place; nothing is deleted until the PNG has been read back and compared with
the BMP/raw:

```sh
python3 -I tools/archive/shots_to_png.py bmp DIR [--apply] [--manifest FILE]
python3 -I tools/archive/shots_to_png.py raw DIR [--apply] [--stop-after-io-errors 2]
python3 -I tools/archive/shots_to_png.py verify-bmp-manifest DIR MANIFEST
```

`bmp` writes one lossless PNG per distinct picture and a `frames.tsv`; a later duplicate names the first file (or is
`=prev`). `raw` deletes a raw only when its same-name PNG holds the same RGBA (writing one first when it does not).
On E: the tool runs one file at a time; two consecutive I/O errors stop the batch.

Linux maps the framebuffer write-back. XNU runs with Linux's PAT and, since hosted patch 0061, maps it write-back too
wherever a mapping asks for the default or copy-back cache mode; its write-combining and uncached mappings are UC-
under Linux's PAT (`native/linux/host/fb.c` explains why that mix is safe; `beringia_fbwb=0` brings back stock XNU's uncached
mappings). The read side flushes the cache lines it reads, so a screenshot shows what is in memory either way.

What beringia-gpud handed the desktop's window, by the guest's clock: `BERINGIA_GPUD_PRESENT_DUMP=DIR` in its environment writes
the registered image each PRESENT shows as `DIR/present-gMS-sidSID-seedSEED-WxH.png` (lossless) with a line in
`DIR/frames.tsv`, an image that repeats the one before being the line alone (`=prev`; the format:
[tools/debug/shots.py](../tools/debug/shots.py)), MS being the guest's
`mach_absolute_time()` in ms (not a `kern.boottime` offset), within `BERINGIA_GPUD_PRESENT_DUMP_WINDOW=FROM_MS-TO_MS`
(default `0-120000`), at most one every `BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS` (250) and `BERINGIA_GPUD_PRESENT_DUMP_MAX`
(240 files) in all. Each frame is recorded synchronously and delays that PRESENT by some tens of milliseconds (hashing
and, for a new image, the PNG); unset, it costs nothing ([crates/gpud/README.md](../crates/gpud/README.md)).

## Useful module parameters

| Parameter | Effect |
|---|---|
| `beringia_host.ko statecheck=1` | (default; load-time only) the state safety net: Linux's unswitched CPU state is compared after foreign-world exits, reported and restored: CR4, CR8 and DR7 at every exit, the MSRs at most once in `statecheck_us`. |
| `beringia_host.ko recall_secs=5` | (default; writable) seconds a stopping hosted CPU may stay in the foreign world without a host call before it is recalled with an NMI; 0: never ([Stopping a run](#stopping-a-run)). |
| `beringia_host.ko wedge_secs=3 wedge_nmis=3`, `beringia_xnu.ko debug_wedge=N` | (defaults; writable) the run-time wedge watch: report a running CPU after this many seconds in XNU without a host call, and send it this many diagnostic NMIs; `debug_wedge` wedges CPU N on purpose ([The run-time wedge watch](#the-run-time-wedge-watch)). |
| `beringia_xnu.ko debug_halt_spin=N`, `debug_halt_drop=N`, `debug_halt_calls=N`, `debug_halt_block=N` | (debug, writable, default -1) from the halt on, hosted CPU N spins in XNU with interrupts off, drops its next forwarded interrupt, makes host calls in a loop with interrupts off, or sleeps 15 s in a host call ([Stopping a run](#stopping-a-run)). |
| `beringia_host.ko selftest_sleep=N selftest_tamper=1` | self-test: every Nth host call sleeps in `bh_idle`; the test kernel changes IA32_PAT behind the host's back. |
| `beringia_host.ko selftest_msr=1` | self-test: each test CPU's kernel writes IA32_CSTAR, as a hosted kernel writes its syscall MSRs, and reads it and its TSC_AUX back after every host call: they must stay its own whatever Linux ran on that CPU meanwhile. With `BERINGIA_SELFTEST_USER=1`, `beringia selftest` also keeps a user process returning to user mode on each of the test's Linux CPUs (`tests/host/user_return_check.py`): its CPU number, which the vDSO takes from TSC_AUX, must always be right, and the test must count returns that put Linux's MSRs back. After every self-test the syscall MSRs, TSC_AUX and IA32_PAT of those Linux CPUs must be what they were before it. |
| `beringia_host.ko selftest_trip_ns=N` | self-test: fails when the shortest round trip of a yield, timed by the test kernel, is over N ns (it is always reported). About 1.4 us in a Hyper-V guest; one instruction of the switch that the hypervisor intercepts adds 0.3 us or more. |
| `beringia_host.ko selftest_tr=1` | self-test: a host call between a GDT load and its TR load must leave the TSS descriptor available and the TR as it was ([NMIs in a host call](#nmis-in-a-host-call)). |
| `beringia_host.ko selftest_nmi=N` | self-test: N software NMIs into the test kernel's host calls, at all four points of `debug_hc_nmi`; each must be held, handed to Linux and claimed ([NMIs in a host call](#nmis-in-a-host-call)). |
| `beringia_host.ko debug_hc_nmi=N debug_hc_nmi_at=M`, `debug_hc_nmi_cpu=C debug_hc_nmi_nr=X debug_hc_nmi_a1=Y` | (debug; writable; defaults 0, 0, -1, -1, -1) N software NMIs (`int $2`) into host calls of hosted CPU C with number X and first argument Y (-1: any), at the points of mask M: 1 on the way in, 2 on the way back, 4 and 8 inside the two switches. Each is claimed as the host's (D line, or `an NMI found Linux CPU` once held). Write M last: it arms them ([NMIs in a host call](#nmis-in-a-host-call)). |
| `beringia_xnu.ko dump` (write) | the thread dump above: `1` kernel stacks, a process name or `*` also user stacks, `peek:PID:ADDR:LEN` user memory. |
| `beringia_xnu.ko fb=WxH` | the boot framebuffer (default 1280x800, `""` none), `/dev/beringia-fb`. |
| `beringia_host.ko carve=BASE:SIZE[,BASE:SIZE...]` | physical RAM for XNU (reserved with `memmap=`). |
| `beringia_host.ko trace=PATH` | also append log lines to this file. |
| `beringia_host.ko selftest=N selftest_cpus=M` | run the world-switch self-test (no XNU needed). |
| `beringia_xnu.ko kernel=PATH` | the kernel Mach-O to load (default `/lib/firmware/beringia/kernel`). |
| `beringia_xnu.ko ramdisk=PATH` | a memory-disk image for memdev (`pmd0` + `rd=md0`). |
| `beringia_xnu.ko disk=PATH` | a raw host file used by BeringiaDisk (block unit 0); opened read/write when possible, otherwise read-only. |
| `beringia_xnu.ko boot_args="..."` | XNU boot arguments. Default `-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1` (`cpus=N` would cap XNU below `ncpus`). |
| `beringia_xnu.ko linux_cpu=N` | which Linux CPU runs hosted CPU 0 (default 1); hosted CPU *i* runs on Linux CPU N + *i*. |
| `beringia_xnu.ko ncpus=M` | how many hosted CPUs (default 1, at most 64; Linux CPUs N..N+M-1 must be online). `beringia boot` passes `BERINGIA_NCPUS`. |
| `beringia_host.ko statecheck_us=1000` | (default; writable) the state safety net reads the MSRs it guards at most once in this many microseconds on a CPU, and once more when the CPU's run ends; 0 reads them at every foreign-world exit. Under a hypervisor each read leaves the guest (about 0.3 us on Hyper-V, `tools/perf/hvcost.sh`). An MSR Linux never writes once it runs is compared with its value at the CPU's start, so a change is found at the next check wherever it was made; IA32_DEBUGCTL and the PMU controls, which Linux writes itself, are compared within the round trips that check (`native/linux/host/arch/x86_64/world.c`). |
| `beringia_host.ko idle_poll_us=0` | (default; writable) an idle hosted CPU polls for up to this long for a wakeup before it sleeps in Linux, the window adapting per CPU as KVM's halt polling does (`native/linux/host/cpu.c`, `bh_idle`); its cost shows as busy time in Linux. |
| `beringia_xnu.ko stats_timing=0` | (default; writable) 1: also time every host call in the loader, by kind, and count the forwarded Linux vectors, in a line for all CPUs every `stats_secs` (`xnu: handling, all CPUs, ...`, `xnu: forwarded vectors, ...`); with XNU's `beringia_hcstats=1` (hosted patch 0063: `BERINGIA hc N KIND: ...`, the round trips XNU sees) `tools/perf/hcstats.py RUN_DIR` gives each kind's world-switch cost. |
| `beringia_xnu.ko stats_secs=30` | (default; writable) every 30 s one line per hosted CPU: the share of the time it gave back to Linux in `BERINGIA_CALL_IDLE` and its host calls a second by kind (`xnu: cpu N: 30.0 s, idle 92.4% (412/s), timer ...`; `native/linux/loader/cpustats.c`); 0: none. |

## Recovering a wedged WSL VM

If WSL stops responding (an XNU or world-switch bug can wedge the guest), restart it from Windows with the one restart
path (next section), forced:

```powershell
& $env:USERPROFILE\xnu-work\beringia.exe wsl restart --force --reason wedged
```

`--force` is `wsl --shutdown --force` (plain `--shutdown` can block forever on a stuck instance). During an armed run the watchdog shuts the VM down for you, after saving the
evidence (below), and runq-service restarts it. Afterwards, read the run directory (the console log first), then boot
again.

Do not try to free a stuck `rmmod` by taking a Linux CPU offline (`/sys/devices/system/cpu/cpuN/online`): with that
CPU's timer dead (a lost timer interrupt, run `20261201-111713`), the offline itself hung and WSL stopped answering
until the watchdog ended the VM.

## Restarting WSL and the console log

The host-side console log (`.wslconfig` `debugConsoleLogFile`, here `%USERPROFILE%\xnu-work\logs\wsl-console.log`) is
one file. WSL opens it at every VM start with `OPEN_ALWAYS` and `FILE_APPEND_DATA`, shared for reading and writing but
not for deletion, and never truncates or rewrites it (microsoft/WSL `src/windows/service/exe/WslCoreVm.cpp`,
`WslCoreVm::Initialize`; on this machine a `DELETE` open of the live log is a sharing violation and a `FILE_WRITE_DATA`
open is not). So it is not started again when the VM starts or crashes: from 2026-11-26 to 2026-12-07 it grew to 2.9 GB
over 120 Linux boots. It can only be renamed while the VM is down, so it is rotated at our own restarts, all of which go
through `beringia.exe wsl restart` (`crates/winhost/src/restart.rs`; `beringia.exe watchdog install` copies the program
to `%USERPROFILE%\xnu-work\beringia.exe`, a Windows disk, so that it runs while WSL is down):

1. `wsl --shutdown` (`--shutdown --force` after 90 s, or when the VM is still up half a minute later, or at once with
   `--force`), then the VM's `vmmemWSL` process gone (exit 1 if it stays);
2. up to 60 s for the watchdog to save and disarm armed runs (it copies their part of the log when their VM goes);
3. the log renamed to `wsl-console-<yyyyMMdd-HHmmss>.log` next to it. Not when it is still in use or a run is still
   armed: then a warning, no rotation, and the restart goes on;
4. `wsl -d Ubuntu-24.04 -- true` (exit 2 if it fails), and a check that WSL made a new `wsl-console.log` and writes to
   it (exit 3 if not);
5. only then, with WSL up and only after a restart that worked, the archive: only the newest rotated log stays on C:,
   older ones go to `E:\beringia-archive\console-logs\`. A copy is written through (`FILE_FLAG_WRITE_THROUGH`, then
   flushed to the disk) and checked by its size and by a SHA-256 read past the Windows cache (`FILE_FLAG_NO_BUFFERING`:
   E: is a USB disk with write caching, and a read-back from the cache would not show that the bytes reached it); only
   then is the C: file deleted. It stays on C:, with a warning, when `E:\beringia-archive` is missing, a copy differs,
   or 600 s pass (`--archive-seconds`); nothing is copied with `--no-archive` or while
   `%USERPROFILE%\xnu-work\console-archive.hold` exists (its first line, the reason, is logged): create that file to
   keep the restarts off E:. `beringia.exe wsl archive-logs` is this step alone.

Its log is `%USERPROFILE%\xnu-work\wsl-restart.log`; exit status 0 (warnings in the log), 1 the VM did not go down, 2 it
did not start, 3 no new console log. runq-service (`r0/runq`) runs it, with
`--no-archive`, for its automatic restart after a wedge and, with `--if-down` (nothing while the VM runs, no shutdown when it
is down), whenever it finds the distribution down and starts it again: after a crash, or after the watchdog's
`wsl --shutdown --force` on a hang. Then it starts the archive apart (`wsl archive-logs`), without waiting for it, so that
WSL never waits on E:. A VM that resets by itself (a panic, `panic=-1`) and is started again at once by some `wsl.exe`,
before runq-service sees it down, is not rotated there: it goes on appending to the same file, and the next rotation
takes those bytes with the rest. Without `wsl2.debugConsoleLogFile` in `.wslconfig` there is no log, and the restart only
shuts WSL down and starts it. `crates/winhost/tests/restart.rs` tests the restart with a stand-in `wsl.exe`, VM and
clock; `crates/cli/tests/windows.rs` runs `beringia.exe` itself with a stand-in `wsl.exe` (`cargo xtask test-windows`).
Until 2026-12-14 this was `scripts/run/wsl-restart.ps1` (Windows PowerShell), with the same steps, files and lines.

A run's copies of the log hold only its own bytes: since `b13d9a9` (2026-12-07) the watchdog copies only the run's
part (see [The watchdog](#the-watchdog)), and `beringia console-check`, run by `beringia experiment` at the end of a
run, writes `console_check=ok` or `console_check=FAIL ...` into `meta.txt` (a watchdog copy over its 64 MB cap, or
another run's begin marker of the same instance before the run's own in `console.log`).

Runs from before `b13d9a9` held whole copies of the log, 2-3 GB each. On 2026-12-07 all 119 such copies of 100 MB or
more were cut down: the 11 in C:'s runs directory (30,036,819,286 bytes freed) and the 108 in `E:\beringia-archive\runs`
(224,977,576,815 bytes freed; 2,615,348,415 bytes kept there). A copy is cut only if it is byte for byte a prefix of the
log (the SHA-256 of the whole file against that of the log's prefix of the same length; all 119 were); it then keeps
only the bytes that no smaller copy has, so that each byte is kept once, in the copy of the first run that had it, and
the kept bytes of all 119 join up from byte 0 to byte 2,815,461,811 of the log. Its first line,
`beringia-dedupe: ...`, says which bytes of the log the file holds (with their SHA-256 and the whole copy's), in which
run's copy the bytes before them are, and where the log went; a copy of the same size as an earlier one keeps only that
line. A line number in such a file is the old one less the lines before its first byte, plus one. Every cut copy is in
`E:\beringia-archive\console-logs\run-console-dedupe-20261207.tsv`. The log itself (rotated by `wsl-restart.ps1` at
17:52 that day; `wsl-restart.log` names the file) still holds all of these bytes.

## The watchdog

`beringiad.exe` (`crates/winhost`; started at logon by the scheduled task `BeringiaWSLWatchdog`, as the user; until
2026-12-14 `scripts/run/wsl-watchdog.ps1`, whose files and log lines it keeps) protects **armed runs** only:

- `beringia boot` arms it by writing `$BERINGIA_WIN_DIR/run/armed` (run id, instance, run directory, distro, expiry, stop
  script; instance 1 writes `run1/armed`) just before it loads the modules (and disarms it again if loading fails); `beringia stop --run` disarms it, but only once both
  modules are really unloaded.
- **expired** (after `BERINGIA_WATCH_MINUTES`): the watchdog runs the run's stop command (`beringia stop --run`) itself (as root, an orderly
  unload) and then disarms. It must: its 10-second probes are what keep an otherwise idle WSL VM running, and once
  they stop WSL shuts the VM down within a minute or so, which would kill a still-running XNU with its disk image
  mounted read-write. `beringia stop --run` finds an expired run's directory through `$BERINGIA_WIN_DIR/run/last`.
- While nothing is armed it never runs `wsl.exe`, so it neither keeps the VM alive nor starts it again after a crash;
  it only reads the console log's length every poll, which is where the next run's part of the log begins.
- While a run is armed it polls every 10 s: it copies the run's part of the host-side console log into the run
  directory (below), checks that
  the WSL VM is alive (the `vmmemWSL` process, with the same id as when the run started) and that the distro answers
  `wsl -e true` within 20 s. It checks the VM rather than `wsl --list --running` on purpose: WSL stops an idle
  distro after a few seconds while the VM, and XNU in its kernel, keep running.
- **vm-exited** (VM process gone or replaced, typically a panic with `panic=-1`): evidence saved, run disarmed.
- **hang** (no answer three polls in a row, about a minute and a half): evidence saved, then
  `wsl --shutdown --force` (this kills all WSL distros), run disarmed.
- It watches every marker (`run/armed`, `run1/armed`) as a run of its own: each is mirrored and expires on its
  own, and its stop command runs with its `BERINGIA_INSTANCE`. A dead or hung VM is an incident of every armed run (each
  run directory gets the evidence), and the VM is shut down once. Tested with `--dry-run --once` on markers in a scratch
  `--state-dir`: an expired instance 1 run disarmed while instance 0's stayed armed, and a simulated hang made an
  incident in both run directories.
- Evidence: `incident-*.txt`, `console-*.log` and `watchdog-*.log` in the run directory. The watchdog's own log is
  `%USERPROFILE%\xnu-work\beringia-watchdog.log` (state changes and incidents only).
- **Console copies.** The console log covers the VM's whole lifetime (2.8 GB on 2026-12-07), and until 2026-12-07
  every armed run got all of it, twice after an incident. A run directory now gets only the run's part: the bytes
  from the log's length at the last poll that read it before the run was first seen, so before `beringia boot` armed it (a
  poll that cannot open the log keeps the length it had). Each run has its own offsets, saved next to its marker
  (`run/watchdog.state`, `run1/watchdog.state`): a restarted watchdog goes on where it was, and a run whose VM changed
  meanwhile is a vm-exited incident. In the run directory:
  - `console.log`: the run's part, appended per poll and never rewritten, up to 64 MB (`--console-cap-mb`), then a
    `beringia-watchdog:` note line with the byte to go on reading from in the host-side log;
  - `console-<time>.log` (an incident): the run's part, its last 64 MB if larger (the panic or stall is at the end);
    for a hang that went on printing past 64 MB, 32 MB from 16 MB before the last poll that got an answer, a note line,
    and the last 32 MB. `incident-*.txt` gives the run's part (`console_log_part`) and the bytes copied
    (`console_log_bytes`);
  - `console-tail.log`: a run past 64 MB that ended in order (`beringia stop --run`, or expired): the last 64 MB that `console.log`
    lacks;
  - `console-before.log`: a run armed before the watchdog started, with no saved offsets: the log's last 64 MB when the
    watchdog took it over (`console.log` begins there, with a note line).

  The log is known by the last 4 KB copied: when they are gone or differ, the log is a new file (`beringia.exe wsl restart`
  rotated it and WSL made a new one at the next start), and the copy goes on from the new log's byte 0 after a note
  line. A copy counts only the bytes that reached the file (a log that shrinks,
  a full disk), so nothing is copied twice. 64 MB: a run's part measured 0.2 to 8.7 MB in 21 of 23 consecutive runs
  from 2026-12-05 to 12-07 (the growth of the log from one run's copy to the next; 58 and 146 MB for the two with the
  most output between them), and the experiment entry's `console-run.log` was 2.1 to 7.3 MB, about 1 MB a minute: 64 MB
  holds such a run's whole part even over the default 60-minute armed period, and for an incident far more than the
  panic, the RCU-stall or soft-lockup backtraces and the lines that led to them. `crates/winhost/tests/watchdog.rs`
  checks all of this on a stand-in log (and, on Windows, the real sharing rules).

```powershell
# install or update: ends a running beringiad.exe, copies beringia.exe and beringiad.exe to %USERPROFILE%\xnu-work,
# registers the logon task and starts it (`status` shows the task and the process, `uninstall` removes both)
.\beringia.exe watchdog install
# try it without consequences (a simulated hang; never shuts WSL down). One beringiad runs at a time: end the task's
# first (schtasks /End /TN BeringiaWSLWatchdog). It has no console: read its log file.
& $env:USERPROFILE\xnu-work\beringiad.exe --dry-run --probe-command 'sleep 60' --probe-timeout 3 --poll-seconds 2
```

`cargo xtask windows` builds both into `$BERINGIA_BUILD/windows`; run `beringia.exe watchdog install` from a Windows
path (copy the two programs out of `\\wsl.localhost\...` first if Windows refuses to start them from there).
