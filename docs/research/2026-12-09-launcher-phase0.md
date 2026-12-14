<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 一键安装计划第 0 阶段：调研记录

计划：[2026-12-09-one-click-launcher.md](../superpowers/plans/2026-12-09-one-click-launcher.md)。2026-12-09 开始。
这里只记有证据的事实和由它们得出的结论；没有验证的写“未核实”。本机之外的证据（内核映像、KDK 安装包、许可协议抽出的文本、
比对脚本的输出）在开发机的 `/home/solar/beringia-work/evidence/launcher-phase0/`，不进仓库；每条都写了怎么重做。

| 调研 | 状态 | 一句话结论 |
|---|---|---|
| I1 不换内核 | 离线部分和重建验证完成（校验值全部相符）；真机验证用户已同意，待做 | 我们的内核和微软原版只差 CMA 一项配置；模块对着原版配置构建就应当能装进原版内核 |
| I2 KDK 能否省掉 | 完成 | 不能靠 OTA 里的散装 kext 省掉：它们没有可执行文件 |
| I3 减少对 WSL 的改动 | 读代码部分完成；去掉开关的真机实验用户决定不做 | 三个内核参数里，这台机器上只有 `ibt=off` 真起作用；另两个只在特定硬件上需要 |
| I4 首次安装的账 | 未开始 | |
| I5 支持范围 | 未开始（要外部测试者） | |
| I6 能分发什么 | 完成（对条款的阅读，不是法律意见） | KDK 的任何部分都不能再分发；现在编出的 XNU 内核用了 14 个 KDK 头文件，也不宜分发 |

## I1 能不能不换内核

**事实。**

1. 微软随 WSL 3.0.5.0 安装的内核是 `C:\Program Files\WSL\tools\kernel`：bzImage，版本 `6.18.58.1-microsoft-standard-WSL2`，
   SHA-256 `4845ac8718804c91f3b5cbb9c09c856732612af4e1729faf402f727b0f3285b6`。开发机现在运行的自编内核是同一个版本（`uname -r`）。
2. 用内核源码树 scripts 目录里的 `extract-vmlinux` 和 `extract-ikconfig` 从这个映像里取出它自带的配置（2,723 行 `CONFIG_`），
   与运行中内核的 `/proc/config.gz` 比较：实质差别只有 6 行，全是 CMA（`CMA`、`CMA_ALIGNMENT`、`CMA_AREAS`、`CMA_SIZE_MBYTES`、
   `CMA_SIZE_SEL_MBYTES`、`DMA_CMA`，自编内核有，原版没有）；另有 12 行是工具链自报的版本（gcc 13.3.0 对 13.2.0 等）。
3. `scripts/host/wsl-kernel.sh:18` 写的“原配置外加 `KALLSYMS_ALL`”对这个版本已经不成其为差别：原版自己就是 `CONFIG_KALLSYMS_ALL=y`。
   CMA 是为 ADR 0007 的 `cma=` 加的（`docs/setup/wsl2.md:48`）；它怎么进的自编内核的配置，未核实。
4. 两个内核的 vermagic 相同：`6.18.58.1-microsoft-standard-WSL2 SMP preempt mod_unload modversions`。
5. 两个内核都开着 `MODVERSIONS`，导出符号同为 12,117 个、名字完全相同，但其中 7,444 个的校验值（CRC）不同：CMA 改变了一些结构体，
   校验值随类型定义变化。今天的 `beringia_host.ko` 引用 179 个内核符号，其中 46 个的校验值与原版内核不符。
   **所以今天的模块直接拿到原版内核上会被拒绝加载。**
6. 模块用到的未导出符号只有一处：`host/mem.c:60` 通过 kprobe 取得 `kallsyms_lookup_name`，为 ADR 0007 的 `ram=` 路径查
   `alloc_contig_pages_noprof`、`cma_alloc`、`cma_release`、`dma_contiguous_default_area`。按 `memmap=` 预留内存的默认路径不走这里。
   原版内核有 `KPROBES`、`KALLSYMS_ALL`、`CONTIG_ALLOC`，没有 CMA，所以在原版上 `ram=` 只能走 `alloc_contig_pages`。

