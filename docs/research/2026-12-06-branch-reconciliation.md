<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 分支对账：work-gpu12、origin/main、work-144hz 对 main

执行于 2026-12-07（项目整理计划 2026-12-06 的 Task 4；决定 D2、D3 见
`docs/adr/0012-trees-branches-and-run-locations.md`）。仓库是 `/home/solar/wt/gpu12` 的 `.git`（gpu-main、
main-integrate 是它的 worktree），git 2.43。完整命令输出（cherry 列表、patch-id、range-diff、冲突现场、测试日志）在
`/home/solar/beringia-work/evidence/consolidation-20261206/task4/`（不进 git），下文记作 `EV/`。

## 结论

- work-gpu12 唯一的 `+` 提交 `eccdf1a` 标为 **已被替代（249c19d）**。`249c19d` 是同一提交在 main 上的重放：作者、
  作者时间、提交信息逐字相同，两份补丁的增删行只差一行 `#include <fcntl.h>`，而 main 在 `249c19d` 之前已由 `dc10f4d`
  加了这一行。没有提交标为“移植”，所以 Step 3 没有 cherry-pick。
- origin/main 对 main 是 0 个 `+`，64 个 `-`。但 main 不包含 origin/main（merge-base `9f02b87`），向 origin 推 main
  不是快进（§6）。
- work-144hz 已 rebase 到 main，吸收 `c8882aa`：旧尖端 `bf95cfc` → 新尖端 `2e66ceb`（本文档的提交在它之上），
  157 个提交。2 处冲突都在第一个提交 `dca5d8f`，已解决（§3.1）。rebase 前后**逐提交的树完全相同**（157/157）：
  `dca5d8f` 本来就带着 `c8882aa` 的全部改动（`docs/research/2026-12-04-high-refresh.md` 末段 3 行由 `dca5d8f` 的
  改写取代，见 §3.1），所以这次吸收只改历史，不改任何文件（§3.2）。
- 回归：单元测试 rebase 前后都是 91 个 OK；selftest（runq job `20261207-011306-t4-selftest-378325`）rc=0、PASSED、
  0 条内核警告。
- 新的本地 tag（未推送）：`archive/work-gpu12-20261204` → `eccdf1a`；`archive/work-144hz-pre-rebase-20261207` →
  `bf95cfc`（保留 rebase 前每个被引用的旧 sha）。

## 1. 起点（2026-12-07，rebase 之前）

| ref | sha | 说明 |
|---|---|---|
| `main` | `c8882aa` | 集成分支，checkout 在 `/home/solar/wt/main-integrate` |
| `work-144hz` | `bf95cfc` | 日常分支，checkout 在 `/home/solar/wt/gpu-main` |
| `work-gpu12` | `eccdf1a` | 已冻结，checkout 在 `/home/solar/wt/gpu12` |
| `origin/main` | `6da5c09` | origin = `/home/solar/beringia-tidy2`，本机的非裸仓库（`rev-parse --is-bare-repository` 为 false），它的 `main` 现在也是 `6da5c09` |
| `github/main` | `c8882aa` | 本地的 remote-tracking ref；本任务没有联系 github（无 fetch、无 push） |

merge-base：`main`×`work-144hz` = `55d1406`；`main`×`work-gpu12` = `9f02b87`；`main`×`origin/main` = `9f02b87`。

## 2. Step 1：对照表

```
$ git cherry -v main work-gpu12      # 1 个 +，101 个 -
+ eccdf1ae812527687c44b5fa193057da9949424f gpu: remote readback works, desktop reaches the fb; AP threads pre-created
$ git cherry -v main origin/main     # 0 个 +，64 个 -
$ git cherry -v main work-144hz      # 157 个 +，0 个 -
$ git cherry -v work-144hz main      # 反方向：main 上 work-144hz 没有的
+ c8882aaced0f13bbbee18e12d029033232808e1b gpu: stabilize remote display readback
```

