<!-- SPDX-License-Identifier: GPL-2.0-only -->
<p align="center">
  <img src="../images/readme/bering-strait-little-diomede.jpg" alt="白令海峡中的小代奥米德岛" width="100%">
</p>

<h1 align="center">Beringia</h1>

<p align="center">
  <b>macOS 和 Linux，同时跑在同一组 CPU 上。</b><br>
  苹果开源的 XNU 内核以两个内核模块的形式跑在 Linux <i>里面</i>，macOS 程序直接在你的 x86_64 处理器上执行：
  macOS 这一侧没有虚拟机，也没有指令模拟。
</p>

<p align="center">
  <a href="#长什么样">截图</a> ·
  <a href="#快速上手">快速上手</a> ·
  <a href="#现在能做什么">现在能做什么</a> ·
  <a href="#原理">原理</a> ·
  <a href="#文档">文档</a> ·
  <a href="../../README.md">English</a>
</p>

---

白令陆桥（Beringia）曾经在今天的白令海峡处连接两块大陆。在这个项目里，两块大陆是两个内核：Linux 和 XNU；
桥是一次 **world switch**：一小段汇编把一个 CPU 从一个内核交给另一个内核再交回来，往返约 1.4 微秒。

## 长什么样

<p align="center">
  <img src="../images/readme/desktop.png" alt="托管的 macOS 登录后的桌面：菜单栏、小组件和 Dock" width="49%">
  <img src="../images/readme/lock-screen.png" alt="托管的 macOS 的锁屏界面，等待输入账号 beringia 的密码" width="49%">
</p>
<p align="center"><sub>
  Windows PC 的 WSL2 里托管的 macOS 26，1280x800，由 PC 的显卡绘制：登录后的桌面（左）和锁屏界面（右）。
  run <code>20261209-155152</code> 里显示服务送出的原始帧，未经修饰。
</sub></p>

## 适合我吗？

Beringia 是**处在 bring-up 阶段的研究性软件**。它能把真正的 macOS 26 启动到桌面并运行真实的应用，但还不是一键安装的产品。
动手之前先对一下这张表：

