<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 问题审计（当前与历史）：证据、根因状态与最小判别动作

2026-12-06。**2026-12-07 双审计更正版**：本文初版的若干结论（H1 的 online-byte 锁存机制、offline 行即硬件离线判定、8 vCPU 无帮助、网络归因、SCK 偏好路径）经两个独立 subagent 对照伪代码与原始日志复核后撤回或降级，本文已按证据强度重写。

方法：系统化调试 Phase 1 的全量问题审计，不新增 boot、不提出修复。分级：**已证（观测级）**／**假设（待验证）**／**未明**／**已修**。§12 单列被证据推翻的旧结论。

## 1. 启动 UI 黑屏（进度条 → 黑屏 + 光标）

**观测事实**：

- `sid 2`（启动 UI 的面）整轮只呈现一次（guest 14.75/18.9 s），之后为 sid 3/5 双缓冲；ring 打开后 pipe 不再往 fb 拷贝（驱动先 send、失败才 copy 的自身策略），fb 冻结；viewer 在 +14/+18 s 起黑屏，`--boot-window 30` 失败（113855 +19.9 s、114103 +14.7 s）。
- 同一验证 boot 里，WindowServer `transaction_begin/end`、`submitTransaction #1`、`display ring 1 open`，以及 `10683 ms: 38 presents … 38 shown`——**pipe 事务与 ring 呈现在工作**。

**因果解释未证实（更正）**：初版的“H1：早期 open 锁存 online byte → 显示注册为 offline → 换面”撤回。

1. `CGXConstructVirtualFramebuffer` 的 offline 行发生在 `setup_virtual_framebuffers()`（在 `CGXOnlineEnabledHardwareDisplayDevices()` 计数之前），是**虚拟显示 0** 的固定构建行为，不是硬件离线判定（T13 早期笔记：每轮 boot 都有，与有无 pipe 无关）。
2. CoreDisplay 的每个 connect 由 `IOFramebufferServerOpen` 新分配零初始化记录，`conn+0x9c` 在 `IOFBCreateSharedCursor` 的 `IOFBUpdateConnectState` 里按 `IODisplayForFramebuffer(*conn)` 计算；我们 kext 的 `self->open()` 不产生也不更新该记录，**早期 open 无法锁存 online byte**。
3. 关机时 `FindDisplayPipeForService` 的 miss 发生在哈希表拆除之后，不能证明运行时无关联。

**下一步**：① 在 `IOFBCreateSharedCursor` 记录 conn+0x9c、`IODisplayForFramebuffer` 结果、硬件 `ROInfo+0x128` 与 `CGXSetDisplaySet` 入参（0/1）；② 跟踪 DisplaySurfacePool 的生命周期（sid 2 的 use count/析构/create-vs-reuse）与显示模式重配置代际，区分“面被销毁 / 保留但未呈现 / 正常 pool 轮换”。

## 2. 显示管道呈现（T13）

**管道在工作；offline 行与关机 miss 都不是判据**。三道闸（online byte、pipe 独占、plane surface 绑定）中，online byte 的值与硬件集合选择尚未测量；`FindDisplayPipeForService` 在关机时的 miss 无意义；同一验证 boot 中 WindowServer 提交了 type-4 事务且 ring 呈现 38/38 shown。**下一步**：创建时刻的 `FindDisplayPipeForService` 命中与 pipe 指针、conn+0x9c 与 `CGXSetDisplaySet` 入参；pipe 注册方向在测量后再定。

## 3. 登录慢（Dock 41–60 s、桌面 78–110 s）

**判据未满足之处**：两轮 boot 不能给出同一 run 的“停顿+CPU”观测——113855 有 3.02 s 停顿却没有样本（sampler 的 boottime 解析 bug），114103 有 25 个样本却没有同一 run 的 spawn 时间线（diag 被 timeout 截断）。所以“lsd 在停顿里 96.8/97.3/99.8%”只是观测值，不是停顿期实测。

- 样本（114103）：loadavg 12.5–15.9；24–31.5 s 窗口前 12 进程 %cpu 合计均值 152.6%、峰值 245.9%（全 25 样本均值 179.7%、最大单点 319%）；R21/S34/U17（~24% U）；lsd 窗口内 89.8/93.7/93.0%。
- 判据：top-3 峰值 231.7%（< 3）但 loadavg ≥ 8 且有 R 行，字面第二分句成立 → 只能写弱形式：**pcpu 未饱和、U 状态等待存在、loadavg 拆分未解决、该判据对本负载不适用**。“launchd 队列为空”无法从现有日志推出。
- AmbientDisplayAgent 的 8 s 已证是 launchd 节流（`Pushing respawn out by 8 seconds`），不是 spawn 卡顿。

**下一步**：同 boot 的 gap 触发式 wait-chain 抓取（停顿发生时对 launchd/lsd/kernel 做 `sample`/`spindump`），并按同一时钟记录 guest per-vCPU 与 host 调度遥测；在那之前不下“加 vCPU 无用”的结论。

## 4. ScreenCaptureKit 权限弹窗（capture-probe）

**机制已识别，消除路径未验证**。

