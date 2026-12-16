<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 托管 CPU 卡死的根因：跨世界的死锁环（2026-12-08）

状态：环的结构由 run `20261207-162831` 的 trace 文件写入顺序确认；2026-12-09 在自测里复现了同一条路径上的延迟并修掉了它（最后一节）；9p 回复变慢的原因仍未核实。计划 [../superpowers/plans/2026-12-08-cpu-wedge-cross-world-deadlock.md](../superpowers/plans/2026-12-08-cpu-wedge-cross-world-deadlock.md) 的 Task 1 复现并确定。
接续 [2026-12-06-hosted-cpu-wedge.md](2026-12-06-hosted-cpu-wedge.md)：那份记录把三个 CPU 各自的状态判读到“因果未判定”为止。

数据点：run 20261207-162831（`/mnt/c/Users/solar/xnu-work/runs/20261207-162831/`；host 和 loader 的代码等于 6b11b47）。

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
- `host/main.c:94-113` `bh_log`（6b11b47 和 main 相同）：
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

## 复现与第一项修复（2026-12-09，计划 Task 1、Task 2）

**复现**：新增自测模式 `selftest_logblock=N`（`host/selftest.c`）。
- 每第 N 次 yield，像 loader 的 CPU_START 那样打开中断和抢占，调一次 `bh_logf`，并计时。
- 配合 `selftest_wedge=10`：另一个 CPU 在外部世界关着中断自旋 10 s。
- trace 文件放在 run 用的文件系统上：`/mnt/c`，9p。
- 在 `3a335ee` 上跑 6 轮，每轮 24 s、4 个 CPU（作业名 `wedge-logblock`）。

| 轮 | 最长一行 | 100 ms 以上 / 1 s 以上 |
|---|---|---|
| 1、2、4、6 | 511–633 ms | 每轮都有 100 ms 以上的；没有 1 s 以上的 |
| 3 | 1292 ms | 1 s 以上 4 行 |
| 5 | 2977 ms | 1 s 以上 7 行，全部落在卡住的那 10 s 里（内核日志 55740.9–55747.1，卡住约在 55737–55746.5） |

- 没有复现 run `20261207-162831` 那种整段阻塞（62 s）；复现的是同一条路径上的延迟。
- **Linux 一侧是哪一环**。第 5 轮卡住期间的 sysrq-w（证据目录的 `dmesg-5.txt`）：
  - `beringia/2`（一个托管 CPU 的线程，在主机调用里）处于 D 状态，栈是 `trace_write` → `kernel_write` → `v9fs_file_write_iter` → `v9fs_xattr_handler_get` → `v9fs_fid_xattr_get` → `p9_client_xattrwalk` → `p9_client_rpc`：在等 9p 的回复；
  - `beringia/1`、`beringia/3` 处于 D 状态，栈是 `trace_write` → `mutex_lock`：在等它持有的 `trace_lock`；
  - 同一时刻别的 9p 用户也停在 `p9_client_rpc`：往 E: 复制的 `cp`、做 getattr 的 `bash`。
- hv_sock 的 VMBus 通道全在 CPU 0（`/sys/bus/vmbus/devices/*/channels/*/cpu`），所以原因不是通道落在被占用的 CPU 上。
- 一个 CPU 关着中断时，9p 的回复为什么变慢，**未核实**。候选是该 CPU 承担的 jiffies 更新职责，以及 RCU 宽限期。
- 测量时磁盘缓解作业正在往 E: 复制，这是同一条 9p 上的另一路流量。

**修复**（`host/main.c`，`8c67f65`）：`bh_log` 不再在调用者的路径上写 trace 文件。
- 所有的行都进 ring，由一个专用线程写出。
- 这个线程让开托管 CPU 所在的 Linux CPU（`bh_cpu_hosted`，`host/cpu.c`）。
- 模块停止时排空 ring。
- ring 满了丢掉的行数会写进 trace；原来是静默丢弃。

