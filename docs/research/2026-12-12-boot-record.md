<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 开机的完整性能记录：方法、一次开机里 CPU 的去向、第一个根因（2026-12-12）

状态：记录方法和工具已入库（`tools/perf/boot-record.sh`、`ktsum.py`、`spinsum.py`）。第一个根因已定位并在镜像构建里根治（`tools/disk/cache-shadows.py`、`tools/disk/build-container.sh`）：系统卷上多出的一份 `/usr/lib/libSystem.B.dylib` 让 dyld 弃用所有预构建 loader，每次进程启动多花约 17 ms CPU。黄金镜像已按此重建并替换（2026-12-12 07:26，第 5.1 节）：同一台机器上，到“桌面可用”的时间从平均 31.2 s 降到 21.7 s，登录后满载结束的时刻从 g 79 s 提前到 g 40 s。登录后的两个超时也已查明（第 9 节）。 第 8 节是按证据排的其余调优项，每一项都写明哪些是量到的、哪些未核实。

本记录接着 `docs/research/2026-12-09-boot-speed.md`（world switch 的成本和修复）：那里第 9 节的“各阶段归因”由本记录开始做。

## 1. 结论

- 开机是 CPU 受限的，不是磁盘受限的。4 个托管 CPU 从 g 10 s 左右起基本满载，登录之后有 40–50 s 四个 CPU 的空闲都是 0%（第 3 节）；磁盘请求的中位延迟 0.29 ms，p90 1.8 ms。
- 开机的前 35 s 里启动了 798 个程序（其中 345 个是 launchd 的服务启动器 `xpcproxy`），每次启动花 25–50 ms CPU。用户态采样的 33.1% 落在 dyld 里（第 3.3 节）。
- 根因（第 4 节）：系统卷上有一份 `/usr/lib/libSystem.B.dylib`。它是移植早期从恢复系统的根里拷进系统树的，当时树里还没有共享缓存。对 dyld 来说，磁盘上的同名文件就是对缓存里那个库的替换；每个程序都依赖 libSystem，所以每个程序的预构建 loader 都作废，每次启动都要现场给约 1100 个库建 loader、查符号。
- 把这个文件拿掉后，`/bin/sleep` 的一次启动从 26 ms CPU 降到 8–9.5 ms，`xpcproxy` 从 38 ms 降到 17.6 ms，dyld 在用户态采样里的份额从 33.1% 降到 15.5%（剩下的约三分之一是跟踪自己的开销，第 7 节）。
- 整机效果（第 6 节）：自动登录和 LoginComplete 的时刻没有可测的变化（平均 23.4 对 24.1 s、30.4 对 31.2 s，而同一配置各次之间就差 ±5 s）；登录后的满载提前约 13 s 结束（g 66 s 对 79 s），到那时为止少用约 19% 的 CPU 时间（236 对 294 CPU·s）。里程碑不动的原因在第 9 节：登录后的两个等待是超时，不随 CPU 的忙闲变。
- 记录本身有代价（第 7 节）：开着内核跟踪时 CPU 更早满载；开机进度监视器原来每秒启动约 5 个进程来轮询，登录等待期间占掉约五分之一个 CPU，已改成不启动进程（`8c2600b`）。

## 2. 记录方法

一条命令（以 root）：

```
sudo tools/perf/boot-record.sh [ktrace|stacks|light] [OUT_DIR]
```

它启动客户入口 `scripts/run/desktop.sh`，从三处同时记录，结束后把摘要写进 `OUT_DIR/summary.txt`（默认 `$BERINGIA_WORK/boot-records/<时间>-<模式>/`）。客户入口的启动参数不变；跟踪用的参数只加在这一次测量开机上。

| 层 | 记录什么 | 怎么记 |
|---|---|---|
| Linux 一侧 | 每个 Linux CPU 的 `/proc/stat`、最忙的进程，每秒一次 | 三种模式都有 |
| loader | 每个托管 CPU 每 5 s 的空闲份额、各类 host call 的次数和处理时间 | `beringia_xnu.ko` 的 `stats_secs=5 stats_timing=1`（`loader/cpustats.c:32`、`loader/cpustats.c:46`），三种模式都有 |
| macOS 里（`light`） | `top`、`vm_stat`、`iostat`，每秒一次 | 控制台通道接通后以 root 执行（`beringia exec -u root`）；扰动最小 |
| macOS 里（`stacks`） | 全系统 `spindump`（40 s，每 50 ms 一次）、`fs_usage` 的磁盘 I/O、每 10 s 一次 `ps` | 同上；通道在 launchd 启动它的守护进程之后才通（g 12–20 s），更早的看不到 |
| XNU 自己（`ktrace`） | 从内核的第一秒起：调度事件、进程和线程的创建与 exec、dyld 事件、磁盘请求，以及每个 CPU 每毫秒一次的内核栈和用户栈 | 启动参数 `trace=8000000 trace_typefilter=C0x25,S0x0140,C0x1f,S0x0401,S0x0302 kperf=0xf@1000000` |