- 弹窗不是 TCC 弹窗，而是 replayd 的“绕过系统私密窗口选择器”同意框（`SCREENCAPTUREKIT_USER_ALERT_TITLE/BODY`，TCC 对 capture-probe 已 Allowed）。
- `com.apple.private.screencapturekit.noprompt` entitlement 路径存在（`hasEntitlementToSkipAlert` → `shouldSkipAlertWithContentFilter`）；ad-hoc 签名是否被接受未验证。
- **偏好路径更正**：`forceBypassScreenCaptureAlert` 是 **MDM 强制偏好**（`CFPreferencesAppValueIsForced`），没有 `os_variant_allows_internal_security_policies` 闸门；该闸门属于 `com.apple.replayd` 的 **`SCKDisablePermissionAlertEntitlement`**（`hasAlertDefaultOverrideEnabled`）。
- 观测 boot 失效的原因（旧 dnsmasq lease 指向上一轮 guest）是推断，没有记录 boot uuid/时间的身份核验。

**下一步**：干净 boot 后给 capture-probe 签 noprompt entitlement，观察 replayd 日志与 `SCREENCAPTUREKIT_USER_ALERT_*`；phase B 的重启提供第二次捕获机会。

## 5. 帧率（P1 ≥55 capture fps，实测 ~6.8/9.05）

- **8 vCPU 对照不能下“无帮助”结论**：042539 与基线 025613 的 commit 与全部 artifact 哈希不同，且 viewer fps 为 7.9（8 核）vs 7.4（4 核）——方向相反。可说的只有“一轮非同工件的 8 核 run 仍未过 55 fps 门槛”。
- 串行完成链（XCM `wait_async` 15.87/16.25 ms、`get_bytes` **9.07/10.31 ms**、`flush` ~9–10 ms，每帧 5–9 次同步完成 → 7–10 fps）来自一次插桩 run（2026-12-06-p1-present-root-cause），是该 run 的强证据，非跨 run 复现的根因。
- readback offload（patch 0005）是**服务循环/轻调用测试**的 A/B（未打补丁 222 ms → 打后 0.16–0.25 ms），不是端到端 FPS 提升的证明。
- CPU 合成（WindowServer 拖动 140–177%、vCPU 88–97% busy）来自历史 VRAM/Chrome 配置，不是同一 remote-Metal 配置；“两条并行瓶颈”只能作为两条各自测得的瓶颈记录。
- 待做：B7 guest transaction gate、条件 Z1 direct write。

## 6. mds 挂载卷后 crash-loop

crash-loop **已证**；“缺 Data 卷导致”是**假设**（mds 二进制受 DSMOS 保护，结论由日志推断）。下一步：APFS 容器化（P3）；期间 `BERINGIA_SHARES=none` 规避。

## 7. 网络（WSL 新连接中断、部分站点超时）

**run 相关性已证**（XNU 运行期间 Linux 新连接失败、停止后恢复）；**根因是假设**：证据指向宿主代理/TUN 路径，但 guest 流量触发未测量，缺 host-TUN-off 对照。静态站点/代理可达性问题（`current-issues.md:58`）是另一件已记录的事。反连 SOCKS 代理可用。

## 8. iconservicesagent 与图标缓存

图标渲染已修（Mesa 补丁）；iconservicesagent 仍 14× 重启；**收割安装的 store 在 run `000410` 中被重建**（一次观测，非每轮必现）；与 LaunchServices DB 的关系未验证。下一步：LS DB 与 store 一起收割，或复用已 boot 过的 golden 副本。

## 9. WSL 挂起（ring run 结束，一次）

发生已证（四次 ring run 中一次）；根因未知，console log 量只是候选。下一步：减少 ring run 的 console 量并观察。

## 10. hosted CPU halt 导致 VM 重置

机制已修（向量转发、NMI recall、debug knobs）；自然失败未复现。

## 11. WindowServer on CPU Metal

已配置规避：sandbox 禁 JIT → llvmpipe 无法运行；WindowServer 留在 VRAM 路径，Metal 只给应用。

## 12. 被证据修正的旧结论（审计要点）

| 旧结论 | 修正 |
|---|---|
| H1：早期 open 锁存 online byte → 显示注册为 offline | **撤回**：offline 行是虚拟集构建（在硬件计数之前）；connect 记录每次新建，早期 open 无法锁存 byte |
| H2：IOPresentment 因无关联关闭 | 同一 boot 的 transaction_begin/end、submitTransaction、38 presents/38 shown 在工作；关机 miss 发生在哈希表拆除后 |
| “lsd 在停顿里 96.8/97.3/99.8%” | 观测值，无同一 run 的 spawn 时间线证明停顿（同 boot 判据未满足） |
| `+0x14c` 是 present 的闸门 | 基本呈现不受其门控；它用于 DumpSurface、`WaitUntilPresentIsActive` 的 IOPresentment 事务收集、`ModeChanged` 等，并非“只”用于事务收集 |
| 登录“CPU 饱和是主因” | 样本 pcpu 未饱和；但 loadavg 拆分未解决，判据对本负载不适用 |
| AmbientDisplayAgent 8 s spawn 卡顿 | launchd respawn 节流 |
| stable A/B 排除了显示配置 agent | override 生效性未验证，排除降为暂定 |
| 8 vCPU 无帮助 | 对照工件不同、viewer fps 方向相反，不能下结论 |
| forceBypassScreenCaptureAlert 受 internal security 限制 | 它是 MDM 强制偏好；internal-security 闸门属于 `SCKDisablePermissionAlertEntitlement` |

## 13. 当前真正阻塞的三件事

1. **显示集与启动 UI 面的生命周期**：conn+0x9c/`ROInfo+0x128`/`CGXSetDisplaySet` 入参，以及 sid 2 的保留/析构/轮换——这是判定黑屏根因的下一步证据。
2. **登录停顿的等待对象**：同 boot 的 gap 触发式 wait-chain 抓取 + 同一时钟的 guest/host 调度遥测。
3. **SCK 弹窗消除**：干净 boot 上的 noprompt entitlement 验证。
