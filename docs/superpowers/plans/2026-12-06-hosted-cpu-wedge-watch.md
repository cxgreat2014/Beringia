<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 托管 CPU 卡死取证：运行期 wedge watch 与诊断 NMI Implementation Plan
**状态：** active（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 托管 CPU 在运行中关中断卡住时，要赶在 fail-fast 的 RCU panic（20 s）之前，在 console 里留下三样东西：是哪个 CPU、它处于什么状态、外部内核停在哪个 RIP（采样多次）。有了这些，才能判定 run `20261206-145440` 那类卡死的真实位置。

**Architecture:**
- `beringia_host.ko` 新增一个运行期 watch，每秒触发一次，用一个钉在 Linux CPU 0 上的 timer 实现。
  - 判据与 stop 路径的召回相同：CPU 处在外部世界，且 host-call 计数不动。符合判据就报告这个 CPU。
  - 在与召回完全相同的安全守卫下，发少量“诊断 NMI”。
- 外部内核的 NMI handler 会把这个 NMI 当作 host call 转发上来。`beringia_xnu.ko` 的 `ldr_forward` 认领它，记下被打断时的 RIP，然后让 CPU 继续运行，不结束 run。
- 验证分三层：
  - selftest 加一次性的关中断自旋，在没有 XNU 的情况下验证整条链；
  - loader 加一个运行期注入卡死的 debug 开关，在真实 run 上验证；
  - 最后用 P1 capture-probe 复现，按事先写好的判读表记录结果。

**Tech Stack:** Linux 6.18 WSL2 外部模块（`host/`、`loader/`，C 和 x86-64 asm）、`scripts/run/selftest.sh`、runq（`r0/runq.sh`）、`tools/debug/symbolize.py`。

**Spec:** 没有单独的 spec 文档。本计划依据下面“依据”一节，即 2026-12-06 对代码和 run `20261206-145440` 原始文件的核实结果。

## 依据（已核实，均可复查）

1. **事件经过**。run `20261206-145440` 的 `console.log` 末尾：
   - 40812.06–.13 s，XNU cpu1–3 分别在 Linux CPU 2–4 上启动（见 `trace.txt` 的 `prepared on Linux CPU 2/3/4`，console 的 `start cpu 3 on linux cpu 4`）。
   - 40832.92 s 出现 `rcu_preempt detected stalls`，涉及 CPU 2 和 3，状态为 `(0 ticks this GP)`，`detected by 14, t=5002 jiffies`。
   - 这之后再没有任何一行：没有 backtrace，也没有 panic 行。
2. **VM 重启是 fail-fast 的预期结果，不是第二个问题**。
   - `scripts/run/boot.sh:196-197` 在 `BERINGIA_FAILFAST`（默认 1）下设置 `kernel.panic_on_rcu_stall=1`，并把 stall 超时设为 20 s；内核 cmdline 里有 `panic=-1`，panic 后立即重启。
   - `incident-20261206-145517.txt` 记录 `reason=vm-exited`，时间 14:55:19；watchdog 在 14:55:06 记录探针没有应答。
   - panic 行为什么没进 console，原因未知。
3. **“0 ticks”的含义**。外部世界里收到的宿主中断，都由 XNU 的 handler 以 host call 的方式转发：`loader/hostcalls.c:95` 起的 `ldr_forward` 调用 `bh_reinject_irq`；`BHW_CALLS` 对每次 host call 计数。由此可知，CPU 2 和 3 有 20 s 没让 Linux 处理过任何 tick。现有日志区分不了以下三种情况：
   - 在外部世界里关着中断；
   - 卡在过渡 IDT 的 `bh_tidt_other` 里（`host/arch/x86_64/world_asm.S:413-418`）；
   - 卡在某个不返回的 host call 里。
