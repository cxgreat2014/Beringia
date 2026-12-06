# 显示关联与登录停顿的验证 boot：判定

2026-12-06。对应计划 `docs/superpowers/plans/2026-12-07-display-association-verification.md`（Task 2）；判据来自 `docs/research/2026-12-07-display-association-and-login-rootcause.md` §1.4/§2.3。两轮短 boot（`run-boot-30.sh`，P1_BOOT_SECONDS=40，viewer dump + 窗口抓屏）：

- run `20261206-113855`：display diag 完整（749 行）；login sampler 因 boottime 解析 bug（贪婪匹配到 `usec`）误判 stale guest 而未采样。
- run `20261206-114103`：login sampler 25 个样本完整；display diag 的 3 条 `log show` 在 load 22 下超过 25 s timeout 被截断（已把 timeout 提到 45 s，commit `c9e75d0`；该修复尚无验证 boot）。诊断动作会把“40 s 短 boot”拉长（114103 的 viewer 存活 79.7 s）。
- 两轮的 viewer dump 上 `--boot-window 30` 均失败：113855 在 +19.9 s、114103 在 +14.7 s 的首个黑帧（与换面时刻一致）。

## 一、H1（online byte 在 IODisplay 出现前被锁存为 0）：成立（观测级）

run `20261206-113855` 的 `display-diag.log`：

- WindowServer 在开机阶段（guest 时间 18:39:18.787，uptime ~15 s）连续 5 次记录：
  `[ERROR] - Setting offline display 0x00000000 main in CGXConstructVirtualFramebuffer`
  `[ERROR] - Setting main display 0x00000000 offline`
  调用栈：`CoreDisplay::AddMainOfflineBreadcrumb ← CGXConstructVirtualFramebuffer ← CGXConstructVirtualFramebufferSet ← setup_virtual_framebuffers ← CGXDisplayDriverInitialize ← WS::Displays::CoreDisplayManager::initialize ← WSInitialize`。
- 同一 boot 的 ioreg（uptime 35 s）显示显示栈是完整的：
  `BeringiaAppleParavirtFramebuffer`（`IOAccelTypes/IOAccelIndex/IOAccelRevision` 全在）下挂着
  `display0 <class IODisplayConnect>`，有 `IODisplayEDID`（Beringia 面板）与 `IODisplayParameters`。
- 接线（同 boot `20261206-113855` 的 trace，行 4250/6525）：我们自己 ~2 s 的早期 open `probe open by kernel: IODisplay absent`，而 WindowServer 的 open `probe open by WindowServer: IODisplay present`——online byte（`IOFBConnect+0x9c bit0 = IODisplayForFramebuffer != 0`，CoreDisplay 构造 Framebuffer 时只算一次）在早期 open 时锁存。

结论：**早期 open 在任何 IODisplay 存在前锁存了 online 状态；WSInitialize 在 uptime 15.8 s 仍把显示注册为 offline**——与 H1 的机制一致。H2（DisplayPipe 在 fb regID 下未登记，pipe regID 0/无 provider）仍是独立的第二道闸，本轮未直接验证；iop A/B 的无效与 `+0x14c=0` 一致。

## 二、登录停顿：pcpu 未饱和、U 状态等待存在，负载构成未拆分

run `20261206-114103` 的 25 个样本（guest 端单 ssh 会话，每秒 `sysctl vm.loadavg` + `ps -A -o pid,stat,wchan=,pcpu,comm` 前 12）：

- 覆盖 uptime 18.4–51.4 s；**loadavg 全程 12.5–15.9**；
- 前 12 进程的 %cpu 合计：24–31.5 s 窗口内均值 152.6%、窗口内峰值 245.9%（4 核 = 400%）——**pcpu 没有被跑满**；
- 24–31.5 s 窗口内前 12 行的进程状态分布：R=21、S=34、**U=17（约 24% 不可中断等待）**；
- 但存在一个持续的单核热点：**`/usr/libexec/lsd`（pid 326，R 状态）在窗口内 89.8/93.7/93.0%，在实际的 34.9–37.1 s 停顿里 96.8/97.3/99.8%**——它没有吃满 4 核，但确实持续占满 1 个核，下一步的 spindump 必须把它计入。

同一轮（run `20261206-113855`）的 spawn 停顿：`18:39:34.1→37.1` 有 **3.02 s** 无 WILL_SPAWN（与 023527 的 2.84/3.66 s 同形）。按 boottime（18:39:03.2）折算，该停顿在 uptime ~31–34 s，与 24–31.5 s 采样窗口只重叠 0.6 s；按停顿对齐的样本仍显示 25–30% 的 U 状态，方向不变。该 boot 最大的 3.47 s 停顿（39.30–42.77）与 diag 自身的 `log show` 起始同刻，疑似诊断造成，未采用。

**判定（按计划预先写好的判据）**：计划的两个“饱和”分句是“top-3 pcpu 合计 ≥ ~3 或（loadavg ≥ 8 且有可运行任务）”。实测 top-3 峰值 231.7%（< 3），但 loadavg 12.5–15.9 ≥ 8 且存在 21 个 R 状态行——**按字面第二个分句成立**。因此本轮只能给出弱形式：**“pcpu 未饱和、存在 U 状态等待；loadavg 中可运行需求与阻塞各占多少未解决”**，不能写成“空闲等待/内核阻塞已证”。可确认的机制只有“停顿期间 launchd 队列为空、系统日志同步变静”（023527 与 113855 两轮同形）与“U 状态等待存在”。

下一步：在停顿窗口对 launchd/kernel 做 `sample`/`spindump`，拆分 loadavg 的构成（可运行 vs U），并计入 lsd 的单核占用；在那之前不把“加 vCPU 无用”当结论。边界：`ps %cpu` 是衰减平均、只取前 12 行；采样器自身的 `ps/sort/head` 可见（3–50%）；首样本在 uptime 18.4 s（SSH 比计划晚）。

## 三、下一步

- **H1 → A/B**：让 IODisplayConnect 在 2 s 早期 open 之前存在，或去掉那次早期 open（它只用于诊断），观察 `setup_virtual_framebuffers` 的 offline 行是否消失；同一个 40 s boot + `--boot-window 30` 判定，预期 viewer 在 +14/+18 s 不再丢启动 UI 面。这是下一个计划的主体。
- **登录**：下一步不是优化 CPU，而是定位 U 状态的等待对象——在停顿窗口对 launchd 与 kernel 做 `sample`/`spindump`，并统计 host-call 类型（syscall 入口分布）；若确认是 host-call 串行化，优化方向是减少 login 爆发期的 host-call 次数/批量提交，而不是加 vCPU。
