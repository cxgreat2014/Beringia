<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 启动 UI 的 pipe 呈现连续性（真机同款）设计

2026-12-07。给计划 `docs/superpowers/plans/2026-12-06-boot-ui-pipe-continuity.md` 提供依据；沿用户选定的方案 A。

## 意图与为什么

客户在 viewer 里看到的开机是：暗色进度条（约 9 s，fill 1→12 px）→ 灰底 Apple 进度条（约 7 s，fill 冻结 12 px）→ 纯黑 42 s → 黑底+指针约 43 s → 桌面（run 启动后约 114 s）。客户把黑屏当成"程序挂了"。

根因（2026-12-06 逆向 + 120 s 逐秒实测，见 `docs/current-issues.md` 与 `docs/research/2026-12-03-display-gate.md`）：真机上 `CoreDisplay::CreateDisplayForCGXDisplayDevice` 通过 `FindDisplayPipeForService` 把 IOFB 与 AGDC pipe 配对（`cgxDevice->0x14c = 1`），`_CoreDisplay_Display_PresentDisplaySurface` 从第一帧起就把同一块 display surface 经 pipe 提交——**合成目标就是呈现面**，启动 UI 与桌面天然连续。Beringia 当前配置里，启动阶段的启动 UI 落在 WindowServer 的 VRAM 合成/`/dev/beringia-fb` 这条旁路（present=2 的 ring 未开时 pipe 会把帧拷进 fb），而 `beringia_present=2` 的 display ring 一旦打开，pipe 改为按 IOSurface id 把另一块 pooled DisplaySurface 发给 gpud；随后 guest 14–17 s 的显示重配置（`MirrorDisplays`/`colorsync.displayservices`/`AmbientDisplayAgent`）重建显示表面，启动 UI 的帧不再进入任何可见输出。ring 上的呈现面是空白/黑，直到登录会话的桌面合成走到 pipe 上。

## 目标 / 非目标 / 反目标

- 目标：一次开机中，viewer 上启动 UI 连续可见（不出现 >5 s 的空白），直到桌面出现；呈现面与合成目标一致（真机语义）。
- 非目标：viewer 侧伪造/兜底画面不作为本设计的验收（方案 B 不采用）；不改 Windows 显示模式；不包含登录会话提速（另项）。
- 反目标：靠放宽检查阈值、延长超时或 viewer 兜底来"通过"；把未定位的窗口重绘问题当作已修复。

## 约束

- 每次 macOS boot 必须有 live viewer（无 headless）。
- 只用 runq/experiment.sh 启动；不改 Windows 显示模式（1920x1080 桌面，2560x1440@144 活动信号）。
- 不把 Apple 二进制或 Apple 生成的伪代码放进仓库；反编译产物留在仓库外（`/home/solar/beringia-work/analysis/ghidra-dump`）。
- 仅本地 commit，不 push；源码/构建/运行/归档四层分离；运行输出不进 git。
- DSMOS key 不读不打印（`BERINGIA_OSK_FILE` 只 stat）。
- 观测 run 用 `BERINGIA_NCPUS=4`；改动 gpud 后 gate run 前需重建 artifacts。
- 运行输出在 `$BERINGIA_WIN_DIR/boot-visual/<ts>`（Windows 侧），脚本在仓库。

## 方案（brainstorming 2026-12-07；用户选 A）

- **A（选用）治本**：让启动阶段的合成目标就是 pipe 的提交面。真机语义（`+0x14c=1`、`PresentDisplaySurface` 单一路径）。
- B 产品兜底：viewer 在黑帧时保持最后一帧/品牌画面。成本低，但不是真机 UI，不满足本次目标。
- C 桥接：把 VRAM 合成面也注册为可呈现面送 ring。作为 A 在"合成面即提交面"意义上的实现手段之一，但依赖 WindowServer 在 ring 打开后仍在更新 VRAM 合成面，需先验证。

## 设计（已决定的 how）

1. **先立验收 oracle**：`tests/gpu/boot_ui_check.py` 读一次 boot 的 viewer 逐秒序列（cap-<epoch-ms>.bmp），断言从第一帧启动画面到第一帧桌面之间没有超过 5 s 的空白段。现有 capture（`20261206-052328`）必须 FAIL（约 85 s 空白）。
2. **把"呈现面"变成可测事实**：gpud 在 `display_publish()` 里按 `BERINGIA_GPUD_PRESENT_TRACE=<path>` 记录每个送到 viewer 的帧（CLOCK_MONOTONIC、surface_id、seed、seq、几何）。工具 `tools/debug/present_trace.py` 汇总面切换。
3. **定位换面事件**：一次带 trace 的 boot，把呈现面的 surface_id 切换时刻与 capture 的黑屏起点、guest 的显示配置事件（`MirrorDisplays` 等）对齐，写进 `docs/research/2026-12-06-boot-presentation-trace.md`。
4. **第一杠杆：消除登录时的显示重配置**：镜像工具 `tools/disk/display-stable.py` 固定显示偏好、禁用 `com.apple.preference.displays.MirrorDisplays`（必要时加 trace 指到的其它显示 agent），`P1_DISPLAY=stable` A/B。验收用 boot_ui_check，并核对桌面模式没有被破坏。
5. **分支决策**：A/B 通过→把 display-stable 设为默认并验收两次 boot；不通过→记录 trace 证据与下一步目标（WindowServer 对重配置的重绘/表面延续），开后续 plan，不在本设计内假装完成。

## 留给 builder 的

checker 阈值在真实 capture 上的标定；trace 字段的最终拼写；display-stable 的禁用清单以 trace 指到的 agent 为准；后续 plan 的范围。
