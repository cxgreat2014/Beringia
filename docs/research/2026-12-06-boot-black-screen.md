<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 启动黑屏（guest 16–50 s）：呈现了什么，进度程序的窗口在不在

2026-12-08。计划 `docs/superpowers/plans/2026-12-06-boot-black-screen.md` 的 Task 4：拿 Task 3 收集的证据，按计划里事先写好的判读表下结论。

- 证据来自一次 70 s 的 P1 boot：run 20261207-213750。门控 p1-gpu，提交 `1a7b711`，`git_dirty=0`，golden 为 `system.container.img`（据该 run 的 `meta.txt`）。
- g 指 guest 开机以来的 `mach_absolute_time`，单位秒。它就是 kext 写进 PRESENT 的 `guest_ns`（`kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:743`），两次 run 之间可以直接比较。
- 标“推断”的是推断。没有原始行支撑的写“未核实”。落在判读表之外，或者缺列的，写“未判定”。

## 1. 结论

判读表在计划 Task 4 Step 1。这里按本次 run 的覆盖情况，逐段对照：

| 时间段（g，s） | gpud 的 present 图 | viewer | 窗口列表 | 判读 |
|---|---|---|---|---|
| 16.0–22.08 | 没有 PRESENT。第一个 PRESENT 是 `seq=1`，在 22.083 | 浅灰启动屏，不黑。这些画面不可能来自 gpud 的 PRESENT；推断来自 viewer 的另一个来源 `/dev/beringia-fb`（`tools/viewer/viewer.c:316-447`），日志里没有记切换时刻 | 15–21.3 没有快照；约 21.3 起有快照 1 | **未判定**。判读表里没有“没有 present、viewer 有内容”这一行；第 4 行要求 viewer 全黑 |
| 22.08–≤27.19 | 有内容。22.08–26.51 是浅灰启动屏，3 张 dump，其中 ≤22.95–26.51 之间可能漏了一个画面状态，由 viewer 补上。26.90 是深色进度画面：黑底，白色苹果加进度条 | 同左：浅灰屏到 26.51，26.91 是同一张深色进度画面 | 21.3–25.3 有两次快照，都有 `Installer Progress` 的窗口；25.3 以后没有 | **第 5 行（没有复现）**，只限这一段：144859 在这段时间已经黑屏，本次不黑。144859 的黑屏时间取自依据 1 的 16.1–50.1 s，那组时间可能偏几秒，不影响这一段 |
| 27.19–约 43.3 | 全黑。27.19–29.80 的 dump 除 29.46 那张有光标以外 mean 都是 0.0，其中逐像素数过的 27.188 是全零；34.29 起只剩光标。29.80 起 dump 完整；之前不完整，由 viewer 的采样补上（这是本文的读法，补充说明里没有列这一段） | 全黑（27.30 起） | 25.3–43.3 没有快照 | **未判定**，缺窗口列表。前两列已经排除了第 3、4、5 行，剩下第 1、2 行，两行只差窗口列表这一列 |
| 约 43.3–50 | 全黑。PRESENT `seq=40`（42.66）是黑帧，42.66 到 53.17 之间没有 PRESENT，这一段 dump 完整 | 全黑 | Aqua 快照在 43.3 和 48.3，里面没有 `Installer Progress` 的窗口 | **未判定**。第 1 行要求窗口在；第 2 行要求“进程还活着”。进程在 g 36.3–38.2 还在，在 g 47.0–49.3 的 ps 里已经没有了，两次快照时它是否活着都定不下来（第 6 节）。另外，Aqua 会话的窗口列表能不能看到别的会话的窗口，未核实 |

前两列能直接回答计划的第一个问题：
- 27.19–54.71 s 之间 dump 下来的 PRESENT 图都是黑的，最多有一个光标。
- 只有 29.80–53.17 s 这一段 dump 是完整的。27.19–29.80 和 53.17–54.71 都有没 dump 的 PRESENT（例如 `seq=21`，27.517），这两段靠 viewer 的画面补，而 viewer 每秒只有 1–2 帧。
- viewer 能和 dump 配对的帧（29.80、34.29）比 dump 晚 1–9 ms，画面相同。
- 所以判读表第 3 行不成立：黑屏出在 guest 提交的内容上，不在 gpud 到 viewer 的传输上。29.80–53.17 s 这一结论有完整证据；另外两段靠的是 dump 下来的帧加上 viewer 的采样。

是第 1 行（合成或图层顺序）还是第 2 行（进度程序的窗口没有重建），未判定，缺的证据见第 9 节。