**结论。** 换内核的唯一实质原因是 CMA，而 CMA 只服务于一个还没验证过的可选路径（ADR 0007）。模块对着“原版配置”的内核树构建，
校验值就应当与原版内核一致，用户的内核不必动。这还要两步验证：

- **重建验证**（2026-12-09，队列任务 `stock-kernel-crc`）：用同一个 tag（`linux-msft-wsl-6.18.58.1`）的源码加第 2 条取出的配置重建一棵树
  （配置与原版逐行相同，只有工具链自报的行不同；构建用了 420 s）。它的 12,117 个导出符号的校验值与原版映像**全部相同**。
  对着它构建的 `beringia_host.ko`、`beringia_host1.ko`（各引用 179 个内核符号）和 `beringia_xnu.ko`、`beringia_xnu1.ko`
  （各引用 73 个符号，其中 44 个来自 host 模块）所引用的内核符号，校验值与原版映像**全部相符**，vermagic 也相同。
  脚本是 `crc-compare.py`，输出是 `stock-kernel-job.log` 和 `stock-modules-crc.txt`，都在证据目录。
  这一步还发现 `host/mem.c` 在没有 CMA 的内核上编译不过（`dma_contiguous_default_area` 只在 `CONFIG_DMA_CMA` 下有声明），
  已随本次更新修复：没有 CMA 的内核上 `ram=` 只走 `alloc_contig_pages`，日志里说明原因。
- **真机验证**：去掉 `.wslconfig` 的 `kernel=` 一行，让 WSL 启动原版内核，加载上一步的模块，跑 `scripts/run/selftest.sh` 和一次开机。
  这要改 `.wslconfig`，等用户同意。

**对发行的含义**（成立的话）：发行包不带内核，安装程序不碰 `kernel=`。CI 为每个受支持的 WSL 内核版本做一次完整的内核构建
（为了得到 `Module.symvers`），再构建模块。Windows 更新换了 WSL 内核版本，模块就要换对应的一份；`beringia doctor` 要能发现这一点。

重做（在内核源码树的 scripts 目录下）：`extract-vmlinux "/mnt/c/Program Files/WSL/tools/kernel" > stock-vmlinux`，`extract-ikconfig stock-vmlinux`，
`crc-compare.py stock-vmlinux --symvers $LINUX_KDIR/Module.symvers host/beringia_host.ko`。

## I2 KDK 能不能从向导里消失

**事实。** `scripts/kc/full-system.kexts` 列了 53 个 kext，其中 3 个没有代码（只有 `Info.plist`）。其余 50 个在 OTA 解出的系统卷里
（`System/Library/Extensions`）bundle 都在，但**没有一个带可执行文件**；整个目录 705 个 bundle 里只有 68 个带可执行文件。
macOS 把这些 kext 的代码只放在 kernel collection 里（OTA 里有 `BootKernelExtensions.kc` 和 `SystemKernelExtensions.kc`）。
KDK 的同一目录下有 871 个可执行文件。

**结论。** 用 OTA 里的散装 kext 代替 KDK 这条路不存在。剩下的唯一可能是从苹果的 kernel collection 里把 kext 拆出来、
对着我们自己编译的内核重新链接；collection 里的 kext 已经针对苹果的内核做过地址修正，能不能还原出符号绑定未核实，
而且这属于对苹果二进制的改造，先不做。向导里“请提供 KDK”这一步保留。

## I3 减少对整个 WSL 的改动

现在要求的内核命令行是 `memmap=3G$0x20000000 memmap=4G$0x400000000 nopti ibt=off nmi_watchdog=0`（`docs/setup/wsl2.md:29`）。

**三个开关，在开发机（13 代 Intel i5-13600KF）上的实际作用：**

| 开关 | 文档里的理由 | 这台机器上 | 依据 |
|---|---|---|---|
| `nopti` | Linux 的入口代码不要在 XNU 运行时改写 CR3（`docs/setup/wsl2.md:38`） | **不起作用**：这个 CPU 不受 Meltdown 影响，内核本来就不启用 PTI | `/sys/devices/system/cpu/vulnerabilities/meltdown` 是 `Not affected` |
| `nmi_watchdog=0` | XNU 运行时不要有 perf NMI（`docs/setup/wsl2.md:41`） | **不起作用**：WSL2 的虚拟机没有 PMU，这个看门狗本来就起不来 | 内核日志：`no PMU driver, software events only`、`Perf NMI watchdog permanently disabled` |
| `ibt=off` | XNU 的代码没有 ENDBR 落点（`docs/setup/wsl2.md:40`） | **起作用，目前必需** | 进入 XNU 时 CR4 沿用 Linux 的值，只去掉 UMIP（`host/arch/x86_64/world_asm.S:130`），所以 Linux 开着 IBT 时 XNU 也在 IBT 下运行；`ram=` 路径在 IBT 下直接拒绝（`host/mem.c:223`） |

