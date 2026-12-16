<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 独立窗口：macOS 的每个窗口是一个 Windows 窗口 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** macOS 应用的每个窗口在 Windows 桌面上是一个独立的 Windows 窗口：有自己的任务栏按钮和 Alt-Tab 项，能点、能打字、能移动、缩放、最小化和关闭，像 WSLg 对 Linux 应用那样；整屏桌面（现在的 viewer）保留为另一种模式。

**Architecture:** 四段，前三段已有代码（Route C V1），第四段是新的。（1）macOS 里的捕获程序按窗口取帧，经专用的 capture ring 交给 WSL 里的 `beringia-gpud`；（2）gpud 维护“每个窗口一个 surface”的表，经 viewer-link v2 交给 WSLg 系统发行版里的 relay，relay 写进 Windows 能映射的共享 section；（3）Windows 上的 presenter 为每个 surface 建一个 Win32 + D3D11 窗口；（4）一条控制通路把窗口的元数据（标题、应用、位置、层级）和操作（激活、移动、缩放、关闭）在两边之间同步，macOS 一端是一个登录会话里的代理程序，由控制台通道（`beringia-chand`）启动和指挥。

**Tech Stack:** Objective-C（macOS 里的捕获与窗口代理）、C（gpud、viewer-link、relay）、C++/Win32/D3D11（presenter 与窗口管理）、Python 3 标准库（测试与入口）；逆向语料只读参考，不进 git。

**Spec:** 没有单独的规格文档。本文件的“已有的”“已知的障碍”“未决的设计”三节就是规格；第 0 阶段的调研结果和用户的决定要补写进来，第 2 阶段起各立一份细化计划。Route C V1 的设计与验收定义沿用：[2026-12-05-route-c-v1.md](2026-12-05-route-c-v1.md)、`docs/research/2026-12-05-route-c-v1-acceptance.md`。

状态：2026-12-12 起草（用户当天要求“独立窗口也单独写一份计划”）。2026-12-13 第 0 阶段做了两次开机，结果在 `docs/research/2026-12-13-seamless-windows-phase0.md`：capture-agent 修好后 36 帧/秒（目标 55），捕获占 WindowServer 主线程约 11%；WindowServer 给窗口纹理的标注不经过我们的设备；辅助功能 API 能置前（150 ms）、移动、最小化。文中标“未核实”的都是没有证据的判断，不能当事实引用。

2026-12-15：第 1 阶段的无边界模式完成并验收（[2026-12-13-borderless-windows.md](2026-12-13-borderless-windows.md)，方案 B：旁边一块和 Windows 屏一样大的显示器 2，拖出桌面窗口的窗口搬过去；`tests/acceptance/seamless.sh` 8/8，runq `20261215-011253`，显示器 2 每秒 119 帧）。纯独立窗口模式的窗口还没有内容：显示器 2 成为主显示器后，WindowServer 不再在我们的设备上画它（`docs/current-issues.md`）。

---

## 已有的

| 段 | 文件 | 状态与证据 |
|---|---|---|
| 按窗口捕获 | `tools/macos/beringia-capture.m`：ScreenCaptureKit，每个窗口一个 SCStream，最多 16 个 | 本机单元阶段通过；真机 gate 没跑过 |
| capture ring | `gpu/remote/capture.h`、`capture_ring.c`；`BERINGIA_GPU_OPEN_CAPTURE`（`xnu/include/beringia/abi.h`、`host/gpu.c`） | 同上（`capture-ring`、`capture-chain` 阶段，1080p 100.5 fps，无 macOS） |
| surface 表 | `gpu/remote/capture_surface.c`：每 surface 两槽、epoch、ACK、500 ms STALLED | 同上（`capture-surface`） |
| 帧总线 | `gpu/remote/viewer_link2.c`；`tools/winview/vail_relay2.c`、`vail_pool_v2.h` | 同上（`viewer-link2`、`vail-relay2`） |
| Windows 窗口 | `tools/winview/presenter_v2.cpp`、`window_manager.cpp`、`input_bridge.cpp` | 同上（`vail2-present`：每 surface 一个窗口，Present 后 ACK） |
| 控制通路的底座 | 控制台通道：`kexts/BeringiaChannel`、`tools/beringia/chand.c`、`tools/beringia/beringia` | 2026-12-12 起客户入口 `scripts/run/desktop.sh` 把 `beringia-chand` 装进运行快照（用户的决定） |

