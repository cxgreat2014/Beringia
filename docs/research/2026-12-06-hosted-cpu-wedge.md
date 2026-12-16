<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 托管 CPU 卡死：复现与判读

2026-12-07。计划见 [2026-12-06-hosted-cpu-wedge-watch.md](../superpowers/plans/2026-12-06-hosted-cpu-wedge-watch.md)，本文是它的 Task 4：
用 Task 1–3d 的 watch 和诊断 NMI 复现 run `20261206-145440` 那类卡死，并只按事先写好的判读表（第 5 节）下结论。
表外的情况记“未判定”；没有原始行支撑的说法记“未核实”。

行的名字和含义以 `docs/debugging.md`“The run-time wedge watch”一节为准：A（`cpu N: in the foreign world and no host
call for S s while running`）、M（`meanwhile`）、B（`in Linux in one host call (nr X)`）、R（`host calls again`）、
N（`sent a diagnostic NMI`）、D（`xnu: cpu N: diagnostic NMI: it was at`）、F（`Linux's NMI, forwarded`）、
L（`its diagnostic NMI was never claimed`）。打印处在 `host/cpu.c:293-384` 和 `loader/hostcalls.c:116-194`。
`fee3267` 起，D 和 F 每个 CPU 每秒只打前 3 行，其余计数，之后补一行 `M more … were not printed` 的汇总
（`loader/hostcalls.c:105-155`）。下文的计数都包括汇总行。

## 1. 历史发生次数（Step 1）

**范围**：只扫 C: 上的 run（`/mnt/c/Users/solar/xnu-work/runs/2026120*/`，共 31 个）。E: 上的归档 run 没有扫：
2026-12-07 16:59 Windows 蓝屏之后（原因未核实），E: 暂停大批量读写。run `20261206-145440` 本身也在 E:
（`docs/runs-archived.txt:177`），不在本次统计内。

**方法**：每个 run 只读 `console.log` 的末尾：`tail -c 4M console.log | grep -am1 "rcu_preempt detected stalls"`。
12:09 之前的 run，console 已经无损去重，文件第一行写明存的是源日志的哪一段。

**结果**：31 个 run 里只有 1 个有 RCU stall。它是 `boot.sh` 启动的 run，不是 P1。

| run | stall 行 | stall 之前最后一条 `start cpu` |
|---|---|---|
| `20261207-162831` | `console.log:3969` `[14135.725802] rcu: INFO: rcu_preempt detected stalls on CPUs/tasks:`；`:3970` `2-...0: (1 GPs behind)` | `console.log:3955` `[14073.783211] beringia: xnu: start cpu 2 on linux cpu 3 (entry 0xffffff802059f0e0, cr3 0x233bb000)` |

其余 30 个 run，末尾 4 MiB 里都没有 stall 行。

## 2. 判读工具的修正（`1769de2`）

`tests/host/wedge-check.sh` 的 (e) 检查原来只数 `Uhhuh`。

Linux 对一个没有被任何 NMI_LOCAL handler 认领的 NMI，会打下面三种行之一（`default_do_nmi`，WSL2 内核 6.18.58.1 的
`arch/x86/kernel/nmi.c:355-479`）：
- 端口 0x61 有原因位时（`nmi.c:421` 读取，`:423-427` 判断；`arch/x86/include/asm/mach_traps.h:11-15`），打
  `NMI: PCI system error (SERR)`（`nmi.c:270`）或 `NMI: IOCK error`（`:294`）；
- 否则才打 `Uhhuh. NMI received for unknown reason`（`:342`）。

这台 Hyper-V 主机的端口 0x61 读出 0xff：run `20261207-162150` 里有 302 行 `NMI: PCI system error (SERR) for reason ff`。
所以原来的 (e) 是盲的。修正后，三种行都算。

离线 RED/GREEN 用假 sysfs，在检查的标记之后往内核日志写一条带标签的测试行（runq job `wedge-t4-wce`，2026-12-07 20:30，日志在 `/home/solar/beringia-work/runq/logs/`）：
- 旧脚本：遇到 SERR 或 IOCK 行仍判 (e) PASS，只有 Uhhuh 行才 FAIL；
- 新脚本：三种行都判 FAIL，没有这类行时 PASS。

