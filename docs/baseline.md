<!-- SPDX-License-Identifier: GPL-2.0-only -->
# The pinned baseline

This document lists the versions Beringia runs on, and one existing run that was checked end to end with them. Every
value below was read on 2026-12-07 and comes with the command that produced it (outputs shortened), or is worked out
from outputs shown here (such as a difference between two timestamps). A value that could not be read that way is
marked "not verified (未核实)". To compare a later change against this baseline, rerun the same job
(see "How the baseline was built and run") and diff the two `e2e/result.txt` files.

## The current milestone run

**Run `20261207-012709` is the current milestone.** Its directory is `/mnt/c/Users/solar/xnu-work/runs/20261207-012709/`.
Because this document cites it, it belongs on the protection list of
[ADR 0012](adr/0012-trees-branches-and-run-locations.md) (D6).
`tools/docs/archive_runs.py` reads the run id from the bold line above and always keeps that run, also with
`--include-cited`; if the line is missing or reworded, the tool refuses to run. Keep its wording when the milestone changes.

The old milestone run no longer exists:

```
$ ls -d /mnt/c/Users/solar/xnu-work/runs/20261204-051045
ls: cannot access '/mnt/c/Users/solar/xnu-work/runs/20261204-051045': No such file or directory
```

`ls /mnt/c/Users/solar/xnu-work/runs | wc -l` printed 94 before this run and 95 after it. In the same listing,
`| head -1` prints the oldest run, `20261204-070157`, and `| tail -1` printed `20261206-145440` before this run. The only first-hand
description of the old run still in the repository is `docs/research/2026-12-03-display-gate.md:455`. It says the run's
framebuffer showed only the cursor (`lit=0.0 colours=6`).

### What the run was

From the run's `meta.txt`:

```
run_id=20261207-012709
date=2026-12-07T01:27:16+09:00
host_kernel=6.18.58.1-microsoft-standard-WSL2
beringia_rev=1d39069-dirty
xnu_src=/home/solar/w/xnu-recover
xnu_rev=xnu-12377.1.9-69-g8f8a99e
kernel_sha256=8b70fbc7652e8d508ad385817641653ef242bd8cb4116ddeb847b0ecaf8d566a
carve=0x20000000:0xc0000000,0x400000000:0x100000000
boot_args=-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_hide_preboot=1 beringia_no_coredump=1 beringia_pci=1 beringia_accel=0 beringia_metal=1 amfi_get_out_of_my_way=1
golden=/home/solar/beringia-work/assets/25A353/system.cryptex.img
ncpus=4
note=Chrome: https://www.baidu.com (...)
```

- **The commit of the build** was `ac927e0` on `work-144hz`. The build script printed `date -Is` and
  `git rev-parse HEAD` as its first lines. From `/home/solar/beringia-work/logs/t6-baseline-build.log`:
  `== start 2026-12-07T01:26:15+09:00` and `build_rev=ac927e09ced4634123928bd7efab2f33a1ca078e branch=work-144hz`.
- **The commit of the run** differs, because other work landed on `work-144hz` while the job ran:
  - The boot (`meta.txt`) recorded `beringia_rev=1d39069-dirty`.
  - The e2e test, which started 8 minutes later, recorded `tree 5c02e52`.
  - `git diff --stat ac927e0 5c02e52` touches only `tools/docs/check_evidence.py`, `tests/tools/test_check_evidence.py`,
    `tools/debug/vail_probe.py`, `tools/debug/vail-probe.bt`, `tests/tools/test_vail_probe.py` and
    `docs/research/2026-12-06-branch-reconciliation.md`. None of them is built or booted.
  - `-dirty` comes from an uncommitted change to `tools/debug/boot-window-diag.sh`. That file is not built or booted
    either.
- **The booted kernel is the one this build made.** The `kernel_sha256` in `meta.txt` equals
  `sha256sum $BERINGIA_BUILD/kc/prelinkedkernel` after the build (8b70fbc7...d566a).