Route C V1 的全部真机 gate（capture-probe、capture-agent、capture-presenter、30 分钟的 capture-soak）都还是 PENDING：`docs/research/2026-12-05-route-c-update.md:3`、`docs/superpowers/plans/INDEX.md` 的“对勾的偏差”。本机的六个阶段只证明各段的协议和状态机，不证明 macOS 里的任何一步。

## 已知的障碍

1. **捕获速率不够。** 显示路径验收测试 的窗口捕获是 26.8–37.8 帧/秒，验收线是 55（`docs/current-issues.md` 的 “Display smoothness” 一行；run `20261209-115515`、`20261209-120701`）。瓶颈在 WindowServer 的主线程，采样里窗口捕获本身占 1,909 个样本中的 464 个。这是第一道 go/no-go。
2. **零拷贝不可用。** 这台机器的主机回报 `is_vail_supported=0`，并拒绝 `ShareWithHost`（`docs/research/2026-12-06-vail-recheck.md`）。现有链路走共享内存里的 CPU 帧：一帧 1080p BGRA 是 8,294,400 字节，一个窗口 60 帧/秒就是每秒约 498 MB 的拷贝，要经过 macOS、gpud、relay、presenter 几次。
3. **输入是整屏的。** V1 的输入是“全局 HID”：事件写进 `/dev/beringia-input`，由 macOS 自己当前的焦点窗口接收；在 Windows 上点一个被遮住的窗口，点到的是 macOS 里叠在上面的那个窗口（验收文档第 5 节 “Modes and input”）。
4. **窗口管理没有同步。** V1 里 Windows 窗口的位置是固定的层叠，不是 macOS 窗口的位置；`WM_CLOSE` 只隐藏 Windows 窗口，关不掉 macOS 的窗口；缩放不传给 macOS（同上，“Close and eviction”）。
5. **显示假设是固定的。** 1920×1080、点与像素 1:1；Retina、其他分辨率、多显示器都没有处理（同上，“Display assumption”）。
6. **权限提示没走过。** 捕获要“屏幕录制”权限。产品路径是系统弹窗（`CGRequestScreenCaptureAccess`），这条路径从没跑过；测试用的是按路径预置授权（`tools/disk/tcc-grant.py`），不能用于客户镜像。控制别的应用的窗口还要“辅助功能”权限（未核实：所选的窗口控制方式是否需要它）。
7. **菜单栏、Dock、桌面不属于任何应用窗口。** V1 明确不做（同上，“Not in V1”）。

## 未决的设计（第 0 阶段调研后问用户）

- **帧从哪里来。** 三个候选：
  - S1 ScreenCaptureKit（现有；公开 API；要权限弹窗；占 WindowServer 的主线程）。
  - S2 私有的捕获接口（Route C 计划里的 C2 `SLContentStream`、C3 `WSCaptureStream`；未核实它们是否更快、是否要权限）。
  - S3 不捕获：WindowServer 合成每个窗口时用到的纹理，本来就经过我们的远程 Metal 设备（`beringia_metal=2`）。如果能在那里认出“哪张纹理是哪个窗口的内容”，就不需要在 macOS 里再抓一遍，也没有权限弹窗。未核实：WindowServer 是否把每个窗口的内容作为单独的纹理交给 Metal、纹理与窗口号之间有没有可读的对应。
