<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Using and contributing to Beringia

A practical guide to the repository: what each part does, how to build and run it, and where to make changes.

## Components

| Path | Module | Role |
|---|---|---|
| `native/linux/host/` | `beringia_host.ko` (GPL-2.0) | The only code that touches Linux internals: carve-out RAM, the x86_64 world switch, interrupt forwarding, CPU threads, timers, host files, logging, and the Linux ends of the devices: `/dev/beringia-fb` (`fb.c`), `/dev/beringia-input` (`input.c`), the network device `beringia0` (`net.c`), the console channel `/dev/beringia-chan` (`chan.c`), the remote Metal devices' rings `/dev/beringia-gpu` (`gpu.c`), BeringiaFS's server end `/dev/beringia-fs` (`fs.c`), and the device events that wake a hosted kext (`event.c`). |
| `native/linux/loader/` | `beringia_xnu.ko` (APSL-2.0) | Loads XNU (Mach-O, slid headers, local relocations), builds boot_args/EFI map/device tree/page tables, dispatches host calls, serves the disk (`disk=PATH`). |
| `xnu/` | patches + ABI | `patches/xnu/build/` (build on Linux) and `patches/xnu/hosted/` (the BERINGIA machine glue, BeringiaPlatform included), plus `native/include/beringia/abi.h`, the shared ABI. |
| `native/macos/kexts/` | (APSL-2.0, BSD-2-Clause-Patent) | The hosted machine's device drivers: `BeringiaDisk`, `BeringiaSMC`, `BeringiaFramebuffer` (with the virtual PCI GPU and the accelerators), `BeringiaInput`, `BeringiaNet` ([../native/macos/kexts/README.md](../native/macos/kexts/README.md)). |
| `gpu/cpu-metal/` | (GPL-2.0-or-later) | The CPU Metal plugin (from xnulinux) and the scripts that cross-build it and its dependencies for x86_64 macOS on Linux. |
| `gpu/dxg/` | (GPL-2.0-or-later) | Mesa's dozen (Vulkan on the host's GPU through `/dev/dxg`), metal2vulkan's tests on it, and xnulinux's remote renderer: its server on Linux and its client in the CPU Metal bundle ([ADR 0008](adr/0008-remote-metal-device.md) stage 0). |
| `scripts/` | (GPL-2.0) | Toolchain, XNU build, prelinked kernel, WSL2 kernel and memory reservation, boot, stop, experiments, self-test, watchdog. |
| `tools/` | (GPL-2.0, BSD-3-Clause in `tools/kc`) | Prelinked-kernel linker helpers, disk-image tools, debugging, input and viewer, network, macOS-side probes ([../tools/README.md](../tools/README.md)). |
| `docs/` | (GPL-2.0) | Architecture, plan, ADRs, setup, current issues, debugging, this guide. |
| `tests/` | (GPL-2.0) | Host isolation tests and recorded self-test results. |

The two modules meet **only** at `native/linux/host/include/beringia/host.h` (MIT), a small C interface of plain integer types and
opaque handles. XNU-side code talks to the host through `native/include/beringia/abi.h` (MIT), the `beringia_call` ABI.

## Build once

On a new machine (the runtime distribution a release carries, [release.md](release.md)), one command builds
everything from what the control panel downloaded (the KDK's disk image and Apple's full update package):

```sh
beringia setup --json --kdk-file Kernel_Debug_Kit_26.5.1_build_25F80.dmg --update-file <Apple's update>.zip
```