4. **运行中没有任何监视**。召回只在 stop 时才有：`host/cpu.c:329` 的 `bh_cpu_sample` 只被 `bh_cpu_stop_all` 调用。145440 里没有召回记录，本来就符合设计。
5. **转发 NMI 时不留 RIP**。`ldr_forward` 能拿到被打断的外部 RIP（参数 `where`，bit 0 表示 user），但只在 `fwd_count <= 5` 或每满 100 次时打印。所以 Linux 自己的 NMI（fail-fast 的 backtrace 请求）被转发时，不会留下 XNU 停在哪里的记录。
6. **现有手段**。
   - `debug_halt_spin` 只在 halt 之后生效（`loader/hostcalls.c:25-36`），运行中没有办法人为制造卡死。
   - `tools/debug/symbolize.py KERNEL [--slide 0x20000000]` 能把 `0xffffff80…` 形式的 XNU 地址符号化。
   - `bh_log` 用 `spin_lock_irqsave` 写入并 `queue_work`（`host/main.c:94-129`），在 timer（softirq）上下文里调用是安全的。

## Global Constraints

- **代码位置与提交**。
  - 代码在 `/home/solar/wt/gpu-main`，分支 `work-144hz`；在 root 下跑 git 要加 `-c safe.directory='*'`。
  - **每个 Task 结束时本地 commit，不 push**（用户 2026-12-06 确认）。以 solar 用户执行 git；提交信息沿用本分支的 `type(scope): …` 风格，结尾按执行会话的 attribution 规则附 trailer。
  - run 输出、dmesg 原件不进仓库。
- **构建与测试身份**。以 `solar` 用户构建：`. scripts/lib/env.sh && make -s -C host KDIR="$LINUX_KDIR" && make -s -C loader KDIR="$LINUX_KDIR"`。测试以 root 运行，并设 `BERINGIA_NO_BUILD=1`。`scripts/run/selftest.sh` 的说明写明 root 和普通用户的构建不能混用。
- **新日志的措辞**。新加的日志行不得含 `WARNING`、`BUG`、`Oops`、`lockup`、`stall`、`bad value`。`selftest.sh` 会把这些词算作内核警告。
- **诊断 NMI 的发送条件**。必须与召回 NMI 完全一致，即 `host/cpu.c:273` `bh_cpu_recall` 的守卫：关中断后重新确认 `w->calls` 没变、`w->in_foreign` 为真，然后才发。原因是 NMI 落在 world switch 里会重置 VM（`world_asm.S:9-14`）。
- **stop 路径不动**。stop 路径召回的语义、参数（`recall_secs`、`BH_RECALL_NMIS`）和日志文案都保持不变；`docs/debugging.md` 里 `debug_halt_*` 的流程必须照样成立。
- **fail-fast 默认开着**。只有 Task 3 的注入测试用 `BERINGIA_STALL_SECS=60` 留出余量。
- **watch 的 timer 钉在 Linux CPU 0**。托管 CPU 从 `linux_cpu=1` 开始编号（`tests/host/run.sh:9`）；如果 timer 跟着 `bh_cpu_start` 的调用者落到某个托管 CPU 上，那个 CPU 一卡死，watch 也就跟着停了。
- **禁止事项**。不改 `.wslconfig`；不重编 WSL 内核；不把 Apple 二进制或反编译伪代码放进仓库。WSL 重启不需要事先请示，但要在报告里写明。

## Review Focus

1. **关中断、但还在做 host call 的 CPU，永远不得收到诊断 NMI**。典型例子是 XNU 在刷 console，即 `debug_halt_calls` 那种情况。这一点由“计数在动”的判断来保证。Task 2 的无卡死 selftest 断言诊断 NMI 数为 0：selftest 的 CPU 一直在做 host call。
2. **watch 和 stop 的召回不能同时向一个 CPU 发 NMI**。Task 1 在 `bh_cpu_stop_all` 的开头就停掉 watch。Task 3 在 stop 之后断言：恰好出现 `back after 1 NMI(s)`，而且 stop 开始之后没有 N 行。
3. **诊断 NMI 可能恰好在 CPU 回到 Linux 时到达**。这种情况必须由 `bh_cpu_nmi` 认领，不能让 Linux 打出 `Uhhuh. NMI received for unknown reason`。Task 2 和 Task 3 的检查都断言 dmesg 里没有 `Uhhuh`。
4. **过期的 `diag_pending` 不能把后来 Linux 自己的 NMI 误认成诊断 NMI**。fail-fast 的 backtrace 就是这种 NMI。处理办法：发送后过一个 tick 还没被认领，就清零，并打一行 L。Task 2 的 selftest 在结束时断言所有 CPU 都没有遗留的待认领诊断 NMI。
5. **第二实例必须能构建**。第二实例是 `beringia_host1.ko` 和 `beringia_xnu1.ko`。新导出的符号要加进 `host/include/beringia/host.h` 的 `BH_RENAME` 列表。Task 2 检查 `nm host/beringia_host1.ko` 里能看到 `bh1_cpu_claim_diag_nmi`。