完整列表：`EV/cherry-main-work-gpu12.txt`、`EV/cherry-main-origin-main.txt`、`EV/cherry-main-work-144hz.txt`、
`EV/cherry-work-144hz-main.txt`。

### 2.1 work-gpu12 的 `+`：`eccdf1a` — 已被替代（249c19d）

- `249c19d` 与 `eccdf1a` 的提交信息逐字相同（两者 `git log -1 --format=%B` 的 `diff` 无输出）；作者都是同一人，作者时间
  都是 2026-12-04 07:05:09 +0900；提交时间 `eccdf1a` 07:05:09，`249c19d` 07:12:35。
- 父提交：`eccdf1a^` = `9b95ed7`；`249c19d^` = `8e66172`，正是 `9b95ed7` 在 main 上的 patch-id 等价提交（§2.4 第 101 行）。
- `git range-diff eccdf1a^! 249c19d^!`（`EV/range-diff-eccdf1a-249c19d.txt`）里两份补丁唯一的增删行差别是
  `gpu/remote/gpud.c` 的 `+#include <fcntl.h>`：`eccdf1a` 加它，`249c19d` 不需要加，因为 `249c19d^:gpu/remote/gpud.c`
  第 38 行已有，是 `dc10f4d`（gpu/remote: debugging aids in beringia-gpud）加的
  （`git log -S'#include <fcntl.h>' 9f02b87..249c19d -- gpu/remote/gpud.c` 只列出 `dc10f4d`）。range-diff 其余各行只是
  上下文行不同（gpud.c 的文件头注释与 include、`host/cpu.c` 的 `struct bh_cpu`、`scripts/run/boot.sh`）。两个提交的
  `--stat` 只差 gpud.c 一行（935 对 934）。
- `249c19d` 是 main 的祖先，因而也是 rebase 前后 work-144hz 的祖先（`git merge-base --is-ancestor` 均成立）：
  work-144hz 早已有这份改动。`git log 8e66172..main -- <eccdf1a 的 13 个文件>` 在 `249c19d` 之后还列出 17 个提交
  （`6bbef44` … `c8882aa`），它们是在 `249c19d` 之上的继续修改，不是另一份替代。
- `git cherry` 显示 `+` 的原因：patch-id 计入补丁的每一行，多出的 include 行和变了的上下文使两者的 patch-id 不同。

移植 `eccdf1a` 只会重复一份已有的改动，所以不移植。

### 2.2 origin/main：0 个 `+`

64 个提交全部是 `-`，没有需要标注的提交。`origin/main`（`6da5c09`）是 work-gpu12 的祖先
（`git merge-base --is-ancestor origin/main work-gpu12` 成立，`git rev-list --count work-gpu12..origin/main` = 0），
它的 64 个提交就是 work-gpu12 在 `9f02b87` 之后的前 64 个，所以它的对照表就是 §2.4 的第 1–64 行（`o` 列）。
main 不包含 `origin/main`：`git merge-base --is-ancestor origin/main main` 不成立，`origin/main..main` 136 个提交，
`main..origin/main` 64 个。推送的含义见 §6。

### 2.3 work-144hz：157 个 `+`，作为一组由 D3 的 rebase 带过去

按 R24 不逐条标注：157 个 `+` 都是 work-144hz 自己的工作，第一个 `dca5d8f`（display: fuse readback and validate VAIL
144 path，2026-12-05 06:23 +0900），最后一个 `bf95cfc`（docs(adr): index 0012）。计划撰写时是 154 个；之后 Task 3 在
work-144hz 上加了 `e566502`、`4ecf778`、`bf95cfc`（`git rev-list --count 55d1406..a6320c1` = 154）。0 个 `-`。

### 2.4 patch-id 对照表（work-gpu12 → main）

方法：两边各用 `git log -p --no-merges --format='commit %H' <range> | git patch-id --stable`（range 为
`main..work-gpu12` 与 `work-gpu12..main`），按 patch-id 连接；`origin/main` 同样做了一遍，结果与本表第 1–64 行逐行
一致。原始文件 `EV/map-work-gpu12-to-main.txt`、`EV/map-origin-main-to-main.txt`、`EV/pid-*.txt`。

