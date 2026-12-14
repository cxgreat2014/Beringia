<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 无边界窗口与纯独立窗口（独立窗口第 1 阶段）Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
> 本计划由主会话自己执行（用户 2026-12-08：不再派子代理），用 superpowers:executing-plans。

状态（2026-12-15）：Task 1–8 已实现。无边界模式验收通过：`tests/acceptance/seamless.sh` 8/8（runq `20261215-011253`，tmp/borderless `0c534da`）。纯独立窗口模式：窗口能出现，但显示器 2 成为主显示器后没有画面（runq `20261215-011807`；`docs/current-issues.md`）。辅助功能按路径写进镜像，不是 MDM 方式（`docs/current-issues.md`）。合入 main `dfe2641`。用户自己试用（run `20261215-023247`）发现：快速拖出的 Finder 窗口没被带到显示器 2（按窗口编号找 AX 窗口，`962bb97`）、在 macOS 里关机后窗口不关（`5af34ca`），两处已修好并在 main 上验收（runq `20261215-051228`：carry-finder、shutdown 都 PASS，显示器 2 115.3 帧/秒，显示器 1 59.8）；`seamless.sh` 加了 `carry-finder`、`shutdown`、`rate1`（`ddf6a8a`）；拖动慢、有残影，原因未查明。纯独立窗口模式按 Q-B2 的方案 A 做，细化计划：[2026-12-15-windows-only-mode.md](2026-12-15-windows-only-mode.md)。控制面板的窗口模式开关（`display.mode`）在 `bc3076d`。台账：`r0/scratchpad/sdd/2026-12-13-borderless-windows/progress.md`。

**Goal:** macOS 的窗口在 Windows 上实现两种显示：
- **无边界模式**：macOS 桌面放在一个极窄边框的 Windows 窗口里；把窗口拖出这个窗口的边界，它就成为 Windows 上的独立窗口，拖回来又回到桌面。
- **纯独立窗口模式**：不显示桌面，每个 macOS 窗口都是 Windows 上的独立窗口（像 WSLg）。

**Architecture:** macOS 里有两块显示器。
- **显示器 1**：现有的帧缓冲，在 Windows 上整块显示成“桌面窗口”。
- **显示器 2**：一块和 Windows 桌面一样大、坐标对齐的虚拟显示器（CoreGraphics `CGVirtualDisplay`），由用户会话里的代理程序 `beringia-displays` 建立。窗口在两块屏之间移动，用的是 macOS 自己的多显示器机制。
- **显示器 2 的画面怎么到 Windows**：WindowServer 把显示器 2 合成到远程 Metal 设备上的画布里，插件把这些画布按“显示器 2”登记给 gpud，gpud 经 viewer-link v2、relay 交给 Windows。
- **Windows 上的 presenter**：在显示器 2 的画面里，按代理报来的窗口矩形切块，显示成各自的 Windows 窗口。presenter 还兼任桌面窗口，并直接和代理对话：报布局、发窗口操作、送输入。

**Tech Stack:** 新写的部分一律用 Rust（用户 2026-12-13：“整个计划如无特殊情况，请尽可能以 rust 实现”），放在 `app/` 的工作区里：
- `app/beringia-displays`：布局和行协议的库，macOS 和 Windows 两端共用，`cargo test` 在 Linux 上跑。
- `app/beringia-displays-agent`：macOS 代理，目标 `x86_64-apple-darwin`。用 `objc2` 系列 crate 调 CoreGraphics 私有的
  `CGVirtualDisplay` 和辅助功能 API；`--ctl` 模式是 presenter 接进来的桥。
- `app/beringia-windows`：Windows 上的新 presenter，目标 `x86_64-pc-windows-gnu`。用 `windows` crate（Win32、D3D11），
  读现有的 VAIL2 共享段，承担无边界和纯独立窗口两种模式。
- 不改语言的部分（“特殊情况”）：插件是 WindowServer 加载的 Objective-C bundle，gpud 和 relay 是现有的 C 代码。在原处小改，
  不在本计划里重写。现有的 C++ presenter（`presenter_v2.cpp`）留给 Route C 的捕获路线，不再加新功能。
- Python 3 标准库：入口和测试的胶水。

**Spec:** [独立窗口计划](2026-12-12-seamless-windows.md)。依据是其中“用户的决定”一节（2026-12-13 的五项和补充），以及：
- 工作顺序计划 [2026-12-13-work-order.md](2026-12-13-work-order.md) 的第 5、6、6a、6b 项；
- 调研记录 `docs/research/2026-12-13-seamless-windows-phase0.md`。

## Global Constraints

- **两种模式都要实现**（用户 2026-12-13）：无边界（桌面加拖出的独立窗口）和纯独立窗口（不要桌面）。配置项是 `display.mode = desktop | borderless | windows`，现有行为是 `desktop`。
- **菜单栏可在配置里开关**：`display.menubar = shown | hidden`，只对 `windows` 模式有意义。显示时，菜单栏是屏幕顶端一条独立窗口。
- **窗口控制用公开的辅助功能 API**，权限在镜像里按 MDM 下发权限的方式预先授予，不弹窗。
- **帧来源**：
  - 显示器 2 由 WindowServer 照常合成，按窗口切块。
  - 不用 ScreenCaptureKit，不要“屏幕录制”权限。
  - 不打开“总是压平”（6a 测得 WindowServer 主线程只剩 14% 空闲）。
