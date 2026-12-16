<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 合并排查（工作顺序 A 段及第 21–23 项）Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans（主会话执行）. Steps use checkbox (`- [ ]`) syntax for tracking. 开工时重核“现状”。

**Goal:** 用尽量少的开机，把十个还没查清的问题一次取齐证据，每个问题得出一条带证据的结论（原因、或“未复现”及复现条件），再据此逐个修。

**Architecture:** 用户 2026-12-15：排查能合并的合并。按证据从哪里来分组，而不是按问题：
- 第 1 节是被动采集：不改变运行、不额外开机，挂在任何本来就要开机的任务上（第一次是[纯独立窗口模式](2026-12-15-windows-only-mode.md)的验收任务）；
- 第 2 节是一个排队任务：一次长会话（无边界模式，机器上不编译），依次跑各项主动检查，注销放在最后；接着十次短开机，专门抓偶发的问题；
- 修复不在本计划里预先写：每个问题查到根因后，各写一个带测试的修复任务（RED→GREEN），它们的验证再合进下一次必要的开机。

**Tech Stack:** `r0/runq.sh`，`beringia start|stop|exec|stats`，`beringia perf boot-timeline`，`tests/stress`，Windows 侧 PowerShell 计数器。

**Spec:** `docs/superpowers/plans/2026-12-13-work-order.md`（A 段第 3、4b–4f、9 项，D 段第 21–23 项）；`docs/current-issues.md` 对应各行。

## Global Constraints

- 合并开机（用户 2026-12-12、2026-12-14）：被动采集挂在已有的开机上；主动检查合进第 2 节的一个任务；不为单个问题开机。
- 取证期间这台机器上不编译、不跑门控（`r0/lessons.md` 2026-12-15）；第 2 节的任务开始前确认队列里没有别的任务。
- 每个运行的日志只放它自己的输出（memory `per-run-evidence-own-scope`）；涉及 XNU、kext 行为的结论先读源码或逆向并写 file:line。
- 证据写进各自的 run 目录和 `$BERINGIA_WORK/evidence/investigations-<时间>/`；结论写进 `docs/current-issues.md` 的对应行，实验台账每项一行。
- 内存划分方式（第 3 项）的改法要等数据出来，带证据交用户定（用户 2026-12-15）。

## Review Focus

1. 长会话里前一项把 macOS 弄坏（卡死、panic），后面各项全部白跑：每项开始前先查实例还活着（`beringia status` 与一次 `exec true`），死了就记 `SKIP: instance gone after <上一项>` 并跳到短开机部分。
2. 注销 panic 后实例不会正常停：任务要能从 panic 收尾（`beringia stop` 的升级路径），并把这次停机单独记，不算进第 4b 项的统计。
3. 十次短开机里某次卡在启动（CPU 10 秒没起来）：照常记下并继续下一次，不中断整个任务。
4. Windows 侧计数器在 WSL 里取不到：由任务调用 `powershell.exe` 取，取不到写 `SKIP` 而不是 0。
5. 用户中途开始用电脑：数据会被干扰（第 4d 项尤其）。任务在关键测量前后记录 Windows 前台窗口和 CPU 占用，受干扰的测量标注出来。

---

## 2026-12-15 加入的两项（纯独立窗口模式的验收开机里发现）

- **gpud 在 dzn 里崩溃，同时虚拟机内存一分钟里翻倍**（`docs/current-issues.md`）：和第 3 项（内存）、第 4d 项（拖动慢）一起查。
  长会话第 1 项（拖动）前后各记一次 gpud 的 GPU 内存（`/proc/<gpud>/status` 的 VmRSS 与 dzn 的分配统计）；
  任务开始前给 gpud 打开 core dump（`ulimit -c unlimited` 与 `core_pattern`），崩溃时收 core 与 dzn 的源码行。
- **窗口看不到 relay 的 surface**（`docs/current-issues.md`）：短开机部分连着开机，正是它出现的条件；
  每次记下窗口打开的段名、relay 的就绪时间和上一个 relay 的结束时间。

## 第 1 节：被动采集（挂在本来就要做的开机上）

### Task 1: 采集脚本 `r0/scratchpad/sdd/2026-12-15-investigations/passive.sh`

各项在同一次开机的这些时刻各记一次：开机前、桌面可用、开过几个应用后、停机后、停机后 10 分钟。

