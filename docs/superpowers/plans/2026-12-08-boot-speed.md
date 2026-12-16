<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 开机速度：测量、定位、根治 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 先测清楚从开机到桌面可用的时间花在哪里，再按证据从源头修，把客户入口的开机时间降下来。每一项改动都要有前后对比。

**Architecture:**
- 一个可重复的开机时间线工具。它从 run 已有的产物里取各阶段时刻：console、统一日志、viewer/gpud 帧、loader 的 CPU 统计。
- 先拿现有 run 做分析，再按受控变量做实验：CPU 数、调试参数、第二次开机。
- 时间大头逐个查到原因，查法是读 XNU 源码和 ghidra-dump，并写明 file:line。
- 修复优先放在构建期：golden 和镜像设置。不在每次 run 时打补丁。

**Tech Stack:** Python 3 标准库（分析工具和测试）、bash（run 作业）、C（必要时改 host/loader/kext）。

**Spec:** 用户 2026-12-08 原话：“现在开机速度依然缓慢，是 cpu 禁用问题吗？能做性能测试、阅读组件逆向源码进行修复/加速开机吗？”

控制者先查到的事实（2026-12-08，均可复核）：
- **CPU 没有被禁用。** 近期所有 run 的 `meta.txt` 都是 `ncpus=4`，来自 `local.env:22` 的 `BERINGIA_NCPUS:=4`；`scripts/run/boot.sh:57` 的默认值 1 被它覆盖。
- **内核阶段快。** run `20261208-012807`：
  - console 里 `Darwin Kernel Version` 在 27381.36 s，`BSD root` 在 27384.05 s；
  - 统一日志里 launchd 在 16:28:42.95Z，WindowServer 在 +3.0 s，loginwindow 在 +3.4 s。
- **慢在用户态。** run `20261207-213750` 的研究文档：
  - 约 27–50 s 黑屏；
  - 96.06 s 才出现桌面（`docs/research/2026-12-06-boot-black-screen.md:109`）。
- **旧数据：** 1、2、4 个 CPU 时，Dock 和 Finder 分别在 launchd 之后 99、65、36 s 启动（`docs/current-issues.md:355`，11-30 的 run，旧镜像）。6、8 个 CPU 时从没测过开机；Chrome 交互在 6、8 个 CPU 下反而变慢（`docs/current-issues.md:239-245`，推断是跨 CPU 唤醒要走 Linux 和 Hyper-V）。
- **用户 2026-12-08 补充**：“8 核开机速度不比 4 核快，这说明性能上有很大问题”。本计划把**多核扩展性和主机调用开销**作为首要假设。
- **已有测量**（`docs/current-issues.md:211-300`，T15/T17，2026-12-02，Chrome 交互集）：
  - **6、8 个 CPU 反而更慢**：滚动从 31 次/s 降到 11–16，Page Down 从 50 ms 升到 95–134 ms，而 hosted CPU 更闲（67–79% 对 98%）。
  - **一次 world switch 往返约 20 us**，是主机实际处理时间的 20–50 倍。忙时每个 CPU 每秒约 1 万次（定时器编程、IPI、转发中断），切换本身约占 CPU 的四分之一。推断的原因是每次往返约 60 次 MSR 访问加 DR7，在 Hyper-V 客户机里许多会陷入 hypervisor；其中状态安全网 `statecheck_every` 默认每次都查。
  - **跨 CPU 的代价**：
    - 一次 XNU IPI 发给运行中的 CPU，要两次往返；
    - 唤醒空闲 CPU 要经 Linux 调度和 Hyper-V；
    - ticket 锁在持有者出了 XNU 时仍在自旋。
  - 4、6、8 个 CPU 的**开机时间没有记录**，原 run（`20261202-034032`、`-035251`）还在。
- **线索（未核实为原因）：**
  - 默认 boot-args 带调试项 `-v debug=0x8 serial=3 startup_debug=1 keepsyms=1`。每个 display acceptance run 的 console 有 3.8 MB、4.4 万行，都要经主机调用输出。
  - 每个 run 都从全新的 golden 副本启动，所以每次开机可能都是“首次开机”：LaunchServices、图标缓存、Spotlight、trustd 等都要重建。`current-issues.md:236-237` 记录过 iconservicesagent 和 BackgroundShortcutRunner 在每次开机后忙 8–9 分钟。
  - 统一日志行数最多的是 trustd（25,638）、lsd（22,753）、corebrightnessd（22,599）、softwareupdated（11,091）。
