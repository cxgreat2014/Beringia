<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Using and contributing to Beringia

A practical guide to the repository: what each part does, how to build and run it, and where to make changes.

## Components

| Path | Module | Role |
|---|---|---|
| `native/linux/host/` | `beringia_host.ko` (GPL-2.0) | The only code that touches Linux internals: carve-out RAM, the x86_64 world switch, interrupt forwarding, CPU threads, timers, host files, logging, and the Linux ends of the devices: `/dev/beringia-fb` (`fb.c`), `/dev/beringia-input` (`input.c`), the network device `beringia0` (`net.c`), the console channel `/dev/beringia-chan` (`chan.c`), the remote Metal devices' rings `/dev/beringia-gpu` (`gpu.c`), BeringiaFS's server end `/dev/beringia-fs` (`fs.c`), and the device events that wake a hosted kext (`event.c`). |
| `native/linux/loader/` | `beringia_xnu.ko` (APSL-2.0) | Loads XNU (Mach-O, slid headers, local relocations), builds boot_args/EFI map/device tree/page tables, dispatches host calls, serves the disk (`disk=PATH`). |
| `patches/xnu/` | patches + ABI | `patches/xnu/build/` (build on Linux) and `patches/xnu/hosted/` (the BERINGIA machine glue, BeringiaPlatform included), plus `native/include/beringia/abi.h`, the shared ABI. |
| `native/macos/kexts/` | (APSL-2.0, BSD-2-Clause-Patent) | The hosted machine's device drivers: `BeringiaDisk`, `BeringiaSMC`, `BeringiaFramebuffer` (with the virtual PCI GPU and the accelerators), `BeringiaInput`, `BeringiaNet` ([../native/macos/kexts/README.md](../native/macos/kexts/README.md)). |
| `gpu/cpu-metal/` | (GPL-2.0-or-later) | The CPU Metal plugin (from xnulinux) and the scripts that cross-build it and its dependencies for x86_64 macOS on Linux. |
| `gpu/dxg/` | (GPL-2.0-or-later) | Mesa's dozen (Vulkan on the host's GPU through `/dev/dxg`), metal2vulkan's tests on it, and xnulinux's remote renderer: its server on Linux and its client in the CPU Metal bundle ([ADR 0008](adr/0008-remote-metal-device.md) stage 0). |
| `scripts/` | (GPL-2.0) | The shell that is left: `scripts/lib/env.sh` (the environment, from `beringia env --shell`), the WSL2 kernel, memory reservation and log limits (`scripts/host/`), the CI checks (`scripts/ci/`), the ramdisk and Chrome fetch. The toolchain, the XNU build, the prelinked kernel, boot, stop, experiments and the self-test are `beringia` subcommands, the build registry is `cargo xtask artifacts` ([ADR 0015](adr/0015-rust-first-layout.md)); the watchdog is `beringiad.exe` (`crates/winhost`). |
| `tools/` | (GPL-2.0, BSD-3-Clause in `tools/kc`) | Prelinked-kernel linker helpers, disk-image tools, debugging, input and viewer, network, macOS-side probes ([../tools/README.md](../tools/README.md)). |
| `docs/` | (GPL-2.0) | Architecture, plan, ADRs, setup, current issues, debugging, this guide. |
| `tests/` | (GPL-2.0) | Host isolation tests and recorded self-test results. |

The two modules meet **only** at `native/linux/host/include/beringia/host.h` (MIT), a small C interface of plain integer types and
opaque handles. XNU-side code talks to the host through `native/include/beringia/abi.h` (MIT), the `beringia_call` ABI.

## Build once

