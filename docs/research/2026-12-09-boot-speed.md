# 开机速度：时间花在哪里，以及不再陷入 hypervisor 的 world switch（2026-12-09）

状态：world switch 的根因已定位并修复（`f31fd9c`），自测通过。修复前 1、2、4 个 CPU 的开机已读；6、8 个 CPU 的基线和修复后的全部开机已经跑或在排队，**结果尚未读取**（第 3、8 节写明了文件位置）。第 9 节的其余各项未做。

本记录取代 `docs/current-issues.md` 性能一节里 T15（2026-12-02）对 world switch 成本的推断（“约 60 次 MSR 访问，其中许多会陷入”），那里的测量保留作历史；原因现在是逐条指令量出来的。

## 1. 问题与结论

- 问题（用户，2026-12-08）：开机慢，是不是 CPU 被禁用了；8 个 CPU 开机不比 4 个快。
- CPU 没有被禁用：`ncpus=4` 的 run 里 4 个托管 CPU 都在跑，开机前 60 s 忙 87%–100%（第 3 节）。开机是 CPU 受限的，所以每个 CPU 白白花掉的时间直接变成开机时间。
- 托管 CPU 所在的 Linux CPU 也不慢：不是落在能效核或同核的另一个线程上（第 4 节，已排除）。
- 白白花掉的最大一项是 world switch 本身：一次 host call 往返的中位数是 18.8 us，忙时每个 CPU 每秒 6,000–7,400 次，按中位数算是每个 CPU 的 11%–14%。逐条指令计价后，这 18.8 us 几乎全部是会离开 guest、进入 Hyper-V 的特权指令（第 5 节）。
- 根治：往返路径上不再执行任何一条这样的指令（第 6 节）。自测里一次往返从 20,086 ns 降到 1,347–1,403 ns（第 7 节）；真实开机的前后对比在第 8 节。

## 2. 测量方法

- 入口是客户入口 `scripts/run/desktop.sh`（预热过的 golden 镜像，GPU 显示路径），每次只改托管 CPU 数（`BERINGIA_NCPUS`）。主机 i5-13600KF，WSL2 看到 20 个 CPU（10 核 × 2 线程），托管 CPU 从 Linux CPU 1 起。
- 时间线：`tools/perf/boot-timeline.py RUN_DIR`（`8b2410f`），时钟 g 是 guest 的 `mach_absolute_time`，单位秒。“桌面可用”是 loginwindow 的 `LoginComplete`。
- host call 的成本：boot-arg `beringia_hcstats=1`（XNU 给每次往返计时）加 `beringia_xnu.ko stats_timing=1`（loader 给自己的处理计时），`tools/perf/hcstats.py` 把两者并排，差值就是 world switch。中位数是直方图桶的下沿（18.8 us 是 18.8–23.4 us 这一桶）。
- 指令价目表：`tools/perf/hvcost.sh`（本次新增），在本机逐条给 world switch 涉及的特权指令计时。
- 原始输出在 `/home/solar/beringia-work/evidence/boot-speed-20261209/`：每次开机一个目录 `<标签>-<run id>/`（`timeline.txt`、`hcstats-first60.txt`、`job.log`），价目表 `hvcost-cpu19-b.txt`、`hvcost-cpu2.txt`，自测 `ws-selftest-125023-a/`（修复前）和 `ws-selftest-125707-all/`（修复后）。

## 3. 修复前：1、2、4、6、8 个 CPU 的开机（main `8b2410f`）

| | 1 个 CPU | 1 个 CPU | 2 个 CPU | 4 个 CPU |
|---|---|---|---|---|
| run | `20261209-123432` | `20261209-124224` | `20261209-125053` | `20261209-122627` |
| WindowServer | 14.14 | 13.86 | 8.70 | 7.54 |
| loginwindow | 12.89 | 12.61 | 9.62 | 8.05 |
| 自动登录完成 | 39.12 | 41.98 | 26.21 | 21.18 |
| Dock | 42.78 | 46.34 | 30.76 | 21.76 |
| 桌面可用（`LoginComplete`） | 59.09 | 63.49 | 40.38 | 28.85 |
| FinderEtcLaunched → ContinueAfterDesktopReady | 5.01 | 5.02 | 5.02 | 5.02 |
| CPU 忙，g 0–30 / 30–60 / 60–90 | 100 / 100 / 100% | 100 / 100 / 100% | 96 / 100 / 100% | 87 / 100 / 57% |

（g 时刻，秒。）第二次 2、4 个 CPU 的开机和 6、8 个 CPU 各两次已经跑完或在跑，尚未读取：目录 `n2-*`、`n4-*`、`n6-*`、`n8-*`，汇总由排队任务写到 `table-before.txt`。