`host/` 里没有任何地方检查 PTI 或看门狗是否开着：用户漏了开关，得到的是一次说不清原因的崩溃，而不是一句提示。

**结论与建议。**

- 安装程序不必无条件加这三个开关：`nopti` 只在 meltdown 一栏是 `Mitigation: PTI` 的旧 CPU 上加；`nmi_watchdog=0` 只在虚拟机里有 PMU 时加；
  `ibt=off` 只在 CPU 支持 IBT 时加。在开发机这类新 CPU 上，对用户全局的改动只剩 `ibt=off` 和内存预留。
- 模块应当在加载时自己检查这三个条件，不满足就拒绝并说出缺哪个开关，而不是只靠文档。
- `ibt=off` 的根治方向：进入 XNU 时把 CR4.CET 和 UMIP 一起清掉，回到 Linux 时一起恢复，这样 Linux 可以保留 IBT。
  这次 CR4 写入在 Hyper-V 下要不要退出到 hypervisor、花多少时间，未核实，要用 `tools/perf/hvcost.sh` 量；量之前不动。
- Beringia 能不能在 PTI 开着的机器上运行、Hyper-V 是否把 IBT 暴露给 WSL2 虚拟机（现在被 `ibt=off` 遮住了），都未核实。

**未做：** ADR 0007（高端内存不永久预留）的开机验证。它在原版内核上只能走 `alloc_contig_pages`，并且目前要求 `ibt=off`。

## I6 能分发什么

这一节是对许可条款原文的阅读，不是法律意见。

**KDK 的许可。** KDK 安装包（`KernelDebugKit.pkg`）里的 `Resources/English.lproj/License.rtf` 是
“Apple Inc. Software Developer Kit (SDK) Software License Agreement”（文末编号 EA1413，日期 8/1/2016）。相关条款：

- 2A：许可的用途是 “(i) test the Apple Software, and (ii) to develop application software that is compatible with, and runs on the
  same platform as, the Apple Software”；拷贝只限 “internal use copies”，只能发给 “your employees whose job duties require them to so use”。
- 2B：“You have no right to modify, incorporate into or compile in combination with your own programs, license or otherwise
  distribute any portion of the Apple Software unless the Licensing Info folder (if any) included with the Apple Software expressly
  authorizes you to do so.” 以及 “You may not rent, lease, lend, sell, redistribute or sublicense the Apple Software.”
- 2C：不得反向工程、反编译、修改、制作衍生作品。

**XNU 源码的许可。** APSL 2.0（XNU 源码树里的 `APPLE_LICENSE`）：2.2 允许修改并对外发布，条件是保留声明、在改过的文件里注明改动和日期、
公开所发布修改的源码至少 12 个月；2.3 允许只发布可执行形式，条件是在代码本身和文档里显著注明源码可得以及从哪里得到。

**今天的 XNU 构建从 KDK 取了什么。** 汇总 XNU 构建目录里全部 984 个依赖文件：读到的头文件 2,275 个来自 XNU 源码树、680 个是构建时生成的、
9 个是编译器自带的、2 个来自用开源参考源码搭的 SDK 根（`scripts/xnu/fakeroot.sh`）、**14 个来自 KDK**。这 14 个都在
`Kernel.framework` 的 `PrivateHeaders/platform/` 下：`CodeSignature/` 2 个、`CoreEntitlements/V2/` 6 个、`TrustCache/` 6 个，
被 43 个目标文件用到；文件头是 “Copyright (c) 2024 Apple Inc. All rights reserved.”，没有 APSL 声明。XNU 源码树里没有同名文件
（只有一个 `Entitlements.h` 同名，内容不同）。XNU 的链接没有用 KDK 的库：KDK 里没有 `usr/local/lib/kernel` 目录，
`libfirehose_kernel.a` 来自 `fakeroot.sh`。