- **The run-queue job** was named `t6-baseline`. runq wrote its done marker in `r0/runq-done/` of the Windows
  checkout:

  ```
  $ grep -E '^(name|class|cmd|started|ended|rc|cleanup)=' <the marker>
  name=t6-baseline
  class=run
  cmd=env BERINGIA_NO_BUILD=1 tests/e2e/chrome-desktop.sh
  started=1796574429
  cleanup=none
  rc=0
  ended=1796574999
  $ date -d @1796574429 -Is; date -d @1796574999 -Is
  2026-12-07T01:27:09+09:00
  2026-12-07T01:36:39+09:00
  ```

  The job's id is not written here. It starts with its submit time in the same form as a run id, but no run has that
  id, so `tools/docs/check_evidence.py` would report it as a missing run. The marker's file name is that id, and so is
  the name of the job's log in `/home/solar/beringia-work/runq/logs/`.

### The e2e result

`<run>/e2e/result.txt`, exactly as written:

```
e2e run 20261207-012709, https://www.baidu.com, 2026-12-07T01:35:17+09:00, tree 5c02e52
PASS xnu-running                state running
PASS vmbus-off-hosted-cpus      moved: 18:1->0 19:2->5 20:3->6 21:4->7 10:2->8 11:3->9 12:4->10 9:1->11
PASS macos-dhcp-lease           192.168.77.42
SKIP ssh-into-macos             no BERINGIA_SSH_KEY (a private key whose .pub chrome-demo.sh installs)
PASS beringia-exec              Darwin 25.0.0; stdin and exit status 3 through the channel
SKIP ssh-password-refused       needs BERINGIA_SSH_KEY and an address
SKIP windows-share              no shares (BERINGIA_SHARES=none, no smbd, or beringia-share.sh prepare did not run)
PASS desktop-drawn              13836 colours
PASS dock-icons                 4535 colours in the Dock's strip
PASS chrome-takes-typing        0.260 of the area under the address bar changed
PASS chrome-file-menu           1.000 of the menu's area changed
PASS chrome-share-submenu       0.999 of the submenu's area changed
PASS chrome-scrolls             1.000 of the page changed scrolling down, 0.000 differs back at the top
SKIP safari-loads-page          needs BERINGIA_SSH_KEY and an address
SKIP apps-open                  needs BERINGIA_SSH_KEY and an address
PASS clean-halt                 XNU shut down and halted (launchd's path)
PASS modules-unloaded           beringia_xnu and beringia_host
PASS linux-log-clean            dmesg after the shutdown
PASS desktop-services-stable    crashes/throttled: iconservicesagent 0/0, windowserver 0/0, com.apple.dock 0/0, com.apple.finder 0/0
PASS no-bluetooth-spin          173 failed lookups of com.apple.server.bluetooth.general.xpc (WindowServer 172, corespeechd 1)
SKIP crash-reports              none
PASS chrome-requested-url       www.baidu.com in Chrome's log
PASS no-crash-loops             no process with 3 or more crash reports
passed 17, failed 0, known 0 (/mnt/c/Users/solar/xnu-work/runs/20261207-012709/e2e/result.txt)
```

The result is **17 PASS, 0 FAIL, 0 KNOWN and 6 SKIP**. The skips are:

- Five checks need ssh into macOS: `ssh-into-macos`, `ssh-password-refused`, `windows-share`, `safari-loads-page` and
  `apps-open`. The job set no `BERINGIA_SSH_KEY`, and this machine has no key at the place `docs/usage.md` suggests:
  `ls ~/beringia-work/ssh/` prints `No such file or directory`.
  Without a key, `chrome-demo.sh` also leaves the Windows shares off (`BERINGIA_SHARES=none`).
- `crash-reports` always writes a SKIP line. Here it lists none.

These six checks are therefore not part of the baseline. A fuller baseline needs a run with a key set up as
`docs/usage.md` ("ssh into macOS") describes.

The run directory also keeps the run's screenshots (`fb-120s.png`, `fb-240s.png`, `fb-360s.png`, `fb-480s.png`), the
e2e frames, `dmesg.txt` and `console.log`, and the harvested macOS logs (`macos-logs/`).

## Versions