列：序号（从旧到新）、cherry 标记、work-gpu12 的提交、main 上的等价提交、`o` = 也在 origin/main 上、主题（截到 90 字符）。

<details><summary>102 行</summary>

```
  1 - 4ea3701 10cddfb o timer/idle bring-up fixes, project docs, and the WSL watchdog
  2 - 94c83f1 fc34ac5 o run: armed-run watchdog, per-run evidence directories, fail-fast boots
  3 - 8c5e659 3f63bd9 o host: state safety net; self-test covers sleeping host calls and tampering
  4 - d29bca8 8873cfc o host, loader: idle waits in ms, atomic pending word, thread dump trigger
  5 - 8462805 5cd19ae o xnu: the host-LAPIC reset fix and hosted guards; boots into bsd_init
  6 - 3affe61 ae54c00 o ci: make the lint job pass
  7 - 9ea80c0 2cbc941 o docs: current state, the LAPIC root cause, debugging tools
  8 - 6f433d8 add249a o kc: link Apple's kexts into a legacy prelinked kernel with OpenCorePkg
  9 - 2b2a57a 066bfb1 o xnu: hash kernel addresses without corecrypto until it registers
 10 - fa8fb7c 50578f1 o docs: the M4 spike; corecrypto + pthread boot to the root device wait
 11 - 561927c 63071ff o kc, xnu: the security stack loads; M4-c and the M4 exit reached
 12 - 2b9fb94 00e388a o loader, tests: RAM-disk root; first Apple userland (real launchd)
 13 - 06ec79c fdf84dd o xnu: unblock hw.osenvironment without an NVRAM controller (M5)
 14 - a156362 37b29f2 o xnu: log fatal userspace exception details (bring-up aid)
 15 - 724a27c b5d4ca0 o xnu: map only the carve-outs in the physmap (P2)
 16 - f661243 7c5e319 o host, loader, kexts: clear CR4.UMIP on foreign entry; BeringiaDisk
 17 - 7ff73f8 525dca6 o docs: M5 userspace bring-up record, current status and debugging notes
 18 - 386f1a3 f7a5293 o host, run: restore Linux's CR4 on every exit; stop expired runs cleanly
 19 - b42760b 608f290 o loader, kexts: platform UUID from system-id, fsync flush, BeringiaSMC
 20 - 9a19bd6 e3c7aa1 o xnu: hosted patches 0039-0045; guards and fixes from the audit
 21 - 37700a6 6465e2d o docs: audit of the M4/M5 work; the full system boots to ~130 daemons
 22 - d40a915 d4846fc o xnu, kc, docs: the IOKit registry goes quiet; WindowServer launches
 23 - 30eabdb 0424a07 o loader: console line buffers off the stack
 24 - 975fe31 6fb544a o host, loader, xnu: a boot framebuffer and user-space thread dumps
 25 - b431b35 6d8a65d o kc, tools, docs: WindowServer runs and draws on the boot framebuffer
 26 - 826ac92 a7f8636 o kexts: BeringiaFramebuffer, an IOFramebuffer CoreDisplay accepts
 27 - 3b7a271 40c078c o run: one experiment as one command, one run at a time
 28 - 9fb9734 634d1df o review: honour the ABI, refuse modes the EDID cannot describe, stop safely
 29 - f665164 daa052e o docs: experiments, the golden image, and what run 20261128-042946 showed
 30 - d141367 4a4fa34 o dyldsym: do not symbolize a task with the previous task's image and slide
 31 - 5c1bd82 e12f9da o xnu, loader: an orderly shutdown the host can ask for
 32 - 28a989c c5dbbaf o docs: why a bare IOFramebuffer cannot present, and how a run now ends
 33 - c7b46fa 68e4f40 o tools: make the debugging scripts executable
 34 - 6871748 8cb19e7 o kc: EndpointSecurity, for endpointsecurityd
 35 - 95ec80c 9f7475e o hosted: let cryptexd stat the hidden Preboot directory
 36 - 1d0d7e8 c6d376a o kexts: a virtual PCI device for the framebuffer (experiment, beringia_pci=1)
 37 - 1d9ecbb cd5b098 o kexts: an IOPCIBridge provider for the virtual PCI device (still an experiment)
 38 - 9eae153 8c814ae o docs: the four virtual-PCI runs and what each proved
 39 - f043cdb 62b7521 o kexts: the virtual PCI GPU is listed by GPUWrangler
 40 - 6042bcd ee45800 o kexts: an AGDC service, and IOPresentment gets its device map
 41 - 30576a3 64fef79 o review: display host, class-code, ABI 4 and the small confirmed bugs
 42 - d1dd305 b2eb4bb o docs: two review nits (a literal kernel path, the chattr example)
 43 - cf87574 747afa3 o kexts: keep the node framebuffer when beringia_pci is off
 44 - cb6b36c d4d6059 o stop.sh: keep both shutdown waits inside the watchdog timeout
 45 - acdb6a7 6a878a0 o kexts: a display-only accelerator under the virtual PCI GPU; beringia_accel=0 turns it off
 46 - 60d07c9 c23f48f o scripts/run: one experiment at a time; each run keeps its own console log
 47 - 144568d f8bba0d o tools: probes that run inside the hosted macOS, built and installed from Linux
 48 - 1ed07dd bd2282e o docs: the accelerator audit, and WindowServer composites app windows
 49 - 6a6f410 6be7bf4 o review nits: name the next step instead of a local plan; cite the cgprobe runs
 50 - 88d15f6 66d8f90 o input: a synthetic keyboard and pointer, fed from Linux through /dev/beringia-input
 51 - 7a3773d 35de0f2 o input: review fixes (move coalescing order, ENOSYS stop, experiment --do safety)
 52 - f560851 d5ab3a1 o tools/input/viewer.py: a live window onto the hosted macOS, with keyboard and pointer
 53 - 4ae63a5 a6bbf97 o gpu/cpu-metal: xnulinux's CPU Metal plugin, built for x86_64 macOS on Linux
 54 - 118706c 7809deb o kexts: BeringiaMetalAccelerator gives the hosted macOS a Metal device (beringia_metal=1)
 55 - f9ace55 b01b496 o gpu/cpu-metal: sign every link and set @rpath names at link time
 56 - 2468802 6d56013 o net: en0 for the hosted macOS through the Linux device beringia0
 57 - 1a6d6ba 2d020f6 o tools/disk: a test account with automatic login, hosted settings, and JIT for WindowServer
 58 - eeaa029 98644cf o input identity, net review fixes, and runs that leave memory to Windows
 59 - f38571a 4850956 o tools/disk: no sleep and no screen saver for the hosted desktop; probes in the user's sess
 60 - 35794c8 324be18 o docs: bring the plan, roadmap, usage, architecture and per-directory READMEs up to 2026-11
 61 - c07251e 3aedd18 o tools/macos: launch-app.sh, and the first real application windows (Terminal, TextEdit)
 62 - bdc9c22 0a1bc6d o docs: record the icon-generation and TextEdit-freeze bugs and their likely cryptex root ca
 63 - f0f26e0 8c2b82d o SMP: run XNU on N hosted CPUs (ncpus=, BERINGIA_NCPUS)
 64 - 6da5c09 e19801b o docs: SMP, the cryptex merge's effect on icons and wallpaper, and the memory carve-out
 65 - 2d22ea6 2ac1bbe . scripts/host: build the WSL kernel tree exactly as the running kernel
 66 - dd29a56 ed19045 . scripts/toolchain: fetch the reference sources, and require gawk
 67 - cf18a8a ff3a658 . scripts/run: runs that cannot collide, lose their evidence, or fill the disk
 68 - b4ab9dc c873705 . host, loader: XNU's RAM can come from Linux per run (ram=, experimental)
 69 - f1f94f7 a70032d . scripts/run: move Hyper-V's VMBus channels off the CPUs XNU will run on
 70 - cf75f09 06d911e . Google Chrome in the hosted macOS: fetch, install and open it
 71 - 09b2493 d018f9f . ci: shellcheck every shell script, including the POSIX ones that run in macOS
 72 - 0290233 8b16197 . docs: Google Chrome, a gap analysis, a fresh build host, the network on several CPUs, Wind
 73 - 6e52eb8 7c0bf07 . scripts/host: let only what the toolchain reports about itself differ in the kernel config
 74 - 430fa92 216e7ff . gpu/cpu-metal: xnulinux's Mesa patches, for the Dock's icons and applications that hang
 75 - 1b0ef84 7264aa7 . scripts/run: take the fail-fast settings off once XNU has halted; retry unloading the host
 76 - 8d9eed1 34ae13b . host, tools/viewer: a read-only mmap of /dev/beringia-fb and a native Wayland viewer
 77 - 5a76668 2839935 . tests/e2e: an end-to-end test of the desktop and Google Chrome
 78 - d5e8dd3 a50aadc . docs: the icons and hangs fixed, the halt that reset the VM, the host's internet path, the
 79 - 7da828a 3d700f3 . gpu/dxg: Mesa's dozen on WSL2's /dev/dxg, and metal2vulkan's tests on it
 80 - 06f2af1 c1a2e97 . docs/adr: 0008, a remote Metal device on dzn through a shared ring
 81 - 40e152c 83f8efc . docs: stage 0 of GPU acceleration in the plan, ROADMAP and READMEs
 82 - 69c182f f37218f . host, kexts/BeringiaInput, tools: the scroll wheel
 83 - d73ba3f bfc2f4e . tools/disk, scripts/run: ssh into macOS; the agents that spun on Bluetooth disabled; class
 84 - da33c81 c399552 . tests/e2e: the wheel, ssh and the Bluetooth lookups
 85 - a3c00cf 2207946 . gpu/dxg, tools/macos: Metal from inside macOS on the host's GPU (ADR 0008 stage 0, the mac
 86 - 897b0c5 5746d74 . docs: remote Metal from macOS, the wheel, ssh and the Bluetooth fix
 87 - 391e1cd 0ee4198 . host, loader: a halt that hands every interrupt back to Linux; a stuck CPU recalled with a
 88 - adb3add d71e781 . kexts/BeringiaFramebuffer, tools/perf: measuring the display; a 60 Hz VBL
 89 - 4dac2cc 6d37905 . tests/e2e: no check of Linux's own internet access; the wheel lands back on the page's top
 90 - 7392d19 65be992 . docs: the halt fix, the display's numbers, the next steps
 91 - 55eb2e4 54e6013 . host, loader: one pair of modules per hosted instance
 92 - c3c58d0 d84718f . scripts, tools: a run per instance, a snapshot disk per run
 93 - a1eb57b de2d18c . tests/e2e: two instances at once
 94 - 00c1c64 86ddff5 . docs: ADR 0009, two hosted instances
 95 - 30e3a98 51d9a9b . xnu/include, docs: the stage 1 interface of the remote Metal device and the console channe
 96 - 135a77f fb4bd95 . host, kexts, tools/beringia: the console channel, beringia exec and console
 97 - 337ba0b be0bbd8 . xnu, host, kexts, gpu/dxg: device events (ABI 5) and the remote Metal device's macOS side
 98 - d099762 1346fdf . host, gpu/remote: /dev/beringia-gpu, calls 39-41 and beringia-gpud
 99 - 181c88a 8ce1932 . tools/net, tools/disk, kexts/BeringiaSMB, tests/e2e: Windows folders, Safari, keys-only ss
100 - 4f3417f 94553fb . xnu, kexts/BeringiaFramebuffer, tools: a write-back framebuffer, the VBL grid, icon caches
101 - 9b95ed7 8e66172 . docs: op-table mismatch blocks remote readback; AP threads prepared at load
102 + eccdf1a ------- . gpu: remote readback works, desktop reaches the fb; AP threads pre-created
```

