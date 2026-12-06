# 显示关联与登录停顿的验证 boot：判定

2026-12-06。对应计划 `docs/superpowers/plans/2026-12-07-display-association-verification.md`（Task 2）；判据来自 `docs/research/2026-12-07-display-association-and-login-rootcause.md` §1.4/§2.3。两轮短 boot（`run-boot-30.sh`，P1_BOOT_SECONDS=40，viewer dump + 窗口抓屏）：

- run `20261206-113855`：display diag 完整（749 行）；login sampler 因 boottime 解析 bug（贪婪匹配到 `usec`）误判 stale guest 而未采样。
- run `20261206-114103`：login sampler 25 个样本完整；display diag 的 4 条 `log show` 在 load 22 下超过 25 s timeout 被截断（已把 timeout 提到 45 s，commit `c9e75d0`）。

## 一、H1（online byte 在 IODisplay 出现前被锁存为 0）：成立（观测级）

run `20261206-113855` 的 `display-diag.log`：

- WindowServer 在开机阶段（guest 时间 18:39:18.787，uptime ~15 s）连续 5 次记录：
  `[ERROR] - Setting offline display 0x00000000 main in CGXConstructVirtualFramebuffer`
  `[ERROR] - Setting main display 0x00000000 offline`
  调用栈：`CoreDisplay::AddMainOfflineBreadcrumb ← CGXConstructVirtualFramebuffer ← CGXConstructVirtualFramebufferSet ← setup_virtual_framebuffers ← CGXDisplayDriverInitialize ← WS::Displays::CoreDisplayManager::initialize ← WSInitialize`。
- 同一 boot 的 ioreg（uptime 35 s）显示显示栈是完整的：
  `BeringiaAppleParavirtFramebuffer`（`IOAccelTypes/IOAccelIndex/IOAccelRevision` 全在）下挂着
  `display0 <class IODisplayConnect>`，有 `IODisplayEDID`（Beringia 面板）与 `IODisplayParameters`。
- 接线：`063602` 的 trace 里，我们自己 ~2 s 的早期 open `probe open by kernel: IODisplay absent`，而 WindowServer 的 open `probe open by WindowServer: IODisplay present`——即 online byte（`IOFBConnect+0x9c bit0 = IODisplayForFramebuffer != 0`，CoreDisplay 构造 Framebuffer 时只算一次）的取值时刻早于 IODisplay 的出现。

结论：**显示被 CoreDisplay 以虚拟/离线路径注册（offline 决定性发生），而发生时刻系统尚无 IODisplay**，与 H1 的机制一致。H2（DisplayPipe 在 fb regID 下未登记，pipe regID 0/无 provider）仍是独立的第二道闸，本轮未直接验证；iop A/B 的无效与 `+0x14c=0` 一致。

## 二、登录停顿：不是 CPU 饱和，是内核路径阻塞

run `20261206-114103` 的 25 个样本（guest 端单 ssh 会话，每秒 `sysctl vm.loadavg` + `ps -A -o pid,stat,wchan=,pcpu,comm` 前 12）：

- 覆盖 uptime 18.4–51.4 s；**loadavg 全程 12.5–15.9**；
- 前 12 进程的 %cpu 合计：均值 ~153%、峰值 319%（4 核 = 400%）——**CPU 没有被跑满**；
- 24–31.5 s 窗口内前 12 行的进程状态分布：R=21、S=34、**U=17（约 24% 不可中断等待）**；
- 窗口内单进程 CPU 都很低（最高 8.6%），不存在“某个进程吃满 CPU”的热点。

同一轮的 spawn 停顿在 run `20261206-113855` 里复现：`18:39:34.1→37.1` 有 **3.02 s** 无 WILL_SPAWN（与 023527 的 2.84/3.66 s 同形），且停顿窗口前后 launchd 队列为空。

结论：登录慢的主导机制**不是 CPU 饱和**（至少 18–51 s 窗口不是），而是**大量线程阻塞在内核/host-call 路径上的 U 状态**（单 syscall 12× 成本的宏观表现）：一批进程在 U 里排队时，launchd 的串行链拿不到下一个 job 的启动窗口，表现为 2.8–3.7 s 的组间停顿。`AmbientDisplayAgent` 的 8 s 是 launchd 节流，不是阻塞（此前已修正）。

边界：`ps %cpu` 是衰减平均、且只取前 12 行（未覆盖 kernel_task 等全部进程）；采样器自身的 `ps/sort/head` 在样本里可见（3–50%），有轻微扰动；两轮的锚点不同（boottime vs 首个 spawn），停顿区间以各自 run 的日志为准。

## 三、下一步

- **H1 → A/B**：让 IODisplayConnect 在 2 s 早期 open 之前存在，或去掉那次早期 open（它只用于诊断），观察 `setup_virtual_framebuffers` 的 offline 行是否消失；同一个 40 s boot + `--boot-window 30` 判定，预期 viewer 在 +14/+18 s 不再丢启动 UI 面。这是下一个计划的主体。
- **登录**：下一步不是优化 CPU，而是定位 U 状态的等待对象——在停顿窗口对 launchd 与 kernel 做 `sample`/`spindump`，并统计 host-call 类型（syscall 入口分布）；若确认是 host-call 串行化，优化方向是减少 login 爆发期的 host-call 次数/批量提交，而不是加 vCPU。
