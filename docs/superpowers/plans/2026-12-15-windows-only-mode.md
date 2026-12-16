<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 纯独立窗口模式（方案 A）Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `display.mode windows`：没有桌面窗口，macOS 的每个窗口都是一个 Windows 窗口，菜单栏和从它打开的菜单也在 Windows 上，画面走无边界模式已验收的显示器 2 路径。

**Architecture:** 采用 Q-B2 的方案 A（用户 2026-12-15）：显示器 1 仍是主显示器，排布与无边界模式相同（显示器 1 在 (0,0)，显示器 2 紧贴其右）。
- Windows 一侧把桌面窗口藏起来，以一个“名义上的桌面”（主显示器工作区左上角、显示器 1 大小乘以缩放）代替它做坐标换算；
- 代理把出现在显示器 1 上的普通窗口（layer 0）搬到显示器 2，搬到它在名义桌面上会出现的那个 Windows 位置；
- 代理另报显示器 1 上的菜单类窗口（菜单栏、状态项、菜单、弹出框），Windows 一侧把它们从显示器 1 的画面里切出来，和显示器 2 的窗口一样做成独立的 Windows 窗口。

现在的做法（显示器 2 当主显示器，`Arrangement::d2_main`）去掉：WindowServer 对主显示器换了一条画法，我们的设备拿不到画面（runq `20261215-011807`）。

**状态（2026-12-15）：** 完成。tmp/windows-only `def95ab`..`131112c`；验收 runq `20261215-081418`：整窗端到端 26 PASS，纯独立窗口全部 PASS（显示器 2 104.6 帧/秒），无边框那次开机因 gpud 在 dzn 里崩溃、重跑那次因窗口看不到 relay 的 surface 而未跑完（两者都与本计划的改动无关，见 `docs/current-issues.md`）。裁定见台账 `r0/scratchpad/sdd/2026-12-15-windows-only/progress.md`。

**Tech Stack:** Rust（`crates/displays`、`crates/displays-agent`、`crates/windows`、`crates/app`），`tests/acceptance/seamless.sh`。

**Spec:** `docs/superpowers/plans/2026-12-13-borderless-windows.md`（方案 B 的几何、Task 8 的验收项）；r0 `scratchpad/sdd/2026-12-14-gui-v1/questions.md` 的 Q-B2（方案 A）；
`docs/current-issues.md` 中 “The windows-only mode shows its windows without content” 一行；memory `seamless-windows-decisions`（菜单栏可开关，先 60 帧/秒验收）。

## Global Constraints

- 几何沿用方案 B：显示器 2 与 Windows 虚拟屏幕一样大并代表整个虚拟屏幕；`scale = dpi / 96`（`crates/displays/src/layout.rs:1-15`）。
- 先以 60 帧/秒验收（用户 2026-12-14）；显示器 2 的画面路径不改。
- `display.menubar shown|hidden` 照旧（`crates/core/src/config.rs`）；hidden 时不显示菜单栏本身，但已打开的菜单照常显示。
- 辅助功能仍按程序路径预授权（MDM 方式是工作顺序第 8 项，不在本计划）。
- 开发在 `tmp/windows-only`，每个任务后跑 `cargo test -p beringia-displays -p beringia-displays-agent -p beringia-windows -p beringia-app` 与两个平台的 clippy；合入前门控 `gates ok=1`。
- 开机只在 Task 5，一个排队任务里做完三种模式，并顺带跑[合并排查计划](2026-12-15-combined-investigations.md)第 1 节的被动采集（用户 2026-12-15：排查能合并的合并）。
- 用户在用实例时不编译、不跑门控（`r0/lessons.md` 2026-12-15）。提交信息不带协作行；按文件名 `git add`。

## Review Focus

1. 显示器 1 上弹出的提醒框、保存面板（layer 0，不是窗口的附属 sheet）：应当和普通窗口一样被搬到显示器 2——Task 2 的 `an_alert_on_display_1_is_carried_too`。
2. Windows 的副显示器在主显示器左边（虚拟屏幕原点为负）：名义桌面仍在主显示器工作区，搬过去的位置落在主显示器上——Task 1 的 `a_left_secondary_monitor_keeps_the_notional_desktop_on_the_primary`。
3. 菜单靠近屏幕底部向上展开、或比菜单栏宽：按它在显示器 1 上的实际矩形切，不截断——Task 3 的 `a_menu_is_cut_whole_wherever_it_opens`。
4. 鼠标在 Windows 桌面空白处（不在任何切出来的窗口上）：不给 macOS 发指针事件——Task 3 的 `the_pointer_over_nothing_sends_nothing`。
5. Dock 在显示器 1 底部，这个模式里看不到：用 Cmd-Tab、Spotlight 切换和启动应用；写进 `docs/usage.md` 的限制说明（Task 4），不当缺陷。

