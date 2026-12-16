<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 启动 UI 到显示 ring 的交接：呈现面 trace 证据

2026-12-07。支撑 `docs/superpowers/plans/2026-12-06-boot-ui-pipe-continuity.md` 的 Task 3；回答“呈现面在何时换成哪块、启动 UI 为何不再出现”。

## 测量与数据

- **run `20261206-052329`**（P1 boot，gate off，perf bundle，4 vCPU），viewer/fb 逐秒序列在 `C:\Users\solar\xnu-work\boot-visual\20261206-052328`（`cap-*.bmp` 322 帧、`fb/*.png` 253 帧）。
- **gpud 的 PRESENT 轨迹**：`gpud.log` 里已有的 `FRAME ring=… seq=… sid=… guest_ns=… recv_ns=…` 行（每秒首个 PRESENT 一条，1 Hz），用 `tools/debug/present_trace.py` 汇总（本计划的 Task 2 复用既有轨迹，不新增 gpud 代码）。
- **窗口侧**：`tests/gpu/boot_ui_check.py` 对 capture 的分类时间线（boot/blank/desktop 与 gap）。
- **guest 侧**：`trace.txt` 的 `BeringiaDisplayPipe` 周期行；显示配置事件来自同配置的 decoded 日志（`p1/ulog-20261206-023527`，见下）。

## 时间线

| guest 时间 | 墙钟（JST，约） | 证据 | 事件 |
|---|---|---|---|
| 0–1 s | 05:23:34 | fb 首帧 | 启动画面（暗色条）出现；bar fill 1→12 px 在涨 |
| ~14.5–15 s | 05:23:46–48 | fb 在 05:23:46 后 253 帧逐字节相同；pipe trace `10090 ms: 49 presents (4.8/s), 0 copied, 49 sent` | **display ring 打开**：pipe 停止把帧拷进 fb（fb 冻结在灰底 Apple + bar 12 px） |
| **14.75 s** | ≈05:23:48 | `FRAME … sid=2 … guest_ns=14754285852` | **ring 上的第一帧：sid 2，整轮 run 只出现这一次**（启动 UI 的表面） |
| **16.53 s** | ≈05:23:49.5 | decoded 日志 `loginwindow/142/com.apple.preference.displays.MirrorDisplays [252]` spawn；`colorsync.displayservices` 16.73 s；`AmbientDisplayAgent` 14.4 s | **显示配置**（登录阶段）：WindowServer 创建新的双缓冲显示面 |
| **16.53 s** | ≈05:23:49.5 | `FRAME … sid=3 … guest_ns=16532699405` | 呈现面 **sid 2 → sid 3** |
| **18.73 s** | ≈05:23:52 | `FRAME … sid=5 … guest_ns=18734159834`；capture blank 自 T+14（≈05:23:51） | 呈现面 **sid 3 → sid 5**；viewer 的 link 在此表面 attach，画面变纯黑 |
| 18.7–109 s+ | — | `surfaces: sid 2 n=1, sid 3 n=93, sid 5 n=87` | 3/5 双缓冲交替，**sid 2 不再出现** |
| ~guest 78–110 s | 05:25:11（checker 首帧 desktop） | capture `desktop at T+94`，content 0.245 | 桌面画进 3/5 表面，黑色结束 |

墙钟与 guest 的锚点：fb 首帧 05:23:34 ≈ guest 1 s（boot graphics 起点），据此 guest 14.75 s ≈ 05:23:48、16.5 s ≈ 05:23:49.5、18.7 s ≈ 05:23:52；与 capture 的 blank 起点（T+14，≈05:23:51）在 1–2 s 内一致。

## 四个问题的答案

1. **ring 打开后的第一帧**：guest 14.75 s，`sid=2`，而且是整轮唯一的 sid 2 帧——启动 UI 的表面只被呈现过这一次。
2. **何时换面、换成哪块**：`sid 2 → sid 3` 在 guest 16.53 s（与显示配置同刻）；`sid 3 → sid 5` 在 18.73 s；此后是 3/5 双缓冲（93/87 帧）。**sid 2 再也没有回来**。
3. **与黑屏起点的关系**：capture 的 blank 从 T+14（≈05:23:51）开始，恰在 sid 5 首次出现（18.7 s ≈ 05:23:52）前后；viewer 的 link 就是在这块新的（空白）表面上 attach 的，所以客户从进度条画面直接切到黑屏。
4. **同时刻的 guest 事件**：登录阶段的显示配置（`MirrorDisplays` 在 guest 16.53 s spawn，`colorsync.displayservices` 16.73 s）。新表面在 viewer 上完全空白（capture 的 blank 帧 content 0.000，直到 T+94 桌面帧 content 0.245）。

## 机制结论