## 日志文案（各 Task 共用，测试按原文 grep）

| 键 | printf 格式 | 何时打印 |
|---|---|---|
| A | `cpu %d: in the foreign world and no host call for %u s while running (Linux CPU %d)` | `quiet` 第一次达到 `wedge_secs` 时打印；计入 `bh_watch_reports()` |
| M | `cpu %d:   meanwhile %s, %llu host call(s) in the last second` | 紧跟在 A 之后，其他每个在跑的 CPU 各一行。`%s` 为 `in the foreign world` 或 `in Linux, in a host call` |
| B | `cpu %d: in Linux in one host call (nr %llu) for %u s while running` | 不在外部世界、计数不动、且不在 `bh_idle` 里，持续到 `wedge_secs` 时打印一次。不计入报告数，也不发 NMI |
| R | `cpu %d: host calls again after %u s in the foreign world without one` | 报告过的 CPU 恢复做 host call 时 |
| N | `cpu %d: sent a diagnostic NMI to Linux CPU %d (%u of %u)` | Task 2 |
| N′ | `cpu %d: moved just before its diagnostic NMI: not sent` | Task 2 |
| L | `cpu %d: its diagnostic NMI was never claimed` | Task 2：发送后的下一个 tick，`diag_pending` 仍大于 0 |
| D | `xnu: cpu %d: diagnostic NMI: it was at %s %#lx` | Task 3，在 `ldr_forward` 里打印；`%s` 为 `user` 或 `kernel`，和现有召回行一样 |
| F | `xnu: cpu %d: Linux's NMI, forwarded (it was at %s %#lx)` | Task 3：vec 2 而且两种认领都失败时，每次都打，不节流 |
| W | `xnu: debug: cpu %d spins in the foreign world with interrupts off while running (debug_wedge)` | Task 3 |

---

### Task 1: 运行期 wedge watch（只记录，不发 NMI）

**Files:**
- Modify: `host/cpu.c`
  - `recall_secs` 旁边（:63-71）加参数；
  - `bh_cpu_start`（:195）里挂上 watch；
  - `bh_cpu_stop_all` 开头和结尾各加处理；
  - `bh_cpu_init`（:602）、`bh_cpu_exit`（:631）里处理 timer。
- Modify: `host/internal.h`
- Modify: `host/selftest.c`、`host/selftest_asm.S`
- Test: `scripts/run/selftest.sh`（现有脚本），通过 `BERINGIA_SELFTEST_ARGS` 传参

**Interfaces:**
- Produces:
  - `unsigned int bh_watch_reports(void);`，声明在 `host/internal.h`：返回模块加载以来打过的 A 行数。
  - 模块参数 `wedge_secs`（uint，0644，默认 3，0 表示关闭 watch）。
  - asm 符号：`bh_st_wedge_cycles`（u64 数据，即自旋长度，单位 TSC 周期）、`bh_st_wedge_loop`、`bh_st_wedge_end`（代码标签）。
  - 日志行 A、M、B、R。

- [x] **Step 1: 先写测试端** — `2b69177`
  - 在 `host/selftest.c` 里加参数 `selftest_wedge`（uint，0444，单位秒，默认 0），说明写 `"seconds one self-test CPU spins once with interrupts off and no host call (0: none); must exceed beringia_host wedge_secs + 1"`。
  - 启动 CPU 之前：设 `bh_st_wedge_cycles = selftest_wedge * tsc_khz * 1000ULL`，并记下 `reports0 = bh_watch_reports()`。
  - `bh_cpu_stop_all()` 之后加下面的断言：