**逐条回答。**

1. **KDK 里的文件（kext、头文件）能否再分发？** 不能。2B 明文禁止分发任何部分，2A 只允许内部拷贝。发行包里永远不放，这一点和现在的做法一致。
2. **用 KDK 头文件编译出的 XNU 内核能否分发？** 按条款读，不宜分发。2B 没有给予把 KDK 的任何部分 “incorporate into or compile in
   combination with your own programs” 的权利，而现在的内核有 43 个目标文件编译进了 14 个 KDK 私有头文件。
3. **不用 KDK 头文件能否编出同样的内核？** 现在不能：这 14 个头文件在我们手里的 XNU 源码树里没有替代品。苹果公开发布的 XNU 源码里
   是否带这三组头文件（公开树的 `EXTERNAL_HEADERS/`），未核实；如果带，换用它们之后内核就只由 APSL 源码构成，可以按 APSL 2.2、2.3 的条件分发。
   这是让“预编译 XNU”变得可行的唯一干净路径，值得查。

**所以 D2 的结论是维持推荐做法**：发行包只放我们自己的代码和开源第三方；XNU 内核和 kernel collection 在用户机器上生成。
用户 2026-12-09 据此决定：不分发，也不再为预编译寻找其他路径（上面第 3 条里的“值得查”不做）。

**另外两点，超出了“能分发什么”，但会影响对外发布，需要律师看：**

- KDK 许可 2A 的用途限于测试苹果的软件和开发在同一平台上运行的应用。用户在自己机器上拿 KDK 的 kext 链接出一个在 Linux 里运行的
  kernel collection，是否在这个用途之内，我无法判断。
- macOS 本身的许可协议在 OTA 里（`/Library/Documentation/License.lpdf`，PDF），这次没有读到原文（开发机上没有 PDF 抽取工具）。
  它对在什么硬件上安装和运行 macOS 的限制，直接关系到项目能对客户承诺什么，对外发布前必须读。用户 2026-12-09 决定这两点直接交给律师，本记录不再处理。

重做：KDK 安装包是 xar 格式，头部之后是 zlib 压缩的目录（XML），按其中的偏移取出 `License.rtf`；
头文件来源用 `grep -rhoE '<KDK 路径>/[^ \\]+' <XNU 构建目录> --include=*.d | sort -u`。

## 真机实验（用户 2026-12-09 的决定）

只做一项：原版内核（去掉 `.wslconfig` 的 `kernel=`）加按原版配置构建的模块，跑 `selftest` 和一次开机（I1）。
先备份 `.wslconfig`，做完还原；队列空了、重建验证通过之后才做。

去掉 `nopti`、`nmi_watchdog=0` 和去掉 `ibt=off` 的两项实验不做。I3 的结论因此只有读代码和系统状态的证据，没有真机验证。

### 结果（2026-12-12）

WSL 跑在微软发布的内核上（`/proc/version`：`6.18.58.1-microsoft-standard-WSL2 (root@6869314ecc53)`；`.wslconfig` 的 `kernel=`
一行注释掉，内核命令行不变，仍带 `memmap=`、`nopti`、`ibt=off`、`nmi_watchdog=0`）。

- 对着按原版配置编出的树构建的 `beringia_host.ko`、`beringia_xnu.ko` 能加载，`scripts/run/selftest.sh` 返回 0（`selftest: PASSED`）；
  `beringia_host.ko` 的 179 个导入符号与运行内核的 CRC 无一不符；Linux 内核无警告。
- 第一次开机没有到 macOS：`scripts/run/experiment.sh:68` 加载的 linux-apfs-rw 模块 `apfs.ko`（0.3.22，对着带 CMA 的树构建）
  被内核拒绝（`insmod` 报 Invalid parameters）。所以要按内核各建一份的模块是三样：`host/`、`loader/` 和 `apfs.ko`。
- `apfs.ko` 对着同一棵树另建一份（189 个导入符号，CRC 无一不符）之后，run `20261212-031326`（`scripts/run/desktop.sh`，4 核）
  到了桌面：WindowServer 6.31 s，自动登录完成 16.62 s，桌面可用 23.88 s，返回 0，Linux 内核无警告。
