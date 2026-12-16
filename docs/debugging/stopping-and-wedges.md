<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Stopping a run, wedged CPUs and NMIs

How a run ends, what happens when a hosted CPU does not come back, and NMIs that arrive in a host call. Part of [the debugging guide](../debugging.md).

## Stopping a run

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

## The run-time wedge watch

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
| `xnu: cpu N: diagnostic NMI: it was at kernel\|user ADDR` (D) | the loader claimed one (`bh_cpu_claim_diag_nmi`): where XNU was; XNU goes on. An `0xffffff80…` address is XNU's (`beringia debug symbolize KERNEL --slide 0x20000000`), an `0xffffffffc…` one the host's (`/proc/kallsyms`). At most three a second per CPU (below). |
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
  `2c36ea6`). Host call 1199 is CPU 0's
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
  NMI-safe since `2c36ea6` ([NMIs in a host call](#nmis-in-a-host-call)).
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
B was seen in run `20261207-162831` ([current-issues.md](../current-issues.md), the wedge row). Verified only by reading
the code so far: N′, L, the `no longer watched` line, and a diagnostic NMI that found Linux at the watch's last tick
before a stop (the stop reports it); the self-test (`selftest_wedge`, `selftest_boot_idt`, `selftest_restart`, each
with `wedge_nmis=3`) and the run above cover the rest.

## NMIs in a host call

A hosted CPU takes NMIs at any time: the host's (the stop's recall, the watch's diagnostic NMIs, `debug_early_nmis`) and
Linux's own (a backtrace request after a stall or a soft lockup, perf). In XNU they enter XNU's hosted NMI path
(hosted 0068, above), which forwards each in a host call (`FORWARD_IRQ` 2). Until 2026-12-07 the host-call path itself
was not safe against them (`native/linux/host/arch/x86_64/world_asm.S` at `88cb73f`):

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

Run `20261207-123157` hit the first window (above). Since `2c36ea6` a host call (`bh_round_trip`) has two commit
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
at four points of a host call ([Useful module parameters](../debugging.md#useful-module-parameters)): 1 after the call's number,
arguments and stack pointer are stored, 2 after the switch back before they are read, 4 in the switch to Linux on
Linux's CR3 with XNU's CS, 8 in the switch back on XNU's CR3 with Linux's CS. A software NMI goes through the IDT as a
real one does but does not block NMIs. `selftest_nmi=N` checks the four points without XNU.

- Before (host `6b11b47`, `red3d.sh` in `$BERINGIA_WORK/evidence/wedge-t3d/`). Run `20261207-162150`: one
  software NMI at point 1 of XNU CPU 1's next host call. Its D line is at `bh_dbg_nmi+0x70`; then 302 `Linux's NMI,
  forwarded` lines at that address in 0.32 s, each followed by Linux's `NMI: PCI system error (SERR) ... Dazed and
  confused`: the outer call ran as the nested call's `FORWARD_IRQ` 2, again and again (run `20261207-123157`'s
  pattern). The stop ended it, each round being a host call. Run `20261207-163213`: one at point 2. CPU 1 made no host
  call any more (the watch's A line 3.2 s later), its three diagnostic NMIs found it at `bh_dbg_nmi+0x72`, and the
  stop's recall brought it back. (The injection's own call frame is on the transition stack
  there, which the nested call reused, so the loop goes through the helper's `ret`; with a real NMI the outer call
  would take the nested call's `BHW_X_RSP` instead: a loop either way.)
- After (`2c36ea6`, `fee3267`, `3c39d9a`; `green3d.sh`, same directory). Runs `20261207-163818` and `20261207-164605`:
  700 software NMIs each at the four points (200 into CPU 1's host calls, 400 into every CPU's, then 100 only into host
  calls that forward an XNU NMI, while `debug_early_nmis=300` sent real NMIs into XNU on every CPU), every one held and
  claimed (`0 not claimed`). Real NMIs landed in the switches too: the runs held 1,159 and 971 in all, 459 and 271 more
  than they injected, the last of them at `to_linux+0x17f`, `to_linux+0x1bc`, `to_linux+0x28`, `to_linux+0x194`,
  `bh_round_trip+0x117` and others. (Run `20261207-163818` and the first self-tests ran the uncommitted tree that became
  `2c36ea6` and `fee3267`; run `20261207-164605` ran `3c39d9a`.) `debug_early_nmis`' 1,200 were
  all claimed, `wedge-check.sh 1` passed, and the stop's recall brought CPU 1 back; no `Uhhuh`, F line, soft lockup or
  stall. The self-tests `selftest_nmi=2000` (2 CPUs) and `selftest_nmi=4000` (4 CPUs, with a wedge and sleeps) held
  and claimed every one (the run queue's logs of jobs `wedge-3d-nmi-st` and `wedge-3d-nmi4-st`, 2026-12-07 16:35 and
  16:36, in `$BERINGIA_WORK/runq/logs/`).
- 3c's first configuration again, `debug_early_nmis=20000` on every CPU from insmod (runs `20261207-163942` and
  `20261207-173048`, `v13d.sh` in `$BERINGIA_WORK/evidence/wedge-t3d/`): 80,000 NMIs each, 8,400-8,800 of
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
  2026-12-07 18:37 and 18:38, in `$BERINGIA_WORK/runq/logs/`).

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
[research/m5-userspace-bringup.md](../research/m5-userspace-bringup.md).