```c
reports = bh_watch_reports() - reports0;
bh_logf("selftest: wedge %u s, watch reports %u", selftest_wedge, reports);
if (selftest_wedge && READ_ONCE(bh_st_wedge_cycles)) { bh_logf("selftest: the wedge never ran"); st_failed = 1; }
if (selftest_wedge && !reports) { bh_logf("selftest: the watch did not report the wedge"); st_failed = 1; }
if (!selftest_wedge && reports) { bh_logf("selftest: the watch reported a CPU that never wedged"); st_failed = 1; }
```

  - `host/selftest_asm.S`：在 `bh_st_main` 里 yield 的 host call 返回之后、`jmp 1b` 之前，插入“只有一个 CPU、只执行一次”的关中断自旋。`bh_st_main` 自己占用 rbx、r12–r14，所以长度和起点放在 rbp 和 r15。`.data` 里在 `bh_st_loops` 旁边加 `SYM_DATA(bh_st_wedge_cycles, .quad 0)`：

```asm
	xorl	%eax, %eax
	xchgq	%rax, bh_st_wedge_cycles(%rip)	/* claim it: one CPU, once */
	testq	%rax, %rax
	jz	1b
	movq	%rax, %rbp
	cli
	rdtsc
	shlq	$32, %rdx
	orq	%rdx, %rax
	movq	%rax, %r15
SYM_INNER_LABEL(bh_st_wedge_loop, SYM_L_GLOBAL)
	pause
	rdtsc
	shlq	$32, %rdx
	orq	%rdx, %rax
	subq	%r15, %rax
	cmpq	%rbp, %rax
	jb	bh_st_wedge_loop
SYM_INNER_LABEL(bh_st_wedge_end, SYM_L_GLOBAL)
	jmp	1b				/* 1: does sti */
```

  - 在 `host/cpu.c` 里先放一个桩：`unsigned int bh_watch_reports(void) { return 0; }`。

- [x] **Step 2: 运行，确认失败** — `2b69177`
  - 以 solar 构建 host（命令见 Global Constraints）。
  - 以 root 运行：`BERINGIA_NO_BUILD=1 BERINGIA_SELFTEST_ARGS='selftest_wedge=8' scripts/run/selftest.sh 14 2 50`
  - 预期：输出里有 `selftest: the watch did not report the wedge`、`selftest: FAILED`，`insmod rc` 不为 0。

- [x] **Step 3: 在 `host/cpu.c` 实现 watch** — `2b69177`
  - **参数**：`wedge_secs`，`MODULE_PARM_DESC` 写 `"seconds a running foreign CPU may stay in the foreign world without a host call before the watch reports it (0: no watch)"`。
  - **每 CPU 的视图**：`static struct bh_watch_view { u64 calls; unsigned int quiet, held; bool reported, held_reported; unsigned int seen; } wviews[BH_MAX_CPUS];`
  - **报告计数**：用 `atomic_t` 计 A 行数，由 `bh_watch_reports()` 返回。
  - **timer 的设置与启动**：
    - `bh_cpu_init` 里调 `timer_setup(&bh_watch_timer, bh_watch_tick, TIMER_PINNED)`。
    - `bh_cpu_start` 成功后，如果同时满足 `wedge_secs` 非零、当前没有 stop 在进行、timer 还没挂上，就 `add_timer_on(&bh_watch_timer, 0)`，周期为 `HZ`。
    - 回调里只要还有 `cpus[i].running` 为真的 CPU，就用 `mod_timer(..., jiffies + HZ)` 重新挂上。
  - **与 stop 的配合**：
    - `bh_cpu_stop_all` 的第一件事：置 `watch_blocked = true`，然后 `timer_delete_sync`。
    - 函数末尾置 `watch_blocked = false`。
    - `bh_cpu_exit` 里也调一次 `timer_delete_sync`。
  - **每个 tick 的处理**：
    1. 先对所有满足 `running && !stop` 的 CPU 取快照：`now = bh_worlds[i].calls`、`foreign = bh_worlds[i].in_foreign`、`delta = now - v->calls`。
    2. 再逐个 CPU 判定：
       - 在外部世界且计数不动：`quiet++`；`quiet == wedge_secs` 时打一行 A，接着为其他每个在跑的 CPU 各打一行 M，报告数加 1。
       - 不在外部世界、计数不动，且不在 `bh_idle` 里：`held++`；`held == wedge_secs` 时打一次 B，`nr` 取 `bh_worlds[i].nr`。
       - 其他情况：如果之前报告过（`reported`），打一行 R；然后 `quiet`、`held`、两个 reported 标志全部清零。
    3. 最后 `v->calls = now`。
  - **排除空闲 CPU**：用 `bh_idle` 期间可读的状态来判断。先查 `bh_idle` 里有没有现成的标志，比如 `polling`；如果没有，就新增 `c->idling`，在进出 `bh_idle` 时置位和清除。
  - **`nr` 的来源**：先在 `world_asm.S` 里确认 trampoline 确实在每次 host call 时写入 `BHW_NR`。