- **帧率**：第一版以 60 帧/秒验收，以后到 144。
- **整屏路径不能退步**：`desktop` 模式下的端到端测试（`tests/e2e/chrome-desktop.sh`）和显示验收测试照旧要通过。
- **不进 git**：苹果的二进制、反编译伪代码、日志、构建产物。用 KDK 构建的东西不分发。
- **写参数前先读逆向语料或内核源码**，并写明 file:line。没有证据的结论写“未核实”。
- **开机验证**：真机 run 一律走队列，验证合进尽量少的开机。在运行中的 macOS 里试东西，用交互调试会话（`r0/scratchpad/sdd/2026-12-12-windows/session2-job.sh` 的做法），不一次试一次开机。
- **客户开机参数保持现状**：其中的 `amfi_get_out_of_my_way=1` 允许 ad-hoc 签名的程序带受限授权。本计划不依赖新的开机参数。
- **提交**：信息不带任何 Claude/Anthropic 的协作行；按文件名 `git add`。

## Review Focus

1. **Windows 的缩放不是 100%**（125%、150%）：Windows 窗口坐标与 macOS 点坐标之间换算错了，窗口会错位、点击会偏。布局计算要带 DPI 比例（Task 1 的测试 `test_layout_scales_with_windows_dpi`）。
2. **Windows 上有多块显示器，或主屏左边、上边还有屏**（虚拟屏原点是负数）：显示器 2 的大小和原点要覆盖整个 Windows 虚拟屏（Task 1 的测试 `test_layout_covers_negative_virtual_screen`）。
3. **一个窗口跨在两块屏的边界上**：边界两侧都要显示，不能缺一块、不能闪。桌面窗口里的那部分来自显示器 1，外面的那部分来自显示器 2 的切块（Task 5 的测试 `test_window_straddling_the_edge_is_shown_on_both_sides`）。
4. **桌面窗口被移动、改大小、最小化、最大化**：显示器 2 的排布要跟着更新；最小化时不能把窗口全挤到显示器 2（Task 6 的测试 `test_desktop_window_moves_update_the_arrangement`、`test_minimized_desktop_window_keeps_the_arrangement`）。
5. **代理程序退出或 WindowServer 重启，显示器 2 消失**：macOS 把窗口挪回显示器 1。Windows 上不能留下停在最后一帧的窗口，presenter 要关掉它们并重连（Task 2 的测试 `test_agent_gone_closes_the_windows`）。

## 2026-12-14 修订：Rust 迁移之后的位置（用户 2026-12-14：客户反馈强烈，无边框窗口提前，迁移停在第 6 步）

本计划写于迁移之前，文中的 `app/…`、`tools/winview/…`、`gpu/remote/…` 已经不存在。各任务的文件按下表落到现在的工作区（`crates/*`，根 `Cargo.toml`）；任务的接口、测试名和验收条件不变。

| 计划里写的 | 现在的位置 |
|---|---|
| `app/beringia-displays`（布局、行协议） | `crates/displays`（包名 `beringia-displays`） |
| `app/beringia-displays-agent` | `crates/displays-agent`（目标 `x86_64-apple-darwin`；`objc2` 系列） |
| `app/beringia-windows`（新 presenter） | 现有的 `crates/windows`（`beringia-windows.exe`，迁移第 3 步）：在它上面加两种模式，不另起一个程序 |
| `gpu/remote/display.h`, `display.c`, `gpud.c`；`test-loopback.sh` | `crates/gpud/src/display/*`、`hooks.rs`、`m2v.rs`；测试进 `crates/gpud/tests` |
| `gpu/dxg/src/xnu_m2v.h` 与生成的操作 | `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h`、`src/lib.rs`（`xm2v_texture_display_register`） |
| `tools/winview/vail_relay2.c`, `vail_pool_v2.h`；`vail_relay2_test.py` | `crates/relay/src/section.rs`、`native/include/beringia/vail2.h`；测试进 `crates/relay` |
| `tests/windows/present_test.py` | `crates/windows/tests`，经 `cargo xtask test-windows` 在 Windows 上跑 |
| `link.rs` 启动 `python3 -I tools/beringia/beringia exec …` | 启动 `beringia exec -u beringia -- /usr/local/libexec/beringia/beringia-displays-agent --ctl`（CLI 已是 Rust） |
| `tools/beringia/config.py` | `crates/core/src/config.rs`（`display.mode`、`display.menubar`），面板的设置页在 `crates/app` |
| `scripts/run/desktop.sh`, `scripts/lib/display.sh` | `crates/cli/src/desktop/desktop.rs` |
| `tools/disk/tcc-mdm.py` | `beringia image patch` 的一个子命令（`crates/image`） |
| Task 1 的 `tests/tools/test_app_cargo.py` | 不要：`cargo test --workspace` 本来就是每次合入前的门槛 |

## 2026-12-14 用户决定：方案 B（两次开机调研之后）

