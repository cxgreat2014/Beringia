<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 托管 CPU 卡死：主机调用里的睡眠与被占用的 Linux CPU Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 消除“托管 CPU 关着中断等另一个 CPU，而那个 CPU 在 Linux 的主机调用里睡着等一件要靠前者所占 Linux CPU 才能完成的事”这一类跨世界死锁。它的后果是 RCU stall 加上整个 WSL 虚拟机重置。

**Architecture:** 两层。
1. 主机调用路径上不做会无限期阻塞的事。已经确认的一处是 `bh_log` 的同步 `flush_work` 加 9p 文件写。
2. 托管期间，被占用的 Linux CPU 不再承接 Linux 自己的延迟工作，让 Linux 一侧的任何等待都不依赖它们。

先用自测做出确定性的复现，并找出 Linux 一侧具体卡在哪一环，然后再修。

**Tech Stack:** C（`host/`、`loader/` 两个内核模块）、bash（`scripts/run/boot.sh`、自测作业）、Python（判读工具和测试）。

**Spec:** 研究记录 [../../research/2026-12-08-cpu-wedge-cross-world-deadlock.md](../../research/2026-12-08-cpu-wedge-cross-world-deadlock.md)。
- run `20261207-162831`：14073.78 s 打印的两行日志，62 s 之后才写进 `trace.txt`，排在 RCU stall 的 NMI 行之后；NMI 之后 2 ms 之内，CPU 2 进入 XNU，CPU 0 的 `CPU_START` 返回。
- 用户 2026-12-08 的要求：先查清根因，再做计划。

## Global Constraints
- **先复现，后修复**：Task 1 的复现在修复前必须能稳定触发，N 次里至少 M 次；修复后同样的 N 次是 0 次。数字写进研究记录。
- 修在源头：不加“卡住了就踢一下”的看门狗式恢复，不调大 stall 超时。
- 涉及 Linux 内核行为（workqueue、调度、9p、hrtimer、RCU）时，读 `/home/solar/w/src/wsl-kernel`（6.18.58.1）的源码，写明 file:line；涉及 XNU 的读 `/home/solar/w/xnu-recover`。
- 不重编 WSL 内核，不改 `.wslconfig`。
- 自测和 run 走 `r0/runq.sh`，实验记进 `r0/experiments.tsv`。
- 提交按文件名，以 solar 身份，**不得有任何 Claude/Anthropic 协作行**。

## Review Focus
1. **日志不丢**：`bh_log` 改成不阻塞之后，VM 崩溃前的最后几行仍要能到 Windows 一侧。同步写原本就是为这个；见 `host/main.c` 里 ring 的注释。
2. **其它会睡眠的主机调用**：
   - block I/O（`loader/hostcalls.c:231-238`，`block_io_lock` 加 bio）；
   - `CPU_START`（`:556-586`）；
   - `debug_halt_block`；
   - idle 和 yield。

   每一个都要回答：别的托管 CPU 关着中断等调用者的时候，它会不会依赖被占用的 Linux CPU。
3. **隔离的边界**：把 Linux 的工作从托管 CPU 上挪走，不能反过来破坏托管 CPU 自己需要的东西：`bh_timer_fn` 的 pinned hrtimer、kick 的 IPI、转发的中断。
4. **两个实例**：实例 1 的 CPU 也要隔离，停止时要恢复。
5. **与性能的关系**：隔离之后，6、8 个 CPU 时的交互退化（`docs/current-issues.md:239-245`）有没有变化，顺带量出来。

---

### Task 1：确定性复现，并找出 Linux 一侧的那一环
**Files:** `host/selftest.c`（新自测模式）、`tests/host/` 下的作业和判读脚本、研究记录。

- [ ] 读清楚 `host/selftest.c` 现有的自测怎样启动世界、怎样做主机调用（`selftest_nmi`、`selftest_wedge`、`selftest_sleep`）。
- [ ] 新自测 `selftest_logblock=N`：
  - CPU B 进入外部世界，关中断自旋 S 秒，不做主机调用；
  - 同时 CPU A 做一个主机调用。这个调用像 `CPU_START` 那样打开中断和抢占，然后调 `bh_logf`，trace 文件开着，放在 `/mnt/c` 上；
  - 记录 A 这次调用的时长。
  - 超过 1 s 时，打出执行 `trace_work` 的 kworker 和 A 线程的栈（`sched_show_task`），以及 workqueue 的状态（`show_all_workqueues`）。
  - 循环 N 次，B 轮流放在不同的 Linux CPU 上。