- [x] **Step 4: 运行，确认通过** — `2b69177`
  - 重新构建后运行：`BERINGIA_NO_BUILD=1 BERINGIA_SELFTEST_ARGS='selftest_wedge=8' scripts/run/selftest.sh 14 2 50`
    - 预期：有 `selftest: wedge 8 s, watch reports 1`；有一行 A（`for 3 s while running`）和一行 M；有一行 R（`host calls again after`，秒数在 6 到 8 之间）；有 `selftest: PASSED`；最后是 `insmod rc=0, kernel warnings: 0`。
  - 无卡死的对照：`BERINGIA_NO_BUILD=1 scripts/run/selftest.sh 10 2 50`
    - 预期：`selftest: wedge 0 s, watch reports 0`、`selftest: PASSED`，且 `dmesg | grep -c "while running"` 为 0。

- [x] **Step 5: Commit** — `2b69177`

```bash
git add host/cpu.c host/internal.h host/selftest.c host/selftest_asm.S
git commit -m "feat(host): a run-time watch that reports a hosted CPU stuck in the foreign world"
```

### Task 2: 诊断 NMI（host 侧，用 selftest 验证）

**Files:**
- Modify: `host/cpu.c`
  - `bh_cpu_nmi`（:249）；
  - `bh_cpu_recall`（:273）重构为一个公共 helper；
  - `bh_cpu_back`；
  - 以及 Task 1 的 watch。
- Modify: `host/include/beringia/host.h`：`BH_RENAME` 列表（:37 附近）和 `bh_cpu_claim_recall_nmi` 的声明（:145）旁边。
- Modify: `host/selftest.c`、`host/selftest_asm.S`
- Test: `scripts/run/selftest.sh`

**Interfaces:**
- Consumes：Task 1 的 watch 视图、`bh_st_wedge_loop` 和 `bh_st_wedge_end`。
- Produces：
  - `int bh_cpu_claim_diag_nmi(int cpu);`：如果 watch 给这个 CPU 发过一个还没被认领的诊断 NMI，就认领它并返回非零。加 `#define bh_cpu_claim_diag_nmi BH_RENAME(_cpu_claim_diag_nmi)`，并 `EXPORT_SYMBOL`。
  - 模块参数 `wedge_nmis`（uint，0644，默认 3）。
  - 日志行 N、N′、L。

- [x] **Step 1: 先写测试端** — `ca559aa`
  - **NMI 门**：在 `host/selftest_asm.S` 加 `bh_st_nmi`（`pushq $2; jmp bh_st_irq`）。`bh_st_irq` 原来的 `xorl %edx, %edx` 改成 `movq 80(%rsp), %rdx`，即 iret 帧里被打断的 RIP，作为 a2 传出。`bh_selftest` 里加 `st_gate(2, bh_st_nmi, 0)`。NMI 不走 IST，以免压坏正在 IST1 上运行的 irq 帧。
  - **`st_hostcall` 的 `case 16`**：开头判断 `if (a1 == 2 && bh_cpu_claim_diag_nmi(cpu))`。成立时：`st_diag` 加 1；如果 `a2` 落在 `[bh_st_wedge_loop, bh_st_wedge_end)` 里，`st_diag_in` 加 1，否则打 `selftest cpu %d: diagnostic NMI outside the wedge loop at %#lx`；最后 `return 0`，不再注入给 Linux。
  - **结束时的断言**：