- 另外，run `20261208-012807`（0x6d）里 WindowServer 崩了 17 次，0x6f 的 run 里一次没有。这一条交给根治计划 Task 9，不在本计划里。

## Global Constraints
- **测量先于修改**：每个修复都要有同配置的前后对比，至少各 2 次开机，用本计划 Task 1 的工具量。数字和 run id 写进研究文档。
- **原因要有源码依据**：涉及 macOS、XNU 或 kext 行为时，先读 ghidra-dump（先 `index.txt`，再 `.c`）或 XNU 源码 `/home/solar/w/xnu-recover`，写明 file:line。推断要标出来，不猜参数。
- **根治**：
  - 优先在构建期解决：golden 构建（`tools/disk/build-container.sh`）、镜像设置（`hosted-settings.py`、`gui-user.py`），或者 host、loader、kext 本身。
  - 不在每次 run 里打补丁。
  - 关掉一个 macOS 服务，必须先证明它在托管环境里没有作用，或者有替代；客户可见的功能不能少。
- **客户入口**：调试项（`-v`、`serial=3` 之类）在客户入口里是否保留，按测量结果另行决定，并写明代价：失去 console 日志会影响排错。
- **不引入新的测试内容到客户入口**：与 `2026-12-08-clean-desktop-entry` 计划一致。
- run 一律走 `r0/runq.sh`，`--slot whole`。每次实验在 `r0/experiments.tsv` 追加一行。
- 提交按文件名 `git add`，以 solar 身份，**不得有任何 Claude/Anthropic 协作行**。

## Review Focus
1. **时间基准**：
   - guest 的 `kern.boottime` 在启动途中被回拨过（黑屏研究：−2.03 s）；
   - 主机的 realtime 也被回拨过；
   - 所有阶段要统一到同一时钟，例如 guest 的单调时间，或 gpud 的记录。
2. **“桌面可用”的定义**：要可检测，例如 Dock 和 Finder 的窗口出现、首帧桌面、loginwindow 结束，并且同一定义用于所有对比。
3. **测量本身的开销**：dump、探针、ssh 会拖慢开机。基线要用不带探针的配置。

---

### Task 1：开机时间线工具和现有 run 的分析（不跑新 run）
**Files:** 新建 `tools/perf/boot-timeline.py`、`tests/tools/test_boot_timeline.py`；研究文档 `docs/research/2026-12-08-boot-speed.md`。
- [ ] 测试：用合成的 console 片段、统一日志 jsonl 片段和 `frames.tsv`，先看它失败。断言：
  - 各阶段时刻；
  - 时钟统一；
  - 缺项时报“缺”，不报 0。
- [ ] 实现。阶段包括：
  - 内核启动；
  - BSD root；
  - launchd；
  - WindowServer；
  - loginwindow；
  - 自动登录完成；
  - Dock、Finder；
  - 首个非黑帧；
  - 桌面可用。

  另外统计：每个进程在开机后 N 秒内的日志量；崩溃报告；如果 run 有 loader 的 CPU 统计，加上 hosted CPU 的忙闲。
- [ ] 跑现有 run：显示路径验收测试和 e2e 各几次，0x6f；含 `20261207-213750`、`20261208-021740`、`20261208-000931`。结果写进研究文档：
  - 各阶段耗时表；
  - 最大的几段；
  - 每一段是 CPU 忙，还是在等，以及依据。

  提交。

### Task 2：受控实验（跑 run）
- [ ] **扩展性**：1、2、4、6、8 个 CPU 各开机 2 次，打开 `beringia_hcstats=1` 和 `stats_timing=1`。
  - 记录：各阶段耗时；每 CPU 每秒各类主机调用数；往返时间；空闲占比；跨 CPU 唤醒次数。
  - 回答：开机时间随 CPU 数怎样变化，多出来的 CPU 时间去了哪里。
- [ ] 基线：干净配置，即没有探针的 desktop 配置。`desktop.sh` 合入前，用同样 boot-args 和镜像补丁的 `experiment.sh`。开机 3 次。
- [ ] 其余变量，每个 2 次，一次只变一个：
  - 去掉调试 boot-args，即 `-v debug=0x8 serial=3 startup_debug=1`；
  - 第二次开机：同一份 run 副本关机后再开，验证“每次都是首次开机”的假设。具体做法先读 `experiment.sh` 和容器的 COW 机制。
- [ ] 结果写进研究文档，提交。