调研记录 `r0/scratchpad/sdd/2026-12-13-borderless-windows/geo/findings.md`（run `20261214-232734`、`20261214-233716`）：macOS 不允许显示器重叠（WindowServer 把重叠的显示器挪到边上），所以原来“显示器 2 盖住整个 Windows 屏、和桌面窗口对齐”做不出来。用户在“四周围一圈虚拟屏”（A）和“旁边一块大屏、过界时搬窗口”（B）之间选了 **B**。本节取代上文中与之冲突的说法：

- **排布**（Task 1）：显示器 2 和 Windows 虚拟屏一样大（`ceil(VW/scale) × ceil(VH/scale)`），代表整个 Windows 屏；无边界模式下显示器 1 是主屏在 (0,0)，显示器 2 接在它右边 `(d1_w, 0)`；纯独立窗口模式下显示器 2 是主屏在 (0,0)，显示器 1 放在它右边 `(d2_w, 0)`，看不见。换算分两套：显示器 1 的点按桌面窗口客户区换成 Windows 像素，显示器 2 的点按 Windows 虚拟屏原点换算（`d1_to_win`/`win_to_d1`、`d2_to_win`/`win_to_d2`），过界用 `d1_to_d2`/`d2_to_d1`（窗口在 Windows 屏上的位置不变）。原来的 `mac_to_win`/`win_to_mac` 取消。移动桌面窗口不改变排布（只有 Windows 屏或 DPI 变时才重排），已经拖出的窗口不动。
- **过界**（Task 6）：一扇窗不会一半在桌面里、一半在外。在桌面窗口里拖着一扇窗的标题栏，指针出了客户区：presenter 结束这次拖动（松开），用 `move` 把窗口搬到 `d1_to_d2` 算出的位置（AX 实测 0.5–5 ms），之后的拖动由 presenter 接着做（独立窗口跟着指针，放下时再发一次 `move`）；反方向：独立窗口被拖进桌面窗口客户区并放下时，`move` 到 `d2_to_d1` 的位置。这样不依赖“HID 按下 + CGEventPost 拖动”是否被认作同一次拖动。
- **镜像不用**：显示器 1 镜像虚拟屏会把它压成显示器 1 的分辨率（实测）。
- **“显示器具有单独的空间”关掉**（Task 7 的镜像设置）：`com.apple.spaces` 的 `spans-displays = true` 在登录前写进镜像里账户的偏好。实测：这样只有主屏有菜单栏，Dock 留在显示器 1；不关的话每块虚拟屏都有自己的菜单栏。
- 同时最多 4 块虚拟显示器（实测），本方案只用 1 块。
- 调研顺带发现：注销（WindowServer 重启）会让 XNU panic（`IOAccelResource2::prepare`，见 `docs/current-issues.md`），Review Focus 第 5 条的“WindowServer 重启”在修好之前没法真机验证。

---

## 文件结构

| 文件 | 作用 | 新建/修改 |
|---|---|---|
| `app/beringia-displays/src/layout.rs` | 布局：由 Windows 虚拟屏、桌面窗口、显示器 1 的大小，算出显示器 2 在 macOS 里的大小和原点，以及两边坐标的换算 | 新建 |
| `app/beringia-displays/src/proto.rs` | 代理与 presenter 之间的行协议：解析和生成 | 新建 |
| `app/beringia-displays-agent/src/main.rs`, `vdisplay.rs`, `windows.rs`, `ax.rs`, `ctl.rs` | macOS 用户会话里的代理（Aqua LaunchAgent）：建立和摆放显示器 2，报窗口表，执行窗口操作和输入，写 `/var/tmp/beringia-displays` 给插件；`--ctl` 把代理的 unix socket 接到标准输入和输出 | 新建（取代测试工具 `vdisplay.m`、`ax-agent.m` 的作用；那两个留作调试工具） |
| `app/beringia-displays-agent/build.sh` | 交叉编译、ad-hoc 签名，输出到 `$BERINGIA_BUILD/app/beringia-displays-agent` | 新建 |
| `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm` | 把显示器 2 的合成画布按“显示器 2”登记 | 修改 |
| `gpu/dxg/src/xnu_m2v.h`, `gen.py` 生成的操作；`gpu/remote/display.h`, `display.c`, `gpud.c` | 登记带显示器编号；gpud 把显示器 1、2 的帧经 viewer-link v2 发布 | 修改 |
| `tools/winview/vail_relay2.c`, `vail_pool_v2.h` | 屏幕大小的槽 | 修改 |
| `app/beringia-windows/src/main.rs`, `section.rs`, `render.rs`, `desktop.rs`, `windows.rs`, `link.rs`, `input.rs` | Windows 上的新 presenter：读 VAIL2 段、D3D11 显示、桌面窗口、按窗口切块、跨边界拖动、输入路由、经 `wsl.exe` 和代理对话 | 新建 |
| `app/beringia-windows/build.sh` | 交叉编译到 `$BERINGIA_BUILD/app/beringia-windows.exe` | 新建 |
| `tools/beringia/config.py`（或 `app/beringia` 里现行的配置，以 Task 7 时仓库里实际使用的为准）、`scripts/run/desktop.sh`, `scripts/lib/display.sh` | `display.mode`、`display.menubar`；按模式启动新 presenter 或 viewer；镜像补丁装代理并预授权 | 修改 |
| `app/beringia-image` 或 `tools/disk/tcc-mdm.py`（按 Task 7 时镜像构建器的现状：Rust 镜像构建器已承担镜像写入就放进它） | 按 MDM 下发权限的方式写辅助功能授权 | 新建 |
| `tests/acceptance/seamless.sh` | 真机验收 | 新建 |