```c
bh_logf("selftest: diagnostic NMIs %ld, inside the wedge loop %ld", diag, inside);
if (selftest_wedge && !diag) { bh_logf("selftest: no diagnostic NMI reached the wedged CPU"); st_failed = 1; }
if (diag != inside) { bh_logf("selftest: a diagnostic NMI landed outside the wedge loop"); st_failed = 1; }
if (!selftest_wedge && diag) { bh_logf("selftest: a diagnostic NMI was sent to a CPU that never wedged"); st_failed = 1; }
for (i = 0; i < started; i++)
	if (bh_cpu_claim_diag_nmi(i)) { bh_logf("selftest: cpu %d: a diagnostic NMI was left pending", i); st_failed = 1; }
```

  - 在 `host/cpu.c` 里先放桩：`int bh_cpu_claim_diag_nmi(int cpu) { return 0; }`，并导出、加入重命名列表。

- [x] **Step 2: 运行，确认失败** — `ca559aa`
  - 命令：`BERINGIA_NO_BUILD=1 BERINGIA_SELFTEST_ARGS='selftest_wedge=8' scripts/run/selftest.sh 14 2 50`
  - 预期：有 `selftest: no diagnostic NMI reached the wedged CPU`、`selftest: FAILED`。

- [x] **Step 3: 实现** — `ca559aa`
  - **公共 helper**：把 `bh_cpu_recall(i, calls)` 的主体抽成 `static bool bh_cpu_send_nmi(int i, u64 calls, atomic_t *pending)`。守卫一字不改；召回传 `&c->nmi_pending`，watch 传 `&c->diag_pending`（新增的每 CPU `atomic_t`）。
  - **watch 发送诊断 NMI**：先在 `struct bh_watch_view` 里加两个字段：`unsigned int nmis`（本轮已发数）和 `bool diag_sent`（上个 tick 发过）。在 `quiet >= wedge_secs` 期间，每个 tick 最多发一个，总数不超过 `wedge_nmis`。发出去了打 N，没发出去打 N′。如果 `diag_sent` 为真而 `diag_pending > 0`，就 `atomic_set(..., 0)` 并打 L。
  - **`bh_cpu_nmi`**：`nmi_pending` 认领失败之后，再试着认领 `diag_pending`，记录方式相同（`nmi_ip`、`nmi_flags`、`nmi_seen`）。watch 每个 tick 都调用 `bh_cpu_report_nmi(i, &wv->seen)`。
  - **清零时机**：CPU 恢复时（打 R 的分支），以及 `bh_cpu_back` 里，都把 `diag_pending` 和本轮的 NMI 计数清零。
  - **参数说明**：`wedge_nmis` 的 `MODULE_PARM_DESC` 写 `"diagnostic NMIs the watch sends, one a second, to a CPU it reports, to learn where the foreign kernel is (0: none)"`。

- [x] **Step 4: 运行，确认通过** — `ca559aa`
  - 卡死组：`BERINGIA_NO_BUILD=1 BERINGIA_SELFTEST_ARGS='selftest_wedge=8' scripts/run/selftest.sh 14 2 50`
    - 预期：`selftest: diagnostic NMIs 3, inside the wedge loop 3`（下限 1，且两个数必须相等）；有 3 行 N；没有 L 行；有 `selftest: PASSED`；有 `kernel warnings: 0`；`dmesg | grep -c Uhhuh` 为 0。
  - 对照组：`BERINGIA_NO_BUILD=1 scripts/run/selftest.sh 10 2 50`
    - 预期：`selftest: diagnostic NMIs 0, inside the wedge loop 0`、`selftest: PASSED`。

- [x] **Step 5: 两个实例** — `ca559aa`
  - `nm host/beringia_host1.ko | grep -c bh1_cpu_claim_diag_nmi` 应 ≥ 1。
  - `modinfo host/beringia_host1.ko | grep -E 'wedge_secs|wedge_nmis'` 应有两行。

- [x] **Step 6: Commit** — `ca559aa`

```bash
git add host/cpu.c host/include/beringia/host.h host/selftest.c host/selftest_asm.S
git commit -m "feat(host): diagnostic NMIs to learn where a stuck hosted CPU is"
```

### Task 3: loader 认领诊断 NMI，以及运行期注入卡死的真机验证

**Files:**
- Modify: `loader/hostcalls.c`：debug 参数块（:25-50）和 `ldr_forward`（:95 起）
- Create: `tests/host/wedge-check.sh`
- Modify: `docs/debugging.md`：召回一节（:77-129）之后加一个 “The run-time wedge watch” 小节