</details>

## 3. Step 2：work-144hz rebase 到 main（D3，按 R18 进行）

1. `git tag archive/work-144hz-pre-rebase-20261207 work-144hz`（`bf95cfc`）。
2. `git -C /home/solar/wt/gpu12 worktree add -b tmp/rebase-144hz /home/solar/wt/tmp-rebase-144hz work-144hz`，复制
   gpu-main 的 `local.env` 进去，在那里 `git rebase main`；回归也在那里跑（§3.3）。
3. 在 `/home/solar/wt/gpu-main`：`git rev-parse HEAD` 仍等于 tag（`bf95cfc`），于是 `git reset --keep 2e66ceb`。
   之前之后 `git status --short` 都只有那三项别人的改动（`M tools/debug/boot-window-diag.sh`、`?? tools/perf/link-fps`、
   `?? tools/perf/vk-probe`），`tools/debug/boot-window-diag.sh` 的 md5 前后相同。
4. `git worktree remove /home/solar/wt/tmp-rebase-144hz`，`git branch -D tmp/rebase-144hz`。

rebase 之前，work-144hz 的 157 个提交不在任何 remote-tracking ref 里（对每个提交 `git for-each-ref --contains <c>
refs/remotes` 均无输出），所以这次 rebase 没有改写已推送的历史；范围内没有 merge 提交
（`git rev-list --merges main..work-144hz` = 0）。