Its steps (`crates/cli/src/install/setup.rs`), each skipped when its inputs and output are unchanged, so a stopped setup goes on
where it stopped: runtime.link (the runtime's prebuilt artifacts into `BERINGIA_WORK`/`BERINGIA_BUILD`), kdk.import
(the KDK's package checked for Apple's signature, then expanded), key.check, toolchain, xnu.build, kc.link,
update.unpack, cryptexes (one bootstrap boot runs macOS's own RawImagePatch: `beringia image cryptexes`),
image.build (`beringia image build`) and image.warm (`beringia image warm`). A development tree runs the
builders itself:

```sh
cargo xtask build --release   # the beringia command (and the other Rust programs) into $BERINGIA_BUILD/target
cargo xtask install           # once: /usr/local/bin/beringia -> the tree's target/beringia (sudo; the panel and sudo find it)
beringia toolchain setup      # Darwin cross toolchain (cctools/ld64, MIG, SDK, KDK headers)
scripts/host/wsl-kernel.sh      # build the running WSL2 kernel's source (the modules need its symbol versions)
beringia xnu prepare          # fetch xnu-12377.121.6 and apply patches/xnu/series
beringia xnu fakeroot         # header-only SDK root + libfirehose_kernel
beringia xnu build            # build the x86_64 kernel
beringia kc full        # build Beringia's kexts and link them with Apple's (your KDK) into the prelinked kernel
```

Real gates do not use these builders directly: `scripts/build/artifacts.sh --gate NAME` builds the registered
artifacts in dependency order and writes a manifest for each, and `tools/build/check_artifacts.py --gate NAME`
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
[debugging.md](debugging.md#stopping-a-run) has the log lines and the limits.

For experiments, `beringia experiment` does a whole run as one command: a fresh disk made from the golden image
(optionally patched), screenshots at given times, timed actions, thread dumps, an orderly stop, macOS's own logs and a
summary, all in the run directory. Its header lists the options; [debugging.md](debugging.md) explains the evidence.
One run per instance at a time: `beringia boot` and `beringia stop --run` take the instance's lock. Two instances can run at once
([Two runs at once](#two-runs-at-once)).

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
[debugging.md](debugging.md#restarting-wsl-and-the-console-log) has the details.

### Old screenshots and log archives

Legacy screenshot directories are migrated with `tools/archive/shots_to_png.py bmp|raw DIR [--apply]`: one lossless
PNG per distinct picture, a `frames.tsv` for the series, and a raw deleted only after its PNG is read back and equal.
`beringia debug harvest` keeps a run's `logarchive` by content under `<runs>/../shared/uuidtext/<sha256>` and leaves
`logarchive/refs.tsv`; `beringia debug logarchive assemble ... --store DIR` rebuilds the symlink tree for the
decoder. [debugging.md](debugging.md#migrated-log-archives-refstsv) has the commands and the `evidence` path caveat.

### Running the desktop

```sh
sudo beringia desktop            # boots to the desktop in a Windows window; close the window (or Ctrl-C) to end
sudo beringia desktop --stop     # the same end, from another terminal
```

`beringia desktop` is the entry for using the hosted macOS. It boots a snapshot of the golden image on the GPU display path
(the remote Metal device, presents through `beringia-gpud`) with the network up, and shows it in an ordinary Windows
window ([the desktop's window](#the-desktops-window)), which takes the keyboard and the pointer (the Windows key is
Command, Alt is Option) and plays the sound. It writes two things into the
snapshot, both parts of Beringia that macOS runs: this tree's CPU Metal bundle, and `beringia-chand`, macOS's end of
the console channel ([below](#a-shell-and-commands-without-the-network)), so `beringia exec` and
`console` work on this run, and `beringia-displays-agent`, the borderless windows' end in macOS
([below](#borderless-windows)), with its Accessibility allowed and one Space across the displays. Nothing of the tests
goes in: no probe, no test window, no test's permission grant, no sshd
(the test in `crates/cli/src/desktop/desktop.rs`; `tests/tools/test_desktop_entry.py` until 2026-12-14). What is on the screen is macOS's own: the desktop of a new
account has the widgets macOS puts there (a calendar, a weather widget that asks for the location). When it ends,
macOS is shut down, the network and the daemon are stopped and the run's macOS logs are harvested into its run
directory. `tests/acceptance/display-acceptance.sh` is the acceptance test of the same path, with its probes on the screen and the
window's rate logged; `tests/e2e/chrome-desktop.sh` tests applications on the software display path.

### Borderless windows

```sh
beringia config set display.mode borderless   # desktop (the default): macOS's desktop in its window, nothing more
sudo beringia desktop
```

In the control panel it is 配置 → 显示 → 窗口模式 (整窗, 无边框 or 独立窗口), or the switch beside 打开桌面 on the overview: either
writes `display.mode`, and the next start takes it (a running macOS keeps its mode; the change is counted in the chip
at the top). A desktop window the panel opens again gets the mode's options from `beringia desktop --window-args`, as
the one `beringia desktop` starts.

In the borderless mode macOS has a second display, display 2, as large as the Windows screen (all its monitors, at the
desktop window's DPI) and lying beside display 1, the desktop window's picture. Every macOS window on display 2 is a
Windows window of its own: at its place on the Windows screen, in macOS's order, with its title in the taskbar and
Alt+Tab. Drag a window's title bar out of the desktop window and it leaves the desktop: it is carried to display 2 at the
same place on the screen and goes on following the pointer. Drag one of those windows back into the desktop window and let
go, and it is on display 1 again, wholly inside the desktop window. Closing such a window closes the macOS window. The
desktop window keeps display 1's size at the screen's DPI in this mode (one point of display 1 is one point of display 2).

How it works: `beringia-displays-agent` (`crates/displays-agent`, an Aqua LaunchAgent that every desktop image carries)
makes display 2 (a `CGVirtualDisplay`), places the two displays as the window asks (`crates/displays/src/layout.rs`; macOS
may move display 2 by a point, and the agent takes macOS's place), reports display 2's windows and moves them through
Accessibility. WindowServer draws display 2 on the remote Metal device; the plugin marks its canvases, gpud sends them to
Windows as viewer link v2's surface `BGR_LINK2_DISPLAY2`, and `beringia-windows.exe --mode borderless` cuts each window's
rectangle out of it. The pointer reaches macOS through the agent (macOS's global points), the keys through the keyboard
device as in the desktop mode. The window talks to the agent through `beringia exec` over the console channel.

`tests/acceptance/seamless.sh` is the acceptance test (one boot of `beringia desktop`, a runq job): display 2 made and
placed, an animated window on display 2 a window of its own at its size and at 119 frames/s, WindowServer's CPU on
display 2 below display 1's, the way back, and a drag carried out of the desktop window and dropped back into it (all
passed in the run of runq job `20261215-011253`).

`display.mode windows` (独立窗口) is the windows-only mode: no desktop window, every macOS window a Windows window. The
displays stand as in the borderless mode (display 1 main, display 2 beside it; making display 2 main left it without a
picture, runq 20261215-011807), the desktop window is hidden, and a notional desktop, display 1's size at the top left
of the primary monitor's work area, stands in for it. The agent moves every window that appears on display 1 (a new
window, an alert) to display 2 at the place the notional desktop gives it, so it comes up as a window of its own there.
Display 1's menu bar, its status items and the menus opened from them stay on display 1; the window shows them as
windows of their own at the same place, always on top, never taking the focus (`display.menubar hidden` drops the menu
bar but not the menus opened from it). The Dock stays at display 1's bottom and is not shown in this first version:
switch and open applications with Cmd-Tab and Spotlight. Its acceptance run is still to come (未核实 on a running
instance). A logout panics XNU ([current issues](current-issues.md)); the Accessibility grant is by path, not by MDM.

`beringia desktop` says "macOS is up" when macOS shows it, not after a fixed time. `crates/cli/src/desktop/phases.rs` watches the
boot and writes each phase to the run's `phases.log` when it is reached:

| Phase | What shows it | Seen from |
|---|---|---|
| `modules` | both kernel modules of the instance are loaded | Linux (`/proc/modules`) |
| `kernel` | XNU has started Beringia's kexts: the console channel's driver made its first host call | Linux (`/sys/class/misc/beringia-chan/stats`, `guest_calls`) |
| `windowserver` | a WindowServer process exists | macOS, over the console channel |
| `login` | `/dev/console` belongs to a user account | macOS, over the console channel |
| `desktop` | the Dock and Finder are running | macOS, over the console channel |

launchd starts the channel's daemon 12 to 17 s into the boot, after its own services, so `windowserver` is reported
then, a few seconds after WindowServer started; `login` and `desktop` are reported as they happen. In run
`20261212-043157` the watcher said kernel at 2.8 s, windowserver at 12.0 s, login at 16.9 s and desktop at 19.9 s after
the modules; the same run's logs (`tools/perf/boot-timeline.py`) have WindowServer's first line at 6.4 s, the login
at 18.7 s (loginwindow's `CreateAndSwitch`; the console was the user's about 2 s before it), the Dock at 19.3 s, Finder at 19.4 s and loginwindow's `LoginComplete` at 23.4 s. A boot
that has not reached the desktop after `DESKTOP_BOOT_TIMEOUT` seconds (default 600) is ended, with the phase it
stopped before.

`beringia start [--json]` runs the same entry and prints the phases as events, one a line
(`{"phase": "login", "state": "done", "t": 55.6}`, `t` in seconds since the command started; the `desktop` event has
the run's id; a boot that stops ends with `"state": "failed"`, the phase it did not reach, an `error` and a `help`
link into [debugging.md](debugging.md)). `beringia status [--json]` says `stopped`, `starting` or `running` and the
run's id; `beringia stop` ends the run as `beringia desktop --stop` does. A second `start` while one runs is refused.

The rest of this section is the software display path and its parts, as `beringia experiment` runs them.

The configuration that boots to the desktop (2026-11-29). The boot arguments (in `local.env` as `BERINGIA_BOOT_ARGS`):

```
-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_hide_preboot=1
beringia_no_coredump=1 beringia_pci=1 beringia_accel=0 beringia_metal=1 amfi_get_out_of_my_way=1
```

`beringia_pci=1 beringia_accel=0` gives WindowServer the framebuffer it composites into; `beringia_metal=1` names the
CPU Metal plugin for applications (it needs `amfi_get_out_of_my_way=1`, which turns off library validation; leave both
out to run without Metal). The account and the hosted settings are the golden image's: it is a warm image
(`beringia image warm`, [adr/0013-warm-golden.md](adr/0013-warm-golden.md)), made once from the container
the image builder makes (`beringia image build`, setup's image.build) by booting it, logging its account in, and booting it again until a boot's log
shows no first-time work (`beringia image warm`), so that no run is a first boot, a first login, or the boot
after one. A run writes only this tree's plugin onto its copy, and the
network comes up three seconds after the modules load:

```sh
sudo beringia experiment --note "desktop" --shots 120,180,240 \
  --image-patch '"$BERINGIA_CLI" image patch copy-into $BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle /Library/GPUBundles/XnuCpuMetal.bundle' \
  --do '3:"$BERINGIA_CLI" net up'
sudo beringia net down     # after the run
```

`--image-patch` appends the mount point to the command line, so its **last** command gets no `"$MNT"`; the others
take it from the `MNT` variable the script sets. The account is `beringia`, password `beringia` (a test account, as
xnulinux's is; it is made when the golden image is: `image patch gui-user NAME PASSWORD UID` in `beringia image warm` makes another).
No entry makes the account or writes the hosted settings into a run's copy
(`tests/tools/test_entries_boot_the_golden_account.py`). With one CPU the login takes a few minutes.

To make the golden image (a job that holds the whole machine; about 15 minutes, most of it waiting for the first boot
to settle):

```sh
beringia setup --only image.build    # the cold container (beringia image build)
beringia setup --only image.warm     # the golden image (beringia image warm)
```

`beringia image warm` leaves `system.warm.img.provenance` beside the image (the cold image's sha256, the commit, the
warm-up runs and what the last one saw); `beringia disk copy` makes no run disk from an image without one.

A run of the software display path (`beringia experiment`, `beringia demo chrome`: no gpud) is watched and used through the
framebuffer while it is up (`--keep-running` keeps XNU running after the last screenshot):

```sh
sudo -E tools/input/viewer.py                       # live window; the Windows key is Command, Alt is Option
sudo tools/input/inject.py text "hello"             # or script the keyboard and pointer
sudo tools/input/inject.py scroll down 5            # and the wheel (up, down, left, right; notches, fractions too)
sudo beringia debug fbshot out.png                  # one screenshot
```

The wheel scrolls the way it does on Windows and Linux (turned towards you, the page moves down): `image patch gui-user` turns
macOS's "natural" direction off in the account's own preferences when it makes the account
(`crates/image/src/account.rs`, `gui_user`: `com.apple.swipescrolldirection`; System Settings, Mouse, can turn it back on). macOS gets a wheel in whole notches; a
touchpad's fractions of a notch add up in the kext, but there is no pixel-precise scrolling, no momentum and no
gestures.

#### The desktop's window

On the GPU display path (`beringia desktop`, the display acceptance test) the desktop is shown by `beringia-windows.exe`, a
Windows program ([crates/windows/README.md](../crates/windows/README.md)): an ordinary window with a title bar, which
opens maximized, says it is waiting for macOS until the first frame, then shows the desktop scaled to fit with its
aspect kept (black bars around it), its frame rate in the title. The keys go by position (macOS applies its own
layout); the Windows key is Command while the window has the focus (the Start menu stays shut), Alt is Option, Alt+F4
closes the window and ends the run. Windows that the capture agent streams (Route C) open beside it, borderless.

The frames come from `beringia-gpud` through `beringia-relay` ([crates/relay/README.md](../crates/relay/README.md)), which
runs in WSLg's system distribution; the keyboard and pointer go back the same way to gpud, which writes them to
`/dev/beringia-input`. `beringia display (crates/cli/src/desktop/display.rs)` starts all of them (logs `windows-<tag>.log`, `relay-<tag>.log`,
`gpud-<tag>.log`) after `cargo xtask windows` has built them:

```sh
cargo xtask windows                  # beringia-windows.exe, poke.exe, beringia-relay into $BERINGIA_BUILD/windows
                                     # needs rustup's x86_64-pc-windows-gnu and x86_64-unknown-linux-musl, gcc-mingw-w64-x86-64
cargo xtask test-windows             # its tests, on Windows (they open windows for a few seconds each)
```

### Sound

The sound macOS plays comes out of Windows' default output device: `beringia-audiod` ([crates/audiod](../crates/audiod/README.md))
reads it from `/dev/beringia-audio` and hands it to the desktop's window, which plays it (WASAPI); the entries that show
the desktop start audiod beside the window (`beringia display (crates/cli/src/desktop/display.rs)`, log `audiod-<tag>.log`). Build it once as the
tree's owner:

```sh
cargo xtask build --release          # $BERINGIA_BUILD/target/release/beringia-audiod, and beringia-fsd
```

Without it the desktop starts without sound. macOS's end is the sound card
`BeringiaAudio.driver` (build it with `tools/audio/hal/build.sh`; the desktop entry refuses to start without it) and
the kext `BeringiaAudio` in the prelinked kernel (`beringia kc full`). In macOS the output device is
"Beringia Audio"; the volume and mute in macOS act on it. No microphone yet. The whole path:
[the sound plan](superpowers/plans/2026-12-12-sound.md).

### Running Google Chrome

Google's own Chrome for macOS (the universal DMG; it has an x86_64 slice and supports macOS 13 and later) runs in the
hosted macOS. It was first run on 2026-12-01 (run `20261201-050757`: Chrome 158, 4 CPUs, its page script running, shown
live on WSLg); run `20261201-054038` loaded `https://www.baidu.com`. Chrome is fetched on the Linux side and copied into a run's disk copy; nothing of it goes into the
repository.

```sh
scripts/apps/fetch-chrome.sh                       # as your user: $BERINGIA_WORK/apps/Google Chrome.app
make -C native/linux/host KDIR=$LINUX_KDIR && make -C native/linux/loader KDIR=$LINUX_KDIR   # as your user, just before the run
sudo beringia demo chrome [URL]              # default: the offline test page tools/macos/beringia.html
sudo env DISPLAY=:0 WAYLAND_DISPLAY=wayland-0 XDG_RUNTIME_DIR=/mnt/wslg/runtime-dir \
     python3 -I tools/input/viewer.py              # the macOS screen in a window on the Windows desktop
sudo beringia stop --run && sudo beringia net down
```

- `fetch-chrome.sh` needs 7-Zip 24.01 or later: the DMG's blocks are XZ (ULMO), and Ubuntu 24.04's 7zip is 23.01. It
  fetches the official 7-Zip 25.01 build (checked against a pinned SHA-256) when there is no new enough one. It checks
  the framework's `Versions/Current` symlink and the x86_64 slice.
- `beringia demo chrome` boots the golden image (`BERINGIA_GOLDEN`, `scripts/lib/env.sh`) on the machine's hosted CPUs
  (`BERINGIA_NCPUS`, 8 by default: Linux CPUs 1-8) with the desktop boot arguments and the CPU Metal bundle. Eight
  are not yet faster than four; what holds them back is an open problem ([current-issues.md](current-issues.md)).
  It installs Chrome to
  `/Applications`, puts the test page in `/Users/Shared`, and opens Chrome after the login through an Aqua LaunchAgent
  (`tools/macos/open-app.sh`, whose log and Chrome's own stderr are in `/var/tmp/`). It brings up the network and
  leaves the run going (`--keep-running`).
- Chrome's flags: no first-run dialogs, a mock keychain (`--use-mock-keychain`), software rendering and compositing
  (`--disable-gpu --disable-gpu-compositing`), no updater or background traffic, a throwaway profile, and its log on
  stderr. Override them with `BERINGIA_CHROME_FLAGS`. If helper processes fail, add `--no-sandbox`.
- Drive it from `tools/input/viewer.py`, or script it: `sudo tools/input/inject.py key cmd down`, `key l`, `key cmd up`,
  `text https://www.baidu.com`, `key return`.
- `viewer.py` keeps the WSL session alive. Started from a script, keep its `wsl.exe` in the foreground: WSL stops an
  idle distribution and would take the viewer and the network with it.
- Options after the URL go to `beringia experiment` as they are (`--do "250:..."`, actions while the run goes), and
  `BERINGIA_CHROME_SHOTS` replaces the screenshot times (default `120,240,360,480`).

### Two runs at once

The machine holds two runs at once ([ADR 0009](adr/0009-two-instances.md)): instance 0 and instance 1. Each has its
own modules, display, input, network and disk, half of the memory reservation (3.5 GiB of today's 7) and four Linux
CPUs. Scripts and tools take the instance from `BERINGIA_INSTANCE`:

```sh
sudo BERINGIA_INSTANCE=0 beringia demo chrome &    # instance 0: Linux CPUs 1-4, beringia0, 192.168.77.0/24
sudo BERINGIA_INSTANCE=1 beringia demo chrome      # instance 1: Linux CPUs 5-8, beringia1, 192.168.78.0/24
sudo BERINGIA_INSTANCE=1 tools/input/inject.py text hello          # or inject.py -i 1 ...
sudo beringia debug fbshot --instance 1 out.png                    # viewer.py and beringia-windows.exe: --instance 1
sudo BERINGIA_INSTANCE=1 beringia stop --run && sudo BERINGIA_INSTANCE=1 beringia net down
sudo tests/e2e/two-instances.sh                                    # both at once, tested (tests/README.md)
```

| | Instance 0 | Instance 1 |
|---|---|---|
| modules | `beringia_host`, `beringia_xnu` | `beringia_host1`, `beringia_xnu1` (`/sys/module/beringia_xnu1/parameters/`) |
| devices | `/dev/beringia-fb`, `/dev/beringia-input`, `/dev/beringia-chan`, `/dev/beringia-gpu`, `/dev/beringia-fs`, `beringia0` | `/dev/beringia-fb1`, `/dev/beringia-input1`, `/dev/beringia-chan1`, `/dev/beringia-gpu1`, `/dev/beringia-fs1`, `beringia1` |
| network, leases | 192.168.77.0/24, `/run/beringia/dnsmasq.leases` | 192.168.78.0/24, `/run/beringia1/dnsmasq.leases` |
| kernel log prefix | `beringia:` | `beringia1:` |
| watchdog marker, run ids | `$BERINGIA_WIN_DIR/run/armed`, `YYYYmmdd-HHMMSS` | `$BERINGIA_WIN_DIR/run1/armed`, `YYYYmmdd-HHMMSS-i1` |

- In 3.5 GiB, macOS 26 with Chrome on Baidu reported `hw.memsize` 3.50 GiB and used about 3.45 GB of it, about 1 GB
  of that compressed, with no swap (runs `20261201-221042` and `-i1`, through ssh with `top` and `memory_pressure`).
  Logging in takes longer than with 7 GiB: six minutes after both booted the Dock was not drawn yet (runs
  `20261201-225436` and `-i1`), so `tests/e2e/two-instances.sh` tests them after the 600 s screenshot, and then
  both passed every check (runs `20261201-232004` and `-i1`).
- With `BERINGIA_INSTANCE` unset, a run is instance 0 with all of the memory, as before, apart from details the ADR
  lists (a snapshot disk by default, no `dmesg -C` before thread dumps, `beringia selftest` from `BERINGIA_LINUX_CPU`). Such a run and an
  instance 1 cannot run together: the second `beringia boot` refuses, and says which memory or CPUs the other run holds.
- The shares come from `BERINGIA_CARVE` (`crates/core/src/rules.rs`, `share`): from the range below 4 GiB, each
  instance's kernel range (256 MiB, instance 1's starting 256 MiB after instance 0's), then half of the rest; half of
  every other range. `BERINGIA_CARVE_0` and `BERINGIA_CARVE_1` set them by hand (the loader refuses a kernel range
  that would end above 1000 MiB), `BERINGIA_RAM` is halved between them, `BERINGIA_RAM_0` and
  `BERINGIA_RAM_1` add RAM from Linux (ADR 0007; without a CMA area, `alloc_contig_pages` found none, run
  `20261201-231054`), `BERINGIA_LINUX_CPU_0` and `BERINGIA_LINUX_CPU_1` move the CPUs.
- The kernel log is the machine's: `beringia boot` clears it only when no other instance is loaded, booting or stopping.
  Machine-wide state (the boot lock that serializes every `beringia boot` from its checks to its insmods, the saved host
  settings, IPv4 forwarding's saved value) is in `/mnt/wsl/beringia`, which all WSL2 distributions share. A run's own trace file
  has only its own lines. The fail-fast settings and the console log level are put back when the last instance stops.
- The watchdog (`beringiad.exe`; `beringia.exe watchdog install`) watches `run1/armed` as a run of its own.

### Measuring the display

`tools/perf/fbperf` measures, from Linux, what the hosted macOS shows: how many new frames it puts into the
framebuffer each second, how busy the hosted CPUs are meanwhile, and how long a key or pointer event takes to change
the pixels it should change. It maps `/dev/beringia-fb` read-only and looks at it 240 times
a second on an absolute timer; each look flushes the region's cache lines and compares it, 32x32 tile by tile, with
the look before. Build it once (`make -C tools/perf`, as the tree's owner; no dependencies) and run it as root
through `tools/perf/fbperf.sh`, which puts the numbers into the run directory (`<run dir>/perf/perf.txt`, one line per
measurement, and `perf.jsonl` with the distributions) and passes the hosted CPUs from `meta.txt`:

```sh
sudo tools/perf/fbperf.sh rate --seconds 10 --label idle            # frames per second, nothing driven
sudo tools/perf/fbperf.sh drag 800,72 1100,250 --label drag          # drag from 800,72 to 1100,250 and back
sudo tools/perf/fbperf.sh keys pagedown --key-hz 8 --label scroll    # Page Down 8 times a second
sudo tools/perf/fbperf.sh latency --count 40 move:1600,540 move:1660,620    # pointer to the cursor's pixels
sudo tools/perf/fbperf.sh latency --region 22,140,1200,840 key:pagedown key:pageup   # key to the page's pixels
sudo tools/perf/chrome-set.sh before                                 # all of the above on beringia demo chrome's window
sudo beringia demo chrome URL --do "250:tools/perf/chrome-set.sh before"   # the same as an experiment action
```

- Positions are framebuffer pixels from the top left. `--region X,Y,W,H` limits what is compared; a `move:` trial
  watches a 64x64 box at its target.
- Three counts, none exact: macOS marks no frame boundaries, and its stores into the uncached framebuffer take
  milliseconds (6-13 ms for a 2.5 MB frame). **frames** counts looks that saw a change: a frame still being written
  shows in two or more looks, so it overcounts. **updates** counts runs of changed looks once: right only with an
  unchanged look between frames, so near the goal (40-60 frames a second, written back to back) frames merge and it
  undercounts badly. **estimated** adds a new frame wherever a look changes more than 2 pixel rows that already
  changed in the run, since a frame writes each row it changes once: frames generated row by row at uncached-store pace
  (60, 50 and 40 a second written over 14-22 ms, back to back) read as 60.5-60.7, 50.2 and 40.2 estimated against
  0.2-0.7 updates, and frames with gaps (60, 30, 20 a second) as 59.9, 30.2 and 20.2 for both. It counts a frame
  written in two passes over the same rows twice and back-to-back frames that change disjoint rows once, and it
  overcounts frames written as fast as the tool reads (`fbgen --mode full`, memory speed: 69 for 60), which matters
  only once the framebuffer is cacheable. Each comes as a mean and as the median and percentiles of the one-second
  windows, with the gaps between changed looks, the share of the region a frame changed, and **big** frames (more than
  16 tiles: more than the cursor alone).
- **hosted CPUs busy**: each hosted CPU's busy share from `/proc/stat` (`--hosted FIRST-LAST`): a hosted CPU's
  thread sleeps in the host's idle wait while XNU idles, so this is XNU's own load.
- **latency**: the event is written, then the region is looked at again and again (every 0.2 ms for a small box) until a
  tile changes; trials are spaced by `--gap` plus a random part of a 60 Hz frame. A key or a click is released after
  30 ms.
- `--fb PATH --size WxH` reads another source, a file another program writes frames into, to check the tool itself.
  `--raw` also writes every changed look
  (`LABEL-samples.csv`). The tool runs on the last Linux CPU, away from the hosted ones (`--cpu N`; with `--hosted`
  it also avoids that range).
- The boot arguments that change the display's timing and memory: `beringia_vbl=1` a 60 Hz vertical blank
  (BeringiaFramebuffer; by default only with the display pipe: `beringia_pci=1` and `beringia_accel` not 0), `0` none, `2` its handlers called
  on every tick; `beringia_vblgrid=0` its grid from the first VBL armed (the first version) instead of from absolute
  time 0, and `beringia_vblphase=US` the grid moved by US microseconds; `beringia_fbcache=1` tells CoreDisplay the
  VRAM may be cached, so it maps it copy-back; `beringia_fbwb=0` (XNU, hosted patch 0061) keeps stock XNU's uncached
  mappings of the framebuffer (by default a copy-back mapping of it is write-back); `beringia_fbbench=1` the VRAM's
  bandwidth through each mapping type, and XNU's own RAM's, once, in the run's `trace.txt`
  (`BeringiaFramebuffer: bench: ...`; XNU logs `BERINGIA: boot framebuffer pages ... mapped write-back`).
- With `beringia_fbcache=1` XNU's stores into the framebuffer are cached, and the readers' flushes get in their way:
  flushing the whole screen 240 times a second raised Chrome's Page Down latency from 49 to 139 ms. Then read
  without them: `BERINGIA_PERF_NO_FLUSH=1` for `chrome-set.sh`, `--no-flush` for fbperf by hand. The two views are
  coherent without the flush when both are write-back.
- Where a boot's time goes: `tools/perf/boot-timeline.py RUN_DIR` puts the run's console, its harvested unified log
  (`macos-logs/`), the loader's statistics and, with `--frames` and `--gpud-log`, the screenshots and the presents on
  one clock, the guest's `mach_absolute_time`: when the kernel, launchd, WindowServer, loginwindow (each login state),
  the Dock and the Finder came, when loginwindow reached `LoginComplete` (the desktop usable), how busy the hosted CPUs
  were in each stretch and who wrote the log there. `--json`, and `--table A.json B.json ...` for several runs side
  by side. A phase no source shows is printed as missing, never as 0.
- Who uses the CPUs during a boot: `sudo tools/perf/boot-record.sh [ktrace|stacks|light] [OUT_DIR]` boots the customer
  entry once and leaves a record in OUT_DIR, `summary.txt` first. `light` disturbs least (macOS's `top`, `vm_stat` and
  `iostat` once a second over the console channel, the loader's idle share per CPU every 5 s, Linux's `top`); `stacks`
  adds a `spindump` of the whole system and `fs_usage`; `ktrace` boots with XNU's kernel trace and kperf's sampler in
  the boot-args (scheduling, execs, disk requests and a stack per CPU every millisecond from the kernel's start), and
  `tools/perf/ktsum.py` (second by second: who had the CPUs, execs, disk) and `tools/perf/spinsum.py` (processes, kernel
  functions, the way into the kernel, user binaries) read the result. The trace costs CPU time itself: compare
  milestones between `light` records only, and between series, not single boots (the same image's boots differ by
  about 5 s). Method and a first reading: [research/2026-12-12-boot-record.md](research/2026-12-12-boot-record.md).
- What a host call costs: boot-arg `beringia_hcstats=1` (hosted patch 0063) makes XNU time every host call's round
  trip and print a line per kind every 30 s; `beringia_xnu.ko stats_timing=1` (writable: `echo 1 >
  /sys/module/beringia_xnu/parameters/stats_timing`) times the loader's handling of the same calls; `tools/perf/hcstats.py
  RUN_DIR [FIRST [LAST]]` puts the two side by side, and the difference is the world switch. Both off by default.
  The lazy timer (hosted patch 0064, on by default; `beringia_lazytimer=0` turns it off) leaves out the timer
  programming that the host's armed timer already covers.
- What the switch itself may cost: `sudo tools/perf/hvcost.sh [CPU]` loads a small module that times, on this machine,
  each privileged instruction a world switch deals in (MSR reads and writes, control registers, descriptor tables,
  XCR0, XSAVE) and prints the price list. Under a hypervisor the ones that cost as much as `cpuid` leave the guest;
  the switch executes none of those on a round trip (`native/linux/host/arch/x86_64/world_asm.S`, "What a round trip may
  execute"), and `BERINGIA_SELFTEST_ARGS='selftest_trip_ns=4000' beringia selftest` fails if a round trip takes
  longer. `beringia_host.ko statecheck_us=N` (writable) sets how often the state safety net reads the MSRs it guards
  (default 1000; 0: at every exit).
- Kernel paths from user space: `tools/perf/hcbench.sh linux|macos [LABEL]` runs `tools/macos/hcbench.c` (getppid, a
  pipe round trip, fork, posix_spawn, mmap, page faults, a thread round trip) on Linux, on a CPU that runs no hosted
  CPU, or in macOS over the console channel, into the run's `perf/hcbench.txt`. For macOS, build it
  (`tools/macos/build.sh hcbench`) and put it into the image at `/usr/local/bin/hcbench` (`image patch copy-into`, an image
  patch).
- Linux's side of the CPUs: `tools/perf/linux-cpu.sh [SECONDS [LABEL]]` gives every Linux CPU's busy share over
  SECONDS from `/proc/stat`, the hosted ones marked, into the run's `perf/linux-cpu.txt`, with the loader's last line
  for each hosted CPU: every 30 s (`beringia_xnu.ko stats_secs`) the loader logs the share of the time each hosted CPU
  gave back to Linux in `BERINGIA_CALL_IDLE` and its host calls a second by kind (`xnu: cpu N: 30.0 s, idle ...`, in
  `trace.txt`). A hosted CPU's thread counts as busy in Linux for all the time it is in XNU, whatever XNU does there.
- `tools/perf/macos-top.sh` samples `top` inside macOS during a run (a probe:
  `BERINGIA_CHROME_EXTRA_PATCH='"$BERINGIA_CLI" image patch probe-daemon org.beringia.top tools/perf/macos-top.sh "$MNT"'`;
  after the run `tools/debug/run-files.sh RUN_ID /var/tmp/org.beringia.top.log`), and `tools/perf/topsum.py LOG`
  lists the busiest processes per sample and on average. `tools/perf/summary.py RUN_DIR...` puts several runs'
  numbers side by side. The numbers so far are in [the 2026-12-02 performance record](research/2026-12-02-performance-and-limits.md#performance).

### ssh into macOS

`beringia demo chrome` turns on Remote Login (`beringia image patch remote-login`: sshd enabled in launchd's overrides, the account
in `com.apple.access_ssh`). With `BERINGIA_SSH_KEY` naming a private key, its `.pub` also goes into the account's
`~/.ssh/authorized_keys`. Use a key made for this, kept outside the repository (and not your own `~/.ssh` keys):

```sh
mkdir -p -m 700 ~/beringia-work/ssh && ssh-keygen -t ed25519 -N '' -f ~/beringia-work/ssh/id_ed25519
sudo BERINGIA_SSH_KEY=$HOME/beringia-work/ssh/id_ed25519 beringia demo chrome
cat /run/beringia/dnsmasq.leases          # the macOS address on beringia0, e.g. 192.168.77.42 (instance 1: /run/beringia1/)
ssh -i ~/beringia-work/ssh/id_ed25519 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
    beringia@192.168.77.42 'uname -a; sw_vers'
```

The address is the newest lease in `/run/beringia/dnsmasq.leases` (written by `beringia net`'s dnsmasq; its
log is `/run/beringia/dnsmasq.log`). sshd is socket-activated, and the first connection also makes its host keys, so it
takes a few seconds; every run's image makes new ones, hence no known-hosts file.

With a key, sshd takes keys only: `image patch remote-login --key` adds `/etc/ssh/sshd_config.d/050-beringia-keys-only.conf`
(`PasswordAuthentication no`, `KbdInteractiveAuthentication no`). macOS 26's `sshd_config` includes that directory
before its own settings, and sshd keeps the first value it reads. The test account's password `beringia` is in this
repository, and sshd answers on the VM's address on `beringia0`, behind Linux's NAT, where anything that can route to
192.168.77.0/24 through the WSL VM (`beringia net` turns IPv4 forwarding on) could try it.
`BERINGIA_SSH_PASSWORDS=1` (`image patch remote-login --allow-passwords`) keeps password logins; without a key they stay on, as
there is no other way in, so do not route that network from elsewhere. Any image patch can do the same:
`image patch remote-login [--key PUBKEY] [--allow-passwords] [--user NAME] MNT`, after `image patch gui-user`. In run `20261201-130437`
the key logged in and the password, really offered, was refused (`Permission denied (publickey)`).

Over ssh, `open -a APP`, `lsappinfo front` and `osascript -e 'quit app "APP"'` work in the logged-in user's desktop.
An Apple event that needs the user's consent does not: `osascript -e 'tell application "Finder" to ...'` puts a
dialog on the screen ("sshd-keygen-wrapper wants access to control Finder") that keeps the focus until it is answered,
and the command waits for it. (Both from the notes of the stress test's first version, 2026-12-01; not verified since.)

### The 30-minute stress test

`tests/stress/desktop-30min.sh` boots the Chrome demo, or takes the run that is going (`--attach`), and drives the
desktop over ssh for 30 minutes (`--minutes N`): in every round a Chrome tab, Terminal, TextEdit, Calculator and two
more applications opened and quit, Finder windows, a Spotlight search, part of the disk listed and read, CPU and
memory churn, and a load sample, while Linux watches XNU's state, its log, ssh, the screen and the watchdog. Then it
stops the run and checks the halt, Linux's log, macOS's crash reports and the desktop services. It needs a key for
ssh:

```sh
sudo BERINGIA_FB=1920x1080 BERINGIA_SSH_KEY=$HOME/beringia-work/ssh/id_ed25519 tests/stress/desktop-30min.sh
```

The results are in `<run dir>/stress/result.txt`; what a round does, the checks and the settings
(`BERINGIA_STRESS_APPS`, `BERINGIA_STRESS_MORE`, `BERINGIA_STRESS_ALLOW`) are in
[tests/README.md](../tests/README.md#stress-30-minutes-on-the-desktop). No run has completed it yet.

### Windows folders in macOS

Folders on the Windows side show in macOS as network volumes at `/Volumes/NAME`. Linux shares them with Samba over
the instance's link (`beringia0`, or `beringiaN`); macOS mounts them at boot. By default it is the Windows user's
Desktop, as `/Volumes/Desktop`. In run `20261201-233146` the Desktop was mounted 9 s after the mount daemon started, a
file made on the Windows side read in macOS and one written in macOS appeared on Windows, 64 MB went at 37.9 MB/s from
Windows to macOS (MD5 checked) and at 34.8 MB/s the other way (`dd`, SMB 3.1.1 with AES-128-GMAC signing), Finder
opened it on the Windows Desktop's files (`open /Volumes/Desktop`), and the share was unmounted at the shutdown; run
`20261202-001845`: 39.2 and 33.2 MB/s. Samba is set up once ([setup/wsl2.md](setup/wsl2.md#packages-for-the-windows-folders)):

```sh
sudo beringia demo chrome                       # the default: BERINGIA_SHARES unset, the Windows Desktop
sudo BERINGIA_SHARES='C:/Users/me/Documents=Documents;D:/data=Data:ro' beringia demo chrome
sudo tools/net/beringia-share.sh status               # the shares, smbd, macOS's connection
```

- `BERINGIA_SHARES` lists `PATH=NAME` entries separated by `;`, `:ro` for read-only; `PATH` is a Windows path (as
  `wslpath` takes it) or a Linux one, `NAME` the share and the volume. Unset, Windows is asked for the Desktop folder
  (it may have moved, e.g. into OneDrive); `none` shares nothing.
- `tools/net/beringia-share.sh prepare` (run by `beringia demo chrome` before the boot) writes everything into the
  instance's `/run/beringia/share` (`/run/beringiaN/share`, 0700): a `smb.conf` of its own, the shares, a new random password, the account in a passdb of
  its own, and `client.conf` for macOS. The system's `/etc/samba` is not used. `beringia net up` starts `smbd` once
  link has its address, `beringia net down` stops it and deletes the password and the passdb; `smbd`'s log
  stays as `log.*` there. With two instances ([adr/0009-two-instances.md](adr/0009-two-instances.md)) each has its own
  `smbd`, bound to its own address (192.168.77.1, 192.168.78.1), with its own shares and password: the runs start and
  stop on their own, and one shared `smbd` would have to be reconfigured, its clients disturbed, whenever one did.
- In macOS, `beringia image patch windows-share` puts `client.conf` into the run's image copy, root-only
  (`/private/var/db/beringia/windows-share.conf`, 0600), and installs the LaunchDaemon `org.beringia.windows-share`
  (`tools/net/share-mount.sh`). It mounts each share as the account `beringia`, onto a mount point that account owns,
  as Finder would, retrying every 5 s until the server answers, and unmounts at the shutdown. Its log is
  `/var/tmp/org.beringia.windows-share.log`. It mounts with `-o soft` (`BERINGIA_SHARE_MOUNT`): calls fail rather than
  hang if the Linux side goes away first. The account's Finder is set to show connected servers on the desktop.
- Spotlight and the single-volume image: there mds could not make its record of the boot data disk when another volume
  appeared ("Couldn't create MDSDisk for boot data disk"), failed an assertion (`MDSDiskStorePolicy.m:608`), and did
  so again each time launchd restarted it, with longer pauses each time: 10 times in 11 minutes in run
  `20261202-022914`. Neither Spotlight's `ExternalVolumesIgnore` (run `20261202-001845`, which mds logged it had read)
  nor a `nobrowse` mount (`BERINGIA_SHARE_MOUNT=soft,nobrowse`, run `20261202-022914`) kept mds away from it. The
  golden image is now the APFS container, whose boot volume group has its Data volume: on the 2026-12-03 container mds
  stayed up with a share mounted (run `20261203-180149`, job image-t22-validate7c-290105 in the run queue's logs:
  `mds crash reports: 0`, `MDSDiskStorePolicy.m:608 assertions: 0`). On the current golden, with a share mounted,
  that is unverified until the root-fix plan's Task 7.
- macOS needs the SMB client kext: `smbfs.kext` (with `triggers.kext` and `Compression.kext`) is in the prelinked
  kernel (`scripts/kc/full-system.kexts`), and `native/macos/kexts/BeringiaSMB`, a codeless kext, starts it at boot through an IOKit
  personality. `mount_smbfs` would load it through kernelmanagerd, which cannot load anything from Beringia's prelinked
  kernel: without smbfs (run `20261201-130437`), and with smbfs linked in but not started (run `20261201-211554`),
  every mount failed with "failed to intitialize the smb library: Device not configured". The SMB library asks for
  the kext only when no `smbfs` file system is registered (`getvfsbyname`); with BeringiaSMB, `lsvfs` lists `smbfs`
  (run `20261201-233146`).
- macOS's metadata (resource forks, Finder info) is kept as extended attributes, which drvfs stores as NTFS extended
  attributes, not as `._` files in the Windows folder; Finder's `.DS_Store` files are refused there. Files are read
  and written as the Linux owner of the first share's folder (on `/mnt/c`, the WSL default user), never as root.

Security: `smbd` listens on 192.168.77.1:445 only (instance N: 192.168.(77+N).1), the Linux end of the instance's link
(bound to that address, and configured to refuse any client outside its /24), with SMB3 at least, no guest access and one account whose password is new for
every run and is stored only root-readable on both sides. The password is in `mount_smbfs`'s arguments while it mounts;
macOS shows a process's arguments to its own user and root only. Against a copy of the configuration on 127.0.0.1,
`smbclient` with a wrong password, as a guest and over SMB2 was refused. As with ssh, anything that can route to
192.168.77.0/24 through the WSL VM could try it, so do not route that network from elsewhere.

### Safari and other applications

Safari is not on the system volume since macOS 13: it is in the App cryptex, an APFS image that macOS grafts at
`/System/Volumes/Preboot/Cryptexes/App`, where `/Applications/Safari.app` points. The image has it where a Mac has it:
setup's cryptexes step restores the update's `os.dmg` and `app.dmg` with macOS's own RawImagePatch
(`beringia image cryptexes`) and image.build puts them into Preboot's `cryptex1/current`
(`beringia image build`), so every golden image carries Safari, WebKit and their frameworks as the update does;
no run copies anything for it (`safari-loads-page` passed in e2e run `20261214-205617`, on 26.5.1).

The table below is from 26.0 on the single-volume image of 2026-12-01, before that.

What works (runs `20261201-130437`, `20261201-211554` and `20261201-233146`, 4 CPUs, 1920x1080, opened over ssh with
`open -a`):

| Application | Result |
|---|---|
| Safari 26.0 | Opens a window; loads a page served from Linux on `beringia0` and runs its script (`Safari/605.1.15`, WebKit's WebContent, Networking and GPU processes, Safari's History and SafeBrowsing services). An internet page (`image.baidu.com`, opened about 5 minutes after the boot) stayed blank: macOS resolved the name, but its TCP connections to every internet address (Baidu's, Apple's, Google's, Chrome's too) stayed in `SYN_SENT` until they timed out, while Chrome had loaded `www.baidu.com` earlier in the run. In run `20261201-211554` Safari opened `www.baidu.com` 150 s after the boot and stayed blank the same way, while Linux's own `curl` of that page timed out at the same moment: new connections from WSL to the internet were going unanswered ([current-issues.md](current-issues.md)), not a Safari problem. Through the reverse SOCKS proxy on the Linux side, whose connections leave from Windows (as Chrome uses with `--proxy-server`), Safari loaded `www.baidu.com` with its images (run `20261201-233146`; macOS's proxy set with `networksetup -setsocksfirewallproxy Ethernet 192.168.77.1 1080`) |
| Notes, Calculator, TextEdit, System Settings | Each opens its window (in WindowServer's window list and on screen); System Settings shows its General pane. None wrote a crash report |

`tests/e2e/chrome-desktop.sh` checks Safari with a page it serves itself (`safari-loads-page`) and the four
applications (`apps-open`).

### A shell and commands without the network

`beringia` runs commands and a login shell in macOS over the console channel, a byte stream through
the host (`/dev/beringia-chan` on both sides, host calls 42 and 43), so it needs no network, no address and no keys
([tools/beringia/README.md](../tools/beringia/README.md)). macOS's end is `beringia-chand`, which `beringia desktop` installs
in its run's snapshot, and `beringia demo chrome` whenever `tools/beringia/build.sh` has built it.

```sh
tools/beringia/build.sh                                  # once: beringia-chand for the image
sudo beringia desktop                              # or beringia demo chrome, or any run whose image has it (beringia image patch chan-daemon)
beringia exec uname -a                    # stdout and stderr here, the exit status as its own
echo hi | beringia exec tr a-z A-Z        # stdin goes to the command (-n: none)
beringia exec -u root -C / -e LC_ALL=C ls -la
beringia exec -t top -l 1                 # on a pseudo-terminal
beringia console                          # beringia's login shell; exit ends it
beringia --wait 300 ping                  # wait until macOS's end answers (it starts with launchd)
beringia -i 1 console                     # instance 1's macOS (or BERINGIA_INSTANCE=1)
```

Commands run as given, without a shell (`exec sh -c '...'` for a pipeline), as the account `beringia` unless `-u`
names another, in its home unless `-C` names a directory. Ctrl-C reaches the command (three within two seconds give
up on it). Several commands and a console run at once: the first `beringia` starts `beringia mux`, which holds the
device for all of them and exits after 30 s without clients. The device, `/dev/beringia-chan` (instance 1:
`/dev/beringia-chan1`, `-i 1` or `BERINGIA_INSTANCE=1`), is mode 0600 and `beringia boot` gives it to the owner of the tree;
root can use it too, though not while the owner's multiplexer holds it: each user has their own, on a socket in a
directory only that user can enter ([tools/beringia/README.md](../tools/beringia/README.md)). A run's end hangs the
channel up (the loader's unload), so the multiplexer lets go of the device and `beringia stop --run` can unload the host module.

Tested in macOS in run `20261202-002732` (exec with stdin, stdout, stderr and exit statuses, `-u root`, a console
on a pty, 32 MiB of output at 67 MB/s), and on Linux without macOS with `cargo test -p beringia --test chan` over a Unix
socket or through `native/linux/host/chan.c` (`tests/chan/run.sh`).

### Windows folders as macOS volumes without the network (BeringiaFS)

`BERINGIA_FS_DRIVES` shows Windows folders in macOS as `/Volumes/NAME`, read and write, through the host rather than
the network ([tools/fs/README.md](../tools/fs/README.md), ADR 0010):

```sh
cargo xtask build --release; tools/fs/build.sh                    # once: the server, then the mount helper
sudo BERINGIA_FS_DRIVES='C=/mnt/c/Users/me/Desktop/shared' beringia demo chrome
sudo BERINGIA_FS_DRIVES='Docs=C:/Users/me/Documents;Data=/mnt/d/data:ro' beringia demo chrome
sudo tools/fs/beringia-fs.sh status                                # the server and its counters
```

`beringia demo chrome` installs the mount helper in the image (`beringia image patch fs-mount`) and starts the server with the
network (`tools/fs/beringia-fs.sh up`). The server serves as the owner of the first folder, never as root, and reaches
nothing outside the folders given. Every file shows as the user `beringia`'s; Windows decides what may be done. A change
made in Windows shows in macOS at the next lookup or open. Runs `20261202-042207` and `20261202-081547`: 64 MiB at
85-92 MB/s into macOS and 44-48 MB/s out of it, against Samba's 35-38 MB/s; the tests without macOS are in `tests/fs/`.
Finder showing the volume is not verified yet.

### Probes inside macOS

`tools/macos/` holds small macOS programs (window list, Metal test, input and network probes), built on Linux by
`tools/macos/build.sh`. `beringia image patch probe-daemon` installs one in a run's image as a LaunchDaemon (or, with
`--agent`/`--aqua`, a LaunchAgent in the login window's or the user's session); its output goes to
`/var/tmp/LABEL.log`, which `tools/debug/run-files.sh RUN_ID /var/tmp/LABEL.log` copies out after the run.

### Metal on the host's GPU for one process (ADR 0008, stage 0)

A macOS process can have its Metal calls made on the Windows host's GPU. xnulinux's remote client, in the CPU Metal
bundle, sends them over TCP to `xm2v-server` on Linux, which makes them on Mesa's dozen (`/dev/dxg`). Only a process
that is not sandboxed can do this (it opens a socket), and only one with `XM2V_REMOTE` in its environment; every other
process keeps the CPU device. Results and limits are in
[gpu/dxg/README.md](../gpu/dxg/README.md#the-macos-half-verified).

```sh
gpu/dxg/scripts/build-dzn.sh                 # as your user: dozen
gpu/dxg/scripts/test-m2v.sh setup            # the Rust toolchain and metal2vulkan's tree, for the bridge on Linux
gpu/dxg/scripts/test-m2v-remote.sh           # the bridge on Linux and xm2v-server (and their tests)
gpu/dxg/scripts/build-remote-client.sh       # the client for macOS, the CPU Metal bundle with it, metaltest
sudo gpu/dxg/scripts/remote-run.sh           # one run: metaltest on the CPU device and on the GPU, in turns
```

- `remote-run.sh` takes metaltest's arguments for each round, with rounds separated by `--` (default:
  `--repeat 100 --render 200 -- --repeat 100 --render 200 -- --n 1048576 --repeat 10`), and `--keep-running`. Its
  results are in the run directory's `remote/` (`summary.txt`, the daemon's log and the server's).
- To do it by hand, install `$BERINGIA_WORK/gpu/dzn/remote-client/XnuCpuMetal.bundle` as
  `/Library/GPUBundles/XnuCpuMetal.bundle` with `--image-patch`, in place of the CPU bundle. Then run
  `gpu/dxg/scripts/remote-server.sh` as your user (it waits until 192.168.77.1 is on `beringia0`), and start the
  process in macOS with `XM2V_REMOTE=192.168.77.1:17001`.
- Do not boot with `xm2v-remote=1`: on Beringia it leaves every process without a Metal device until stage 1.
- The server has no authentication or encryption, which is why it listens on `beringia0` only.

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
- Respect the license line (`native/linux/host/` GPL, `native/linux/loader/`/`xnu/` APSL, `native/macos/kexts/` APSL except `BeringiaNet` BSD-2-Clause-Patent, `tools/kc` BSD-3-Clause, interface headers MIT); code adapted from
  xnulinux keeps its license and says where it came from.
- A step is done when its check is observed and recorded (a run directory, a log line, a test).
- Decisions with real alternatives get an ADR in `docs/adr/`.