第 5 行只说明 22.08 到 ≤27.19 这一段不黑。本次 run 里黑屏同样出现了，只是比 144859 晚，见第 7 节。

`boot_ui_check` 在 g 26.912 判出的“第一帧空白”（Task 3，已确认），画面其实是深色进度画面，不是全黑（第 3 节）。
- 原因是 `classify` 先判 `mean < BLANK_MEAN`（8.0），然后才看进度条的 fill（`tests/gpu/boot_ui_check.py:99-105`，在 `4a707d7`；`1a7b711` 是 `:107-113`）。
- FAIL 的判定不变：viewer 上真正的全黑从下一帧 27.30 开始，即 T+24.06，仍在 30.0 s 的 boot 窗口里（`boot_ui_check-viewer.txt:7`）。

## 2. 证据与覆盖

**证据目录**：`/home/solar/beringia-work/evidence/black-20261207-213750/`。不进 git，下面的相对路径都相对它。
- 文件名是本 Task 时的 BMP 原样。截图去重计划会在本 Task 之后迁移这个目录，以后的格式可能是 PNG 加 `frames.tsv`。
- 迁移以后按 guest 时间对应，gpud 的图按文件名里的 g、sid、seed 对应。

| 来源 | 文件 |
|---|---|
| gpud 整帧 dump | `gpud/present-g<毫秒>-sid<N>-seed<十六进制>-1280x800.bmp`：共 25 张，10–60 s 之间有 21 张 |
| gpud 日志（FRAME、image、present-dump 行） | `p1/gpud.log` |
| viewer 帧 | `viewer/cap-<主机毫秒>.bmp`：373 张 |
| LoginWindow 会话的窗口列表 agent | `org.beringia.windowlist-lw.log` |
| Aqua 会话的窗口列表 agent | `org.beringia.windowlist.log` |
| 完整 ps | `p1/ps-full-<ts>.log`（4 份）、`ps-full-final.log` |
| 对齐与覆盖 | `timeline.tsv`、`timeline-detail.tsv`、`bridge.tsv`、`coverage.txt` |

**覆盖**。用的是 Task 3 审查修正后的结论，本 Task 不重新推导。

- **gpud**：
  - 10–60 s 之间，gpud 处理了 75 次 PRESENT（`seq=1` 在 22.083，`seq=75` 在 57.819），dump 下来 21 次。限速是每 250 ms 一张（`gpu/remote/present_dump.c:213`，在 `1a7b711`）。
  - 只有 29.80–53.17 s 这一段 dump 是完整的：`seq` 38–41 连续，每次都有 dump。
  - ≤22.95–26.51 s 和 ≤55.49–57.82 s 可能各漏了一个画面状态，这两段由 viewer 覆盖。
  - `seq=21`（27.517）有 FRAME 行，没有 dump。
  - **gpud 的 dump 不是每一帧。**
- **viewer**：commit 373 次，文件 373 个（`p1/viewer.log`），按 guest 时间完整。每一帧都带 FPS 框，mean 因此高出约 0.23。
- **窗口列表**：
  - 能读的只有约 21.3–25.3 s，即 LoginWindow 的两次快照。
  - 约 15–21.3 s 和约 25.3–40 s 是未判定。
    - 前一段没有快照，是因为第一次快照在 21.3 或 23.3 s；为什么没有更早的快照，未核实。
    - 后一段没有快照，是因为自动登录时 LoginWindow 的 agent 被卸载了。
  - 第一个 Aqua 快照在 43.3 s，之后是 48.3 s 和 99.3 s。
- **时间**：
  - viewer 帧经 gpud 的记录换算成 g（`bridge.tsv`）。用的是 dump 文件的 mtime，以及 FRAME 行的 `recv_ns` 对 `guest_ns`。
  - viewer 每次 commit 都比 gpud 收到同一变化的 PRESENT 晚 1–9 ms。
  - guest 的 `kern.boottime` 在启动途中被回拨了 −2.03 s：`p1/window-diag-1796647113.log:3` 是 `{ sec = 1796647110, usec = 793726 }`，`p1/window-diag-1796647143.log:3` 是 `{ sec = 1796647108, usec = 761110 }`。所以没有用计划里那个以 `kern.boottime` 为基准的公式。
  - 窗口快照的时间取自 guest 的日历。LoginWindow 的两次快照不知道在回拨之前还是之后，所以各有两个候选：21.3 或 23.3 s，23.3 或 25.3 s；另外整秒分辨率带来 ±0.5 s。Aqua 快照都在回拨之后。
  - 29.80–53.17 s 之间桥接点稀疏，viewer 在这一段的 g 误差约 ±0.5 s。