---

### Task 1: 排布与名义桌面

**Files:**
- Modify: `crates/displays/src/layout.rs`（`Inputs`、`arrange`、去掉 `Arrangement::d2_main` 及其测试 `windows_mode_makes_d2_main`）
- Modify: `crates/displays/src/proto.rs`（`layout` 消息加 MODE 字段，模块注释同步）
- Test: 两个文件里的 `#[cfg(test)]`

**Interfaces:**
- Produces: `pub enum Mode { Borderless, Windows }`（`layout.rs`，`Copy + PartialEq + Debug`）；`Inputs` 增加 `pub mode: Mode`；
  `pub fn notional_desktop(work: Rect, dpi: u32, d1_w: u32, d1_h: u32) -> Rect`（`x, y = work.x, work.y`，`w = ceil(d1_w * dpi / 96)`，`h` 同理）；
  `Msg::Layout { win_virtual, desktop, dpi, mode }`，线上格式 `layout VX VY VW VH DX DY DW DH DPI MODE`，MODE 为 `borderless` 或 `windows`。
- `arrange` 不再看 `desktop` 是否为空：两种模式都是显示器 1 在 (0,0)、显示器 2 在 (d1_w, 0)。

- [x] **Step 1: 写失败的测试**
  - `windows_only_is_the_borderless_arrangement`：`d1 1280×800`、虚拟屏幕 `(0,0,2560,1440)`、dpi 96，`mode Windows` 与 `mode Borderless` 的 `arrange` 结果相同，`d1 (0,0)`、`d2 (1280,0)`。
  - `the_notional_desktop_is_display_1_at_the_work_area`：`notional_desktop(Rect{x:0,y:0,w:2560,h:1400}, 144, 1280, 800) == Rect{x:0,y:0,w:1920,h:1200}`。
  - `a_left_secondary_monitor_keeps_the_notional_desktop_on_the_primary`：虚拟屏幕 `(-1920,0,3840,1080)`、工作区 `(0,0,1920,1040)`、dpi 96、`d1 1280×800`：`d1_to_d2` 把显示器 1 的 (100,100) 换到显示器 2 的 `(1280 + 1920 + 100, 100)`。
  - `proto.rs`：`layout_carries_the_mode`（两种 MODE 往返不变）；`a_layout_without_its_mode_is_refused`（9 个字段报错）。
- [x] **Step 2:** `cargo test -p beringia-displays`，预期：编译失败（没有 `Mode`、`notional_desktop`）。
- [x] **Step 3:** 按 Interfaces 实现；删掉 `d2_main` 与它唯一的测试，`grep -rn d2_main crates` 为空。
- [x] **Step 4:** `cargo test -p beringia-displays`，预期全部通过。
- [x] **Step 5:** 提交 `feat(displays): the windows-only mode keeps display 1 main, around a notional desktop`。

### Task 2: 代理把显示器 1 的窗口搬到显示器 2，并报显示器 1 的菜单

**Files:**
- Modify: `crates/displays-agent/src/logic.rs`（`on_display2` 改为通用的 `on_display`，加 `to_carry`、`menus_on`）
- Modify: `crates/displays-agent/src/agent.rs`（`windows` 模式下的搬运与第二份清单）
- Modify: `crates/displays/src/proto.rs`（新消息 `windows1`）
- Test: 各文件的 `#[cfg(test)]`（假平台 `FakeMac` 已在 `agent.rs` 测试里）

**Interfaces:**
- Consumes: Task 1 的 `Mode`、`Inputs.mode`、`d1_to_d2`。
- Produces:
  - `pub fn on_display(raws: &[RawWin], d: (i32, i32, u32, u32)) -> Vec<Win>`（原 `on_display2` 的过滤与换算，原调用点改用它）；
  - `pub fn to_carry(raws: &[RawWin], d1: (i32, i32, u32, u32)) -> Vec<(u32, f64, f64)>`：显示器 1 上 layer 0、可见、非空的窗口，返回 (wid, 全局 x, 全局 y)；
  - `pub fn menus_on(raws: &[RawWin], d1: (i32, i32, u32, u32)) -> Vec<Win>`：显示器 1 上 layer 在 1..=1000 之间、不属于 `OVERLAY_LAYERS` 的窗口（菜单栏 24、状态项 25、菜单与弹出框），按显示器 1 的点；
  - `Msg::Windows1 { seq: u64, list: Vec<Win> }`，线上格式 `windows1 SEQ N` 后跟 N 行 `w …`（与 `windows` 相同）。
