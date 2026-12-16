<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 显示关联（+0x14c / FindDisplayPipeForService）与登录慢：根因调查（Phase 1）

> **2026-12-07 更正**：§1 的 H1/H2 已被双 subagent 审计推翻/降级——offline 行是虚拟显示 0 的构建行为（在 `CGXOnlineEnabledHardwareDisplayDevices()` 计数之前），早期 open 无法锁存 connect 的 online byte（每次 connect 都是 `IOFramebufferServerOpen` 新建的零记录），关机时 `FindDisplayPipeForService` 的 miss 发生在哈希表拆除之后；同一验证 boot 里 WindowServer 提交了 type-4 事务且 ring 呈现 38/38 shown。以 `2026-12-06-display-association-boot.md` 与 `2026-12-06-problem-audit.md` 的更正为准。§2 的登录结论另注：同一 run 的“停顿+CPU”判据未满足（113855 有停顿无样本、114103 有样本无停顿）。

2026-12-06。系统化调试的取证阶段：只列源码事实、日志证据、根因假设与下一步最小验证；未改任何代码、未启动 boot。

## 1. +0x14c / FindDisplayPipeForService

### 1.1 源码事实（CoreDisplay 反编译，r0/scratchpad/ghidra-dump/CoreDisplay）

- `FindDisplayPipeForService(service)`（0x7ff804fb8d04）：先把 Mach service 端口映射成 IOFB 的 **registry ID**，再在 CoreDisplay 进程内的全局 `DisplayPipe` 哈希表里按该 regID 查找；找不到时 `DisplayPipeForService` 打印错误——正是关机日志里
  `Unable to find display pipe for IOFB service / regID: 0xaa03 / 0x100000135`
  （service 0xaa03 已成功映射到 regID 0x100000135，缺的是**登记在该 regID 下的 DisplayPipe 对象**）。
- `CreateDisplayForCGXDisplayDevice`（0x7ff804ff4ed5）第 163–165 行：先调用 CGXDisplayDevice 的虚方法（vtable+0x140，参数 −1），**返回 0 时完全不尝试关联**；非 0 时才 `+0x14c = FindDisplayPipeForService(...) & 1`。
- `+0x14c` 的真实语义（**修正**此前“PresentDisplaySurface 需要它才呈现”的说法）：它是设备“已关联到一条 CoreDisplay DisplayPipe”的位。它只门控两处：
  1. `Display::Present` 里的 **IOPresentment 事务收集**（条件：`UseIOPresentment() && displaySurfaceUsesIOSurface && device+0x14c==1`，满足才 `GetMasterDisplayPipe` → `IOPAttachment::GetTransactionsForIOSurface`）；
  2. 调试用的 `DumpSurface`。
  基本呈现（合成/呈现调用本身）不受它门控。
- `GetMasterDisplayPipe` 用同一个 vtable+0x140 探针；返回 0 时打日志并放弃找 pipe。
- 上游还有两道闸（GLOBAL-MAP.md §1，此前 T13 已立）：
  - **online byte（CGXMappedDisplay+0x21）**：在 CoreDisplay 的 `Framebuffer` 构造时**只算一次**，来自 `IOFBConnect+0x9c bit0 = (IODisplayForFramebuffer(fb) != 0)`；为 0 则注册成虚拟/离线屏，`setup_virtual_framebuffers` 强制离线，“之后无法修复”。
  - **pipe 配对键**：IOFramebuffer 上的 `IOAccelTypes` / `IOAccelIndex` / `IOAccelRevision` 三个属性（`IOAccelDisplayPipe::init` 发布）。

### 1.2 本轮 boot 的 kext 侧证据（run 20261206-063602，trace.txt）

- 管道与属性都在：
  `BeringiaDisplayMachine: pipe 0 … regID 0 provider (none) 0; fb IOAccelTypes present IOAccelIndex present`
  ——pipe 已建、三个配对属性已发布；但 **pipe 自身没有 provider、registry ID 为 0**（与 T13 的 GLOBAL-MAP 一致）。
- IODisplay 的时序：
  `probe open by kernel: IODisplay absent`（启动约 2 s 的 kernel 早期 open）
  `probe open by WindowServer: IODisplay present`（WindowServer 打开时 IODisplay 已在）
  ——**早期 open 发生在 IODisplay 出现之前**，这正是 online byte 的取值时刻；WindowServer 的 open 虽然看到 IODisplay，但 connect 的 online 位若已在早期 open 时锁存为 0，CoreDisplay 构造 `Framebuffer` 时读到的仍是 0。

### 1.3 根因假设（按证据强度）