## 3. 复现（Step 2、Step 3）

**配置**（三次相同）：
- 入口：gpu-main 里的 `scripts/run/p1/run-p1.sh`，默认门控 `p1-gpu`，没有用 `P1_GATE=`。
- 代码：`commit=1a7b711…`、`git_dirty=0`（各 run 的 `meta.txt`）。`1769de2` 之后 main 上别人的提交只改了 run 脚本、
  tools 和文档，没有改 `host/`、`loader/`、`xnu/`。
- GPU 产物：在同一个 runq job 里，先以 solar 身份从 `1a7b711` 重建门控的产物（门控 4 个，连同依赖 m2v-bridge 共 5 个），再启动；预检记录在各 run 的
  `preflight.json`。
- 内核：KC `be08f6f9…`，XNU 6785437（xnu-recover 的 `beringia-hosted`）；模块 `beringia_host.ko` `36bbdfa6…`、`beringia_xnu.ko` `870891cd…`。
- fail-fast 开着：运行中读到 `rcu_cpu_stall_timeout` 为 20，`kernel.panic_on_rcu_stall = 1`，`kernel.softlockup_panic = 1`。
- watch 用默认参数：运行中从 `/sys/module/beringia_host/parameters` 读到 `wedge_secs=3`、`wedge_nmis=3`。
- 运行中还对 `/proc/kallsyms` 里 beringia 模块的符号做了快照，供 `0xffffffffc0…` 地址对照；三次都没用上。
- job 脚本和这些读数在 `/home/solar/beringia-work/evidence/wedge-t4/`（`p1-job.sh`，`p1-r1/`…`p1-r3/`）；各 job 的日志在 `/home/solar/beringia-work/runq/logs/` 下，以 job 名结尾。

| 次 | runq job | run | P1 | wedge-lines.txt |
|---|---|---|---|---|
| 1 | `wedge-t4-p1-r1` | `20261207-211908` | `run-p1.sh` 退出 0；A、B 两阶段都有 SUMMARY，`tccd_restarted=1`；有序停机（`armed.stopped`） | 3 行，都是 `start cpu` |
| 2 | `wedge-t4-p1-r2` | `20261207-212525` | 同上 | 3 行，都是 `start cpu` |
| 3 | `wedge-t4-p1-r3` | `20261207-213132` | 同上 | 3 行，都是 `start cpu` |

`wedge-lines.txt` 用的是计划里的 grep，结果存在各 run 目录里。三个 run 的整份 console 里，以下各类行都是 0：
A、M、B、R、N、D、F，D 和 F 的汇总行，L，`an NMI found Linux CPU`，`still on the host's boot IDT`，
`held in its host calls' switches`，`rcu_preempt detected stalls`，`soft lockup`，未知 NMI（Uhhuh、SERR、IOCK），panic。

**符号化自检**：三个 run 的 `start cpu 1/2/3` 行，entry 都是 `0xffffff802059f0e0`，解析为 `_vstart+0x0`。
KERNEL 是 gpu-main 构建根里的 `kernel.development.unstripped`（`eaa461e0…`），与 KC `be08f6f9…` 出自同一次构建：
两个文件的时间是 12:23:11 和 12:23:29，都落在 runq job `wedge-3c-xnu-kc`（2026-12-07 12:22 开始）的运行时间里
（它在 `/home/solar/beringia-work/runq/logs/` 下的日志写到 12:23，最后一行是 `==> KC: 61 kexts`）。`vstart` 就是托管 AP 的入口：
`osfmk/i386/mp_native.c:79-86` 把 `&vstart` 填进 `BERINGIA_CALL_CPU_START`；`osfmk/i386/i386_init.c:748-759` 说明，
非引导 CPU 以 `boot_args_start == 0` 进入 `vstart`（xnu-recover `beringia-hosted`，6785437）。三次都没有 D 或 F 行，
所以没有需要正式符号化的地址。