| item | value |
|---|---|
| macOS | 26.0, build 25A353 (`sw_vers` in the run: not verified (未核实); see below) |
| XNU | tag xnu-12377.1.9, plus 69 Beringia patches: `xnu-12377.1.9-69-g8f8a99e` |
| Host kernel | `6.18.58.1-microsoft-standard-WSL2`, built from `LINUX_KDIR=/home/solar/w/src/wsl-kernel` at tag `linux-msft-wsl-6.18.58.1` |
| clang | 21.1.8 (Ubuntu `clang-21`, installed 2026-11-24 and not changed since, per dpkg's log). It builds the host tools, and builds XNU and the kexts through the Darwin toolchain wrapper |
| Mesa | 26.3.1 source trees for lavapipe (CPU Metal bundle) and dozen. That the binaries in use were built from them is not verified (未核实). Ubuntu's own Mesa is 25.2.8 |
| WSL kernel | `.wslconfig` names `C:\\Users\\solar\\wsl-x86\\bzImage`, sha256 `a2e0f38b7b54b643cd8c4cf2b1955bfb8c3d536b88e122849d068f1ba41758e4` |

The commands behind each row follow. `$BERINGIA_*` and `$LINUX_KDIR` are the values after `. scripts/lib/env.sh` in
`/home/solar/wt/gpu-main`.

### macOS build

```
$ ls /home/solar/beringia-work/assets
25A353
$ grep -n '"MACOS_BUILD"' crates/core/src/rules.rs
21:: "${MACOS_BUILD:=25A353}"
$ grep -A1 -E 'ProductBuildVersion|ProductVersion' $BERINGIA_ASSETS/final-root/System/Library/CoreServices/SystemVersion.plist
	<key>ProductBuildVersion</key>
	<string>25A353</string>
	<key>ProductVersion</key>
	<string>26.0</string>
```

The run booted `golden=/home/solar/beringia-work/assets/25A353/system.cryptex.img` (`meta.txt`).

**`sw_vers` inside the run: not verified (未核实).** The e2e test runs `sw_vers` only over ssh, and ssh was skipped
(no `BERINGIA_SSH_KEY`). Two things the run did record agree with 25A353:

- `macos-logs/install.log` has a softwareupdated line from this boot. Its time is in UTC-8: 08:27:30-08 is 01:27:30
  JST, 14 s after the run's `date=`.

  ```
  $ grep -n 'Current System Version' <run>/macos-logs/install.log | tail -1
  1451:2026-12-06 08:27:30-08 Mac softwareupdated[240]: Previous System Version : 26.0 (25A353), Current System Version : 26.0 (25A353)
  ```

- The console channel reported `uname -a` in macOS (the e2e check `beringia-exec` saved it):

  ```
  $ cat <run>/e2e/beringia-exec.txt
  Darwin Mac 25.0.0 Darwin Kernel Version 25.0.0: Thu Nov 26 12:26:36 CST 2026; solar:obj/DEVELOPMENT_X86_64 Beringia1,1
  ```

### XNU

```
$ grep -n -E '"XNU_(TAG|COMMIT)"' crates/core/src/rules.rs
17:: "${XNU_TAG:=xnu-12377.1.9}"                                  # macOS 26.0, build 25A353
18:: "${XNU_COMMIT:=f6217f891ac0bb64f3d375211650a4c1ff8ca1ea}"
$ git -C /home/solar/w/xnu-recover rev-parse 'xnu-12377.1.9^{commit}'
f6217f891ac0bb64f3d375211650a4c1ff8ca1ea
$ git -C /home/solar/w/xnu-recover describe --tags --long; git -C /home/solar/w/xnu-recover rev-parse HEAD
xnu-12377.1.9-69-g8f8a99e
8f8a99e49981d8e174ae3832438f477d5b791dc5
$ git -C /home/solar/w/xnu-recover rev-list --count xnu-12377.1.9..HEAD; grep -v '^#' patches/xnu/series | grep -c .
69
69
```

The run's `meta.txt` has `xnu_src=/home/solar/w/xnu-recover` and `xnu_rev=xnu-12377.1.9-69-g8f8a99e`. That value is
`git describe` of the source directory. Only timestamps show whether the kernel binary was built from exactly that
tree. The kernel is 40 s newer than the source's last commit, and no source file is newer than the kernel:

```
$ git -C /home/solar/w/xnu-recover log -1 --format=%ci
2026-12-02 17:29:17 +0900
$ stat -c '%y %s' $BERINGIA_BUILD/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped
2026-12-02 17:29:57.138990667 +0900 28556256
$ find /home/solar/w/xnu-recover -path /home/solar/w/xnu-recover/.git -prune -o -type f \
    -newer $BERINGIA_BUILD/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped -print | wc -l
0
```

One difference with this repository was recorded and not fixed. Compared with the source's
`EXTERNAL_HEADERS/beringia/abi.h`, this repository's `native/include/beringia/abi.h` has 12 added lines and 1 changed line:

```
$ diff /home/solar/w/xnu-recover/EXTERNAL_HEADERS/beringia/abi.h native/include/beringia/abi.h | grep -E '^[0-9]'
220a221,232
224c236
```

- The 12 added lines (hunk 220a221,232) define `BERINGIA_GPU_OPEN_DISPLAY`, `BERINGIA_GPU_OPEN_CAPTURE` and
  `BERINGIA_GPU_GUEST_MAP_BASE`, with their comments and one blank line.
- The 1 changed line (hunk 224c236) is the comment on `flags` in `struct beringia_gpu_open`. It was `/* 0 */` and is
  now `/* 0, BERINGIA_GPU_OPEN_DISPLAY or _CAPTURE */`.

`beringia xnu prepare` (`crates/cli/src/install/xnu.rs`) copies that header in only when the source is prepared.

### Host kernel

```
$ uname -r; uname -v
6.18.58.1-microsoft-standard-WSL2
#2 SMP PREEMPT_DYNAMIC Tue Nov 24 07:31:08 CST 2026
$ grep -n '^LINUX_KDIR' local.env
9:LINUX_KDIR=/home/solar/w/src/wsl-kernel
$ git -C $LINUX_KDIR describe --tags --long --dirty; git -C $LINUX_KDIR rev-parse HEAD; git -C $LINUX_KDIR tag --points-at HEAD
linux-msft-wsl-6.18.58.1-0-ga98917192
a989171929bed4ea681be8d77333845ce1c1732a
linux-msft-wsl-6.18.58.1
$ git -C $LINUX_KDIR status --short | wc -l
0
$ cat $LINUX_KDIR/include/config/kernel.release
6.18.58.1-microsoft-standard-WSL2
$ modinfo -F vermagic native/linux/host/beringia_host.ko        # after the build below
6.18.58.1-microsoft-standard-WSL2 SMP preempt mod_unload modversions
$ cat /proc/version
Linux version 6.18.58.1-microsoft-standard-WSL2 (solar@DESKTOP-P4O9GTV) (gcc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0, GNU ld (GNU Binutils for Ubuntu) 2.42) #2 SMP PREEMPT_DYNAMIC Tue Nov 24 07:31:08 CST 2026
```

`local.env` is git-ignored. `make -s -C $LINUX_KDIR kernelrelease` prints `6.18.58.1-microsoft-standard-WSL2+`, with a
`+`. The release the tree was built with, and the release the modules carry, has no `+`.

### clang and Mesa

```
$ clang-21 --version | head -1                  # tools/macos/build.sh and tools/beringia/build.sh: cc=clang-21
Ubuntu clang version 21.1.8 (++20251221032922+2078da43e25a-1~exp1~20251221153059.70)
$ /usr/bin/ld64.lld-21 --version
Ubuntu LLD 21.1.8
$ readlink $BERINGIA_TOOLCHAIN/binx86/target-clang     # the compiler of XNU and the kexts
/home/solar/w/dvm/compat/xnu-linux/linux/darwin-tool.py
$ python3 -c '...' $BERINGIA_TOOLCHAIN/binx86/linux-toolchain.json   # its "clang", "appleclang", "native_compile"
clang = "/usr/lib/llvm-21/bin/clang"
appleclang = null
native_compile = true
$ /usr/lib/llvm-21/bin/clang --version | head -1
Ubuntu clang version 21.1.8 (++20251221032922+2078da43e25a-1~exp1~20251221153059.70)
$ stat -c '%y' $BERINGIA_TOOLCHAIN/binx86/linux-toolchain.json
2026-11-24 07:47:03.801377260 +0900
$ dpkg-query -W -f='${Package} ${Version}\n' clang-21 lld-21; dpkg -S /usr/lib/llvm-21/bin/clang
clang-21 1:21.1.8~++20251221032922+2078da43e25a-1~exp1~20251221153059.70
lld-21 1:21.1.8~++20251221032922+2078da43e25a-1~exp1~20251221153059.70
clang-21: /usr/lib/llvm-21/bin/clang
$ grep -n 'install clang-21' /var/log/dpkg.log /var/log/dpkg.log.1
/var/log/dpkg.log.1:10010:2026-11-24 06:36:03 install clang-21:amd64 <none> 1:21.1.8~++20251221032922+2078da43e25a-1~exp1~20251221153059.70
$ grep -c -E 'clang-21|lld-21' /var/log/dpkg.log /var/log/dpkg.log.1
/var/log/dpkg.log:0
/var/log/dpkg.log.1:14
$ grep -h -E 'clang-21|lld-21' /var/log/dpkg.log.1 | cut -c1-10 | sort | uniq -c
     14 2026-11-24
$ head -1 /var/log/dpkg.log.1 | cut -c1-19; tail -1 /var/log/dpkg.log | cut -c1-19
2026-09-08 00:13:00
2026-12-06 07:30:57
$ cat $BERINGIA_WORK/gpu/src/mesa/VERSION $BERINGIA_WORK/gpu/dzn/src/mesa/VERSION
26.3.1
26.3.1
$ sha256sum $BERINGIA_WORK/gpu/build/mesa-26.3.1.tar.xz
4e4e438eac7b840a9383988cbb7c08dad8041da544b9319fc26d319fa7348961  /home/solar/beringia-work/gpu/build/mesa-26.3.1.tar.xz
$ dpkg-query -W -f='${Package} ${Version}\n' libgl1-mesa-dri mesa-vulkan-drivers libegl-mesa0
libegl-mesa0 25.2.8-0ubuntu0.24.04.5
libgl1-mesa-dri 25.2.8-0ubuntu0.24.04.5
mesa-vulkan-drivers 25.2.8-0ubuntu0.24.04.5
```

**clang.** dpkg's two logs cover 2026-09-08 to 2026-12-06. In that span, clang-21 21.1.8 was installed on 2026-11-24
06:36:03, and all 14 clang-21/lld-21 lines are from that day. No later line installs, upgrades or removes either
package. The toolchain wrapper's configuration file is dated 2026-11-24 07:47:03 and names
`/usr/lib/llvm-21/bin/clang`. Both dates are before the XNU kernel (2026-12-02) and this build (2026-12-07).

**Mesa.** The Mesa tarball's hash is the pin in `gpu/cpu-metal/scripts/fetch-sources.sh:73-74`. The run used the CPU
Metal bundle as found, not rebuilt:

```
$ stat -c '%y' $BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle
2026-12-06 03:52:30.542508513 +0900
```

The following are not verified (未核实):

- that this bundle's lavapipe was built from the 26.3.1 tree above;
- that any dozen build in use was made from its 26.3.1 tree;
- whether dozen took part in this run at all. Its boot arguments have `beringia_accel=0 beringia_metal=1`, the CPU
  Metal plugin.

### `.wslconfig` and the bzImage

`.wslconfig` was read only:

```
$ grep -n -i -E '^\s*kernel' /mnt/c/Users/solar/.wslconfig
2:kernel=C:\\Users\\solar\\wsl-x86\\bzImage
5:kernelCommandLine=memmap=3G$0x20000000 memmap=4G$0x400000000 nopti ibt=off nmi_watchdog=0
$ sha256sum /mnt/c/Users/solar/wsl-x86/bzImage $LINUX_KDIR/arch/x86/boot/bzImage
a2e0f38b7b54b643cd8c4cf2b1955bfb8c3d536b88e122849d068f1ba41758e4  /mnt/c/Users/solar/wsl-x86/bzImage
a2e0f38b7b54b643cd8c4cf2b1955bfb8c3d536b88e122849d068f1ba41758e4  /home/solar/w/src/wsl-kernel/arch/x86/boot/bzImage
$ stat -c '%y %s %n' /mnt/c/Users/solar/wsl-x86/bzImage $LINUX_KDIR/arch/x86/boot/bzImage
2026-11-24 10:49:41.317377800 +0900 15811584 /mnt/c/Users/solar/wsl-x86/bzImage
2026-11-24 08:31:44.981200109 +0900 15811584 /home/solar/w/src/wsl-kernel/arch/x86/boot/bzImage
$ file /mnt/c/Users/solar/wsl-x86/bzImage
... bzImage, version 6.18.58.1-microsoft-standard-WSL2 (solar@DESKTOP-P4O9GTV) #2 SMP PREEMPT_DYNAMIC Tue Nov 24 07:31:08 CST 2026, ...
```

The kernel that `.wslconfig` names and the one `LINUX_KDIR` built are the same file, byte for byte. Its version
string matches `uname -v` of the running kernel.

Line 5 makes the memory carve-out. Its two `memmap=` reservations, 3 GiB at 0x20000000 and 4 GiB at 0x400000000, are
the two ranges in the run's `meta.txt`, `carve=0x20000000:0xc0000000,0x400000000:0x100000000` (start:size; 0xc0000000
is 3 GiB, 0x100000000 is 4 GiB).

