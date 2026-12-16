<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 启动黑屏（guest 16–50 s）取证：整帧 present dump 与登录前窗口快照 Implementation Plan
**状态：** active（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 回答两个问题，每个都要有整帧图和窗口列表作证据：
1. guest 约 16–50 s 黑屏期间，WindowServer 实际呈现的是什么；
2. 启动进度程序（`Installer Progress`）的窗口在不在屏幕上。

据此判定黑屏出在 guest 的合成，还是出在 gpud 到 viewer 的传输。

**Architecture:**
- gpud 加一个按 guest 时间窗口、带限速的 present dump：在 `display_present_one` 查到图像之后写整帧 BMP，文件名带 guest 毫秒、sid 和 seed。dump 模块是独立的 C 文件，像 `viewer-link` 那样用不依赖 daemon 的独立测试来验证。
- 修好 `windowlist` 的 onscreen 字段，再增加一个 LoginWindow 会话的 LaunchAgent，由 launchd 自己每 2 秒运行一次。这样不依赖 `gui/501`（登录前不存在），也不依赖那些串行执行、会互相阻塞的诊断 action。
- 跑一次短 boot，把 gpud dump、viewer dump、窗口快照放在同一条时间线上，按事先写好的判读表下结论。

**Tech Stack:** C（gpud、gnu11）、clang-21 macOS SDK（`tools/macos/build.sh`）、Python 3 和 unittest、runq、`scripts/run/boot-visual.sh`、`tests/gpu/boot_ui_check.py`。

**Spec:** 没有单独的 spec。依据是下面的“依据”一节，即 2026-12-06 对代码和 run `20261206-144859` 原始文件的核实结果。本计划接替 `2026-12-06-boot-ui-window-state.md` 中尚未完成的部分；它的研究文档至今没写。

## 依据（已核实）

1. **黑屏时间线**。run `20261206-144859` 的 viewer dump 共 298 张，每 250 ms 一张，guest 时间由 `kern.boottime` 换算，有 ±0.5 s 左右的误差：
   - 10.2–16.1 s 是浅灰的 Apple 屏；
   - **16.1–50.1 s 是 99% 纯黑**；
   - 约 151 s 才出现壁纸。

   gpud 抽样打印的注册图像首像素：第 1 张（sid 2）和第 8 张（sid 5）是 `bfbfbf`，从第 16 张（sid 3）起变成 `000000`。但这只是每 8 张取一张的前 4 个像素（`gpud.c:1227-1236`）。
2. **gpud 没有整帧 dump**。
   - `BERINGIA_GPUD_SNAP` 不按 sid 过滤，时间从进程启动算起，也不覆盖注册时的读回（`gputrace.c:201-315`、`587-592`）。
   - present 路径上，`display_present_one`（`gpud.c:1508`）调用 `display_lookup_image`（`:1175`）；查找成功时（`:1221-1225`）手里有整帧像素 `e->shm`、`bytes_per_row`、高度，以及 `p->surface_id`、`p->seed`、`p->guest_ns`。
   - `guest_ns` 由 kext 在 `BeringiaAccelerator.cpp:743` 写入。
3. **gpud 分不出图像来自哪个进程**。注册消息里没有 guest pid（`gpud.c:190-199`），只能按 ring 区分。PRESENT 的 ring 取自 `fPresenter`，也就是在 `beginTransaction` 时的当前任务（`BeringiaAccelerator.cpp:515-518`、`734`）。该 run 的 88 条 FRAME 行全是 `ring=1`。
4. **15 s 快照失败的原因**。
   - `boot-window-diag.sh:59` 执行的是 `launchctl kickstart -k gui/501/org.beringia.windowlist`，在 15 s 时报 `125: Domain does not support specified action`（`evidence-20261206-144859/window-diag-1796536147.log:7`）。
   - 15 s 时进程里已有 loginwindow（141）和 WindowServer（139），但没有 Dock 或 Finder。用户会话大约在 46–52 s 才开始（由 `login-sample.log` 的 pid 跳变推断，没有找到明确的登录日志行）。
   - aqua agent 带 `LimitLoadToSessionType=["Aqua"]`（`tools/disk/probe-daemon.py:64-84`），登录前不会加载。
