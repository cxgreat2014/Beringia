# tests/ (GPL-2.0-only)

- `native/linux/host/`: the world-switch self-test of `beringia_host.ko` (M1) and the memory and FPU checks it runs
  (`tests/host/run.sh`); `beringia debug user-return-check` (`crates/cli/src/debug/user_return.rs`), the user process
  `beringia selftest` keeps on each of the self-test's Linux CPUs with `BERINGIA_SELFTEST_USER=1` (Linux's syscall
  MSRs and TSC_AUX must be back at every return to user mode).
- `gpu/`: `/dev/beringia-gpu` (`native/linux/host/gpu.c`) without macOS: the host modules of both instances with their devices,
  then a test module with `native/linux/host/gpu.c` and a stand-in for the guest's end, through which `beringia-gpud` and
  xnulinux's tests run (`tests/gpu/run.sh`, as root alone on the machine; crates/gpud/README.md).
- `acceptance/`: the display acceptance test (`tests/acceptance/display-acceptance.sh`, as root through the run queue:
  the desktop on the GPU display path with the capture probe on a test window) and the checker of its evidence
  (`beringia check display-check`, `crates/checks`); docs/development/testing.md.
  `tests/acceptance/setup-walk.sh` walks macOS's Setup Assistant on a new install from inside the distribution: it
  reads the newest frame of beringia-gpud's present dump (`--frames DIR`; the start must be made as root with the
  dump on, the script's header has the line; the framebuffer, `beringia debug fbshot`, is blank on the GPU display
  path), finds the words with tesseract (`apt install tesseract-ocr`) and answers by `setup-walk-rules.txt` through
  `beringia input`, so it uses neither the window nor the keyboard and pointer of the person at the PC
  (`--transfer new|mac`, `--done-file` the output of `beringia start --json`, `--out`).
  `tests/acceptance/first-run-install.ps1` (Windows PowerShell, on the PC) makes a first-run install without the
  window, `beringia-ui.exe --install`, into a new distribution of its own (`<Root>\<Distro>`), then checks what a new user's machine must have: every stage done or skipped, the key file 64 bytes and
  its owner's alone, the key in no line of the log, `beringia doctor` without a failed check; it keeps each line with
  the time it came (`-Exe`, `-KeyFile`, `-Package`, `-Root`, `-Distro`, `-Resume`; it passes `--reserve-memory` only with `-ReserveMemory`).
- `e2e/`: end-to-end tests of a whole run, from the boot to the shutdown, against a real hosted macOS.
- `stress/`: the 30-minute stress test of the desktop (applications, Spotlight, the disk, CPU and memory churn).
- `fs/`: BeringiaFS without macOS through `native/linux/host/fs.c` (`run.sh`, the module in `kmod/`; the protocol tests themselves are `crates/fsd/tests/protocol.rs`,
  escapes and races included; `tests/fs/run.sh`, as root: the same through `native/linux/host/fs.c` in a test module,
  `tests/fs/kmod`).
- `chan/`: the console channel through `native/linux/host/chan.c` in a test module (`tests/chan/run.sh`, as root;
  `tests/chan/kmod`): the CLI's channel tests, `crates/cli/tests/chan.rs` (`beringia-chand` built for Linux, the
  multiplexer and the command; over a Unix socket when run alone).
- `run/`: the run scripts without a VM (the watchdog and the WSL restart are tested in `crates/winhost/tests/`;
  `bash tests/run/console-check.sh`: a run's console copies hold only its
  own bytes; `tests/run/boot-visual-shots.ps1`, in Windows PowerShell: the boot-visual capture's PNGs and frames.tsv
  through `tools/debug/shots.cs`, decoded by GDI+, with no viewer window).
- `results/`: recorded results of milestone checks.

## End-to-end: the desktop and Google Chrome

