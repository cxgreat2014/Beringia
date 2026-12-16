<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 启动 UI 的 pipe 呈现连续性实现计划
**状态：** superseded，由 [2026-12-06-boot-black-screen.md](2026-12-06-boot-black-screen.md) 接手（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 一次开机中，启动进度 UI 在 viewer 上连续可见（无超过 5 秒的空白），直到桌面出现——呈现面与 WindowServer 的合成目标一致（真机语义）。

**Architecture:** 先立逐秒序列的验收 oracle（boot_ui_check）；再给 gpud 加呈现面 trace，把"呈现面何时换成哪块"变成可测事实；用 `P1_DISPLAY=stable` 抑制登录时的显示重配置作为第一杠杆做 A/B；通过就把 stable 设为默认并两次 boot 验收，不通过就记录 trace 证据、开后续 plan（WindowServer 对重配置的重绘/表面延续）。

**Tech Stack:** macOS 26 guest（25A353）、runq/experiment.sh、beringia_xnu kext + beringia-gpud（C）、Python 3 工具、Windows PowerShell 逐秒抓 viewer 窗口。

**Spec:** `docs/superpowers/specs/2026-12-06-boot-ui-pipe-continuity-design.md`

## Global Constraints

- 每次 macOS boot 必须有 live viewer（无 headless）；只用 runq/experiment.sh 启动。
- 不改 Windows 显示模式（1920x1080 桌面，2560x1440@144 活动信号）。
- 不把 Apple 二进制或 Apple 生成的伪代码放进仓库；反编译产物留在仓库外。
- 仅本地 commit，不 push；源码/构建/运行/归档四层分离；运行输出不进 git。
- DSMOS key 不读不打印（`BERINGIA_OSK_FILE` 只 stat）。
- 观测 run 用 `BERINGIA_NCPUS=4`；改动 gpud 后 gate run 前需重建 artifacts（本计划的观测 run 一律 gate off）。
- 运行输出在 `$BERINGIA_WIN_DIR/boot-visual/<ts>`（Windows 侧，`/mnt/c/Users/solar/xnu-work/boot-visual`）。
- 本计划的“验收”统一指 boot_ui_check 的 PASS；任何阈值修改都只能向“更严格”方向或在 Task 1 的真实 capture 标定中调整，不允许为让某次 run 通过而放宽。

## Review Focus

- 启动 UI 并未真正连续、而 checker 因阈值被放宽而误通过——Task 1 的 gap 边界测试（5 s 通过、6 s 失败）。
- 非 1280x800 或不同宽高比下分类错误——Task 1 的 800x600 合成序列测试。
- display-stable 抑制重配置后桌面模式/几何被破坏——Task 4 核对 guest 显示模式与桌面帧几何。
- trace 在 framebuffer-copy（UNKNOWN）路径下也须记录——Task 2 把 trace 加在 `display_publish()`（所有路径都经过），parser 测试含同格式行。
- 两次 boot 的计时抖动导致误判——Task 5 要求两次连续 stable boot 都 PASS，checker 用相对时刻与 gap 阈值。

---

### Task 1: 启动 UI 连续性检查器（验收 oracle）

**Files:**
- Create: `tests/gpu/boot_ui_check.py`
- Create: `tests/tools/test_boot_ui_check.py`

**Interfaces:**
- Consumes: 一次 boot 的 capture 目录（`$BERINGIA_WIN_DIR/boot-visual/<ts>`），含 `cap-<epoch-ms>.bmp`（.NET 输出的 32bpp BMP，自底向上）与 `captures.log`（每行 `epoch-ms<TAB>fps<TAB>title`）。
- Produces: `python3 -I tests/gpu/boot_ui_check.py DIR [--gap-max S] [--json OUT]`；退出码 0=通过、1=不通过、2=输入错误；stdout 打印分类转移时间线与 verdict。

- [x] **Step 1: 写失败测试** — `f3e71b7`

