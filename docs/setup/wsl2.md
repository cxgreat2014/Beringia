<!-- SPDX-License-Identifier: GPL-2.0-only -->
# WSL2 host setup

Beringia's first host is WSL2 on an Intel x86_64 Windows PC. WSL runs the kernel Microsoft ships with it; you need a
build of that kernel's source (to build modules against, with matching symbol versions) and memory reserved for XNU.

## 1. Kernel

Build Microsoft's WSL2 kernel source at the running version with the running configuration:

```sh
scripts/host/wsl-kernel.sh          # clones microsoft/WSL2-Linux-Kernel at linux-msft-wsl-<version> and builds it
```

It keeps the configuration exactly as the running kernel has it (BTF included, so it needs `pahole`: Debian/Ubuntu
`dwarves`) and stops if it would differ: the running kernel refuses modules whose symbol versions or `struct module`
layout are another configuration's. The modules (`native/linux/host/`, `native/linux/loader/`) and linux-apfs-rw's `apfs.ko` are built against
that tree (`LINUX_KDIR` in `local.env`); the snapshot target `dm-snapshot.ko` is among the modules WSL ships.
linux-apfs-rw is [eafer/linux-apfs-rw](https://github.com/eafer/linux-apfs-rw) at `756ccb7` or later (`make -C
$LINUX_KDIR M=$PWD modules` in its clone, `BERINGIA_APFS_KO` in `local.env` names the result): its 0.3.22 tag asks
for block buffers with no reclaim on kernels from 6.7 on (its `apfs.h:1359`, `bdev_getblk(…, __GFP_MOVABLE)`), and
under page-cache pressure that allocation fails and aborts the write ("page allocation failure …
mode:0x40008(__GFP_MOVABLE|__GFP_COMP)", an image build's Input/output error on 2026-12-15); upstream `0318712`
passes the flags the kernel's own `__getblk` does (`include/linux/buffer_head.h:372-381`). The module's build is
not yet a step of `beringia toolchain setup`. The
build is not booted: `.wslconfig` has no `kernel=` line, and a Windows update that brings another WSL kernel means
building the tree and the modules again.

Until 2026-12-12 Beringia ran on a kernel of its own (the same source with `CMA` added). The whole test round passes
on Microsoft's kernel ([the record](../research/2026-12-09-launcher-phase0.md)), so there is no reason left for one;
the one thing that needs it is the unvalidated `cma=` variant below.

## 2. `.wslconfig`

An install from a release needs none of this by hand: the control panel's first-run page writes the reservation
(8 GiB for macOS, `memory=` 8 GB above it), shows the lines it changes, keeps the old file beside it and restarts WSL
after you agree (`docs/control-panel.md` "First run"). What follows is for a source build and for other sizes.

`%USERPROFILE%\.wslconfig` (example for a 32 GiB PC, 20 CPUs: 8 GiB for macOS, 8 GiB left for Linux):

```ini
[wsl2]
memory=16GB
processors=20
kernelCommandLine=memmap=3G$0x20000000 memmap=5G$0x200000000 nopti ibt=off nmi_watchdog=0
debugConsole=true
debugConsoleLogFile=C:\\Users\\<you>\\xnu-work\\logs\\wsl-console.log
```

- `memmap=SIZE$BASE` hides physical RAM from Linux; Beringia gives it to XNU. The first range must be below 4 GiB
  and should start at 512 MiB (`0x20000000`): XNU's kernel is placed at its base. Check the guest's physical map
  first (`sudo cat /proc/iomem`): both ranges must lie inside what was "System RAM" before. With `memory=16GB` the
  RAM above 4 GiB ends at `0x408000000`, which is why the second range starts at 8 GiB.
  `scripts/host/wslconfig.sh` prints a suitable line for the current VM, and the `BERINGIA_CARVE` for `local.env`
  (here `0x20000000:0xc0000000,0x200000000:0x140000000`).
- `memory=`: what the VM has in all, the reservation included. Linux needs little while macOS runs: the run reads and
  writes its disk past Linux's page cache (`beringia disk copy`, `native/linux/host/main.c`), so Linux does not keep a second
  copy of what macOS caches itself.
- `nopti`: no separate user page tables in Linux, so Linux's entry code never rewrites CR3 under XNU.
  (Security trade-off on CPUs vulnerable to Meltdown; acceptable for a development VM.)
- `ibt=off`: no indirect-branch tracking in Linux's kernel; XNU's code has no ENDBR landing pads.
- `nmi_watchdog=0`: no perf NMIs while XNU runs.
- `debugConsole=true`: a Windows console window with the guest's kernel log, which survives a guest crash.
- `debugConsoleLogFile=...`: the same console, written to a file by Windows (WSL 2.x/3.x; the directory must exist).
  It is the record that survives a wedged or reset guest. WSL appends to it at every VM start and never truncates it;
  `beringia.exe wsl restart` rotates it when it restarts WSL
  ([../debugging.md](../debugging/wsl.md#restarting-wsl-and-the-console-log)).

### Optional: only the kernel's range reserved, the rest from CMA (ADR 0007, not validated yet)

The high range does not have to be reserved for good. In its place, a CMA area serves Linux's movable allocations
between runs, and `beringia_host.ko ram=` takes it for XNU while a run lasts:

```ini
kernelCommandLine=memmap=3G$0x20000000 cma=5G@0x200000000-0x340000000 nopti ibt=off nmi_watchdog=0
```

and in `local.env`: `BERINGIA_CARVE=0x20000000:0xc0000000` and `BERINGIA_RAM=5G`. `cma=` needs a kernel built with
`CONFIG_CMA`, which Microsoft's is not: this variant alone means building and booting a kernel of your own. `BASE-END` with `END = BASE + SIZE`
places the area exactly, so XNU sees the same physical layout as with two reservations. Without `cma=`, `ram=` takes
its pieces with `alloc_contig_pages()`, which works best soon after boot. `scripts/host/wslconfig.sh` prints both
variants.

### Two instances at once

Two runs can share the reservation, with no change to `.wslconfig` ([ADR 0009](../adr/0009-two-instances.md),
[usage.md](../usage/stress-and-instances.md#two-runs-at-once)): with `BERINGIA_INSTANCE=0` or `1`, a run takes its instance's share of
`BERINGIA_CARVE`. From the range below 4 GiB, each instance gets a kernel range of 256 MiB, instance 0's at the range's
start and instance 1's right after it, then half of the rest; every other range is halved. With the reservation
above, each instance has 4 GiB (and half of the hosted CPUs, `BERINGIA_NCPUS`):

| | Instance 0 | Instance 1 |
|---|---|---|
| kernel range | `0x20000000`, 256 MiB | `0x30000000`, 256 MiB |
| rest below 4 GiB | `0x40000000`, 1280 MiB | `0x90000000`, 1280 MiB |
| above 4 GiB | `0x200000000`, 2.5 GiB | `0x2a0000000`, 2.5 GiB |

A kernel range must start low enough for XNU's bootstrap page tables to reach the kernel and its boot data (they map
the first 1000 MiB): the reservation below 4 GiB must start below about 680 MiB, as `0x20000000` does, and be at
least 1 GiB. Otherwise set `BERINGIA_CARVE_0` and `BERINGIA_CARVE_1` in `local.env`. More RAM per run can come from
Linux (`BERINGIA_RAM_0`, `BERINGIA_RAM_1`: `ram=` of ADR 0007); without `cma=` it comes from `alloc_contig_pages()`,
which found no 256 MiB piece at all after the VM had been up for 1.5 hours (run `20261201-231054`), so in practice it
needs the CMA area. With half the memory macOS logs in more slowly (measured with 3.5 GiB against 7,
[tests/README.md](../../tests/README.md)).

Restart WSL (`wsl --shutdown`) and check:

```sh
cat /proc/cmdline                  # the options above
sudo grep -v '^ ' /proc/iomem      # the reserved ranges are no longer System RAM
```

## Disk space on the Windows side

The distribution's virtual disk (`ext4.vhdx`) holds the golden image, each kept run's disk (`beringia disk copy`
keeps two besides those of running runs: a snapshot holds only the blocks the run wrote, a copy 31 GB) and the build
trees, and it grows on its Windows drive. Put it on a drive with a few hundred GB free and make
it sparse (`wsl --manage DISTRO --set-sparse true`, with the distribution stopped) so that space freed inside it returns
to Windows after `fstrim`. A full drive makes every file access in the distribution fail (`Input/output error`,
`Bus error`), and WSL then cannot start it again until there is space.

## The distribution's logs

Beringia's modules write a lot into the kernel log: XNU's console (`beringia: xnu0: ...`) and the loader's counters
(`xnu: forwarded N irqs`, `xnu: set_timer N`, `xnu: idle N`, in `native/linux/loader/hostcalls.c`). Counted on 2026-12-07 in
`/var/log/kern.log*`: 4.2 million kernel lines a day on average in the busiest week (2026-11-29 to 12-05, 0.55 GB of
text a day), 7.9 million on its worst day (12-01), 1.1 million a day on 12-06 and 12-07. Ubuntu keeps each kernel line
three times: in the journal, and in rsyslog's `/var/log/syslog` and `/var/log/kern.log`, which logrotate turns weekly
with no size limit (3.9 GB each for that week). Nothing in Beringia reads those files: a run keeps the kernel's ring
buffer (`dmesg.txt`, `dmesg-stop.txt`), the host's trace file and its part of the console log in its run directory.

`sudo scripts/host/wsl-logs.sh` (idempotent; `--check` only reports) keeps the kernel's lines in the journal alone and
limits every copy:

| File | What |
|---|---|
| `/etc/systemd/journald.conf.d/beringia.conf` | `SystemMaxUse=6G`, `SystemMaxFileSize=128M`, `SystemMaxFiles=500`, `RuntimeMaxUse=64M` |
| `/etc/rsyslog.d/10-beringia-kmsg.conf` | rsyslog drops what its `imklog` reads (`if $inputname == "imklog" then stop`): no kernel line reaches `syslog` or `kern.log` |
| `/etc/logrotate.d/rsyslog` | `maxsize 50M` added after `weekly`; the original is kept in `/var/backups/beringia-wsl-logs/` |
| `/etc/systemd/system/logrotate.timer.d/beringia.conf` | logrotate every hour instead of every day, so `maxsize` holds within an hour's writes |

The limits come from the same counts. A kernel line takes about 470 bytes in the journal (its archived files: 2.27 GB
for 4.84 million entries), so the busiest week's 4.2 million lines a day make 2.0 GB a day, and 6 GiB holds about three
such days (1.7 of the worst day, twelve at the rate of 12-06). journald's defaults held less: at most 4 GiB on this
1 TB disk, and at most 100 files, which bound first (the journal stood at 100 files and 2.2 GB on 2026-12-07, since its
files close at about 40 MB). Without the kernel's lines, `syslog` got 12 MB in the busiest week (1.9 MB in its busiest
hour), so 50 MB rotates only a flood; with `rotate 4`, each of rsyslog's files keeps about 50 MB, one unpacked rotation
and three packed ones at most.

The journal misses fewer kernel lines than `kern.log` did. Over five windows of 2026-12-06 and 12-07 (a minute to an
hour each, 710,000 kernel lines) the two held the same lines, except in XNU's boot burst (its `startup_debug=1` lines),
where the kernel's log buffer (256 KiB here) overruns and both readers miss lines: there the journal had 371 lines that
`kern.log` lacked, and `kern.log` 13 that the journal lacked. journald logs `/dev/kmsg buffer overrun, some messages
lost` when it happens.

Installing restarts journald, rsyslog and logrotate's timer. The timer is persistent, so logrotate runs at once: a
`syslog` or `kern.log` above 50 MB is rotated then and, as always with `rotate 4`, the oldest rotation is deleted (copy
the old rotations away first if you want them). An rsyslog upgrade that brings a new `/etc/logrotate.d/rsyslog` drops
the limit; `scripts/host/wsl-logs.sh --check` shows it, and running the script again puts it back.

## Packages for the Windows folders

The Windows folders in macOS ([../usage.md](../usage/network-and-folders.md#windows-folders-in-macos)) need Samba in the distribution.
Beringia runs its own `smbd` for each run, with a configuration in `/run/beringia/share`; the distribution's own
servers would serve `/etc/samba/smb.conf` on every interface, so keep them masked:

```sh
sudo apt install samba samba-vfs-modules        # smbd, pdbedit, and the fruit and streams_xattr modules for macOS
sudo systemctl mask --now smbd nmbd samba-ad-dc
```

Without `smbd`, `beringia demo chrome` says so and runs without the shares.

## 3. Crash handling

- `sudo sysctl -w kernel.panic_on_oops=0`: WSL sets `panic_on_oops=1` and `panic=-1`, which turns any bug into an
  instant VM reset (`beringia boot` does this).
- `beringia boot` turns RCU stalls and soft lockups into panics (`BERINGIA_FAILFAST`), so a wedged CPU produces
  backtraces in the host-side console log and a VM reset instead of a silent hang.
- `beringiad.exe` (installed with `beringia.exe watchdog install`: a logon task) watches armed runs, keeps their
  evidence and force-stops a hung VM; see [../debugging.md](../debugging.md).
- If the VM stops responding: restart it with `beringia.exe wsl restart --force` (`wsl --shutdown --force`: plain
  `--shutdown` waits for the instance and can block forever), as installed by `beringia.exe watchdog install`:
  `%USERPROFILE%\xnu-work\beringia.exe wsl restart --force`.
