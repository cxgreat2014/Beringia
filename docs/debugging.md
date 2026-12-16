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

## Topics on their own pages

These are under [debugging/](debugging/):

- [Stopping a run, wedged CPUs and NMIs](debugging/stopping-and-wedges.md): [Stopping a run](debugging/stopping-and-wedges.md#stopping-a-run), [The run-time wedge watch](debugging/stopping-and-wedges.md#the-run-time-wedge-watch), [NMIs in a host call](debugging/stopping-and-wedges.md#nmis-in-a-host-call).
- [WSL: recovery, restarts and the watchdog](debugging/wsl.md): [Recovering a wedged WSL VM](debugging/wsl.md#recovering-a-wedged-wsl-vm), [Restarting WSL and the console log](debugging/wsl.md#restarting-wsl-and-the-console-log), [The watchdog](debugging/wsl.md#the-watchdog).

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
pixels of the one before is its line alone, `=prev`: [crates/shots](../crates/shots/src/lib.rs)), `dump-<P>.txt`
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
  [Restarting WSL and the console log](debugging/wsl.md#restarting-wsl-and-the-console-log)). **This is the primary crash record.**
  While a run is armed the watchdog copies the run's part of it into the run directory (see
  [The watchdog](debugging/wsl.md#the-watchdog)).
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
	beringia debug symbolize ~/beringia-work/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped
```

Every thread is printed with its name, state, priority, wait event, continuation and a frame-pointer backtrace;
`beringia debug symbolize` annotates every slid kernel address (`0xffffff80...`) with `symbol+offset` (`--slide`, default
`0x20000000`; `--nm`, default `$NM`, else `/usr/lib/llvm-21/bin/llvm-nm`). Wait events are usually the
address of the object waited on, so they symbolize too (e.g. `_max_cpus_initialized`). The same command works on panic
backtraces. The walk takes no lock, so it refuses to run with more than one hosted CPU.

## Where is a user process stuck?

Write a process name (a substring, or `*` for all) instead of `1`: the dump then also prints, for each thread of the
matching processes, its saved user RIP/RSP and a frame-pointer walk of its user stack, and per process the main
image's address and the dyld shared cache slide. `beringia debug dyldsym` names the frames from the shared cache
itself (its `.map` and the images' symbol tables; the cache must be the one on the booted image, e.g. from the tree
the image was built from):

```sh
echo WindowServer > /sys/module/beringia_xnu/parameters/dump
dmesg | grep 'BERINGIA dump' | sed 's/^.*BERINGIA dump: //' > dump.txt
beringia debug dyldsym "$ROOT/System/Library/dyld/dyld_shared_cache_x86_64h" < dump.txt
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
dmesg | beringia debug peek2bin code.bin                     # prints the base address
objdump -D -b binary -m i386:x86-64 --adjust-vma=0x10dbe4a00 code.bin
```

## macOS's own logs

macOS keeps its unified log (tracev3), launchd's log and its crash reports on the system image. After a run (the
image is in use while XNU runs), copy them out as root (`beringia experiment` does this itself):

```sh
sudo env BERINGIA_UNIFIEDLOG=/path/to/unifiedlog_iterator BERINGIA_APFS_KO=/path/to/linux-apfs-rw/apfs.ko \
  beringia debug harvest            # the newest run's disk (its meta.txt) into its macos-logs/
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

`beringia debug harvest` now stores the archive's files by SHA-256 under `<runs>/../shared/uuidtext/` and leaves
`logarchive/refs.tsv` in the run (`path<TAB>sha256` per line; `dsc/` and the uuidtext directories). To decode such a
run, assemble a symlink tree first:

```sh
beringia debug logarchive assemble RUN/macos-logs/logarchive /tmp/decoded \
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
sudo beringia debug fbshot shot.png                   # one PNG
sudo beringia debug fbshot --every 5 shots/           # a series: one every 5 s until interrupted
sudo beringia debug fbshot --series shots/ NAME.png   # one more in a series
```

The PNGs are lossless (8-bit RGBA, the framebuffer's X byte kept as alpha). A series keeps `frames.tsv`, a line per
screenshot, and a screenshot with the pixels of the series' last one is its line alone (`=prev`), not a file; a name
that exists is not written over ([crates/shots](../crates/shots/src/lib.rs) has the format and reads it).

Old screenshot series are migrated in place; nothing is deleted until the PNG has been read back and compared with
the BMP/raw:

```sh
beringia debug shots-to-png bmp DIR [--apply] [--manifest FILE]
beringia debug shots-to-png raw DIR [--apply] [--stop-after-io-errors 2]
beringia debug shots-to-png verify-bmp-manifest DIR MANIFEST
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
[crates/shots](../crates/shots/src/lib.rs)), MS being the guest's
`mach_absolute_time()` in ms (not a `kern.boottime` offset), within `BERINGIA_GPUD_PRESENT_DUMP_WINDOW=FROM_MS-TO_MS`
(default `0-120000`), at most one every `BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS` (250) and `BERINGIA_GPUD_PRESENT_DUMP_MAX`
(240 files) in all. Each frame is recorded synchronously and delays that PRESENT by some tens of milliseconds (hashing
and, for a new image, the PNG); unset, it costs nothing ([crates/gpud/README.md](../crates/gpud/README.md)).

## Useful module parameters

| Parameter | Effect |
|---|---|
| `beringia_host.ko statecheck=1` | (default; load-time only) the state safety net: Linux's unswitched CPU state is compared after foreign-world exits, reported and restored: CR4, CR8 and DR7 at every exit, the MSRs at most once in `statecheck_us`. |
| `beringia_host.ko recall_secs=5` | (default; writable) seconds a stopping hosted CPU may stay in the foreign world without a host call before it is recalled with an NMI; 0: never ([Stopping a run](debugging/stopping-and-wedges.md#stopping-a-run)). |
| `beringia_host.ko wedge_secs=3 wedge_nmis=3`, `beringia_xnu.ko debug_wedge=N` | (defaults; writable) the run-time wedge watch: report a running CPU after this many seconds in XNU without a host call, and send it this many diagnostic NMIs; `debug_wedge` wedges CPU N on purpose ([The run-time wedge watch](debugging/stopping-and-wedges.md#the-run-time-wedge-watch)). |
| `beringia_xnu.ko debug_halt_spin=N`, `debug_halt_drop=N`, `debug_halt_calls=N`, `debug_halt_block=N` | (debug, writable, default -1) from the halt on, hosted CPU N spins in XNU with interrupts off, drops its next forwarded interrupt, makes host calls in a loop with interrupts off, or sleeps 15 s in a host call ([Stopping a run](debugging/stopping-and-wedges.md#stopping-a-run)). |
| `beringia_host.ko selftest_sleep=N selftest_tamper=1` | self-test: every Nth host call sleeps in `bh_idle`; the test kernel changes IA32_PAT behind the host's back. |
| `beringia_host.ko selftest_msr=1` | self-test: each test CPU's kernel writes IA32_CSTAR, as a hosted kernel writes its syscall MSRs, and reads it and its TSC_AUX back after every host call: they must stay its own whatever Linux ran on that CPU meanwhile. With `BERINGIA_SELFTEST_USER=1`, `beringia selftest` also keeps a user process returning to user mode on each of the test's Linux CPUs (`beringia debug user-return-check`): its CPU number, which the vDSO takes from TSC_AUX, must always be right, and the test must count returns that put Linux's MSRs back. After every self-test the syscall MSRs, TSC_AUX and IA32_PAT of those Linux CPUs must be what they were before it. |
| `beringia_host.ko selftest_trip_ns=N` | self-test: fails when the shortest round trip of a yield, timed by the test kernel, is over N ns (it is always reported). About 1.4 us in a Hyper-V guest; one instruction of the switch that the hypervisor intercepts adds 0.3 us or more. |
| `beringia_host.ko selftest_tr=1` | self-test: a host call between a GDT load and its TR load must leave the TSS descriptor available and the TR as it was ([NMIs in a host call](debugging/stopping-and-wedges.md#nmis-in-a-host-call)). |
| `beringia_host.ko selftest_nmi=N` | self-test: N software NMIs into the test kernel's host calls, at all four points of `debug_hc_nmi`; each must be held, handed to Linux and claimed ([NMIs in a host call](debugging/stopping-and-wedges.md#nmis-in-a-host-call)). |
| `beringia_host.ko debug_hc_nmi=N debug_hc_nmi_at=M`, `debug_hc_nmi_cpu=C debug_hc_nmi_nr=X debug_hc_nmi_a1=Y` | (debug; writable; defaults 0, 0, -1, -1, -1) N software NMIs (`int $2`) into host calls of hosted CPU C with number X and first argument Y (-1: any), at the points of mask M: 1 on the way in, 2 on the way back, 4 and 8 inside the two switches. Each is claimed as the host's (D line, or `an NMI found Linux CPU` once held). Write M last: it arms them ([NMIs in a host call](debugging/stopping-and-wedges.md#nmis-in-a-host-call)). |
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
| `beringia_xnu.ko stats_timing=0` | (default; writable) 1: also time every host call in the loader, by kind, and count the forwarded Linux vectors, in a line for all CPUs every `stats_secs` (`xnu: handling, all CPUs, ...`, `xnu: forwarded vectors, ...`); with XNU's `beringia_hcstats=1` (hosted patch 0063: `BERINGIA hc N KIND: ...`, the round trips XNU sees) `beringia perf hcstats RUN_DIR` gives each kind's world-switch cost. |
| `beringia_xnu.ko stats_secs=30` | (default; writable) every 30 s one line per hosted CPU: the share of the time it gave back to Linux in `BERINGIA_CALL_IDLE` and its host calls a second by kind (`xnu: cpu N: 30.0 s, idle 92.4% (412/s), timer ...`; `native/linux/loader/cpustats.c`); 0: none. |