`tests/tools/test_boot_ui_check.py`：内含 `write_bmp(path, w, h, rows)`（32bpp BMP、自底向上、行按 4 字节对齐），构造以下用例（tmpdir）：
- `test_pass_boot_then_desktop`：3 帧 boot（灰底）+ 10 帧 desktop（顶部亮条）→ RC 0。
- `test_fail_black_gap`：3 帧 boot + 20 帧 blank（全黑）+ 5 帧 desktop → RC 1，输出含 `blank` 与 gap 秒数。
- `test_pass_short_gap`：3 帧 boot + 3 帧 blank + 5 帧 desktop（3 s ≤ 5 s）→ RC 0。
- `test_missing_desktop`：boot + blank 到结尾 → RC 1。
- `test_another_geometry`：800x600 的 boot→desktop 序列 → RC 0。
- `test_no_boot_frame`：只有 desktop → RC 2。
每帧 epoch ms 以 1 s 递增；文件名 `cap-<ms>.bmp`。用例用 `subprocess.run([sys.executable, "-I", CHECKER, tmpdir])`。

- [x] **Step 2: 跑测试确认失败** — `f3e71b7`

Run: `python3 -I tests/tools/test_boot_ui_check.py`
Expected: FAIL（checker 模块不存在 / 全部用例失败）。

- [x] **Step 3: 实现 checker** — `f3e71b7`

`tests/gpu/boot_ui_check.py`：
- `read_bmp(path)`：BMP 40 字节 V3 头（字段偏移同现有分析脚本：width=+18，height=+22，bpp=+28，compression=+30），32/24bpp、自底向上。
- 每帧：mean luma；`bootgray` = 通道差 ≤8 且 luma 185..235 的占比；`content` = max(r,g,b) > 180 的像素占比；`blank` = mean < 8 或（mean < 80 且 content < 0.02）；底部条填充 `fill`（行区间 [0.82h,0.97h]，暗于轨道背景 ≥25 的最长 run，≥4 px 记为有 bar）；`boot` = bootgray ≥ 0.40 或（mean < 80 且 fill > 0）；`desktop` = 非 boot、非 blank、`content` ≥ 0.03；其余 `other`。（2026-12-07 在真实 capture 上标定：桌面帧 content 0.245–0.274、暗根窗口 0.001、纯黑 0.000；P1 run 的桌面是暗色模式，浅色菜单栏不存在，所以“桌面”用 content 而不是顶栏亮度。）
- 规则：`t_boot` = 第一帧 boot；`t_desk` = 其后第一帧 desktop；无 `t_boot` → RC 2；无 `t_desk` → RC 1（"no desktop frame in the capture"）；在 `[t_boot, t_desk)` 内找连续 blank 段，段时长 > `gap-max`（默认 5.0 s）→ RC 1 并打印该段起止与相对秒数；否则 RC 0。始终打印分类转移行（`T+%.1fs class ...`）与关键时间点。

- [x] **Step 4: 跑测试并通过，然后在真实 capture 上标定** — `f3e71b7`

Run: `python3 -I tests/tools/test_boot_ui_check.py` → PASS。
Run: `python3 -I tests/gpu/boot_ui_check.py /mnt/c/Users/solar/xnu-work/boot-visual/20261206-052328`
Expected: RC 1，报告一段约 80 s 的 blank（boot 画面 T+0、黑屏 T+14→桌面 T+94，2026-12-07 实测）。若真实帧的分类不符，在 checker 内调整阈值并复跑；**不允许**把 gap-max 调大来通过。

- [x] **Step 5: 提交** — `f3e71b7`

```bash
git add tests/gpu/boot_ui_check.py tests/tools/test_boot_ui_check.py
git commit -m "test(boot): the boot UI continuity oracle over the viewer capture"
```

### Task 2: gpud 呈现面 trace

**Files:**
- Modify: `gpu/remote/gpud.c`（`display_publish()`，约 :1372）
- Create: `tools/debug/present_trace.py`
- Create: `tests/tools/test_present_trace.py`