5. **诊断 action 是串行执行的**（`experiment.sh:115-131`）。计划里 4、10、20、34 s 的四个 action，实际在 15、79、115、155 s 才执行，因为 `login-sample` 一直阻塞着。
6. **onscreen 字段写错了**。`tools/macos/windowlist.c:59` 用了字面量 `CFSTR("CGWindowIsOnscreen")`，其他字段都用 `kCGWindow*` 常量（`:47-56`）。所以抓到的每一行都是 `onscreen=-1`。
7. **两个现成的测试与工具**。viewer 的 BMP 写入函数是 `viewer_dump_frame`（`tools/viewer/viewer-dump.c:27`），格式为 32 位 BGRA、自下而上（`:38-66`）。`boot_ui_check.py` 的帧分类逻辑在 `:102-118`。
8. **诊断脚本有一处未提交的改动**。`tools/debug/boot-window-diag.sh` 的未提交 diff 把 `ps | grep` 换成了完整 ps，并加上了 InstallerProgress 的日志。这修正了 grep 不到 `Installer Progress`（名字中间有空格）的问题。

## Global Constraints

- **提交**：本地 commit，不 push。以 solar 用户执行 git，提交信息用 `type(scope): …` 风格。
- **测量不改变被测行为**：dump 只读不改，默认关闭（环境变量没设时为零开销）。不改 kext 和 WindowServer 的环境。
- **启动方式**：每次 boot 都要有 live viewer，只经 runq 启动（`r0/runq.sh submit --name … --slot whole -- …`）。用到的 runner 脚本要把 sha256 记进证据目录，因为 `run-p1.sh` 不在 git 里，而且 run 之后还被改过。
- **磁盘上限**：1280x800 的 BMP 约 4 MB，所以 dump 默认最多 240 张（约 1 GB），只写到 `/home/solar/beringia-work/evidence/black-<run>/`。
- **仓库禁入**：不把 Apple 二进制或反编译伪代码放进仓库，run 输出不进 git。
- **结论措辞**：结论只按判读表写。窗口列表里没有某个窗口，不等于它没有渲染，还要结合进程是否存活和整帧图来判断。

## Review Focus

1. **dump 变量未设时不能影响 present 路径**：不分配内存，也不做时间检查以外的任何事。由 Task 1 的 `unset_env_is_null` 覆盖。
2. **`bytes_per_row` 大于 `width*4`**（有行填充）时，BMP 必须逐行拷贝，不能整块拷贝。由 Task 1 的 `padded_rows` 覆盖：检查第 2 行首像素。
3. **guest 时间窗口两端和限速**：落在窗口外、两帧间隔太短、达到张数上限时都不写。由 Task 1 的 `outside_window`、`rate_limited`、`cap_reached` 覆盖。
4. **LoginWindow 会话的 agent 在登录后不应继续写**（会话结束时 launchd 会卸载它），也不能和 aqua agent 写到同一个日志文件。由 Task 2 的 plist 测试覆盖：label 和日志路径都不同。
5. **在规定的 guest 时间之前，三条时间线里有一条没有样本**：gpud dump 在 16 s 前没有出现，或者窗口快照在 15–40 s 之间一条都没有。出现这种情况，结论必须降格为“未判定”，不能拿推断去补。由 Task 3 Step 4 的覆盖检查负责。

---

### Task 1: gpud 的 present dump 模块

**Files:**
- Create: `gpu/remote/present_dump.c`、`gpu/remote/present_dump.h`
- Create: `tests/gpu/present-dump.c`、`tests/gpu/present-dump.sh`（照 `tests/gpu/viewer-link.sh` 的方式独立编译）
- Modify: `gpu/remote/gpud.c`：在 `display_present_one` 查找成功处（约 `:1221-1225`）调用 dump；gpud 初始化时调用一次 `present_dump_from_env()`
- Modify: gpud 的构建入口，把 `present_dump.c` 加进去。用 `grep -rln "gputrace.c" scripts gpu tools --include=*.sh --include=Makefile*` 找到入口

