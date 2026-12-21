<!-- SPDX-License-Identifier: GPL-2.0-only -->
# The display

How the desktop reaches Windows, measured and tuned. Part of [the usage guide](../usage.md).

## Borderless windows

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
instance). A logout panics XNU ([current issues](../current-issues.md)); the Accessibility grant is by path, not by MDM.

`beringia desktop` says "macOS is up" when macOS shows it, not after a fixed time. `crates/cli/src/desktop/phases.rs` watches the
boot and writes each phase to the run's `phases.log` when it is reached:

| Phase | What shows it | Seen from |
|---|---|---|
| `modules` | both kernel modules of the instance are loaded | Linux (`/proc/modules`) |
| `kernel` | XNU has started Beringia's kexts: the console channel's driver made its first host call | Linux (`/sys/class/beringia/beringia<N>-chan/stats`, `guest_calls`) |
| `windowserver` | a WindowServer process exists | macOS, over the console channel |
| `login` | `/dev/console` belongs to a user account | macOS, over the console channel |
| `desktop` | the Dock and Finder are running | macOS, over the console channel |

launchd starts the channel's daemon 12 to 17 s into the boot, after its own services, so `windowserver` is reported
then, a few seconds after WindowServer started; `login` and `desktop` are reported as they happen. In run
`20261212-043157` the watcher said kernel at 2.8 s, windowserver at 12.0 s, login at 16.9 s and desktop at 19.9 s after
the modules; the same run's logs (`beringia perf boot-timeline`) have WindowServer's first line at 6.4 s, the login
at 18.7 s (loginwindow's `CreateAndSwitch`; the console was the user's about 2 s before it), the Dock at 19.3 s, Finder at 19.4 s and loginwindow's `LoginComplete` at 23.4 s. A boot
that has not reached the desktop after `DESKTOP_BOOT_TIMEOUT` seconds (default 600) is ended, with the phase it
stopped before.

`beringia start [--json]` runs the same entry and prints the phases as events, one a line
(`{"phase": "login", "state": "done", "t": 55.6}`, `t` in seconds since the command started; the `desktop` event has
the run's id; a boot that stops ends with `"state": "failed"`, the phase it did not reach, an `error` and a `help`
link into [debugging.md](../debugging.md)). `beringia status [--json]` says `stopped`, `starting` or `running` and the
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
(`beringia image warm`, [adr/0013-warm-golden.md](../adr/0013-warm-golden.md)), made once from the container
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
(`xtask/tests/scripts.rs`, entries_boot_the_golden_account). With one CPU the login takes a few minutes.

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
sudo -E beringia-viewer                             # live window (crates/viewer); the Windows key is Command, Alt is Option
sudo beringia input text "hello"                    # or script the keyboard and pointer
sudo beringia input scroll down 5                   # and the wheel (up, down, left, right; notches, fractions too)
sudo beringia debug fbshot out.png                  # one screenshot
```

The wheel scrolls the way it does on Windows and Linux (turned towards you, the page moves down): `image patch gui-user` turns
macOS's "natural" direction off in the account's own preferences when it makes the account
(`crates/image/src/account.rs`, `gui_user`: `com.apple.swipescrolldirection`; System Settings, Mouse, can turn it back on). macOS gets a wheel in whole notches; a
touchpad's fractions of a notch add up in the kext, but there is no pixel-precise scrolling, no momentum and no
gestures.

### The desktop's window

On the GPU display path (`beringia desktop`, the display acceptance test) the desktop is shown by `beringia-windows.exe`, a
Windows program ([crates/windows/README.md](../../crates/windows/README.md)): a window with a Mac's title bar (the red,
yellow and green buttons close, minimize and maximize it; drag the bar to move it), which
opens maximized, says it is waiting for macOS until the first frame, then shows the desktop scaled to fit with its
aspect kept (black bars around it), its frame rate in the title. The keys go by position (macOS applies its own
layout); the Windows key is Command while the window has the focus (the Start menu stays shut), Alt is Option, Alt+F4
closes the window and ends the run. Windows that the capture agent streams (Route C) open beside it, borderless.

The frames come from `beringia-gpud` through `beringia-relay` ([crates/relay/README.md](../../crates/relay/README.md)), which
runs in WSLg's system distribution; the keyboard and pointer go back the same way to gpud, which writes them to
`/dev/beringia/<N>/input`. `beringia display (crates/cli/src/desktop/display.rs)` starts all of them (logs `windows-<tag>.log`, `relay-<tag>.log`,
`gpud-<tag>.log`) after `cargo xtask windows` has built them:

```sh
cargo xtask windows                  # beringia-windows.exe, poke.exe, beringia-relay into $BERINGIA_BUILD/windows
                                     # needs rustup's x86_64-pc-windows-gnu and x86_64-unknown-linux-musl, gcc-mingw-w64-x86-64