| 项 | 采什么 | 来源 |
|---|---|---|
| 3 内存 | `vmmemWSL` 的私有内存与工作集、Windows 可用内存、虚拟机工作进程的 GPU 专用与共享内存；Linux 的 `MemTotal`、`MemFree`、`/proc/iomem` 里两块划出内存的状态 | `powershell.exe Get-Counter` / `Get-Process`；`/proc/meminfo` |
| 22 登录后满载 | 开机后 120 秒内每个托管 CPU 的忙闲；WindowServer 等 audiomxd 的时间 | `beringia stats`、`beringia perf boot-timeline RUN_DIR --json` |
| 22 CPU 起不来、23 停机后 CPU 不回来 | 每次开机各 CPU 的启动时刻；停机后 `clean-halt` 与模块卸载 | 运行目录的 trace 与 `stop.log` |
| 4b 关机卡死 | 每次停机是否升级；升级时的 `stall-threads.txt` | `stop.log`、`<run>/stall-threads.txt`（`2c86576`） |
| 4e hv_sock、4f 通道 | `wsl-console.log` 与窗口日志里 `page allocation failure`、`hv_sock`、`channel … reset` 的行 | 任务结束后检索，只截这次运行的时间段 |

- [ ] **Step 1:** 写脚本；每项输出一行 `ITEM NAME VALUE|SKIP 原因`，汇总到运行目录的 `passive.txt`。
- [ ] **Step 2:** 在一个已停的运行目录上试跑停机后那一段（不开机）。预期：每项要么有值，要么带原因的 `SKIP`。
- [ ] **Step 3:** 接进纯独立窗口模式验收任务（该计划 Task 5 Step 2）。

## 第 2 节：一个排队任务，一次长会话加十次短开机

### Task 2: 长会话（无边界模式，约 45 分钟）

依次做下面各项，每项开始前先查实例还活着：

1. **4d 拖动**：用代理的指针消息，把 Finder 窗口在显示器 2 上匀速拖动 60 秒，再在桌面窗口里拖 60 秒。记每秒更新次数、呈现次数、托管 CPU 忙闲，与以前测得的 16–23 次/秒比较。
2. **9 应用复核**：
   - TextEdit 连续输入 2 分钟，每 5 秒用 `exec` 测一次响应；
   - 截图看备忘录、无边记、提醒事项分享菜单里的图标；
   - 用 `hdiutil` 挂一个磁盘映像 2 分钟，数 mds 的崩溃报告；
   - Safari 不走代理打开一个外网页面。
   - 欢迎界面只在首次开机时出现，这次记 `SKIP`，写明原因。
3. **21 WSL 自己的连接**：macOS 运行时，在 WSL 里对 20 个 HTTPS 地址各请求一次、做 20 次 DNS 解析，记耗时与失败数；停机后再做一遍作对照。
4. **23 远程设备上的 metaltest、`tests/gpu/run.sh` 的 2b 项**：在这个实例上跑。跑不了的写明原因，改到短开机部分。
5. **24 / 4e / 4f 压力**：`tests/stress` 的 30 分钟负载，同时盯 `wsl-console.log` 和窗口日志。
6. **4c 注销**（最后做）：在 macOS 里注销。预期会 panic：收齐 panic 日志、harvest，用 `beringia stop` 收尾，这次停机单独记。

- [ ] **Step 1:** 写 `r0/scratchpad/sdd/2026-12-15-investigations/long.sh`，每项输出 `PASS/FAIL/INFO/SKIP` 行，并带上第 1 节的被动采集。
- [ ] **Step 2:** 先在一个交互实例里逐项手动走一遍（memory `merge-tests-fewer-boots`：长期实例动态调试）。只修脚本，不改产品代码。

### Task 3: 十次短开机

- [ ] **Step 1:** `short.sh`：开机到桌面、`exec true`、停机，重复十次，每次都带被动采集。统计：
  - 4b：每次停机是否升级，升级的收 `stall-threads.txt`；
  - 22：每次开机各 CPU 的启动时刻，有没有超过 10 秒的；
  - 23：每次停机后 CPU 是否回来、模块是否卸载干净。
- [ ] **Step 2:** 停机后（不开机）：挂上最后一次运行的镜像，在 Linux 侧读 200 个压缩文件，看 `dmesg` 有没有 linux-apfs-rw 的 oops（第 23 项）。

### Task 4: 排队、出结论

- [ ] **Step 1:** 确认没有加载的模块、队列为空，`r0/runq.sh submit --name combined-investigations --slot whole -- bash job.sh`（`job.sh` = 长会话 + 十次短开机）。
- [ ] **Step 2:** 每项写结论进 `docs/current-issues.md` 的对应行：原因（带 file:line 或日志行）、未复现（写明复现条件与次数）、或已不存在（写明证据），实验台账每项一行。
- [ ] **Step 3:** 第 3 项（内存）把数据和两三种改法带证据交用户定。
- [ ] **Step 4:** 查到根因的问题，各写一个修复任务（先写复现它的测试），追加到工作顺序对应项下；修复的验证合进下一次必要的开机。