---

### Task 1: 布局计算

**Files:**
- Create: `app/beringia-displays/Cargo.toml`, `app/beringia-displays/src/lib.rs`, `app/beringia-displays/src/layout.rs`
- Modify: `app/Cargo.toml`（members 加 `beringia-displays`）
- Test: `layout.rs` 里的 `#[cfg(test)] mod tests`；`tests/tools/test_app_cargo.py`（若已有调 `cargo test` 的测试就加进去，否则新建：在 `app/` 跑 `cargo test -p beringia-displays`，要求通过）

**Interfaces:**
- Produces:
  ```rust
  pub struct Rect { pub x: i32, pub y: i32, pub w: u32, pub h: u32 }
  pub struct Inputs {
      pub win_virtual: Rect,   // Windows 虚拟屏，物理像素
      pub desktop: Rect,       // 桌面窗口的客户区，物理像素；纯独立窗口模式 w = h = 0
      pub dpi: u32,            // 桌面窗口所在显示器的 DPI，96 = 100%
      pub d1_w: u32, pub d1_h: u32,   // 显示器 1 的模式，macOS 点
  }
  pub struct Arrangement { pub d2_w: u32, pub d2_h: u32, pub d2_x: i32, pub d2_y: i32, pub scale: f64 }
  pub fn arrange(i: &Inputs) -> Option<Arrangement>;               // None：输入不成立
  pub fn mac_to_win(i: &Inputs, a: &Arrangement, mx: f64, my: f64) -> (i32, i32);
  pub fn win_to_mac(i: &Inputs, a: &Arrangement, wx: i32, wy: i32) -> (f64, f64);
  ```
  规则：
  - `scale = dpi / 96`。
  - 锚点：有桌面窗口时取 `desktop` 的左上角，纯独立窗口模式取 `win_virtual` 的左上角。锚点就是 macOS 的 (0, 0)。
  - Windows 点 W 对应的 macOS 点：`(W − 锚点) / scale`。
  - 显示器 2 覆盖整个 Windows 虚拟屏：`d2_w = ceil(win_virtual.w / scale)`，`d2_h` 同理；`d2_x = round((win_virtual.x − 锚点.x) / scale)`，`d2_y` 同理。
  - `dpi == 0`、`win_virtual` 为空、`d1_w` 或 `d1_h` 为 0 时返回 None。

- [ ] **Step 1: 写失败的测试**（`layout.rs` 的 tests 模块）
  - `layout_puts_d2_over_the_whole_windows_screen`：`win_virtual = (0,0,2560,1440)`，`desktop = (100,100,1280,800)`，`dpi = 96`，`d1 = 1280x800`。断言 `d2 = 2560x1440`，原点 `(-100, -100)`，`scale == 1.0`。
  - `layout_scales_with_windows_dpi`：同上但 `dpi = 144`。断言 `scale == 1.5`，`d2 = 1707x960`；`win_to_mac(250, 400) == (100.0, 200.0)`。
  - `layout_covers_negative_virtual_screen`：`win_virtual = (-1920,0,4480,1440)`，`desktop = (0,0,1280,800)`。断言 `d2_x == -1920`，`d2_w == 4480`。
  - `mac_win_round_trip`：在上面三种布局里各取 50 个点，`mac→win→mac` 误差小于 1 个点。
  - `windows_mode_makes_d2_main`：`desktop` 为空时，原点是 (0, 0)。
  - `rejects_zero_dpi_and_empty_screen`：`dpi == 0` 或 `win_virtual.w == 0` 时返回 None。
- [ ] **Step 2:** 运行 `cargo test -p beringia-displays`（在 `app/`），结果应为编译失败或测试失败。
- [ ] **Step 3:** 按 Interfaces 实现。
- [ ] **Step 4:** 运行 `cargo test -p beringia-displays`，六个通过；`cargo clippy -p beringia-displays -- -D warnings`、`cargo fmt --check` 无输出；`python3 -I -m unittest discover -s tests/tools` 全部通过。
- [ ] **Step 5:** 提交 `app/Cargo.toml`、`app/Cargo.lock`、`app/beringia-displays/*`、`tests/tools/test_app_cargo.py`。

### Task 2: 行协议与 macOS 代理 `beringia-displays`

**Files:**
- Create: `app/beringia-displays/src/proto.rs`；`app/beringia-displays-agent/`（`Cargo.toml`、`build.sh`、`src/main.rs`、`vdisplay.rs`、`windows.rs`、`ax.rs`、`ctl.rs`）
- Modify: `app/Cargo.toml`（members 加 `beringia-displays-agent`；它只在 `target_os = "macos"` 下编译出代理，在 Linux 上 `cargo test` 只编它的纯逻辑部分）