**Interfaces:**
- Consumes: `display_publish(struct display_ring *d, const struct bgr_display_present *p, const struct display_image *img)`；字段 `p->surface_id`、`p->seed`、`d->seq`、`img->width/height`；`now_ns()`。
- Produces: env `BERINGIA_GPUD_PRESENT_TRACE=<path>`；每帧向该文件追加一行 `PRESENT <monotonic-ns> sid=<surface_id> seed=<seed> seq=<seq> <W>x<H>`（每行 fflush）。`present_trace.py TRACE [--json OUT]` 输出：总帧数、每 sid 的 count/first/last、按时间排序的换面事件（`t+<ms> sid X -> Y`）。

- [ ] **Step 1: 写失败测试**

`tests/tools/test_present_trace.py`：合成 trace 文本：
- `test_counts_and_transitions`：sid=10 三行、sid=11 两行 → 每 sid 计数正确，换面事件 = [(10, t0), (11, t3)]。
- `test_same_sid_no_transition`：同一 sid 连续行 → 只有一次事件。
- `test_missing_file` → RC 2。
用 `subprocess.run([sys.executable, "-I", TOOL, path])`。

- [ ] **Step 2: 跑测试确认失败**

Run: `python3 -I tests/tools/test_present_trace.py`
Expected: FAIL（模块不存在）。

- [ ] **Step 3: 实现 parser**

`tools/debug/present_trace.py`：按上述行格式解析（容忍空行）；输出与 `--json` 文件；文件缺失 → RC 2。

- [ ] **Step 4: 在 gpud 加 trace**

`gpu/remote/gpud.c`：加
```c
static void present_trace(const struct display_ring *d, const struct bgr_display_present *p,
                          const struct display_image *img)
```
——首次调用时 `getenv("BERINGIA_GPUD_PRESENT_TRACE")` 并 `fopen(path,"a")`，之后每帧 `fprintf(... now_ns(), p->surface_id, p->seed, d->seq, img->width, img->height)` + `fflush`；`display_publish()` 末尾调用它（成功/失败都记录）。

- [ ] **Step 5: 构建并跑测试**

Run: `bash gpu/remote/scripts/build.sh`
Run: `python3 -I tests/tools/test_present_trace.py`
Expected: 构建成功；测试 PASS。

- [ ] **Step 6: 提交**

```bash
git add gpu/remote/gpud.c tools/debug/present_trace.py tests/tools/test_present_trace.py
git commit -m "feat(gpud): trace each presented surface for the boot handoff"
```

### Task 3: 捕捉器入仓 + 带 trace 的测量 boot + 证据文档

**Files:**
- Create: `tools/debug/boot-visual.ps1`
- Create: `scripts/run/boot-visual.sh`
- Modify（仓库外）: `/home/solar/beringia-work/p1/run-p1.sh`
- Create: `docs/research/2026-12-06-boot-presentation-trace.md`

**Interfaces:**
- Consumes: Task 1 checker、Task 2 trace/parser、一个 run 脚本（如 `/home/solar/beringia-work/p1/tcc-observe-run.sh`，gate off）。
- Produces: 一个 capture 目录（`cap-*.bmp` + `fb/*.png`）；evidence 目录里的 `gpud-present.trace`；证据文档回答四个问题（见 Step 6）。

- [x] **Step 1: 写 `tools/debug/boot-visual.ps1`** — `7d75537`

参数 `-OutDir -Seconds -IntervalMs -TitlePrefix`；EnumWindows 找标题以 `Beringia ` 开头的窗口；`ShowWindow(SW_RESTORE)` + `SetWindowPos(HWND_TOPMOST)`；每 interval 抓 client area（`GetClientRect`+`ClientToScreen`+`CopyFromScreen`），缩放到宽 640 存 BMP `cap-<epoch-ms>.bmp`，并写 `captures.log`（`ms<TAB>fps<TAB>title`，fps 取自标题 ` - (\d+) fps`）。

- [x] **Step 2: 写 `scripts/run/boot-visual.sh`** — `7d75537`