1. **H1（最强）：online byte 在 IODisplay 出现之前被锁存为 0。** 早期 open（我们的 kext 在 2 s 调度的那次）时 IODisplayForFramebuffer == 0 → IOFBConnect+0x9c bit0 = 0 → CoreDisplay 把屏注册为虚拟/离线（GLOBAL-MAP：只算一次、不可后补）。此后 WindowServer 用的是虚拟屏路径，登录显示配置在虚拟面上换面，启动 UI 的面（sid 2）被留在旧面——与 sid 2 只出现一次、之后 3/5 双缓冲的事实一致。
2. **H2：DisplayPipe 关联失败（+0x14c=0）。** 即使显示在线，FindDisplayPipeForService 也找不到登记在 IOFB regID 下的 DisplayPipe（pipe 的 regID 0、无 provider；关机日志的 0xaa03/0x100000135 就是这个失败）。后果：IOPresentment 事务路径关闭（这解释了 iop A/B 里 `useIOP`+`displaySurfaceUsesIOSurface` 全开却无效果——前置的 +0x14c 仍是 0）。
3. **H3：启动 UI 自身的呈现面与显示面无关。** InstallerProgress 在显示配置后不再把帧交到 pipe（sid 2 之后无启动 UI 帧）。若 H1/H2 修好，这一层是否自动成立需要在真机上验证 `+0x14c` 的完整链路；它也可能是独立问题。

### 1.4 下一步最小验证（一次 boot，先写清条件与观测）

- 条件：现有 P1 配置 + 启动 40 s 停机；在 25–35 s 经 SSH 取 guest 侧证据。
- 观测（判据）：
  - `log show --last 1m --predicate 'eventMessage CONTAINS "AddCGXDisplayDeviceToDeviceList" OR eventMessage CONTAINS "setup_virtual_framebuffers"'`：是否仍有 “display 0x0 offline” —— 有则 H1 成立，无则转查 H2；
  - `ioreg -l -w0 -n BeringiaAppleParavirtFramebuffer | grep -i "IOAccel\|IODisplay"`：三属性与 IODisplay 的时刻状态；
  - 若 H1 成立：A/B 一次“把 connect 创建提前到早期 open 之前”（或去掉 2 s 早期 open），同一个 40 s boot + `--boot-window 30` 判定，预期 viewer 不再在 +14/+18 s 失去启动 UI 面。

## 2. 登录慢

### 2.1 新证据（ulog-20261206-023527 解码，单 boot）

- launchd 串行链每 5 s 的 WILL_SPAWN 数：`0:57 5:39 10:31 15:44 20:18 25:1 30:19 35:18 40:1 45:27 50:28 55:38 60:20 …`
  ——25–30 s 只有 1 个 job，40–45 s 也只有 1 个。
- 最大相邻 WILL_SPAWN 间隔（<5 s 内）：**T+24.20→27.04（2.84 s）**、**T+27.04→30.70（3.66 s）**、T+41.60→45.34（3.74 s）。同期全量日志速率从 2000–6000 行/s 跌到 **587–828 行/s**——整个系统同时变安静，不是单一子系统刷日志导致的排队。
- 逐 job 的 WILL_SPAWN→SPAWNED 中位 **1.84 ms**（与既有分析的 1.8 ms 一致）；异常值经逐行核对是 **launchd 的 respawn 节流**，不是 spawn 卡顿：`AmbientDisplayAgent` 的 8 s“延迟”来自 `Service only ran for 2 seconds. Pushing respawn out by 8 seconds` + `service spawn deferred by 8 seconds due to throttle`。
- Dock 在 T+49.16 s spawn（与既有 41–60 s 区间一致）。

### 2.2 既有数据（current-issues 第 44 行）

- WindowServer/loginwindow 的启动时刻 2.5–4.3 s，跨 run 稳定；慢的是 Dock 之前的那串 login jobs。
- login 期 CPU 93% busy（69% system）、load ~70、52 个任务 stuck；iconservicesagent ~0.6、kernel_task ~0.7 CPU（4 vCPU 中）。
- 单次 syscall 成本约为 Linux 的 12 倍（pmap_pcid_disable + host call），这是全局乘数。
- “比以前慢”的时间相关：12-04 Dock 中位 47.6 s（n=21）→ 12-05 53.4 s（n=13，全部 1920×1080）→ 12-06 52.6 s。

### 2.3 根因状态与下一个判别测量

未证明单一根因。当前证据支持两个并存的机制：

1. **组间等待**：25–30 s 与 41.6–45.3 s 的停顿中 launchd 队列为空（没有 WILL_SPAWN），且全系统日志同步变静——像在等某个刚启动的服务/组就绪（该组正好是 AssetCacheLocatorService / peopled 一带），不是 CPU 打满时的排队特征；
2. **全局慢内核路径 + login 爆发**：数百个进程在几秒内启动，每个 syscall 12 倍成本，CPU 在爆发窗口饱和（top 已证）。

判别测量（一次安静主机上的 boot）：login 窗口（5–40 s）每秒采样 `top -l 1 -o cpu`（或 `ps -A -o pid,pcpu,state,wchan`），同时记录每 5 s 的 WILL_SPAWN 数与日志速率。若停顿窗口里 CPU 空闲且 ps 显示某些进程处于等待（wchan/D 状态），支持机制 1 并指向具体等待对象；若 CPU 持续饱和，支持机制 2，优化方向是减少 login 爆发期的 syscall/host-call 次数或预热（图标缓存等，current-issues 已列）。

## 3. 明确未做

- 未改代码、未启动 boot、未用未验证的假设做修复；H1/H2/H3 均为待验证假设，验证判据见 §1.4。