**Interfaces:**
- Consumes: Task 1 的 `arrange`, `Inputs`, `Arrangement`。
- Produces：行协议，每行一条消息，字段用空格分隔，标题放在行尾、以 `%XX` 转义。
  - presenter 发给代理：
    - `layout VX VY VW VH DX DY DW DH DPI`
    - `raise WID`
    - `move WID X Y`（macOS 全局点坐标）
    - `close WID`
    - `minimize WID`
    - `pointer X Y BUTTONS`（macOS 全局点坐标，按键位图）
    - `menubar shown|hidden`
  - 代理发给 presenter：
    - `display D2W D2H D2X D2Y ID`
    - `windows SEQ N`，后跟 N 行 `w WID PID LAYER X Y W H ORDER TITLE`。只报落在显示器 2 上的、layer 0 的窗口以及菜单和弹出层（layer > 0），按从前到后的次序；坐标是显示器 2 内的点。
    - `gone`：代理退出前发。
  - Rust：`pub enum Msg { Layout{..}, Raise(u32), Move{wid, x, y}, Close(u32), Minimize(u32), Pointer{x, y, buttons}, Menubar(bool), Display{w, h, x, y, id}, Windows{seq, list: Vec<Win>}, Gone }`；`pub fn format(m: &Msg) -> String`（`windows` 块是多行）；`pub struct Reader` 逐行喂入，`pub fn push(&mut self, line: &str) -> Result<Option<Msg>, ProtoError>`（`windows` 块读完最后一行才返回）。
- 代理的行为：
  - Aqua LaunchAgent，路径 `/usr/local/libexec/beringia/beringia-displays`。
  - 监听 `/var/tmp/beringia-displays.sock`，属主是用户，权限 0600。
  - 收到 `layout` 后用 `beringia_displays::layout::arrange` 算排布，建立或调整 `CGVirtualDisplay`：
    - 模式 `d2_w x d2_h @ 60`，hiDPI 0；
    - 用 `CGConfigureDisplayOrigin` 设置原点；纯独立窗口模式下设为主显示器。
  - 把 `d2_w d2_h id` 写进 `/var/tmp/beringia-displays`，原子替换（Task 3 的插件要读）。
  - 每 100 ms 用 `CGWindowListCopyWindowInfo` 取一次窗口表，有变化才发 `windows`。
  - 窗口操作走辅助功能 API。`pointer` 用 `CGEventPost`，`kCGHIDEventTap`，全局坐标。
  - 关闭“每块显示器有单独的空间”（`com.apple.spaces` 的 `spans-displays = 1`）：让窗口能跨在两块屏之间，菜单栏只出现在主显示器上。这项设置要先读 SkyLight 或 Dock 的逆向，确认键名和生效方式，写明 file:line。

- [ ] **Step 1: 写失败的测试**（`proto.rs` 的 tests 模块）
  - `test_parse_layout`：解析 `layout 0 0 2560 1440 100 100 1280 800 96`，各字段相等。
  - `test_windows_block_round_trip`：生成并解析三扇窗的 `windows` 块，标题里有空格、`%` 和中文。
  - `test_rejects_garbage`：解析 `layout 1 2`、`w x`、空行时返回 -1。
  - `test_agent_gone_closes_the_windows`：`gone` 解析成 `Msg::Gone`。presenter 一侧对它的处理在 Task 5 测。
- [ ] **Step 2:** 运行 `cargo test -p beringia-displays`，新加的测试应失败。
- [ ] **Step 3:** 实现 `proto.rs`，然后实现代理（`--ctl` 在 socket 和标准输入、输出之间双向转发，任何一端关闭就退出）。私有类的方法名以 6b 的逆向为准（`ghidra-dump/CoreGraphics/index.txt` 的 `CGVirtualDisplay*` 一组），写在 `vdisplay.rs` 的注释里。
- [ ] **Step 4:** `cargo test -p beringia-displays` 全部通过；`bash app/beringia-displays-agent/build.sh` 交叉编译通过并 ad-hoc 签名。
- [ ] **Step 5:** 在交互调试会话里验证：
  - 经 `beringia exec -u beringia -- beringia-displays-agent --ctl` 送 `layout 0 0 1920 1080 0 0 1280 800 96`，收到 `display 1920 1080 …`；
  - 用 `move` 把 TextEdit 挪到显示器 2，收到包含它的 `windows` 块；
  - `windowlist` 显示两块屏；
  - 杀掉代理后，ctl 读到 `gone` 并退出。

  证据存 `$BERINGIA_WORK/evidence/borderless-t2-<时间>/`，在实验台账记一行。
- [ ] **Step 6:** 提交。

### Task 3: 插件登记显示器 2 的帧，gpud 发布两块显示器

**Files:**
- Modify: `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm`（`registerDisplayImage`）、`gpu/dxg/src/xnu_m2v.h` 及其生成的操作、`gpu/remote/display.h`, `display.c`, `gpud.c`
- Test: `gpu/remote/scripts/test-loopback.sh` 新增一节 `display2`