**Interfaces:**
- Consumes：Task 2 的 `bh_cpu_claim_diag_nmi(int cpu)`，以及日志行 A、N、L。
- Produces：
  - loader 参数 `debug_wedge`（int，0644，默认 -1）；
  - 日志行 D、F、W；
  - `tests/host/wedge-check.sh CPU`：以 root 在一个正在运行的 run 上执行，退出码 0 表示通过，1 表示失败。

- [ ] **Step 1: 先写检查脚本 `tests/host/wedge-check.sh CPU`**
  - **准备**：往 `/dev/kmsg` 写一个标记；`echo CPU > /sys/module/beringia_xnu/parameters/debug_wedge`；`sleep 8`。
  - **检查**：只看标记之后的 dmesg，逐项输出 `PASS` 或 `FAIL`：
    - (a) 有该 CPU 的 W 行；
    - (b) 有该 CPU 的 A 行；
    - (c) 至少一行该 CPU 的 D 行，而且每个地址在 `/proc/kallsyms` 里往前最近的符号都是 `bh_hostcall_trampoline [beringia_host]`（自旋点是该 trampoline 里的 `.Lspin`，见 `world_asm.S:371`）；
    - (d) 没有 L 行；
    - (e) 没有 `Uhhuh`。
  - **退出码**：全部 PASS 才 `exit 0`。
  - 脚本里不 stop run。
  - 这个脚本对旧模块一定失败，因为 W 和 D 行在旧代码里不存在。不为了看它失败而单独起一个 run。

- [ ] **Step 2: 实现 `loader/hostcalls.c`**
  - **参数**：`debug_wedge`，说明写 `"debug: this hosted CPU spins in XNU with interrupts off from its next forwarded interrupt on, while the run goes on (-1: none)"`。在文件头的注释块里补一条说明。
  - **`ldr_forward` 中的 NMI 处理**：放在召回认领之后。
    - `vec == LDR_NMI_VECTOR && bh_cpu_claim_diag_nmi(cpu)`：打 D，`return bh_stop_requested(cpu) ? BH_ABORT : 0;`，不注入给 Linux。
    - 其余的 vec 2：先打 F，不节流，再按原路径注入。
  - **`debug_wedge`**：在 `bh_reinject_irq(vec)` 之后、尚未 halt 的路径上检查：`cpu == READ_ONCE(debug_wedge) && !xchg(&wedge_spun, 1)` 成立时，打 W，然后 `return BH_DEBUG_SPIN;`。放在注入之后，是为了先把这个向量的 EOI 发掉。

- [ ] **Step 3: 构建**
  - 以 solar 构建 host 和 loader。
  - `ls loader/beringia_xnu.ko loader/beringia_xnu1.ko` 两个都要在。

- [ ] **Step 4: 真机注入**
  - **起 run**：用 `r0/runq.sh` 提交一个 4 CPU 的 run。命令与 145440 相同：`bash /home/solar/beringia-work/p1/run-p1.sh`，前面加上 `BERINGIA_STALL_SECS=60`。
  - **注入**：console 出现 `start cpu 3` 之后至少再等 30 s，以 root 运行 `tests/host/wedge-check.sh 1`，预期全部 PASS、退出码 0。
  - **stop**：接着运行 `scripts/run/stop.sh`。
    - 预期 dmesg 有 `cpu 1: back after 1 NMI(s)`，说明 stop 的召回照常工作。
    - 预期 stop 开始之后没有 N 行。
  - **附带记录**：其他 XNU CPU 可能因为等 cpu1 也跟着卡住。它们的 A 行和 D 行如实记下来，留给 Task 4 参考。

- [ ] **Step 5: 文档**
  - 在 `docs/debugging.md` 新增小节，写清以下内容：
    - `wedge_secs`、`wedge_nmis`、`debug_wedge` 三个参数的含义；
    - 日志行 A、M、B、R、N、N′、L、D、F、W 各自的意思；
    - 诊断 NMI 的守卫与召回相同，而 fail-fast 的 backtrace NMI 没有这个守卫。

- [ ] **Step 6: Commit**

```bash
git add loader/hostcalls.c tests/host/wedge-check.sh docs/debugging.md
git commit -m "feat(loader): claim and log diagnostic NMIs; debug_wedge wedges a hosted CPU at run time"
```