cargo xtask test-windows             # its tests, on Windows (they open windows for a few seconds each)
```

## Measuring the display

`tools/perf/fbperf` measures, from Linux, what the hosted macOS shows: how many new frames it puts into the
framebuffer each second, how busy the hosted CPUs are meanwhile, and how long a key or pointer event takes to change
the pixels it should change. It maps `/dev/beringia/<N>/fb` read-only and looks at it 240 times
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
- Where a boot's time goes: `beringia perf boot-timeline RUN_DIR` puts the run's console, its harvested unified log
  (`macos-logs/`), the loader's statistics and, with `--frames` and `--gpud-log`, the screenshots and the presents on
  one clock, the guest's `mach_absolute_time`: when the kernel, launchd, WindowServer, loginwindow (each login state),
  the Dock and the Finder came, when loginwindow reached `LoginComplete` (the desktop usable), how busy the hosted CPUs
  were in each stretch and who wrote the log there. `--json`, and `--table A.json B.json ...` for several runs side
  by side; `--marks` gives the milestones in the form `beringia perf ktsum --marks` takes. A phase no source shows is
  printed as missing, never as 0.
- Who uses the CPUs during a boot: `sudo tools/perf/boot-record.sh [ktrace|stacks|light] [OUT_DIR]` boots the customer
  entry once and leaves a record in OUT_DIR, `summary.txt` first. `light` disturbs least (macOS's `top`, `vm_stat` and
  `iostat` once a second over the console channel, the loader's idle share per CPU every 5 s, Linux's `top`); `stacks`
  adds a `spindump` of the whole system and `fs_usage`; `ktrace` boots with XNU's kernel trace and kperf's sampler in
  the boot-args (scheduling, execs, disk requests and a stack per CPU every millisecond from the kernel's start), and
  `beringia perf ktsum` (second by second: who had the CPUs, execs, disk) and `beringia perf spinsum` (processes, kernel
  functions, the way into the kernel, user binaries) read the result. The trace costs CPU time itself: compare
  milestones between `light` records only, and between series, not single boots (the same image's boots differ by
  about 5 s). Method and a first reading: [research/2026-12-12-boot-record.md](../research/2026-12-12-boot-record.md).
- What a host call costs: boot-arg `beringia_hcstats=1` (hosted patch 0063) makes XNU time every host call's round
  trip and print a line per kind every 30 s; `beringia_xnu.ko stats_timing=1` (writable: `echo 1 >
  /sys/module/beringia_xnu/parameters/stats_timing`) times the loader's handling of the same calls; `beringia perf hcstats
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
- Kernel paths from user space: `tools/perf/hcbench.sh linux|macos [LABEL]` runs `crates/guest-probes/src/bin/hcbench.rs` (getppid, a
  pipe round trip, fork, posix_spawn, mmap, page faults, a thread round trip) on Linux, on a CPU that runs no hosted
  CPU, or in macOS over the console channel, into the run's `perf/hcbench.txt`. For macOS, build it
  (`cargo xtask macos hcbench`) and put it into the image at `/usr/local/bin/hcbench` (`image patch copy-into`, an image
  patch).
- Linux's side of the CPUs: `tools/perf/linux-cpu.sh [SECONDS [LABEL]]` gives every Linux CPU's busy share over
  SECONDS from `/proc/stat`, the hosted ones marked, into the run's `perf/linux-cpu.txt`, with the loader's last line
  for each hosted CPU: every 30 s (`beringia_xnu.ko stats_secs`) the loader logs the share of the time each hosted CPU
  gave back to Linux in `BERINGIA_CALL_IDLE` and its host calls a second by kind (`xnu: cpu N: 30.0 s, idle ...`, in
  `trace.txt`). A hosted CPU's thread counts as busy in Linux for all the time it is in XNU, whatever XNU does there.
- `tools/perf/macos-top.sh` samples `top` inside macOS during a run (a probe:
  `BERINGIA_CHROME_EXTRA_PATCH='"$BERINGIA_CLI" image patch probe-daemon org.beringia.top tools/perf/macos-top.sh "$MNT"'`;
  after the run `tools/debug/run-files.sh RUN_ID /var/tmp/org.beringia.top.log`), and `beringia perf topsum LOG`
  lists the busiest processes per sample and on average. `beringia perf summary RUN_DIR...` puts several runs'
  numbers side by side. The numbers so far are in [the 2026-12-02 performance record](../research/2026-12-02-performance-and-limits.md#performance).

## Metal on the host's GPU for one process (ADR 0008, stage 0)

A macOS process can have its Metal calls made on the Windows host's GPU. xnulinux's remote client, in the CPU Metal
bundle, sends them over TCP to `xm2v-server` on Linux, which makes them on Mesa's dozen (`/dev/dxg`). Only a process
that is not sandboxed can do this (it opens a socket), and only one with `XM2V_REMOTE` in its environment; every other
process keeps the CPU device. Results and limits are in
[gpu/dxg/README.md](../../gpu/dxg/README.md#the-macos-half-verified).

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
