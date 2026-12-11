<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 一键安装与图形界面（Beringia Launcher）Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 新用户下载一个 Windows 安装程序，跟着图形向导走完，就能看到 macOS 桌面；之后在同一个界面里改参数、启动、停止、导出诊断信息，全程不开终端。

**Architecture:** 三层，每层只和相邻一层说话。（1）Windows 上的图形程序 `Beringia.exe`：向导、设置、启动与停止，它自己不懂 Beringia 的内部，只调用下一层。（2）WSL 里的一条命令 `beringia`（现有的 `tools/beringia/beringia` 扩展而来）：体检、配置、准备、启动、停止、状态，全部有 `--json` 输出；它是唯一的控制面，图形界面和命令行用户用的是同一套。（3）预编译的运行时包：一个专用的 WSL 发行版，里面是我们自己的全部二进制。苹果的东西不进任何包，由第二层在用户自己的机器上取得和生成。

**Tech Stack:** Python 3 标准库（控制命令，与现有 `tools/beringia/beringia` 一致）；C#/.NET 8 WinForms 自包含单文件（图形程序，见决定 D1）；GitHub Actions（发行）；现有的 shell 脚本作为各步骤的实现。

**Spec:** 没有单独的规格文档；本文件的“现状”“边界”“决定”三节就是规格。动工前第 0 阶段的决定与调研结果要补写进来，后面各阶段各立一份细化计划。

状态：2026-12-09 起草，同日用户对 D1–D6 和排期作了决定（见“用户的决定”），未动工。文中标“未核实”的都是没有证据的判断，不能当事实引用。

---

## 现状：新用户今天要做什么

README 的快速上手是六步，全部在终端里：克隆源码；自己编译 WSL2 内核并改 `.wslconfig`；准备 macOS 文件、KDK 和 DSMOS 密钥；编译工具链、XNU、kernel collection 和 GPU 产物；制作系统镜像（约 15 分钟）；运行。逐项看哪里挡住了“一键”：

| 环节 | 现在怎么做 | 证据 | 挡住一键的原因 |
|---|---|---|---|
| WSL2 内核 | 按正在运行的版本和配置重新编译微软的内核（外加 `KALLSYMS_ALL`），模块对着它构建，再让 WSL 启动这个内核 | `scripts/host/wsl-kernel.sh:3`、`docs/setup/wsl2.md:9` | 要编译内核；内核对所有 WSL 发行版生效，不只是 Beringia |
| 内存预留 | `.wslconfig` 的 `kernelCommandLine` 里用 `memmap=` 给 XNU 留 7 GiB，还带 `nopti ibt=off nmi_watchdog=0` | `docs/setup/wsl2.md:29` | 数值要按本机内存布局算（`scripts/host/wslconfig.sh`）；改完要重启 WSL；同样对所有发行版生效 |
| macOS 文件 | `scripts/assets/ota.py` 从苹果的 CDN 取 OTA 包里的文件（`sources.json` 里有 `25A353-full`、`25A353-intel`） | `scripts/assets/ota.py:3` | 已能自动取，只是没有进度和断点续传的统一入口 |
| KDK | 构建用它的头文件，kernel collection 用它里面苹果的 kext | `docs/setup/macos-assets.md:15` | 苹果的下载页要登录（未核实是否有免登录来源）；不能随包分发 |
| DSMOS 密钥 | 用户从自己的 Intel Mac 读出 64 个字符，放进文件，`BERINGIA_OSK_FILE` 指向它 | `docs/setup/macos-assets.md:24` | 属于苹果，只能用户自备；没有它 macOS 起不来 |
| XNU 与 kernel collection | 用苹果公开的源码编译 XNU；把 Beringia 的 kext 和苹果的 kext 链接成预链接内核 | `scripts/kc/build-full.sh:3` | 要先装交叉工具链；产物含苹果的 kext，不能分发，只能在用户机器上链接 |
| 系统镜像 | `build-container.sh` 拼出 APFS 容器，`warm-golden.sh` 启动并登录一次 | `docs/usage.md:170`、`docs/adr/0013-warm-golden.md` | 两条要 root 的命令，没有进度，失败后要懂内部才能重来 |
| 参数 | 环境变量和 `local.env`（`scripts/lib/env.sh`） | `scripts/lib/env.sh:12` | 没有面向用户的配置文件，更没有界面 |
| 启动与显示 | `sudo scripts/run/desktop.sh`；窗口是一个 Wayland 程序，经 WSLg 出现在 Windows 桌面上 | `scripts/run/desktop.sh:9`、`tools/viewer/viewer.c` | 这一步本身已经是一条命令，只缺一个按钮 |
| 发行 | 仓库只有构建和检查两个 CI 工作流，没有发行工作流，也没有任何预编译包 | `.github/workflows/build.yml`、`.github/workflows/ci.yml` | 没有可下载的东西 |