`ktrace` 模式的依据（XNU 源码，`/home/solar/w/xnu-recover`）：

- `bsd/kern/kdebug_common.c:47-68`：启动参数 `trace=N`（事件数）、`trace_typefilter=`、`trace_wrap`；`bsd/kern/kdebug.c:3374-3436` `kdebug_trace_start`：不给 `trace_wrap` 时缓冲区不回绕，写满即停，所以留下的是开机最早的一段。800 万条事件在这里是前 35–37 s。
- `osfmk/kperf/kperf.c:77-200`：启动参数 `kperf=<采样内容>@<周期 ns>`；采样内容的位在 `osfmk/kperf/action.h:43-57`（`0xf` 是线程信息、线程快照、内核栈、用户栈）。
- 调度切换事件 `MACH_SCHED`/`MACH_STACK_HANDOFF` 的参数（新旧线程）在 `osfmk/kern/sched_prim.c:3000,3071`。

桌面出现之后，在 macOS 里以 root 执行 `ktrace dump -E` 把缓冲区写成文件（约 500 MB），再用 `spindump -i` 读它（符号在 macOS 里才解得出），两个文件用 `tools/debug/run-files.sh` 取出。然后在 Linux 上：

- `tools/perf/ktsum.py TRACE [--marks 名字=秒,...]` 直接读跟踪文件：逐秒的 CPU 忙碌份额、exec 数、磁盘读写量，按进程名的 CPU 时间，各阶段之间的汇总，磁盘请求的延迟分布。
- `tools/perf/spinsum.py REPORT [--kernel 未剥离的内核] [--proc 进程名]` 读 spindump 的报告：采样按进程、按内核函数、按进入内核的路径、按用户态二进制和函数归类。一个采样算在它到达的最深一帧上。

Apple 工具的输出（跟踪文件、spindump 报告、`top` 输出）不进仓库，留在证据目录里；文档里只有我们自己算出的数字。

## 3. 基线：一次开机里 CPU 的去向

机器：i5-13600KF，WSL2，4 个托管 CPU，main `5924000`，预热过的黄金镜像。时钟 g 是 guest 的 `mach_absolute_time`（秒）。

证据：`/home/solar/beringia-work/evidence/boot-record-20261212-044810/`（`light`，run `20261212-044831`）和 `/home/solar/beringia-work/evidence/boot-record-20261212-045647/`（`ktrace`，run `20261212-045928`；`stacks`，run `20261212-045649`）。

### 3.1 各阶段（跟踪，run `20261212-045928`）

跟踪覆盖 g 0–35.19 s，7,995,790 条事件；4 个 CPU 合计忙 114.7 s、闲 26.1 s。

| 阶段 | 时长 (s) | CPU 忙碌 | exec 数 | 读盘 (MB) | 最忙的进程（CPU ms） |
|---|---|---|---|---|---|
| 内核启动 → launchd | 3.57 | 25%（只有一个 CPU 在跑） | 0 | — | kernel_task |
| launchd → WindowServer | 4.47 | 51% | 150 | 554 | launchd、xpcproxy |
| WindowServer → 登录 | 15.07 | 88.8% | 358 | 965 | xpcproxy 5,300、WindowServer 2,400、opendirectoryd 2,100、analyticsd 1,800、launchd 1,700 |
| 登录 → Dock | 0.62 | 100% | — | — | |
| Dock → LoginComplete | 4.79 | 100% | — | — | |

按进程名的 CPU 时间（整个跟踪）：xpcproxy 13.3 s（11.6%，345 次 exec）、kernel_task 6.4 s、launchd 4.2 s、WindowServer 3.9 s、opendirectoryd 2.9 s、secinitd 2.2 s、Finder 2.1 s、ControlCenter 2.1 s。一共 798 次 exec、2,950 个线程、323 个不同的程序名。

### 3.2 登录之后（`light`，run `20261212-044831`）

- loader 的 5 s 统计：g 20 s 到 65 s，四个托管 CPU 的空闲都是 0.0%。
- macOS 的 `top`（从 g 12 s 起）：用户态 40%–54%，内核态 46%–60%。到 g 55 s 左右累计 CPU：kernel_task 13.1 s、softwareupdated 10.2 s、secinitd 9.1 s、ReportCrash 8.7 s、localspeechrecognition 8.7 s、launchd 8.65 s、imagent 6.3 s、Spotlight 6.0 s、WindowServer 5.8 s。
- 饱和期间四个 CPU 合计每秒的 host call：定时器 7,000–10,500，IPI 5,000–9,800，中断 9,400–15,600；loader 处理一次的平均时间：定时器 5.8 us，IPI 1.9–3.0 us，中断 8.5–12.3 us。
- Linux 一侧只有 `beringia-gpud` 用了一个 CPU 的约 20%。

### 3.3 采样落在哪里（跟踪，run `20261212-045928`）

144,127 个采样（每个 CPU 每毫秒一次，只在 CPU 上有线程运行时）：内核态 35.4%，用户态 64.6%。