| 你需要 | 原因 |
|---|---|
| 一台装了 WSL2 的 x86_64 Windows PC（开发环境：Ubuntu 24.04、Intel CPU、32 GiB 内存） | 目前唯一支持的主机。Apple Silicon / arm64 是 [xnulinux](https://github.com/AFK-surf/xnulinux) 的范围。 |
| 可以改动自己的 WSL 配置 | 要换上自己编译的 WSL2 内核，并在 WSL 启动时给 macOS 留出 7 GiB 内存（[setup/wsl2.md](../setup/wsl2.md)）。 |
| **你自己的** macOS 26.0（25A353，Intel 版）文件和 Kernel Debug Kit | 仓库里没有任何苹果的软件，需要你自己提供（[setup/macos-assets.md](../setup/macos-assets.md)）。 |
| 你自己那台 Intel Mac 的 DSMOS 密钥 | macOS 用它解密受保护的系统程序；它属于苹果，所以永远不会出现在仓库里。 |
| WSL2 能通过 D3D12 用到的显卡（可选） | 用于 GPU 显示路径（开发用的是 RTX 3060 Ti）。没有的话 macOS 用软件绘制。 |
| 对命令行有耐心 | 要编译几样东西（XNU、LLVM、Mesa），系统镜像还要手工操作。 |

都没问题的话：欢迎。哪一步文档没讲清楚，请告诉我们（[CONTRIBUTING.md](../../CONTRIBUTING.md)）。

## 快速上手

所有命令都在 WSL 里执行，源码要克隆到 Linux 文件系统（`~/…`，不要放在 `/mnt/c`）。每一步后面的链接是完整说明。

**1. 获取源码**

```sh
git clone https://github.com/cxgreat2014/Beringia.git && cd Beringia
```

**2. 准备主机**（[setup/wsl2.md](../setup/wsl2.md)）

```sh
scripts/host/wsl-kernel.sh     # 编译 WSL2 内核，模块必须和它匹配
scripts/host/wslconfig.sh      # 打印要写进 .wslconfig 的内存预留行
```

把内核路径和打印出的那一行写进 `%USERPROFILE%\.wslconfig`，然后重启 WSL。

**3. 放好你的 macOS 文件和密钥**（[setup/macos-assets.md](../setup/macos-assets.md)）

macOS 26.0（25A353）的文件放到 `~/beringia-work/assets/25A353`；64 个字符的 DSMOS 密钥放进一个文件，在 `local.env` 里用
`BERINGIA_OSK_FILE` 指向它。

**4. 构建**（[usage.md](../usage.md#build-once)）

```sh
scripts/toolchain/setup.sh                 # Linux 上的 Darwin 交叉工具链
scripts/xnu/prepare.sh && scripts/xnu/fakeroot.sh && scripts/xnu/build.sh    # 用苹果公开的源码编译 XNU
scripts/kc/build-full.sh                   # Beringia 的驱动 + 苹果的驱动（来自你的 KDK）-> 预链接内核
scripts/build/artifacts.sh --gate display-acceptance   # 桌面需要的全部产物，按依赖顺序构建
```

**5. 制作系统镜像，只做一次**（[usage.md](../usage.md#run)，约 15 分钟）

```sh
sudo tools/disk/build-container.sh $BERINGIA_ASSETS/system.cryptex.img $BERINGIA_ASSETS/system.container.img
sudo tools/disk/warm-golden.sh     $BERINGIA_ASSETS/system.container.img $BERINGIA_ASSETS/system.warm.img
```

这是目前最粗糙的一步：镜像由脚本用你的 macOS 文件拼出来，这些脚本还默认操作的人是开发者。

**6. 运行**

```sh
sudo scripts/run/selftest.sh    # 10 秒：只测 world switch，不需要 macOS。先跑这个。
sudo scripts/run/desktop.sh     # 把 macOS 启动到桌面，并打开一个显示它屏幕的窗口
```

登录账号 `beringia`，密码 `beringia`（镜像自带的测试账号）。窗口里 Windows 键是 Command，Alt 是 Option。关掉窗口，或者执行
`sudo scripts/run/desktop.sh --stop`，macOS 会正常关机。每次运行用的都是镜像的写时复制快照，你做的任何改动都不会进镜像。

遇到问题：[debugging.md](../debugging.md) 按现象排查，[current-issues.md](../current-issues.md) 列着已知的问题。

## 现在能做什么

2026-12-09 的状态。每一行都写了出处（run 或文档）；没人核实过的会写明。

| | 状态 | 证据 |
|---|---|---|
| 启动到桌面 | 4 个托管 CPU 上的 macOS 26；内核启动后约 29 秒桌面可用（预热过的镜像） | run `20261209-122627`，[开机记录](../research/2026-12-09-boot-speed.md) |
| 应用 | Google Chrome 能输入、开菜单、滚动页面；Safari、系统设置、文本编辑、计算器能打开并绘制 | Chrome：基线 run `20261207-012709`（17 项端到端检查，无失败，[baseline.md](../baseline.md)）；其余：端到端 run `20261209-082008` |
| 网络 | macOS 通过半虚拟化以太网用 DHCP 拿到地址；`beringia exec` 可以在里面执行命令 | 基线 run `20261207-012709` |
| 显示 | 通过远端 Metal 设备在主机显卡上渲染：1280x800 下每秒 27–38 帧。**还不流畅**；目标是 1920x1080 下 144 帧 | run `20261209-115515`，[显示记录](../research/2026-12-09-display-frame-rate.md) |
| CPU | 可配置 1 到 64 个托管 CPU；1、2、4 个 CPU 的开机有测量。自测里一次 host call 往返 1.4 微秒（原来是 20 微秒） | [开机记录](../research/2026-12-09-boot-speed.md) |
| 两个 macOS 同时运行 | 两个实例并排运行，各有自己的 CPU、内存、显示、网络和磁盘 | [ADR 0009](../adr/0009-two-instances.md) |
| 关机 | 一次运行能按顺序结束并干净卸载 | 基线 run `20261207-012709` |

已知的毛病连同证据和计划都在 [current-issues.md](../current-issues.md)：显示帧率、登录偏慢、点击 Launchpad 窗口内容它会退出（已报告，尚未复现）、
放宽的代码签名检查（AMFI 关闭、SIP 部分关闭）、系统镜像仍靠手工制作。接下来要做什么：[ROADMAP.md](../../ROADMAP.md)。

## 原理

```
 macOS 进程（launchd、WindowServer、Finder ……）          Linux 进程（systemd、sshd、dnsmasq、beringia-gpud ……）
 ─────────────────────────────────────────────────       ─────────────────────────────────────────────────────
 XNU，x86_64，托管机器层 + Beringia 的 kext           │
   ↕ beringia ABI（native/include/beringia/abi.h）：host call、转发的中断
 beringia_xnu.ko   （APSL-2.0）  装载 XNU、搭建它的启动环境、分发 host call
   ↕ 主机接口（native/linux/host/include/beringia/host.h）
 beringia_host.ko  （GPL-2.0）   内存、world switch、中断转发、定时器、CPU、文件、设备
 Linux 内核（x86_64；第一个目标：WSL2）
```

- **一个 CPU 同一时刻只在一个世界里。** 一个托管的 XNU CPU 就是一个绑定了 CPU 的 Linux 内核线程。进入 XNU 时装上 XNU 的页表、
  描述符表、GS 基址和 FPU 状态；回到 Linux 时恢复 Linux 的。XNU 原生的 x86_64 陷阱、系统调用和上下文切换代码不用改。
  切换路径上不执行任何会被 hypervisor 截获的指令，所以在 WSL2 自己的虚拟机里也很便宜：系统调用相关的 MSR 像 KVM 对待 guest 那样惰性切换。
- **真实的物理内存。** XNU 拿到的是 Linux 从不使用的内存（启动时用 `memmap=` 预留），用自己的 pmap 管理，它建的页表由硬件直接遍历。
- **中断仍归 Linux。** XNU 运行时到来的硬件中断进入 XNU 的 IDT，随即交还给 Linux 的处理程序；XNU 自己的定时器和 IPI 由主机投递。
- **设备是半虚拟化的 kext**：磁盘（`BeringiaDisk`，Linux 一侧的一个文件）、显示（`BeringiaFramebuffer`，Linux 读它的 `/dev/beringia-fb`）、
  键盘和指针（`BeringiaInput`）、以太网（`BeringiaNet`，对端是 Linux 的网络设备 `beringia0`）、给 DSMOS 用的 SMC（`BeringiaSMC`）。
- **两条 Metal 路径。** 应用拿到的是跑在 CPU 上的 Metal 设备（`gpu/cpu-metal`：Metal → metal2vulkan → Vulkan → Mesa lavapipe）。
  WindowServer 可以改走主机显卡：远端 Metal 设备（`crates/gpud`，`beringia-gpud`：D3D12 上的 Mesa dozen；[ADR 0008](../adr/0008-remote-metal-device.md)）。
- **桌面在一个 Windows 窗口里。** gpud 把帧交给 WSLg 的 system distribution 里的 `beringia-relay`，它写进 Windows 能映射的共享段；
  `beringia-windows.exe` 在一个普通窗口里显示，把键盘和指针送回去，并播放 macOS 的声音（[crates/windows/README.md](../../crates/windows/README.md)）。
- **可以同时跑两个。** 模块按实例各构建一份，两个托管的 macOS 可以并排运行；每次运行的磁盘都是 golden 镜像的写时复制快照。

完整说明：[architecture.md](../architecture.md)（英文）。

## 文档

| 想做什么 | 看哪里 |
|---|---|
| 准备主机 | [setup/wsl2.md](../setup/wsl2.md)、[setup/macos-assets.md](../setup/macos-assets.md) |
| 构建、运行、修改 | [usage.md](../usage.md)、[CONTRIBUTING.md](../../CONTRIBUTING.md) |
| 理解设计 | [architecture.md](../architecture.md)、[adr/](../adr/) 里的各项决定 |
| 查某个现象的原因 | [debugging.md](../debugging.md)、[current-issues.md](../current-issues.md) |
| 看计划 | [ROADMAP.md](../../ROADMAP.md)、[plan.md](../plan.md) |
| 看测量记录 | [research/](../research/) |

除本页外，文档目前是英文的（部分研究记录是中文）。

## 仓库里永远不会有的东西

没有任何苹果的二进制：没有内核、kext、kernel collection、trust cache、SDK、KDK、系统盘，也没有 DSMOS 密钥。脚本在构建时从你自己的来源获取或读取它们。
macOS 是 Apple Inc. 的商标；Beringia 与苹果公司没有关联。许可证见 [LICENSE](../../LICENSE) 和 [NOTICE.md](../../NOTICE.md)。

## 致谢

- [xnulinux](https://github.com/AFK-surf/xnulinux)：最早用这种方式（XNU 作为 Linux 模块，arm64）运行 macOS 用户态的项目。Beringia 沿用了它
  “GPL 主机模块 + APSL XNU 侧模块”的划分，若干部分改编自它，相应文件都写明了出处并保留原许可证。
- [macOS-DroidVM](https://github.com/Droid-VM/macOS-DroidVM)、[metal2vulkan](https://github.com/steelbrain/metal2vulkan)、[Mesa](https://mesa3d.org)、
  Khronos 的 Vulkan loader，以及苹果开源的 [XNU](https://github.com/apple-oss-distributions/xnu)。
- 页首图片：[白令海峡中央的小代奥米德岛](https://commons.wikimedia.org/wiki/File:Little_Diomede_Island_2018_Drone_Photo.jpg)，作者 Walter Holt Rose，
  [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0)，经裁剪和缩小。约四公里外就是俄罗斯的大代奥米德岛：两块大陆，一道海峡。