## 边界：“一键”能做到哪里

先把话说清楚，免得计划写成做不到的承诺：

1. **苹果的东西永远由用户自备。** macOS 文件可以由程序在用户机器上从苹果的服务器下载；KDK 和 DSMOS 密钥要用户自己提供。所以最终形态是“一个安装程序加一个向导”，向导里最少还有三处要用户动手：给出 KDK 文件、填入密钥、同意修改 WSL 配置。没有 Intel Mac 的用户过不了密钥这一步，项目不提供也不指引其他获取途径。
2. **第一次安装不会是几秒钟。** 要下载 macOS 文件、链接 kernel collection、制作并预热镜像（仅预热一步就约 15 分钟）。总时间和磁盘占用没有测过（调研 I4）。之后每次启动才是一个按钮：桌面可用约 27–29 秒（4 个 CPU，run `20261209-122627`）。
3. **装 Beringia 会改动整个 WSL，不只是它自己。** 今天的做法要换内核、留出 7 GiB 内存、关掉 `pti` 和 `ibt`，这些对用户的其他发行版和 Docker Desktop 同样生效。安装程序必须在动手前讲明、备份、可还原。第 0 阶段的调研 I1、I3 的目的就是把这些改动减到最少，这是比做界面更根本的事。
4. **现在的安全姿态要在界面里明示。** AMFI 关闭、SIP 部分关闭（`docs/current-issues.md`）；测试账号的密码是公开的。客户版的向导要让用户自己设密码。
5. **支持范围以测过的为准。** 测过的只有一台机器：Intel CPU、32 GiB 内存、RTX 3060 Ti、WSL2。AMD CPU、16 GiB 内存、其他显卡都未核实（调研 I5）。

## 需要你决定的事（每条带推荐）

| | 问题 | 推荐 | 其他选项与代价 |
|---|---|---|---|
| D1 | 图形程序用什么写 | C#/.NET 8 WinForms，自包含单文件 exe。它要做的多是 Windows 本地的事（提权、改 `.wslconfig`、重启 WSL、调用 `wsl.exe`），仓库的 Windows 侧已经在用 C# 和 PowerShell | Tauri（Rust + WebView2）：包小、界面好看，多一套前端技术栈。WSL 里起本地网页：最省事，但 WSL 停着的时候（改配置、重启）网页也没了，仍然需要一个 Windows 侧程序 |
| D2 | 预编译包里放什么 | 只放我们自己的代码和开源的第三方：Linux 模块、`beringia-gpud`、Mesa、viewer、工具、CPU Metal bundle、交叉工具链。XNU 内核和 kernel collection 在用户机器上生成 | 把用苹果开源代码编译出的 XNU 内核也放进包里，可以省掉用户机器上最长的一步编译；它用到 KDK 的头文件，能不能分发要先做许可证审查，审查前不做 |
| D3 | WSL 内核 | 先做调研 I1（能不能不换内核）。能，就不碰用户的内核；不能，发行包附带按微软对应 tag 编译的内核，安装时明示并可还原，同时按 GPL 提供源码 | 让用户自己编译内核（现状）：对新手不可接受 |
| D4 | 运行环境装在哪里 | 安装程序用 `wsl --import` 导入一个名为 `Beringia` 的专用发行版，不依赖也不改动用户已有的 Ubuntu | 装进用户现有的发行版：要处理各种版本和软件包差异 |
| D5 | 代码签名证书 | 正式对外发布前购买，否则 Windows 会对下载的 exe 弹 SmartScreen 警告；在那之前 README 里写明这个提示 | 不签名：新手多半会被警告劝退 |
| D6 | 用户数据是否持久 | 要，另立计划。现在每次运行都是 golden 镜像的快照，关机后改动全部丢弃（`scripts/run/desktop.sh:9`），这适合测试，不适合客户日常使用 | 维持现状并在界面里明示“不保存” |