- 未核实：只有这一次开机；`ram=`（ADR 0007）在没有 CMA 的内核上的路径这次是否用到；去掉那几个内核开关之后如何（I3，实验未批准）。

结论：I1 成立，不需要换用户的内核；发行包按微软的内核版本提供上述三样模块。

记录：`.wslconfig` 在 2026-12-09 16:01 改动后会话中断，WSL 到 2026-12-12 一直在原版内核上，实验做完才按备份还原。

### 第二次实验（2026-12-12 下午）：完整一轮，之后开发机留在原版内核上

用户问为什么不直接用原版内核。会话记录里没有反对的理由：上一次做完还原，只是因为当时批准的是一次临时实验。
所以把“只有一次开机”补成完整的一轮（队列任务 `stock-kernel-3-1578`，证据在
`/home/solar/beringia-work/evidence/stock-kernel-202612121432`；同一个黄金镜像，4 个托管 CPU，WSL 刚重启）：

| 项 | 结果 |
|---|---|
| 模块导入符号与运行内核的 CRC | `beringia_host.ko`、`beringia_host1.ko` 各 179 个，`beringia_xnu.ko`、`beringia_xnu1.ko` 各 74 个（44 个来自 host 模块），`apfs.ko` 189 个，`dm-snapshot.ko` 124 个：无一不符 |
| `scripts/run/selftest.sh` | `selftest: PASSED`，内核警告 0 |
| 三次带记录的开机：WindowServer / 自动登录完成 / 桌面可用（s） | 4.99 / 15.06 / 18.58（run `20261212-143242`）；3.30 / 13.65 / 17.17（run `20261212-143705`）；5.50 / 17.46 / 20.97（run `20261212-144017`）；panic 0 |
| 显示路径验收测试 | 通过；两段平均 39.6 和 40.1 帧每秒，最低 28.9 和 33.8（run `20261212-144330`） |
| e2e（`tests/e2e/chrome-desktop.sh`） | 通过 23，失败 0（run `20261212-144908`） |
| Linux 自己的内核日志 | 整个任务期间警告 0 |

对照（同一天、同一个黄金镜像、同样是 WSL 刚重启后）：自编内核上 8 个托管 CPU 的三次开机，桌面可用 21.34、21.44、19.33 s，
验收测试平均 38.8 和 39.7 帧每秒（任务 `cpus8-again-2023`，run `20261212-141500`、`20261212-141840`、`20261212-142151`、
`20261212-142501`）。自编内核上 4 个 CPU、WSL 刚重启后的一组没有测：没有看出原版内核更慢，也不能说它更快。

这次还看到：

- 微软的内核带着自己的模块（`/lib/modules/6.18.58.1-microsoft-standard-WSL2`，748 个，其中有 `dm-snapshot.ko`），
  所以每次开机的磁盘快照不必用我们另建的那一份（`scripts/run/disk-copy.sh` 先 `modprobe`，`3f6a46b`）。
- 它带的头文件目录（`/usr/src/linux-headers-6.18.58.1-microsoft-standard-WSL2`）里只有 `include`，没有 `Module.symvers`：
  构建 `host/`、`loader/` 和 `apfs.ko` 仍要一棵按原版配置编过的源码树（`scripts/host/wsl-kernel.sh` 在原版内核上运行得到的就是它）。
- 没有换过的是内核命令行：`memmap=` 的预留和 `nopti ibt=off nmi_watchdog=0` 都还在。同一天下午 `.wslconfig` 曾被外部改写成
  没有这些参数、也没有 `kernel=` 的版本，那时树里的模块是按自编内核构建的，全部被拒绝加载（`disagrees about version of symbol`）：
  模块和内核必须是同一种配置编出来的，哪一种都行。

**决定（用户，2026-12-12）：** 没有必要就不用自编内核。开发机从这次实验起留在原版内核上：`.wslconfig` 不再有 `kernel=`，
`local.env` 的 `LINUX_KDIR` 指向按原版配置编的树，`BERINGIA_APFS_KO` 指向对着它编的 `apfs.ko`。
自编内核只剩一个用处：ADR 0007 里没有验证过的 `cma=` 路径，要用它时再说明理由。