**Interfaces:**
- Consumes: Task 2 写的 `/var/tmp/beringia-displays`（`D2W D2H ID`）。
- Produces:
  - `xm2v_texture_display_register(handle, sid, seed, w, h, pf, bpr, display)`：多一个 `display` 参数，值为 1 或 2。旧的六参数调用一律传 1。
  - gpud 经 viewer-link v2 发布两块显示器的帧。surface id 是 `BGR_SURFACE_DISPLAY1 = 0xD1` 和 `BGR_SURFACE_DISPLAY2 = 0xD2`（定义在 `gpu/remote/capture.h`）。`window_id = 0`；脏区取自 WindowServer 这一帧写到的范围，取不到就整帧。
- 插件判定显示器 2 的帧：
  - 标签是 `com.apple.CoreDisplay.iosurface`（显示器 2 的两张 1920x1080 画布就是这个标签，run `20261213-054453` 的跟踪）；
  - 且尺寸等于 `/var/tmp/beringia-displays` 里的 `D2W D2H`。
  - 这个文件每秒最多读一次，内容变了才更新。
- gpud：
  - 显示器 1 的帧在 `desktop` 模式下照旧经现有的显示路径交给 WSLg 的 viewer；在 `borderless` 和 `windows` 模式下改为发布成 `0xD1`。
  - 显示器 2 的帧：一张画布的命令缓冲完成后才发布，和显示路径用同一种 seed 规则（`display.h`）。

- [ ] **Step 1: 写失败的测试**
  - `test-loopback.sh` 的 `display2` 节：客户端登记一张 640x400 的 BGRA 图，`display = 2`。gpud 的 viewer-link v2 测试客户端收到 `surface 0xD2 640x400`，像素校验和一致。
  - 另一张 `display = 1` 的图，在 `BERINGIA_GPUD_DISPLAY_MODE=borderless` 下作为 `0xD1` 发布；在 `desktop` 下不发布到 viewer-link v2。
- [ ] **Step 2:** 运行 `gpu/remote/scripts/test-loopback.sh display2`，结果应为 FAIL。
- [ ] **Step 3:** 按 Interfaces 修改。gpud 的模式开关是 `BERINGIA_GPUD_DISPLAY_MODE`，由 `scripts/lib/display.sh` 按 `display.mode` 设置。
- [ ] **Step 4:** 运行 `test-loopback.sh dzn` 和 `display2`，全部 PASS；`tests/tools` 全部通过。
- [ ] **Step 5:** 提交。

### Task 4: relay 和 presenter 收两块显示器

**Files:**
- Modify: `tools/winview/vail_relay2.c`（显示器帧和窗口帧走同一条路，不需要改协议，只增加对 `0xD1`、`0xD2` 尺寸上限的放行）、`tools/winview/vail_pool_v2.h`（一个槽要放得下 `0xD2`，即 Windows 虚拟屏大小的 BGRA；单槽上限从固定值改为按 surface 申请）
- Test: `tools/winview/vail_relay2_test.py` 新增 `test_display_surfaces_of_screen_size`

**Interfaces:**
- Produces: presenter 能映射到 `0xD1`、`0xD2` 两个 surface 的最新帧（`struct window_frame`，已有）。

- [ ] **Step 1:** 写失败的测试 `test_display_surfaces_of_screen_size`：发布一帧 3840x2160 的 `0xD2`；relay 的 `published` 增加，presenter 测试端读到的尺寸和校验和一致。
- [ ] **Step 2:** 运行 `python3 tools/winview/vail_relay2_test.py`，该项应失败。
- [ ] **Step 3:** 修改槽的分配。
- [ ] **Step 4:** 运行该测试文件，全部通过。
- [ ] **Step 5:** 提交。

### Task 5: 新 presenter（Rust）：桌面窗口与按窗口切块

**Files:**
- Create: `app/beringia-windows/`（`Cargo.toml`、`build.sh`、`src/main.rs`、`section.rs`、`render.rs`、`desktop.rs`、`windows.rs`、`link.rs`）
- Modify: `app/Cargo.toml`（members 加 `beringia-windows`；只在 `target_os = "windows"` 下编出程序，纯逻辑部分在 Linux 上测）
- Test: 各模块的 `#[cfg(test)]`（纯逻辑：切块矩形、Z 序、跨边界的分割、`gone` 的处理）；`tests/windows/present_test.py`（Windows 一侧的活测试，沿用 `tools/winview/vail2_present_test.py` 的 `--control-tcp` 做法和合成的 surface，用合成的代理行）

**Interfaces:**
- Consumes：Task 1 的 `mac_to_win`；Task 2 的 `Msg`、`Reader`；Task 4 的 `0xD1`、`0xD2` 帧（`section.rs` 按 `tools/winview/vail_pool_v2.h` 的布局读共享段，结构体用 `#[repr(C)]` 照抄，并用测试核对大小和偏移）。
- Produces：
  - `link.rs`：`pub struct Link`，`pub fn start(distro: &str, user: &str) -> io::Result<Link>` 启动 `wsl.exe -d DISTRO -u USER -- python3 -I tools/beringia/beringia exec -u beringia -- /usr/local/libexec/beringia/beringia-displays-agent --ctl`；`pub fn send(&mut self, m: &Msg)`；`pub fn recv(&mut self) -> Option<Msg>`（非阻塞）。
  - 命令行：`beringia-windows --mode borderless|windows --section beringia-vail2 --control-port 47839 --vm GUID [--distro NAME --user NAME]`。
  - `windows.rs`：`pub fn cut(list: &[Win], d2: &Arrangement, desktop: Option<Rect>) -> Vec<Piece>`，每块是“哪扇窗、显示器 2 帧里的源矩形、Windows 屏上的目标矩形”，跨边界的窗口只留桌面窗口外的部分。