## 3. `timeline.tsv` 摘要

`coverage.txt` 里按来源列的类别分段，原样照录：

```
  gpud: 25 entries
       22.08 -    26.51  boot                               n=3
       26.90 -    69.32  blank                              n=22
  viewer: 373 entries
        0.68 -     2.70  blank                              n=4
        3.24 -    13.74  boot                               n=22
       14.12 -    14.12  other                              n=1
       14.49 -    26.51  boot                               n=14
       26.91 -    95.62  blank                              n=84
       96.06 -   212.41  desktop                            n=248
  lw: 2 entries
       22.28 -    24.28  ip-on                              n=2
  aqua: 3 entries
       43.29 -    99.29  no-ip                              n=3
```

（每行后面的 first/last 文件名这里省掉了。）

`blank` 这一类把纯黑和深灰都算进去了。为了分清，本 Task 对几张 gpud dump 做了逐像素统计（脚本在本 Task 的工作区，不进 git）：

| g（s） | 画面 | 实测 |
|---|---|---|
| 22.08、22.70、26.51 | 浅灰启动屏，中间是灰色苹果，下方是进度条 | mean 190.6（`timeline-detail.tsv`） |
| 26.90 | 深色进度画面：黑底，白色苹果加进度条，布局和浅灰屏一样 | 非黑像素 6018 个，都在 (523,353)–(756,720) 之内，其中纯白 4238 个。`classify` 先看 mean < 8 再看进度条，所以它算作 `blank`（fill 525） |
| 27.19–29.80（29.46 除外） | 全黑 | 27.188 这张 0 个非黑像素；其余几张在 `classify` 的采样网格（横竖都每 3 个像素取 1 个，`SAMPLE_STEP = 3`）上 mean 都是 0.0 |
| 29.46、34.29、42.66、53.17–54.71 | 黑底加左上角的箭头光标 | 34.293、42.659、53.170 这三张都只有 84 个非黑像素，在 (9,8)–(19,25) 之内。另外 4 张的 mean、content 和它们完全相同（推断：也只有光标） |
| 54.97–69.32 | 整屏 (45,45,50) 深灰，左上角是彩色的等待光标 | 54.974 这张 1 024 000 个像素里有 1 023 594 个是 (45,45,50) |

viewer 在同一时段与 gpud 一致：
- 26.91 s 是第一张 `blank`，fill 525，画面和 gpud 26.90 的那张一样，是深色进度画面。
- 27.30–54.69 s 是黑底加 FPS 框（mean 0.23–0.26）。
- 55.47 s 起是 mean 约 45 的深灰。
- 96.06 s 出现桌面：Finder 菜单栏和 redwindow。

有一处例外：viewer 在 55.07 s 有一帧 mean 0.23，而它前后的两张 gpud dump mean 都是 45。原因可能是 250 ms 限速内一个没有 dump 的黑帧，也可能是 viewer 的延迟（审查 M4）。所以 54.7–55.5 s 之间的切换，时间不细于这个精度。

## 4. 代表图

路径相对证据目录，图不进 git。

| 时间段 | gpud | viewer |
|---|---|---|
| 10 s 左右（参照） | — | `viewer/cap-1796647118332.bmp`（g 10.09）：深灰底，只有进度条 |
| 16.0–22.08 | 没有 PRESENT | `viewer/cap-1796647129798.bmp`（g 21.56）：浅灰，灰色苹果加进度条 |
| 22.08–26.51 | `gpud/present-g00022083-sid2-seed00000002-1280x800.bmp`、`gpud/present-g00026506-sid2-seed00000004-1280x800.bmp` | `viewer/cap-1796647134760.bmp`（g 26.51） |
| 26.90（切换） | `gpud/present-g00026903-sid3-seed00000006-1280x800.bmp` | `viewer/cap-1796647135158.bmp`（g 26.91） |
| 27.19–约 43.3 | `gpud/present-g00027188-sid2-seed00000007-1280x800.bmp`（全零）、`gpud/present-g00034293-sid2-seed00000017-1280x800.bmp`（只有光标） | `viewer/cap-1796647142931.bmp`（g 34.30） |
| 约 43.3–50 | `gpud/present-g00042659-sid3-seed00000015-1280x800.bmp`，在屏上一直留到 53.17 | `viewer/cap-1796647157581.bmp`（g 48.57） |
| 50 s 以后（表外） | `gpud/present-g00054974-sid2-seed00000022-1280x800.bmp` | `viewer/cap-1796647204993.bmp`（g 96.06，桌面） |