On a new machine (the runtime distribution a release carries, [release.md](release.md)), the control panel's
first-run page does all of this ([control-panel.md](control-panel.md#first-run)); by hand, one command builds
everything from what the control panel downloaded (the KDK's disk image and Apple's full update package):

```sh
beringia setup --json --kdk-file Kernel_Debug_Kit_26.5.1_build_25F80.dmg --update-file <Apple's update>.zip
```

Its steps (`crates/cli/src/install/setup.rs`), each skipped when its inputs and output are unchanged, so a stopped setup goes on
where it stopped: runtime.link (the runtime's prebuilt artifacts into `BERINGIA_WORK`/`BERINGIA_BUILD`), kdk.import
(the KDK's package checked for Apple's signature, then expanded), key.check, toolchain, xnu.build, kc.link,
update.unpack, cryptexes (one bootstrap boot runs macOS's own RawImagePatch: `beringia image cryptexes`),
image.build (`beringia image build`) and the golden image: image.prepare (`beringia image prepare`, no boot) where
the user makes their account in macOS's own setup at the first start, which is the default, or image.warm
(`beringia image warm`, three boots) for the ready-made account `beringia` (`beringia setup --account ready`;
[ADR 0018](adr/0018-the-user-sets-macos-up.md)). `beringia doctor` names the image the mode wants and, in the first
mode, where the user's system disk stands. A development tree runs the
builders itself:

```sh
cargo xtask build --release   # the beringia command (and the other Rust programs) into $BERINGIA_BUILD/target
cargo xtask install           # once: /usr/local/bin/beringia -> the tree's target/beringia (sudo; the panel and sudo find it), and beringia-viewer likewise
beringia toolchain setup      # Darwin cross toolchain (cctools/ld64, MIG, SDK, KDK headers)
scripts/host/wsl-kernel.sh      # build the running WSL2 kernel's source (the modules need its symbol versions)
beringia xnu prepare          # fetch xnu-12377.121.6 and apply patches/xnu/series
beringia xnu fakeroot         # header-only SDK root + libfirehose_kernel
beringia xnu build            # build the x86_64 kernel
beringia kc full        # build Beringia's kexts and link them with Apple's (your KDK) into the prelinked kernel
```

Real gates do not use these builders directly: `cargo xtask artifacts build --gate NAME` builds the registered
artifacts in dependency order and writes a manifest for each, and `cargo xtask artifacts check --gate NAME`
refuses a stale one (source `scripts/lib/env.sh` first, which needs `cargo xtask build --release` once; see `docs/development/testing.md`). The individual
builders below are for development.

Set up `.wslconfig` (the memory reservation; no kernel of your own) per [setup/wsl2.md](setup/wsl2.md), then `wsl --shutdown`.
From then on restart WSL only with `beringia.exe wsl restart` (Windows; `beringia.exe watchdog install` copies it to
`%USERPROFILE%\xnu-work\beringia.exe`; see [the console log](#the-console-log) below).
Everything Beringia downloads or builds lives under `~/beringia-work` (override with `BERINGIA_WORK`). Machine-local
paths and settings go in `local.env` (git-ignored): the carve-outs, the kernel, the boot arguments, the golden image.

Then limit the distribution's own logs: `sudo scripts/host/wsl-logs.sh` (`--check` reports and changes nothing). The
modules print millions of kernel lines a day while XNU runs, and Ubuntu keeps each one three times, in the journal and
in rsyslog's `/var/log/syslog` and `/var/log/kern.log`, the last two with no size limit: they reached 7.8 GB in one
week, and a full drive stops every run. Afterwards the kernel's lines are kept once, in the journal, which keeps at
most 6 GiB (about three days of the busiest week measured; `journalctl -k`, or `journalctl -k -b -1` for the VM's
previous boot), and rsyslog's files rotate at 50 MB. The measurements and the arithmetic are in
[setup/wsl2.md](setup/wsl2.md#the-distributions-logs).

The CPU Metal plugin is optional (needed for Metal; the desktop runs without it). It needs clang-21, ld64.lld-21, the
macOS SDK, Rust's `x86_64-apple-darwin` target and `glslangValidator` (`glslang-tools`), and builds LLVM, so it takes a while and about 8 GB of memory at
`-j4`:

```sh
gpu/cpu-metal/scripts/fetch-sources.sh     # metal2vulkan, Mesa, LLVM, Vulkan-Loader at pinned revisions
gpu/cpu-metal/scripts/build-m2v.sh         # the Metal-to-Vulkan bridge (Rust)
gpu/cpu-metal/scripts/build-llvm.sh        # LLVM for llvmpipe's JIT
gpu/cpu-metal/scripts/build-lavapipe.sh    # Mesa lavapipe
gpu/cpu-metal/scripts/build-vkloader.sh    # the Vulkan loader
gpu/cpu-metal/scripts/build-bundle.sh      # XnuCpuMetal.bundle in $BERINGIA_WORK/gpu/dist/
```

## Run

```sh
sudo beringia selftest          # the world switch against a tiny payload, no XNU (do this after host changes)
sudo beringia boot 60           # build the modules, load them and boot XNU; watch the console for 60 s
sudo beringia stop --run              # end the run in order and unload the modules
```

`beringia stop --run` asks macOS to shut down, waits for XNU's halt and unloads the modules. Once the unload has asked a hosted
CPU to stop, its next host call ends its run; one that stays in XNU without a host call for 5 s
(`beringia_host.ko recall_secs`) is sent NMIs, which bring it back unless XNU is past its own NMI handler's help;
[debugging.md](debugging/stopping-and-wedges.md#stopping-a-run) has the log lines and the limits.

For experiments, `beringia experiment` does a whole run as one command: a fresh disk made from the golden image
(optionally patched), screenshots at given times, timed actions, thread dumps, an orderly stop, macOS's own logs and a
summary, all in the run directory. Its header lists the options; [debugging.md](debugging.md) explains the evidence.
One run per instance at a time: `beringia boot` and `beringia stop --run` take the instance's lock. Two instances can run at once
([Two runs at once](usage/stress-and-instances.md#two-runs-at-once)).

Each run's disk is a device-mapper snapshot of the golden image (`beringia disk copy`): the run's writes go to a
sparse file, `$BERINGIA_WORK/runs/RUN_ID/disk.cow`, and the disk is `/dev/mapper/beringia-RUN_ID`. It is made in a
fraction of a second, where the copy took about a minute and 31 GB. It needs the `dm-snapshot` module, which the WSL
kernel does not ship: `beringia disk copy` loads `$LINUX_KDIR/drivers/md/dm-snapshot.ko` when the kernel tree has built
its modules, or the one `scripts/host/dm-snapshot.sh` builds. Without it, or with `BERINGIA_DISK_MODE=copy`, the run
gets a copy as before. After a restart of the WSL VM, `beringia disk attach RUN_ID` makes a kept run's
snapshot again from its files (`tools/debug/run-files.sh` does this by itself). The last `BERINGIA_KEEP_COPIES`
(default 2) disks of each instance are kept, and so is any disk a loaded run uses; no disk is made with less than
`BERINGIA_DISK_FREE_GIB` (16) GiB free, since a full file system invalidates a snapshot mid-run.

### The console log

WSL writes the VM's kernel console (`.wslconfig` `debugConsoleLogFile`) to one file,
`%USERPROFILE%\xnu-work\logs\wsl-console.log`. It is not reopened or overwritten when the VM starts, crashes or resets:
WSL appends to it at every VM start (120 boots, 2.9 GB from 2026-11-26 to 2026-12-07). `beringia.exe wsl restart`,
the one way to restart WSL on purpose, rotates it between the shutdown and the start: the old file becomes
`logs\wsl-console-<yyyyMMdd-HHmmss>.log`, the newest such file stays in `logs\`, the older ones go to
`--archive-dir` (default `E:\beringia-archive\console-logs`) once WSL is up again (written through and checked on the disk before they leave C:;
not while `%USERPROFILE%\xnu-work\console-archive.hold` exists). runq-service also rotates it when it finds WSL down
(after a crash or the watchdog's shutdown) and starts it again. A VM that resets and is started again at once by
something else is not rotated then; the next rotation takes those bytes too. A run directory gets only the run's part
of it (`console.log`, at most 64 MB, from the watchdog), and `beringia experiment` checks that at the end of the run
(`console_check=` in `meta.txt`).
[debugging.md](debugging/wsl.md#restarting-wsl-and-the-console-log) has the details.

### Old screenshots and log archives

Legacy screenshot directories are migrated with `beringia debug shots-to-png bmp|raw DIR [--apply]`: one lossless
PNG per distinct picture, a `frames.tsv` for the series, and a raw deleted only after its PNG is read back and equal.
`beringia debug harvest` keeps a run's `logarchive` by content under `<runs>/../shared/uuidtext/<sha256>` and leaves
`logarchive/refs.tsv`; `beringia debug logarchive assemble ... --store DIR` rebuilds the symlink tree for the
decoder. [debugging.md](debugging.md#migrated-log-archives-refstsv) has the commands and the `evidence` path caveat.

### Running the desktop

```sh
sudo beringia desktop            # boots to the desktop in a Windows window; close the window (or Ctrl-C, or close the terminal) to end
sudo beringia desktop --stop     # the same end, from another terminal
```

`beringia desktop` is the entry for using the hosted macOS. It boots a snapshot of the golden image on the GPU display path
(the remote Metal device, presents through `beringia-gpud`) with the network up, and shows it in an ordinary Windows
window ([the desktop's window](usage/display.md#the-desktops-window)), which takes the keyboard and the pointer (the Windows key is
Command, Alt is Option) and plays the sound. It writes two things into the
snapshot, both parts of Beringia that macOS runs: this tree's CPU Metal bundle, and `beringia-chand`, macOS's end of
the console channel ([below](usage/network-and-folders.md#a-shell-and-commands-without-the-network)), so `beringia exec` and
`console` work on this run, and `beringia-displays-agent`, the borderless windows' end in macOS
([below](usage/display.md#borderless-windows)), with its Accessibility allowed and one Space across the displays. Nothing of the tests
goes in: no probe, no test window, no test's permission grant, no sshd
(the test in `crates/cli/src/desktop/desktop.rs`; `tests/tools/test_desktop_entry.py` until 2026-12-14). What is on the screen is macOS's own: the desktop of a new
account has the widgets macOS puts there (a calendar, a weather widget that asks for the location). When it ends,
macOS is shut down, the network and the daemon are stopped and the run's macOS logs are harvested into its run
directory. `tests/acceptance/display-acceptance.sh` is the acceptance test of the same path, with its probes on the screen and the
window's rate logged; `tests/e2e/chrome-desktop.sh` tests applications on the software display path.

### Everything else about running it

Each of these has its own page under [usage/](usage/):

- [The display](usage/display.md): [Borderless windows](usage/display.md#borderless-windows), [Measuring the display](usage/display.md#measuring-the-display), [Metal on the host's GPU for one process (ADR 0008, stage 0)](usage/display.md#metal-on-the-hosts-gpu-for-one-process-adr-0008-stage-0).
- [Applications and sound](usage/applications.md): [Running Google Chrome](usage/applications.md#running-google-chrome), [Safari and other applications](usage/applications.md#safari-and-other-applications), [Sound](usage/applications.md#sound), [Probes inside macOS](usage/applications.md#probes-inside-macos).
- [Network, shells and Windows folders](usage/network-and-folders.md): [ssh into macOS](usage/network-and-folders.md#ssh-into-macos), [A shell and commands without the network](usage/network-and-folders.md#a-shell-and-commands-without-the-network), [Windows folders in macOS](usage/network-and-folders.md#windows-folders-in-macos), [Windows folders as macOS volumes without the network (BeringiaFS)](usage/network-and-folders.md#windows-folders-as-macos-volumes-without-the-network-beringiafs).
- [The stress test and two instances](usage/stress-and-instances.md): [The 30-minute stress test](usage/stress-and-instances.md#the-30-minute-stress-test), [Two runs at once](usage/stress-and-instances.md#two-runs-at-once).

## Changing XNU

XNU changes are **patches**, one topic per patch, generated from a git tree, never ad-hoc scripts:

```sh
# $BERINGIA_XNU_SRC is a checkout of xnu-12377.1.9 with the series applied (beringia xnu prepare).
#   edit, then commit per topic ("hosted: ..." or "build: ...")
beringia xnu export            # regenerate patches/xnu/ and patches/xnu/series from those commits
beringia xnu prepare --check   # verify the series applies to a pristine tag
beringia xnu build             # rebuild the kernel
beringia kc full         # and the prelinked kernel that contains it
```

Hosted changes are guarded by `beringia_hosted()` so a non-hosted build still behaves as stock XNU.

## Changing the host or loader

`native/linux/host/` (GPL) may use Linux internals but must not include XNU code. `native/linux/loader/` (APSL) must not use Linux headers or
functions beyond the module ABI and `host.h`. Every source file carries an `SPDX-License-Identifier`
(`scripts/check-spdx.sh` checks it).

- `native/linux/host/arch/x86_64/world_asm.S`, `world.c`, `world.h` — the world switch. Read these first if touching CPU state;
  offsets are fixed by hand and checked with `_Static_assert`.
- `native/linux/host/mem.c` — carve-out claim and physical-address access for host services.
- `native/linux/host/cpu.c` — CPU threads, idle waits (`bh_idle`), kicks, one-shot timers (`bh_timer_set`), the stop
  (`bh_cpu_stop_all`, which recalls a CPU that does not come back with an NMI).
- `native/linux/host/fb.c`, `native/linux/host/input.c`, `native/linux/host/net.c`, `native/linux/host/chan.c`, `native/linux/host/gpu.c`, `native/linux/host/fs.c` — `/dev/beringia-fb`,
  `/dev/beringia-input`, `beringia0`, `/dev/beringia-chan`, `/dev/beringia-gpu`, `/dev/beringia-fs`.
- `native/linux/host/event.c` — device events (ABI 5): `bh_device_event`, the host's way to wake a hosted kext.
- `native/linux/host/selftest.c`, `selftest_asm.S` — the payload `selftest=1` runs instead of XNU.
- `native/linux/loader/macho.c` — Mach-O parse, segment placement, local relocations, header slide.
- `native/linux/loader/boot.c` — boot_args, EFI memory map, the flattened device tree, boot page tables.
- `native/linux/loader/hostcalls.c` — the `enum beringia_call` dispatch.

## The host-call ABI in one page

XNU calls the host via `beringia_hook(nr, a1, a2)` (SysV: `rdi=nr, rsi=a1, rdx=a2`, `rax=result`). The host switches
to the Linux world for the call's duration and dispatches `ldr_hostcall`, with interrupts and preemption off (a
service that waits, such as the idle wait, turns them on while it sleeps). The calls:

| Numbers | Calls |
|---|---|
| 1-4 | `CONSOLE`, `PANIC`, `HALT`, `MARK` |
| 16-19 | `FORWARD_IRQ`, `SET_TIMER`, `IDLE`, `IPI` |
| 20 | `CPU_START` (a secondary CPU: the host runs a thread for it on Linux CPU `linux_cpu` + its number) |
| 21 | `YIELD` |
| 32-35 | `WALLCLOCK`, `RANDOM`, `BLOCK_RW`, `BLOCK_INFO` |
| 36-38 | `INPUT_READ`, `NET_SEND`, `NET_RECV` (made only by kexts; an older loader answers `-ENOSYS`) |
| 39-41 | `GPU_OPEN`, `GPU_KICK`, `GPU_CLOSE`: the remote Metal device's ring ([ADR 0008](adr/0008-remote-metal-device.md); made only by `BeringiaMetalAccelerator`'s user client; `native/linux/host/gpu.c` serves them for `beringia-gpud`, [crates/gpud](../crates/gpud/README.md), and answers `-ENODEV` while no daemon runs) |
| 42-43 | `CHAN_WRITE`, `CHAN_READ`: the console channel (kext-only; `CHAN_WRITE(0, 0)` is a reset) |
| 44-46 | `FS_OPEN`, `FS_KICK`, `FS_CLOSE`: BeringiaFS's ring ([ADR 0010](adr/0010-host-filesystem.md); made only by `BeringiaFS`; `native/linux/host/fs.c` gives it to `beringia-fsd`) |

Numbers, arguments and the shared structures (`beringia_shared`, per-CPU pending words, the block, input and network
records) are in `native/include/beringia/abi.h`; its version (`BERINGIA_ABI_VERSION`, now 5: `device_events` and
`BERINGIA_PENDING_DEVICE`, the host's way to wake a hosted kext) changes when the kernel's side changes.

## What to read next

- [architecture.md](architecture.md) — the two-world model, memory layout, interrupt model, devices.
- [current-issues.md](current-issues.md) — what works, what is open, every known limitation.
- [debugging.md](debugging.md) — how to boot, read panics, symbolize, and recover.
- [plan.md](plan.md) and [../ROADMAP.md](../ROADMAP.md) — where the project is going and the milestones.
- [adr/](adr/) — why the design is this way (real physical memory, full world switch, interrupt forwarding, …).

## Ground rules for contributions

- No Apple binaries in the repository (kernels, kexts, KCs, trust caches, SDKs, disk images).
- Respect the license line (`native/linux/host/` GPL, `native/linux/loader/`/`patches/xnu/` APSL, `native/macos/kexts/` APSL except `BeringiaNet` BSD-2-Clause-Patent, `tools/kc` BSD-3-Clause, interface headers MIT); code adapted from
  xnulinux keeps its license and says where it came from.
- A step is done when its check is observed and recorded (a run directory, a log line, a test).
- Decisions with real alternatives get an ADR in `docs/adr/`.