### 用户的决定（2026-12-09）

| | 决定 |
|---|---|
| D1 | ~~C#/.NET 8，自包含单文件 exe~~ 2026-12-12 用户改为 Rust：客户端与 WSL 侧一套代码（[2026-12-12-image-builder.md](2026-12-12-image-builder.md) 的“用户的决定”）。本文件里写 C# 的地方（Tech Stack、Task 5、Task 7）待修订，动工前先改。 |
| D2 | 不分发。调研 I6 的结论：KDK 的任何部分都不能分发，而现在的 XNU 内核编进了 14 个 KDK 头文件。用户据此决定 XNU 内核和 kernel collection 一律在用户机器上生成，不再为预编译寻找其他路径 |
| 真机实验 | 只批准“原版内核”一项临时修改 `.wslconfig`（I1）；去掉内核开关的实验不做；macOS 与 KDK 的许可问题由用户交律师，不在本计划内处理 |
| D3 | 先调研能否不换内核（I1），结论出来后再定是否随包附带内核 |
| D4 | 专用发行版 `Beringia` |
| D5 | 正式对外发布前购买代码签名证书；在那之前 README 写明 SmartScreen 提示 |
| D6 | 要持久的用户数据，另立计划，与第 4 阶段同期 |
| 排期 | 第 0、1 阶段排在最前：额度恢复后立刻开始，其他待办顺延 |

## 第 0 阶段：调研（结果决定后面的范围，先做）

进展与证据：[docs/research/2026-12-09-launcher-phase0.md](../../research/2026-12-09-launcher-phase0.md)（2026-12-12：I1、I2、I6 完成，I1 的真机实验通过，run `20261212-031326`；I3 只有离线部分；I4、I5 未开始）。Task 3 在真机上通过（见该任务）。

- [x] **I1 能不能不换内核。** 读 `host/` 里对 `KALLSYMS_ALL` 的依赖和所有靠符号查找得到的内核符号，列出清单；试验：对着微软 tag 和原配置编出的模块，能否在微软发布的原版内核上加载（`Module.symvers`、vermagic）。产出：结论写入新的 ADR 0014，带 file:line 和试验的 run 证据。
- [ ] **I2 KDK 能不能从向导里消失。** 把 `scripts/kc/full-system.kexts` 列出的每个 kext 与 OTA 包里的同名 kext 对比（是否存在、是否同一构建）。若 OTA 里都有，kernel collection 就不再需要 KDK，用户少一处手工步骤；头文件的需要另行确认。
- [ ] **I3 把对整个 WSL 的改动减到最少。** （a）用一次真实开机验证 ADR 0007（`docs/adr/0007-ram-from-cma.md`，状态是“已实现，未经开机验证”）：成立的话高端 4 GiB 不必永久预留。（b）逐个确认 `nopti`、`ibt=off`、`nmi_watchdog=0` 是否仍然必需：读 `host/arch/x86_64/` 的代码给出依据，能去掉的去掉，去不掉的写明原因。
- [ ] **I4 第一次安装的账。** 在一台干净的机器（或干净的发行版）上按现有文档走一遍，记录每一步的耗时、下载量、磁盘占用，写进 `docs/research/`。向导里的进度条和“还需要多少空间”都要用这些数字。
- [ ] **I6 能分发什么（D2）。** 读 KDK 安装包所附的许可协议和 XNU 源码的 APSL 2.0 全文，逐条回答：（a）KDK 里的文件（kext、头文件）能否再分发；（b）用 KDK 头文件编译出的 XNU 内核二进制能否分发；（c）只用公开源码、不用 KDK 头文件能否编出同样的内核。每个回答引用条款原文和出处。这是对条款的阅读，不是法律意见；结论是“可以分发”时，发布前仍请用户找律师确认。
- [ ] **I5 支持范围。** 找外部测试者在 AMD CPU、16 GiB 内存、非 NVIDIA 显卡的机器上跑 `scripts/run/selftest.sh` 和一次开机，结果记入 `docs/current-issues.md`。

