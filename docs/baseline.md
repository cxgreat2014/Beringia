<!-- SPDX-License-Identifier: GPL-2.0-only -->
# The pinned baseline

This document lists the versions Beringia runs on, and one existing run that was checked end to end with them. Every
value below was read on 2026-12-07 with the command shown beside it; outputs are shortened. A value that could not be
read that way is marked "not verified (未核实)". To compare a later change against this baseline, rerun the same job
(see "How the baseline was built and run") and diff the two `e2e/result.txt` files.

## The current milestone run

**Run `20261207-012709` is the current milestone.** Its directory is `/mnt/c/Users/solar/xnu-work/runs/20261207-012709/`.
Because this document cites it, it belongs on the protection list of
[ADR 0012](adr/0012-trees-branches-and-run-locations.md) (D6).

The old milestone run no longer exists:

```
$ ls -d /mnt/c/Users/solar/xnu-work/runs/20261204-051045
ls: cannot access '/mnt/c/Users/solar/xnu-work/runs/20261204-051045': No such file or directory
```

Before this run, `ls /mnt/c/Users/solar/xnu-work/runs` listed 94 runs, from `20261204-070157` to `20261206-145440`.
After it, the count is 95. The only description of the old run still in the repository is
`docs/research/2026-12-03-display-gate.md:455`, which says its framebuffer showed only the cursor (`lit=0.0 colours=6`).

### What the run was

From the run's `meta.txt`:

```
run_id=20261207-012709
date=2026-12-07T01:27:16+09:00
host_kernel=6.18.58.1-microsoft-standard-WSL2
beringia_rev=36fd347-dirty
xnu_src=/home/solar/w/xnu-recover
xnu_rev=xnu-12377.1.9-69-g8f8a99e
kernel_sha256=8b70fbc7652e8d508ad385817641653ef242bd8cb4116ddeb847b0ecaf8d566a
boot_args=-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_hide_preboot=1 beringia_no_coredump=1 beringia_pci=1 beringia_accel=0 beringia_metal=1 amfi_get_out_of_my_way=1
golden=/home/solar/beringia-work/assets/25A353/system.cryptex.img
ncpus=4
note=Chrome: https://www.baidu.com (...)
```

- **The commit of the build** was `a6765f8` on `work-144hz`. `git rev-parse HEAD` printed
  a6765f895344fe2aaf6abbb6055a64d54f13c28e when the build started (2026-12-07 01:26:15).
- **The commit of the run** differs, because other work landed on `work-144hz` while the job ran:
  - The boot (`meta.txt`) recorded `beringia_rev=36fd347-dirty`.
  - The e2e test, which started 8 minutes later, recorded `tree 8db6175`.
  - `git diff --stat a6765f8 8db6175` touches only `tools/docs/check_evidence.py`, `tests/tools/test_check_evidence.py`,
    `tools/debug/vail_probe.py`, `tools/debug/vail-probe.bt`, `tests/tools/test_vail_probe.py` and
    `docs/research/2026-12-06-branch-reconciliation.md`. None of them is built or booted.
  - `-dirty` comes from an uncommitted change to `tools/debug/boot-window-diag.sh`. That file is not built or booted
    either.
- **The booted kernel is the one this build made.** The `kernel_sha256` in `meta.txt` equals
  `sha256sum $BERINGIA_BUILD/kc/prelinkedkernel` after the build (8b70fbc7...d566a).
- **The run-queue job** (name `t6-baseline`) ran from 01:27:09 to 01:36:39 and ended with rc=0. Its log is under
  `/home/solar/beringia-work/runq/logs/`.

### The e2e result

`<run>/e2e/result.txt`, exactly as written:

```
e2e run 20261207-012709, https://www.baidu.com, 2026-12-07T01:35:17+09:00, tree 8db6175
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
  `apps-open`. The job set no `BERINGIA_SSH_KEY`, and this machine has no key at `~/beringia-work/ssh/`.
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
| clang | 21.1.8 (Ubuntu `clang-21`), for the host tools and, through the Darwin toolchain wrapper, for XNU and the kexts |
| Mesa | 26.3.1 for lavapipe (CPU Metal bundle) and dozen; Ubuntu's own Mesa is 25.2.8 |
| WSL kernel | `.wslconfig` names `C:\\Users\\solar\\wsl-x86\\bzImage`, sha256 `a2e0f38b7b54b643cd8c4cf2b1955bfb8c3d536b88e122849d068f1ba41758e4` |

The commands behind each row follow. `$BERINGIA_*` and `$LINUX_KDIR` are the values after `. scripts/lib/env.sh` in
`/home/solar/wt/gpu-main`.

### macOS build

```
$ ls /home/solar/beringia-work/assets
25A353
$ grep -n 'MACOS_BUILD:=' scripts/lib/env.sh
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

- `macos-logs/install.log` has a softwareupdated line from this boot. The guest clock is UTC-8, so 08:27:30-08 is
  01:27:30 JST, 14 s after the run's `date=`:

  ```
  1451:2026-12-06 08:27:30-08 Mac softwareupdated[240]: Previous System Version : 26.0 (25A353), Current System Version : 26.0 (25A353)
  ```

- The console channel (`e2e/beringia-exec.txt`, `uname -a` in macOS) reported:

  ```
  Darwin Mac 25.0.0 Darwin Kernel Version 25.0.0: Thu Nov 26 12:26:36 CST 2026; solar:obj/DEVELOPMENT_X86_64 Beringia1,1
  ```

### XNU

```
$ grep -n -E 'XNU_(TAG|COMMIT):=' scripts/lib/env.sh
17:: "${XNU_TAG:=xnu-12377.1.9}"                                  # macOS 26.0, build 25A353
18:: "${XNU_COMMIT:=f6217f891ac0bb64f3d375211650a4c1ff8ca1ea}"
$ git -C /home/solar/w/xnu-recover rev-parse 'xnu-12377.1.9^{commit}'
f6217f891ac0bb64f3d375211650a4c1ff8ca1ea
$ git -C /home/solar/w/xnu-recover describe --tags --long; git -C /home/solar/w/xnu-recover rev-parse HEAD
xnu-12377.1.9-69-g8f8a99e
8f8a99e49981d8e174ae3832438f477d5b791dc5
$ git -C /home/solar/w/xnu-recover rev-list --count xnu-12377.1.9..HEAD; grep -v '^#' xnu/series | grep -c .
69
69
```

The run's `meta.txt` has `xnu_src=/home/solar/w/xnu-recover` and `xnu_rev=xnu-12377.1.9-69-g8f8a99e`. That value is
`git describe` of the source directory. Whether the kernel binary was built from exactly that tree is shown only by
timestamps:

- HEAD was committed 2026-12-02 17:29:17.
- `kernel.development.unstripped` is dated 2026-12-02 17:29:57.
- `find /home/solar/w/xnu-recover -path /home/solar/w/xnu-recover/.git -prune -o -type f -newer <kernel> -print`
  prints nothing.

One difference with this repository was recorded and not fixed. The source's `EXTERNAL_HEADERS/beringia/abi.h` lacks
12 lines that `xnu/include/beringia/abi.h` has:

- `BERINGIA_GPU_OPEN_DISPLAY` and `BERINGIA_GPU_OPEN_CAPTURE`;
- `BERINGIA_GPU_GUEST_MAP_BASE`;
- a changed comment on the flags field.

`scripts/xnu/prepare.sh:42` copies that header in only when the source is prepared.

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
$ modinfo -F vermagic host/beringia_host.ko        # after the build below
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

The Mesa tarball's hash is the pin in `gpu/cpu-metal/scripts/fetch-sources.sh:73-74`. The run used the CPU Metal
bundle `$BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle`, built 2026-12-06 03:52:30. That this bundle's lavapipe was built
from the 26.3.1 tree above is not verified (未核实): the bundle was used as found, not rebuilt.