用户态按二进制：dyld 33.1%（`MachOFile::trieWalk`、`forEachLoadCommand`、`JustInTimeLoader` 的各函数），libsystem_kernel 18.8%（系统调用桩），libobjc 10.2%（`readClass`、`map_images_nolock`），CoreFoundation 4.9%，libsystem_malloc 4.6%，libsandbox 4.6%。

进入内核的路径（占内核态采样）：缺页 `user_trap > vm_fault` 约 24%，`mach_msg` 发送 8.6%，`stat64` 6.4%，`read`/`pread` 3.9%，`open` 1.7%。

内核态按函数：`ml_set_interrupts_enabled` 20.7%（见第 7 节，可能是采样偏移），`bzero` 5.8%，`user_trap` 4.2%，`hndl_unix_scall64` 3.8%，`bcopy` 3.4%，`pmap_flush_tlbs` 2.4%，`cache_lookup_path` 2.2%，`ccsha256_ltc_compress` 1.2%。

逐个程序：`/bin/sleep`（当时的进度监视器在轮询里启动它，31 次）每次 exec 33 个采样，用户态的 95.5% 在 dyld 里，内核态的 36% 在 `stat64`；`xpcproxy` 每次 54 个采样，用户态的 78% 在 dyld 里。

### 3.4 磁盘

- 跟踪里 43,363 个请求，读 1,844 MB；延迟平均 1.20 ms，p50 0.29，p90 1.80，p99 17.9，最大 255 ms。只有 g 3.5–8 s 是 CPU 有空闲而读盘很重的阶段。
- `fs_usage`（`stacks`，run `20261212-045649`，g 12 s 起的 40 s）：36,963 个请求；缺页读入 1,215 MB，其中 955 MB 来自共享缓存的 7 个文件；普通读 275 MB；写约 120 MB。
- `light` 那次的 `iostat` 报告到 g 55 s 累计写了约 800 MB，`fs_usage` 的 40 s 里只看到约 120 MB：这个差别未核实。

## 4. 根因：系统卷上的 `libSystem.B.dylib` 让 dyld 弃用预构建 loader

macOS 26 的系统库都在 dyld 共享缓存里（`/System/Library/dyld/dyld_shared_cache_x86_64h*`），不在磁盘上。缓存还带着每个系统程序的预构建 loader：加载哪些库、按什么顺序、每个符号绑定到哪里；有了它，dyld 启动一个程序几乎不用做事。

证据链：

1. dyld 自己的话（run `20261212-051232`，`DYLD_PRINT_LOADERS=1 /bin/sleep 0`，证据 `/home/solar/beringia-work/evidence/boot-record-dyld-20261212-051229/probe.log`）：先是 “PrebuiltLoader … found for /bin/sleep in the dyld cache”，接着 “found '/usr/lib/libSystem.B.dylib' which invalidates PrebuiltLoader for '/usr/lib/libSystem.B.dylib'”、“not used because a file was found that overrides it”、“PrebuiltLoader … not used because Loader for /bin/sleep is invalid”，然后对每个库 “using JustInTimeLoader”。`DYLD_PRINT_SEARCHING=1` 对这个路径的说法是 “found: dylib-from-disk-to-override-cache”。
2. 这个文件的来历：`$BERINGIA_ASSETS/runtime/manifest.json` 记着移植时拼出的 Intel 运行时，其中 `usr/lib/libSystem.B.dylib` 的来源写的是恢复系统的根（`build/recovery/root/usr/lib/libSystem.B.dylib`；恢复系统的库在磁盘上），并记着它的 UUID 与缓存里那份相同。它被放进系统树 `final-root/usr/lib/`（那里唯一一个时间是 11 月 27 日 04:35 的文件，其余都是 01:39–01:40），随后经 `system.cryptex.img` 和 `tools/disk/build-container.sh` 进了黄金镜像。`docs/research/m5-userspace-bringup.md` 当时把它和共享缓存一起列为“缺少、需要取得”：有了缓存之后它就多余了，而且有害。仓库里没有任何脚本写这个文件。
3. 共享缓存的镜像表（`tools/disk/cache-shadows.py` 读它）有 3,512 个库，都不记录 inode 和修改时间，也就是缓存不期望它们在磁盘上。黄金镜像的系统卷上，站在这些路径上的文件只有 5 个：Apple 自己在 OTA 里就放在磁盘上的 4 个（`/usr/lib/dyld`、`libsystem_kernel`、`libsystem_platform`、`libsystem_pthread`），和这一份 `libSystem.B.dylib`。
4. 在运行中的系统里把它挪开再量（run `20261212-051851`，证据 `/home/solar/beringia-work/evidence/boot-record-dyld-aside-20261212-051849/probe.log`）：dyld 改说 “using PrebuiltLoader” ；数字见下表；把文件放回去，数字回到原样。

| | 文件在 | 文件挪开 |
|---|---|---|
| 20 次 `/bin/sleep 0` | 用户态 0.35 s + 内核态 0.17 s，墙上 0.58–0.83 s | 0.05–0.06 s + 0.11–0.13 s，墙上 0.21–0.24 s |
| 每次启动的 CPU | 26 ms | 8–9.5 ms |
| 5 次 `sw_vers` | 0.13 s + 0.10 s | 0.03 s + 0.06 s |