### Task 3：时间大头的源码归因
- [ ] **world switch 的成本拆分**：
  - 读 `host/arch/x86_64/world.c`，以及 loader 的主机调用路径；
  - 逐项测出每次往返里哪些 MSR 或寄存器访问陷入 Hyper-V，以及各自的代价。可以在自测里逐项计时，或者对照 WSL 内核 `/home/solar/w/src/wsl-kernel` 的 Hyper-V 代码判断哪些 MSR 被截获；
  - 给出能省掉的部分：不变的 MSR 不重写、惰性保存恢复、安全网改成抽样等。每一项写明正确性依据。
- [ ] **跨 CPU 路径**：
  - 读 XNU 的 IPI、TLB shootdown、空闲和唤醒路径，以及 host 的 `bh_kick`、`bh_idle`，写明 file:line；
  - 给出减少往返的方案，例如：IPI 不经两次往返；唤醒不经 Linux 调度；半虚拟化 ticket 锁先测自旋时间。
- [ ] 对 Task 1、2 找出的前几段，逐个读组件源码，回答它在做什么、为什么在这里慢、在真 Mac 上为什么不慢。组件包括 XNU、loginwindow、lsd、trustd、corebrightnessd、softwareupdated、mds 等；读 ghidra-dump，写明 file:line。
- [ ] 每段给出根治方案，并估计收益：
  - 构建期预生成缓存；
  - 镜像设置；
  - host 或 kext 修复；
  - 参数默认值。
- [ ] 写进研究文档，提交。需要用户拍板的方案，例如关掉某个服务、改客户入口的调试项，列出来交控制者 ask。

### Task 4 及以后：逐项修复

进度（2026-12-12）：第一项已修并量过，见 `docs/research/2026-12-12-boot-record.md` 第 4–6 节和 5.1 节（系统卷上多出的 `libSystem.B.dylib`；构建期检查 `tools/disk/cache-shadows.py`，测试 `tests/tools/test_cache_shadows.py`、`tests/tools/test_build_container.py`；黄金镜像预热到不动点，`tools/disk/warm-converged.py`，测试 `tests/tools/test_warm_converged.py`）。其余各项按记录第 8 节的顺序，都还没有修。

- [ ] Task 3 的每个方案各成一个 Task：先写测试（构建期检查或单元测试），再实现。
- [ ] 用 Task 2 的同一方法做前后对比。研究文档记数字。
- [ ] `docs/current-issues.md` 相应行更新或关闭。

### Task 5：八个托管 CPU 不比四个快——卡点排查与调优（用户 2026-12-12）

用户原话：“请直接使用8核心，8核心不能提升性能说明有卡点和瓶颈，把卡点和瓶颈排查以及性能调优排上任务”。
默认核数已改为 8（`10e7ef0`，`scripts/lib/env.sh`、`tools/beringia/config.py`）。这是用户的决定，不是量出来的收益。

**已有证据（都来自现成的记录，没有为此新开机）：**

1. 同一天、同一个黄金镜像、都是 WSL 刚重启后：8 核三次开机桌面可用 21.34、21.44、19.33 s，显示路径验收测试平均 38.8 和 39.7 帧每秒
   （run `20261212-141500`、`20261212-141840`、`20261212-142151`、`20261212-142501`）；4 核 18.58、17.17、20.97 s，39.6 和 40.1 帧每秒
   （run `20261212-143242`、`20261212-143705`、`20261212-144017`、`20261212-144330`）。两组的 Linux 内核不同（前一组是当时的自编内核，
   后一组是微软原版，配置只差 CMA），所以这还不是严格的对照。
2. 加载器统计的各核空闲占比（`tools/perf/boot-record.sh` 的 summary，5 s 一个窗口）：8 核的 run `20261212-141500` 在登录前的四个窗口里
   各核有 23% 到 70% 空闲，登录后连续两个窗口八个核全部只有 0% 到 1% 空闲；4 核的 run `20261212-143242` 头三个窗口基本满载，之后
   各核 46% 到 95% 空闲。也就是同样的开机，8 核在登录前用不满、时间却没有缩短，登录后反而多出一段全核满载。两侧时钟还没有对齐，
   按阶段的 CPU·秒没有算。
3. 8 核满载的那两个窗口里，主机调用的处理时间加起来约占这些核的 7%（5 s 内 timer 85,057 次、均值 8.7 µs，ipi 86,228 次、2.8 µs，
   irq 139,308 次、11.8 µs；同一 run 的 `loader-stats.txt`）：大头不在主机调用的处理上，在 macOS 内部。在哪些函数里，未核实。