**presenter 的行为：**
- **桌面窗口**（`borderless`）：一个 1 像素边框的 Win32 窗口，客户区等于显示器 1 的大小乘以 DPI 比例，内容来自 `0xD1`。它的客户区位置和所在显示器的 DPI 就是 `layout` 的 `DX DY DW DH DPI`。
- **独立窗口**：
  - 每个 `w` 行对应一个无边框的分层窗口（`WS_EX_LAYERED`），位置 `mac_to_win(显示器 2 原点 + X, Y)`；
  - 内容是 `0xD2` 帧里 `(X, Y, W, H)` 那一块；
  - 叠放次序按 `ORDER`；
  - 标题就是 TITLE（任务栏和 Alt-Tab 都能看到）。
- **跨边界**：一扇窗跨在桌面窗口的边上时，桌面窗口里显示它在显示器 1 上的部分，桌面窗口外显示它在显示器 2 上的切块，两边不重叠。

- [ ] **Step 1: 写失败的测试**（纯逻辑的 `cut`、Z 序、`gone` 在 `cargo test` 里；需要真窗口的在 `present_test.py` 里）
  - `test_desktop_window_shows_d1`：送 640x400 的 `0xD1`，桌面窗口的客户区像素等于它。
  - `test_each_d2_window_becomes_a_windows_window`：送 `0xD2` 和含两扇窗的 `windows` 块，出现两个顶层窗口，位置、大小和内容（采样四个点的像素）都对得上。
  - `test_window_order_follows_macos`：`ORDER` 互换后，两个 Windows 窗口的 Z 序也互换。
  - `test_window_straddling_the_edge_is_shown_on_both_sides`：一扇窗的左半在显示器 1 的右边缘内，右半在显示器 2，屏幕截图里窗口连续，边界两侧都没有缺块。
  - `test_agent_gone_closes_the_windows`：送 `gone`，独立窗口在 500 ms 内全部关闭，桌面窗口保留。
  - `test_title_reaches_the_taskbar`：`GetWindowTextW` 得到 TITLE。
- [ ] **Step 2:** `cargo test -p beringia-windows` 和 Windows 上的 `python tests/windows/present_test.py`，新增的测试应失败。
- [ ] **Step 3:** 实现。
- [ ] **Step 4:** 测试全部通过；`cargo clippy`、`cargo fmt --check` 干净；原有的 `vail2-present` 测试照旧通过。
- [ ] **Step 5:** 提交。

### Task 6: 布局同步、输入与跨屏拖动

**Files:**
- Modify: `app/beringia-windows/src/desktop.rs`, `input.rs`（新建），`app/beringia-displays-agent/src/ax.rs`
- Test: `cargo test` 和 `tests/windows/present_test.py`；真机部分在交互调试会话里做

**Interfaces:**
- Consumes：Task 1 的坐标换算，Task 2 的 `layout` 和 `pointer`，Task 5 的窗口。

**行为：**
- **布局同步**：桌面窗口移动、改大小、换到另一块显示器（DPI 变）时，100 ms 内发一次新的 `layout`。
  - 最小化时不发：保持原排布，避免 macOS 把窗口挪走。
  - Windows 的显示器配置变化（`WM_DISPLAYCHANGE`）时也发。
- **输入**：
  - 桌面窗口里的指针和键盘照旧走 HID：新 presenter 经 relay 的控制连接送 `VAIL2_CTRL_INPUT`（格式同 `tools/winview/input_bridge.cpp`，在 Rust 里照写一份并用测试核对字节）。
  - 独立窗口里的指针按 `win_to_mac` 换成全局点，经 `pointer` 交给代理，由代理 `CGEventPost`。键盘照旧走 HID。
  - 点一个独立窗口时先发 `raise WID`（6 测得置前约 150 ms），再送事件。
- **跨屏拖动**：在桌面窗口里按住标题栏拖到边界外时，presenter 用 `SetCapture` 接住指针，后续移动按全局点发 `pointer`（按键保持按下），由 macOS 自己把窗口带到显示器 2。反方向同理。
  - HID 的按下和 `CGEventPost` 的拖动混用时，WindowServer 是否认它为同一次拖动，未核实。Step 1 先在调试会话里验证。
  - 不认的话，整个拖动都改为经 `pointer` 发送：从按下的那一刻起，桌面窗口里的指针也走代理。

