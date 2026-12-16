<!-- SPDX-License-Identifier: GPL-2.0-only -->
# iop（DisplaySurfacePool）A/B：启动 UI 的换面没有被消除

2026-12-06。对应计划 `docs/superpowers/plans/2026-12-06-boot-ui-iop.md` 的 Task 2（run `20261206-062759`）；回答"打开 CoreDisplay 的 pool 路径能否让启动 UI 连续呈现到桌面"。

## 变体与注入证据

- `P1_COREDISPLAY=iop` → patch 链的 `core-display-prefs.py "$m" 1 1`（`useIOP`、`useIOP_onNVIDIA/AMD/APV/IG`、`displaySurfaceUsesIOSurface` 全部 true）；`display=default`、boot-only、240 s 逐秒抓屏（161 viewer + 152 fb 帧）。
- 注入有 patch 级实证（与 stable A/B 不同）：`evidence-20261206-062759/experiment.log` 的 patch 行是 `core-display-prefs.py "$m" 1 1`，工具输出 `core-display-prefs: useIOP = true (and per-GPU switches)`、`displaySurfaceUsesIOSurface = true`、`wrote /tmp/tmp.RhHpneLJa9/Library/Preferences/com.apple.CoreDisplay.plist`（run 镜像的挂载点）。
- boot-only 路径在 phase B 之前退出，不写 `summary.txt`；开关的证据以上面的 experiment.log 为准。

## 行为

- **`boot_ui_check`：FAIL**——boot T+0、blank 自 T+18、desktop T+105；**blank 段 87.0 s**（baseline 80.0 s，stable 72.0 s）。桌面帧正常（mean 61.8、content 0.245）。
- **gpud FRAME 轨迹**：`surfaces: sid 2 n=1, sid 3 n=19, sid 5 n=30`；**`sid 2` 首次且唯一 @ guest 18.9 s**，`2→3 @20.0 s`、`3→5 @24.2 s`。baseline 为 14.75 / 16.5 / 18.7 s。
- 序列形状与 baseline 相同：启动 UI 的表面只被呈现一次，随后被桌面面（sid 3/5）替换；差别是交接整体晚约 4 s、blank 长 7 s。

## 判定

**DisplaySurfacePool 预置没有带来显示面连续性。** 两个闸门（`useIOP`、`displaySurfaceUsesIOSurface`）都写入了 run 镜像，但 `sid 2` 仍只出现一次、仍被新的双缓冲桌面面替换——pool 路径本身不是"启动 UI 与桌面共用同一个 display surface"的开关。定性上不存在"介于两者之间"的模糊（换面照旧发生），按计划 Review Focus #5 不补第二次 boot。

解释边界：

- 预置写入是实证；WindowServer 是否真的走进 `Display::GetCurrentSurface/GetNextSurface` 的 pool 分支没有 in-guest 观测（需要 guest 日志或读 plist 的启动期检查）。若未走进，本结果说明"闸门未生效"；若走进了，说明"pool 路径也不给连续性"。两种解释都否定了这条路线作为修复。
- +4 s 的交接延迟可能是 pool 预置的副作用，也可能是 run 间抖动（单次 run）；不作为结论。

## 决策与下一步

- 默认配置保持 `core-display-prefs.py "$m" 1 0`（FAIL 分支）；`P1_COREDISPLAY` 开关保留为后续实验位（例如与 kext 时序改动同跑）。
- 下一步：**逐帧定位换面**——viewer 每帧把呈现的 buffer dump 成 `cap-*.bmp`（`BERINGIA_VIEWER_DUMP`），替代 1 Hz 窗口抓屏做高频诊断；精确定位 `sid 2` 最后一次 present 与 `sid 3` 第一次 present 之间的路径。随后是 kext 的 `setDisplayMode`/online 通知时序。