4. 内核启动之前的准备要 33 s（`phases.log` 的 `modules done 32.9` 到 `33.4`，run `20261212-150620`、`20261212-143242`）：
   `scripts/run/desktop.sh:102` 每次开机都经 linux-apfs-rw 把 CPU Metal bundle 和通道守护进程写进这次运行的快照
   （`scripts/run/experiment.sh:81-99`），期间 Linux 页缓存涨到 6 到 10 GiB。黄金镜像预热时已经装过同一棵树的 bundle
   （`tools/disk/warm-golden.sh:83-94`）。各步各占多少秒，未核实。
5. 帧率在 4 核和 8 核下一样，显示路径的卡点不在核数上，归[显示帧率计划](2026-12-09-display-frame-rate.md)。

**步骤：**

- [ ] 5.0 一个核启动失败会让整次开机失败（run `20261212-154017`：`cpu 5` 的线程被唤醒 10.07 s 后才在 Linux CPU 6 上运行，
      正好是 XNU 等待的 10 s；XNU 在所有已运行的核都关着中断的 rendezvous 里等新核，`osfmk/i386/mp.c:467`、`:350-377`）。
      先在监视里补证据（新核的线程被唤醒后迟迟不运行时，记下它的 Linux CPU 在哪里），再用自测确定性复现这个环，然后根治；
      核越多，启动的次数越多，撞上的机会越大。证据与未核实的部分见 `docs/current-issues.md`。
- [x] 5.1 内核跟踪对比：`boot-record.sh ktrace` 在 8 核和 4 核下各一次，再加 4 核的 light 一次（和启动器探针合在一个任务里，
      队列里的任务名是 `probe-launchpad-ktrace-4v8`，2026-12-12 15:27 提交）。看 `ktsum.py` 的逐秒占用和 `spinsum.py` 的内核函数占比：
      8 核多出来的 CPU·秒落在哪些函数上（自旋等锁、等 TLB shootdown 的应答、空闲路径、缺页）。

      **结果（2026-12-12；8 核 run `20261212-160146`，4 核 run `20261212-160607`，4 核 light run `20261212-161026`）：**
      - 两次做的总工作一样：8 核 84.2 CPU·s、4 核 83.5 CPU·s（`ktsum.py` 的 “CPU time by process name”）。8 核没有多出 CPU·秒，
        问题不在 5.1 原先设想的自旋或 TLB 应答上。
      - 卡点是一段与核数无关的串行等待：WindowServer 起来到自动登录，8 核 10.83 s（CPU 忙 42.9%）、4 核 10.79 s（忙 76.7%）。
        按线程看谁唤醒谁（调度器的 `MACH_MAKE_RUNNABLE` 事件，唤醒者是记录所属的线程；读法是一段临时脚本，进仓库见 5.3）：
        loginwindow 的主线程在第 6.8 s 起有一段 4916 ms（4 核 4850 ms）不在 CPU 上，唤醒它的是 WindowServer；WindowServer 的主线程
        同一段时间里在等别的守护进程：audiomxd 1214 ms（4 核 350 ms）、opendirectoryd 517 ms、powerd 311 ms、mds 260 ms、
        一个 DriverKit 通道（`com.apple.DriverKit-IOUserDockCh`）415 ms、contextstored 647 ms（4 核）。它们各自在等什么，未核实。
      - 每个初始化 Metal 的进程都在启动时花约 0.5 s CPU 装载本地的 lavapipe：`XnuCpuMetalPlugin.mm:4458`
        `xcmLoadDirectDriver` → `dlopen(libvulkan_lvp.dylib, RTLD_NOW)`（79 MB），几乎全在 dyld 逐个解析符号
        （spindump 里 `dyld4::Loader::resolveSymbol`、`trieWalk`）。8 核那次 7 个进程共 3.4 s，4 核那次 10 个进程共 5.7 s，
        包括关键路径上的 WindowServer（528 ms）和 loginwindow（363 ms）。客户路径用的是远程 Metal 设备（渲染在 Linux 的
        beringia-gpud 里），这些进程在启动时是否用得到本地 lavapipe，未核实。
      - 内核自身时间里 26% 落在 `ml_set_interrupts_enabled`（8 核 spindump），多半是开中断那一刻才计入的样本，未核实。