用法 `scripts/run/boot-visual.sh RUNNER [SECONDS]`（默认 330）：`out=$BERINGIA_WIN_DIR/boot-visual/$(date +%Y%m%d-%H%M%S)`；后台启动
`/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe -NoProfile -ExecutionPolicy Bypass -File <repo>/tools/debug/boot-visual.ps1 -OutDir "C:\...\<ts>" -Seconds <S>`
与 `timeout <S> python3 -I tools/debug/fbshot.py --every 1 "$out/fb"`；前台 `bash "$RUNNER"`；结束后打印 out 目录与两类帧数。

- [ ] **Step 3: 给 run-p1.sh 加 trace（仓库外）**

在 gpud 启动的 env 列表里加 `BERINGIA_GPUD_PRESENT_TRACE="$ev/gpud-present.trace"`（`env XM2V_STATS=1 ... "$gpud"` 那一行；trace 直接落在 evidence 目录）。

- [x] **Step 4: 跑测量 boot** — `7d75537`

Run: `scripts/run/boot-visual.sh /home/solar/beringia-work/p1/tcc-observe-run.sh 330`
Expected: run rc=0；capture 目录有约 320 个 `cap-*.bmp` 与约 250 个 `fb/*.png`；evidence 目录有 `gpud-present.trace`。

- [x] **Step 5: 分析** — `7d75537`

Run: `python3 -I tools/debug/present_trace.py <ev>/gpud-present.trace` → sid 时间线。
Run: `python3 -I tests/gpu/boot_ui_check.py <out>` → gap 与分类时间线。
在 run 的 `trace.txt` 里找同刻的 `BeringiaDisplayPipe`/`AGXDISC` 行，在 decoded 日志里找 `MirrorDisplays`/`colorsync`/`AmbientDisplayAgent`（guest 14–17 s）对齐。

- [x] **Step 6: 写证据文档** — `7d75537`

`docs/research/2026-12-06-boot-presentation-trace.md` 回答：
1. ring 打开后第一帧 PRESENT 的 sid 与时刻；
2. sid 在何时从哪块换到哪块（`present_trace.py` 的换面事件）；
3. 该时刻与 capture 黑屏起点的关系（相对秒数）；
4. 同一时刻 guest 侧的显示事件（引 trace.txt/decoded 日志的行），以及新表面是否空白（viewer 帧证据）。
文档中引用的每一条都带 run id/文件名/行号。

- [x] **Step 7: 提交** — `7d75537`

```bash
git add tools/debug/boot-visual.ps1 scripts/run/boot-visual.sh docs/research/2026-12-06-boot-presentation-trace.md
git commit -m "feat(boot): capture and trace the boot UI handoff to the display ring"
```

### Task 4: display-stable 镜像工具 + A/B

**Files:**
- Create: `tools/disk/display-stable.py`
- Create: `tests/tools/test_display_stable.py`
- Modify（仓库外）: `/home/solar/beringia-work/p1/run-p1.sh`（`P1_DISPLAY=default|stable`）

**Interfaces:**
- Produces: `display-stable.py MOUNTPOINT`——(a) 写与 `tools/disk/core-display-prefs.py` 相同的显示偏好（实现时先读它，沿用其键值）；(b) 合并 launchd 禁用表：`<mnt>/private/var/db/com.apple.xpc.launchd/disabled.501.plist`（binary plist dict）里 `com.apple.preference.displays.MirrorDisplays` = true，读旧表合并、幂等；打印每条变更。
- Consumes: Task 3 harness。

- [x] **Step 1: 写失败测试** — `b26e882`

`tests/tools/test_display_stable.py`：tmpdir 造 `<mnt>/private/var/db/com.apple.xpc.launchd/disabled.501.plist`（含一条无关项）与显示偏好文件；运行工具后断言：无关项保留、MirrorDisplays=true、偏好键写入；再跑一次不变（幂等）；运行方式 `subprocess.run([sys.executable, "-I", TOOL, mnt])`。

- [x] **Step 2: 跑测试确认失败** — `b26e882`

Run: `python3 -I tests/tools/test_display_stable.py`
Expected: FAIL（模块不存在）。

- [x] **Step 3: 实现工具** — `b26e882`

