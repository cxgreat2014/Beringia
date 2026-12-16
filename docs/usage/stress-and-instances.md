<!-- SPDX-License-Identifier: GPL-2.0-only -->
# The stress test and two instances

Long and parallel runs. Part of [the usage guide](../usage.md).

## The 30-minute stress test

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
[tests/README.md](../../tests/README.md#stress-30-minutes-on-the-desktop). No run has completed it yet.

## Two runs at once

The machine holds two runs at once ([ADR 0009](../adr/0009-two-instances.md)): instance 0 and instance 1. Each has its
own modules, display, input, network and disk, half of the memory reservation (3.5 GiB of today's 7) and four Linux
CPUs. Scripts and tools take the instance from `BERINGIA_INSTANCE`:

```sh
sudo BERINGIA_INSTANCE=0 beringia demo chrome &    # instance 0: Linux CPUs 1-4, beringia0, 192.168.77.0/24
sudo BERINGIA_INSTANCE=1 beringia demo chrome      # instance 1: Linux CPUs 5-8, beringia1, 192.168.78.0/24
sudo BERINGIA_INSTANCE=1 beringia input text hello                # or beringia input -i 1 ...
sudo beringia debug fbshot --instance 1 out.png                    # beringia-viewer and beringia-windows.exe: --instance 1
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