更早提交的两次（job `wedge-t4-p1-1`、`wedge-t4-p1-2`，20:32 提交）都没有启动：`gpu/dxg/scripts/build-m2v-bridge.sh:38`
报 `cargo: command not found`（exit 127），原因是 job 用 `runuser` 时 PATH 里没有 solar 的 `~/.cargo/bin`。
把 cargo 加进 PATH 后重新提交，就是上表的三次。第三次（`wedge-t4-p1-3`）在运行前撤销。

## 4. 已有数据点：run `20261207-162831`（3d 注入之前自己卡死）

**run 条件**（`meta.txt`）：
- 由 `boot.sh` 启动，不是 P1。3d 报告说用了 `BERINGIA_STALL_SECS=60`，`meta.txt` 不记这一项；stall 报告里是
  `t=15005 jiffies`（`:3971`）。
- `beringia_rev=80f9fcc`。80f9fcc 与 3d 报告写的 host `6b11b47` 在 `host/`、`loader/` 下内容相同（`git diff 6b11b47 80f9fcc -- host loader` 为空）。
- `xnu_rev=xnu-12377.1.9-71-g6785437`，`kernel_sha256=be08f6f9…`；4 个托管 CPU，在 Linux CPU 1–4 上。
- VM 在 16:29:39 重置（run 目录里的 incident 文件和 watchdog 日志，文件名带这个时间）。

**原始行**（`console.log`，行号在前；抽取结果在 `/home/solar/beringia-work/evidence/wedge-t4/run-20261207-162831/wedge-lines.txt`）：

```
3948:[14073.679337] beringia: xnu: start cpu 1 on linux cpu 2 (entry 0xffffff802059f0e0, cr3 0x233bb000)
3955:[14073.783211] beringia: xnu: start cpu 2 on linux cpu 3 (entry 0xffffff802059f0e0, cr3 0x233bb000)
3956:[14073.783676] beringia: cpu 2: start on Linux CPU 3 (thread was prepared)
3957:[14073.783686] beringia: cpu 2: thread on Linux CPU 3 (18 us after the wake)
3958:[14076.693775] beringia: cpu 2: in Linux in one host call (nr 0) for 3 s while running
3959:[14077.757756] beringia: cpu 0: in Linux in one host call (nr 20) for 3 s while running
3960:[14077.758062] beringia: cpu 1: in the foreign world and no host call for 3 s while running (Linux CPU 2)
3961:[14077.758261] beringia: cpu 0:   meanwhile in Linux, in a host call, 0 host call(s) in the last second
3962:[14077.758444] beringia: cpu 2:   meanwhile in Linux, in a host call, 0 host call(s) in the last second
3963:[14077.758767] beringia: cpu 1: sent a diagnostic NMI to Linux CPU 2 (1 of 3)
3964:[14077.758844] beringia: xnu: cpu 1: diagnostic NMI: it was at kernel 0xffffff80205a8f8c
3965:[14078.870499] beringia: cpu 1: sent a diagnostic NMI to Linux CPU 2 (2 of 3)
3966:[14078.870523] beringia: xnu: cpu 1: diagnostic NMI: it was at kernel 0xffffff80205bd8d2
3967:[14080.005024] beringia: cpu 1: sent a diagnostic NMI to Linux CPU 2 (3 of 3)
3968:[14080.005069] beringia: xnu: cpu 1: diagnostic NMI: it was at kernel 0xffffff80205bd8be
3969:[14135.725802] rcu: INFO: rcu_preempt detected stalls on CPUs/tasks:
3970:[14135.726225] rcu: 	2-...0: (1 GPs behind) idle=450c/1/0x4000000000000000 softirq=361580/361581 fqs=3013
3972:[14135.726792] Sending NMI from CPU 18 to CPUs 2:
3977:[14135.728520] beringia: xnu: cpu 1: Linux's NMI, forwarded (it was at kernel 0xffffff80205bd8de)
4021:[14135.730775] Kernel panic - not syncing: RCU Stall
```