### Task 4: 复现 145440 并按判读表记录

**Files:**
- Create: `docs/research/2026-12-06-hosted-cpu-wedge.md`（沿用 `docs/research/` 现有文档的语言与格式）

**Interfaces:**
- Consumes：Task 1–3 的日志行；`tools/debug/symbolize.py`。

- [ ] **Step 1: 统计历史发生次数**
  - 对 `/mnt/c/Users/solar/xnu-work/runs/2026120*/` 下的每个 run，只读它的 console 尾部：`tail -c 4M "$d/console.log" | grep -am1 "rcu_preempt detected stalls"`。console 可能有几千万行；不要对 `/mnt/c` 做全树 grep。
  - 记下有 stall 的 run，以及每个 run 中 stall 之前最后一条 `start cpu` 行。

- [ ] **Step 2: 复现**
  - 用 runq 提交 3 次 P1 capture-probe：`bash /home/solar/beringia-work/p1/run-p1.sh`。配置不变：fail-fast 开启，watch 使用默认参数。
  - 每次结束后，从该 run 的 console 抽取相关行，保存在 run 目录里，不进 git：
    `grep -aE "while running|meanwhile|diagnostic NMI|Linux's NMI, forwarded|host calls again|never claimed|rcu_preempt detected stalls|start cpu" console.log | tail -300 > wedge-lines.txt`

- [ ] **Step 3: 符号化**
  - **找 KERNEL**：用该 run 的 `meta.txt` 里 `xnu_src` 对应的构建目录，找出与 `kernel_sha256` 同一次构建的 `kernel.development.unstripped`。
  - **先做自检**：把 `start cpu N (entry 0x…)` 行里的 entry 地址交给 `tools/debug/symbolize.py KERNEL` 解析，结果必须是 XNU 的 AP 入口符号。如果不是，说明 slide 或 kernel 选错了，停在这里报告，不要继续解读。
  - **正式符号化**：再把 D 行和 F 行里所有 `0xffffff80…` 地址符号化。`0xffffffffc0…` 是 Linux 模块地址，用 `/proc/kallsyms` 对照；这需要 run 还在，或者在同一次 WSL 启动期间对照。

- [ ] **Step 4: 按判读表下结论**。表是事先写好的。不在表里的情况，结论一律记为“未判定”。

| 观测 | 判读 | 下一步 |
|---|---|---|
| D 或 F 行是 XNU 地址，多次采样落在同一个函数 | XNU 在该函数里关中断自旋 | 读 `xnu_rev` 对应源码里的这条路径，另写修复计划 |
| D 行是 `beringia_host` 的地址（trampoline 或 world switch） | 卡在宿主的过渡代码里 | 按偏移读 `world_asm.S`，另写修复计划 |
| 有 A 行，没有 D 行，有 L 行 | 诊断 NMI 没有进到转发路径：可能被 `bh_tidt_nmi` 的 iretq 吞掉，也可能 XNU 的 NMI handler 没转发 | 给 XNU 的 hosted NMI 路径插桩 |
| 有 A 行，没有 D 行，有 `an NMI found Linux CPU … in Linux` | CPU 其实已经离开了外部世界 | 查 `in_foreign` 的维护（`bh_world_run`） |
| 卡住的 CPU 只有 B 行 | 某个 host call 在 Linux 里不返回 | 按 B 行的 `nr` 读对应的 host call |
| 出现 RCU stall，但没有任何 A 或 B 行 | watch 自己没运行（CPU 0 也被拖住了） | 查 CPU 0 当时在做什么，再考虑改用 hrtimer |
| 3 次都没有卡死 | 未复现 | 结合 Step 1 的历史频率如实记录，到此为止 |

- [ ] **Step 5: 写 `docs/research/2026-12-06-hosted-cpu-wedge.md`**
  - 写入：原始日志行（注明 run id）、符号化结果、对应判读表的哪一行、下一步。
  - 任何没有原始行支撑的说法，都要标成“未核实”。

- [ ] **Step 6: Commit**

```bash
git add docs/research/2026-12-06-hosted-cpu-wedge.md
git commit -m "docs: the hosted-CPU wedge reproduction and its verdict"
```