## 5. 窗口快照原文

LoginWindow 快照 1，`org.beringia.windowlist-lw.log:2-10`，g 为 21.3 或 23.3：

```
== windowlist 1796647129 pid=171
== displays (1 active)
  display 0x13800040 online=1 asleep=0 active=1 builtin=0 1280x800@0,0
  main display 0x13800040 online=1
== windows (4)
  win 5 owner=99(Installer Progress) layer=0 alpha=1.00 onscreen=0 bounds=0x0@0,0
  win 4 owner=138(Window Server) layer=2147483630 alpha=1.00 onscreen=0 bounds=28x40@5,5
  win 3 owner=99(Installer Progress) layer=994 alpha=1.00 onscreen=1 bounds=1280x800@0,0
  win 2 owner=138(Window Server) layer=-2147483626 alpha=1.00 onscreen=1 bounds=1280x800@0,0
```

LoginWindow 快照 2，`org.beringia.windowlist-lw.log:11-20`，g 为 23.3 或 25.3：

```
== windowlist 1796647131 pid=309
== displays (1 active)
  display 0x13800040 online=1 asleep=0 active=1 builtin=0 1280x800@0,0
  main display 0x13800040 online=1
== windows (5)
  win 6 owner=99(Installer Progress) layer=993 alpha=0.99 onscreen=1 bounds=30000x30000@-15000,-15000
  win 5 owner=99(Installer Progress) layer=996 alpha=0.00 onscreen=0 bounds=1280x800@0,0
  win 4 owner=138(Window Server) layer=2147483630 alpha=1.00 onscreen=0 bounds=28x40@5,5
  win 3 owner=99(Installer Progress) layer=994 alpha=1.00 onscreen=0 bounds=1280x800@0,0
  win 2 owner=138(Window Server) layer=-2147483626 alpha=1.00 onscreen=1 bounds=1280x800@0,0
```

Aqua 快照，`org.beringia.windowlist.log:2-8`（g 43.3）和 `:9-15`（g 48.3）。两次的窗口行相同：

```
== windowlist 1796647149 pid=432
== windows (2)
  win 4 owner=138(Window Server) layer=2147483630 alpha=1.00 onscreen=1 bounds=28x40@5,5
  win 2 owner=138(Window Server) layer=-2147483626 alpha=1.00 onscreen=1 bounds=1280x800@0,0
== windowlist 1796647154 pid=508
== windows (2)
  win 4 owner=138(Window Server) layer=2147483630 alpha=1.00 onscreen=1 bounds=28x40@5,5
  win 2 owner=138(Window Server) layer=-2147483626 alpha=1.00 onscreen=1 bounds=1280x800@0,0
```

（上面这段省掉了每次的 `displays` 行，它们和 LoginWindow 快照里的一样：`0x13800040 online=1 active=1 1280x800`。）

关于这些列表：
- `windowlist` 用 `CGWindowListCopyWindowInfo(kCGWindowListOptionAll, kCGNullWindowID)` 取列表（`tools/macos/windowlist.c:96`）。
- Aqua agent 运行在 gui/501 会话里，它能不能列出 LoginWindow 会话里那些进程（例如 pid 99）的窗口，**未核实**。查法：在 ghidra-dump 的 SkyLight `index.txt` 里找窗口列表按会话过滤的路径。
- 所以 Aqua 列表里没有 `Installer Progress`，不能当作 WindowServer 里没有这个窗口。

## 6. 进程

`Installer Progress` 是 pid 99。WindowServer（138）和 loginwindow（141）在每一份 ps 里都在。

| ps 文件 | 主机时间 | g（s） | `Installer Progress` |
|---|---|---|---|
| `p1/ps-full-1796647113.log` | 21:38:46–21:38:52.95 | 17.8–24.7 | 在（`:27`） |
| `p1/ps-full-1796647143.log` | 21:39:05–21:39:07.04 | 36.3–38.2 | 在（`:27`） |
| `p1/ps-full-1796647155.log` | 21:39:16–21:39:18.27 | 47.0–49.3 | 不在 |
| `p1/ps-full-1796647200.log` | 21:40:02–21:40:09.08 | 93.1–100.2 | 不在 |

