<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Performance, limitations and safety nets as of 2026-12-02

A record, moved out of [current-issues.md](../current-issues.md) on 2026-12-16 so that file holds only open problems.
It was written on 2026-12-01..02 and not re-checked since; parts are known to be out of date (the system image is no
longer one hand-built APFS volume, 8 hosted CPUs are the default, macOS is 26.5.1). The world switch's cost is
superseded by [2026-12-09-boot-speed.md](2026-12-09-boot-speed.md).

Performance, Known limitations and Safety nets below were recorded on 2026-12-01..02 and were not re-checked on
2026-12-07; the runs they cite from before 2026-12-04 are archived on E: and were not re-opened. They stay as background for the
problems above.

## Performance

Measured with `tools/perf` ([usage.md](../usage/display.md#measuring-the-display)) on the Chrome demo at 1920x1080 with 4 hosted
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

### A write-back framebuffer, icon caches and the VBL grid (2026-12-01, evening)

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

### More hosted CPUs, and what an idle one costs Linux (T17, 2026-12-02)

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

### Where a hosted CPU's time goes (T15, 2026-12-02)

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
  ([research/2026-12-09-boot-speed.md](2026-12-09-boot-speed.md)). What that did to a boot, two boots each at 1, 2, 4, 6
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

## Known limitations and deliberate bring-up choices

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

## Safety nets now in place

- **State safety net** (`beringia_host.ko statecheck=1`, default, load-time only): after exits from the foreign
  world, CR8, DR7, IA32_PAT, EFER, IA32_APIC_BASE, DEBUGCTL, MTRR_DEF_TYPE, MISC_ENABLE and the PMU controls are
  compared with Linux's values; differences are logged once and restored. CR8 and DR7 are compared at every exit; the
  MSRs, whose reads leave a Hyper-V guest, at most once in `statecheck_us` (1 ms) on a CPU and when its run ends. A
  changed IA32_APIC_BASE, or an MSR that cannot be written back, ends the run. CR4: the foreign world runs with
  Linux's less UMIP, the switch itself puts Linux's back at any exit that finds another value, and the net reports it.
- **The stop brings every CPU back** (`bh_cpu_stop_all`): a forwarded interrupt is handed to Linux even when the run
  is over; the host hands any vector still in service to Linux's handler when a CPU leaves the foreign world (and logs it);
  every host call after the stop ends the CPU's run; a CPU that stays in XNU without a host call for `recall_secs`
  (default 5 s) is recalled with NMIs ([debugging.md](../debugging/stopping-and-wedges.md#stopping-a-run)).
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
- **Run directories, host-side console log and the watchdog**: [debugging.md](../debugging.md).
- **Host isolation tests**: `tests/host/` memcheck/fpcheck pass on a quiet host and detect deliberate corruption.

The 2026-11-27 audit of the M5 work, with every finding and what was done about it, is
[audit/2026-11-27-m5-session-audit.md](../audit/2026-11-27-m5-session-audit.md); the display work is audited in
[audit/2026-11-28-p1-accelerator-audit.md](../audit/2026-11-28-p1-accelerator-audit.md).