### `.wslconfig` and the bzImage

`.wslconfig` was read only:

```
$ grep -n -i -E '^\s*kernel' /mnt/c/Users/solar/.wslconfig
2:kernel=C:\\Users\\solar\\wsl-x86\\bzImage
$ sha256sum /mnt/c/Users/solar/wsl-x86/bzImage $LINUX_KDIR/arch/x86/boot/bzImage
a2e0f38b7b54b643cd8c4cf2b1955bfb8c3d536b88e122849d068f1ba41758e4  /mnt/c/Users/solar/wsl-x86/bzImage
a2e0f38b7b54b643cd8c4cf2b1955bfb8c3d536b88e122849d068f1ba41758e4  /home/solar/w/src/wsl-kernel/arch/x86/boot/bzImage
$ file /mnt/c/Users/solar/wsl-x86/bzImage
... bzImage, version 6.18.58.1-microsoft-standard-WSL2 (solar@DESKTOP-P4O9GTV) #2 SMP PREEMPT_DYNAMIC Tue Nov 24 07:31:08 CST 2026, ...
```

The kernel `.wslconfig` names and the one `LINUX_KDIR` built are byte for byte the same file (15811584 bytes). Its
version string matches `uname -v` of the running kernel.

## How the baseline was built and run

The build was done as `solar`, in `/home/solar/wt/gpu-main` (branch `work-144hz`, ADR 0012), at `a6765f8`. It follows
the steps that `docs/usage.md` ("Running Google Chrome") and the "Before:" header of `scripts/run/chrome-demo.sh` name:

```sh
. scripts/lib/env.sh
make -s -C host KDIR="$LINUX_KDIR" && make -s -C loader KDIR="$LINUX_KDIR"
scripts/kc/build-full.sh     # Beringia's kexts and Apple's onto the XNU kernel: "KC: 61 kexts", build/kc/prelinkedkernel
tools/macos/build.sh         # cgprobe and the other macOS-side probes
tools/beringia/build.sh      # beringia-chand, for the console-channel check (beringia-exec)
```

All five steps ended with rc=0. The host module build printed only objtool "unreachable instruction" warnings. The
output files' sha256:

- `beringia_host.ko`: cf5119c387d80d2c0f3f7d795bc782dea4fbc364c605612e9d66f74a0b3dbd48
- `beringia_xnu.ko`: 9271fae959af73bdda02090564a3314306d9e94b4c22f3ad6f9ce40d917b1c8d
- `prelinkedkernel`: 8b70fbc7652e8d508ad385817641653ef242bd8cb4116ddeb847b0ecaf8d566a

The build log is `/home/solar/beringia-work/logs/t6-baseline-build.log`.

Then one run-queue job ran as root, without building:

```sh
bash /mnt/c/Users/solar/Desktop/ws/Beringia/r0/runq.sh submit --name t6-baseline --cwd /home/solar/wt/gpu-main \
  --timeout 5400 -- env BERINGIA_NO_BUILD=1 tests/e2e/chrome-desktop.sh
```

`tests/e2e/chrome-desktop.sh` does the whole run:

- It boots the run itself through `scripts/run/chrome-demo.sh`: the desktop boot arguments, 4 CPUs,
  `system.cryptex.img`, and Chrome on `https://www.baidu.com`.
- It checks the run while it goes, shuts it down, checks the logs, and writes `<run>/e2e/result.txt`.

The following were not rebuilt for this baseline and were used as found:

- **The XNU kernel**, `$BERINGIA_BUILD/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped`, dated 2026-12-02
  17:29:57, sha256 309f03e66499aa41ff871367337f089d4c26c4a6316c4d999af8a1fec56397b4. See "XNU" above.
- **The CPU Metal bundle**, `$BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle`.
- **Google Chrome**, `$BERINGIA_WORK/apps/Google Chrome.app`.
- **The golden image**, `$BERINGIA_ASSETS/system.cryptex.img`, dated 2026-11-30 08:41:43.