同样的 6 轮（作业名 `wedge-logblock-fixed`）：
- 最长一行 0–1 ms，0 轮失败；
- trace 文件里的行数与内核日志一致：第 1 轮 183/183，最后一行 `beringia_host unloaded` 也写出了；
- 原有的 7 个自测全部 PASSED，每个的 trace 行数都等于内核日志行数（作业名 `wedge-regress`）：plain、sleep+tamper、wedge、restart、boot_idt、nmi=4000、tr。

## 其它会睡眠的主机调用（2026-12-09，计划 Task 3）

**成环的条件**。托管 CPU 在主机调用里睡在 Linux 中时，不回应 XNU 的 IPI。需要它回应的另一个 XNU CPU 在外部世界里自旋：
- `mp_rendezvous_action` 等所有 CPU 进入（`osfmk/i386/mp.c:897-903`；关着中断时只轮询 TLB flush），发起者等 `mp_rv_complete`（`osfmk/i386/mp.c:984-986`，超时 panic）；
- `pmap_flush_tlbs` 等每个 CR3 活跃的 CPU 应答（`osfmk/x86_64/pmap.c:3059`、`osfmk/x86_64/pmap.c:3091-3107`）。

自旋的 CPU 关着中断时，它所在的 Linux CPU 对 Linux 不可用。睡着的调用者等的那件事如果要用到这个 Linux CPU，环就闭合。run `20261207-162831` 是这个形状。

| 主机调用 | 睡在哪里 | 在 Linux 里等什么 | 结论与依据 |
|---|---|---|---|
| 块 I/O：flush、读写 | `loader/hostcalls.c:390-392`、`loader/hostcalls.c:421-437`。`block_io_enter`（`loader/hostcalls.c:229-234`）打开抢占和中断，拿互斥锁 `block_io_lock` | `bh_file_sync` → `vfs_fsync`（`host/main.c:233-235`）；`bh_file_rw` → `kernel_read`、`kernel_write`（`host/main.c:225-229`）：页缓存、文件系统、块层 | 实测不成环，见下表。互斥锁的持有者是另一个睡在同一段 I/O 里的托管 CPU，不是自旋者 |
| `CPU_START` | `loader/hostcalls.c:580-582` 打开抢占和中断后调 `bh_cpu_start`（`host/cpu.c:579`） | 新 CPU 的线程在它自己的 Linux CPU 上跑起来；这个 Linux CPU 此时还没有进外部世界 | 它周围的日志行是 Task 1 找到的那一环，`8c67f65` 已修。修复后的启动次数见“验证”一节 |
| `IDLE` | `loader/hostcalls.c:539-550` → `bh_idle`，`schedule_hrtimeout_range`（`host/cpu.c:981`、`host/cpu.c:984`） | 定时器、kick | 设计如此。XNU 先把这个 CPU 标成空闲（`osfmk/i386/pmCPU.c:131` 的 `MARK_CPU_IDLE`，定义在 `osfmk/i386/pmap.h:858-862`），TLB flush 不等它（`osfmk/x86_64/pmap.c:3059`） |
| `YIELD` | `loader/hostcalls.c:587-589` → `bh_yield`，`cond_resched`（`host/cpu.c:867-874`） | 一次调度 | 设计如此 |
| `debug_halt_block` | `loader/hostcalls.c:75-79`，`msleep(15000)` | 定时器 | 调试开关，默认关 |

**块 I/O 的自测**（`selftest_io=N selftest_io_file=PATH`，`host/selftest.c`，`8cb3fb7`）：
- 每第 N 次 yield，像 `block_io_enter` 那样打开抢占和中断、拿一把互斥锁，写 64 KiB，每第 8 次再 `fsync`，并计时；有一次失败或者达到 1 s，自测就失败。
- 配合 `selftest_wedge=10`：另一个 CPU 在外部世界关着中断自旋 10 s。
- 4 个 CPU，每轮 24 s，目标轮流是 ext4 上的一个文件和这种文件上的 loop 设备（作业名 `wedge-io`）。

