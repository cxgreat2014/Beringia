<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Current implementation issues and open work

The open problems of Beringia, each with the evidence that exists for it. The table keeps two kinds of statement
apart: facts checked again on 2026-12-07 against something that exists (a run's file, a `file:line`, a commit), and
what earlier notes say but nobody re-checked (未核实的说法). A problem with a plan names it. What works is in
[../README.md](../README.md) and [../ROADMAP.md](../ROADMAP.md), the pinned baseline run in [baseline.md](baseline.md),
the plan in [plan.md](plan.md), the architecture in [architecture.md](architecture.md).

- A run is `/mnt/c/Users/solar/xnu-work/runs/<id>/` ([ADR 0012](adr/0012-trees-branches-and-run-locations.md)); a display
  acceptance run also keeps evidence in `/home/solar/beringia-work/acceptance/display-<time>/` (before 2026-12-12:
  `/home/solar/beringia-work/p1/evidence-<time>/`, where the earlier ones still are).
- A run id that is not in the runs directory is listed, with where it is, in [runs-archived.txt](runs-archived.txt);
  most such runs are archived whole in `/mnt/e/beringia-archive/runs/<id>/`. Those from before 2026-12-04 were found
  on D: on 2026-12-07; what rests on them (screenshots, e2e results, console) is as recorded then and was not
  re-checked.
- The work log of 2026-12-04..05, whose conclusions nobody re-checked, is
  [research/2026-12-04-06-worklog.md](research/2026-12-04-06-worklog.md). This file before the 2026-12-07 rewrite (the
  2026-12-01 status table, the problems fixed since and their root causes, the old next steps):
  `git show ca23fc5:docs/current-issues.md`.

## Open problems (2026-12-07)

| 问题 | 已核实的事实（证据） | 未核实的说法 | 对应计划 |
|---|---|---|---|
| **A shutdown now and then stalls in the kernel before the disks are synced: IOFramebuffer's handling of the paging-off message waits on a gate** | Of the 36 shutdowns in the runs of 2026-12-14 and 2026-12-15, four did not halt and were escalated, then unloaded as they were: runs `20261214-114758`, `20261214-210946`, `20261215-012340` and `20261215-032444` (the warm-up's third boot in the migration step 6 job, its `stop-3.log`: "XNU did not halt in time"). launchd got to "Will be calling reboot(2)" and "launchd quiesce complete"; in three of the four the kernel's last lines are `IOConsoleUsers: … sm 0xe0000255` and IOFramebuffer's `GTrace synchronization point`, and never `PMRD: PagingOff all drivers took`: `IOPMrootDomain::handlePlatformHaltRestart(kPEPagingOff)` → `applyToInterested(gIOPriorityPowerStateInterest, …)` (xnu `iokit/Kernel/IOPMrootDomain.cpp:5960-5978`) did not return. IOFramebuffer::systemPowerChange for 0xe0000255 takes the system work loop's gate and then each framebuffer's (decompiled IOGraphicsFamily `IOFramebuffer__systemPowerChange.c`; `IOGraphicsWorkLoop::timedCloseGate` is a plain `closeGate`). XNU stays alive meanwhile (BeringiaDisplayPipe's 10-s counters go on). In the good shutdowns `syncing disks` comes after the paging-off step, so a stalled one ends unsynced. IOGPU's priority handler returns at once (`IOGPU__powerNotification.c`). | Which thread holds the gate, and what it waits for. Since 2026-12-15 (`2a88459`, the hosted patch's thread dump from a thread call under `tasks_threads_lock`, so with eight CPUs too) `beringia stop` asks for every XNU thread's stack when the shutdown does not halt in time and writes it to the run's `stall-threads.txt` before the escalation; the stall did not recur in the six shutdowns since (runs `20261215-041817`, `-042820`, `-043059`, `-043408`, `-044808`, `-045733`). Whether launchd's shutdown stall report, made in many good shutdowns too, is related | — |
| **The borderless mode in the user's own try: a quick drag was not carried, a shutdown inside macOS left the window, the drag was slow with trails** | Run `20261215-023247` (main `dfe2641`, `display.mode borderless`). The agent's log (`/var/tmp/org.beringia.displays.log`) has `carry 50: window 50: no AX window with its frame` twice: Finder's own window frame lagged WindowServer's under a quick drag, the AX frame match (2 points) failed, the window stayed across display 1's edge and its part on display 2 was drawn from the Windows screen's left. After Apple menu → Shut Down the kernel log has `xnu: halt (0): the run ended itself`, the module stayed loaded with `state` = halted (`native/linux/loader/main.c:141`), and `beringia desktop`'s loop waited for the module to go. Fixed: the AX window by its window number (`_AXUIElementGetWindow`, `962bb97`), the desktop ends at the halt (`5af34ca`); `tests/acceptance/seamless.sh` gains `carry-finder`, `shutdown` and `rate1` (`ddf6a8a`). Checked on the machine on main (runq `20261215-051228`, `acceptance/seamless-borderless-20261215-051339/summary.txt`): carry-finder PASS (Finder carried to display 2), shutdown PASS (the desktop ended with the halt), display 2 at 115.3 frames/s, display 1 at 59.8. Still open: the drag's slowness and trails in the user's own use (below). The run gave no display 1 rate (the window's figures now carry one). During the try, builds and test runs went on on the same machine (02:37-02:56); the trace has 3 `no host call for 3 s` NMIs. | What made the drag slow and left trails: dragging measured 16-23 updates a second before (the Background section's tables), and the builds' share is not measured | `docs/superpowers/plans/2026-12-13-borderless-windows.md` |
| **beringia-gpud's WindowServer ring died in dzn while the VM's memory doubled** | runq `20261215-081418`, its borderless boot (run `20261215-083006`, evidence `acceptance/seamless-borderless-20261215-083004`): with redwindow animating on display 2, gpud says `ring 0: process 1283163 died of signal 11; the ring is dead`; the kernel, 08:32:12: `beringia-gpud[6560]: segfault at 0 ... error 6 in libvulkan_dzn.so[6c062,...]`, which addr2line puts in `dzn_buffer_get_bindless_buffer_descriptor` (Mesa `src/microsoft/vulkan/dzn_descriptor_set.c:1264`: a write through `out`, a mapped descriptor entry, from `dzn_cmd_buffer.c:3461` or `dzn_descriptor_set.c:1151`). The passive samples of the same job (`evidence/investigations-20261215-081632/samples.txt`): vmmemWSL's private bytes 19119 MB at 08:31:09, 40507 MB at 08:32:17 with a working set of 621 MB, Windows' free memory 764 MB; 18467 MB and 18511 MB free half a minute after the crash. After it every PRESENT of display 1 is answered UNKNOWN (`shown` stays 1950) and both displays fall to 0.2 frames/s. The first such crash in the 209 desktop logs kept. | What grows the VM's memory by 20 GB in a minute (dzn's allocations for display 2's rendering, or something else); why the descriptor entry is unmapped (an allocation that failed under the pressure, 未核实); whether the slow drag with trails of the user's try is the same | [combined investigations](superpowers/plans/2026-12-15-combined-investigations.md) |
| **A desktop window that never sees the relay's surface: the relay ends without an ACK** | runq `20261215-083826` (desktop logs `20261215-083831`), a boot a minute after the previous job's: the window opens the section (`section open: 268435456 bytes, 0 surfaces`) and never sees a surface; the relay publishes 79 frames, `acks=0`, `stalled=79`, `link_gone=1`, and ends; the window's display 1 stays at 0 frames, so it never sends the agent a layout (the borderless checks all SKIP). Windows' free memory was 5 GB or more. | Whether the window opened the previous relay's section, or what else keeps it from the surface | [combined investigations](superpowers/plans/2026-12-15-combined-investigations.md) |
| **WSL restarted by itself after 5.6 hours: the kernel could not open new hv_sock channels** | `wsl-console.log` before the restart of 2026-12-15 00:57: `page allocation failure: order:7` in `vmbus_alloc_ring` from `hvs_probe` every 30 s (kernel 6.18.58.1, uptime 20296-20356 s); the console log was not rotated (not a `beringia.exe wsl restart`); runq ran the job again after it. | That fragmentation is the cause of the restart, what restarted WSL | — |
| **The console channel reset once during the borderless acceptance** | The window's log in the run of runq `20261215-004715` (run `20261215-004828`): `beringia: the channel to macOS was reset (the macOS end restarted)` during a drag; chand kept its pid (launchd). A stress of a 6000-line stream beside 1095 short sessions did not reset it (run `20261215-005426`); not seen in the four acceptance boots after. | The cause (chand's log of that run was not kept; `seamless.sh` keeps it since `14d5b22`) | — |
| **The borderless windows' Accessibility grant is by path, not the MDM way** | `beringia desktop`'s image patch grants kTCCServiceAccessibility to `/usr/local/libexec/beringia/beringia-displays-agent` with `beringia image patch tcc-grant` (a row in the system TCC.db: client_type 1, no code requirement). tccd's MDM records carry Authorization, Identifier, IdentifierType (bundleID or path) and CodeRequirementData (`ghidra-dump/tccd/TCCDMDMPolicyOverride__updateDatabaseForPolicyAuthorizationRecord_service_.c:73-95`). The path grant works: the geometry boots' probe moved windows through AX with it (runs `20261214-232734`, `20261214-233716`). | Where tccd reads the MDM records from (the dump has no caller and no file path) | `docs/superpowers/plans/2026-12-13-borderless-windows.md` Task 7 |
| **A logout panics XNU: WindowServer's restart faults in IOAccelResource2::prepare** | Run `20261214-232734` (gpu-main `ef63a7d`, the borderless-geometry research session): `killall loginwindow` as root over the console channel; the new WindowServer (pid 1170) opened the accelerator (`Beringia2DUserClient: type 2 (plain client) for WindowServer`, selector 256 refused), then `Kernel trap ... type = 14=page fault`, CR2 `0xc`, panicked task WindowServer; backtrace `IOAccelResource2::prepare +0x1ad` <- `IOAccelDisplayPipe2::set_current_plane_resources` <- `IOAccelDisplayPipeTransaction2::make_flip_transaction` <- `IOAccelDisplayPipe2::submitFlipBufferTransaction` <- `wsaaWillExitDefer` <- `IOAccelDisplayMachine2::wsaa_will_exit_defer` <- `IOAccelDisplayPipe2::display_change_handler` <- `IOFramebuffer::deliverGroupNotification` <- `IOFramebuffer::setWSAAAttribute` <- `IOFramebufferUserClient::externalMethod` (console.log lines from 15327.597). Four virtual displays of the research probe had been released a few seconds before (r0/scratchpad/sdd/2026-12-13-borderless-windows/geo/findings.md item 7). | That a plain logout panics without virtual displays too; that the flip's NULL resource is the display pipe's plane left from the first WindowServer (CR2 0xc = a field of a NULL resource) | Customers log out and WindowServer can restart after a crash: needs the reverse source of `IOAccelDisplayPipe2::set_current_plane_resources` and our framebuffer's WSAA path read before a fix |
| **tools/perf/frame-budget.py stops on a gpud log** | `python3 -I tools/perf/frame-budget.py gpud.log` ends with `ValueError: invalid literal for int() with base 10: '0[1635226]'` on the C daemon's log of display acceptance run `20261213-121958` (`/home/solar/beringia-work/acceptance/display-20261213-121957/gpud.log`) and `'0[1882663]'` on the Rust daemon's of run `20261213-141835`: a `BUDGET ... n=0` line run together with another process's line. `tools/debug/rates.py` reads both logs | Whether the lines are written in more than one write each or the reader should take them apart; since when: not checked | None |
| **The macOS cross build does not get past Vulkan-Loader** | 2026-12-13, `scripts/ci/macos-cross.sh` on tmp/sound `01fdf42`: CMake fails to regenerate `$BERINGIA_WORK/gpu/build/vkloader-darwin`, whose cache was configured from `/home/solar/Beringia/gpu/cpu-metal/scripts/darwin.cmake` (a checkout that no longer exists), then `update_deps.py` cannot run (the job's log `r0/scratchpad/sdd/2026-12-13-rust-migration/verify3/macos.log`). The kexts and the Metal plugin bundle build on their own. | That removing the stale build directory is all it takes | the Rust migration, step 8 (the Metal plugin) |
| **`scripts/ci/modules.sh` fails on this machine although the modules build** | 2026-12-13: all four modules built, and every one counted as failed for one warning, "the compiler differs from the one used to build the kernel" (`LINUX_KDIR` `/home/solar/w/src/wsl-kernel`; `verify3/modules.log` as above) | Whether CI's own kernel tree has the same warning | — |
| **A hosted CPU wedges while a run goes, and the VM resets** | Run `20261206-145440`: the last four of its 4,082 `console.log` lines (28,780,821 before the copy was cut down to the run's own bytes on 2026-12-07) are the `rcu_preempt detected stalls` report at 40832.92 s: Linux CPUs 2 and 3, each `(0 ticks this GP)`, `detected by 14, t=5002 jiffies`; no backtrace and no panic line follow. Its `trace.txt` lines 2-3, `cpu 1: prepared on Linux CPU 2` and `cpu 2: prepared on Linux CPU 3`, make the stalled CPUs hosted CPUs 1 and 2 (hosted cpu 3, on Linux CPU 4 by line 4, was not stalled); the directory holds `armed.vm-exited`. With `BERINGIA_FAILFAST` (default 1) `beringia boot:195-197` sets `kernel.panic_on_rcu_stall=1` and a 20 s stall timeout. When that run was made nothing watched a CPU while a run went: the recall's `bh_cpu_sample` is called only from `bh_cpu_stop_all` (now `native/linux/host/cpu.c:735`, `native/linux/host/cpu.c:782`, the call at line 835). Since `85a5d31` (2026-12-07) a run-time watch reports a CPU that stays in the foreign world with no host call for `wedge_secs` seconds (default 3, `native/linux/host/cpu.c:98`; the report line at `native/linux/host/cpu.c:365`); since `37c69b6` it also sends such a CPU up to `wedge_nmis` diagnostic NMIs (default 3, `native/linux/host/cpu.c:101`; the line at `native/linux/host/cpu.c:319`) and gives up one not claimed a tick later (`native/linux/host/cpu.c:293`). Since `16ecefb` the loader claims them and logs where XNU was, and logs the NMIs of Linux's own that reach XNU (`native/linux/loader/hostcalls.c:185-194`; since `098876c` at most three lines a second per CPU and kind, then a count). Run `20261207-033735` showed the chain on a wedge injected with `debug_wedge`: the report 3 s in, three diagnostic NMIs claimed at the spin, and the stop's recall after one NMI (`/home/solar/beringia-work/evidence/wedge-t3/live-20261207-033735/wedge-check.txt`, `after-stop.txt`). XNU's own NMI path was not valid on a CPU before its first switch to a user thread (CR3 loaded from a `cpu_shadowtask_cr3` still 0, `osfmk/x86_64/idt64.s:472-476` before hosted patch 0066), so `198ad38` made `wedge_nmis` 0 by default for a while. Hosted patches 0066 (`899ca29`, `patches/xnu/hosted/0066-an-nmi-is-safe-on-every-cpu-from-its-first-instr.patch`) and 0067 (`patches/xnu/hosted/0067-cpu-0-s-nmi-stack-is-valid-before-its-first-thre.patch`) make it valid from a CPU's first instruction on XNU's IDT, and 0068 (`patches/xnu/hosted/0068-an-nmi-returns-on-its-own-frame.patch`) gives a hosted NMI a path of its own on the NMI stack that returns on its own frame: the stock way back builds its frame at the top of the exception stack, over the frame or state of an entry or return the NMI interrupted (`osfmk/x86_64/idt64.s:719-809`, line numbers before 0066), and 0068 replaced the stock-path guards of 0066 and 0067. Run `20261207-044506` with `debug_early_nmis=3` (`27c764d`, 0066 only) put CPU 0's three NMIs into `kernel_bootstrap` and CPU 2's first before the root volume was mounted, all four provably before any user task; all twelve were claimed (five at user addresses), and the run reached the desktop and shut down orderly (`/home/solar/beringia-work/evidence/wedge-t3/green3b-20261207-044506/summary.txt`). Run `20261207-111959` (0067) put three NMIs into CPU 0 between `cpu_data_realloc` and its first thread, the case that faulted before 0067 (and, with 0067's first version, panicked in run `20261207-110516`): all three were claimed, and the run reached the desktop and shut down orderly (`/home/solar/beringia-work/evidence/wedge-t3/win-a-20261207-111959/summary.txt`). Run `20261207-123157` (0068, a boot without the display acceptance test) had 2,994 NMIs claimed, 7 of them in the entry and exit trampolines (one in `ks_64bit_return` on the exception stack), and no XNU panic; it then reset the VM when a diagnostic NMI landed in the host-call trampoline: 43,521 `Linux's NMI, forwarded` lines at that address (43,524 in all: the other three are the soft lockup's backtrace request at 437.476, forwarded by XNU CPUs 2, 3 and 1, `console.log:147601`, `:147603`, `:147606`), a soft lockup, the fail-fast panic (the console copy in its run directory). In that run XNU printed `Interrupt watchdog, cpu: 0 interrupt: 0xed` from 388.481 on (`console.log:13253`), the watch's diagnostic NMIs found CPU 1 in `mp_kdp_enter+0x2b0` (`:117412`), the backtrace request found CPUs 2-3 in `mp_kdp_wait+0x72` and CPU 1 in `mp_kdp_enter+0x3b4` (symbolized with `tools/debug/symbolize.py` against that run's kernel), and XNU printed nothing else: it was entering its debugger rendezvous for CPU 0, stuck in the host-call loop, without a panic line. Since `aa5c42a` the host-call path is NMI-safe (`docs/debugging.md`, "NMIs in a host call"): software NMIs injected into the old one (`debug_hc_nmi`, `cf7ed91`) reproduced the loop (run `20261207-162150`: 302 F lines at the injection's address in 0.26 s) and a wedge (run `20261207-163213`), and on the new one 700 of them at four points of a host call, 100 of them in host calls that forward an NMI, were all held and claimed, with 459 real NMIs held as well and `wedge-check.sh 1` passing (runs `20261207-163818`, `20261207-164605`). `wedge_nmis` is 3 by default again. Run `20261207-162831` (boot.sh, `BERINGIA_STALL_SECS=60`, host `cf7ed91`, before any injection) wedged by itself: XNU CPU 1 made no host call from 3 s after its start (`console.log:3960`), the watch's three diagnostic NMIs found it in `rtc_nanotime_read+0xc` and `mp_rendezvous_action+0x1a2`, `+0x18e` (`:3964-3968`), XNU CPU 0 stayed in Linux in its `CPU_START` host call for CPU 2 (`cpu 0: in Linux in one host call (nr 20)`, `:3959`) and CPU 2 never entered the foreign world (`cpu 2: in Linux in one host call (nr 0)`, `:3958`); the RCU stall's backtrace request found CPU 1 at `mp_rendezvous_action+0x1ae` (`:3977`) and the stall panic followed (`:4021`). The research record `docs/research/2026-12-08-cpu-wedge-cross-world-deadlock.md` reads that run as a ring across the two worlds: CPU 0's `CPU_START` host call slept in Linux in a log line's write to the trace file (the two `trace.txt` lines of 14073.78 s were written 62 s late, after the NMI lines), and CPU 1 spun in `mp_rendezvous_action` with interrupts off until CPU 0 would answer. A self-test reproduced delays on that path (`selftest_logblock`, `ba12bbb`: the longest line took 511 to 2977 ms in six rounds, the trace file on 9p); since `9e41f49` no line is written to the file on its caller's path (the same six rounds: 0 to 1 ms). The other host calls that sleep were read against XNU's waits (the record's table); the block I/O ones made 7,915 writes and syncs beside a CPU held 10 s with interrupts off, the longest 27 ms (`selftest_io`, `ba08a47`). On the fixed module nine boots (runs `20261209-073412`, `20261209-074641`, `20261209-075829`, `20261209-080428`, `20261209-082008`, `20261209-083259`, `20261209-084744`, `20261209-085426`, `20261209-090848`) started 27 secondary CPUs and 34 self-test rounds started 102 more (at most 473 us from the wake to the thread running), with no report from the watch while a run went; in two of the boots (`20261209-073412`, `20261209-080428`) the stop's recall brought back one CPU that had stayed in XNU after the halt, with one NMI On 2026-12-13 at a clean halt, run `20261213-200519` (the e2e test of step 3 of the Rust migration, eight CPUs, all checks up to `launchpad-scrolls` passed): after `xnu: halt (1): the run ended itself` at 772.16 s every hosted CPU left the foreign world but cpu 5 (Linux CPU 6), which stayed in XNU with no host call; the watch's three diagnostic NMIs found it at `_hw_lock_lock_contended+0xd2` and `+0xf6` (symbolized with `$BERINGIA_BUILD/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped` of 2026-12-13 07:13, the prelinked kernel's), spinning on a contended spin lock; at 793.56 s Linux's RCU reported CPU 6 stalled and `Kernel panic - not syncing: RCU Stall` followed, the NMI backtrace of CPU 6 in `bh_int_table` under `bh_reinject_irq` from `ldr_hostcall_body` (the console saved by the watchdog as the run's `console-20261213-201821.log`, lines 88640-88733). The cause: after XNU's halt every host call ends the run on its CPU except the one a diagnostic NMI brings, which returned to XNU (`native/linux/loader/hostcalls.c`, `ldr_forward`), and the stop's recall comes only with rmmod. Fixed in `ce8e608` (that host call ends the run too); `tests/host/halt-spin-check.sh 3` with `debug_halt_spin` failed before it (runs `20261213-211320`, `20261213-211856`: three diagnostic NMIs, the CPU stayed until the stop's recall) and passes after it (run `20261213-212336`: the first diagnostic NMI, 4 s after the halt, ended its run; evidence `/home/solar/beringia-work/evidence/halt-spin-green-202612132123/`). | Which state the two CPUs were in (interrupts off in XNU, the transition IDT, or a host call that never returned) is not known; why the panic never reached the console is not known (the plan's reading of the run; in run `20261207-123157` XNU sat in its debugger rendezvous, `mp_kdp_enter` and `mp_kdp_wait`, and printed nothing, which fits a panic or debugger entry that waits for a CPU that never answers, 未核实 for `20261206-145440`). Run `20261207-162831` showed the watch on a natural wedge (with a 60 s stall timeout); that CPU 0's `CPU_START` host call slept on the trace-file write is read from the order of `trace.txt`'s lines: the 62 s were not reproduced (the self-test's longest line took 3 s), and why a 9p reply is late while one CPU has interrupts off is not known. Other Linux work is not kept off the hosted CPUs: an isolated cpuset partition cannot be made from inside the distro's cgroup namespace, and on a host with no other load other tasks used 0.00 to 0.12 s of each hosted CPU in 218 s (run `20261209-090848`); under host load 未核实. That Linux's backtrace NMI, sent into an XNU CPU still before its first user thread, reset the VM in `20261206-145440` before any panic line is the Task 3 report's reading of the XNU source (patches 0066-0068 remove that window; not reproduced). That an NMI in an exception-stack window explains `20261206-145440` is 未核实 and unlikely: nothing sent XNU NMIs before its stall (no watch and no diagnostic NMIs yet; this WSL kernel has `nmi_watchdog` 0, and no F line appears in the 2026-12-07 runs before the knob's), and two CPUs stalled together. Linux's own NMIs go through the same gate as the knob's, so they take the same path in a host call (held, then handed to Linux); that one of them landed in a host call is not observed (未核实) Who held the lock cpu 5 waited for at the halt of run `20261213-200519` (perhaps a CPU that had left the foreign world holding it): not known; since `ce8e608` such a CPU no longer outlives the halt (next column). | `docs/superpowers/plans/2026-12-06-hosted-cpu-wedge-watch.md`, `docs/superpowers/plans/2026-12-08-cpu-wedge-cross-world-deadlock.md` |
| **VAIL / Z0: does the host share GPU objects with the guest (true zero copy)?** | Not on this machine today. The host's reply to `get_internal_adapter_info`, captured on 2026-12-12 with WSLg off by `tools/debug/vail-capture.sh` (an ordered rebind of dxgkrnl under `tools/debug/vail-probe.bt`): `ret=0 size=712 … w3=00000b78 vail_supported=0` (`probe.log` in `/home/solar/beringia-work/evidence/vail-20261212-032715/`; the bit is bit 2 of the word at offset 12, by the running kernel's BTF). In agreement with it, `ShareWithHost` was refused on 2026-12-09: `HRESULT 0xffffffff80070057`, and the kernel logged `Host failed to share object with host: -22 c0000001` (`share.txt` and `share-dmesg.txt` in `/home/solar/beringia-work/evidence/vail-20261209-121522/`). [research/2026-12-06-vail-recheck.md](research/2026-12-06-vail-recheck.md). | What decides the bit on the host (the Windows build, the GPU driver, a host setting), and whether another machine answers 1. | None needed: the display plan ([2026-12-09-display-frame-rate.md](superpowers/plans/2026-12-09-display-frame-rate.md)) does not depend on Z0. A capture after a host update needs WSLg off for the time of it. |
| **Display smoothness: 27-38 frames a second, where Route C asks 55 and the goal is 144** | Display acceptance run `20261209-115515` (main `42715da`, the warm golden image, 4 hosted CPUs, `beringia_metal=2`, 1280x800): `/home/solar/beringia-work/p1/evidence-20261209-115515/summary.txt:9`, capture-probe phase A, `avg_fps=26.8`; `summary.txt:14`, phase B, `avg_fps=36.8`. The next run, `20261209-120701`: 34.3 and 37.8. Route C's acceptance asks at least 55 frames a second for 60 s (`tests/gpu/route-c-e2e.py:409`). Every frame is shown: the run's last `FRAME` line in `gpud.log` reads `sent=8682 answers=8682 shown=8682 unknown=0 dropped=0`. Three causes were found and fixed on 2026-12-09, from 13.4 and 14.8 in run `20261209-101249` ([research/2026-12-09-display-frame-rate.md](research/2026-12-09-display-frame-rate.md)): dzn made and destroyed a 4 MiB D3D12 upload buffer for every command buffer (`ad41d27`); the display image was read back inside the daemon's serving loop (`09f55a3`, `bdf1ed9`); the Metal plugin kept several remote textures for one IOSurface and synchronized them through the surface's memory, on WindowServer's main thread (`c85dae8`, `42715da`). The limit now is WindowServer's main thread (`windowserver-sample.txt` of run `20261209-115515`, 1,909 samples): 742 in CoreDisplay's two `waitUntilCompleted` a frame (the host finishing the frame, then the scanout's readback), 464 in the window capture that the display acceptance test itself runs, 188 hashing every buffer a command buffer uses at commit (210,895 MB hashed for 342 MB changed in run `20261209-120701`, its last `XCM PERF buffers` line in `xcm-perf.log`) | What the host's `render_encoder_end` does in 110 us, 22 times a frame; that the 0.9 ms a readback into a new memfd costs over one into malloc'd memory is page faults; the frame rate without the display acceptance test's own capture load | [superpowers/plans/2026-12-09-display-frame-rate.md](superpowers/plans/2026-12-09-display-frame-rate.md) |
| **173 files lack an SPDX line** | 2026-12-15, `scripts/check-spdx.sh` on main: 173 missing (docs/research 36, crates/core 34, docs/superpowers 25, crates/app 23, native/linux 20, crates/cli 20, the rest 15; many are test fixtures and Markdown); two given theirs the same day (`tools/perf/hvcost/Kbuild`, `tools/repo/tree_inventory.py`). Before:  `scripts/check-spdx.sh` at `b3f9ccd` and after step 1 of the Rust migration: 76 missing (e.g. `tests/tools/test_wsl_logs.py`, `tools/docs/archive_runs.py`) | — | the Rust migration (the files move or go) |
| **mds crash-loops when a volume is mounted after the boot (recorded on the single-volume image; that image is gone since 2026-12-14: re-check on the container in the next boot)** | The run queue's log of job `20261202-024912-apps-674187` (`/home/solar/beringia-work/runq/logs/`) records `mds crash reports: 6`, the unified-log lines `Couldn't create MDSDisk for boot data disk ... whyFail:-3` and `*** Assertion failure in <private>, MDSDiskStorePolicy.m:608`, and ends `passed 3, failed 0, known 1`. The archived unified logs of runs `20261202-022914`, `20261201-233146` and `20261202-001845` hold the `MDSDiskStorePolicy.m:608` assertion line 10, 9 and 8 times (`zgrep -c`). On the 2026-12-03 container, with a Windows folder mounted, the log of job image-t22-validate7c-290105 (same directory; run `20261203-180149`) records `mds crash reports: 0`, `MDSDiskStorePolicy.m:608 assertions: 0` and the same mds pid (95) from 368 s to 861 s. The e2e's `KNOWN mds-crash-loop` result is gone: `tests/e2e/chrome-desktop.sh` fails an mds crash loop like any other (root-fix Task 5). The container builder was `tools/disk/build-container.sh` (root-fix Tasks 1-3; it built the golden `system.container.img` of 2026-12-07); since migration step 6 (`7ea9b25`, 2026-12-15) the image is built by `beringia image build` | The 10 assertions came within 11 minutes, with launchd's pauses growing (run `20261202-022914`); 8 and 6 crash reports (runs `20261201-233146`, `20261202-001845`); that job set the volume's role to Data; the cause is the boot volume group's missing Data volume (inferred: mds's code is DSMOS-protected and was not read); Spotlight's `ExternalVolumesIgnore` and a `nobrowse` mount did not help. The current golden with a share mounted: 未核实 until the root-fix plan's Task 7 | `docs/superpowers/plans/2026-12-07-system-image-root-fix.md` (the container as the one golden; Task 7 runs it with a share mounted) |
| **Network: WSL's own new connections stall while macOS runs; some sites time out from WSL** | Run `20261204-191706`, `trial/netprobe.log`: macOS's `en0` got 192.168.77.42 by DHCP from 192.168.77.1, pinged it and 1.1.1.1, and fetched Google, kernel.org, Baidu and YouTube over HTTPS directly, `http 200` each; through the reverse SOCKS proxy (`socks5h://192.168.77.1:1080`) three answered 200 and Baidu's name lookup timed out (`curl: (28)`). The baseline run `20261207-012709` passes `macos-dhcp-lease` (`e2e/result.txt:4`) and Chrome asked for `www.baidu.com` (`:23`). The trial script brings the network up by default and has the proxy switch (`gpu/dxg/scripts/ws-metal-trial.sh:31-32`) | WSL's own new TCP connections to the internet go unanswered for minutes while XNU runs and recover after it stops (runs `20261201-061639`, `20261201-064340`); the cause is the Windows host's path through a proxy's TUN adapter, not the VM's device (no TUN-off control was run, and macOS's traffic as the trigger was not measured); changing mihomo's `tun.stack` to gVisor ended WSL's missing SYN-ACKs (`docs/research/2026-12-04-high-refresh.md`, "WSL and mihomo TUN follow-up") | None yet |
| **A hosted CPU that does not come back after the halt** | The fix for the mechanism is in git: `0ee4198` (2026-12-01, a halt that hands every interrupt back to Linux, a stuck CPU recalled with an NMI). The baseline run `20261207-012709` halts cleanly: `clean-halt`, `modules-unloaded` and `linux-log-clean` pass (`e2e/result.txt:17-19`) | The failure that reset the VM in run `20261201-061639` was never reproduced; its cause (a forwarded vector left in service in a Linux CPU's local APIC) is inferred from that one failure; in run `20261201-111713` a recalled CPU also had vector 0x20 in service from before the halt | None (the wedge plan leaves the stop path as it is) |
| **Crash and exit loops** | Run `20261204-191706`'s `summary.txt`: launchd saw `com.apple.distnoted.xpc.agent` exit 14 times; the kernel was clean and there were 0 crash reports. The baseline run `20261207-012709`: `no-crash-loops` and `desktop-services-stable` pass, iconservicesagent 0 crashes (`e2e/result.txt:20`, `:24`) | Contradicted by the baseline: the old note that iconservicesagent restarts about 14 times a run because its Metal icon rendering fails (recorded before the Mesa patches); in run `20261207-012709` it has 0 crashes and 0 throttles (`e2e/result.txt:20`). Icon caches installed into a run's copy are rebuilt (run `20261202-000410`); distnoted's restarts are not analysed | None |
| **A WSL hang at the end of a ring run (once)** | None re-checked | In run `20261202-125610` the Windows watchdog's probes went unanswered three times and it shut WSL down while Linux ran; once in four ring runs; the cause is not known (a candidate: about 1.3 GB of console log per ring run written to `/mnt/c`) | None |
| **linux-apfs-rw oopses reading some compressed files** | None re-checked | Twice, in earlier boots of the VM, reading a file from a mounted run image hit `BUG: kernel NULL pointer dereference` in `apfs_compress_file_read_block+0x235`; no run directory recorded it | None |
| **The welcome screen's lettering, and Language Chooser without Metal** | None re-checked | The welcome screen draws its background but not the "hello" lettering; with `beringia_metal=0` Language Chooser's two windows stay black (runs `20261128-234915`, `20261129-000123`). Both are skipped by the desktop configuration (`image patch gui-user` marks Setup Assistant done) | None (low priority) |
| **Share-menu icons of Notes, Freeform and Reminders** | None re-checked | Still blank after the Mesa patches (recorded with the icons fix on 2026-12-01, no run named); what iconservicesagent logs for them was never looked at | None |
| **TextEdit's freeze** | None re-checked | TextEdit froze once (run `20261130-011526`), most likely in the same synchronous wait on iconservices that the Mesa patches ended; not tried again since | None |
| **Linux's pending softirqs on a hosted CPU** | None re-checked | Moving the VMBus channels off the hosted CPUs (`a70032d`) fixed the network, but anything else that lands on a hosted CPU's Linux CPU still waits for its softirqs until that CPU leaves XNU (run `20261201-050757`); a P6 follow-up | None (P6) |
| **`CSR_ALLOW_UNRESTRICTED_FS` stays (`csrActiveConfig` 0x6f): with SIP's file system protection on (0x6d), three things differ from a Mac; on hold** | The old image builder gave the System volume the SIP flags its own `rootless.conf` gives (`tools/disk/rootless.py`, `0303ca3`, removed with that builder in migration step 6; the native builder writes the flags Apple's archive gives, and 0x6d has not been tried on its images: 未核实; on the golden it built, sha256 `486dac20…`, the nine dyld cache files have `SF_RESTRICTED`). With 0x6d on that golden launchd maps the cache (no `not SIP-protected` line) and the system boots (e2e run `20261207-235719`, display acceptance run `20261208-012807`), but: (1) **the Data volume's SIP-protected locations get no flags from our build**: XprotectService `Rule path is not System Integrity Protected: /Library/Apple/System/Library/CoreServices/XProtect.bundle/…` and an "XProtect is damaged" alert, mobileassetd `The attempt to create data vault failed, path: /System/Library/AssetsV2/…, errno: 1` (run `20261207-235719`); on a Mac these locations come from `/System/Library/Templates/Data` with `SF_RESTRICTED` and `com.apple.rootless` (the system payload's FLG and XAT); (2) **our ad-hoc-signed `XnuCpuMetal.bundle`, copied into `/Library/GPUBundles` each run, is not loaded**: no process logs a line of it (0 in both 0x6d runs; 197 in display acceptance run `20261208-021740` at 0x6f), iconservicesagent logs `No Metal renderer available`, the e2e's Dock is not drawn, and in the display acceptance run WindowServer aborts 17 times in `CoreDisplay_CreateDisplayForCGXDisplayDevice` (it calls `CoreDisplay::CreateMetalDevice`, ghidra-dump CoreDisplay/_CoreDisplay_CreateDisplayForCGXDisplayDevice.c:173) and there is no desktop; (3) **the e2e's Chrome copy's helpers are refused @-path expansion**: 25 crash reports of `Google Chrome Helper (Aperitif Renderer)`, DYLD `Library missing`, `Library not loaded: @executable_path/../../../../Libraries/libaperitif.dylib … (security policy does not allow @ path expansion)`, code-signing flags 0x22013b11 (with `CS_RESTRICT`) and an empty team ID. The e2e: `passed 15, failed 6`. With 0x6f on the same golden: e2e `passed 22, failed 0` (run `20261208-000931`, its loader built locally at 0x6f), the display acceptance test with the desktop, the Dock and gpud's frames (run `20261208-021740`) | Which check refuses the bundle at 0x6d (Metal's own, AMFI's library validation, or the unprotected `/Library/GPUBundles`), AMFI's @-path rule and why this Chrome has an empty team ID, and WindowServer's assertion condition: 未核实 (AMFI, dyld and Metal's loader are not in the ghidra-dump; Ghidra drops the assertion's branch) | **On hold**: the user decided on 2026-12-08 "暂缓，保持 0x6f", no plan. What a resumption would do: `docs/research/2026-12-07-system-image-root-fix.md` §9.10 |
| **remote-run: metaltest on the remote device fails, on the CPU device it passes** | Run `20261207-204930` (root-fix Task 7, job `rootfix-t7-remote-167212`, the container golden; its `meta.txt` says `beringia_rev=c5239f3`, branch `tmp/rootfix-t7` before its rebase onto main), `remote/summary.txt`: the three CPU-device rounds (llvmpipe) end `0 failed`; the three rounds on the remote device, `Microsoft Direct3D12 (NVIDIA GeForce RTX 3060 Ti)` through xm2v-server on 192.168.77.1:17001, each report `compute status 4 mismatches` and, in the two render rounds, `getBytes 4096000 bytes ...; centre bgra 0 0 0 0, corner 0 0 0 0 -> FAIL` (3, 3 and 2 failed). The run itself booted to the desktop (`fb-240s.png`), kernel clean. `$BERINGIA_WORK/gpu/dzn/xnulinux/gpu/xnu-m2v-remote/xm2v-server` is dated 2026-12-05 06:46 and is not an artifact of `tools/build/artifacts.py`, so no gate rebuilds it; the bridge and the remote client had been rebuilt at that commit (job `rootfix-t7-build-b2-162398`), and `a4bfb7b`, `216ebb3` and `d80fe60` changed the xnulinux patches after 12-05. The last recorded pass: runs `20261201-102728`, `20261201-104554` (`docs/zh-CN/README.md:85`) | That the old server against the new bridge and client is the cause: not checked. Next: rebuild the server (`gpu/dxg/scripts/test-m2v-remote.sh`), run `gpu/dxg/scripts/remote-run.sh` again | None (ruling RF-7-1: outside the image root fix) |
| **tests/gpu/run.sh section 2b: capture-open's refusal of an unknown flag fails the check** | The run queue's logs of jobs `rootfix-t7-gputest2-441511` and `rootfix-t7-gputest3-450235` (`/home/solar/beringia-work/runq/logs/`; root-fix Task 7, the test module with the real `native/linux/host/gpu.c`): with a beringia-gpud with and one without the SIGBUS handler alike, `PASS capture-open: flags CAPTURE accepted ...` and `FAIL capture-open: flags 4: capture-open-test: flags 0x4: Invalid argument`; every other section passes. The check wants `open refused` in the client's output (`crates/gpud/scripts/test-loopback.sh:186-187`); `native/linux/host/gpu.c:128-129` answers an unknown flag with -EINVAL and the stand-in passes `bh_gpu_open`'s result on (`tests/gpu/kmod/gputest.c:203-208`) | Whether the client takes that -EINVAL as a transport error instead of a refusal, and since when the section fails (the capture ring came in `900d83c`): not checked | None (ruling RF-7-1) |
| **(Not needed any more: the user, 2026-12-15; not chased) Two instances at once: each 3.5 GiB guest is at critical memory pressure, and the e2e's Safari check fails** | In the two-instance test on the container golden (root-fix Task 7), `safari-loads-page` failed in all six instance runs: runs `20261207-210240`, `20261207-215908`, `20261207-221459` and their `-i1` (research `2026-12-07-system-image-root-fix.md` §8.12 has the per-run timeline from WebKit's own lines). Four were late: the page and the script's report came after the check had stopped its server at about 40 s. In run `20261207-210240` the load began only at +48.5 s and failed with `code=-1004` (cannot connect) because the server was gone; the other three reached the server at +29 s, +44 s and +49 s and requested the report at +70 s, +108 s or not before the server stopped. Single instance, run `20261207-203058`: page request +4.5 s, report +12 s. Two, `20261207-215908-i1` and `20261207-221459`, never started loading within 300 s: `loadRequest` at +66.5 s and +65.0 s, `Page (pid: N) did become unresponsive` at +73.9 s and +73.4 s, then no load, commit or recovery line. A diagnostic run with only the check's wait made longer (runs `20261207-224253` and `-i1`, copies of the tests in `/home/solar/beringia-work/evidence/image-root-fix/t7-safari-diag/`, not in git) got both reports, at +41.8 s and +78.4 s. What tells one instance from two is memory. Each guest has 3580 MB (one instance has 7164 MB; console `Physical memory`). Each guest was at `kern.memorystatus_vm_pressure_level: 4` (`NOTE_MEMORYSTATUS_PRESSURE_CRITICAL`, `bsd/sys/event_private.h:303`) in all four samples of the diagnostic run (`e2e/safari-diag-guest-{before,after}.txt`). Those samples show 1638-1800M in the compressor and 48-105M unused; the same run's ssh check (`two/result.txt`) shows 1717M/45M and 1630M/66M. A single-instance display acceptance run had 32K in the compressor and 299M unused (`/home/solar/beringia-work/p1/evidence-20261207-204257/guest-top.log`). launchd logged 197-200 exits with `JETSAM_REASON_MEMORY_IDLE_EXIT` (`bsd/sys/kern_memorystatus.h:281`) in each of the six runs, and none in the single-instance runs `20261207-203058`, `20261207-123444` and `20261207-105547`. Load and sys time do not tell one instance from two: the guests' load averages of 51-229 and 81-84% sys compare with 134.9 and 44-45% sys in the same single-instance display acceptance file. The host had about 16 GiB available and a load of about 10 | Whether the two runs that never started loading were late or hung: not checked. Whether the container image adds to the pressure: not checked. The old single-volume golden's two-instance run `20261203-131923` had 130 such exits (one run, no Safari check, on E:), so two instances were already short there; the container runs have about 50% more, and Spotlight now indexes since mds no longer crashes. Not measured. Settling it needs either the same two-instance test with the key on the tree before the root fix (old golden, old kernel), or each guest's memory by process on both images. What in the guests takes the memory, and how much each instance would need: not measured | None. Ruling RF-7-3 put this outside Task 7's blockers. Next: measure each guest's memory by process during the test, then decide between a larger share per instance (`BERINGIA_RAM_N`, docs/adr/0009-two-instances.md) and a lighter two-instance test |
| **Not tried yet** | None | Safari on an internet page without the proxy | None |
| **The launcher's command line has known defects** | Branch `feat/launcher` was merged as it stood on 2026-12-12 (`ac5b391`, the user's decision). Fixed since: `.github/workflows/release.yml` builds the runtime package with `cargo xtask release` and checks it (`--check`) where it had staged `tools/beringia` and two files of `scripts/lib` only (`a2d9fcd`); `beringia setup` ran on a new machine (the runtime distribution imported as `BeringiaTest`, uid 1000, from the KDK's disk image and Apple's update package alone) through every step to a sealed warm golden (runq jobs `20261214-115340` to `20261214-140141`, the warm golden sealed after three warm-up boots; each failure on the way fixed, `16a8664` to `5b2c725`: `r0`'s ledger lists them) and `beringia start --json`, as that user, reached its desktop in 27.6 s (run `20261214-142206`, in that distribution's `BERINGIA_WORK/runs`); `beringia doctor` compares the symbol versions the modules import with the running kernel's (`crates/cli/src/host_check/kcrc.rs`) and takes its paths from `scripts/lib/env.sh` as a run does; the boot's phases are reported when they are reached (`crates/cli/src/desktop/phases.rs`; run `20261212-043157`: kernel 2.8 s, windowserver 12.0 s, login 16.9 s, desktop 19.9 s after the modules, where the run's logs have the login at 18.7 s and the Dock at 19.3 s), where `desktop.sh` printed all five after a fixed 60 s; `beringia start --json`, `status`, a second `start` (refused) and `stop` ran on the machine (run `20261212-041733`). | Whether `beringia report` works: it has not run on a machine. Whether the `eval` of `beringia config env` in `scripts/lib/env.sh` is safe for every value a configuration file can hold (not reviewed). | [One-click launcher](superpowers/plans/2026-12-09-one-click-launcher.md), Tasks 4, 6, 8: each reworked up to a check on a machine. |
| **After the login every hosted CPU is busy: about 20 s on the current golden image** | The boot record (`docs/research/2026-12-12-boot-record.md`, sections 3, 5.1 and 9). On the golden image of 2026-12-12 (no `/usr/lib/libSystem.B.dylib` on the System volume, warmed to a fixed point) the four hosted CPUs stay above 90% busy until 35 to 45 s of guest time, 138 CPU·s on average (runs `20261212-072642`, `20261212-072920`, `20261212-073156`, `20261212-073430`); on the image before it, until 79 s and 294 CPU·s (six runs, section 6). What runs is some 800 program launches in the first 35 s and, after the login, about a hundred services and widgets at once (softwareupdated, secinitd, ReportCrash, localspeechrecognition, imagent, Spotlight; section 3.2). A thread of ordinary priority does not get a CPU in that time: in a spindump of the 45 s after the login the wallpaper extension's main thread was runnable and off the CPU in 299 of 557 samples (run `20261212-064319`), which is why Dock posts `com.apple.desktop.ready` 12 to 19 s after the login and loginwindow's 5 s wait for it always times out (section 9). | Which of those services could stay off on this platform (a product decision). Why a page fault costs what it does (24 to 38% of the kernel samples are in the fault path). What the remaining 5.5 to 6.5 ms of kernel time per launch are. Whether the desktop answers the user's input during the busy time. | [Boot speed](superpowers/plans/2026-12-08-boot-speed.md): the items of section 8 of the record, in its order. |
| **XNU panics at the shutdown in `is_ept_pmap` (`pmap.h:624`, `pm_eptp != 0`), once in 135 runs** | Run `20261213-050017` (a customer boot on the golden image of 2026-12-13): 46.8 s after the boot, `System shutdown begun: YES`, the task `heap` (pid 587) called `mach_vm_page_range_query`; `vm_map_page_range_info_internal` → `pmap_is_modified` → `phys_attribute_test` → `is_ept_pmap` found a pv entry whose pmap has `pm_cr3 == 0` and `pm_eptp == 0` (backtrace symbolized with the unstripped kernel). `pmap_create_options` sets one of the two and nothing clears them (`osfmk/x86_64/pmap.c:1693-1697`), so the pmap the pv entry names was freed or overwritten. No other run of 2026-12-12 and 2026-12-13 (135 with a console log) has it. | Who starts `heap` at the shutdown. How a pv entry outlives its pmap: a teardown race at the shutdown, or something of the hosted kernel's. | The work order, item 4 (the shutdown). |
| **Display acceptance rates below step 3's (window 36.0, probes 33.9/33.8; 38.0, 35.8/35.1 with the panel closed)** | Run `20261214-160759` (step 4 of the Rust migration, macOS 26.5.1 25F80, kernel `31ba86f9`, the control panel open and polling `beringia stats`): window median 36.0 over 333 s, capture probe 33.9 and 33.8. Step 3's run `20261213-203838` (25A353, kernel `e3ea48f1`): 42.0, 37.3 and 40.1. Run `20261214-093724` (25F80, kernel `31ba86f9`, before step 4): probes 37.2 and 36.0, the window's rate not logged. Run `20261214-193511` (step 5, same image and kernel, no control panel running): 38.0, 35.8 and 35.1, above step 4 and still below step 3 (probe A meets its threshold of 35.44, the window's 39.90 and probe B's 38.10 not) | That 26.5.1 (or its kernel `31ba86f9`) costs the frames: steps 4 and 5 changed only host daemons and the entries, and the panel's polling explains at most the 2 frames/s between runs `20261214-160759` and `20261214-193511` | A display acceptance boot of 25A353 on kernel `31ba86f9`, or of 25F80 on `e3ea48f1`, merged into the next boot that is needed anyway |
| **A hosted CPU that does not come up within XNU's 10 s ends the boot (four times so far: three times on eight CPUs, once on four beside a second instance)** | The fourth, 2026-12-15, run `20261215-045431` (`beringia start` in step 6's verification, eight CPUs, host load 1.81, nothing built beside it): `cpu 3: thread on Linux CPU 4 (9754439 us after the wake)` and XNU's `Failed to start CPU 03, rebooting...` at 14243.89; the e2e and display acceptance boots just before it on the same golden started all eight (runs `20261215-043408`, `20261215-044808`).  Run `20261212-154017`, the third recorded boot of the day on eight CPUs, 16 GB and Microsoft's kernel: its `console.log` has `cpu 5: start on Linux CPU 6 (thread was prepared)` at 1478.832813, `cpu 5: thread on Linux CPU 6 (10072622 us after the wake)` at 1488.889296 and XNU's `Failed to start CPU 05, rebooting...` at 1489.017847; in between the watch reports hosted CPUs 0 to 4 `in the foreign world and no host call for 3 s`, and its three diagnostic NMIs find them in XNU's kernel. The two boots before it on the same image started all eight (runs `20261212-153422`, `20261212-153720`). XNU starts a CPU with every running CPU held with interrupts off: `intel_startCPU` runs `start_cpu` under `mp_rendezvous_no_intrs` (xnu-12377.1.9 `osfmk/i386/mp.c:467`), and `start_cpu` waits `mp_wait_for_cpu_up(target, 100000, 100)`, 10 s (`mp.c:350-377`). The new CPU is a Linux thread that `bh_cpu_start` wakes (`native/linux/host/cpu.c`), and the thread ran on its Linux CPU in the instant XNU's wait ended. That is the ring of run `20261207-162831` again ([research](research/2026-12-08-cpu-wedge-cross-world-deadlock.md)): while the hosted CPUs sit in XNU with interrupts off, Linux's maskable interrupts do not reach their Linux CPUs, and Linux work that waits for one of them waits as long. A second time on 2026-12-13, run `20261213-194559` (the display acceptance boot of step 3 of the Rust migration, eight CPUs; the e2e boot just before it on the same image started all eight): `cpu 5: start on Linux CPU 6 (thread was prepared)` at 83178.77, then `cpu 5: in Linux in one host call (nr 0) for 3 s while running` at 83181.84 (its thread had run, and sat in a host call on Linux), the other five in XNU with no host call, `Failed to start CPU 05, rebooting...` at 83188.83. A third time on 2026-12-14, instance 0 of run `20261214-194900` (two instances at once, four CPUs each, instance 0 on Linux CPUs 1-4; instance 1 on 5-8 came up): `cpu 3: start on Linux CPU 4 (thread was prepared)` at 1947.62, `cpu 3: in Linux in one host call (nr 0) for 3 s while running` at 1950.27, CPUs 0-2 in XNU with no host call (their diagnostic NMIs at 1951.33), `Failed to start CPU 03, rebooting...` at 1957.69: the same picture as the second time. | What held Linux CPU 6: nothing shows where it was (the watch sends its NMIs to the CPUs in XNU, not to a Linux CPU whose thread has not run). The reading that it waited for an answer from the hosted CPUs (a cross-call such as a TLB flush) rests on the timing alone. How often it happens: one of the sixteen runs of 2026-12-12 with eight CPUs has the line; none of the twenty-one with four. The third is the first with four CPUs, and the first with a second instance running. | [Boot speed](superpowers/plans/2026-12-08-boot-speed.md), Task 5.0. |