**计数**：A 1、M 2、B 2、N 3、D 3、F 1，D 和 F 的汇总行 0，L 0，R 0，`an NMI found Linux CPU` 0，未知 NMI 0。
没有 XNU 自己的 panic 行（console 里 `mp_rv_action` 出现 0 次）。stall 报告只列了 Linux CPU 2（`:3970`），也就是托管 CPU 1。

**符号化**（Step 3）：
- KERNEL 和自检同第 3 节：`start cpu` 的 entry 解析为 `_vstart+0x0`，自检通过。
- D 和 F 用 `tools/debug/symbolize.py KERNEL`（slide 0x20000000）解析。地址的 bit 0 是 user 标志，loader 打印前已清掉。

| 行 | 地址 | 符号 |
|---|---|---|
| `:3964` D | `0xffffff80205a8f8c` | `__rtc_nanotime_read+0xc` |
| `:3966` D | `0xffffff80205bd8d2` | `_mp_rendezvous_action+0x1a2` |
| `:3968` D | `0xffffff80205bd8be` | `_mp_rendezvous_action+0x18e` |
| `:3977` F | `0xffffff80205bd8de` | `_mp_rendezvous_action+0x1ae` |

- 没有 `0xffffffffc0…` 地址，所以不需要 `/proc/kallsyms`（这次 VM 启动早已结束）。
- 反汇编（`llvm-objdump`，同一个 KERNEL）：+0x18e、+0x1a2、+0x1ae 都在 `0xffffff80005bd8a0`–`0xffffff80005bd8ec` 这个循环里。
  循环读 `_mp_rv_exit` 并与 `_mp_rv_ncpus` 比较，是 `mp_rendezvous_action` 的出口屏障自旋（`osfmk/i386/mp.c:915-922`）。
- `__rtc_nanotime_read` 是否在这个循环的调用链上，没有栈可证，未核实。可能的链是 `mp_spin_timeout`（`mp.c:806-823`）
  → `machine_timeout_suspended` → `mp_recent_debugger_activity`（`mp.c:1961-1966`）→ `mach_absolute_time`。

**判读**（Step 4）：

| CPU | 观测 | 表中哪一行 | 判读 |
|---|---|---|---|
| 托管 CPU 1（Linux CPU 2，stall 的那个） | 有 A；D 3 行、F 1 行都是 XNU 地址；4 次采样中 3 次落在 `mp_rendezvous_action` | 第 1 行 | XNU 在 `mp_rendezvous_action` 里关中断自旋 |
| 托管 CPU 0（Linux CPU 1） | 只有 B（`nr 20` 即 `BERINGIA_CALL_CPU_START`，`xnu/include/beringia/abi.h:48`），外加 CPU 1 的 A 带出的 M（`in Linux, in a host call`） | 第 5 行 | 一个 host call（CPU_START）在 Linux 里不返回 |
| 托管 CPU 2（Linux CPU 3） | 只有 B（`nr 0`）和 M | 无 | 未判定：`nr 0` 不是任何调用的编号（`abi.h:36-38`，编号从 1 起），即这个 CPU 还没做过 host call，表中第 5 行“读对应的 host call”在这里无物可读 |

三个 CPU 之间谁因谁果，表里没有对应的行：**未判定**。

## 5. 结论

计划的判读表（原文）：