## How the baseline was built and run

The build was done as `solar`, in `/home/solar/wt/gpu-main` (branch `work-144hz`, ADR 0012), at `ac927e0`. It follows
the steps that `docs/usage.md` ("Running Google Chrome") and the "Before:" header of `beringia demo chrome` name:

```sh
. scripts/lib/env.sh
make -s -C native/linux/host KDIR="$LINUX_KDIR" && make -s -C native/linux/loader KDIR="$LINUX_KDIR"
beringia kc full     # Beringia's kexts and Apple's onto the XNU kernel: "KC: 62 kexts", build/kc/prelinkedkernel
tools/macos/build.sh         # cgprobe and the other macOS-side probes
tools/beringia/build.sh      # beringia-chand, for the console-channel check (beringia-exec)
```

The build log is `/home/solar/beringia-work/logs/t6-baseline-build.log`. All five steps ended with `-- rc=0` there,
and the build script ended with `== end 2026-12-07T01:26:47+09:00 rc=0`. The warnings in the log:

```
$ grep -c objtool <log>                    # the host module: "unreachable instruction"
14
$ grep -v objtool <log> | grep -i warning | sort | uniq -c
      7 ld: warning: directory not found for option '-F/System/Library/Frameworks/'
```

The script ran `sha256sum` on its outputs (from the log):

