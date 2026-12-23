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
  <img src="../images/readme/desktop.webp" alt="托管的 macOS 登录后的桌面：菜单栏、小组件和 Dock" width="49%">
  <img src="../images/readme/lock-screen.webp" alt="托管的 macOS 的锁屏界面，等待输入账号 beringia 的密码" width="49%">
</p>
<p align="center"><sub>
  Windows PC 的 WSL2 里托管的 macOS 26，1280x800，由 PC 的显卡绘制：登录后的桌面（左）和锁屏界面（右）。
  run <code>20261209-155152</code> 里显示服务送出的原始帧，未经修饰。
</sub></p>

## 适合我吗？

Beringia 是**处在 bring-up 阶段的研究性软件**。它能把真正的 macOS 26 启动到桌面并运行真实的应用，但还不是成品。
动手之前先对一下这张表：

| 你需要 | 原因 |
|---|---|
| 一台装了 WSL2 的 x86_64 Windows PC（开发环境：Ubuntu 24.04、Intel CPU、32 GiB 内存） | 目前唯一支持的主机。Apple Silicon / arm64 是 [xnulinux](https://github.com/AFK-surf/xnulinux) 的范围。 |
| 可以改动自己的 WSL 配置 | 在 WSL 启动时给 macOS 留出 8 GiB 内存，内核命令行加三个选项；内核用微软自带的（[setup/wsl2.md](../setup/wsl2.md)）。 |
| **你自己的** macOS 26.5.1（25F80，Intel 版）文件和 Kernel Debug Kit | 仓库里没有任何苹果的软件，需要你自己提供（[setup/macos-assets.md](../setup/macos-assets.md)）。 |
| DSMOS 密钥（64 个字符，每台 Intel Mac 都相同） | macOS 用它解密受保护的系统程序；它属于苹果，所以永远不会出现在仓库里。安装页面上有显示它的网页链接。 |
| WSL2 能通过 D3D12 用到的显卡（可选） | 用于 GPU 显示路径（开发用的是 RTX 3060 Ti）。没有的话 macOS 用软件绘制。 |
| 约 20 GB 的下载、100 GB 磁盘空间和大约 50 分钟 | 控制面板会下载苹果的更新包和 Kernel Debug Kit，并在你的电脑上构建 XNU 和系统镜像（[control-panel.md](../control-panel.md#first-run)）。从源码构建则要用命令行，还要多编译几样东西（LLVM、Mesa）。 |

都没问题的话：欢迎。哪一步文档没讲清楚，请告诉我们（[CONTRIBUTING.md](../../CONTRIBUTING.md)）。

## 快速上手

### 从发布版安装

1. 从 [releases](https://github.com/cxgreat2014/Beringia/releases) 下载 **`Beringia-<版本号>-windows-x64.exe`**（图形控制面板）并双击运行。
   - 首次安装会自动将三件套（`beringia-ui.exe`、`beringia.exe`、`beringiad.exe`）安装到 **`C:\Program Files\Beringia\`** 并加入系统 `PATH`（[ADR 0020](../adr/0020-windows-binaries-and-install.md)）。新开 PowerShell / CMD 即可直接运行 `beringia start|stop|status|console|config|logs|disk|doctor` 或类 WSL 语法 **`beringia -- <命令>`** 直接在 macOS 中执行命令；也可单独下载 **`beringia-cli-<版本号>-windows-x64.exe`**。
   - `beringia-wsl-runtime-*.tar.zst` 为 WSL 运行环境包，控制面板会自动下载校验，一般**无需手动下载**（仅离线安装时选用）。
2. 选择一个安装目录，粘贴 DSMOS 密钥（页面上的**获取密钥**会打开显示它的网页；[说明](../setup/macos-assets.md#the-dsmos-key-beringia_osk_file)），点**安装**。
3. 面板会自动拉取运行环境导入 WSL、为 macOS 预留内存（修改 `.wslconfig` 并重启 WSL 前会征得同意）、从苹果下载 macOS 26.5.1 完成本机构建，并自动创建默认 256 GB 动态稀疏 VHDX 系统盘（未来可手动扩容至 2 TB）。安装中断再打开会断点续传。
4. 点**启动**。首次启动会进入 macOS 设置助理：选择语言并创建你自己的账户；进入桌面即可实时热切窗口模式 / 半融合 / 融合模式。

各个阶段的说明见 [control-panel.md](../control-panel.md#first-run)，发布产物清单见 [release.md](../release.md)。

### 从源码构建

所有命令都在 WSL 里执行，源码要克隆到 Linux 文件系统（`~/…`，不要放在 `/mnt/c`）。每一步后面的链接是完整说明。

**1. 获取源码**

```sh
git clone https://github.com/cxgreat2014/Beringia.git && cd Beringia
```

**2. 准备主机**（[setup/wsl2.md](../setup/wsl2.md)）

```sh
scripts/host/wsl-kernel.sh     # 编译当前运行的 WSL2 内核源码，供内核模块匹配符号版本
scripts/host/wslconfig.sh      # 打印要写进 .wslconfig 的内存预留行
```

把打印出的那一行写进 `%USERPROFILE%\.wslconfig`（继续使用微软自带的 WSL2 内核，**不要**写 `kernel=` 行），然后重启 WSL。

**3. 放好你的 macOS 文件和密钥**（[setup/macos-assets.md](../setup/macos-assets.md)）

将 macOS 26.5.1（25F80）的文件放到 `~/beringia-work/assets/25F80`；64 个字符的 DSMOS 密钥放进一个文件，在 `local.env` 里用
`BERINGIA_OSK_FILE` 指向它。

**4. 构建**（[usage.md](../usage.md#build-once)）

```sh
cargo xtask build --release && cargo xtask install   # beringia 命令，链接为 /usr/local/bin/beringia（需要 sudo）
beringia toolchain setup                 # Linux 上的 Darwin 交叉工具链
beringia xnu prepare && beringia xnu fakeroot && beringia xnu build    # 用苹果公开的源码编译 XNU
beringia kc full                   # Beringia 的驱动 + 苹果的驱动（来自你的 KDK）-> 预链接内核
cargo xtask artifacts build --gate display-acceptance   # 桌面需要的全部产物，按依赖顺序构建
```

**5. 制作系统镜像，只做一次**（[usage.md](../usage.md#run)，几分钟）

```sh
beringia setup --only image.build    # 从苹果的更新包构建容器（beringia image build）
beringia setup --only image.prepare  # 黄金镜像：写入 Beringia 设置、不预建账号（beringia image prepare）
```

不带步骤的 `beringia setup` 从 KDK 一直做到黄金镜像，已经做完的步骤会跳过。

**6. 运行**

```sh
sudo beringia selftest    # 10 秒：只测 world switch，不需要 macOS。先跑这个。
sudo beringia desktop     # 把 macOS 启动到桌面，并打开一个显示它屏幕的窗口
```

首次启动会进入 macOS 自己的 Setup Assistant：选择语言并创建你的账号（跳过 Apple Account 登录，并**关闭/不要开启 macOS 自动更新**——托管系统的更新应通过 Beringia 侧完成，而非 macOS 内置“软件更新”）即可进入桌面。之后每次启动都会直接引导同一块系统盘（`$BERINGIA_WORK/system/macos.img`）并停在登录界面；运行 `beringia disk reset --yes` 可清空重来。窗口里 Windows 键是 Command，Alt 是 Option；关掉窗口或执行 `sudo beringia desktop --stop`，macOS 会正常关机。

如果需要在无人值守的测试/门控中自动进入桌面，改用预热账号镜像：`beringia setup --account ready`（末尾执行 `image.warm`，账号 `beringia` / `beringia`，每次运行使用写时复制快照；见 [ADR 0018](../adr/0018-the-user-sets-macos-up.md)）。

遇到问题：[debugging.md](../debugging.md) 按现象排查，[current-issues.md](../current-issues.md) 列着已知的问题。

## 现在能做什么

2026-12-22 的状态。每一行都写了出处（run 或文档）；没人核实过的会写明。

| | 状态 | 证据 |
|---|---|---|
| 启动到桌面 | 8 个托管 CPU（ABI 6）上的 macOS 26.5.1（25F80）；开机后约 10–18 秒桌面可用（`modules → desktop` 18.81 s，登录后稳态 idle 92.6%） | run `20261221-182003`，[ADR 0016](../adr/0016-macos-26-5-1.md)，[开机记录](../research/2026-12-12-boot-record.md) |
| 控制面板 | Windows 上的 `beringia-ui.exe`：开关机、实时画面和数字、VHDX 磁盘（扩容、压缩、快照）、设置、macOS 和 Beringia 的更新 | run `20261214-101435`、`20261214-101536`、`20261214-151351`；[control-panel.md](../control-panel.md) |
| 应用与压测 | Chrome、Safari、备忘录、系统设置、文本编辑、计算器、字体册、终端、Xcode CLT（`clang` 21）、`git`、Homebrew；30 分钟桌面压测 **48 轮 / 624 步 / 0 失败 / 0 崩溃报告** | run `20261221-190658`、`20261221-194802` |
| 网络 | macOS 通过半虚拟化以太网用 DHCP 拿到地址；能 `ssh` 进 macOS；Finder 里挂上 Windows 文件夹；`beringia exec` 可以在里面执行命令 | 端到端 run `20261212-124954`、`20261214-192133` |
| 显示 | 远端 Metal 设备在主机显卡上渲染到 Windows 窗口（支持原生红绿灯悬停符号，无独显时自动回退软件渲染）：1280x800 下 **61.4–71.0 fps**，通过 Route C ≥ 55 fps 门禁（目标：1920x1080 144 Hz）。无边框/独立窗口模式可将 macOS 窗口原生呈现到 Windows | run `20261221-173303`、`20261221-173956`、`20261221-174645`，[显示记录](../research/2026-12-09-display-frame-rate.md) |
| 声音 | 双向音频：macOS 声音从 Windows 扬声器输出，并支持按需麦克风输入（`Beringia Audio`，仅在 macOS 录音时占用宿主机 WASAPI 麦克风） | run `20261221-190658`（1 kHz 回环，`in_dropped=0`） |
| CPU 与多实例 | 支持 1–64 个托管 CPU（默认 8 个）；内核/CLI 动态多实例池最多支持 64 实例（[ADR 0019](../adr/0019-dynamic-multi-instance.md)）；自测 host call 往返 1.4 微秒 | [ADR 0019](../adr/0019-dynamic-multi-instance.md)，[开机记录](../research/2026-12-09-boot-speed.md) |
| 关机 | 有序停机与干净退出（独立 VBL workloop、RCU spin-yield、pmap 泄漏清理），无卡死、无残留进程 | run `20261221-194802`，[current-issues.md](../current-issues.md) |

剩余待办与已确认的设计取舍见 [current-issues.md](../current-issues.md)：1080p 144 Hz（宿主机零拷贝）、核显实机验证、`beringia-ui.exe` 多实例界面支持，以及面向个人/开发者与自助安装场景的**既定安全姿态**（保持 SIP `0x6f`、AMFI 关闭及只读未封装系统卷——自助安装不需要收紧 SIP 或 SSV，详见 [image-deviations.md](../image-deviations.md)）。路线图见 [ROADMAP.md](../../ROADMAP.md)。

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
  `beringia-ui.exe --window`（`crates/windows`）在原生窗口中显示，把键盘和指针送回去，并播放 macOS 的声音（[crates/windows/README.md](../../crates/windows/README.md)）。
- **可以同时跑两个。** 模块按实例各构建一份，两个托管的 macOS 可以并排运行；每次运行的磁盘都是 golden 镜像的写时复制快照。

完整说明：[architecture.md](../architecture.md)（英文）。

## 文档

| 想做什么 | 看哪里 |
|---|---|
| 准备主机 | [setup/wsl2.md](../setup/wsl2.md)、[setup/macos-assets.md](../setup/macos-assets.md) |
| 构建、运行、修改 | [usage.md](../usage.md)、[CONTRIBUTING.md](../../CONTRIBUTING.md) |
| 理解设计 | [architecture.md](../architecture.md)、[adr/](../adr/) 里的各项决定 |
| 查某个现象的原因 | [debugging.md](../debugging.md)、[current-issues.md](../current-issues.md) |
| 了解这里的 macOS 和 Mac 上的有什么不同 | [image-deviations.md](../image-deviations.md) |
| 看计划 | [ROADMAP.md](../../ROADMAP.md) |
| 看做过什么（按日期） | [history.md](../history.md) |
| 看测量和调查记录 | [research/](../research/README.md)（按当时的情况记录） |

除本页外，文档目前是英文的（部分研究记录是中文）。

## 仓库结构

| 路径 | 许可证 | 内容 |
|---|---|---|
| `crates/`、`xtask/` | GPL-2.0-only（`crates/abi`：MIT；`crates/gpud`、`crates/gpud-loopclient`、`crates/m2v-bridge`、`crates/metal-plugin`、`crates/shots`：GPL-2.0-or-later，`crates/metal-plugin/src/shim.rs`：BSD-2-Clause-Patent；`crates/wire`：MIT AND GPL-2.0-or-later AND GPL-2.0-only，同它所由生成的头文件） | Rust 工作区（[ADR 0015](../adr/0015-rust-first-layout.md)）：`beringia` 命令、系统镜像构建器、Windows 窗口（`beringia-windows`：桌面、单独捕获的窗口、声音）和它的中继（`beringia-relay`）、配置（`beringia-core`）、主机与客体之间的 ABI（`beringia-abi`，由 `native/include` 生成）、`beringia-gpud`（远端 Metal 设备在 dzn 上的守护进程，[crates/gpud/README.md](../../crates/gpud/README.md)）、CPU/远端 Metal 插件（`beringia-metal-plugin`）与 `m2v-bridge`、macOS 客体程序（`guest-*`）、构建产物的登记和 manifest（`beringia-artifacts`）；用 `cargo xtask` 构建（[crates/README.md](../../crates/README.md)） |
| `native/linux/host/` | GPL-2.0-only | `beringia_host.ko`：唯一接触 Linux 内部的代码（还有 `/dev/beringia-fb`、`/dev/beringia-input`、`beringia0`） |
| `native/linux/loader/` | APSL-2.0 | `beringia_xnu.ko`：Mach-O / 预链接内核的装载器、启动环境、host call 分发 |
| `native/macos/kexts/` | APSL-2.0、BSD-2-Clause-Patent | XNU 的半虚拟化设备驱动（磁盘、SMC、帧缓冲、输入、网络、声音、文件共享、控制台通道）（[native/macos/kexts/README.md](../../native/macos/kexts/README.md)） |
| `native/include/beringia/` | MIT（`link2.h`：GPL-2.0-or-later，`vail2.h`：GPL-2.0-only） | 跨越边界的格式，每种只定义一次：主机与客体的 ABI（`abi.h`）、BeringiaFS 的消息（`bfs.h`）、远端 Metal 设备的 ring（`ring.h`）、显示 ring（`display.h`）和捕获 ring（`capture.h`）、gpud 到中继的帧链路（`link2.h`）、中继给 Windows 的共享区（`vail2.h`）、gpud 的回环设备（`gpu_loop.h`）；`crates/abi` 和 `crates/wire` 由它们生成 |
| `patches/` | 各上游自己的 | 对上游项目的补丁：XNU（`patches/xnu`，按 `series` 的顺序应用）、给 dozen（`mesa-dzn`）和 lavapipe（`mesa-lavapipe`）的 Mesa 补丁、metal2vulkan、xnulinux |
| `gpu/cpu-metal/` | GPL-2.0-or-later | Darwin 交叉编译封装（`darwin-cc`、`darwin-c++`、`darwin.cmake`），供 `cargo xtask metal` 与 `cargo xtask macos` 使用 |
| `gpu/dxg/` | GPL-2.0-or-later | Mesa 的 dozen（经 WSL2 的 `/dev/dxg` 在 D3D12 上跑 Vulkan），以及在它上面跑的 metal2vulkan 测试 |
| `scripts/` | GPL-2.0-only | 仍是 shell 的部分：主机准备（`scripts/host`）、CI（`scripts/ci`）、所有脚本都要 source 的环境（`scripts/lib/env.sh`）、预链接内核的 kext 清单、Chrome 的下载。工具链、XNU、内核集合和运行脚本已经变成 `beringia` 的子命令（迁移第 5、6 步），产物构建变成 `cargo xtask artifacts`（第 9 步） |
| `tools/` | GPL-2.0-only、BSD-3-Clause（`tools/kc`） | 预链接内核、磁盘、调试、性能、输入、网络以及 macOS 内部用的工具 |
| `tests/` | GPL-2.0-only | 测试和记录下来的结果 |
| `docs/` | GPL-2.0-only（图片见 [NOTICE.md](../../NOTICE.md)） | 设计、计划、ADR、安装指南、研究记录 |

还不是 Rust 的部分按[迁移计划](../superpowers/plans/2026-12-13-rust-migration.md)的顺序迁移；`native/` 和 `patches/`
放的是各平台要求用其他语言写的东西。

跨许可证边界共享的接口头文件（`native/linux/host/include/beringia/host.h`、`native/include/beringia/abi.h`）是 MIT
许可。每个源文件都带 `SPDX-License-Identifier`；见 [LICENSE](../../LICENSE) 和 [NOTICE.md](../../NOTICE.md)。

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
