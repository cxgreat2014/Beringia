<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 显示关联与登录停顿的验证 boot：判定

2026-12-06。对应计划 `docs/superpowers/plans/2026-12-06-display-association-verification.md`（Task 2）；判据来自 `docs/research/2026-12-06-display-association-and-login-rootcause.md` §1.4/§2.3。两轮短 boot（`run-boot-30.sh`，P1_BOOT_SECONDS=40，viewer dump + 窗口抓屏）：

- run `20261206-113855`：display diag 完整（749 行）；login sampler 因 boottime 解析 bug（贪婪匹配到 `usec`）误判 stale guest 而未采样。
- run `20261206-114103`：login sampler 25 个样本完整；display diag 的 3 条 `log show` 在 load 22 下超过 25 s timeout 被截断（已把 timeout 提到 45 s，commit `c9e75d0`；该修复尚无验证 boot）。诊断动作会把“40 s 短 boot”拉长（114103 的 viewer 存活 79.7 s）。
- 两轮的 viewer dump 上 `--boot-window 30` 均失败：113855 在 +19.9 s、114103 在 +14.7 s 的首个黑帧（与换面时刻一致）。

**2026-12-07 更正**：本文初版把 H1 写成“成立（观测级）”，经两个独立 subagent 对照伪代码与 trace 复核后撤回。§1 为更正后的版本；§2 的判据未满足之处也已写明。

## 一、H1（online byte 在早期 open 被锁存为 0）：撤回

run `20261206-113855` 的 `display-diag.log` 与 trace 里可确认的观测值：

- WindowServer 在开机阶段（uptime ~15.8 s）连续 5 次记录：
  `[ERROR] - Setting offline display 0x00000000 main in CGXConstructVirtualFramebuffer`
  `[ERROR] - Setting main display 0x00000000 offline`
  调用栈：`CoreDisplay::AddMainOfflineBreadcrumb ← CGXConstructVirtualFramebuffer ← CGXConstructVirtualFramebufferSet ← setup_virtual_framebuffers ← CGXDisplayDriverInitialize ← WS::Displays::CoreDisplayManager::initialize ← WSInitialize`。
- 同一 boot 的 ioreg（uptime 35 s）：`BeringiaAppleParavirtFramebuffer`（`IOAccelTypes/IOAccelIndex/IOAccelRevision` 全在）下挂着 `display0 <class IODisplayConnect>`，有 `IODisplayEDID`（Beringia 面板）与 `IODisplayParameters`。
- trace 时序：2 s 早期 open `probe open by kernel: IODisplay absent`（行 4250）→ AppleDisplay attach（行 4271）→ WindowServer open `IODisplay present`（行 6524-6525）。

**审计后的判读（H1 不成立）**：

1. **offline 行不是硬件离线判定**。`CGXDisplayDriverInitialize` 的顺序是 `setup_virtual_framebuffers()`（当 `session+0x30 == 0`）→ `CGXOnlineEnabledHardwareDisplayDevices()` 计数 → 计数为 0 才 `_CGXSetDisplaySet(1)`，否则 `_CGXSetDisplaySet(0)`。上述日志正是**构造虚拟显示 0** 时把它标为 offline 的固定行为，出现在硬件在线数统计之前；它不证明硬件 `ROInfo+0x128 == 0`，也不证明最终选了虚拟集。T13 早期笔记早已写明：offline 消息每轮 boot 都出现，与有无 pipe 无关。
2. **早期 open 不可能锁存 online byte**。CoreDisplay 的每个 connect 都由 `IOFramebufferServerOpen` **新分配一条零初始化记录**（service 经 `IOConnectGetService` 得到），其 `conn+0x9c` 在 `IOFBCreateSharedCursor` 内的 `IOFBUpdateConnectState` 里按 `IODisplayForFramebuffer(*conn)` 计算。我们 kext 的 `self->open()` 不是 CoreDisplay 的 `IOFramebufferOpen`，不产生也不更新这条记录。“早期 open 时 IODisplay absent”只说明 2 s 时 IODisplay 还没 attach，说明不了 byte 的值。
3. **H2（IOPresentment 因无关联而关闭）被同一 boot 的 trace 直接否证**：WindowServer `transaction_begin/end`、`resourceTypeForIOSurface`、`prepare`、`validateTransaction`、`submitTransaction #1`、`display ring 1 open: presents go to beringia-gpud by IOSurface id`，以及 `10683 ms: 38 presents … 38 sent … 38 answers: 38 shown`——本配置下 pipe 事务与 ring 呈现都在工作。关机时 `FindDisplayPipeForService` 的 miss 发生在哈希表拆除之后，不能证明运行时从未有过关联。