- [ ] 5.2 把加载器统计和 macOS 的时钟对齐，按“登录前、登录到桌面可用、之后 30 s”算各自的 CPU·秒；`boot-record.sh` 的 summary 加这一栏，带单元测试。
- [ ] 5.3 对 5.1 找到的每个占用大户读 XNU 和宿主模块的源码定根因（写明 file:line），每项先写测试再修，各自前后对比。
- [x] 5.4 开机前的准备（用户 2026-12-13：优先砍掉）。分步计时（`prep_mark`，`scripts/lib/env.sh`；每次开机的 `prep.log`
      与 `prep-times.txt` 在 run 目录里，`tools/perf/prep-times.py`）：客户入口两次开机准备共 32.2、31.2 s，其中预检
      `tests/gates/preflight.py` 28.9、28.7 s；快照 0.9–1.5 s，往快照里写 bundle 和守护进程 0.6–1.0 s，其余合计不到 1 s。
      预检的 29 s 全是把 40 GiB 的黄金镜像整个读一遍算 sha256。改为每个镜像只算一次（`tools/build/golden_digest.py`：
      哈希存在镜像旁的 `IMAGE.sha256`，连同设备、inode、大小、修改和变更时间；这些不变就用存下的值；`warm-golden.sh`
      封存时就算好）：单独测 30.7 s → 0.02 s。往快照里写文件只占 1 s，原先设想的“镜像已带同样内容就不打补丁”不值得做。
      前后对比（客户入口 `desktop.sh`，8 核，从运行到桌面可用）：46.4、49.3、51.7 s（run `20261213-000911`、
      `20261213-005444`、`20261213-010703`）→ 17.8、17.4 s（run `20261213-020905`、`20261213-021034`，`3509b73`）；准备 32.2、31.2 s
      → 2.7、3.4 s，预检 0.25、0.21 s。
- [ ] 5.5 Windows 一侧：`memory=16GB` 时 `vmmemWSL` 的私有内存量到 22 GiB，超出的部分是什么（2026-12-12 15:25 的一次测量，未核实来源）。
- [x] 5.7 关键路径上的等待。

      **结果（2026-12-13）：** 关键路径上的长等待都归到同一处——WindowServer 的主线程在等 Linux 侧的 `beringia-gpud`。
      - 开机后 12 s 的整机 spindump（带阻塞线程；run `20261213-010703`，8 核，`hosted/0072` 之后才安全）：WindowServer 主线程
        81 个采样（0.81 s）在 `-[XnuCpuMetalDevice initWithAcceleratorPort:]` → `xr_xm2v_device_open_direct` 等 gpud 开设备，
        228 个采样（2.28 s）在 CoreDisplay 的 `-[XcmCommandBuffer waitUntilCompleted]` 等 gpud 完成命令缓冲。
      - authorizationhost 有 138 个采样（1.38 s）`blocked by turnstile waiting for WindowServer [189]`：认证里 `HomeDirMechanism`
        那 2 s（统一日志 `13.356 → 15.435`，run `20261212-201358`）也是在等 WindowServer。loginwindow 等 WindowServer 的 4.3 s
        （`ktwait.py`）基本就是前两项之和。
      - gpud 的统计（`XM2V_STATS`，WindowServer 的服务进程），三次开机：`device_open` 901、996、971 ms；最长的一次
        `render_encoder_end` 2018、1949、1755 ms（run `20261213-000911`、`20261213-005444`、`20261213-010703`）。
      - gdb 每 0.1 s 采一次这个服务进程（run `20261213-011722`）：80 个采样里 62 个在 NVIDIA 的 D3D12 驱动 `libnvwgf2umx.so`，
        46 个在它的着色器编译器 `libnvidia-gpucomp.so`。每个进程、每次开机，同样的管线都由驱动现编。
      - 把编译结果留到磁盘不可行：WSL 的 NVIDIA 驱动报告支持 SINGLE_PSO、LIBRARY 和驱动自管缓存（`0x13`），但不写任何缓存文件
        （`~/.nv/ComputeCache` 空，strace 下它不打开任何缓存文件），`ID3D12PipelineState::GetCachedBlob` 和管线库的
        `StorePipeline/Serialize` 都让它 double free 崩溃（dzn 补丁两版，未合入，留在 `r0/scratchpad/sdd/2026-12-08-boot-speed/pso/`）。
      - 用户 2026-12-13 选了“gpud 预热”：先 5.9，再 5.10。原先列的 audiomxd、opendirectoryd 等守护进程的等待是 WindowServer
        在 GPU 等待前后的小段，次要。