### 3.1 冲突与解决

rebase 只停了一次，在 1/157 `dca5d8f`，两个文件冲突（冲突现场：`EV/rebase-conflict-dca5d8f.diff`）。

| 文件 | 提交 | 冲突 | 解决（保留了什么） |
|---|---|---|---|
| `gpu/dxg/scripts/ws-metal-trial.sh` | `dca5d8f` | `c8882aa` 与 `dca5d8f` 加了同样的两行（`BERINGIA_TRIAL_READ_WHOLE` 的 A/B，`org.beringia.readwhole` 探针），git 合成一份；冲突块里 main 一侧为空，`dca5d8f` 一侧是 `BERINGIA_TRIAL_PROXY` 的 netprobe 块（`if [ -n "$proxy" ] … fi`） | 两行 READ_WHOLE 保留一次（两边逐字相同），其后接 proxy 块。结果与 `dca5d8f:gpu/dxg/scripts/ws-metal-trial.sh` 逐字节相同；`c8882aa` 加的行全部在结果里 |
| `docs/research/2026-12-04-high-refresh.md` | `dca5d8f` | 两边都在原文件末尾（`55d1406` 版的第 152 行）之后追加。`c8882aa` 追加的内容 `dca5d8f` 里也有（自动合并），只有最后一段的末三行不同：main 写 “This run is intentionally left live for the user. …”，`dca5d8f` 写 “This run was initially left live for the user, then stopped and harvested for the network investigation below. …”，其后是 `dca5d8f` 新增的 “P0: guest Chrome has no network” 等各节 | 用 `dca5d8f` 的措辞：同一段的同样陈述（run `20261204-181141` 消除了交替花屏、不声称新的 FPS），加上后来的事实（该 run 后来被停下并收集）；保留它新增的各节。结果与 `dca5d8f:docs/research/2026-12-04-high-refresh.md` 逐字节相同；`c8882aa` 加的行里只有这三行不在结果中 |