Apple 自带的那三个 `libsystem_*` 文件不算替换：文件挪开之后，在它们仍在磁盘上的情况下 dyld 对所有库都用了预构建 loader（同一次 run）。dyld 源码不在本机，它按什么规则区分这三个文件未核实；这里只依据观察。

`docs/current-issues.md` 里 hcbench 量到的 “posix_spawn 一个 true(1) 在托管的 macOS 里 18.2–18.4 ms，在 Linux 上 236–247 us” 的大部分就是这件事；拿掉文件后剩下的 8–9.5 ms 里内核态占 5.5–6.5 ms，这一部分还没有归因（第 8 节）。

## 5. 根治

- 新工具 `tools/disk/cache-shadows.py ROOT`：读系统树里共享缓存的镜像表，列出站在缓存库路径上的文件（符号链接只在它通向树里的一个文件时才算；Apple 的框架链接通向不存在的文件，不算）。有则退出码 1。Apple 自带的 4 个文件只在 `--all` 时列出。
- `tools/disk/build-container.sh`：源镜像里这样的文件不复制进系统卷；系统卷写完、做完移植期的覆盖之后再查一遍，还有就拒绝这个镜像。这样这个问题不会随着以后往系统树里加东西而回来。
- 测试：`tests/tools/test_cache_shadows.py`（合成的缓存头和目录树）、`tests/tools/test_build_container.py`（排除在复制之前，检查在复制之后、卸载之前）。
- 黄金镜像已重建并替换（任务 `golden-rebuild-362645`、`golden-rewarm-477088`）：`build-container.sh` 的日志里有 “not copied, the shared cache has them: /usr/lib/libSystem.B.dylib”；新镜像 `cold_sha256=a6759980…`，`warm_runs=20261212-071518 20261212-072155 20261212-072411`。新镜像上每次开机，dyld 的日志都有 “using PrebuiltLoader … for /bin/sleep” 和 “… for /usr/lib/libSystem.B.dylib”，20 次 `/bin/sleep 0` 用 0.03 s 用户态加 0.07–0.15 s 内核态。

### 5.1 重建后的黄金镜像：前后对比

三组都是 `light` 模式、4 个托管 CPU、同样的启动参数。“旧镜像”是第 6 节“文件在”的 6 次。“只预热一次”是重建后按原来的办法预热一次的镜像（证据 `/home/solar/beringia-work/evidence/golden-rebuild-202612120610/`）。“预热到不动点”是现在的黄金镜像（第 9 节说明为什么要预热到不动点；证据 `/home/solar/beringia-work/evidence/golden-rewarm-202612120713/`）。

| | run | WindowServer (g, s) | 自动登录 (g, s) | 桌面可用 (g, s) | 满载结束 (g, s) | 到满载结束用掉的 CPU (CPU·s) |
|---|---|---|---|---|---|---|
| **旧镜像，平均** | 6 次（第 6 节） | 6.9–10.8（后 4 次） | **24.1** | **31.2** | **79** | **294** |
| 只预热一次 | `20261212-063336` | 7.85 | 22.51 | 27.62 | 70 | 251.4 |
| 只预热一次 | `20261212-063731` | 6.75 | 17.96 | 24.04 | 60 | 216.0 |
| 只预热一次 | `20261212-064027` | 7.84 | 21.04 | 25.56 | 55 | 192.0 |
| **只预热一次，平均** | 3 次 | | **20.5** | **25.7** | **62** | **220** |
| 预热到不动点 | `20261212-072642` | 5.49 | 16.80 | 22.04 | 35 | 118.8 |
| 预热到不动点 | `20261212-072920` | 5.93 | 17.05 | 22.21 | 45 | 156.7 |
| 预热到不动点 | `20261212-073156` | 5.17 | 16.14 | 20.87 | 35 | 119.6 |
| 预热到不动点 | `20261212-073430` | 5.82 | 17.12 | 21.80 | 45 | 158.5 |
| **预热到不动点，平均** | 4 次 | | **16.8** | **21.7** | **40** | **138** |

读法：

- 到“桌面可用”快了 9.5 s（31.2 → 21.7 s），登录后四个 CPU 满载的时间短了一半（满载结束从 g 79 s 到 g 40 s），到那时为止用掉的 CPU 时间不到原来的一半（294 → 138 CPU·s）。
- 两步各有贡献：拿掉文件（旧镜像 → 只预热一次）省 5.5 s 和 74 CPU·s；预热到不动点再省 4.0 s 和 82 CPU·s。后一步省下的是原来每次开机都要重做的首次工作（第 9 节）。
- 三组不是交替跑的，是先后各跑一组；开机之间的波动见第 7 节。新镜像 4 次的“桌面可用”在 20.9–22.2 s 之间，旧镜像 6 次在 26.7–40.1 s 之间，两组不重叠。
- WindowServer 在新镜像上早了约 2 s（5.2–5.9 s，旧镜像最快 6.9 s）。原因未核实。