**Interfaces:**
- Produces（`present_dump.h`）：

```c
struct present_dump;                                    /* opaque */
struct present_dump *present_dump_from_env(void);       /* NULL unless BERINGIA_GPUD_PRESENT_DUMP is set */
/* 1: written; 0: skipped (outside the window, too soon, cap reached, not BGRA8); -1: I/O error */
int present_dump_maybe(struct present_dump *d, uint64_t guest_ns, uint32_t sid, uint32_t seed,
                       const void *pixels, uint32_t width, uint32_t height, uint32_t bytes_per_row);
```

- **环境变量**：
  - `BERINGIA_GPUD_PRESENT_DUMP=DIR`；
  - `BERINGIA_GPUD_PRESENT_DUMP_WINDOW=FROM_MS-TO_MS`，按 guest 毫秒，默认 `0-120000`；
  - `BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS`，默认 250；
  - `BERINGIA_GPUD_PRESENT_DUMP_MAX`，默认 240。
- **文件名**：`present-g%08llu-sid%u-seed%08x-%ux%u.bmp`（guest 毫秒）。格式与 `viewer-dump.c:38-66` 相同：32 位 BGRA，自下而上。
- **日志**：gpud 每写一张打一行 `present-dump: g=%llu sid=%u seed=%#x file=%s`。

- [ ] **Step 1: 先写测试 `tests/gpu/present-dump.c`**。每个用例单独 `setenv`，再调用 `present_dump_from_env()`：
  - `unset_env_is_null`：变量没设时返回 NULL。
  - `writes_in_window`：在 WINDOW=`10000-60000` 时，`guest_ns=20e9` 的调用返回 1，并且生成 `present-g00020000-sid3-seed0000002a-4x2.bmp`。BMP 头的宽和高分别是 4 和 2；源图左上角像素 `0x11223344` 在文件中自下而上的对应位置。
  - `outside_window`：`guest_ns=70e9` 返回 0，不生成文件。
  - `rate_limited`：在 EVERY_MS=250 下，相隔 100 ms 的第二次调用返回 0。
  - `cap_reached`：MAX=2 时，第三次调用返回 0。
  - `padded_rows`：`bytes_per_row=32`、`width=4` 时，源图第 2 行的首像素在 BMP 里位置正确。
  - 结尾打印 `present-dump: N passed`；有任何失败就以非 0 退出。

  `tests/gpu/present-dump.sh` 用和 `viewer-link.sh` 相同的编译参数，编译 `tests/gpu/present-dump.c` 和 `gpu/remote/present_dump.c` 后运行，输出目录用 `mktemp -d`。

- [ ] **Step 2: 运行，确认失败**：`bash tests/gpu/present-dump.sh`，预期编译失败，因为还没有 `present_dump.c`。

- [ ] **Step 3: 实现 `gpu/remote/present_dump.c`**
  - 只写 BGRA8；其他像素格式返回 0，并计数。
  - 逐行写入，处理行填充。
  - 限速以上一次写入的 guest 时间为准。

- [ ] **Step 4: 运行，确认通过**：`bash tests/gpu/present-dump.sh`，预期 `present-dump: 6 passed`，退出码 0。

- [ ] **Step 5: 接入 gpud**
  - 在 gpud 的初始化里调用一次 `present_dump_from_env()`。
  - 在 `display_present_one` 查找成功、调用 `display_publish` 之前调用 `present_dump_maybe(d, p->guest_ns, p->surface_id, p->seed, e->shm, width, height, bpr)`。width、height、bpr 取自 lookup 拿到的字段。
  - 文件写入是同步的，每张图会给 present 带来几毫秒延迟。只有设了变量才会发生，且每 250 ms 最多一次，这一点写进 `docs/debugging.md` 的 gpud 变量表。
  - 先读 `BeringiaAccelerator.cpp:735-745` 确认 `ns` 是哪个时钟。如果不是 guest 开机以来的单调时钟，就把这里的“guest 毫秒”改成实际的时钟名，并同步改掉文件名说明和判读表。