```sh
sudo tests/e2e/chrome-desktop.sh [URL]                  # boots a run (beringia demo chrome), tests it, stops it
sudo tests/e2e/chrome-desktop.sh --attach [URL]         # tests the run that is going, then stops it
sudo tests/e2e/chrome-desktop.sh --attach --keep-running   # only the checks that need no shutdown
sudo BERINGIA_SSH_KEY=$HOME/beringia-work/ssh/id_ed25519 tests/e2e/chrome-desktop.sh   # with the ssh check
```

It writes `<run dir>/e2e/result.txt`, one `PASS`, `FAIL` or `SKIP` line per check, and keeps the frames it compared.
The exit status is 0 only if no check failed. It takes about ten minutes with the boot.

| Check | What passes |
|---|---|
| `xnu-running` | the loader's `state` is `running` |
| `vmbus-off-hosted-cpus` | no VMBus channel targets a hosted CPU (boot.sh moved them; the moves are in `meta.txt`) |
| `macos-dhcp-lease` | dnsmasq gave macOS an address |
| `ssh-into-macos` | `ssh beringia@ADDRESS 'uname -a; sw_vers'` with `$BERINGIA_SSH_KEY` prints Darwin and the macOS version (skipped without the variable; `chrome-demo.sh` installs the key's `.pub`) |
| `beringia-exec` | `beringia exec` reaches macOS over the console channel, without the network: `uname -a` prints Darwin, a line on stdin comes back through `tr`, and `sh -c 'exit 3'` gives 3 (skipped without the host's `/dev/beringia-chan` or without `beringia-chand` in the image) |
| `ssh-password-refused` | with `$BERINGIA_SSH_KEY`, sshd refuses the test account's password, really offered through ssh's askpass (`image patch remote-login`'s keys-only drop-in; skipped with `BERINGIA_SSH_PASSWORDS=1`) |
| `windows-share` | the first Windows folder of `tools/net/beringia-share.sh` is mounted at `/Volumes/NAME`: a file made on the Linux side reads in macOS, a file written in macOS appears in the folder, and 64 MB go each way (MD5 checked; dd's rates in the detail); the test's files are removed afterwards. Needs ssh |
| `desktop-drawn`, `dock-icons` | the framebuffer has more than 1500 colours, the Dock's strip more than 250 (blank icons give far fewer) |
| `chrome-takes-typing` | after URL is loaded again, text typed into the address bar opens its suggestions |
| `chrome-file-menu`, `chrome-share-submenu` | Chrome's File menu and its Share submenu open; the submenu needs iconservicesagent, whose crashes once hung Chrome |
| `chrome-scrolls` | a long page (a `data:` URL typed into the address bar) moves under the pointer when the wheel turns 5 notches towards the user (more than 30% of the region changes), and is back at its top after 8 notches the other way (under 5% differs; more notches than went down, since the page cannot scroll above its top): the wheel works, in the classic direction |
| `safari-loads-page` | Safari, which the image carries (the App cryptex), opens a page the test serves from Linux on `beringia0` (no internet needed): its script reports Safari's user agent back, and the middle of the screen turns to the page's colour (more than 50% of it changes). An image without `/Applications/Safari.app` fails. Needs ssh |
| `apps-open` | Notes, Calculator, TextEdit and System Settings, opened over ssh with `open -a`, each have a process and an on-screen window in WindowServer's list (`cgprobe` from `crates/guest-probes` through `sudo`). Needs ssh |
| `clean-halt`, `modules-unloaded`, `linux-log-clean` | `stop.sh` shut XNU down and halted it (launchd's path or the kernel's), and the run's kernel log has no XNU panic (`beringia_panicked`, scripts/lib/env.sh: a panic leaves the loader `halted` too); both modules unloaded (otherwise the rest is skipped); no BUG, Oops, WARNING or stall in Linux's log after the shutdown |
| `desktop-services-stable` | iconservicesagent, WindowServer, the Dock and Finder neither crashed nor were throttled by launchd (unified log, through `beringia debug harvest` and `beringia check logcheck`) |
| `no-bluetooth-spin` | launchd logged fewer than 1000 failed lookups of `com.apple.server.bluetooth.general.xpc` in the whole run (`beringia check logcheck --lookups`); ContextStoreAgent and tipsd made about 1.3 million each before `image patch hosted-settings` disabled them |
| `not-a-first-login` | the run's unified log holds one boot, no `UserAccountUpdater` line says `was newUser: true`, and launchd spawned Dock within 10 s of loginwindow's first `SASetSessionState` (`beringia check login-check`): the run booted the warm golden image, not a system that logs in for the first time (`docs/research/2026-12-08-first-login-black-screen.md`) |
| `chrome-requested-url` | Chrome's own log has a request for URL's host |
| `crash-reports` | (information) the crash reports macOS wrote, by process |
| `no-crash-loops` | no process wrote three or more crash reports, mds among them: on the single-volume image, which had no Data volume, mds crash-looped whenever a volume was mounted after the boot. On the 2026-12-03 container it did not, with a share mounted (run `20261203-180149`: 0 mds crash reports); on the current golden with a share mounted, unverified until the root-fix plan's Task 7 |

The input checks assume the window `chrome-demo.sh` opens and Chrome's menu layout. Positions are pixels from the top
left, where macOS puts its menu bar and the window at any screen size (1280x800 and 1920x1080 tested); the test turns
them into fractions of the screen for `beringia input` and `beringia check fbcheck`.

Results so far, all with the shutdown unless noted:

| Run | Checks | Notes |
|---|---|---|
| `20261201-061639` (`--attach`) | the live checks | the first run; the VM reset during rmmod (a hosted CPU did not come back), so the shutdown checks did not run; fixed since |
| `20261201-064340` | 12 of 13 | Chrome through a SOCKS proxy; the native viewer mapped the framebuffer throughout |
| `20261201-071305` | 13 of 14 | 1920x1080 with positions in pixels (`070146`, with screen fractions, missed Chrome's menus) |
| `20261201-105147` | 16 of 17 | `ssh-into-macos`, `chrome-scrolls` and `no-bluetooth-spin` added; 204 failed Bluetooth lookups, against about 1.3 million each from ContextStoreAgent and tipsd before |
| `20261201-121334` | 15 of 17 | the halt fix and the measurements merged; `chrome-scrolls` came back half a row short of the top (now 8 notches back) |
| `20261201-212511` | 16 of 16 | batch 5 merged: the halt fix, the measurements and the VBL; `chrome-scrolls` back at the top exactly |
| `20261201-222634` | 16 of 16 | batch 5 with the recall's last round (every CPU sampled, the NMI checked just before it goes) |

Each of these runs also failed `linux-network`, a check of Linux's own connection to the internet. It failed because
of the host's internet path during runs (docs/current-issues.md), which says nothing about Beringia, so it was removed
on 2026-12-01.

With `BERINGIA_INSTANCE=0` or `1` it boots or attaches to that instance's run ([ADR 0009](../docs/adr/0009-two-instances.md))
and checks that instance's display, input, network, lease file and modules, so the two instances' tests can run at
the same time.

## End-to-end: two instances at once

```sh
sudo BERINGIA_SSH_KEY=$HOME/beringia-work/ssh/id_ed25519 tests/e2e/two-instances.sh [URL]
```

It boots instance 0 and instance 1 at the same time (`beringia demo chrome URL` twice, screenshots at 120, 300
and 600 s), checks them while both run, then runs `chrome-desktop.sh --attach URL` on both at once: each drives its own
Chrome through its own input device and ends its own run. Results: `<run dir>/two/result.txt` in both run directories
(and each run's own `e2e/result.txt`).

| Check | What passes |
|---|---|
| `boot-N` | `chrome-demo.sh` for instance N returned 0 |
| `running-N` | instance N's host module is loaded and its loader's `state` is `running` |
| `devices-N` | `/dev/beringia-fb`, `/dev/beringia-input`, `beringia0` for instance 0; `...-fb1`, `...-input1`, `beringia1` for 1 |
| `memory-N` | the claims in `/proc/iomem` named after the instance (`beringia`, `beringia1`) are exactly the share `scripts/lib/env.sh` gives it |
| `cpus-N` | each of the `ncpus` CPU threads ran on Linux CPU `BERINGIA_RUN_LINUX_CPU + K`, as the host logged it from inside the thread (`cpu K: thread on Linux CPU L` in the trace; the threads are not visible from inside a WSL distribution) |
| `memory-disjoint`, `cpus-disjoint` | no claim of one instance overlaps one of the other's; the two CPU ranges are disjoint, and no thread of one ran on the other's CPUs |
| `vmbus-off-both` | no VMBus channel on either instance's CPUs |
| `lease-N` | a lease given during the run (by its `meta.txt` date; no date fails), in 192.168.(77+N).0/24, in the instance's lease file |
| `desktop-N` | the instance's framebuffer has more than 1500 colours |
| `ssh-N` | ssh into the instance answers with Darwin (with the memory and CPUs macOS sees, and its memory use, in the result) |
| `e2e-N` | the instance's `chrome-desktop.sh --attach` passed (its failed checks are listed otherwise) |
| `modules-unloaded`, `nothing-left` | no Beringia module left; no `beringia0`/`beringia1`, dnsmasq of theirs, NAT table or memory claim; IPv4 forwarding and the host settings as before |
| `linux-memory` | (information) Linux's memory while both run |

First result (runs `20261201-221042` and `20261201-221042-i1`, 1280x800, with the patched `native/linux/host/cpu.c` and `stop.sh`
of this series in the run tree): both booted to Chrome on Baidu, each on its own 3.5 GiB, CPUs, devices and network
(`192.168.77.42` and `192.168.78.42`), and both were driven and stopped at the same time: 17 of 21 checks passed, the
`modules-unloaded` and `nothing-left` checks included. Instance 1's own `chrome-desktop.sh` passed 16 of 17 checks,
instance 0's 15 of 17; both failed `linux-network` (the host's own internet path, as in single runs; that check is gone
now), and instance 0 also `dock-icons` (223 colours: its boot started 11 minutes late, see below, and it was still busy, load average 54).
`cpus-N` failed because that version looked for the CPU threads with `ps`, which cannot see kernel threads from inside
a WSL distribution; it now reads the loader's trace. Instance 0's `boot.sh` had hung in a VMBus channel move that
instance 1's `boot.sh` made at the same moment (Linux can lose one of two answers to ModifyChannel for the same
channel), until a move of that channel by hand 11 minutes later completed it; the moves are now serialized (under the machine's boot
lock, `/mnt/wsl/beringia/boot.lock`).

On batch 5 (runs `20261201-225436` and `20261201-225436-i1`, both booted at the same moment): 19 of 21 checks passed.
Each instance's own `chrome-desktop.sh` passed 15 of 16; both failed only `dock-icons` (238 and 245 colours): about
six minutes after the boot, with both logging in at once in 3.5 GiB each, the Dock was not drawn yet (load average
47-48, 1.1 GB of each one's memory compressed). Right after it, one instance with all 7 GiB passed all 16 checks of
`chrome-desktop.sh` (run `20261201-230126`). With the checks after the 600 s screenshot (now the default), both
instances passed everything: 21 of 21, and 16 of 16 in each one's `chrome-desktop.sh`, the Dock with 4330 and 4298
colours (runs `20261201-232004` and `20261201-232004-i1`, 12 minutes for the whole test).

The checks for ssh with keys only, the Windows folders, Safari, the applications and crash loops were first run on
their own (the blocks of this script, without the Chrome checks), on 4 CPUs at 1920x1080. Run `20261201-211554`:
`ssh-password-refused`, `safari-loads-page`, `apps-open` and `no-crash-loops` passed; `windows-share` failed (smbfs
linked into the kernel but not started; `native/macos/kexts/BeringiaSMB` since). Run `20261201-233146`: `windows-share` passed too
(read 37.9 MB/s, write 34.8 MB/s), and `no-crash-loops` failed on mds, which crashed 8 times once the share was
mounted; run `20261202-001845` the same with Spotlight's `ExternalVolumesIgnore` (6 times).

The whole test with them (run `20261202-022914`, the apps tree on batch 6, 1920x1080, `BERINGIA_SSH_KEY` set, the
share mounted `nobrowse` for that run): 20 of 21 checks passed, `windows-share` at 37.9 MB/s to macOS and 34.2 MB/s
back, `safari-loads-page`, `apps-open` and `ssh-password-refused` among them. `no-crash-loops` failed on mds (7 crash
reports; it crashes on every mounted volume in the single-volume image, `nobrowse` or not, see
[docs/usage.md](../docs/usage/network-and-folders.md#windows-folders-in-macos)).

## Stress: 30 minutes on the desktop

```sh
sudo BERINGIA_SSH_KEY=$HOME/beringia-work/ssh/id_ed25519 tests/stress/desktop-30min.sh            # boots, drives, stops
sudo BERINGIA_SSH_KEY=... tests/stress/desktop-30min.sh --attach [--minutes N] [--keep-running]   # the run that is going
```

Beringia's version of xnulinux's 30-minute stress run ([docs/plan.md](../docs/plan.md), Stability). No run has completed
it yet: it was written on the single-volume image of 2026-12-01 and has not run on the container image, so its checks
and limits are not validated. The acceptance run is self-booting and whole-slot: runq holds a run's slot while it goes,
so an `--attach` job would wait (attach is for a run booted outside the queue). It boots the Chrome demo
(`beringia demo chrome`, with the watchdog armed for the test's length plus an hour), waits for the login and for
ssh, then drives macOS in rounds until the time is up (`--minutes`, default 30). The rounds run over ssh
(`tests/stress/mac.sh`, copied into the account), with the keyboard (`beringia input`) only where the UI needs
it. A round:

- a new Chrome tab (`open -a "Google Chrome" URL`), closed again with Command-W while Chrome is frontmost;
- each application in `BERINGIA_STRESS_APPS` (default Terminal, TextEdit, Calculator), then the next two of
  `BERINGIA_STRESS_MORE` in turn (default Preview, System Settings, Activity Monitor, Stickies, Chess, Font Book,
  Calendar, Reminders, Contacts, Console, Grapher, Script Editor, Freeform, Clock, Weather): `open -a`, until it is
  frontmost (`lsappinfo front`), then `osascript -e 'quit app ...'` until its process has gone;
- three Finder windows (`open DIR`), closed together with Command-Option-W while Finder is frontmost;
- a query typed into Spotlight's panel (Command-Space; the panel's area of the screen must change), and `mdfind`;
- one part of the disk listed (`find -xdev`, a different part each round) and 2000 of its files read;
- CPU and memory churn: 64 MiB of random data through `gzip`, 1 GiB touched by `perl`, an app zipped and unzipped
  with `ditto`;
- a load sample (`top`, `vm_stat`, the swap) and, from Linux, the hosted CPUs' busy share during the round.

A crash or consent dialog (UserNotificationCenter) that holds the focus at the start of a round fails that round's
`front-check` step and is sent Escape. Apple events that need consent are never sent: the notes from when the test was
written say that from ssh they put a dialog on the screen ("sshd-keygen-wrapper wants access to control Finder") that
keeps the focus until someone answers it, and that `quit` needs no consent (not verified).

Meanwhile Linux samples, every `BERINGIA_STRESS_SAMPLE` (10) seconds, XNU's state, the hosted CPUs' busy share
(`/proc/stat`) and Linux's log; every 30 s it opens a new ssh connection; every 60 s it compares the framebuffer with
the minute before (`beringia check fbcheck`; a screenshot is kept every five minutes); and it checks that the watchdog
still has the run armed and has recorded no incident.

It writes `<run dir>/stress/`: `result.txt` (one `PASS`, `FAIL` or `SKIP` line per check, then the timing tables),
`steps.tsv` (round, step, status, seconds and the step's own summary), `rounds/NNN.log` (every step's output),
`monitor.log`, `frames/` and, after the shutdown, `services.txt` and `dmesg-after-stop.txt`. The exit status is 0 only
if no check failed. A `result.txt` without its last line (`passed N, failed M`) did not finish: the VM reset or the test
was killed; the run directory's `incident-*.txt` and console log tell which.

| Check | What passes |
|---|---|
| `xnu-running`, `ssh-into-macos`, `desktop-up` | at the start: XNU running, ssh answering (up to `BERINGIA_STRESS_LOGIN_WAIT`, 900 s), WindowServer, the Dock, Finder and Chrome running |
| `services-kept-running` | the same WindowServer, Dock, Finder and Chrome processes (pids) at the end as at the start |
| `steps-ok` | no step ran into its timeout (a hang), and at most 5% of the steps failed (`steps.tsv` names them) |
| `xnu-stayed-up` | every sample saw XNU's state `running`, and no `XNU PANIC` in Linux's log |
| `ssh-kept-answering` | a new ssh connection never failed twice in a row |
| `screen-kept-changing` | the framebuffer never stayed the same for three minute-apart samples in a row |
| `linux-log-quiet` | no BUG, Oops, WARNING or stall in Linux's log at any sample (the first lines in `dmesg-bad.txt`) |
| `vm-never-reset` | the watchdog's marker named the run at every sample, and the watchdog recorded no incident |
| `clean-halt`, `modules-unloaded`, `linux-log-clean` | as in the end-to-end test |
| `desktop-services-stable` | iconservicesagent, WindowServer, the Dock, Finder and Chrome neither crashed nor were throttled by launchd (`beringia check logcheck`) |
| `crash-reports` | no crash report (`.ips`) written during the run, the system's or a user's (both copied by `beringia debug harvest`), except from a process that `BERINGIA_STRESS_ALLOW` names (an extended regular expression; default none) |
| `launchd-exits`, `launchd-throttled`, `last-front` | (information) services launchd saw exit on a signal or throttled; the frontmost application at the end |

Not in the default lists: Dictionary and Notes (the notes from when the test was written: Dictionary crashed when it
was quit, on the single-volume image, and Notes' first-run sheet refuses the quit; not verified). Safari was missing
from the single-volume image; the container image's build installs it (`df2b8dd`), but this test has not checked it
(not verified). On the
single-volume image remotemanagementd crashed in every run within minutes of the boot (the same notes; not verified),
and the first version of this test allowed it by default; on the container image that is not checked, so nothing is
allowed by default (`BERINGIA_STRESS_ALLOW=remotemanagementd` allows it for a comparison).

## End-to-end: the developer tools

```sh
sudo BERINGIA_SSH_KEY=$HOME/beringia-work/ssh/id_ed25519 tests/e2e/developer-tools.sh [--install]
```

The check for [docs/plan.md](../docs/plan.md)'s row 3 (Command Line Tools, Homebrew): in the run that is going (the
armed one, booted with the key), over ssh, it checks `xcode-select -p`, clang, git, Homebrew and `brew install jq`, and
`xcodebuild` when Xcode is there (SKIP otherwise). With `--install` it first tries to install the Command Line Tools
(`softwareupdate`) and Homebrew (its install script) when they are missing. It does not stop the run. Results:
`<run dir>/devtools/result.txt` (and the commands' output in `checks.txt`). Not run yet.