host call 的往返（开机后前 60 s，XNU 一侧计时；“其余”即 world switch）：

| run | 种类 | 次数 | 往返，平均 / 中位（ns） | loader 处理，平均 / 中位（ns） | 其余，平均（ns） |
|---|---|---|---|---|---|
| `20261209-122627`（4 个 CPU） | 转发的中断 | 673,328 | 32,740 / 18,756 | 8,421 / 1,172 | 24,319 |
| | 定时器编程 | 487,876 | 28,227 / 18,756 | 5,404 / 732 | 22,824 |
| | IPI | 342,227 | 26,246 / 18,756 | 1,873 / 1,172 | 24,372 |
| `20261209-125053`（2 个 CPU） | 转发的中断 | 311,416 | 33,630 / 18,756 | 10,323 / 1,172 | 23,306 |
| | 定时器编程 | 316,076 | 27,014 / 18,756 | 4,967 / 732 | 22,047 |
| | IPI | 104,520 | 25,263 / 18,756 | 1,998 / 1,172 | 23,265 |

- 每个 CPU 每秒 6,000–7,400 次 world switch（`timeline.txt`）。按中位数 18.8 us 算是每个 CPU 的 11%–14%；按平均的“其余”22–24 us 算是 13%–18%。
- 1 个 CPU 时开机后 180 s 一直 100% 忙；CPU 从 1 加到 4，桌面可用从约 61 s 降到 29 s，不到线性。
- FinderEtcLaunched 到 ContinueAfterDesktopReady 在四次开机里都是 5.01–5.02 s，与 CPU 数无关：这一段是固定的等待，不是计算（第 9 节）。
- console 输出的 host call 前 60 s 有 1,529–1,668 次，平均 1.2–1.6 ms，合计约 2–2.7 s（客户入口带着 `-v debug=0x8 serial=3`）。

## 4. 已排除：托管 CPU 落在慢核上

假设：WSL2 的 20 个 vCPU 里有能效核，或者托管 CPU 1–4 两两是同一个核的两个线程。用一个纯计算的循环量（`cpubench-1.txt`，每轮毫秒数）：

| 跑法 | 每轮（ms） |
|---|---|
| 20 个 vCPU 逐个单独跑 | 360–366 |
| CPU 1–4 同时（托管 CPU 所在的四个） | 363–376 |
| CPU 2、4、6、8 同时（每个虚拟核一个） | 362–375 |
| CPU 1–8 同时 | 377–418 |
| 20 个同时 | 435–585 |

20 个 vCPU 单独跑一样快；4 个同时跑，挨着的和隔开的没有差别。位置不是原因。

## 5. 根因：往返路径上的指令大多会离开 guest

`tools/perf/hvcost.sh` 在这台机器（Hyper-V 下的 WSL2 内核 6.18）上量到的价目表（关中断，7 批各 300 次取最好；CPU 19 和 CPU 2 上的结果相同）。`cpuid` 一定会离开 guest，所以它的价格就是一次 VM exit 的价格：

| 指令 | 每次（ns） | |
|---|---|---|
| `cpuid` | 279 | 一次 VM exit |
| `rdmsr` / `wrmsr`：LSTAR、STAR、CSTAR、SYSCALL_MASK、SYSENTER_CS/ESP/EIP、TSC_AUX | 280–307 / 290–353 | **离开 guest** |
| `rdmsr`：IA32_PAT、EFER、IA32_APIC_BASE、DEBUGCTL、MTRR_DEF_TYPE、MISC_ENABLE、两个 PMU 控制 | 283–306 | **离开 guest** |
| `xsetbv`（写入原值） | 277 | **离开 guest** |
| 写 CR0：关 WP 再开（两次写） | 851 | **两次都离开 guest** |
| 写 CR4：关 UMIP 再开（两次写） | 859 | **两次都离开 guest** |
| `rdmsr` / `wrmsr`：FS_BASE、GS_BASE、KERNEL_GS_BASE | 19–20 / 39–41 | 不离开 |
| 写 CR3（会刷 TLB） | 49 | 不离开 |
| 写 CR0 原值；置 TS 再 `clts`（两次写） | 45；63 | 不离开 |
| 写 CR4 原值 | 34 | 不离开 |
| `lgdt`、`lidt`；`lgdt`+`ltr`+`lgdt` | 27；91 | 不离开 |
| `xsave64`、`xrstor64`（全部分量） | 26、28 | 不离开 |
| 读 CR0/CR3/CR4/CR8、`sgdt`、`sidt`、`str`、`xgetbv`、`rdpid`、读 DR7 | 1–6 | 不离开 |

修复前一次往返（`world_asm.S` 的 `bh_round_trip`、`to_linux`、`to_foreign`，`world.c` 的 `bh_world_dispatch`、`bh_world_capture_linux` 和安全网）里会离开 guest 的指令，按上表计价：