## 第 1 阶段：一条命令的控制面（没有界面也能用）

做完这一阶段，已经装好环境的人只需要 `beringia start`；图形界面之后只是给它套一层壳。

### Task 1: 一个配置文件

**Files:** 新建 `tools/beringia/config.py`、`tests/tools/test_beringia_config.py`、`docs/config.md`；修改 `tools/beringia/beringia`、`scripts/lib/env.sh`。

**Interfaces（后面各 Task 都用）:**
- 文件位置 `~/.config/beringia/config.toml`；开发者的 `local.env` 保留，只管构建路径。
- 键：`cpus`（1–64）、`memory.low_gib`、`memory.high_gib`、`display.path`（`gpu` 或 `software`）、`display.width`、`display.height`、`network.enabled`、`share.windows_dir`、`boot.verbose`、`instance`（0 或 1）、`paths.assets`、`paths.kdk`、`paths.osk_file`。
- `beringia config show --json`、`beringia config get KEY`、`beringia config set KEY VALUE`；非法的键或值返回退出码 2，并在 stderr 说明合法范围。
- `scripts/lib/env.sh` 从这个文件取用户参数，成为唯一来源；每个键对应的现有变量在 `docs/config.md` 里列表说明。

- [ ] 测试：默认值、每个键的边界值、非法值被拒绝、文件不存在时的行为、`paths.osk_file` 的内容任何情况下都不出现在输出里。
- [ ] 实现并让 `scripts/run/desktop.sh` 改用它；分辨率和 CPU 数今天分别由什么参数控制，先读代码确认（未核实），写进 `docs/config.md`。

### Task 2: 体检 `beringia doctor`

**Files:** 新建 `tools/beringia/doctor.py`、`tests/tools/test_beringia_doctor.py`。

**Interfaces:** `beringia doctor --json` 输出一个数组，每项 `{"id", "state": "ok"|"warn"|"fail", "detail", "fix"}`；`fix` 是可以直接交给用户或界面按钮的动作名。有任何 `fail` 时退出码 1。

检查项：是否 WSL2 及其版本；正在运行的内核是否与已安装的模块匹配；内存预留是否生效（`/proc/iomem`）；`/dev/dxg` 与显卡；WSLg 是否可用；磁盘剩余空间（阈值取 I4 的数字）；macOS 文件是否齐全且哈希正确；KDK 版本是否是 25A353；密钥文件是否存在且是 64 个字符（只查格式，不输出内容）；golden 镜像是否存在且通过 `tools/disk/warm-check.py`。

- [ ] 测试：每个检查项用伪造的输入各走一遍 ok 和 fail。
- [ ] 实现。

### Task 3: 启动、停止、状态

**Files:** 修改 `tools/beringia/beringia`、`scripts/run/desktop.sh`；新建 `tests/tools/test_beringia_run.py`。

**Interfaces:** `beringia start [--json]`、`beringia stop`、`beringia status --json`。`start --json` 每行输出一个事件 `{"phase", "state", "t"}`，`phase` 依次为 `modules`、`kernel`、`windowserver`、`login`、`desktop`（取自现有开机时间线的里程碑）；失败时最后一行带 `"error"` 和指向 `docs/debugging.md` 对应小节的 `"help"`。`status` 返回 `stopped`、`starting`、`running`、`stopping` 之一和 run id。

- [x] 测试（不需要 macOS）：事件格式、重复 `start` 被拒绝、`stop` 在没有运行时返回成功。`tests/tools/test_beringia_run.py`、`tests/tools/test_beringia_phases.py`。
- [x] 实现；用一次真实开机验证事件顺序，run id 记入本计划。run `20261212-041733`（`start --json` 的五个事件按序、启动中与运行时的 `status`、第二次 `start` 被拒、`stop`）；阶段时间对照日志时间线的 run `20261212-043157`。

2026-12-12 的改动（合入时的初版在开机结束后一次打印五个阶段，不是进度）：