时间区间是这样定的：
- diag 先读 `kern.boottime`，再 kickstart，然后才跑 ps（`tools/debug/boot-window-diag.sh:46-62`）。
- 所以起点取 diag 日志里 boottime 那一行的主机时间，终点取 ps 文件的 mtime。
- 主机时间按 `bridge.tsv` 线性插值换算成 g。

## 7. 与 144859 的比较（判读表第 5 行的下一步）

**配置差异**，取自两个 run 目录的 `meta.txt`（`/mnt/c/Users/solar/xnu-work/runs/20261206-144859/meta.txt` 和 `/mnt/c/Users/solar/xnu-work/runs/20261207-213750/meta.txt`），以及两边的 `actions.log`、`gpud.log`：

| 项 | 144859 | 213750（本次） |
|---|---|---|
| beringia 版本 | `9da9d96-dirty` | `1a7b711`，`git_dirty=0`，门控 p1-gpu |
| xnu | `xnu-12377.1.9-69-g8f8a99e`，kernel `464c4ec01bc9…` | `xnu-12377.1.9-71-g6785437`，kernel `be08f6f98a74…` |
| golden | `system.cryptex.img`（单卷） | `system.container.img`（sha256 `cf8657a992da…`） |
| boot args | 多一个 `beringia_hide_preboot=1` | 没有；其余参数相同 |
| image patch | 有 `sandbox-allow-jit.py com.apple.WindowServer`、`windowserver-env.py XNU_CPU_METAL_PERF=1`、`framework-links.py` | 这三项都没有：前两个工具已从仓库删除，`framework-links.py` 还在，但本次的 patch 链没有调用。多了 LoginWindow agent `org.beringia.windowlist-lw`（`--session LoginWindow --interval 2`） |
| `P1_BOOT_SECONDS` | 40 | 70 |
| diag 动作 | 4、5 s（`login-sample.sh` 25 s）、10、20、34、36 s | 4、10、20、34、36 s，没有 login-sample |
| gpud present dump | 没有（`gpud.log` 里没有 `present-dump` 行） | 开着：窗口 5000–70000 ms，每 250 ms 一张。在处理 PRESENT 的路径上同步写，先于发给 viewer（`gpu/remote/gpud.c:1403`，在 `1a7b711`）。它对 guest 计时有没有影响，未核实 |
| 相同的项 | 主机内核和 cmdline、carve、`ncpus=4`、`linux_cpu=1`、fb（loader 默认）、dsmos | 同左 |

**两次 run 在同一时钟上的时间线**。下面都是 FRAME 行的 `guest_ns`，以及 `image #N … first B,G,R,A` 行在日志里的位置：
- 144859 的日志是 `/home/solar/beringia-work/p1/evidence-20261206-144859/gpud.log`；
- 本次的是 `p1/gpud.log`；
- image 行每注册 8 张图才打印一次。日志里的先后是否等于时间先后，未核实。

| 事件 | 144859 | 本次 |
|---|---|---|
| 第一个 PRESENT（`seq=1`，sid 2，image #1 是 bfbfbfff） | 14.905（`:29-30`） | 22.083（`:31-33`） |
| 首个首像素为 000000ff 的已打印 image | #16，sid 3。在 `seq=10`（18.915）之后、`seq=27`（19.922）之前（`:49-52`）。上一张已打印的 #8 还是 bfbfbfff，记在 `seq=1`（14.905）之后、`seq=9`（16.713）之前（`:30-35`） | #8，sid 3，seed 0x6，在 `seq=5`（26.506）之后（`:67-68`）；dump 在 26.903 |
| 没有 PRESENT 的最长一段（两个相邻的 `seq` 之间） | `seq=48` 36.628 → `seq=49` 51.247（`:118`、`:206`） | `seq=40` 42.659 → `seq=41` 53.170（`:142`、`:200`） |
| 首个首像素为 322d2dff（深灰）的已打印 image | #64，在 `seq=59`（52.248）之后、`seq=70`（55.711）之前（`:219-241`） | #56，在 54.710 和 54.974 两张 dump 之间（`:232-234`） |