**结论**：H1 作为“已证根因”撤回；H2（iop 无效可由 `+0x14c=0` 解释）也不成立。显示关联与在线判定的实际状态需要下面的测量，不能由现有日志推定。

## 二、登录停顿：pcpu 未饱和、U 状态等待存在，负载构成未拆分

run `20261206-114103` 的 25 个样本（guest 端单 ssh 会话，每秒 `sysctl vm.loadavg` + `ps -A -o pid,stat,wchan=,pcpu,comm` 前 12）：

- 覆盖 uptime 18.16–51.17 s；**loadavg 全程 12.5–15.9**；
- 前 12 进程的 %cpu 合计：24–31.5 s 窗口内均值 152.6%、窗口内峰值 245.9%（4 核 = 400%）；全 25 样本的均值 179.7%、最大单点 319%（48.3 s）——**pcpu 没有被跑满**；
- 24–31.5 s 窗口内前 12 行的进程状态分布：R=21、S=34、**U=17（约 24% 不可中断等待）**；
- 单核热点：**`/usr/libexec/lsd`（pid 326，R 状态）在窗口内 89.8/93.7/93.0%，34.9–37.1 s 为 96.8/97.3/99.8%**——持续占满 1 个核（4 核中），下一步的 spindump 必须把它计入。

同一轮（run `20261206-113855`）的 spawn 停顿：`18:39:34.1→37.1` 有 **3.02 s** 无 WILL_SPAWN（与 023527 的 2.84/3.66 s 同形）。按 boottime（18:39:03.2）折算，该停顿在 uptime ~31–34 s，与 24–31.5 s 采样窗口只重叠 0.6 s；按停顿对齐的样本仍显示 25–30% 的 U 状态，方向不变。该 boot 最大的 3.47 s 停顿（39.30–42.77）与 diag 自身的 `log show` 起始同刻，疑似诊断造成，未采用。

**判据未满足之处（审计要点）**：113855 有停顿却没有 CPU 样本（sampler 的 boottime 解析 bug），114103 有样本却没有同一 run 的 spawn 时间线（diag 被 timeout 截断）。所以“lsd 在停顿里 96.8/97.3/99.8%”只是观测值，**没有同一 run 的证据证明那几帧处于停顿**；计划的“同 boot 停顿+CPU”判据尚未满足。

**判定（按计划预先写好的判据）**：top-3 峰值 231.7%（< 3），但 loadavg 12.5–15.9 ≥ 8 且存在 21 个 R 状态行——**按字面第二个分句成立**。因此本轮只能给出弱形式：**“pcpu 未饱和、存在 U 状态等待；loadavg 中可运行需求与阻塞各占多少未解决，该判据对本负载不适用”**，不能写成“空闲等待/内核阻塞已证”。可确认的机制只有“停顿期间没有新的 spawn 事件、系统日志同步变静”（023527 与 113855 两轮同形）与“U 状态等待存在”；“launchd 队列为空”无法从现有日志推出。

下一步：同 boot 的 gap 触发式 wait-chain 抓取（停顿发生时对 launchd/lsd/kernel 做 `sample`/`spindump`），并按同一时钟记录 guest per-vCPU 与 host 调度遥测；计入 lsd 的单核占用。边界：`ps %cpu` 是衰减平均、只取前 12 行；采样器自身的 `ps/sort/head` 可见（3–50%）；首样本在 uptime 18.16 s（SSH 比计划晚）。

## 三、下一步（替换原 A/B）

原计划的“connect 提前 / 去掉 2 s 早期 open”的 A/B 已撤回：早期 open 无法锁存 online byte（§1.2），去掉它不会改变 connect 记录。改为两条决定性测量：

- **显示集与 connect 字节**：在 WindowServer 的 `IOFBCreateSharedCursor` 记录 conn+0x9c、fb regID、`IODisplayForFramebuffer` 的结果；在显示注册处记录硬件 `ROInfo+0x128` 与随后 `CGXSetDisplaySet` 的实际入参（0=硬件集 / 1=虚拟集）。这一条同时判定“硬件是否离线”和“选了哪一套显示”。
- **启动 UI 面的生命周期**：跟踪 DisplaySurfacePool 的 current/index、surface use count、create-vs-reuse 决策、sid 2 的析构/释放，以及显示模式重配置的代际——区分“面被销毁”“面被保留但不再被呈现”“正常 pool 轮换”。pipe 的 send-vs-copy 是驱动自身策略（先 send、失败才 copy），fb 冻结本身不构成换面的证据。
- **登录**：同 boot 的 gap 触发式 wait-chain 抓取（停顿发生时对 launchd/lsd/kernel 做 `sample`/`spindump`），并按同一时钟记录 guest per-vCPU 与 host 调度遥测。