- **窗口怎么控制。** 公开的辅助功能 API（`AXUIElement`：位置、大小、最小化、关闭、置前；要“辅助功能”权限）还是 SkyLight 的私有调用。
- **菜单栏放哪里。** 候选：贴在 Windows 屏幕顶端的一条独立窗口；跟着活动窗口走；不显示而由 Windows 一侧重画。
- **两种模式的关系。** 整屏桌面和独立窗口是互斥的两种模式，还是能同时开。
- **目标帧率。** V1 定的是普通窗口 60、最前的应用 120。

## Global Constraints

- 苹果的二进制、反编译伪代码、dump、日志、构建产物不进 git；写参数前先读逆向语料或内核源码并写明 file:line。
- 用 KDK 构建的东西不分发（发行计划的决定 D2）；装进客户 macOS 的程序由用户机器上的 `beringia setup` 构建。
- 整屏路径不能退步：每个阶段的验收都带整屏的现行指标（display acceptance gate、`tests/e2e/chrome-desktop.sh`）。
- 每次真机 run 走队列（`r0/runq.sh`），证据按 run 存放；状态陈述引用 run id、提交或 file:line。
- 权限（用户 2026-12-13）：窗口代理的“辅助功能”权限在构建镜像时按 MDM 下发权限的方式预先授予，客户选“独立窗口”模式即视为同意，不弹窗；帧来源不用“屏幕录制”权限（GPU 层取帧）。按路径预置的其他授权只用于测试镜像。
- 有界：surface 数、槽、队列都有上限，超限计数并丢弃，不无限排队（沿用 V1 的 16 个 surface、每 surface 两槽）。

## Review Focus

- **被遮住的窗口**：macOS 里被别的窗口盖住的窗口，Windows 上仍要显示它自己的完整内容；点击它，事件必须到它而不是盖在它上面的窗口。
- **窗口消失的各种方式**：应用退出、崩溃、窗口关闭、最小化、切到别的 Space；每一种之后 Windows 窗口都要在有界时间内消失或变为最小化，不留下停在最后一帧的窗口。
- **权限被拒绝或中途撤销**：用户在弹窗里点了“不允许”，或之后在系统设置里关掉；要有明确的提示和退回整屏模式的路，不能是黑窗口。
- **大小不一致的瞬间**：用户在 Windows 上拖动缩放时，macOS 窗口还没跟上；不能出现撕裂、错位的输入坐标，或缩放事件的来回振荡。
- **非窗口的界面**：菜单、弹出框、工具提示、sheet、拖放时的拖影；它们是独立的 surface，位置相对父窗口，不能各自得到任务栏按钮。

---

## 第 0 阶段：调研与真机现状（不改产品代码）

产出一份调研记录（放在 `docs/research/`，文件名用完成那天的日期加 `seamless-windows-phase0`），每个结论带证据；然后把“未决的设计”逐项问用户。

### Task 0.1: Route C V1 的真机现状

**Files:** 新建上面说的调研记录；不改代码。

- [ ] 在现在的 main 上按验收文档第 4 节跑 P2（一个窗口：捕获程序 + gpud）和 P3（两个窗口：relay + presenter），各一次，记下 run id 和每一项的实测值（`CAPTURE surfaces=`、每 surface 的帧率、`dropped=`、整屏帧率）。这两个 gate 从没跑过；本任务只记录结果，不修。
- [ ] 记下每一处失败的原始输出和它所在的段（macOS 里、gpud、relay、presenter）。

### Task 0.2: 帧的来源

**Files:** 同上。