- 阶段由 `tools/beringia/phases.py` 在到达时报告：`modules`、`kernel` 从 Linux 一侧看（`/proc/modules`；`host/chan.c` 统计 macOS 一端的 host call，通道驱动启动时会探测一次），`windowserver`、`login`、`desktop` 经控制台通道问 macOS。没有信号的阶段不报告；开机没到桌面，`start` 以没到达的那个阶段结束。
- 用户决定（2026-12-12）：客户入口把通道守护进程 `beringia-chand` 装进运行快照。此前只有测试入口装它，客户入口上通道的 macOS 一端没人应答，`beringia exec`、`console` 也不能用。
- 真机上查出并修掉的三处：`runuser`、`wsl -u` 的会话没有 `XDG_RUNTIME_DIR`，通道复用器的 socket 没处放（`boot.sh` 现在为工作树属主建目录）；守护进程在 launchd 的默认资源限制下，登录后一分钟内一轮查询要等 30 秒（改为交互型任务）；“登录”的判据把空结果也当成已登录（改为用户账号的 uid）。
- `phase` 仍是五个，`state` 只有 `done` 和 `failed`（初版的 `running` 事件取消：下一个阶段在进行中，由调用方自己推出）。`windowserver` 要等 launchd 启动守护进程（开机 12–17 秒）才报得出，比实际晚几秒。

## 第 2 阶段：能下载的东西

### Task 4: 运行时包与发行工作流

**Files:** 新建 `scripts/release/bundle.sh`、`.github/workflows/release.yml`、`docs/release.md`、`docs/adr/0014-distribution.md`。

- 产物：`beringia-runtime-<版本>-wsl<内核版本>.tar.zst`（可直接 `wsl --import` 的发行版根文件系统，含模块、`beringia-gpud`、Mesa、viewer、工具、CPU Metal bundle、交叉工具链、`beringia` 命令）；`SHA256SUMS`；第三方许可证与源码获取说明。
- 模块必须与内核版本一一对应，所以每个受支持的 WSL 内核版本出一个包；`doctor` 发现内核变了（Windows 更新会升级 WSL 内核）就提示取对应的包。
- 包里不得有任何苹果的文件：`bundle.sh` 打包后用仓库现有的检查扫一遍，发现即失败。
- [ ] 测试：CI 里导入产物并运行 `beringia doctor --json`、`beringia config show`。GitHub 的托管机器不是 WSL，加载不了模块；真正的 `selftest` 需要一台自托管的 Windows 机器，在那之前这是一个明示的缺口。

### Task 5: Windows 侧的主机准备

**Files:** 新建 `tools/launcher/HostSetup/`（C# 类库，图形程序和命令行安装脚本共用）、`scripts/host/install.ps1`、`tests/launcher/`。

职责：检查虚拟化与 WSL 是否已装、版本是否够；导入 `Beringia` 发行版；修改 `.wslconfig`：先备份，只合并自己的键，不覆盖用户已有的设置，把改动前后对比给用户看并取得同意；重启 WSL；确认预留生效。卸载时按备份还原。

- [ ] 测试：`.wslconfig` 不存在、已有用户自己的 `kernelCommandLine`、已有 `memory=` 上限小于所需、上次安装留下的键，四种情况下合并与还原的结果。
- [ ] `install.ps1`：不用图形界面也能完成同样的事，给愿意用命令行的人和自动化测试用。

## 第 3 阶段：准备过程自动化

### Task 6: `beringia setup`，可续做的步骤

**Files:** 新建 `tools/beringia/setup.py`、`tests/tools/test_beringia_setup.py`；修改 `scripts/assets/ota.py`（进度输出）。

**Interfaces:** `beringia setup --json [--only STEP]`，每行一个事件 `{"step", "state": "running"|"done"|"skipped"|"failed", "progress": 0..1, "message"}`。步骤依次为 `assets.fetch`、`kdk.import`、`key.check`、`kc.link`、`image.build`、`image.warm`；D2 维持推荐时前面还有 `xnu.build`。每步完成后写标记（输入的哈希加产物的哈希），再次运行时输入没变就 `skipped`。