其余 156 个提交没有冲突。`git range-diff main archive/work-144hz-pre-rebase-20261207 2e66ceb`
（`EV/range-diff-pre-vs-post-rebase.txt`）：156 个 `=`，1 个 `!`（`1: dca5d8f ! 1: d80fe60`）。`d80fe60` 的补丁正好是
`dca5d8f` 去掉 `c8882aa` 已带来的部分：不再改 6 个文件（`gpu/dxg/src/xr_ring.c`、`gpu/dxg/test/ring/fake_iokit.h`、
`gpu/dxg/test/ring/ring_test.c`、`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.h`、
`kexts/BeringiaFramebuffer/BeringiaMetalAccelerator.h`、`tools/macos/read-whole.sh`，每个的 `c8882aa:<f>` 与
`dca5d8f:<f>` blob 相同），43 → 37 个文件；共同的 5 个文件 numstat 恰好减去 `c8882aa` 的 numstat：

| 文件 | `dca5d8f` | `d80fe60` | `c8882aa` |
|---|---|---|---|
| `docs/current-issues.md` | 98/8 | 93/8 | 5/0 |
| `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm` | 82/28 | 54/20 | 28/8 |
| `gpu/dxg/scripts/ws-metal-trial.sh` | 30/3 | 28/3 | 2/0 |
| `gpu/remote/gpud.c` | 349/19 | 342/15 | 7/4 |
| `docs/research/2026-12-04-high-refresh.md` | 797/4 | 498/6 | 302/1（差的 3 行就是上表那段） |