- [ ] S1 的代价：用显示路径验收测试的 `windowserver-sample.txt` 和一次不开捕获的对照 run，量出捕获让 WindowServer 的每帧多花多少时间。
- [ ] S3 是否可行：读 `SkyLight`、`QuartzCore`、`CoreDisplay`、`WindowServer` 的反编译（`/home/solar/beringia-work/analysis/ghidra-dump/<Component>/index.txt` → `.c`），回答两个问题并写明 file:line：WindowServer 合成一帧时，每个窗口的内容是不是一张单独的纹理（IOSurface）；从纹理到窗口号有没有可读的对应。再用远程 Metal 设备的 trace（`dc10f4d` 加的调试手段）在一次真机 run 里核对：打开两个已知大小的窗口，看是否出现两张对应大小、随窗口内容变化的纹理。
- [ ] S2：只读反编译，回答 `SLContentStream`、`WSCaptureStream` 是否绕过权限检查、是否少一次拷贝；不在真机上调用私有接口。

### Task 0.3: 窗口的元数据与控制

**Files:** 同上。

- [ ] 列出同步一个窗口需要的字段（窗口号、所属应用与图标、标题、位置与大小、层级、是否最小化、父窗口、是否有阴影与透明）和每个字段在公开 API 里的来源（`CGWindowListCopyWindowInfo`、`SCShareableContent`、`AXUIElement`、`NSWorkspace`）。
- [ ] 用现有的 `tools/macos/windowlist.c` 在真机上取一次打开 Finder、Safari、一个菜单、一个 sheet 时的窗口列表，确认菜单和 sheet 以什么层级和父子关系出现。
- [ ] 写一个只读的试验程序，用 `AXUIElement` 对另一个应用的窗口做“置前、移动、缩放、最小化、关闭”，记录每一步是否成功、要哪种权限、弹什么窗。试验程序放 `tools/macos/`，不进客户镜像。

### Task 0.4: 输入的目标

**Files:** 同上。

- [ ] 回答：在 Windows 上点一个窗口时，要让 macOS 里对应的窗口先到最前，再送事件，这个“先置前”要多久；键盘事件在置前完成之前到达会不会进错窗口。用 Task 0.3 的试验程序加 `beringia input`（原 `tools/input/inject.py`）测。
- [ ] 读 `host/input.c` 和 `kexts/BeringiaInput`，写明现在的事件格式能不能带“目标窗口”，不能的话最小的改动是什么。

### Task 0.5: 数据量与拷贝次数

**Files:** 同上。

- [ ] 数清一帧从 macOS 的 IOSurface 到 Windows 的交换链一共拷贝几次、各在哪个文件的哪一行；按 4 个窗口、各 60 帧/秒估算每秒字节数，对照 capture-chain 阶段量到的吞吐。
- [ ] 评估脏矩形（`struct capture_frame_meta` 已有 `dirty_x/y/w/h`）能省多少：用 Task 0.1 的 run 统计实际的脏区面积比例。

### Task 0.6: 问用户

- [ ] 把“未决的设计”五项连同调研结论，用提问框逐项问用户；答案写进本文件的“用户的决定”一节。此前不开始第 1 阶段。

## 第 1 阶段：只看不点的独立窗口

打开两个应用，各自的窗口出现在 Windows 桌面上，内容实时，窗口关闭后消失。没有输入，位置不同步。

- [ ] 按第 0 阶段选定的帧来源，让 Route C 的 capture-probe、capture-agent、capture-presenter 在真机上通过（验收文档第 4 节的数值不放宽）；选定 S3 时，capture-probe、capture-agent 的定义要相应改写，并先经用户同意。
- [ ] 每个 Windows 窗口带上 macOS 窗口的标题和应用图标（任务栏、Alt-Tab）。
- [ ] 入口：`scripts/run/desktop.sh` 之外加一种模式（配置项 `display.mode = desktop | windows`，`tools/beringia/config.py`），独立窗口模式下启动 relay 与 presenter 而不是整屏 viewer。
- [ ] 30 分钟 soak（验收文档的 capture-soak）通过。

验收：capture-probe、capture-agent、capture-presenter、capture-soak 的 run id 记入本文件；整屏的显示路径验收测试帧率不低于动工前。

## 第 2 阶段：输入与焦点

