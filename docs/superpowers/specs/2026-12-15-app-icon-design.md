<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Windows 程序的图标：设计

2026-12-15。用户要求给 Windows 一侧的程序（包括 beringia-ui）做一个好看的 logo 并配置上。计划见
`docs/superpowers/plans/2026-12-15-app-icon.md`。

## 意图

名字取自白令陆桥：冰期里连接亚洲和美洲的那片陆地。用户在多轮候选里选定了第 8 轮第 20 号“雪原远山”：苹果 macOS 风格的超椭圆
图标，画的是一座悬索桥连接两岸雪原，远处有山，天空偏浅。选定前每轮候选都先交给一个审稿子代理按苹果图标标准把关
（用户 2026-12-15）。

改动之前：四个 exe 没有图标资源；面板窗口没有图标；托盘图标是代码里画的紫色圆角方块（#3A2F5C）加一个状态圆点。

## 目标、非目标、反目标

- 目标：
  - beringia-ui.exe、beringia.exe、beringiad.exe、beringia-windows.exe 在资源管理器、任务栏和 Alt+Tab 里都显示这个图标；
  - 面板窗口和 beringia-windows 的窗口显示这个图标；
  - 托盘显示这个图标，状态标记表示 macOS 在运行（绿色圆点）还是已停止（灰色空心环）；
  - 16 到 48 像素各有一张单独画的简化版，不靠大图缩小。
- 非目标：macOS 一侧的图标；安装程序的图标（没有安装程序）。
- 反目标：
  - 生成文件和源文件对不上却没人发现；
  - 构建依赖必须先有生成文件才能把生成文件生成出来。

## 方案

考虑过的三种做法：

1. 每个 crate 的 build.rs 在构建时从 SVG 渲染出图片：构建依赖太重（resvg 要编进四个构建脚本），交叉编译也更慢。
2. 用 `embed-resource` 这类 crate 嵌入图标：多一个依赖，做的事情和直接调用 windres 一样。
3. **选用**：新建 `crates/icon`（beringia-icon）。
   - SVG 是源文件；生成的 ICO 和 PNG 提交进仓库，与已提交的字体子集同一个做法。
   - 生成命令是 `cargo xtask icons`（resvg 渲染）；`--check` 和 xtask 的测试负责核对生成文件和源文件一致。
   - exe 图标：每个程序的 build.rs 调用 `beringia_icon::embed()`。目标是 Windows 时，它用 MinGW-w64 的 windres 编译
     `1 ICON "…/beringia.ico"`，并通过 `cargo:rustc-link-arg-bins` 把生成的对象链接进程序。交叉链接器本来就来自
     MinGW-w64，windres 是同一套 binutils。

## 定下的细节

- ICO 含 16、20、24、32、48（各自单独画的版本）和 64、128、256（大图缩小）八个尺寸，每个都是 PNG。
- 托盘按 `GetSystemMetrics(SM_CXSMICON)` 选 16/20/24/32 中不小于它的最小一张；比 32 还大时用 32。
- 编进程序的 PNG（窗口图标和托盘图）放在特性 `bytes` 之后，只有面板开启这个特性。这样 xtask 和各个 build.rs
  不依赖生成文件，重新生成总能进行。
- beringia-windows 的两个窗口类用 `LoadIconW(instance, 1)` 取 embed 编进去的图标。

## 留给实现者

文件布局、测试的写法。