- [ ] **Step 6: 构建并回归**
  - 按 gpud 的构建入口重新构建。
  - 回归：`bash tests/gpu/viewer-link.sh`、`bash tests/gpu/present-dump.sh`，预期都通过。

- [ ] **Step 7: Commit**

```bash
git add gpu/remote/present_dump.c gpu/remote/present_dump.h gpu/remote/gpud.c tests/gpu/present-dump.c tests/gpu/present-dump.sh docs/debugging.md <gpud 构建入口>
git commit -m "feat(gpud): a guest-time-windowed, rate-limited full-frame dump of presented images"
```

### Task 2: 登录前的窗口快照

**Files:**
- Modify: `tools/macos/windowlist.c:59`：改用 `kCGWindowIsOnscreen` 常量
- Modify: `tools/disk/probe-daemon.py`：按现有的参数解析方式，加 `--session NAME`（默认 `Aqua`）和 `--interval SECONDS`（写成 `StartInterval`）
- Create: `tests/tools/test_probe_daemon.py`
- Modify: `tools/debug/boot-window-diag.sh`：先提交现有的未提交 diff，再加上读取 LoginWindow agent 日志

**Interfaces:**
- Produces：
  - LaunchAgent `org.beringia.windowlist-lw`，属性为 `LimitLoadToSessionType=["LoginWindow"]`、`RunAtLoad=true`、`StartInterval=2`，日志写到 `/var/tmp/org.beringia.windowlist-lw.log`。
  - 每次快照的第一行沿用现有格式 `== windowlist <epoch> pid=N`（`windowlist.c:62`）。

- [ ] **Step 1: 提交现有改动**
  - 先 review `git diff -- tools/debug/boot-window-diag.sh`，确认它只是把 grep 换成完整 ps，并加上 InstallerProgress 日志。
  - 然后提交：`git commit -m "fix(debug): boot-window-diag keeps the full ps and the InstallerProgress log"`

- [ ] **Step 2: 先写测试 `tests/tools/test_probe_daemon.py`**（unittest），调用 probe-daemon 生成 plist 的那个函数，以源码里的实际函数为准：
  - `test_default_session_is_aqua`：`LimitLoadToSessionType == ["Aqua"]`，并且没有 `StartInterval`。
  - `test_loginwindow_session`：参数为 `--session LoginWindow --interval 2` 时，得到 `["LoginWindow"]`、`StartInterval == 2`、`RunAtLoad is True`。
  - `test_distinct_label_and_log`：两种会话的 label 和日志路径都不同，LoginWindow 的 label 以 `-lw` 结尾。

- [ ] **Step 3: 运行，确认失败**：`python3 tests/tools/test_probe_daemon.py -v`，预期 `test_loginwindow_session` 失败。

- [ ] **Step 4: 实现 `--session` 与 `--interval`**，同时修改 `windowlist.c:59`。

- [ ] **Step 5: 运行，确认通过**
  - `python3 tests/tools/test_probe_daemon.py -v` 全部 OK。
  - 用 `tools/macos/build.sh` 构建 windowlist，预期没有警告。

- [ ] **Step 6: 诊断脚本读取新日志**
  - 在 `boot-window-diag.sh` 里，收集 `/var/tmp/org.beringia.windowlist-lw.log`，以及现有的 aqua 日志。
  - 原来那条 kickstart 保留不动，用于登录之后。

- [ ] **Step 7: Commit**

```bash
git add tools/macos/windowlist.c tools/disk/probe-daemon.py tests/tools/test_probe_daemon.py tools/debug/boot-window-diag.sh
git commit -m "feat(debug): a LoginWindow-session window snapshot every 2 s, and the real onscreen flag"
```

### Task 3: 短 boot 取证

**Files:**
- 证据：`/home/solar/beringia-work/evidence/black-<run>/`（不进 git）

**Interfaces:**
- Consumes：Task 1 的 dump 变量和文件名；Task 2 的 `org.beringia.windowlist-lw` agent。