### 3.2 终态验证

```
$ git diff --stat archive/work-144hz-pre-rebase-20261207 2e66ceb
（无输出）
$ git rev-parse archive/work-144hz-pre-rebase-20261207^{tree} 2e66ceb^{tree}
c1790cb12382446f05e91c9157fb3757f16d1705
c1790cb12382446f05e91c9157fb3757f16d1705
$ git diff --stat dca5d8f d80fe60
（无输出）
```

这个 diff 是空的，没有可解释的文件：`dca5d8f`（基于 `55d1406`）已经包含 `c8882aa` 的全部改动
（`docs/research/2026-12-04-high-refresh.md` 末段 3 行由 `dca5d8f` 的改写取代，见 §3.1），`55d1406 + dca5d8f`
与 `c8882aa + d80fe60` 是同一棵树；两处冲突的解决结果就是 `dca5d8f` 的文件版本，也不增加内容。逐对比较 157 个
原提交与新提交的树，157 对全部相同。变的只是历史：`c8882aa` 现在是 work-144hz 的祖先（merge-base = `c8882aa`，
`git rev-list --count work-144hz..main` = 0，`git cherry -v work-144hz main` 无输出）。所以 gpu-main 的
`git reset --keep` 没有改写任何文件。

新旧 sha 对照：`EV/rebase-sha-map.txt`（每行“旧 新”；第一行 `dca5d8f d80fe60`，最后一行 `bf95cfc 2e66ceb`）。157 个
提交的作者、作者时间、主题都不变（两段 `git log --format='%an %ae %ad %s'` 的 diff 无输出）；提交者时间变为
2026-12-07 01:11:34 +0900。

### 3.3 回归

| 测试 | 树 | 结果 | 日志 |
|---|---|---|---|
| `python3 -m unittest discover -s tests/tools -p 'test_*.py'`（worktree 根目录） | `bf95cfc`（rebase 前） | rc=0，Ran 91 tests，OK | `EV/unittest-pre-rebase-bf95cfc.log` |
| 同上 | `2e66ceb` | rc=0，Ran 91 tests，OK | `EV/unittest-post-rebase-2e66ceb.log` |
| `make -s -C host KDIR="$LINUX_KDIR"`（solar，先 source `scripts/lib/env.sh`） | `2e66ceb` | rc=0；输出含 objtool 警告（`unreachable instruction`、`relocation to !ENDBR`） | `EV/host-build-2e66ceb.log` |
| `runq.sh submit --name t4-selftest --cwd /home/solar/wt/tmp-rebase-144hz -- env BERINGIA_NO_BUILD=1 scripts/run/selftest.sh 10 2 50` | `2e66ceb` | job `20261207-011306-t4-selftest-378325`：rc=0，`selftest: PASSED`，`insmod rc=0, kernel warnings: 0`，2 个 CPU 10 s 共 925063 次循环，安全网捕获 0 | `/home/solar/beringia-work/runq/logs/20261207-011306-t4-selftest-378325.log`（副本 `EV/selftest-2e66ceb-runq.log`） |