## 6. 拿掉文件前后的整机对比

对比用的是预热镜像的一份副本，只从它的系统卷上删掉这一个文件（证据 `/home/solar/beringia-work/evidence/boot-record-ab-20261212-053428/`）。

跟踪（各一次；修复前 run `20261212-045928`，修复后 run `20261212-053431`）：

| | 文件在 | 文件拿掉 |
|---|---|---|
| 跟踪覆盖 | g 0–35.2 s | g 0–37.4 s |
| CPU 忙 / 闲 (s) | 114.7 / 26.1 | 109.2 / 40.6 |
| xpcproxy 的 CPU | 13.3 s（345 次，38 ms 一次） | 6.2 s（351 次，17.6 ms 一次） |
| 用户态采样里 dyld 的份额 | 33.1% | 15.5% |
| 内核态占全部采样 | 35.4% | 42.8% |
| 内核态里缺页路径的份额 | 约 24% | 约 38% |

修复后的跟踪里，`xpcproxy` 剩下的 dyld 时间约三分之一是跟踪自己引出的（dyld 在跟踪打开时给每个库发事件：`__kdebug_trace64`、`__kdebug_trace_string`、`kdebug_is_enabled`）。缺页清零（`bzero`）的采样从 2,946 个涨到 10,977 个：原因未核实（两次都只有一次跟踪）。

里程碑（`light` 模式；文件在 6 次、拿掉 5 次，后 8 次是交替跑的）：

| | run | 自动登录 (g, s) | LoginComplete (g, s) | 满载结束 (g, s) | 到满载结束用掉的 CPU (CPU·s) |
|---|---|---|---|---|---|
| 文件在 | `20261212-053040` | 27.58 | 34.22 | 90 | 331.7 |
| 文件在 | `20261212-054224` | 23.07 | 27.76 | 75 | 277.8 |
| 文件在 | `20261212-055059` | 29.54 | 40.10 | 85 | 313.4 |
| 文件在 | `20261212-055641` | 22.14 | 26.65 | 70 | 258.3 |
| 文件在 | `20261212-060203` | 20.03 | 27.49 | 75 | 282.3 |
| 文件在 | `20261212-060737` | 22.34 | 30.85 | 80 | 298.9 |
| **文件在，平均** | 6 次 | **24.1** | **31.2** | **79** | **294** |
| 文件拿掉 | `20261212-053935` | 20.58 | 25.77 | 65 | 236.4 |
| 文件拿掉 | `20261212-054709` | 29.14 | 35.96 | 80 | 280.6 |
| 文件拿掉 | `20261212-055357` | 20.47 | 25.46 | 60 | 218.6 |
| 文件拿掉 | `20261212-055922` | 19.60 | 28.32 | 55 | 197.8 |
| 文件拿掉 | `20261212-060441` | 27.30 | 36.44 | 70 | 249.1 |
| **文件拿掉，平均** | 5 次 | **23.4** | **30.4** | **66** | **236** |

“满载结束”取登录之后第一个 4 个 CPU 合计忙不到 90% 的 5 s 窗口的起点（loader 的统计，每 5 s 一行，所以分辨率是 5 s）；数字出自各次的 `timeline.json` 和 `loader-stats.txt`（证据 `/home/solar/beringia-work/evidence/boot-record-ab-20261212-052453/`、`…-053428/`、`…-054706/`）。

## 7. 测量本身的偏差

- 内核跟踪有代价。开着跟踪时托管 CPU 从 g 5 s 起就满载（不开时是 g 20 s 左右）；每秒 21–23 万条事件，其中调度事件约 10 万条。带跟踪的那次开机的里程碑不能当作不带跟踪时的数字。
- dyld 在跟踪打开时自己发事件，所以跟踪里看到的 dyld 时间偏高（第 6 节）。
- 采样偏移（假设，未核实）：`ml_set_interrupts_enabled` 占内核态采样的 17%–21%。kperf 的采样靠定时器；托管的 XNU 关中断期间定时器投递不进来，重新开中断时才投递，所以关中断期间花的时间会记在开中断的那个函数上。用户态里 `libsystem_kernel`（系统调用桩）的 19%–25% 很可能同理，是系统调用返回时才采到的内核时间。按这个读法，内核态的真实份额接近一半，和 `top` 看到的 46%–60% 相符。要核实需要对照托管补丁里投递定时器的位置。
- kperf 的采样从 g 3.3 s 左右才开始，内核初始化那一段没有栈。
- 进度监视器（`tools/beringia/phases.py`）原来在 macOS 里用 `pgrep`、`stat`、`sleep` 每 0.2 s 轮询一次；每次进程启动 30 ms，35 s 里花掉约 1.7 s CPU。现在用 zsh 自带的 `zstat` 和 `zselect`，只在没有内建办法的地方每 0.3 s 跑一次 `pgrep`（`8c2600b`；run `20261212-053040` 起的开机都用它）。
- 开机之间的波动大：同样的镜像、同样的代码，LoginComplete 在 g 27.8–34.2 s 之间（第 6 节的各次基线）。单次对比看不出 2–3 s 的差别。