- [ ] 判读表，事先写好：

| 观测 | 判读 |
|---|---|
| A 的调用时长约等于 B 的自旋时长，栈在 `flush_work` | 复现；再看 kworker 的栈：在运行队列上没被调度、在 9p 等回复，还是别的 |
| 从不阻塞 | 没有复现；改变 B 的位置和 trace 文件的位置（ext4 对 9p）再试，如实记录 |

- [ ] 把 run `20261206-145440`（已归档在 E:，只读、顺序读）的 `trace.txt` 和 `console.log` 按同样的方法对一遍：它是不是同一个环。读不到就写“未核实”。
- [ ] 研究记录补上“Linux 一侧是哪一环”和复现率，提交。

### Task 2：主机调用路径上的日志不阻塞调用者
**Files:** `host/main.c`（`bh_log`、trace 的写线程）、`tests/host/`。

- [ ] 测试：Task 1 的自测，修复前红，修复后绿。另加一个测试：日志在模块卸载和崩溃路径上不丢，即 ring 里的行在 `bh_exit` 和 panic notifier 里都要写出去。
- [ ] 实现：
  - `bh_log` 不再在调用者的上下文里 `flush_work` 或写文件，一律入 ring；
  - 写文件由一个专用的内核线程做，绑在非托管 CPU 上，并随托管 CPU 集合的变化更新亲和；
  - ring 满了要计数并报告，不能静默丢掉。
- [ ] 提交。

### Task 3：清点并处理其它会睡眠的主机调用
- [x] 逐个读：block I/O、`CPU_START`、`debug_halt_block`、idle、yield，以及 `bh_cpu_start` 里的 `wait_for_completion`（`host/cpu.c:580`）。
  - 写明它们在 Linux 里等什么，那件事会不会落在托管 CPU 上；
  - 写明 XNU 在调用它们的时候，会不会有别的 CPU 关着中断等调用者（读 XNU 的调用点：`mp.c` 的 rendezvous、TLB shootdown、`hw_lck_ticket`）。
- [x] 能成环的，按 Task 2 的原则改，或者列出为什么不会成环。每一项都要有测试，或者源码依据。提交。

### Task 4：托管期间隔离被占用的 Linux CPU

**2026-12-09：没有实现。** isolated partition 在发行版的 cgroup 命名空间里建不出来；主机空闲时的测量没有发现要挡在外面的东西；剩下的办法会动别的项目的进程，要先经用户同意。依据在研究记录的“隔离被占用的 Linux CPU”一节。下面各步保持未勾。

- [ ] 读 6.18 的源码，确定哪些接口能在运行期把一组 CPU 从 Linux 的延迟工作里拿走，以及各自的限制：
  - unbound workqueue 的 cpumask（`/sys/devices/virtual/workqueue/cpumask`）；
  - cpuset 的 isolated partition；
  - IRQ 的默认亲和（`/proc/irq/default_smp_affinity`）以及已有 IRQ 的迁移；
  - 定时器迁移；
  - RCU 的 nocb（只能在启动时设定的，写明）。
- [ ] 在 `scripts/run/boot.sh` 里实现，和现有的 VMBus 通道迁移（`:254-287`）放在一起，记进 `meta.txt`；`stop.sh` 恢复。两个实例互不干扰。
- [ ] 测试：
  - 脚本的单元测试，用假的 sysfs 树；
  - 一次真机：Task 1 的自测在“只有隔离、没有 Task 2 的修复”的构建上也不再阻塞。如果它仍然阻塞，说明隔离不够，如实记录。
- [ ] 顺带测量：隔离前后，4、6、8 个 CPU 的 Chrome 交互集（`tools/perf/chrome-set.sh`）各跑一次，数字进研究记录。提交。

### Task 5：验证与文档
- [x] 100 次 CPU 启动的循环（自测或 `boot.sh` 的短启动）零阻塞；一次 P1 和一次 e2e 正常。
- [x] 文档：
  - `docs/current-issues.md` 的 “A hosted CPU wedges” 行按证据更新，关闭的写明依据；
  - `docs/debugging.md` 里监视行的读法；
  - `docs/superpowers/plans/INDEX.md`。
- [x] 检查器结果 DANGLING 0，提交。