selftest 在新尖端通过，没有在 `bf95cfc` 上重跑（两者的树相同）。

## 4. Step 3：按 D2 移植

没有提交标为“移植”，所以没有 cherry-pick，也就没有逐个 pick 后的回归。

## 5. Step 4：tag

```
$ git tag archive/work-144hz-pre-rebase-20261207 work-144hz   # bf95cfc，R18，rebase 之前
$ git tag archive/work-gpu12-20261204 work-gpu12              # eccdf1a
```

两个都是本地轻量 tag，未推送。`backup/work-144hz` 没有推送：按 D3，这一步需要用户明确同意。

## 6. 对将来推送的含义（只依据本地 ref，未联系任何远端做 fetch）

- **origin（`/home/solar/beringia-tidy2`）**：main 不是 `origin/main` 的后代（merge-base `9f02b87`；`origin/main..main`
  136，`main..origin/main` 64）。`git push origin main` 会因非快进被拒；强推会用 main 上的等价提交（§2.4 第 1–64 行的
  main 列）替换 origin 的 64 个提交，内容不丢，sha 全变。`origin/work-gpu12` = `eccdf1a`。
- **github**：本地的 `github/main` = `c8882aa` = main，它的 reflog 最后一条是 2026-12-04 18:47:03 +0900 的
  “update by push”。按本地记录，main 等于 `github/main`（也就是它的后代，推 main 没有可发送的提交）；github 此后是否
  移动未核实。`github/work-gpu12` = `eccdf1a`：work-gpu12 已推送，因此只冻结加 tag，不改写。
- **work-144hz**：没有任何远端有它的提交。rebase 后它是 `c8882aa`（= main = 本地记录的 `github/main`）的后代：将来
  经用户同意推 `backup/work-144hz` 是新建分支，不需要强推；三份问题计划完成后合进 main，只要 main 未动就可以快进。
- **仍在旧历史上的本地分支**：`git for-each-ref --contains dca5d8f refs/heads` 列出 `rescue/gpu-main-20261206/wip`
  （rescue 分支，不动）和临时分支。要把这样的分支接到新历史上，用 `EV/rebase-sha-map.txt` 找到新 sha，
  `git rebase --onto <新 sha> <旧 sha> <分支>`（例如 `--onto 2e66ceb bf95cfc`）；每对新旧提交的树相同，重放面对的是
  同样的内容。

## 7. 证据文件（`EV/` = `/home/solar/beringia-work/evidence/consolidation-20261206/task4/`）

- cherry：`cherry-main-work-gpu12.txt`、`cherry-main-origin-main.txt`、`cherry-main-work-144hz.txt`、
  `cherry-work-144hz-main.txt`
- patch-id：`pid-wgpu12.txt`、`pid-origin.txt`、`pid-main-side-vs-wgpu12.txt`、`pid-main-side-vs-origin.txt`、
  `map-work-gpu12-to-main.txt`、`map-origin-main-to-main.txt`
- eccdf1a：`eccdf1a.diff`、`range-diff-eccdf1a-249c19d.txt`
- rebase：`rebase-step1.log`、`rebase-step2.log`、`rebase-conflict-dca5d8f.diff`、`dca5d8f-high-refresh.diff`、
  `c8882aa-high-refresh.diff`、`high-refresh-main-vs-dca5d8f.diff`、`range-diff-pre-vs-post-rebase.txt`、
  `rebase-sha-map.txt`、`rebased-commits.txt`、`diff-stat-pre-vs-post.txt`（空）
- gpu-main：`gpu-main-status-before-reset.txt`、`gpu-main-status-after-reset.txt`、`foreign-md5-before.txt`
- 回归：`unittest-pre-rebase-bf95cfc.log`、`unittest-post-rebase-2e66ceb.log`、`host-build-2e66ceb.log`、
  `selftest-2e66ceb-runq.log`
