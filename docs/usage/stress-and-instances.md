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

The machine holds multiple concurrent runs (up to 64 instances, [ADR 0019](../adr/0019-dynamic-multi-instance.md)) on
a single resident `beringia_host.ko` + `beringia_xnu.ko` pair. Each instance gets its own disjoint RAM slice, Linux CPUs,
display, input, console channel, GPU ring, filesystem bridge, audio stream, network interface, and disk. Scripts and tools
take the instance from `-i N` or `BERINGIA_INSTANCE`:

```sh
sudo beringia host load                                            # load resident host + loader modules once
sudo beringia -i 0 boot 2 --cpus 2 --ram 2G                        # instance 0: auto CPUs, /dev/beringia/0/*
sudo beringia -i 1 boot 2 --cpus 2 --ram 2G                        # instance 1: disjoint CPUs, /dev/beringia/1/*
sudo beringia ps                                                   # list active instances and free CPU/RAM pool
sudo BERINGIA_INSTANCE=1 beringia input text hello                 # or beringia input -i 1 ...
sudo beringia debug fbshot --instance 1 out.png                    # beringia-viewer and beringia-windows.exe: --instance 1
sudo beringia -i 1 stop --run && sudo beringia -i 1 net down       # stop instance 1 without disturbing others
sudo beringia host unload                                          # unload resident modules once all instances stop
sudo tests/acceptance/multi-instance.sh                            # dynamic multi-instance acceptance test
sudo tests/e2e/two-instances.sh                                    # two full macOS desktops at once
```

| | Per-instance resource (`N` = `0..63`) |
|---|---|
| kernel modules | Single resident `beringia_host` + `beringia_xnu`, control device `/dev/beringia-ctl` |
| sysfs node | `/sys/class/beringia/inst<N>/{state,cpus,mem,dump,shutdown,device_event}` |
| char devices | `/dev/beringia/<N>/{fb,input,chan,gpu,fs,audio}` |
| framebuffer geometry | `/sys/class/beringia/beringia<N>-fb/geometry` |
| network, leases | `beringia<N>`, `192.168.<77+N>.0/24`, `/run/beringia/<N>/dnsmasq.leases` |
| kernel log prefix | `beringia<N>:` |
| watchdog marker, run ids | `$BERINGIA_WIN_DIR/run[N]/armed`, `YYYYmmdd-HHMMSS[-iN]` |

- `beringia_host.ko` claims the whole `BERINGIA_CARVE` (and optional `BERINGIA_RAM`) reservation into a central pool and
  carves each instance's low (< 4 GiB, default 256 MiB, min 128 MiB) and high (>= 4 GiB) slabs dynamically in
  `BERINGIA_CTL_CREATE`. Pass `--cpus N`, `--linux-cpu C`, `--ram SIZE`, `--low-ram SIZE` to `beringia boot` (or set
  `BERINGIA_NCPUS_<N>`, `BERINGIA_LINUX_CPU_<N>`, `BERINGIA_RAM_<N>`, `BERINGIA_LOW_RAM_<N>`).
- With `BERINGIA_INSTANCE` unset, a run uses instance `0` and the full default CPU/RAM budget.
- Destroying an instance (`beringia -i N stop --run`) returns its CPUs and RAM chunks to the host pool immediately and
  keeps the resident modules loaded for fast subsequent boots (pass `--unload` or run `beringia host unload` to unload
  when idle).
- The kernel log is machine-wide: `beringia boot` clears it only when no other instance is active, booting, or stopping.
  Machine-wide state (boot lock, saved fail-fast settings, saved IPv4 forwarding) lives in `/mnt/wsl/beringia` on WSL2.