| 观测 | 判读 | 下一步 |
|---|---|---|
| D 或 F 行是 XNU 地址，多次采样落在同一个函数 | XNU 在该函数里关中断自旋 | 读 `xnu_rev` 对应源码里的这条路径，另写修复计划 |
| D 行是 `beringia_host` 的地址（trampoline 或 world switch） | 卡在宿主的过渡代码里 | 按偏移读 `world_asm.S`，另写修复计划 |
| 有 A 行，没有 D 行，有 L 行 | 诊断 NMI 没有进到转发路径：可能被 `bh_tidt_nmi` 的 iretq 吞掉，也可能 XNU 的 NMI handler 没转发 | 给 XNU 的 hosted NMI 路径插桩 |
| 有 A 行，没有 D 行，有 `an NMI found Linux CPU … in Linux` | CPU 其实已经离开了外部世界 | 查 `in_foreign` 的维护（`bh_world_run`） |
| 卡住的 CPU 只有 B 行 | 某个 host call 在 Linux 里不返回 | 按 B 行的 `nr` 读对应的 host call |
| 出现 RCU stall，但没有任何 A 或 B 行 | watch 自己没运行（CPU 0 也被拖住了） | 查 CPU 0 当时在做什么，再考虑改用 hrtimer |
| 3 次都没有卡死 | 未复现 | 结合 Step 1 的历史频率如实记录，到此为止 |

- **三次 P1（`20261207-211908`、`20261207-212525`、`20261207-213132`）**：都没有卡死，对应第 7 行，**未复现**。
  历史频率：C: 上 31 个 run 里只有 1 个卡死（`20261207-162831`），而且它不是 P1。E: 上的 run（含 `20261206-145440`）没有统计。
  P1 复现到此为止。
- **run `20261207-162831`**：托管 CPU 1 对应第 1 行，托管 CPU 0 对应第 5 行，托管 CPU 2 未判定，三者之间的因果未判定。

## 6. 下一步（只列表中给出的）

**第 1 行，托管 CPU 1**：读 `xnu_rev`（6785437）源码里的这条路径，另写修复计划。读源码的起点（以下是路径，不是结论）：
- `mp_rendezvous_action` 的出口屏障：`osfmk/i386/mp.c:915-922`；
- `mp_rendezvous_no_intrs`：`mp.c:1041-1049`；
- `intel_startCPU`：`mp.c:427-467`，它把 `start_cpu` 作为 rendezvous 的 action；
- `start_cpu`：`mp.c:350-377`，在发起启动的 CPU 上调 `i386_start_cpu`（`mp.c:368`）；
- `i386_start_cpu` 在托管模式下就是 `BERINGIA_CALL_CPU_START`：`osfmk/i386/mp_native.c:79-86`。

这与同一秒里 CPU 0 的 B 行（`nr 20`）对得上。由此有一个假设：CPU 1 在出口屏障上等 CPU 0，而 CPU 0 正在 `start_cpu` 的
CPU_START host call 里。**未核实**：没有 CPU 0 的栈。另外，XNU 自己的 rendezvous 超时（`mp_spin_timeout`，`mp.c:806-823`）
在大约 58 s 里没有 panic，原因也未核实。

**第 5 行，托管 CPU 0**：读 host call `nr 20`。
- 这个 run 加载的代码（`80f9fcc`）：`loader/hostcalls.c:480-510`，调用 `bh_cpu_start`，见 `host/cpu.c:573-609`；当前 main 的对应位置是 `loader/hostcalls.c:556-586`、`host/cpu.c:568-604`。
- `console.log:3956` 是 `bh_cpu_start` 末尾的日志行（80f9fcc 的 `host/cpu.c:605`）。也就是说，`bh_cpu_start` 已经走到了末尾。
- 从那以后到 14135 s，CPU 0 在 Linux 里做什么，没有证据：stall 报告只回溯了 Linux CPU 2，没有 Linux CPU 1 的栈。
- 托管 CPU 2 的线程在 `:3957` 开始运行，之后只有 B 行（`nr 0`，即没做过 host call）和 M 行（在 Linux 里）。它为什么一直没有进入外部世界，同样未知。

**第 7 行，三次 P1**：未复现，到此为止。

`20261206-145440` 与 `20261207-162831` 都在 AP 启动时卡住：
- 计划的“依据”第 1 条写，145440 的 stall 出现在 XNU cpu1–3 启动（40812.06–.13 s）之后约 20 s。本任务没有读 E: 上的这个 run，**未核实**。
- 162831 的卡死出现在 `start cpu 2` 之后 3 s，有原始行支撑（第 4 节）。

两者是否同一原因，**未判定**。