- [ ] **Step 1:** 在交互调试会话里核实上一条：HID 按下加 `CGEventPost` 拖动，窗口能否跨屏；`CGEventPost` 是否需要辅助功能以外的权限。结果写进本计划这一步的下面。
- [ ] **Step 2: 写失败的测试**
  - `test_desktop_window_moves_update_the_arrangement`：移动桌面窗口后，测试端的假代理在 200 ms 内收到新的 `layout`，数值等于 `arrange` 的结果。
  - `test_minimized_desktop_window_keeps_the_arrangement`：最小化后不发 `layout`。
  - `test_click_on_a_window_raises_it_first`：点独立窗口，假代理先收到 `raise`，后收到 `pointer`。
- [ ] **Step 3:** 实现。
- [ ] **Step 4:** 测试通过；真机调试会话里，把 TextEdit 从桌面窗口拖出、再拖回，各一次。证据记入实验台账。
- [ ] **Step 5:** 提交。

### Task 7: 模式、配置、预授权和入口

**Files:**
- Create: 预授权的写入：放进 Rust 镜像构建器（`app/beringia-image`），若它那时还不负责往镜像里写文件，就暂放 `tools/disk/tcc-mdm.py`，并在账本记一条裁决；测试 `tests/tools/test_tcc_mdm.py` 或对应的 `cargo test`
- Modify: `tools/beringia/config.py`、`scripts/run/desktop.sh`、`scripts/lib/display.sh`、`tests/tools/test_config.py`（或现有的配置测试文件）

**行为：**
- **配置**：
  - `display.mode = desktop | borderless | windows`，默认 `desktop`；
  - `display.menubar = shown | hidden`，默认 `shown`。
  - 非法值报错，提示可选值。
- **入口**：`desktop.sh` 在 `borderless`、`windows` 模式下：
  - 不启动 WSLg 的 viewer，改为启动 relay 和 presenter（6 的做法写成函数，放进 `scripts/lib/display.sh`）；
  - 镜像补丁装 `beringia-displays`（Aqua LaunchAgent），用 `tcc-mdm.py` 给它预授权辅助功能；
  - 设置 `BERINGIA_GPUD_DISPLAY_MODE`。
- **纯独立窗口模式**：
  - 显示器 2 是主显示器；
  - 菜单栏是显示器 2 顶端一条，按 `display.menubar` 决定 presenter 是否显示它（菜单栏窗口的 layer 是 24，见 6 的 `windowlist`）；
  - Dock 和桌面图标不显示。
- **`tcc-mdm.py`**：写入方式要先读 `tccd` 的逆向（`ghidra-dump/tccd`），找到它读 MDM 下发权限的文件和格式，写明 file:line，再实现。
  - 测试用一个临时目录当挂载点，验证写出的文件内容和权限。
  - 第一版若来不及读清，回退成现有的 `tcc-grant.py` 按路径授权。这个回退要在 `docs/current-issues.md` 记一行，说明它不是 MDM 方式。

- [ ] **Step 1: 写失败的测试**
  - `test_mode_values`：`desktop`、`borderless`、`windows` 合法，`fullscreen` 报错。
  - `test_menubar_values`：`shown`、`hidden` 合法，其他值报错。
  - `test_desktop_sh_starts_the_presenter_in_borderless`：读 `desktop.sh` 和 `display.sh` 的文本，断言 `borderless` 分支启动 presenter、不启动 viewer。
  - `test_tcc_mdm_writes_the_grant`：在临时挂载点下生成授权文件，断言路径、属主和内容符合 Step 3 读出的格式。
- [ ] **Step 2:** 运行这些测试，应失败。
- [ ] **Step 3:** 先读 `tccd` 的逆向，记下结论，再实现。
- [ ] **Step 4:** `tests/tools` 全部通过。
- [ ] **Step 5:** 提交。

### Task 8: 真机验收与文档

**Files:**
- Create: `tests/acceptance/seamless.sh`
- Modify: `docs/usage.md`（两种模式怎么用）、`docs/superpowers/plans/2026-12-12-seamless-windows.md`（第 1 阶段完成情况）、`docs/plan.md` 第 4 行、`docs/current-issues.md`

**`seamless.sh`**：一个排队任务，同一个镜像上开机三次，对应三种模式：
- **`desktop`**：跑端到端测试，整屏路径不退步。
- **`borderless`**：
  - TextEdit 被代理挪到显示器 2 后，presenter 出现对应的 Windows 窗口，位置和大小与 `mac_to_win` 一致；
  - 动画测试窗口在显示器 2 上时，presenter 统计每个窗口的 `presented` 帧数，60 秒里平均不低于 60 帧/秒；
  - TextEdit 挪回显示器 1 后，独立窗口关闭；
  - WindowServer 主线程空闲不低于“只有显示器 1”时的空闲减 10 个百分点。
- **`windows`**：没有桌面窗口；TextEdit、计算器、Finder 都是独立窗口；`display.menubar = hidden` 时没有菜单栏窗口。
- 每一项打印 `PASS`、`FAIL` 或 `SKIP`，汇总写进 run 目录。

- [ ] **Step 1:** 写 `seamless.sh`，在交互调试会话里先手动走通每一步。
- [ ] **Step 2:** 排队跑一次。全部 PASS，或者把未达标项和数据写进 `docs/current-issues.md`。
- [ ] **Step 3:** 更新文档，提交，合入 main，推送 GitHub。