## 8. 还剩什么（按证据排，都还没有修）

1. **登录后等壁纸。** 已查明，见第 9 节：首次工作那一半已根治，剩下的一半是下面第 2 项。
2. **登录之后 40–50 s 的满载。** 是上百个服务和小组件同时启动；最大的几个是 softwareupdated、secinitd、ReportCrash、localspeechrecognition、imagent、Spotlight（第 3.2 节）。ReportCrash 报告的很可能是控制中心的三个小组件扩展（`DisplayControls`、`ScreenshotControls`、`WindowManagerControlsExtension`）：它们在一部分开机里启动后 2 s 左右崩溃并被重启几次，Swift 的致命错误是 `WidgetKit/ControlAction.swift:69: Fatal error: Can't create CHSIntentReference from SetDarkModeEnabledIntent: nilError`（run `20261212-073156` 的 `macos-logs/DiagnosticReports/` 和统一日志；新镜像的 4 次验证开机都有，旧镜像的 run `20261212-031326`、`20261212-045928` 等也有，另一些开机一个都没有，例如 run `20261212-054224`）。为什么有时崩溃未核实；见 `docs/current-issues.md`。哪些服务在托管环境里可以不启动，是产品取舍，需要用户决定。
3. **缺页。** 缺页路径占内核态采样的 24%–38%，其中清零页面是最大的一项。hcbench 里一次缺页的成本见 `docs/current-issues.md` 的性能一节；为什么贵、是不是每次都经过一次 world switch，未核实。
4. **进程启动剩下的内核部分。** 拿掉文件后 `/bin/sleep` 一次启动还有 5.5–6.5 ms 内核态（Linux 上整个 posix_spawn 是 0.24 ms）。跟踪里 `posix_spawn > exec_activate_image` 占内核态采样的 1.7%–2.1%，其余散在缺页和 `mach_msg` 里。未归因。
5. **内核初始化的 3.5 s。** 只有一个 CPU 在跑，忙 25%。跟踪里的启动阶段字符串显示 “sysctl” 到 “PE_init_iokit” 之间有 1.4 s，“zalloc” 0.5 s（带跟踪的那次还有分配跟踪缓冲区的 0.8 s，是测量造成的）。没有栈，未归因。
6. **launchd 到 WindowServer 的 4–5 s。** 已查明不是在等外部的东西，见第 10 节；其中 `fsck` 的 0.6 s 为什么读 55 MB 未核实。
7. **调试用的启动参数。** `docs/research/2026-12-09-boot-speed.md` 第 8 节量到去掉它们快约 3 s；客户入口保留它们是用户的决定（“保持现状”）。
8. **跨 CPU 的路径**（IPI、TLB shootdown：`pmap_flush_tlbs` 占内核态采样的 2.4%–2.9%）和直接 IPI、半虚拟化锁：`docs/research/2026-12-09-boot-speed.md` 第 9 节，未做。

## 9. 登录后的两个超时：都在等壁纸的第一帧

### 9.1 现象

`loginwindow` 在登录后有两处固定的等待，日志里各有一行（时间是 “login state: FinderEtcLaunched” 之后的秒数）：

- +5.02 s：`-[ApplicationManager checkDesktopReadyRegistrationStatus:] | _desktopReadyIsRegistered == NO so we give up and continue the login anyway`。里程碑 “桌面可用”（LoginComplete）就在这一行之后，所以它固定比 FinderEtcLaunched 晚 5 s。
- +14.8 s：`-[LoginTransition _dockDesktopReadyAndTALTimeout:] | transition timed out, starting transition`。登录画面到桌面的过渡在这时才开始。

两处等的是同一件事：Dock 发出 `com.apple.desktop.ready`。Dock 在壁纸的第一帧到手之后才发（日志：壁纸扩展的 `END - Dequeue message: 'acquire'` 和 Dock 的 “Posting com.apple.desktop.ready” 在同一个 10 ms 里）。

在只预热一次的镜像上，Dock 发出它是在 +41.6 s 到 +54.5 s（run `20261212-064027`、`20261212-063731`），两个超时都早就过了。

### 9.2 原因一：黄金镜像只预热了一次，每次开机都在重做“第二次开机”的首次工作（已根治）

壁纸扩展（`WallpaperAerialsExtension`）把视频的第一帧缓存成位图，缓存的键里有视频文件的修改时间。预热镜像的那一次开机用的是系统自带的 `Tahoe Day.mov`，缓存的是它的帧；同一次开机里扩展在后台下载了完整的视频（日志 “Attempting to download full length default aerial in the background”）。于是从黄金镜像起的每一次开机都是“第二次开机”：换成下载来的视频，缓存里没有它的帧，现场解码（缓存未命中到帧可用 5–15 s）；而每次 run 用的是黄金镜像的写时复制副本，写下的缓存随 run 丢掉，下一次照旧。