| 往返里的这一步 | 次数 | 合计（us） |
|---|---|---|
| 保存 XNU 的 syscall MSR 和 TSC_AUX（`rdmsr`） | 8 | 2.35 |
| 重新读 Linux 的同一组（`rdmsr`，尽管它们在 CPU 运行期间不变） | 8 | 2.35 |
| 两个方向各写一遍（`wrmsr`） | 16 | 5.17 |
| 状态安全网：进入前读 8 个 MSR，退出后再读 8 个 | 16 | 4.67 |
| `xsetbv`，两个方向各一次（两边的 XCR0 相同，都是 7） | 2 | 0.55 |
| 重载 TR 前清 TSS 描述符的 busy 位：关、开 CR0.WP，两个方向各一对 | 4 | 1.70 |
| 进 XNU 前清 CR4.UMIP，出来再置回 | 2 | 0.86 |
| **合计** | **56** | **17.65** |

修复后剩下的全部指令（CR3、描述符表、选择子、FS/GS 基址、XSAVE、C 代码）一共 1.35 us（第 7 节）。17.65 + 1.35 = 19.0 us，与修复前量到的 20.1 us（自测）和 18.8–23.4 us 这一桶（真实开机的中位数）相符：往返的时间就是这 56 次 VM exit。

为什么这些指令原来在路径上：两个内核各有自己的 syscall 入口（XNU 在 `cpu_syscall_init` 里写 SYSENTER_CS/EIP/ESP、LSTAR、STAR、FMASK，`mp_desc.c:536-556`），TSC_AUX 在 XNU 一侧是主机的标记加 CPU 序号（host call 的跳板和 hosted 补丁 0001 都用 `rdpid` 读它），所以每次切换都把它们整组换掉。在真机上这是几十个周期的事；在 hypervisor 下每条 0.3 us。T15 靠 `statecheck_every=64` 量出安全网占 5.5 us，但把其余的归给了“44 次 MSR 访问、两次 CR3、XSAVE”，没有分开量；实际上 CR3 和 XSAVE 一共不到 0.2 us。

## 6. 修复：往返路径上不执行会离开 guest 的指令（`f31fd9c`）

规则写在 `host/arch/x86_64/world_asm.S` 开头（“What a round trip may execute”）。五处改动：

1. **syscall MSR 和 TSC_AUX 惰性切换**（`world.c`，“The lazy MSRs”）。Linux 只在用户态需要自己的这一组：syscall 入口只从用户态进入，TSC_AUX 只有 vDSO 在用户态读（内核里 Linux 用段界限取 CPU 号，正是因为 KVM 会把 guest 的 TSC_AUX 留在 CPU 上：内核源码 `calling.h` 的 `GET_PERCPU_BASE`）。所以托管 CPU 的线程因 host call 回到 Linux 时，XNU 的值留在 CPU 上不动；在这个 Linux CPU 上有任务要返回用户态之前，一个 user return notifier 把 Linux 的值写回去（KVM 对同一组 MSR 就是这么做的，`user-return-notifier.c`）；线程下次进 XNU 前再装上 XNU 的。这个 Linux CPU 上没有别的任务运行时，两边都不发生。Linux 的值在托管 CPU 启动时读一次；XNU 的值只在即将被覆盖时读。
2. **XCR0 只在两边不同时才写**：切换时用 `xgetbv`（3 ns，不离开 guest）读当前值比较。这台机器上两边都是 7（Linux 没有 PKU，XNU 的 AVX 掩码也是 7）。
3. **重载 TR 不再关 CR0.WP**。`ltr` 要求描述符不是 busy。回 Linux 时通过 Linux 的可写 GDT 别名直接清这一位（本来就可写）；回 XNU 时从主机保存的描述符副本（`tr_gdt`）装 TR，XNU 自己的只读 GDT 不动。只有副本放不下的选择子才走原来的路径。
4. **CR4.UMIP 惰性恢复**。macOS 在用户态读 IDT，所以 XNU 一侧 UMIP 必须清掉。现在只在它被置上时清一次；回 Linux 时如果 CR4 正好是“Linux 的值去掉 UMIP”，就不写（UMIP 只约束用户态），由第 1 项的 notifier 在返回用户态前置回。CR4 是别的值，说明 XNU 改了它，当场整个写回并报告。
5. **状态安全网按时间抽查**（`statecheck_us`，默认 1000 us；取代 `statecheck_every`）。读起来不花钱的 CR4、CR8、DR7 每次退出都比；MSR 每个 CPU 至多每毫秒读一次，CPU 结束运行时再读一次。Linux 运行后不再写的 MSR（PAT、EFER、APIC_BASE、MTRR_DEF_TYPE、MISC_ENABLE）与 CPU 启动时的值比较，所以 XNU 在任何时候做的改动都会在下一次检查时被发现并写回。Linux 自己会写的（DEBUGCTL、两个 PMU 控制）只在做检查的那次往返内比较。

   原来的 `statecheck_every=N` 的说明写的是“改动最迟在 N − 1 次退出后被发现”，这与代码不符：它在每次抽查的进入前重新取快照，没被抽到的那几次往返里发生的一次性改动会被当成基准，永远发现不了。新的做法没有这个漏洞。

