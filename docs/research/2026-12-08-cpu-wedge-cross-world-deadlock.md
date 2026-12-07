# 托管 CPU 卡死的根因：跨世界的死锁环（2026-12-08）

状态：环的结构由 run `20261207-162831` 的 trace 文件写入顺序确认；Linux 一侧具体卡在哪一环未核实，由计划 [../superpowers/plans/2026-12-08-cpu-wedge-cross-world-deadlock.md](../superpowers/plans/2026-12-08-cpu-wedge-cross-world-deadlock.md) 的 Task 1 复现并确定。
接续 [2026-12-06-hosted-cpu-wedge.md](2026-12-06-hosted-cpu-wedge.md)：那份记录把三个 CPU 各自的状态判读到“因果未判定”为止。

数据点：run 20261207-162831（`/mnt/c/Users/solar/xnu-work/runs/20261207-162831/`；host 和 loader 的代码等于 cf7ed91）。

## 证据
- `console.log`（带时间戳）：
  - `:3955` 14073.783211 `xnu: start cpu 2 on linux cpu 3`；
  - `:3956` 14073.783676 `cpu 2: start on Linux CPU 3 (thread was prepared)`；
  - `:3957` 14073.783686 `cpu 2: thread on Linux CPU 3 (18 us after the wake)`；
  - `:3958` 14076.69 `cpu 2: in Linux in one host call (nr 0) for 3 s`；
  - `:3959` `cpu 0: in Linux in one host call (nr 20)`；
  - `:3960` `cpu 1: in the foreign world and no host call for 3 s`；
  - 14135.7257：RCU stall，只列出 Linux CPU 2；
  - `:3977` 14135.728 `cpu 1: Linux's NMI, forwarded`；
  - `:4021` 14135.7308 `Kernel panic - RCU Stall`。
- CPU 1 的 3 次诊断 NMI：一次落在 `__rtc_nanotime_read+0xc`，两次落在 `_mp_rendezvous_action+0x18e/+0x1a2`，即出口屏障的自旋（`osfmk/i386/mp.c:915-922`）。
- **`trace.txt` 是同样的行，按真正写进文件的顺序排**：
  - `:3952` `xnu: start cpu 2 ...`；
  - `:3953-3967`：监视行、3 次 NMI、64.3 s 的统计行；
  - `:3968` `cpu 1: Linux's NMI, forwarded`；
  - `:3969` `cpu 2: thread on Linux CPU 3`；
  - `:3970` `cpu 2: start on Linux CPU 3`；
  - `:3971-3975` `xnu2: i386_init_slave() CPU2`、`xnu0: Started cpu 2`、`xnu0: BERINGIA: CPU 2 started (0)`。最后这几行只在 trace 里有，console 在 panic 时已经断了。
- 所以：14073.7837 打印的两行（`:3969`、`:3970`），62 s 之后才写进 trace，排在 NMI 行之后。NMI 之后 2 ms 之内，CPU 2 进了 XNU，CPU 0 的 CPU_START 也返回了。

## 代码
- `host/main.c:94-113` `bh_log`（cf7ed91 和 main 相同）：
  - 上下文可睡眠时（`!in_interrupt() && !irqs_disabled() && preemptible()`），先 `flush_work(&trace_work)`，再 `trace_write()`：`mutex_lock(&trace_lock)`，`kernel_write` 到 trace 文件。
  - trace 文件是 `/mnt/c/.../runs/<id>/trace.txt`，在 9p drvfs 上：`trans=fd, cache=0x5`。
  - 原子上下文时，写进 ring，再 `queue_work(system_unbound_wq, &trace_work)`。
- `loader/hostcalls.c:556-586` 的 CPU_START：调 `bh_cpu_start` 之前先 `preempt_enable(); local_irq_enable();`。`bh_cpu_start`（`host/cpu.c:568-604`）里有 `bh_logf("cpu %d: start on Linux CPU ...")`，这时是可睡眠上下文，所以走同步写。
- `host/cpu.c:122-139` `bh_cpu_thread`：新线程在 `bh_world_run` 之前调 `bh_logf("cpu %d: thread on Linux CPU ...")`，也是可睡眠上下文。
- XNU 这一侧：`intel_startCPU`（`mp.c:427-467`）把 `start_cpu` 作为 `mp_rendezvous_no_intrs` 的 action。发起的 CPU 在 action 里调 `i386_start_cpu`，也就是 CPU_START 主机调用（`mp_native.c:79-86`）；其余 CPU 关着中断，在出口屏障上自旋等它。

## 判读：跨世界的死锁环
1. CPU 1 在 XNU 里关中断自旋，等 CPU 0 完成 rendezvous 的 action。
2. CPU 0 在 Linux 的主机调用里睡在 `flush_work(&trace_work)`；CPU 2 的新线程同样。
3. `trace_work` 没有执行，原因是它依赖 CPU 1 占着的 Linux CPU 2 做某件事：
   - 可能是 unbound kworker 被放到了它的运行队列上；
   - 可能是重调度 IPI；
   - 也可能是 9p 的 `trans_fd` 用 `schedule_work` 的 per-CPU 工作或 hv_sock 的中断。
   - 具体是哪一环，**未核实**。依据只有一条：RCU stall 的 NMI 一打进 Linux CPU 2，一切立刻恢复。
4. `panic_on_rcu_stall=1` 在同一时刻杀掉了 VM。
- 偶发的原因：只有当 trace 那条路径恰好需要被占住的那个 Linux CPU 时才成环。
- main 仍有这段代码。已有的缓解只有 `a70032d`（`boot.sh:254-287` 挪 VMBus 通道）。被托管 CPU 占用的 Linux CPU，没有从调度器、unbound 工作队列、定时器里隔离出来。内核是 6.18.58.1-microsoft-standard-WSL2。
- run 145440（CPU 启动约 20 s 后，hosted CPU 1、2 stall）是不是同一个环：未核实，原始 run 在 E:。

## 计划要点（计划见上）
- **T1 确定性复现**，用自测框架：
  - CPU A 在可睡眠的主机调用里 `bh_logf`，开着 trace 文件；
  - 同时 CPU B 关中断自旋 N 秒，不做主机调用；
  - 记录 A 的调用时长；
  - 超时的时候把 trace kworker 和阻塞线程的栈打出来（`sched_show_task`），确定 Linux 一侧到底是哪一环。
- **T2 根治其一**：主机调用路径上的日志永不阻塞调用者。`bh_log` 一律走 ring，或者只对 `!current->in_hostcall` 的上下文同步写；trace 的写入放到不依赖托管 CPU 的线程里。
- **T3 根治其二**（结构性）：托管期间，把被占用的 Linux CPU 从 Linux 的调度和工作队列里隔离出来：
  - unbound workqueue 的 cpumask；
  - IRQ 亲和；
  - 定时器迁移；
  - RCU 回调；
  - 逐项读 6.18 的源码确认哪些接口可用，例如 cpuset 的 isolated partition、`/sys/devices/virtual/workqueue/cpumask`。
  - 这一条和“核越多越慢”有没有关系，要量：落在托管 CPU 上的 Linux 工作被拖延了多久。
- **T4**：清点所有会在主机调用里睡眠的路径：block I/O（`block_io_lock` 加 bio）、CPU_START、`debug_halt_block`、yield 和 idle。逐个确认，当别的托管 CPU 关着中断等调用者的时候，它们会不会成环。