`tools/disk/display-stable.py`（plistlib；`sys.exit` 的用法与 `tools/disk/*.py` 一致）。

- [x] **Step 4: 测试通过** — `b26e882`

Run: `python3 -I tests/tools/test_display_stable.py` → PASS。

- [x] **Step 5: 给 run-p1.sh 加开关（仓库外）** — `ad66b1c`

`P1_DISPLAY=${P1_DISPLAY:-default}`；在 patch 链里，stable 时在 `remote-login.py` 之前加 `python3 -I tools/disk/display-stable.py "$m"`；summary 写 `display=$P1_DISPLAY`。
创建 `/home/solar/beringia-work/p1/run-p1-display-stable.sh`：`export P1_DISPLAY=stable` 后 exec run-p1.sh。

- [x] **Step 6: 跑 A/B 的 stable 侧** — `ad66b1c`

Run: `scripts/run/boot-visual.sh /home/solar/beringia-work/p1/run-p1-display-stable.sh 330`
Expected: run rc=0；capture + fb 序列 + trace 齐全。
Run: `python3 -I tests/gpu/boot_ui_check.py <out>` → 记录 PASS/FAIL。
核对桌面模式：run 的 `guest-diag.log`（`system_profiler SPDisplaysDataType`）显示 1280x800，且桌面帧几何 1280x800。

- [x] **Step 7: 记录 A/B 并提交** — `ad66b1c`

把两次时间线（baseline=Task 3、stable=本任务）与 checker verdict 追加进 `docs/research/2026-12-06-boot-presentation-trace.md`（或独立小节）。提交：
```bash
git add tools/disk/display-stable.py tests/tools/test_display_stable.py docs/research/2026-12-06-boot-presentation-trace.md
git commit -m "feat(disk): a stable display configuration for the boot A/B"
```

### Task 5: 决策 +（通过时）默认化

**Files:**
- Modify: `docs/current-issues.md`（boot 行）
- Create: `docs/research/2026-12-06-boot-presentation-decision.md`
- Modify（仓库外）: `/home/solar/beringia-work/p1/run-p1.sh`（仅 PASS 分支：默认 patch 链加 display-stable）

**Interfaces:**
- Consumes: Task 4 的 checker verdict 与 A/B 时间线。
- Produces: 决策文档（两个分支都要）+ current-issues 更新；PASS 时默认化并两次 boot 验收。

- [ ] **Step 1（PASS 分支）: 默认化并两次验收**

在 run-p1.sh 默认 patch 链里加 `display-stable.py`；连续跑两次 `scripts/run/boot-visual.sh`（不带 P1_DISPLAY 覆盖）；两次 `boot_ui_check` 都须 PASS；每次核对桌面模式。
Expected: 2/2 PASS。

- [x] **Step 2（FAIL 分支）: 记录证据** — `ad66b1c`

写 `docs/research/2026-12-06-boot-presentation-decision.md`：trace 的换面事实（时刻/旧新 sid）、同刻 guest 事件、checker 的 gap、为何抑制重配置未恢复启动 UI；next 指向 WindowServer 对重配置的重绘/表面延续（后续 plan）。

- [x] **Step 3: 更新 current-issues 并提交** — `ad66b1c`

boot 行补：修复状态（PASS：display-stable 默认 + 两次验收；FAIL：证据与下一目标）。提交：
```bash
git add docs/current-issues.md docs/research/2026-12-06-boot-presentation-decision.md
git commit -m "docs: the boot UI continuity decision"
```

## 附：本计划完成时应当为真

- 一个可复跑的 oracle（boot_ui_check）与一个可复跑的呈现面 trace（gpud env + parser）；
- 证据文档能回答"呈现面在何时换成哪块、为什么启动 UI 不再出现"；
- 若 display-stable 有效：默认开机配置下连续两次 boot 的 viewer 序列无 >5 s 空白，桌面模式不变；
- 若无效：决策文档给出后续 plan 的精确输入（换面事件与 WindowServer 重配置的对齐证据），本计划不以 viewer 兜底冒充修复。