- [ ] 测试：中途杀掉后重跑从断点继续；输入变了会重做；KDK 版本不对、密钥格式不对时在对应步骤失败并说明原因。
- [ ] 每一步只是包装现有脚本，不重写其逻辑；包装时发现脚本默认“操作的人是开发者”的地方（交互提示、写死的路径），在脚本里改掉。

## 第 4 阶段：图形界面

### Task 7: `Beringia.exe`

**Files:** 新建 `tools/launcher/Beringia.Launcher/`（C#）、`.github/workflows/release.yml` 里的构建步骤、`docs/launcher.md`。

界面只通过 `wsl.exe -d Beringia -u root -- beringia --json …` 和 Task 5 的类库做事，自己不实现任何 Beringia 逻辑。页面：

1. **体检**：显示 `doctor` 的每一项，不通过的带一个“修复”按钮。
2. **主机准备**：说明将对 WSL 做的改动、影响范围、如何还原；确认后执行并重启 WSL。
3. **macOS 材料**：下载进度；选择 KDK 文件；填写密钥（输入框不回显，不进日志）；设置 macOS 账号密码。
4. **构建**：`setup` 各步骤的进度和预计剩余时间，可暂停、可续做。
5. **主页**：启动与停止、开机进度（Task 3 的事件）、当前状态。
6. **设置**：Task 1 的每个键一个控件；需要重启 WSL 才生效的（内存）单独标出。
7. **帮助**：查看日志、导出诊断包（Task 8）、打开文档。

- [ ] 测试：用一个假的 `beringia`（按脚本输出事件）驱动界面的每个页面和每种失败。
- [ ] 中英文界面。

### Task 8: 诊断包 `beringia report`

**Files:** 新建 `tools/beringia/report.py`、`tests/tools/test_beringia_report.py`。

收集 `doctor` 输出、配置、最近一次 run 的日志摘要、版本信息，打成一个压缩包供用户提交 issue。

- [ ] 测试：密钥、苹果的二进制、用户主目录下的无关文件都不在包里。

## 第 5 阶段：对外发布前

- [ ] **Task 9 干净机器验收。** 一台没装过任何相关东西的 Windows 11 机器，由一个没看过仓库的人只凭 README 和安装程序走到 macOS 桌面；记录每一步耗时、卡住的地方、问过的问题。通过标准：不打开终端；手工输入不超过边界第 1 条列的三处；任何失败界面上都有原因和下一步。
- [ ] **Task 10 文档。** README 的快速上手改为“下载、运行安装程序”；现在的六步移到给开发者的文档里；`docs/current-issues.md` 里“系统镜像仍靠手工制作”一条关闭。
- [ ] **Task 11 签名与更新。** 按 D5 签名；程序启动时检查新版本，运行时包与图形程序版本不配时提示。
- [ ] **Task 12 卸载。** 还原 `.wslconfig`、注销 `Beringia` 发行版、删除下载的材料前逐项询问。

## Review Focus

最可能让真实用户出事、而单个 Task 的测试容易漏掉的五种情况：

1. 用户的 `.wslconfig` 里已有自己的设置，安装把它覆盖了，或者卸载没还原干净（Task 5 的四种情况测试）。
2. 用户的其他发行版或 Docker Desktop 因为换了内核、少了 7 GiB 内存而出问题，却不知道是 Beringia 造成的（Task 7 第 2 页的说明；调研 I1、I3）。
3. Windows 更新升级了 WSL 内核，模块加载失败，用户只看到“启动不了”（Task 2 的内核匹配检查；Task 4 按内核版本出包）。
4. 下载或构建中途断电、断网、合上笔记本，重来时从头开始或卡在半成品上（Task 6 的续做测试）。
5. KDK 版本不对或密钥填错，要等十几分钟后开机失败才知道（Task 2、Task 6 在最早的步骤就检查）。

## 先后顺序与依赖

按用户 2026-12-09 的决定，第 0、1 阶段是下一项工作。第 0 阶段的 I1、I3、I6 先做：它们决定安装程序要对用户的 WSL 改多少，直接改变 Task 4、5、7 的范围。第 1 阶段不依赖任何决定，可以立刻开始。第 2 到第 4 阶段依次依赖前一阶段的接口。D6（数据持久）不在本计划内，但它决定产品对客户是否可用，应当与第 4 阶段同期立项。