- [x] 5.8 远程设备可用时插件不装载本地 lavapipe（`9559c2b`；xnulinux 补丁 `0009` 让开关库告诉插件走哪条路）：
      run `20261212-201358` 里 `xcmLoadDirectDriver` 落在 0 个进程（原来 7 个进程共 3.4 s），整次开机的 CPU 忙时 80.0 s（原 84.2）；
      关键路径没变（WindowServer → 登录 10.41 s，原 10.83）。e2e 25/25（run `20261212-200137`）。
- [x] 5.9 gpud 的预热进程：监督进程总留一个提前 fork、已经开好设备的服务进程，新 ring 来了直接交给它（ring 号、大小和服务进程要的
      描述符经 `SCM_RIGHTS` 交过去），再 fork 下一个；预热进程在拿到 ring 之前死了，按原样每 ring 一 fork，连死三次就关掉。
      `BERINGIA_GPUD_WARM=0` 关闭。预期：每个 Metal 进程的第一次应答早约 0.9 s，WindowServer 的关键路径少约 0.9 s。

      **结果（2026-12-13，`90f9731`）：** e2e 26/26（run `20261213-014521`）。8 核内核跟踪开机（run `20261213-015815`，
      对比 `20261212-201358`）：macOS 内桌面可用 18.75 → 16.73 s，WindowServer → 登录 10.41 → 9.21 s，loginwindow 等
      WindowServer 4.28 → 3.12 s；WindowServer 主线程开设备那段等待消失。剩下的：一段 1.16 s 在等 audiomxd（5.7 时就已列出，
      不是声音上线后新出现的），1.91 s 等 gpud 编译管线（5.10）。
- [x] 5.10 预热管线：记下 WindowServer 上次开机用到的管线描述（Metal 库与管线描述符，不是编译结果），预热进程在 WindowServer
      连上之前（gpud 启动到它连上约 9 s）按记录建好；建成的状态在进程内复用。预期去掉关键路径上 1.75–2.0 s 的编译。

      实测（2026-12-13，不开 macOS，`r0/scratchpad/sdd/2026-12-08-boot-speed/inproc/`）：dzn 加 NVIDIA 驱动下，同一进程里
      第一次建某个计算管线 10.5–14.1 ms，此后只要第一个还活着，再建同样的（同设备或新设备）0.5–1.3 ms；先销毁再建，每次
      9.3–13.9 ms。所以做法放在 dzn 这一层：每个新建的 D3D12 管线状态的描述（流、着色器、根签名的序列化形式）写进一份日志，
      预热进程的设备按日志在自己的线程上重建并一直持有。

      **结果（2026-12-13，`22c5648`）：** Mesa 补丁 `0002` 加 gpud 只给第一个预热进程（WindowServer 的）开日志和预热。
      test-loopback dzn 全过。同一内核、同一镜像连开（`close-job`，run `20261213-022356` 起）：第一次开机只记日志，
      之后每次开机前预热 80–132 个管线状态（2.5–2.9 s，在 WindowServer 连上之前做完），日志 1.7 MB 后不再长。
      8 核从 `desktop.sh` 到桌面可用 17.8 s（只记日志）→ 15.0、14.9 s（run `20261213-022506`、`20261213-023006`）。
      8 核内核跟踪（run `20261213-023113`，对比 `20261213-015815`）：macOS 内桌面可用 16.73 → 14.55 s，WindowServer → 登录
      9.21 → 7.36 s；WindowServer 主线程那段 1.9 s 的编译等待消失。剩下最长的是 WindowServer 等 audiomxd 1.59 s
      （audiomxd 主线程自己在 7.86 s 处离开 CPU 4.24 s，由自己唤醒），原因未查；我们的声音插件里没有任何等待。
- [x] 5.6 8 核对 4 核（同一 Microsoft 内核、同一镜像和树，`close-job`）：8 核到桌面可用 15.0、14.9 s，4 核 17.1、18.0 s
      （run `20261213-022506`、`20261213-023006`；`20261213-022622`、`20261213-022732`）。8 核现在比 4 核快约 2.6 s。
      `docs/current-issues.md` 的那一行移到已修复。

收尾（用户 2026-12-13：“合并收尾，再转窗口”）：5.0（一个 CPU 没在 10 s 内起来，约 1/16）、5.2/5.3（登录后 CPU 全忙）、
5.5（Windows 侧内存）挂起，证据和未知项在 `docs/current-issues.md` 各自的行里；WindowServer 等 audiomxd 的 1.59 s
记在 5.10 的结果里，未查。本计划暂停，转去独立窗口计划。

为了少开机，凡是要开机验证的改动合进同一组带记录的开机（用户 2026-12-12）。
