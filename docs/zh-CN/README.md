<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Beringia 中文说明

**目标**：把 macOS 内核 XNU（x86_64，`xnu-12377.1.9`，对应 macOS 26.0 / 25A353）做成 Linux 内核模块，在 WSL2 的 x86_64
CPU 上原生运行 macOS 26 用户态。中间没有虚拟机，也没有指令模拟。验证用的是 x86_64 macOS 26.0（25A353）系统盘。

项目**公开开发**（build in public）。进度见 [ROADMAP.md](../../ROADMAP.md)，设计见 [architecture.md](../architecture.md)，
计划见 [plan.md](../plan.md)。run 编号后的 † 或 ‡ 表示该 run 目录已不存在（2026-12-07 检查，见
[runs-archived.txt](../runs-archived.txt)）：† 表示没有找到副本，‡ 表示只归档了它的 macOS 统一日志
（`/mnt/d/beringia-archive/macos-logs/<id>/`）。两种情况下，依赖该 run 其他文件（截图、端到端结果、控制台）的内容都是
当时的记录，未重新核实。

## 方案要点

| 问题 | 做法 | 为什么（ADR） |
|---|---|---|
| XNU 的内存 | 用启动参数 `memmap=` 预留出 Linux 不使用的**真实物理内存**交给 XNU；内核按原生 KASLR 方式整体滑动（低 4 GB 区） | [0001](../adr/0001-real-physical-memory.md)：页表必须能直接交给 MMU |
| CPU 状态 | XNU 运行时使用**自己的** CR3、GDT、IDT、TSS、GS、syscall MSR、XSAVE 状态；回到 Linux 时整套切回 | [0002](../adr/0002-full-world-switch.md)：段选择子冲突，XNU 原生机器层不用改 |
| 宿主中断 | 硬件中断进入 XNU 的 IDT 后立即切回 Linux，用 `int $vector` 交给 Linux 原处理程序（由它 EOI）；XNU 的时钟和 IPI 由宿主投递 | [0003](../adr/0003-interrupt-forwarding.md) |
| 地址空间 | PML4[511] 在 PDPT 粒度上共享（XNU 用 0–509，Linux 用 510/511）；physmap、双映射放在 Linux 不用的槽；跨 ABI 只传物理地址 | [0004](../adr/0004-address-space-sharing.md) |
| 平台与设备 | 自写 `BeringiaPlatform` 及磁盘、SMC、显示、输入、网络 kext，不用 AppleACPIPlatform；Apple 的通用 kext 取自用户自己的 25A353 KDK | [0005](../adr/0005-own-platform-kexts.md) |
| 版本 | 只用 `xnu-12377.1.9` 配 25A353 资产 | [0006](../adr/0006-target-macos-26-25A353.md) |

## 里程碑

| | 内容 | 状态 |
|---|---|---|
| M0 | Linux 上可复现地编译 XNU | ✅ 原版 tag + 构建补丁，编出 `kernel.development` |
| M1 | 宿主基础：预留内存、完整世界切换、中断转发（不依赖 XNU 的自测） | ✅ 6 CPU × 30 s：1087 万次世界往返、2.4 万次中断转发，零内核告警 |
| M2 | XNU 早期启动到 `kernel_bootstrap_thread`，控制台/panic 输出到宿主 | ✅ |
| M3 | 时钟、idle、抢占让渡、多 CPU | ✅ 1、2、4 个宿主 CPU 均能启动到桌面，4 核时桌面出现快 2.7 倍；4 核 10 分钟压力运行无 RCU stall / soft lockup（run `20261130-101342`‡）。NMI 会转发：XNU 运行时到来的 NMI 按向量 2 交给 Linux 的处理程序，停机时宿主用来召回 CPU 的 NMI 除外（`loader/hostcalls.c:92-100`，交还在 `loader/hostcalls.c:119`；`0ee4198`）。未决（见 current-issues）：运行中卡死的 CPU（`85a5d31` 起有 watch 报告，还没有诊断 NMI）；线程 dump 不支持多于一个 CPU |
| M4 | 平台与内核集合（KC） | 🔨 platform expert 链接进内核，`scripts/kc/build-full.sh` 构建含 55 个 kext 的 legacy prelinked kernel；IOKit 远远越过 “waiting for root device”，一直到桌面；`BeringiaCPU` 对象也由内核里的 platform expert 创建。未完成：真正的 `MH_FILESET` 启动 KC，目前不需要 |
| M5 | 第一个 macOS 26 用户态 | 🔨 完整系统（不是恢复 ramdisk）从 BeringiaDisk 启动，launchd（PID 1）运行约 200 个进程；shell 脚本能作为 launchd 任务运行，但没有交互式控制台 shell，推迟到 M6 |
| M6 | 完整系统卷、多用户启动、网络、ssh | 🔨 网络已通（DHCP、DNS、HTTPS，run `20261129-185216`‡）；本地用户自动登录；系统镜像仍为手工制作、缺大部分 OS cryptex；能用密钥 ssh 进 macOS（run `20261201-103204`‡） |
| M7 | 显示与输入，WindowServer | ✅ 桌面：Finder 菜单栏、Spotlight、控制中心、时钟（run `20261129-201117`‡）；键鼠从 Linux 输入；应用可用 CPU 上的 Metal；基线 run `20261207-012709` 画出了桌面和 Dock 图标（其 `e2e/result.txt` 的 `desktop-drawn`、`dock-icons`） |
| M8 | 产品化：CLI、systemd 服务、CI、测试 | 🔨 CI 自 2026-12-02 起就有（`.github/workflows/build.yml`，`f4a7365`），是否跑通过未核实；`tools/beringia` 提供控制台和 `beringia exec`（`fb4bd95`）；还没有服务 |