**启动 UI 的显示面（sid 2）在 ring 打开时被呈现了一次；紧接着的登录显示配置（guest 16.5 s）让 WindowServer 改用新建的双缓冲显示面（sid 3/5），这只承载桌面；启动 UI 没有被重新合成进新表面，因此 guest 14.8 s 之后没有任何输出再携带它。** fb 的冻结（ring 打开后 pipe 不再拷贝）与 80 s 黑屏是同一事件的两个侧面：前者是拷贝路径关闭，后者是呈现面切换到了没有启动 UI 的新表面。

这与真机的差别在显示面连续性：真机上 `FindDisplayPipeForService` 让启动 UI 与桌面共用同一个 display surface（`_CoreDisplay_Display_PresentDisplaySurface` 的 `+0x14c=1` 条件），重配置只是重绘同一窗表；这里的重配置换了一套新面，且启动 UI 的窗表没有跟过去。

## 边界与待验证

- FRAME 轨迹是 1 Hz；换面时刻的精度约 ±1 s。若后续 A/B 需要更细，再把 per-frame trace 加进 `display_publish()`。
- stable 变体**没有在 guest 内验证 launchd override 生效**：null 只能算“未观察到变化”，不能证明“禁用生效且无影响”。要把该排除升级为已证，下一次 stable boot 应在 guest 内记录 `launchctl print-disabled system` 与 `gui/501`（含 `com.apple.preference.displays.MirrorDisplays` 的状态）。当前不重跑：DisplaySurfacePool 候选是按机制（`useIOP` + `displaySurfaceUsesIOSurface` 正是 Display::GetCurrentSurface/GetNextSurface 的闸门）选出的，不依赖这条排除。
- 显示配置事件的引用来自同配置的 decoded 日志（`20261206-023527`）；`20261206-052329` 的 `trace.txt` 只有内核行，没有 userspace 的 MirrorDisplays 行（console 抓取差异），但两者的 guest 启动链一致，且 052329 自身的 `BridgingDisplayPipe` 行与 gpud FRAME 时间线吻合。
## A/B：禁用登录时的显示配置（2026-12-07）

- 变体 `P1_DISPLAY=stable`：`tools/disk/display-stable.py` 在 launchd override（`disabled.plist`、`disabled.501.plist`）里禁用 `com.apple.preference.displays.MirrorDisplays` 与 `com.apple.displaypolicyd`；run-p1.sh 的 patch 链调用，summary 记 `display=stable`。
- run `20261206-055002`，capture `C:\Users\solar\xnu-work\boot-visual\20261206-055002`（327 viewer + 304 fb 帧）。
- **`boot_ui_check`：FAIL**——boot T+0、blank 自 T+14、desktop T+86；**blank 段 72.0 s**（baseline 80.0 s，形状相同；旧记 71.0 s 是因为 +14 s 的 mean 1.4 黑帧带一条暗条被旧分类误判为 boot，oracle 修正后该帧正确记为 blank）。
- 同轮 FRAME 轨迹：`surfaces: sid 2 n=1, sid 3 n=88, sid 5 n=96, sid 52 n=1`；**`sid 2` 仍只在 guest 14.5 s 出现一次**，`2→3 @16.3 s`、`3→5 @18.4 s`，此后 3/5 双缓冲——与 baseline（14.75/16.5/18.7 s）几乎完全一致。
- 桌面未破坏：桌面帧仍 1280x800、content 0.245，与 baseline 相同。
- **结论（暂定）：没有观察到 `MirrorDisplays`/`displaypolicyd` 改变了换面时间线，但这两个 job 的禁用是否在 guest 内生效未经验证**（本轮没有 userspace 日志，也没有记录 `launchctl print-disabled`）。若 launchd 忽略了 override，这一轮就等同于 baseline，null 不可解读。可观察到的部分：换面时间线与 baseline 几乎一致；换面仍在 WindowServer/CoreDisplay 的显示设置内部（guest ~14–16.5 s 的首次显示面建立/模式设置）。下一目标见 `docs/research/2026-12-06-boot-presentation-decision.md`。

## 更正（2026-12-07 双审计）

本文的因果读法未获证实：`sid 2` 只出现一次与 fb 冻结，不足以证明“显示重配置放弃了启动 UI 的面”。pipe 的 send-vs-copy 是驱动自身策略（先 send、失败才 copy），fb 冻结是正常行为；`CGXConstructVirtualFramebuffer` 的 offline 行发生在 `CGXOnlineEnabledHardwareDisplayDevices()` 计数之前，是虚拟显示 0 的构建行为，不是硬件离线判定；DisplaySurfacePool 的保留/析构/轮换未测量。后续判定以 `2026-12-06-display-association-boot.md` 与 `2026-12-06-problem-audit.md` 的更正为准。