- 行为：`mode Windows` 时，每次 `poll` 对 `to_carry` 的每个窗口发一次移动（目标是 `d1_to_d2`，名义桌面换算），同一 wid 在它留在显示器 2 期间不再搬；`menus_on` 有变化时发 `windows1`。`mode Borderless` 时两者都不做。

- [x] **Step 1: 写失败的测试**
  - `logic.rs`：`only_layer_0_windows_of_display_1_are_carried`（layer 0 的窗口在内；桌面图层（负 layer）、Dock 20、菜单栏 24、显示器 2 上的窗口都不在）；
    `display_1_menus_are_the_menu_bar_and_what_opens_from_it`（layer 24、25、101 在内；0、20、21 不在）。
  - `agent.rs`：`windows_mode_moves_a_new_window_to_display_2`（虚拟屏幕 `(0,0,1920,1080)`、工作区 `(0,0,1920,1040)`、dpi 96、`d1 1280×800`：显示器 1 上 (100,100) 的窗口收到移动到 `(1380,100)`）；
    `an_alert_on_display_1_is_carried_too`（layer 0、无标题的小窗口同样被搬）；`a_carried_window_is_not_moved_again`（第二次 `poll` 不再发移动）；
    `borderless_mode_carries_nothing_by_itself`；`windows_mode_reports_display_1s_menus`（`windows1 1 2` 后跟菜单栏与一个菜单）。
  - `proto.rs`：`windows1_round_trips`。
- [x] **Step 2:** `cargo test -p beringia-displays -p beringia-displays-agent`，预期：编译失败。
- [x] **Step 3:** 实现。搬运用已有的按窗口编号找 AX 窗口（`40e6615a`）与 `Action::Move`。
- [x] **Step 4:** 同一条命令，预期全部通过；`cargo xtask macos` 能编出代理。
- [x] **Step 5:** 提交 `feat(displays-agent): the windows-only mode carries display 1's windows and reports its menus`。

### Task 3: Windows 一侧：藏起桌面窗口，显示器 1 的菜单做成独立窗口，指针按显示器分发

**Files:**
- Modify: `crates/windows/src/borderless.rs`（`Piece` 加 `display`，`pieces1`，`Over::Piece1`，`Pointer::event`）
- Modify: `crates/windows/src/pieces.rs`（同一套窗口管理供两块显示器各用一份；日志写明是哪块显示器）
- Modify: `crates/windows/src/app.rs`（`Mode::Windows`：名义桌面、第二份 `Pieces`、`vail::DESKTOP` 的帧交给它而不是桌面窗口）
- Test: `crates/windows/src/borderless.rs` 的 `#[cfg(test)]`（在 Linux 上跑）

**Interfaces:**
- Consumes: Task 1 的 `notional_desktop`、`Mode`；Task 2 的 `Msg::Windows1`。
- Produces:
  - `Piece { display: u8, .. }`（1 或 2）；
  - `pub fn pieces1(g: &Geometry, wins: &[Win], frame: (u32, u32), menubar: bool) -> Vec<Piece>`：显示器 1 画面里的矩形，位置用 `d1_to_win`（名义桌面）；`menubar == false` 时去掉 layer 24、25，其余照留；
  - `Over::Piece1(u32)`：指针在显示器 1 的切块上，事件换成显示器 1 的点（`win_to_d1`），按下先 `raise`。
- `app.rs`：`Mode::Windows` 时桌面窗口一直隐藏；`Geometry` 的 `Inputs.desktop` 取 `notional_desktop(主显示器工作区, 桌面窗口所在显示器的 DPI, d1_w, d1_h)`，`mode Windows`；
  `vail::DESKTOP` 的帧交给 `side.show_d1(gpu, view, &s)`，已呈现的照常 ACK。