- [ ] **Step 1: 准备 runner**
  - 找到 aqua agent 是在哪里装进 run 镜像的：`grep -n "probe-daemon.py" /home/solar/beringia-work/p1/*.sh`。在同一位置再装一个 `--session LoginWindow --interval 2` 的 windowlist agent。
  - 找到 gpud 是在哪里启动的：`grep -rn "beringia-gpud" scripts /home/solar/beringia-work/p1/*.sh`。让 `BERINGIA_GPUD_PRESENT_DUMP=<证据目录>/gpud` 和 `BERINGIA_GPUD_PRESENT_DUMP_WINDOW=5000-70000` 能传到 gpud 进程。
  - 复制一份 `run-boot-30.sh`，把其中的 `P1_BOOT_SECONDS` 改成 70，放进证据目录。黑屏要到 50 s 才结束，40 s 太短。
  - 对所有用到的脚本执行 `sha256sum`，存成 `runner-sha256.txt`。

- [ ] **Step 2: 运行**：`r0/runq.sh submit --name boot-black --slot whole -- scripts/run/boot-visual.sh <证据目录>/run-boot-70.sh 120`

- [ ] **Step 3: 收集**
  - gpud 的 `present-*.bmp` 和 `present-dump:` 日志行；
  - viewer 的 `cap-*.bmp`，以及 guest 的 `kern.boottime`；
  - `org.beringia.windowlist-lw.log`；
  - 完整 ps；
  - 运行 `python3 -I tests/gpu/boot_ui_check.py --boot-window 30 <viewer 目录>`，保存它的输出。

- [ ] **Step 4: 对齐与覆盖检查**
  - 用 `boot_ui_check.py` 的帧分类（`:102-118`）给两组 BMP 打标签：gpud 的按 guest 毫秒，viewer 的按 epoch 毫秒减去 boottime。生成 `timeline.tsv`，列为 `guest_ms`、`source`、`class`、`file`。
  - 覆盖要求：
    - gpud dump 在 10–60 s 之间至少有 100 张；
    - viewer dump 在同一区间至少有 150 张；
    - LoginWindow 快照在 15–40 s 之间至少 5 次。
  - 任何一条不满足，结论就记“未判定”，并写明缺的是哪一条。

### Task 4: 判定与记录

**Files:**
- Create: `docs/research/2026-12-06-boot-black-screen.md`

- [ ] **Step 1: 按判读表下结论**。判读表是事先写好的；表里没有的情况记为“未判定”。

| gpud present 图（16–50 s） | viewer（同一时段） | LoginWindow 快照 | 判读 | 下一步 |
|---|---|---|---|---|
| 全黑 | 全黑 | 有 `Installer Progress` 窗口，`onscreen=1` | WindowServer 合成出了黑帧，但窗口在：问题在合成或图层顺序 | 另写修复计划，查它的 layer、alpha 以及遮住它的窗口 |
| 全黑 | 全黑 | 没有该窗口，进程还活着 | 窗口不在 WindowServer 的列表里：问题在显示表面切换后，进度程序的窗口没有重建 | 另写计划，跟踪显示重配置前后该进程的窗口 |
| 有内容（进度条或灰屏） | 全黑 | 任意 | 问题在 gpud → viewer 的传输或呈现 | 查 `display_publish` 和 viewer link |
| 16–50 s 内没有 present | 全黑 | 任意 | WindowServer 在这段时间没有提交 | 查 kext 的 `submitTransaction` 计数 |
| 有内容 | 有内容 | 任意 | 没有复现 | 对比这次与 144859 的配置差异，如实记录 |

- [ ] **Step 2: 写研究文档**
  - 内容：`timeline.tsv` 的摘要；每段时间一两张代表图的路径（图本身不进 git）；原样引用的窗口快照行；证据目录路径；命中判读表的哪一行；下一步。
  - 推断都要标出来。

- [ ] **Step 3: Commit**

```bash
git add docs/research/2026-12-06-boot-black-screen.md
git commit -m "docs: what was presented during the boot black screen, from full frames and pre-login window lists"
```