证据（任务 `wallpaper-wait-411171`，run `20261212-064319`，证据 `/home/solar/beringia-work/evidence/boot-record-wallpaper-20261212-064317/`）：开机时缓存目录里只有 `d867d11e…-41c85c4c29c42e6d.bmp`（自带视频的帧）；开机后多出 `8535d8b3…-41c86650d8bc789a.bmp`（下载视频的帧）。

修法（`077cd7e`）：`tools/disk/warm-golden.sh` 不再只开机一次，而是开到不动点：每次开机后由 `tools/disk/warm-converged.py` 读这次开机的统一日志，里面还有首次工作（建登录钥匙串、下载壁纸、壁纸帧缓存未命中）就再开一次，最多 `WARM_MAX_BOOTS` 次（默认 3）；到上限还没收敛就拒绝这个镜像。ADR 0013 的第 6 步记了这条。

这次重建实际用了三次开机（`warm-golden.log`）：第 1 次有首次登录、壁纸下载、壁纸帧未命中；第 2 次还有下载视频的帧未命中；第 3 次没有首次工作。之后的 4 次验证开机，`warm-converged.py` 都判定 “no first-time work”，壁纸帧都是缓存命中（“Reading … from image cache”）：

| run | 扩展的 'acquire' 开始 | 帧缓存 | Dock 发出 desktop.ready | 15 s 超时 |
|---|---|---|---|---|
| `20261212-072642` | +10.87 | 命中 | +12.15 | 没有触发 |
| `20261212-072920` | +12.56 | 命中 | +13.93 | 没有触发 |
| `20261212-073156` | +16.74 | 命中 | +17.78 | +14.81 触发 |
| `20261212-073430` | +18.68 | 命中 | 未见这一行（'acquire' 在 +19.10 结束） | +14.79 触发 |

Dock 的通知从 +42–55 s 提前到 +12–19 s。5 s 的那个等待 4 次都还是超时；15 s 的那个 4 次里有 2 次不再触发。

### 9.3 原因二：壁纸扩展的主线程在等 CPU（未修，与“登录后满载”是同一个问题）

缓存命中之后，扩展从启动（+2.8 到 +4.1 s）到开始处理 'acquire'（+10.9 到 +18.7 s）之间还有 7–15 s。它在这段时间里做的是读壁纸清单（“Loading fallback manifest” 到 “Did update manifest”）。

对登录后 45 s 做的 spindump（run `20261212-064319`，678 个样本，约 66 ms 一个；扩展被采到 557 个）：扩展的主线程不是后台优先级（基础优先级 31–37），557 个样本里有 299 个（约 20 s）的状态是“可运行但没有在 CPU 上”，这段时间它一共只用了 1.6 s CPU。栈上是普通的读文件（`CFBundleCopyLocalizedString → … → read`，253 个样本里 206 个是可运行状态）。另有约 2.5 s 在等 `secinitd`。

所以这一段不是壁纸路径自己的问题：登录后四个托管 CPU 全满（第 3 节），一个普通优先级的线程排不上。要让 `com.apple.desktop.ready` 稳定落在 5 s 之内，得解决登录后的满载（第 8 节第 2 项），壁纸路径里没有别的单点可修。

### 9.4 未核实

- `loginwindow` 在 +6.6 到 +8.0 s 有一行 “DeskTopReady notification received setting _desktopReadyIsRegistered to YES”。它是一次登记，不是 Dock 的那次通知；谁发的、为什么在 5 s 之后才到，未核实。如果它能早于 5 s，第一个等待就不会超时。
- 系统自带的 `Tahoe Day.mov` 在镜像里的修改时间是 2026-11-26（镜像提取的时间，不是苹果的）。缓存键含修改时间，所以它对缓存是否命中有影响；这是镜像对原生的又一处偏差，归镜像构建器处理（`docs/research/2026-12-12-image-audit.md` 第 1 节：时间不在清单里，第 1 阶段比）。

## 10. launchd 到 WindowServer 的 4 s：launchd 自己的串行任务和一次集中启动

依据是 launchd 自己的日志（run `20261212-054224` 的 `macos-logs/launchd/launchd.log`，时间取秒的小数）：

| 时刻 (s) | 事 |
|---|---|
| 13.650 | launchd 开始 |
| 13.664–16.073 | 开机任务，一个接一个：`fsck` 0.63 s、`mount-phase-1` 0.10、`keystore-init` 0.26、`init_featureflags` 0.32、`EndpointSecurity` 0.09、`tzinit` 0.12、`dirhelper` 0.35、`init-exclavekit` 0.10，其余每个不到 0.05 |
| 16.073–16.20 | “Early boot complete”，读入全部服务定义 |
| 16.238–16.39 | “exiting ondemand mode”：150 ms 内启动 68 个服务 |
| 16.7–17.7 | 这些服务陆续进入运行状态 |
| 17.821 | WindowServer 被第一次有人找它时才启动（“launching: ipc (mach)”），0.1 s 后运行；loginwindow 17.998 启动 |

所以这一段 CPU 只忙 25%–50% 的原因是：前 2.4 s 是 launchd 的串行任务，四个 CPU 里只有一个在跑；后 1.6 s 是 68 个进程同时启动，受 CPU 和读盘两头限制（带跟踪的那次，这两秒 CPU 忙 64%–94%，每秒读 130 MB）。没有哪一步在等超时。

