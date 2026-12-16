<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 启动 UI 连续性：A 路线第一阶段决策（2026-12-07）

对应计划 `docs/superpowers/plans/2026-12-06-boot-ui-pipe-continuity.md` 的 Task 5（FAIL 分支）。用户选择方案 A（让启动阶段的合成目标就是 pipe 提交面、真机同款）。

## 本计划交付了什么

- **验收 oracle**：`tests/gpu/boot_ui_check.py`（viewer 逐秒序列；boot→桌面之间 blank 段 >5 s 即 FAIL；7 个单元测试）。baseline `20261206-052328`：blank 80.0 s。
- **呈现面时间线**：`tools/debug/present_trace.py` 解析 gpud 既有的每秒 `FRAME … sid=…` 轨迹。baseline `20261206-052329`：**sid 2 只在 guest 14.75 s 出现一次**（启动 UI 的表面），`2→3 @16.5 s`、`3→5 @18.7 s`，之后 3/5 双缓冲；黑屏起点与 sid 5 首次出现重合。
- **A/B**：`P1_DISPLAY=stable`（禁用 `com.apple.preference.displays.MirrorDisplays` + `com.apple.displaypolicyd`）run `20261206-055002`：checker **FAIL**（blank 72.0 s）；`sid 2` 仍只出现一次（guest 14.5 s），`2→3 @16.3 s`、`3→5 @18.4 s`——与 baseline 几乎相同。**在本轮可观察的证据下，没有看到这两个 agent 影响换面；但 override 是否在 guest 内生效未经验证（无 userspace 日志、无 `launchctl print-disabled` 记录），该排除是暂定的。**

## 结论

换面发生在 WindowServer/CoreDisplay 的显示设置内部（guest ~14–16.5 s 的首次显示面建立/模式设置）；“由登录阶段某个 launchd agent 触发”这一层没有被观察到证据，但 stable A/B 的 override 生效性未验证，故这一条保持暂定。启动 UI 的表面（sid 2）被新的双缓冲显示面（sid 3/5）替换，且启动 UI 没有被重新合成进新面。与真机的差别仍是显示面连续性（真机上 `FindDisplayPipeForService` 让启动 UI 与桌面共用同一个 display surface）。

## 下一步目标（后续 plan 的输入）

按可疑度排序，全部可用 **boot-only runner**（`P1_BOOT_ONLY=1`，约 3 分钟/次）+ `boot_ui_check` + `present_trace.py` 验收：

1. **DisplaySurfacePool 路径**：`tools/disk/core-display-prefs.py` 支持 `useIOP` 与 `displaySurfaceUsesIOSurface=true`（T13 研究里 Display::GetCurrentSurface/GetNextSurface 走 DisplaySurfacePool 的两个闸门）。当前 P1 patch 传 `1 0`（IOP 关）。试 `1 1`：若 WindowServer 从 boot 起就用 pooled IOSurface 作为显示面（正是 pipe 提交的那种面），启动 UI 可能被合成进同一表面。这是最便宜且机制最对口的候选。
2. **逐帧 present trace**：把 trace 加进 `display_publish()`（计划 Task 2 的原始方案），精确定位 sid 2 的最后一次 present 与 sid 3 的第一次 present 之间发生了什么（1 Hz 轨迹的 ±1 s 精度不够时）。
3. **kext 侧显示设置/通知时序**：pipe 的 `setDisplayMode`/online 通知与 `BeringiaDisplayPipe` 计数器在 guest 14–16 s 的行为；若显示面的建立由这些通知驱动，调整时序让 WindowServer 从一开始就使用最终表面。

## 明确不做的

- 不以 viewer 侧兜底（方案 B）冒充修复；本计划的验收只认 boot_ui_check 在真实 boot 上的 PASS。
- 不把这次 A/B 的 null 结果解读为“显示面无法连续”；它只是没有观察到 agent 触发这一层的证据（stable 变体的 launchd override 生效性未验证，排除暂定；如需证实，下一次 stable boot 记录 `launchctl print-disabled system|gui/501`）。

## 更正（2026-12-07 双审计）

本文的“换面发生在 WindowServer/CoreDisplay 显示设置内部”只是时序观察，未证明因果；启动 UI 的面（sid 2）只出现一次，不能直接读作“被新面替换且未重合成”。DisplaySurfacePool 的保留/析构/轮换未测量；pipe 的 send-vs-copy 是驱动自身策略，fb 冻结是正常行为。后续以 `2026-12-06-display-association-boot.md` 与 `2026-12-06-problem-audit.md` 的更正为准。