点哪个 Windows 窗口，事件就到哪个 macOS 窗口；键盘跟着 Windows 的焦点走。细化计划在第 0 阶段的 Task 0.4 之后另立。验收：两个互相遮住的窗口，轮流点击和打字 100 次，没有一次进错窗口。

## 第 3 阶段：窗口管理双向同步

在 Windows 上移动、缩放、最小化、关闭，macOS 的窗口跟着做；macOS 里应用自己改了窗口（程序缩放、全屏、关闭），Windows 窗口跟着变。细化计划在 Task 0.3 之后另立。验收：Review Focus 的“窗口消失的各种方式”“大小不一致的瞬间”各有一个自动测试。

## 第 4 阶段：不属于窗口的界面

菜单栏、Dock、菜单与弹出框、sheet、拖放、剪贴板。按用户对“菜单栏放哪里”的决定另立细化计划。

## 第 5 阶段：产品化

权限弹窗的引导（屏幕录制、辅助功能）、被拒绝后的提示与退回整屏、图形程序里的模式开关（发行计划的 `Beringia.exe`）、文档。验收：一台没用过 Beringia 的机器上，从安装到看见第一个独立窗口，不开终端。

---

## 用户的决定

2026-12-13，第 0 阶段的结果（`docs/research/2026-12-13-seamless-windows-phase0.md`）之后：

- **帧来源：先把 GPU 层取帧弄清楚**，再开始第 1 阶段；可行就直接用它，不先上 ScreenCaptureKit。下一步：逆向 SkyLight 里
  窗口与 surface、surface 与它前缓冲（`SLSGetSurfaceList`、`SLSGetSurfaceFrontBufferID`）的对应，开机核对前缓冲号是否就是
  WindowServer 在我们设备上建纹理用的 IOSurface 号。
- **窗口控制：公开的辅助功能 API，权限在镜像里预先授予**（MDM 下发权限的方式，用户问过“有没有不需要授权也不逆向的方案”后选定；
  另一个候选“用我们的虚拟鼠标点、拖标题栏”太脆弱）。
- **菜单栏：用户可以在配置里打开或关上**；打开时是屏幕顶端一条独立窗口（默认方案，用户没有提别的位置）。
- **两种模式：二选一，运行中可随时切换。**
- **帧率：第一版以 60 帧/秒验收，以后到 144。**
- 2026-12-13 补（工作顺序第 5、6 项之后）：GPU 层只拿得到“整窗一张画布”的窗口（TextEdit 有，计算器没有），
  ScreenCaptureKit 的链路已在真机上跑通到 Windows 窗口（23 帧/秒）。用户选**继续研究让每个窗口都有整窗画布**
  （逆向 WindowServer 的压平窗口机制），成了就完全不需要“屏幕录制”权限。
- 2026-12-13 再补：压平做得到但很贵（WindowServer 主线程空闲 86% → 14%）。用户提出**无边界**：macOS 桌面在极窄边框的
  Windows 窗口里，窗口拖出边界就成为 Windows 独立窗口，拖回来回到桌面。小验证通过（第二块虚拟显示器，工作顺序 6b）后，
  用户定：**无边界和纯独立窗口（不要桌面）两种都实现**，取代原来的“整屏和独立窗口二选一”。第 1 阶段的细化计划是
  [2026-12-13-borderless-windows.md](2026-12-13-borderless-windows.md)。

## 与其他计划的关系

- [2026-12-05-route-c-v1.md](2026-12-05-route-c-v1.md)：它没做完的真机 gate（capture-probe、capture-agent、capture-presenter、capture-soak、产品权限弹窗）由本计划的第 0、1 阶段接手。
- [2026-12-09-display-frame-rate.md](2026-12-09-display-frame-rate.md)：WindowServer 主线程的瓶颈是两份计划共同的；它的 Task 5–11 的结果直接影响本计划障碍 1。
- [2026-12-09-one-click-launcher.md](2026-12-09-one-click-launcher.md)：模式开关和权限引导落在它的图形程序里（本计划第 5 阶段）。