Removed from the table on 2026-12-15:

- "The login on the warm image is still slow (launchd to the desktop about 35-40 s of guest time)": the desktop is usable
  about 18 s after the start on 26.5.1 (run `20261214-093724`, [ADR 0016](adr/0016-macos-26-5-1.md); kernel to desktop
  12.3-12.8 s in runs `20261214-092646`, `-092935`). What is left of boot speed is in the work order's item 22.

Removed from the table on 2026-12-14:

- "The OS and App cryptexes are not grafted" (2026-12-12). Since macOS 26.5.1 (25F80, [ADR 0016](adr/0016-macos-26-5-1.md))
  the golden image has the native layout: the System volume holds none of the cryptexes' files, Preboot holds Apple's
  signed `os.dmg` and `app.dmg` with their root hashes, trust caches and ticket, and macOS grafts them at boot
  (display acceptance run `20261214-044823`: Cryptexes/OS and App grafted, the dyld shared cache from
  `/System/Cryptexes/OS`).
- `ssh` out of macOS and Screen Sharing from Windows left the open work (the user, 2026-12-13).

Two findings of the same day, fixed, that were never rows: a run loaded the modules the tree had last built, not the
tree's (desktop runs skipped the build, and the loader's build had failed unseen since `3c72f83`; `1665d31`), so macOS's
TRIM had been answered with `-EINVAL`; with current modules it reaches the VHDX (run `20261214-091436`). And a CPU in a
disk request held up every TLB shootdown until its I/O ended (5.4 s of waiting in the first 30 s of a 26.0 boot, 21 s
on 26.5.1, whose compressed dyld cache frees kernel memory on every page-in); hosted patch 0075 (`e2fe9d1`) leaves
such a CPU out, as an idle one is (1.6 and 5.2 s; ADR 0016, "Evidence").