- [x] **Step 1: 写失败的测试**
  - `display_1_menu_pieces_sit_where_the_notional_desktop_puts_them`：名义桌面 `(0,0,1280,800)`、dpi 96，显示器 1 的菜单栏 `(0,0,1280,24)` 切成 `src (0,0,1280,24)`、`dst (0,0,1280,24)`、`display 1`。
  - `menubar_hidden_drops_the_bar_but_keeps_open_menus`：layer 24 的去掉，layer 101 的菜单留下。
  - `a_menu_is_cut_whole_wherever_it_opens`：贴着显示器 1 底边、向上展开的菜单 `(900,500,240,300)` 整块切出。
  - `a_press_on_a_display_1_piece_goes_to_display_1_points`：`Over::Piece1(7)` 上按下，先 `raise 7`，再 `pointer` 给显示器 1 的点。
  - `the_pointer_over_nothing_sends_nothing`：`Over::Nothing` 时 `Pointer::event` 返回空。
- [x] **Step 2:** `cargo test -p beringia-windows`，预期：编译失败。
- [x] **Step 3:** 实现；Windows 专属部分（`app.rs`、`pieces.rs`）用 `cargo clippy --target x86_64-pc-windows-gnu` 检查。
- [x] **Step 4:** `cargo test -p beringia-windows` 通过，两个平台 clippy 无警告。
- [x] **Step 5:** 提交 `feat(windows): the windows-only mode: no desktop window, display 1's menus as windows of their own`。

### Task 4: 面板里能选，文档

**Files:**
- Modify: `crates/app/src/model/settings.rs:21`（`windows` 不再只能用 `beringia config` 设）、`crates/app/src/model/mod.rs:329`、相关界面（窗口模式的选择处：概览、托盘、配置 → 显示）
- Modify: `docs/usage.md`（三种模式；纯独立窗口模式里看不到 Dock，用 Cmd-Tab 与 Spotlight）、`docs/control-panel.md`、`docs/config.md`
- Test: `crates/app/tests/screens.rs`

**Interfaces:**
- Consumes: 配置键 `display.mode` 的三个值（`crates/core/src/config.rs:147`）。

- [x] **Step 1:** 写失败的测试 `the_window_mode_offers_windows_only`：配置 → 显示 → 窗口模式有三个选项（整窗、无边框、独立窗口），选“独立窗口”后 backend 收到 `display.mode windows`，macOS 运行中时计入“重启后生效”。
- [x] **Step 2:** `cargo test -p beringia-app --test screens`，预期 FAIL。
- [x] **Step 3:** 实现；新文案的字若不在 500–800 的 Noto 子集里，按 `crates/app/README.md` 重做子集（`fonts` 测试会拦）。
- [x] **Step 4:** `cargo test -p beringia-app` 全部通过。
- [x] **Step 5:** 提交 `feat(app): the windows-only mode in the panel`。

### Task 5: 真机验收（一个排队任务）、合入

**Files:**
- Modify: `tests/acceptance/seamless.sh`（`SEAMLESS_MODE=windows` 的检查项）
- Create（r0，不入库）：`r0/scratchpad/sdd/2026-12-15-windows-only/job.sh`

- [x] **Step 1:** `seamless.sh` 的 windows 模式改为这些检查项（每项 `PASS/FAIL/SKIP`）：
  - `desktop-hidden`：桌面窗口不可见；
  - `carry-new`：新开的 TextEdit 窗口无需拖动就成为一个 Windows 窗口；
  - `apps`：TextEdit、计算器、Finder 各有一个 Windows 窗口；
  - `rate`：动画测试窗口在显示器 2 上，60 秒平均不低于 60 帧/秒；
  - `menubar`：菜单栏是一个 Windows 窗口；`menu-open`：经 `beringia exec` 用 AppleScript 点开 TextEdit 的“文件”菜单，菜单成为一个 Windows 窗口，按 Escape 后消失；
  - `shutdown`：在 macOS 里关机，所有窗口随之关闭。
- [x] **Step 2:** `job.sh`：一个任务里依次跑 `desktop`（端到端测试，整屏不退步）、`borderless`（已有的检查项全部 PASS）、`windows`（上面各项），并带上[合并排查计划](2026-12-15-combined-investigations.md)第 1 节的被动采集。合入前确认没有加载的模块、队列为空。
- [x] **Step 3:** `r0/runq.sh submit --name windows-only-acceptance --slot whole -- bash job.sh`；预期三种模式全部 PASS。未达标的写进 `docs/current-issues.md`（附数据），不放宽门槛。
- [x] **Step 4:** 更新 `docs/current-issues.md`（关掉 windows-only 那一行或改写）、`docs/plan.md` 的 A5-A8 行、无边界计划的状态行、工作顺序第 7 项；实验台账记一行。
- [x] **Step 5:** 门控 `gates ok=1` 后快进合入 main，推送；删除 `tmp/windows-only`。