| 轮 | 目标 | I/O 次数 | 最长一次 | 1 s 以上 / 失败 |
|---|---|---|---|---|
| 1 | ext4 上的文件 | 1992 | 6 ms | 0 / 0 |
| 2 | loop 设备 | 1983 | 27 ms | 0 / 0 |
| 3 | ext4 上的文件 | 1961 | 13 ms | 0 / 0 |
| 4 | loop 设备 | 1979 | 8 ms | 0 / 0 |

- 第 3 轮进行中，另一个脚本误调了一次 `scripts/run/stop.sh`（模块还在加载中）。这一轮照常通过，但不计入结论。
- 没有覆盖：磁盘镜像放在 9p（`/mnt/c`）上。Task 1 的延迟就出在 9p 上；run 用的镜像在 ext4 上（`$BERINGIA_WORK/assets`）。

## 隔离被占用的 Linux CPU：没有实现（计划 Task 4）

- 内核的 cpuset isolated partition 在这里建不出来。发行版在 cgroup 命名空间里（`/proc/self/cgroup` 是 `0::/non-systemd`）：可见的根的 `cpuset.cpus.exclusive` 不可写（“Operation not permitted”），子分区读回 `isolated invalid (Invalid cpu list in cpuset.cpus.exclusive)`。
- 剩下的办法是改发行版顶层 cgroup 的 `cpuset.cpus` 和内核线程的亲和。这会动到别的项目的进程，要先经用户同意。
- 测量（run `20261209-090848`，`scripts/run/desktop.sh` 150 s，主机上没有别的负载；作业名 `hosted-steal`）。观察 218 s，托管的 Linux CPU 1–4 上：

| 量（每个 CPU，`/proc/stat` 的差值） | 数值 |
|---|---|
| user + nice | 0.00–0.12 s |
| system | 69–83 s |
| idle | 115–133 s |
| iowait | 4.1–6.8 s |
| irq + softirq | 0.3–1.7 s |

- 同一段时间 CPU 0 的 irq + softirq 是 27.8 s：hv_sock 的通道都在它上面。
- 可运行的用户线程在这四个 CPU 上出现 9 次，其中 8 次是采样器自己的 `ps`。
- 内核线程在发行版的 PID 命名空间里看不到，`/proc/schedstat` 不存在，所以没有 run-queue 等待时间这个量。
- 结论：主机空闲时，这四个 CPU 上没有要挡在外面的东西。主机有负载（别的项目在构建）时，**未核实**。

## 验证（计划 Task 5）

- `8c67f65` 之后的真实开机 9 次（run `20261209-073412`, `20261209-074641`, `20261209-075829`, `20261209-080428`, `20261209-082008`, `20261209-083259`, `20261209-084744`, `20261209-085426`, `20261209-090848`），共启动 27 个从 CPU。其中有一次 P1（`20261209-075829`）和两次 e2e（`20261209-080428`、`20261209-082008`）。
  - 运行期间监视没有报告过卡住：9 个 `trace.txt` 里都没有 `while running` 的报告行。
  - 有两次（`20261209-073412`、`20261209-080428`）在 XNU halt 之后，各有一个 CPU 留在 XNU 里，由停止时的召回带回（5 s 后发 1 个 NMI，`back after 1 NMI(s)`）。这是停止路径上的召回（`docs/debugging.md` 的 “Stopping a run”），不是运行期间的卡住。
- 100 次 CPU 启动（作业名 `wedge-starts`，`8cb3fb7`）：34 轮自测，每轮 4 s、4 个 CPU，全部 PASSED。
  - 从 CPU 启动 102 次；
  - 从唤醒到线程在自己的 Linux CPU 上运行：中位数 16 us，最长 473 us；
  - 监视的报告 0 条。
- 自测里的启动不经过 loader 的 `CPU_START`（它直接调 `bh_cpu_start`）；经过 loader 的是上面那 27 次。

**仍然不知道的**：
- run `20261206-145440` 是不是同一个环：**未核实**；
- 一个 CPU 关着中断时，9p 的回复为什么变慢：**未核实**；
- 那 62 s 的整段阻塞没有复现，自测里最长是 3 s。