读法：
- 本次第一个 PRESENT 晚了 7.18 s。gpud 分不出 PRESENT 来自哪个进程（计划依据 3；FRAME 行全是 `ring=1`），说它来自 WindowServer 是推断。
- 画面转成黑底也晚：本次在 26.90，先是深色进度画面，27.19 起全黑。144859 只能从日志位置推断：黑底的图在 image #8 和 #16 之间开始注册，约 14.9–19.9 s（推断）。“首像素”只是左上角 4 个像素，分不出深色进度画面和全黑。
- 黑屏结束、深灰出现的时间两次相近：本次约 54.97，144859 约 52.2–55.7。
- 依据 1 里 144859 的黑屏 16.1–50.1 s，用的是 `kern.boottime` 公式。本次 run 里同一公式偏了 2.0–4.8 s，所以那组时间的精度未核实。
- 桌面出现的时间：144859 是约 151 s（依据 1，同一公式），本次是 96.06 s。它可能偏早（推断），因为本次主机的 realtime 在作业期间被回拨过：
- `host-clock.txt` 前后两次的 realtime − monotonic 差了 −2.715 s（`:1-2`）。这是整个作业的总和，其中一部分在 g 0 之前。
- 据 WSL 的 journal（Task 3 审查记录），g 0 之后的回拨都发生在 g 约 90 s 以后。
- 每次回拨多大，未核实。

上表的差异里，哪一项让时间线整体推迟，**未核实**。本文不做归因。

## 8. 附带观察（推断，不进判读）

1. **黑帧里只有光标。** 实测的三张黑帧（34.29、42.66、53.17），非黑像素都只在 (9,8)–(19,25) 之内。43.3 和 48.3 s 的 Aqua 列表里，在屏上的也只有 `win 4`（`28x40@5,5`，光标）和 `win 2`（Window Server，1280×800，layer −2147483626）。
   - 推断：这一段合成出来的就是 WindowServer 自己的全屏窗口加光标。
   - 这只在有窗口列表的 43.3、48.3 两个时刻能对上。25.3–43.3 s 没有列表，所以不进判读。
2. **26.90 那一帧是深色外观的启动进度画面**：黑底，白色苹果加进度条，布局和浅灰屏一样。下一张 dump（27.19）已经整帧全零，连光标都没有；viewer 在 26.91 显示这张深色画面，27.30 显示全黑。
   - 推断：进度画面先换成深色外观，随后从合成结果里消失。
3. **快照 2 和画面对不上。** 快照 2 里，`Installer Progress` 的两个 1280×800 窗口都不在屏上，在屏上的是一个 30000×30000、alpha 0.99、layer 993 的窗口。可是 gpud 直到 26.51 s 收到的还是浅灰帧，比快照 2 的两个候选时间（23.3、25.3，±0.5）都晚。
   - 可能那个大窗口本身就是浅灰的，也可能列表变了以后 WindowServer 一直没有提交新帧。哪一种，未判定。
4. **`Installer Progress` 的统一日志。** 下面几行（`p1/installer-log-1796647113.log`）的时间是 guest 日历时间，换算成 g 时同样有“回拨之前还是之后”的两个候选：

   | 行 | 事件 | 回拨前 g | 回拨后 g |
   |---|---|---|---|
   | `:21` | WindowServer 对 pid 99 取得 assertion `"AppDrawing"` | 22.21 | 24.24 |
   | `:39` | WindowServer 取得 `"AppVisible"` | 24.87 | 26.90 |
   | `:57` | WindowServer 撤销 `"AppVisible"` | 25.80 | 27.83 |
   | `:73` | launchservicesd 取得 `"backgroundApp:99"` | 26.65 | 28.69 |

   - 按“回拨后”换算，`"AppVisible"` 落在 26.90，和 26.903 那张 dump 只差 1 ms。
   - 但哪一组成立，**未判定**，不能据此下结论。

## 9. 下一步

- **22.08–≤27.19 s（第 5 行）**：判读表要求的配置对比，就是上面第 7 节。
- **27.19–50 s（未判定，在第 1 行和第 2 行之间）**：要分出这两行，缺这几样证据：
  1. 25.3–43.3 s 的窗口列表，也就是黑屏的前 16 s。
  2. 与每次窗口列表同一时刻的 `Installer Progress` 进程状态。本次 50 s 以前的 ps 只有三次，分别在 g 17.8–24.7、36.3–38.2、47.0–49.3，没有一次能和快照对到同一时刻。
  3. Aqua 会话的列表能不能看到 LoginWindow 会话进程的窗口（第 5 节，未核实）。

  可选的取法有：
  - 登录后立即按短间隔运行的 Aqua agent，这是 Task 3 报告的建议；
  - 由 agent 在同一次运行里同时记下窗口列表和进程列表。

  以上是建议，未评估。要不要再跑一次、怎么取证，由计划决定。在此之前，第 1、2 行的“另写计划”都不启动。