```
cf5119c387d80d2c0f3f7d795bc782dea4fbc364c605612e9d66f74a0b3dbd48  native/linux/host/beringia_host.ko
9271fae959af73bdda02090564a3314306d9e94b4c22f3ad6f9ce40d917b1c8d  native/linux/loader/beringia_xnu.ko
8b70fbc7652e8d508ad385817641653ef242bd8cb4116ddeb847b0ecaf8d566a  /home/solar/beringia-work/wt/gpu-main/build/kc/prelinkedkernel
309f03e66499aa41ff871367337f089d4c26c4a6316c4d999af8a1fec56397b4  /home/solar/beringia-work/wt/gpu-main/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped
```

Then one run-queue job ran as root, without building:

```sh
bash /mnt/c/Users/solar/Desktop/ws/Beringia/r0/runq.sh submit --name t6-baseline --cwd /home/solar/wt/gpu-main \
  --timeout 5400 -- env BERINGIA_NO_BUILD=1 tests/e2e/chrome-desktop.sh
```

`tests/e2e/chrome-desktop.sh` does the whole run:

- It boots the run itself through `beringia demo chrome`: the desktop boot arguments, 4 CPUs,
  `system.cryptex.img`, and Chrome on `https://www.baidu.com`.
- It checks the run while it goes, shuts it down, checks the logs, and writes `<run>/e2e/result.txt`.

The following were not rebuilt for this baseline and were used as found:

- **The XNU kernel**, `$BERINGIA_BUILD/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped`. Its date
  (`stat`) and sha256 (the build log) are above; see "XNU".
- **The CPU Metal bundle**, `$BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle`. Its date is under "clang and Mesa".
- **Google Chrome**, `$BERINGIA_WORK/apps/Google Chrome.app`.
- **The golden image**, `$BERINGIA_ASSETS/system.cryptex.img`:

  ```
  $ stat -c '%y %s' $BERINGIA_ASSETS/system.cryptex.img
  2026-11-30 08:41:43.963024265 +0900 42949672960
  ```