Removed from the table on 2026-12-12 because a run shows them fixed:

- "The customer entry refuses to start after a commit that changes only documentation" (2026-12-09; met again three
  times on 2026-12-12 and 13). `tools/build/manifest.py` compared the commit the artifact was built at with HEAD on
  top of each source's sha256, so any commit made every artifact stale. It now compares only what an artifact is
  built from (its sources, dependencies, builder and outputs) and records the commit for provenance; the registry's
  source lists gained what the builders source and the commit check had covered for (`scripts/lib/env.sh`, and for
  gpud `gpu/dxg/scripts/xnulinux.sh` with `patches/xnulinux`), and `tests/tools/test_manifest.py` holds every
  file a builder sources to them.
- "A live stackshot (spindump) freezes every hosted CPU and WSL panics" (found and fixed 2026-12-13; never in the table).
- "Three Control Center extensions crash after the login" (2026-12-12). The fix (`4789faf`, `com.apple.siriactionsd`
  no longer disabled) was already in the tree that warmed the golden image in use (`fe817cb`, its provenance): runs
  `20261213-022506`, `20261213-023006`, `20261213-024436` and `20261213-035826` on it have no report of
  `DisplayControls`, `ScreenshotControls` or `WindowManagerControlsExtension`.
- "Eight hosted CPUs start macOS no faster than four" (2026-12-12). Kernel traces put the critical path on WindowServer
  waiting for beringia-gpud: for its GPU device (a warm serving process, `37064cf`) and for NVIDIA's driver compiling
  its first pipelines (WindowServer's pipeline states made before it asks, `c8afef5`). On the same kernel, image and
  tree the desktop is usable 15.0 and 14.9 s after `desktop.sh` starts with eight CPUs, 17.1 and 18.0 s with four
  (runs `20261213-022506`, `20261213-023006`, `20261213-022622`, `20261213-022732`); a kernel trace of an eight-CPU boot
  has the desktop usable at 14.55 s of macOS's time, from 18.75 (runs `20261213-023113`, `20261212-201358`).
- "A customer start spends about 33 s on the disk before the kernel starts" (2026-12-12). Timing each step (`prep.log`
  in each run directory) put 28.9 of 32.2 s in the gate preflight, which read the whole 40 GiB golden image for its
  sha256 at every start; the disk work itself is under 3 s. The digest is now computed once per image
  (`tools/build/golden_digest.py`, `fea88f3`): the preparation takes 2.7 and 3.4 s, the desktop is usable 17.8 and 17.4 s
  after `desktop.sh` starts, from 46 to 52 s (runs `20261213-020905`, `20261213-021034`).
  The CPUs of a stackshot wait for each other with interrupts off; a CPU in a disk host call (34) waits for a Linux
  interrupt that the Linux CPUs under the waiting ones cannot take, so it never joined, and the Linux watchdog panicked
  WSL on an RCU stall (consoles of 2026-12-12 20:21 and 20:25: every CPU in `stackshot_aux_cpu_entry` or
  `mp_kdp_enter`). Hosted patch 0072 (`77a0a5b`) makes those waits yield to the host; the e2e check
  `stackshot-survives` (two spindumps during raw disk reads) passes in run `20261213-004204`.
- "The Launchpad (Apps) window goes away on a wheel scroll" (the user, 2026-12-09 and 2026-12-12; Spotlight aborted in
  AppKit's `PerfRegulatorStart`: `Failed to create performance regulator work interval (error 1)`, run `20261212-150620`).
  On macOS 26 AppKit asks for a `CA_CLIENT` work interval when a live scroll begins and aborts the process when it is
  refused. macOS 26.0's shipping kernel asks no privilege for that type (the 25A353 KDK's `kernel.development`,
  `work_interval_ctl`, CREATE2: type `0x30000000` and `WORK_INTERVAL_FLAG_UNRESTRICTED` skip `priv_check_cred`); the
  published xnu-12377.1.9 we build checks `PRIV_WORK_INTERVAL` for every type, and Sandbox's platform profile refuses it
  to any process without `com.apple.private.kernel.work-interval` (`beringia_privlog=1`, hosted patch 0069: "MAC policy
  Sandbox refuses privilege 1008", run `20261212-191556`). Hosted patch 0071 does as the shipping kernel (`866e12d`);
  the e2e check `launchpad-scrolls` passes in run `20261212-194352` (Spotlight alive after four wheel notches). Whether
  the click of 2026-12-09 was the same abort is not known (nothing was kept from then).
- "On the customer entry, the first injected click ends at the lock screen" (runs `20261209-154006`, `20261209-154559`,
  `20261209-155152`). It was not the click and not a lock screen. WindowServer ended and launchd started a new one, which
  shows the login window: run `20261212-133626` (a click on the desktop changes nothing; `open -a Notes` ends WindowServer
  two seconds later with `Metal failed to build compute pipeline | function=compute_average_luma` and
  `OS_REASON_COREANIMATION`). CoreAnimation asks the Metal device with `newComputePipelineStateWithDescriptor:error:`;
  `XcmBackendDevice` did not answer that form, so `_MTLDevice`'s own method handed the request to Apple's compiler, which
  has nothing for our functions and returned nil. `d686910` answers every form of a pipeline state request
  (`tests/tools/test_metal_device_selectors.py`). Run `20261212-141217` on that commit: the same WindowServer process
  before and after a click, `open -a Notes` and a click in Notes; Notes runs; no such line in the log.

Removed from the table on 2026-12-07 because git or a run shows them fixed (or no longer the path in use):

- The Dock's icons, and applications hanging on iconservices (the Share-menu icons and TextEdit follow-ups are rows
  above): the Mesa patches (`216e7ff`); the baseline run
  `20261207-012709` passes `dock-icons` (4535 colours in the Dock's strip), `chrome-share-submenu` and
  `desktop-services-stable` (`e2e/result.txt:10`, `:13`, `:20`).
- The wallpaper's fallback colour: the same run passes `desktop-drawn` with 13836 colours (`e2e/result.txt:9`).
- remotemanagementd's crash loop: `tools/disk/framework-links.py` was in git (until migration step 6: the native image has the update's own links); the same run passes `no-crash-loops`
  (`e2e/result.txt:24`).
- Two agents spinning on a missing Bluetooth service: `crates/image/src/settings.rs`'s `SPIN_AGENTS` disables them; the same run
  counts 173 failed lookups in all (`no-bluetooth-spin`, `e2e/result.txt:21`).
- Linux's network stopping while XNU runs on several CPUs: `a70032d` moves the VMBus channels
  (`beringia boot:274-286`); the same run passes `vmbus-off-hosted-cpus` (`e2e/result.txt:3`). Its softirq
  follow-up is a row above.
- The display pipe presenting nothing (T13): display acceptance run `20261206-025613` shows 2099 of 2099 frames (its `gpud.log`).
- WindowServer too slow on the CPU Metal device: the GPU runs put WindowServer on the remote device instead
  (`beringia_metal=2`, row "Display smoothness" above).
- "60 frames per second at 1920x1080" and "some sites time out from WSL" are folded into the display smoothness and network rows.

## Background (not re-checked)

Performance, Known limitations and Safety nets below were recorded on 2026-12-01..02 and were not re-checked on
2026-12-07; the runs they cite from before 2026-12-04 are archived on E: and were not re-opened. They stay as background for the
problems above.

### Performance

Measured with `tools/perf` ([usage.md](usage.md#measuring-the-display)) on the Chrome demo at 1920x1080 with 4 hosted
CPUs on an i5-13600KF under WSL2: `tools/perf/chrome-set.sh` as an experiment action 250 s after the modules load.
Rates are **updates** a second (runs of looks that saw a change), changed looks in brackets, and the hosted CPUs' mean
busy share; latencies are median / p90 from the input's write to the first changed pixel. These runs came before
fbperf's row estimate: a frame still being written shows in two looks, so changed looks overcount, and frames written
back to back with no unchanged look between them merge into one update, so updates can undercount; macOS's frames lie
between the two (the median gap between changed looks, 29-133 ms here, says most frames were apart).

| measurement | before: no VBL (`102023`) | VBL (`110216`) | VBL, with `top` (`112742`) | VBL + copy-back flag (`110937`) | no VBL, final kext, with `top` (`113514`) |
|---|---|---|---|---|---|
| idle (the page's 1 Hz ticker) | 1.1/s (1.2) | 7.8/s (8.0), CPUs 61% | 7.9/s (8.0), CPUs 81% | 4.9/s (5.0), CPUs 57% | 7.5/s (7.5), CPUs 72% |
| drag Chrome's window, pointer at 120 Hz | 19.0/s (33.5) | 19.3/s (31.3), CPUs 93% | 18.9/s (31.7), CPUs 94% | **7.3/s** (11.7), CPUs 95% | 18.3/s (30.8), CPUs 90% |
| scroll: Page Down 8 a second | 29.5/s (47.7) | **15.4/s** (23.8), CPUs 92% | **14.6/s** (22.3), CPUs 94% | 30.4/s (47.8), CPUs 88% | 29.8/s (46.3), CPUs 90% |
| drag again on the long page, the native viewer presenting | - | 7.0/s (11.3); viewer 7.2 fps | 6.8/s (11.5); viewer 7.1 fps | 7.2/s (12.0) | 6.8/s (11.2); viewer 7.2 fps |
| pointer move to the cursor's pixels | 18.6 / 25.9 ms | 15.1 / 22.9 ms | 16.4 / 26.2 ms | 17.5 / 39.2 ms | 15.2 / 23.8 ms |
| Page Down / Page Up to the page's pixels | 50.3 / 70.2 ms | 79.8 / 98.5 ms | 80.3 / 92.8 ms | 49.9 / 55.0 ms | 83.6 / 135.4 ms |
| click on Chrome's File menu / Escape to the menu's pixels | 77.0 / 98.2 ms | 77.5 / 106.0 ms | 78.0 / 107.5 ms | 81.3 / 104.9 ms | 70.7 / 102.2 ms |

(Runs `20261201-...`; `tools/perf/summary.py RUN_DIR...` prints this table from the runs' `perf/perf.jsonl`. The
control run's shutdown hung, a hosted CPU's Linux CPU in a soft lockup, and the watchdog reset the VM; its numbers were
written before.)

- **The CPUs are the limit.** During every drag and scroll all four hosted CPUs were 88-97% busy, and 47-84% busy with
  nothing driven. `top` inside macOS through the whole measurement (`tools/perf/macos-top.sh`, run `20261201-112742`,
  `tools/perf/topsum.py`): **iconservicesagent used 120-186% CPU without a break** (mean 156%, four minutes of CPU
  time by 250 s): every run boots a fresh copy of the golden image, so it builds its icon caches again, on the CPU
  Metal device. **WindowServer** used 20-50% with nothing moving and **140-177% while a window was dragged** (about
  90 ms of CPU a frame at 19 frames a second), and the CPUs' system time rose from 20-30% to 50%; Chrome 10-40%,
  trustd up to 30%, kernel_task about 10%. Within a configuration drag and scroll agreed within about 5% (drag
  18.3-19.3 without the copy-back flag; scroll 29.5-29.8 in the two runs without the VBL, 14.6-15.4 in two of the three
  with it); idle did not (1.1 to 7.9 updates a second, with the background load of the moment).
- **The viewer presented as many frames as macOS made**: 7.1-7.2 a second while macOS made 6.8-7.2 updates (the same
  10 s, on the long page); with a generated source it reaches WSLg's 59-60. No run measured the long page with the
  viewer off, so whether its own load slowed macOS there is not known.
- **The VBL** (BeringiaFramebuffer, 2026-12-01) works: IOFramebuffer registers its handler, the timer delivers
  60 Hz until WindowServer's shared memory exists (VBL 512 before the first disable), then IOFramebuffer's VBL
  throttling (on by default) enables it for one VBL about every five seconds, to re-anchor the VBL time it keeps in
  the shared memory WindowServer maps. IOFramebuffer computes the VBL period from the mode's timing with or without
  the interrupt (IOGraphics `setVBLTiming`). On the VRAM path it bought nothing (drag 18.9-19.3 against 18.3-19.0
  without), and **in two of the three runs with it Chrome scrolled at half the rate** (14.6 and 15.4 frames a second
  against 29.5 and 29.8 in the two runs without; the third run with it, which also had the copy-back flag, scrolled at
  30.4): possibly a phase effect, Chrome's frames missing every other composite, not measured. So the VBL is on by
  default only with the display pipe (`beringia_pci=1` and `beringia_accel` not 0), for its transactions; on the VRAM
  path `beringia_vbl=1` turns it on. The pipe's VBL is built but not exercised: nothing presents through the pipe
  until WindowServer runs on Metal. The timer's grid anchored at absolute time 0 was tried since (below): the halving
  did not come back with either grid.
- **The copy-back flag made drags slower** (7.3 frames a second against about 19, one run): CoreDisplay, told the VRAM
  may be cached, probably reads it back, at uncached speed (below). It is off by default; `beringia_fbcache=1` sets it.
  With the framebuffer write-back (below) the flag no longer slows drags.
- **The framebuffer is uncached in XNU**, whatever a mapping asks for: `beringia_fbbench=1` measured 182-193 MB/s
  writes and 49-93 MB/s reads through a copy-back mapping, the same as write-combining (82-194 / 100-113) and
  uncached (147-181 / 52-101), with 8-byte stores and loads, against 4823 MB/s writes on RAM XNU manages (runs
  `20261201-110216`, `-110937`, `-112742`; its 16562 MB/s reads re-read the 4 MB just written, from the cache, so they
  overstate what reads of a cacheable framebuffer from memory would give). XNU's pmap (`pmap_get_cache_attributes`) maps every page
  outside its managed RAM uncached, and the loader puts the framebuffer outside it. CoreDisplay maps the VRAM
  copy-back when the framebuffer sets `kFramebufferSupportsCopybackCache` (BeringiaFramebuffer does with
  `beringia_fbcache=1`; off by default), but the pages stay uncached. A drag writes about 2.5 MB a frame, 6-13 ms of
  stores at these rates (less with WindowServer's wider stores); if WindowServer also reads the VRAM back, every MB
  read costs 10-20 ms. Hosted patch 0061 changed that (below).
- **Latency**: the cursor follows a move in 15-19 ms (median; the target is 50 ms); Chrome's page answers Page Down in
  50-80 ms and its File menu opens in about 80 ms, both CPU-bound like the frame rate.
- **The row estimate**, measured once (run `20261201-135358`, the final kext, default configuration): a drag read 27.0
  estimated frames a second against 19.7 updates and 36.0 changed looks, with the hosted CPUs 99-100% busy, so some
  frames were written back to back and the updates above probably undercount drags; one run, and how well the estimate
  fits WindowServer's writes (one pass per frame?) is not known. Idle read 9.0, the cursor 23.0 ms median. That run's
  shutdown hung (a hosted CPU stayed in the foreign world, the known halt problem) and the watchdog reset the VM. The
  kext before the review fixes passed every `tests/e2e/chrome-desktop.sh` check at 1920x1080 but `linux-network` (run
  `20261201-115920`); that check measured the host's internet path, not Beringia, and has been removed.

#### A write-back framebuffer, icon caches and the VBL grid (2026-12-01, evening)

The same set (`chrome-set.sh` 250 s after the modules load, 1920x1080, 4 CPUs, `top` inside macOS), one run each:

Rates are updates a second (changed looks in brackets; with fbperf's row estimate, from run `234209` on, the estimate
first: estimate / updates (looks)), with the hosted CPUs' mean busy share; latencies median / p90.

| measurement | `beringia_fbwb=0` (`131712`) | patch 0061 (`214939`) | + copy-back flag, readers flushing (`215635`) | + flag, readers not flushing (`234209`) | VBL, old grid (`234948`) | VBL, grid from 0 (`235701`) | icon caches installed (`000410`) |
|---|---|---|---|---|---|---|---|
| idle | 7.6 (7.8), 88% | 8.7 (8.8), 75% | 7.6 (7.7), 71% | 5.1 / 5.1 (5.1), 61% | 4.7 / 4.7 (4.8), 59% | 7.6 / 7.6 (7.6), 64% | 6.5 / 6.4 (6.6), 75% |
| drag | 16.0 (26.5), 96% | 18.4 (31.9), 98% | 19.4 (20.6), 90% | 20.5 / 20.2 (22.4), 89% | 21.1 / 16.3 (26.5), 90% | 19.8 / 15.8 (27.1), 95% | 10.3 / 7.7 (12.9), 94% |
| scroll (Page Down 8/s) | 30.1 (45.2), 89% | 30.5 (46.1), 90% | 25.3 (27.8), 88% | 30.1 / 30.1 (33.2), 87% | 33.0 / 30.5 (46.1), 88% | 29.7 / 28.1 (42.0), 90% | 33.5 / 30.7 (46.6), 89% |
| drag with the viewer; viewer fps | 7.0 (11.5); 7.4 | 7.0 (11.8); 7.2 | 7.4 (8.0); 6.6 | 7.3 / 7.3 (8.2); 6.6 | 9.0 / 7.0 (11.6); 7.1 | 8.8 / 7.2 (11.7); 7.6 | 9.5 / 7.4 (12.6); 7.3 |
| cursor | 19.0 / 26.1 ms | 16.9 / 23.0 ms | 16.2 / 23.3 ms | 16.6 / 25.7 ms | 17.4 / 25.4 ms | 18.4 / 23.6 ms | 17.6 / 24.6 ms |
| Page Down / Up | 51.9 / 72.3 ms | 52.4 / 73.1 ms | **139.4 / 235.8 ms** | 49.3 / 65.6 ms | 51.4 / 79.3 ms | 50.6 / 63.4 ms | 49.3 / 64.4 ms |
| File menu | 74.8 / 95.4 ms | 85.5 / 103.4 ms | 90.9 / 109.0 ms | 77.8 / 100.6 ms | 70.6 / 99.0 ms | 75.3 / 102.1 ms | 86.2 / 100.2 ms |
| iconservicesagent, mean CPU | 1.14 (11 min, the last 2 idle) | 1.52 | 1.50 | 1.54 | 1.52 | 1.50 | 1.57 |

(Runs `20261201-...` and `20261202-000410`; every run halted cleanly.)

- **XNU maps the framebuffer write-back now** (hosted patch 0061, `beringia_fbwb`, on by default): `pmap_init` takes
  the framebuffer's pages from the boot arguments' video base, row bytes and height, and `pmap_get_cache_attributes`
  gives them write-back instead of the uncached type of every other page outside XNU's managed RAM. A mapping that
  asks for write-combining or uncached still gets that. Through a copy-back mapping (`beringia_fbbench=1`) stores went
  from 0.12 GB/s to 5.6-7.3 GB/s and loads from cold memory from 0.09 to 0.94-1.0 GB/s; write-combining and uncached
  mappings stayed at 0.16-0.20 / 0.11 GB/s (runs `214939`, `215635`; `131712` with `beringia_fbwb=0`). Linux maps the
  same memory write-back (`native/linux/host/fb.c`) and XNU runs with Linux's PAT, so a copy-back mapping now has one memory type
  on both sides; XNU's write-combining and uncached mappings are UC- under Linux's PAT, which a CPU that snoops its own
  caches keeps coherent (`native/linux/host/fb.c` has the reasoning).
- **The patch alone changes nothing for WindowServer** (`beringia_fbwb` 0 against 1: drag 16.0 and 18.4, scroll 30.1
  and 30.5): CoreDisplay maps the VRAM write-combining unless the framebuffer sets the copy-back flag
  (`beringia_fbcache=1`), and that is UC- under Linux's PAT.
- **The copy-back flag** (`beringia_fbcache=1`) with the patch makes WindowServer's stores cached: a frame now lands in
  one look (changed looks about equal to updates, against 1.5-1.7 times without), and the copy-back mapping's stores
  run at 5.6-7.3 GB/s. But macOS made no more frames: drag 20.5 estimated (20.2 updates) against 18.4 updates without
  the flag (`214939`) and 19.8-21.1 estimated in the two runs without it that had the row estimate (`234948`,
  `235701`, with the VBL); scroll 30.1 against 30.5 and 29.7-33.0; the hosted CPUs as busy. WindowServer's compositing, not its stores, is what the CPUs
  spend the frame on. Measured with the readers flushing, as before, it looked worse (scroll 25.3, Page Down 139 ms):
  fbperf flushes the whole screen 240 times a second, which with a write-back framebuffer evicts the lines
  WindowServer is working on; without the flush (`BERINGIA_PERF_NO_FLUSH=1`, `chrome-set.sh`) the latency was 49 ms
  again. So `beringia_fbwb` is on by default (no change without the flag, and the memory types now agree) and the flag
  stays off; it is worth measuring again once the CPUs are not saturated, with readers that do not flush.
- **iconservicesagent** used 1.1-2.0 CPUs (mean 1.5) through every measurement, and BackgroundShortcutRunner about one
  more for minutes; in run `131712`, kept 11 minutes, iconservicesagent stopped about 7.5 minutes after the boot and
  BackgroundShortcutRunner about 1.5 minutes later, and macOS then idled at 97% (`top` from about 60 s on, every 4 s). What it builds:
  `/Library/Caches/com.apple.iconservices.store` (1335 `.isdata` files, 1.4 GB, after 9 minutes in run `121334`; 1727,
  1.9 GB, after 13 minutes in run `124047`), the account's index of it and the CPU Metal plugin's shader caches in
  the account's `C/` directory. An experiment (the tool `tools/disk/icon-caches.sh`, removed 2026-12-15 as it did not help; in git history) harvested them from a finished run and installed them into
  a run's copy (10 s for 1.9 GB). The first try installed `C/` without the account directory's other parts (`0/`, with
  LaunchServices' database, `T/` and `X/`): iconservicesagent still used 1.6 CPUs, Chrome did not take the drag or the
  scroll (run `223732`), and in the next run lsd and trustd kept the four CPUs fully busy and Chrome drew nothing by
  250 s (`224452`); the tool now makes the whole account directory. With the account directory whole (run `000410`) Chrome
  behaved, but iconservicesagent still used 1.6 CPUs, and afterwards the store held 1162 files of that run's own: it
  had thrown the installed ones away. Most likely the store is valid only with the LaunchServices database it was built
  against, which every run makes fresh (not verified). The baseline stands: iconservicesagent 1.5 CPUs and
  BackgroundShortcutRunner up to one more for the first 8-9 minutes of every run. Next: the LaunchServices database
  harvested with the store, or one copy of the golden image booted once and used as the image every run copies.
- **The VBL grid** (BeringiaFramebuffer, second version): VBL *n* is now due *n* periods after absolute time 0, with
  IOFramebuffer's own period (16666666 ns at 60 Hz), the grid IOFramebuffer's `getTimeOfVBL` puts VBLs on until a VBL
  has come; `beringia_vblgrid=0` brings back the first version's grid from the first arm, `beringia_vblphase=US`
  moves it. Neither grid halved Chrome's scroll this time (30.5 updates with the old grid, 28.1 with the new, against
  30.1-30.7 without the VBL, one run each), so the halving in two of the perf runs did not reproduce and the new grid
  cannot be shown to help. The VBL stays off by default on the VRAM path. Both runs with it halted cleanly with the
  timer armed.
- **The kext review fixes** are in every run of this table from `234209` on: a VBL registration that comes while the
  framebuffer stops is refused, so no timer is left on its work loop; the display pipe asks the framebuffer for one VBL
  whenever a transaction goes live, whatever its VBL enable state, so the transaction completes even if nothing else
  would ask; the pipe releases its framebuffer after the base's `free()`. The VRAM path booted and halted cleanly with
  them; the pipe's parts are built, not exercised (nothing presents through the pipe until WindowServer runs on Metal).

#### More hosted CPUs, and what an idle one costs Linux (T17, 2026-12-02)

The same set on 4, 6 and 8 hosted CPUs (Linux CPUs 1-4, 1-6, 1-8), one job, then 30 s of Linux's own view of its CPUs
once macOS is quiet (660 s after the modules load: `tools/perf/linux-cpu.sh`), and the loader's per-CPU lines every
30 s (`beringia_xnu.ko stats_secs`: the share of the time each hosted CPU spent in `BERINGIA_CALL_IDLE`, and its host
calls a second by kind). Rates are estimated / updates (changed looks), CPUs the hosted CPUs' busy share:

| measurement | batch 5 / T5, 4 CPUs | 4 CPUs (`031008`) | 4 CPUs (`032827`) | 6 CPUs (`034032`) | 8 CPUs (`035251`) |
|---|---|---|---|---|---|
| drag | 16-21 updates, 87-98% | 23.0 / 18.1 (29.0), 97% | 23.6 / 18.4 (30.7), 98% | 20.0 / 15.4 (23.2), 78% | 19.1 / 15.7 (21.4), 68% |
| scroll | 28-33 updates, 87-90% | 31.0 / 29.1 (46.6), 98% | 31.2 / 29.9 (46.3), 98% | **11.2 / 11.1** (18.9), 79% | **16.0 / 15.5** (20.3), 67% |
| Page Down / Up | 49-52 / 63-79 ms | 53.6 / 73.8 ms | 50.2 / 72.3 ms | **95.3 / 109.7 ms** | **133.7 / 150.6 ms** |
| File menu | 71-91 ms | 71.5 / 126.7 ms | 88.3 / 107.3 ms | 92.5 / 108.3 ms | 108.7 / 130.7 ms |
| cursor | 15-19 ms | 17.7 / 28.9 ms | 16.1 / 21.6 ms | 18.8 / 53.8 ms | 17.5 / 24.9 ms |
| host calls per CPU a second, during the set | - | 4,500-11,100 | 4,300-10,600 | 3,000-8,700 | 2,700-8,400 |
| quiet: hosted CPUs busy in Linux | - | **4.4%** (the others 2.4%) | 42.5% (the others 52.5%) | **2.8%** | **2.8%** |
| quiet: time in `BERINGIA_CALL_IDLE` | - | 93-96% | 91-92% | 95-97% | 96-97% |
| iconservicesagent, mean CPU (T17: over 60-700 s, the last 2-3 minutes quiet; T5: 60-540 s) | 1.5 | 1.03 | 1.04 | 1.12 | 1.05 |
| with `idle_poll_us=200`: drag; scroll; Page Down | - | - | 24.9 / 18.8; 31.3 / 28.2; 80.5 / 195.2 ms (`084517`) | 20.4 / 15.9; 15.4 / 14.8; 78.6 / 97.5 ms (`083307`) | 17.5 / 14.4; 31.0 / 29.5; 90.6 / 182.6 ms (`082046`) |
| with `idle_poll_us=200`: quiet, hosted CPUs busy in Linux | - | - | 5.8% | 6.4% (the others 7.3%) | 3.4% |

- **An idle hosted CPU already gives its Linux CPU back.** XNU's `machine_idle` makes `BERINGIA_CALL_IDLE` with its
  next timer deadline, and `bh_idle` sleeps in Linux until that deadline, a kick from another CPU, a pending interrupt
  or the stop (4 ms at most when XNU has no deadline). Once macOS was quiet the loader counted 91-98% of each hosted
  CPU's time in that call, and Linux counted the hosted CPUs 2.8-4.4% busy (runs `031008`, `034032`, `035251`; the
  second 4-CPU run's quiet sample, 42.5%, came while the rest of Linux was 52.5% busy with something else). The
  hosted CPUs read 87-98% busy only while macOS itself was busy: iconservicesagent and BackgroundShortcutRunner for
  the first 8-9 minutes after every boot, then the measured drags and scrolls.
- **More CPUs made Chrome slower, not faster.** With 6 and 8 CPUs the hosted CPUs were 67-79% busy during the drags
  and scrolls instead of 97-98%, but Chrome scrolled at 11-16 updates a second instead of 30-31 and answered Page Down
  in 95-134 ms instead of 50. macOS's own background load was the same (iconservicesagent 1.0-1.1 CPUs on average).
  The likeliest cause (inferred): with more CPUs idle at any moment, more of XNU's hand-offs between CPUs (a thread made
  runnable on another CPU, a TLB shootdown) wake a CPU that sleeps in Linux, and each such wakeup goes through Linux's
  scheduler and, in this VM, Hyper-V's wakeup of the halted virtual CPU. In the 8-CPU run 10% of the Linux interrupts
  that reached a hosted CPU landed just after `machine_idle`'s host call returned, against 4% with 4 CPUs.
  `beringia_host.ko idle_poll_us` (new, off by default) makes an idle CPU poll for a wakeup before it sleeps, with an
  adaptive window as KVM's halt polling has. With a 200 us window (one run each: `082046` with 8 CPUs, `083307` with
  6, `084517` with 4) the 8-CPU scroll came back to 31.0 updates a second (29.5) and its Page Down to 90.6 ms median
  (182.6 at p90), 6 CPUs scrolled at 15.4 and answered in 78.6 ms, but 4 CPUs answered Page Down in 80.5 ms (195.2 at
  p90) instead of 50, with drag and scroll as before (24.9 and 31.3 estimated). Quiet, the hosted CPUs read 3.4-6.4%
  busy instead of 2.8-4.4%. None of it beats 4 CPUs without polling, and it hurt the default 4, so `idle_poll_us`
  stays 0. (Inferred, not measured: a polling CPU may slow the XNU work on its hyperthread sibling, another hosted
  CPU.)
- **Host calls.** While macOS was busy each hosted CPU made 3,000-15,000 host calls a second, each a world switch out
  and back: 2,000-5,300 timer programmings (`SET_TIMER`; fewer than 3% to the deadline already set), 700-2,600 IPIs
  sent, 1,000-3,900 Linux interrupts forwarded (the ticks, the kicks of those IPIs, the timers) and, during the boot,
  up to 4,000 block I/O and other calls. The world-switch self-test made about 60,000 host calls a second per CPU
  (`tests/results/m1-selftest.log`), so at these rates the switches alone may take 5-25% of a busy CPU (inferred: the
  cost of one switch in a running macOS is not measured). Quiet, a hosted CPU made 600-1,700 a second.
- **For T18 (lock spinning, IPIs).** Where Linux's interrupts found the hosted CPUs in the kernel (every 100th forwarded
  interrupt is logged with its address): `ml_set_interrupts_enabled` 52-54% (interrupts held while XNU had them off),
  `machine_idle` 4-10%, then `hw_lck_ticket_contended` 1.0-1.4% and `lck_rw_grab` 0.7-0.9% (spinning on contended
  ticket and read-write locks), `pmap_flush_tlbs` 0.7-0.8% (TLB shootdowns waiting for the other CPUs), rising slightly
  with the CPU count. A ticket lock that spins while its holder's CPU is out of XNU (a host call, a Linux interrupt, a
  yield) is what a paravirtual ticket lock fixes. The sample is biased toward where interrupts get in: it sees only
  code that runs with interrupts on, so spinning with them off hides in the `ml_set_interrupts_enabled` share and the
  1-1.4% is a floor. Assessment (not measured): at 4 CPUs a paravirtual ticket lock would likely buy a few percent;
  the 3,000-15,000 host calls a second of a busy CPU and the cost of waking an idle one look like the larger targets,
  and spin time measured directly (an XNU counter in `hw_lck_ticket_contended`) should come before T18.

#### Where a hosted CPU's time goes (T15, 2026-12-02)

Measured with XNU timing every host call's round trip (hosted patch 0063, `beringia_hcstats=1`) and the loader timing
its own handling of the same calls (`beringia_xnu.ko stats_timing=1`), both from the TSC, in quarter-octave histograms
every 30 s (`tools/perf/hcstats.py RUN_DIR`), on the Chrome set with 4 hosted CPUs (runs `20261202-102327`, the timer
as before, and `-103536`, the lazy timer):

| kind (base run, whole run) | calls | XNU's round trip, mean / median | the loader's handling, mean / median | the rest: the world switch out and back |
|---|---|---|---|---|
| timer programming (`SET_TIMER`) | 7,957,101 | 27.1 / 18.8 us | 4.7 / 0.44 us | **22.4 us** |
| forwarded Linux interrupt | 4,368,438 | 30.2 / 18.8 us | 7.2 / 0.73 us | **23.0 us** |
| IPI sent | 3,395,105 | 25.6 / 18.8 us | 2.4 / 1.0 us | **23.2 us** |
| idle (sleeps in Linux) | 1,109,537 | 0.97 ms / 94 us | - | - |
| console line | 1,718 | 9.2 / 0.53 ms | - | - |

(Medians are bucket floors: 18.8 us is the bucket from 65,536 to 81,920 TSC cycles, 18.8-23.4 us; the p99 of a timer
call was 225 us, of a forwarded interrupt 300 us.)

- **A world switch out and back cost about 20 us** then, 20-50 times the host's handling of most calls. While macOS
  was busy a hosted CPU made about 10,000 such calls a second (interval 10: 1.26 million timer, IPI and interrupt calls
  in 30 s on 4 CPUs), so the switches took about a quarter of its time. **Cause found and fixed 2026-12-09**
  (`f31fd9c`): priced one instruction at a time (`tools/perf/hvcost.sh`), a round trip executed 56 instructions that
  leave a Hyper-V guest, 17.65 us of it: the syscall MSRs and TSC_AUX read and written both ways, the safety net's MSR
  reads, `xsetbv`, the CR0.WP and CR4.UMIP writes. CR3 and XSAVE, suspected here before, are under 0.2 us together.
  The switch executes none of those now; the self-test's round trip fell from 20,086 ns to 1,347-1,403 ns
  ([research/2026-12-09-boot-speed.md](research/2026-12-09-boot-speed.md)). What that did to a boot, two boots each at 1, 2, 4, 6
  and 8 CPUs before and after: a forwarded interrupt's round trip fell from 32.7-32.8 us to 12.4-13.2 (mean) and from 18.8
  to 2.9-3.5 (median) at 4 CPUs, but **the time to the desktop did not change measurably** (4 CPUs: 28.85 and 28.45 s
  before, 26.59 and 30.82 after; 1 CPU: 59.09 and 63.49, then 62.04 and 60.50; two boots of one configuration differ by
  up to 6.5 s). Why a CPU-bound boot on 1 CPU gained nothing is 未核实 (the record's section 8).
- **What the forwarded interrupts are** (busy intervals, all 4 CPUs, a second): 3,600-8,700 kicks (vector 0xfb, the
  call-function IPI `bh_kick` sends a running CPU when XNU sends it an IPI), 1,300-2,900 timers (0xed, Hyper-V's
  synthetic timer: Linux's own 250 Hz tick and the host timers that carry XNU's deadlines), 400-1,200 device
  interrupts (below 0xe0). An XNU IPI to a running CPU thus costs two round trips, the sender's and the target's.
- **Kernel paths from user space** (`tools/perf/hcbench.sh`, `tools/macos/hcbench.c`; macOS in the quiet phase, 600 s
  after the boot, Linux on CPU 18 of the same VM):

  | test | Linux (WSL2) | macOS, timer as before (`102327`) | macOS, lazy timer (`103536`) |
  |---|---|---|---|
  | getppid | 55 ns | 663 ns | 689 ns |
  | pipe round trip (two processes) | 1.6 us | 127 us | 58 us |
  | fork + wait | 88-102 us | 1.52 ms | 0.81 ms |
  | posix_spawn of true(1) + wait | 236-247 us | 18.2 ms | 18.4 ms |
  | mmap + munmap, 64 KiB | 1.2-1.3 us | 2.4 us | 2.4 us |
  | page fault (first write) | 0.81-0.84 us | 2.6 us | 2.6 us |
  | thread round trip (condition variables) | 2.5 us | 128 us | 41 us |

  A system call costs 12 times Linux's: XNU boots with `-pmap_pcid_disable`, so its kernel entries and exits that
  change CR3 flush the TLB (inferred, not measured apart). Anything that wakes another CPU (a pipe, a condition
  variable) costs 25-80 times Linux's: an IPI to a running CPU is two world switches, and one to a sleeping CPU also a
  Linux wakeup. posix_spawn's 18 ms is mostly the new process's own start (dyld, the shared cache, code signing);
  not broken down. Reference numbers from a real Mac were not measured here.
- **The lazy timer** (hosted patch 0064, now on by default; `beringia_lazytimer=0` turns it off): XNU leaves out a
  timer programming when the host's armed timer fires at or before the new deadline (the host clears the armed
  deadline when its timer fires, as the TSC-deadline MSR does). In the busy phase 40-49% of the timer calls were of
  that kind (`later` in the loader's lines); over the whole run the timer calls fell from 7.96 to 3.12 million (-61%),
  all host calls from 16.8 to 11.2 million, and in the microbenchmarks a pipe round trip took 58 us instead of 127, a
  thread round trip 41 us instead of 128, fork 0.81 ms instead of 1.52 (and again in run `151816`: 3.58 million timer
  calls, a pipe round trip 62 us, a thread round trip 44 us, fork 0.84 ms). The Chrome set did not settle it either way:
  each run had one outlier (scroll 9.4 a second with the old timer, drag 8.3 with the lazy one) against otherwise
  equal numbers (drag 23.3 and scroll 31.6, Page Down 122 and 48 ms).
- **The state safety net's share of a switch** (runs `20261202-151816` with the net on every
  round trip and `-153032` on every 64th, both with the lazy timer): the round trip's median fell from the 18.8 us
  bucket to the 16.4 us one, its mean from 27.7 to 22.3 us for timer calls, 31.2 to 25.7 for interrupts and 26.4 to
  21.0 for IPIs: the net's snapshot and check (2 x 8 MSRs and DR7) cost about 5.5 us of each round trip. A pipe round
  trip in macOS took 48 us instead of 62, a thread round trip 41 instead of 44. The remaining 17-18 us is the switch
  itself. The parameter of these runs, `statecheck_every`, is gone (2026-12-09): the net reads its MSRs at most once
  a millisecond now (`statecheck_us`) and compares them with their values at the CPU's start, so a change is found at
  the next check wherever it was made; sampling every Nth round trip could miss a one-time change for good.
- **The reductions, by expected gain** (a busy hosted CPU makes about 10,000 host calls a second at about 25 us
  each, a quarter of its time):
  1. **A cheaper world switch** (done 2026-12-09, `f31fd9c`): a round trip that executes nothing the hypervisor
     intercepts, about 1.4 us instead of 20 in the self-test (above). Its effect on a boot: none that two boots a
     configuration can show (above).
  2. **The lazy timer** (done, on by default): 55-61% fewer timer calls, 1,700-3,300 fewer round trips a second on a
     busy CPU, about 5-9% of it; the microbenchmarks that wake another CPU halved.
  3. **IPIs without the host** (not done): an XNU IPI to a running CPU costs two round trips (the sender's IPI call
     and the target's forwarded kick, vector 0xfb), 1,000-2,600 a second each on a busy CPU. XNU writing the target's
     x2APIC ICR itself, with a vector it handles and acknowledges itself, would save both: about 5-12% of a busy CPU,
     but it needs a vector Linux never uses on the hosted CPUs.
  Linux's own 250 Hz tick (part of vector 0xed) costs about 0.6% of a busy CPU; without `nohz_full` in the WSL kernel
  it stays.

### Known limitations and deliberate bring-up choices

| Area | State |
|---|---|
| CPUs | **1 to 64 hosted CPUs** (`beringia_xnu.ko ncpus=`, `BERINGIA_NCPUS`; default 1). 1, 2 and 4 CPUs boot to the desktop kernel-clean; Dock and Finder start 99 s (1), 65 s (2) and 36 s (4) after launchd (runs `20261130-095123`, `-094131`, `-100229`). A 10-minute soak at 4 CPUs finished kernel-clean with no RCU stall or soft lockup (run `20261130-101342`). Open: a CPU stuck in XNU with interrupts off and making no host calls is recalled with an NMI when the run stops (`recall_secs`), but while the run goes it cannot be sampled, and the WSL kernel panics on the RCU stall; the thread dump refuses to run with more than one CPU; once, while a secondary CPU hung during bring-up, the boot CPU took an IDT-gate #GP on the first interrupt after a 10 s interrupts-off wait (runs `20261130-090157`, `-091542`; gates and IDTR verified intact; not reproduced since). |
| Memory | **A fixed 7 GiB carve-out** (3 GiB below 4 GiB + 4 GiB above), reserved at WSL boot with `memmap=` and claimed by `beringia_host.ko carve=` (ADR 0001). The high part can now come from Linux per run instead (ADR 0007, `ram=`/`BERINGIA_RAM`: the CMA area from `cma=`, else `alloc_contig_pages`, the order of xnulinux's `fki_contig_alloc`), so it returns to Linux between runs. Implemented and built (2026-12-01), **not validated by a boot yet**; the `.wslconfig` change (`memmap=3G… cma=4G@0x400000000-0x500000000`) is the host's to make |
| Two instances | Two runs at once (ADR 0009): `beringia_host1.ko` and `beringia_xnu1.ko` beside instance 0's, each with 3.5 GiB of the reservation, 4 Linux CPUs, its own devices and network. Both booted to Chrome and were driven and stopped at the same time (runs `20261201-225436` and `-i1`, `tests/e2e/two-instances.sh`). In 3.5 GiB logging in is slower: about six minutes after both booted the Dock was not drawn yet (load average about 48, 1.1 GB compressed); ten minutes after, both passed all of `tests/e2e/chrome-desktop.sh` (runs `20261201-232004` and `-i1`). More memory per instance needs a CMA area: `alloc_contig_pages` found no piece (run `20261201-231054`). Two `boot.sh` moving the same VMBus channel at once hung one of them (Linux matched two Hyper-V answers to one request); the moves are serialized now, under one machine-wide boot lock. Open: in run `20261202-024130` instance 0's Chrome hung building the Share submenu (a spinning cursor; 27% of its memory free, 1.6 GB compressed) while instance 1 passed everything, the way Chrome waited for iconservices in the row above; not seen with all the memory. |
| System image | One APFS volume (role 0), not the System/Data/Preboot/VM container macOS expects; built by hand during M5 (`mkapfs` and linux-apfs-rw), not reproducible from this repository yet. Each run boots a device-mapper snapshot of a golden image (`beringia disk copy`; made in 0.05 s, where the 30 GB copy, still the fallback, took about a minute; run `20261201-213950` wrote 3.6 GB into it and passed `tests/e2e/chrome-desktop.sh` as on a copy), with per-run changes applied by `experiment.sh --image-patch`: the CPU Metal bundle, `image patch hosted-settings`, `image patch gui-user`. No `SF_RESTRICTED` flags (hence `CSR_ALLOW_UNRESTRICTED_FS`); `/System/Volumes/Preboot` is a directory hidden from `statfs64` (patch 0039, `beringia_hide_preboot=1`). bluetoothd is disabled (no controller). |
| Code signing | `amfi_get_out_of_my_way=1` in the desktop configuration: the CPU Metal plugin's libraries are ad-hoc signed, and WindowServer and apps load them only without library validation. A self-written unsigned `/sbin/launchd` is still rejected ("platform binaries only"). No full-system static trust cache from the loader; patch 0029 remains as the no-image4 fallback. |
| kexts | A legacy prelinked kernel; kernelmanagerd cannot load the on-disk `SystemKernelExtensions.kc` (expected). BeringiaPlatform and its BeringiaCPU objects are linked into the kernel (no kexts). BeringiaSMC serves DSMOS only, with the key the user supplies (`BERINGIA_OSK_FILE`). |
| Display | One mode at the boot framebuffer's size (`BERINGIA_FB`, default 1280x800; 1920x1080 tested), 60 Hz, through `/dev/beringia-fb`, with a 60 Hz VBL from a kext timer (`beringia_vbl`). The accelerator path (`beringia_accel=1`, a display pipe) is kept for a hardware Metal device later; WindowServer needs Metal on it. XNU maps the framebuffer uncached whatever a mapping asks for (it is outside XNU's managed RAM, see [Performance](#performance)), and under Linux's PAT its WC mappings would be UC- anyway. |
| Input | One keyboard (US key positions) and one absolute pointer with buttons and a tilt wheel (scrolling in whole notches, vertical checked in a run, horizontal not yet; a touchpad's fractions add up in the kext). No pixel-precise scrolling, momentum or trackpad gestures. The wheel scrolls the classic way (natural scrolling off, set for the account by `image patch gui-user`: `beringia image patch gui-user:117-121`). The desktop window's wheel (WM_MOUSEWHEEL, 120 a notch, `crates/windows`) is tested with posted messages (`cargo xtask test-windows`), not yet with a real Windows mouse, which needs a person at the machine. |
| Network | One link, NAT through Linux (`beringia net`, run by hand or by `experiment.sh --do`); no bridging, no IPv6 routing/connectivity (a link-local `fe80::` address only). The WSL kernel has no `nft_ct`, so the NAT table has no connection-state rule. `ws-metal-trial.sh` now starts DHCP/DNS/NAT at 3 s like `chrome-demo.sh` and cleans it up on exit; `BERINGIA_TRIAL_NET=0` is the explicit offline-only switch. On this host WSL's direct internet path can time out while its Windows-egress reverse SOCKS tunnel works; `BERINGIA_TRIAL_PROXY=socks5://192.168.77.1:1080` gives only the trial's Chrome that route and installs a direct-versus-proxy guest probe. |
| kalloc_type | Degraded to size-based data zones (upstream LLVM has no `__builtin_xnu_type_summary`); no hang observed. |
| Block I/O | BeringiaDisk mounts APFS read-write, reports a volatile write cache; a flush is an `fsync` of the image on the host; force-unit-access writes are not honoured individually. |
| NMI / #MC | In the foreign world an NMI enters XNU's NMI handler, whose hosted path forwards it as vector 2 (to Linux's handler through `int $2`, or, for the host's own recall NMI at the stop, it ends the CPU's run); not otherwise used yet (no sampling of a running CPU). A #MC enters XNU's own handler. |
| NVRAM | IODTNVRAM is a stub; IONVRAM is announced as ready. |
| Linux latency | While XNU runs with interrupts off, that Linux CPU takes no interrupts. Measure before SMP. |
| Host memory | Copying 30 GB images fills WSL's page cache, which Windows does not get back by itself. `.wslconfig` has `autoMemoryReclaim=dropCache`, and `experiment.sh` drops the cache after the disk is made and after the run. A snapshot (the default) copies nothing; the run's reads still go through the page cache. |

### Safety nets now in place

- **State safety net** (`beringia_host.ko statecheck=1`, default, load-time only): after exits from the foreign
  world, CR8, DR7, IA32_PAT, EFER, IA32_APIC_BASE, DEBUGCTL, MTRR_DEF_TYPE, MISC_ENABLE and the PMU controls are
  compared with Linux's values; differences are logged once and restored. CR8 and DR7 are compared at every exit; the
  MSRs, whose reads leave a Hyper-V guest, at most once in `statecheck_us` (1 ms) on a CPU and when its run ends. A
  changed IA32_APIC_BASE, or an MSR that cannot be written back, ends the run. CR4: the foreign world runs with
  Linux's less UMIP, the switch itself puts Linux's back at any exit that finds another value, and the net reports it.
- **The stop brings every CPU back** (`bh_cpu_stop_all`): a forwarded interrupt is handed to Linux even when the run
  is over; the host hands any vector still in service to Linux's handler when a CPU leaves the foreign world (and logs it);
  every host call after the stop ends the CPU's run; a CPU that stays in XNU without a host call for `recall_secs`
  (default 5 s) is recalled with NMIs ([debugging.md](debugging.md#stopping-a-run)).
- **Restricted physmap**: only the carve-outs are mapped; an access to unrelated host RAM faults instead of silently
  corrupting it.
- **Self-test** covers sleeping inside a host call (`selftest_sleep`), the safety net (`selftest_tamper`), the lazily
  switched syscall MSRs in both worlds (`selftest_msr`, `BERINGIA_SELFTEST_USER=1`) and the round trip's cost
  (`selftest_trip_ns`).
- **Thread dump** (`echo 1 > /sys/module/beringia_xnu/parameters/dump`), `tools/debug/symbolize.py`, and fatal
  userspace exception logging (hosted patch 0036); since patch 0046 also user stacks (`dump=NAME`, named with
  `tools/debug/dyldsym.py`) and user-memory peeks. macOS's own logs: `beringia debug harvest`.
- **One experiment at a time**: `beringia experiment` takes a lock, boots a fresh copy of the golden image,
  takes screenshots, runs timed actions (`--do`), stops the run in order (patch 0047) and keeps everything in the run
  directory; `tools/debug/run-files.sh` reads files from a run's image afterwards.
- **Run directories, host-side console log and the watchdog**: [debugging.md](debugging.md).
- **Host isolation tests**: `tests/host/` memcheck/fpcheck pass on a quiet host and detect deliberate corruption.

The 2026-11-27 audit of the M5 work, with every finding and what was done about it, is
[audit/2026-11-27-m5-session-audit.md](audit/2026-11-27-m5-session-audit.md); the display work is audited in
[audit/2026-11-28-p1-accelerator-audit.md](audit/2026-11-28-p1-accelerator-audit.md).