还没弄清的：`fsck` 在带跟踪的那次读了 55 MB、起了 6 个 `fsck_apfs`，它的参数和为什么读这么多未核实；第一个找 WindowServer 的是谁未核实；68 个服务里有一些在这个平台上没有对象（例如 `wifiFirmwareLoader`、`iomfb_fdr_loader`、`accessoryupdaterd`、`firmwaresyncd`），停用它们是对原生系统的偏离，要不要做由用户决定。日志里还有一条 `data-protection` 任务的 “posix_spawn(): 86: Bad CPU type in executable”，没有查。

## 11. 2026-12-21 收口：8 核扩展性瓶颈定位与 ABI 6 优化

在同一黄金镜像（`system.warm.img`）与 `beringia_hcstats=1` + `stats_timing=1`（`tools/perf/boot-record.sh light`，`BOOT_RECORD_SECONDS=45`）下对 4 核与 8 核做受控基线对比，定位到 8 核扩展性的 3 个核心瓶颈：

1. **8 核 IPI 与 `0xfb` 中断转发风暴**：8 核基线 `BERINGIA_CALL_IPI` 达 `1,056,686` 次（比 4 核多 66%），中位往返从 `2,930 ns` 升至 `8,206 ns`；且 `idle_poll_us=0` 使 8 核发生 `491,042` 次短休眠（中位 75 µs），引发 `705,588` 次 `0xfb`（`CALL_FUNCTION_SINGLE_VECTOR`）转发中断（累计约 8.96 CPU·s）。
2. **热路径跨核缓存行写竞争与高频锁日志**：`native/linux/loader/hostcalls.c` 每次 host call 无条件自增共享的 `hc_count` / `tmr_count` / `idle_count` 并每 100 次 `SET_TIMER` 持全局锁打日志；`bh_timer_set` 每次重设先调 `hrtimer_try_to_cancel` 再调 `hrtimer_start`，多拿一次 `cpu_base->lock`。
3. **`bh_kick` 锁竞争与逐核串行广播**：`bh_kick` 在检查 `c->polling` 之前调用 `wake_up_process(t)`；XNU 的 `pmap_flush_tlbs`、`mp_cpus_call1` 与 `mp_cpus_kick` 对多核广播逐个发 `BERINGIA_CALL_IPI`。

### 优化项（ABI 6）
- `native/include/beringia/abi.h`、`native/linux/host/{cpu.c,internal.h,include/beringia/host.h}`：`BERINGIA_ABI_VERSION` 升至 6；`idle_poll_us` 默认 `100 µs`（自适应退避至 0）；新增共享 `beringia_shared.polling_mask`；`bh_kick` 优先判断 `c->polling` 零锁返回并仅在 `c->idling` 时调用 `wake_up_process`；`bh_timer_set` 仅在取消定时器时调用 `hrtimer_try_to_cancel`。
- `native/linux/loader/{hostcalls.c,main.c}`：支持 `BERINGIA_CALL_IPI` 位掩码批量踢核（`a1 = ~0UL, a2 = mask`），挂接/卸载 `polling_mask`，并消除热路径共享计数器写竞争与高频日志。
- `patches/xnu/hosted/0082-batched-ipi-mask-and-polling-mask-wakeup-abi-6.patch`：`lapic_send_ipi` 与 `beringia_send_ipi_mask` 在目标核处于 `polling_mask` 时跳过 `BERINGIA_CALL_IPI`；`pmap_flush_tlbs`、`mp_cpus_call1`（`ASYNC`/`NOSYNC`）与 `mp_cpus_kick` 合并为单次掩码调用。

### 前后对比（同一机器、同一黄金镜像、`light` 模式）

| 指标 | 4 核基线 (`20261221-180334`) | 8 核基线 (`20261221-180509`) | 8 核优化后 (`20261221-182003`) |
|---|---|---|---|
| 墙上时间 `modules → desktop` | 24.55 s | 21.31 s | **18.81 s**（比 4 核快 5.74 s） |
| `timer` 处理均值 / XNU 往返均值 | 5,967 / 8,055 ns | 7,172 / 9,736 ns | **855 / 3,351 ns**（-88% / -66%） |
| `ipi` 调用数 / XNU 往返中位 | 637,051 / 2,930 ns | 1,056,686 / 8,206 ns | **810,411 / 4,689 ns**（-23% / -43%） |
| `irq` 调用数 / `yield` 调用数 | 869,442 / 64,774 | 989,246 / 121,235 | **881,437 / 80,792**（-11% / -33%） |
| `timer+ipi+irq` 总 host-call 耗时 | 18.0 CPU·s | 26.9 CPU·s | **19.5 CPU·s**（-7.4 CPU·s） |
| 登录后 `idle < 20%` 持续时长（最低 idle） | 26 s（多秒 0.0%） | 10 s（最低 5.9%） | **3 s（最低 14.1%，零 0% 饱和；空载回落至 92.6% idle）** |