## 当前状态（2026-12-07）

日常开发在 `work-144hz` 分支上（[ADR 0012](../adr/0012-trees-branches-and-run-locations.md)）。固定基线是 run
`20261207-012709`（[baseline.md](../baseline.md)）：4 个宿主 CPU，WindowServer 合成到 framebuffer，应用用 CPU 上的
Metal；端到端检查 17 项通过、0 项失败：桌面和 Dock 图标画了出来，macOS 经 DHCP 拿到地址，`beringia exec` 能在 macOS
里执行命令，Chrome 请求 `www.baidu.com`、接收键盘输入、打开菜单、滚动页面，最后干净停机。

GPU 路径上，WindowServer 经远程 Metal 设备在主机显卡上渲染（Mesa 的 dozen，RTX 3060 Ti）：第 1 阶段的环形队列在
2026-12-02 提交（`be0bbd8`、`1346fdf`）；P1 run `20261206-025613` 里，显示环收到的 2099 帧全部显示了。CI 自 2026-12-02
起就有（`f4a7365`），是否跑通过未核实。

**144 Hz 的目标与实测**。显示器是 144 Hz，目标是让 1920×1080 的 macOS 桌面以这个频率显示在 Windows 上：macOS 每
6.944 ms 产出一帧新画面，每帧都显示出来。实测（详见 [ROADMAP.md](../../ROADMAP.md#goal-144-hz)）：
- P1 对一个窗口的捕获平均 6.8 帧/秒（phase A）和 12.6 帧/秒（phase B）（run `20261206-025613`，
  `/home/solar/beringia-work/p1/evidence-20261206-025613/summary.txt:5`、`:10`）；Route C 的验收要求至少 55 帧/秒
  （`tests/gpu/route-c-e2e.py:409`）。
- guest 里一次同步读回（`get_bytes`）平均 11.75 ms（同一 run 的 `xcm-perf.log`，共 13,621 次），已经超过一帧的 6.944 ms。
- 只测 Windows 一侧（VAIL relay 加 D3D11 presenter，合成帧，没有 guest）：120 秒上传 17,263 帧新画面，即每秒 143.86 帧。

仍是 bring-up 阶段：手工系统镜像，AMFI 放宽（`amfi_get_out_of_my_way=1`）。有计划的未决问题：运行中托管 CPU 卡死、
启动时黑屏、主机能否共享 GPU 对象（VAIL）；每个问题的证据见 [current-issues.md](../current-issues.md)。Safari、
Terminal、TextEdit 的窗口和用密钥 `ssh` 进 macOS，依据的是 2026-12-04 之前的 run：这些 run 的目录已不存在，只归档了
macOS 统一日志；基线 run 因为没有 ssh 密钥跳过了这些检查（见 [plan.md](../plan.md#goal-parity-with-xnulinux) 的
Applications 和 Network 两行）。

接下来的顺序（详见 [plan.md](../plan.md)）：先做完三个问题计划，在此之前不往 `main` 合并 → 每帧读回的成本（通向
144 Hz）→ APFS 容器镜像（目前只在 rescue 分支上）以及 Spotlight、安装应用 → 声音、从 macOS `ssh` 出去、屏幕共享 →
30 分钟压力测试、服务与 CLI。运行桌面的方法见 [usage.md](../usage.md#running-the-desktop)；2026-12-04 至 05 的工作日志见
[research/2026-12-04-06-worklog.md](../research/2026-12-04-06-worklog.md)。

### 2026-12-01 时的状态（历史记录）

托管的 macOS 26 已能启动到桌面：测试账号 `beringia`（密码 `beringia`，与 xnulinux 的做法一致）自动登录；键盘和指针由
Linux 注入（`tools/input/viewer.py` 在 WSLg 上提供实时窗口）；`en0` 通过 Linux 的 `beringia0` 上网；应用程序能拿到一个
在 CPU 上运行的 Metal 设备（`gpu/cpu-metal`，移植自 xnulinux：Metal → metal2vulkan → Vulkan → Mesa lavapipe，整条链在
Linux 上交叉编译）。

**Google 官方的 macOS 版 Chrome 已经能运行并打开网页**：Chrome 158 在 4 个 CPU 上打开离线测试页，页面脚本持续运行，用户代理为
`Chrome/158 (Macintosh; Intel Mac OS X)`，能接收键盘输入，并通过 WSLg 查看器实时显示在 Windows 桌面上（约 13 帧/秒，运行 `20261201-050757`†）；
也能从互联网加载真实网页（百度首页，图片和字体完整，运行 `20261201-054038`‡）。
方法见 [usage.md](../usage.md#running-google-chrome)。

多核下 Linux 网卡停止收包的问题已修复（`boot.sh` 启动前把 VMBus 通道移出 XNU 占用的 CPU）。运行中途 WSL 访问外网的新连接会断几分钟：证据指向 Windows 主机侧通往互联网的路径（这台机器上经过代理的 TUN 网卡），而不是虚拟机的网卡；只在 macOS 运行时出现，触发原因还没测出来；经反向 SOCKS 代理，macOS 里的 Chrome 能打开 YouTube（运行 `20261201-064340`‡）。Dock 图标与应用卡死已由 Mesa 补丁修复（运行 `20261201-061639`‡）。

GPU 加速（[ADR 0008](../adr/0008-remote-metal-device.md)）的第 0 阶段已完成 Linux 一侧（`gpu/dxg`）：Mesa 的 dozen
（D3D12 上的 Vulkan，经 WSL2 的 `/dev/dxg` 用上主机显卡）能从固定版本的 Mesa 构建；metal2vulkan 的 3308 个 GPU 设备测试中
2838 个通过（其中 35 个只在单独运行时通过）；xnulinux 的远程渲染器测试 `t2`、`t3` 全部通过，`t2` 每帧 0.76 ms（lavapipe 为 3.5 ms）。
macOS 一侧也已打通：macOS 里不带沙箱的 `metaltest` 设置 `XM2V_REMOTE` 后，经 TCP 把 Metal 调用交给 Linux 上 dozen 的
`xm2v-server`，拿到 RTX 3060 Ti 并通过全部检查（运行 `20261201-102728`‡、`20261201-104554`‡，`gpu/dxg/scripts/remote-run.sh`）；
其他进程仍用 CPU 设备。WindowServer 要用 GPU，还要先做共享内存环形队列（第 1 阶段）。

鼠标滚轮能滚动 Chrome 页面，能用密钥 `ssh` 进 macOS，两个在缺失的蓝牙服务上空转的后台进程已为用户禁用（运行 `20261201-105147`‡，端到端 17 项通过 16 项，失败的是主机外网问题）。

仍是 bring-up 阶段：手工系统镜像、AMFI 放宽（`amfi_get_out_of_my_way=1`）。停机时 CPU 回不来的问题：机制已修好（转发的中断一律先交给 Linux；停机后每次 host call 都结束这个 CPU 的运行；5 秒没有 host call 的 CPU 用 NMI 召回），但最初那次自然出现的故障没能复现。
与 xnulinux、Darling 的差距分析见 [research/2026-12-01-gap-analysis.md](../research/2026-12-01-gap-analysis.md)。


## 与 xnulinux 的关系

[xnulinux](https://github.com/AFK-surf/xnulinux) 是参照项目（arm64）。Beringia 是独立的 x86_64 项目：沿用它
"GPL 宿主模块 + APSL XNU 侧模块"的整体架构，但 x86_64 的机制（世界切换、中断转发、地址空间）是重新设计的。
之前在 xnulinux 分支里做过的 x86 尝试已经审计，结论见 [audit](../audit/2026-11-prior-x86-attempt.md)。