**随之而来的约束**：一个托管 CPU 独占一个 Linux CPU，上面不能有别的东西也把自己的 MSR 留在内核态（另一个实例的托管 CPU、KVM guest 的线程）。两个实例本来就各用各的 CPU（`boot.sh` 检查）。主机自己也检查：每次装入 XNU 的值之前读 TSC_AUX，不是 Linux 的值就结束这个 CPU 的运行并写明原因，而不是带着混在一起的状态进 XNU。

## 7. 测试

先写测试，在旧代码上看它失败，再改代码（`scripts/run/selftest.sh`，不需要 XNU）：

- `selftest_trip_ns=N`：测试内核用 TSC 给每次 yield 的往返计时，最短的一次超过 N ns 就失败。旧代码：最短 20,086 ns，按 4,000 的上限**失败**（`ws-selftest-125023-a/job.log`）。新代码：1,347–1,403 ns，平均 1,459–1,539 ns（2 和 4 个 CPU，不带睡眠的各项）。
- `selftest_msr=1`：测试内核像 XNU 那样写自己的 IA32_CSTAR，每次 host call 之后读回它和 TSC_AUX，必须还是自己的。0 次不符。
- `BERINGIA_SELFTEST_USER=1`：自测期间在每个参与的 Linux CPU 上放一个用户进程（`tests/host/user_return_check.py`），每 2 ms 醒一次、做一次系统调用、用 vDSO 读 CPU 号（来自 TSC_AUX）。4 个和 8 个 CPU，每个 CPU 约 5,840 次唤醒，0 次读错；自测统计到的“返回用户态时写回 Linux 的 MSR”次数必须大于 0。
- 每次自测结束后，参与的每个 Linux CPU 的 syscall MSR、TSC_AUX、PAT 必须与开始前相同。
- 原有各项照常通过：`selftest_tamper`（默认 1 ms 抽查，10 s 里 4 个 CPU 发现并写回 36,149 次篡改；`statecheck_us=0` 时每次都发现，152,024 次）、`selftest_wedge`、`selftest_restart`、`selftest_boot_idt`、`selftest_nmi=4000`、`selftest_tr`。11 项全部通过，内核无告警（`ws-selftest-125707-all/job.log`）。

## 8. 修复后：同样的开机（尚未读取）

同样的开机（1、2、4、6、8 个 CPU 各两次，标签 `a<N>`），再加两次去掉 `-v debug=0x8 serial=3 startup_debug=1` 的 4 个 CPU 开机（标签 `q4`），合成一个队列任务排在基线之后。它写出的汇总在证据目录：`after-series.txt`（每次开机的返回码、内核告警数）、`table-before.txt`、`table-after.txt`（两张时间线表）、`hcstats-all.txt`（每次开机前 60 s 的往返统计）。

本节的数字待读取这四个文件后填写；在那之前，“修复让开机快了多少”**未核实**，只有第 7 节自测的往返时间是量过的。

## 9. 还剩什么

按预期收益排，均未做：

1. **固定的 5 s**：loginwindow 从 FinderEtcLaunched 到 ContinueAfterDesktopReady 恒为 5.0 s。要读 loginwindow 的逆向源码，找它在等什么（一个没有到来的通知加超时，是最可能的形态，未核实）。4 个 CPU 时这是“桌面可用”29 s 里的 5 s。
2. **跨 CPU 路径**：XNU 给一个正在运行的 CPU 发 IPI 要两次往返（发送方的 IPI 调用和目标方转发的 kick）；叫醒一个睡着的 CPU 还要加一次 Linux 唤醒。往返便宜之后，先重新量 loader 的处理时间（转发中断平均 8–10 us，中位只有 1.2 us，尾部很长）。
3. **调试启动参数的代价**：console 的 host call 每次 1.2–1.6 ms。`q4` 两次开机给出数字后，客户入口是否保留这些参数由用户决定。
4. **各阶段归因**：InitialStartup 到 WindowServerConnectionMade 约 6 s，launchd 到 WindowServer 约 3–5 s，内核到 BSD root 2.7–2.9 s。
5. T15 列的另两项仍然成立：不经主机的 IPI，半虚拟化的 ticket lock。
