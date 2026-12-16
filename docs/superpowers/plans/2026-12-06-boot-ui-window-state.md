<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 启动 UI 消失原因的判定：guest 侧窗口/显示状态测量 Implementation Plan
**状态：** superseded，由 [2026-12-06-boot-black-screen.md](2026-12-06-boot-black-screen.md) 接手（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用 guest 自己的状态（活动显示集、CGWindow 窗口列表、InstallerProgress 进程状态、CoreDisplay 日志、pipe 的 sid 轨迹）在换面时刻前后判定：启动 UI 的消失是**会话切换（正常）**、**WindowServer/池层面问题**，还是**显示集错误**——不再用推断替代证据。

**Architecture:** 新增一个极小的 CoreGraphics 工具 `beringia-windowlist`（活动显示列表 + 主显示 ID + 全量窗口字典），以 **gui/501 的 aqua agent** 安装进 run 镜像（GUI 访问的已证路径，不能用裸 SSH 的 session），在 ~15 s 与 ~36 s 各 kickstart 一次取快照；与 gpud 的 sid 轨迹和 viewer dump 对齐后按预先写好的三条判据下结论。CoreDisplay 伪代码里 `CGXSetDisplaySet` 与 `conn+0x9c` 只在判据不足时才走插桩（Task 4 的可行性检查先行）。

**Tech Stack:** clang-21 macOS SDK 工具链（`tools/macos/build.sh`）、`tools/disk/copy-into.py`、`tools/disk/probe-daemon.py --aqua`、短 boot（`P1_BOOT_SECONDS=40`）、SSH 诊断动作、viewer dump + `--boot-window 30`。

**Spec:** `docs/research/2026-12-06-problem-audit.md`（§1、§13）与 `docs/research/2026-12-06-display-association-boot.md`（§3）——H1 已撤回，本计划取代“connect 提前/去掉早期 open”的 A/B。

## Global Constraints

- 每次 boot 必须有 live viewer；只用 runq/experiment.sh 启动；短 boot 参数固定 `BERINGIA_NCPUS=4`、`P1_BOOT_SECONDS=40`，停机 `BERINGIA_SHUTDOWN=0`；验收 `boot_ui_check --boot-window 30`。
- 不把 Apple 二进制或 Apple 生成的伪代码放进仓库；仅本地 commit，不 push；运行输出不进 git。
- GUI 访问只能走 **gui/501 的 aqua agent**（`probe-daemon.py --aqua`）；不得用裸 SSH 的 session 直接跑 CGWindowList（它的 session 与 GUI session 不同，结果不可信）。
- 测量不改变被测行为：只新增一个读取工具与只读诊断，不改 kext、不改 WindowServer 环境；若需要插桩，先做 Task 4 的可行性检查。
- SSH 未就绪/无输出时如实记 inconclusive，不得编造窗口/显示状态。

## Review Focus

- **CGWindowList 的 session 归属**：裸 SSH 里跑工具会查错 session，必须经 gui/501 的 aqua agent（`org.beringia.windowlist`）执行并读 `/var/tmp/org.beringia.windowlist.log`。
- **启动 UI 可能不是普通 CGWindow**：InstallerProgress 用远程 Metal 设备渲染，可能不在窗口列表里；判据不能写“不在列表=没渲染”，必须同时看进程是否存活（`ps`）与显示表面内容。
- **采样时刻**：换面在 ~14–18 s，第一次快照若 SSH 未就绪会错过；15 s 动作自带轮询，34 s 动作兜底；两次快照缺一次时结论要降格。
- **显示集判定要靠 API 不靠日志**：`CGXConstructVirtualFramebuffer` 的 offline 行是虚拟集构建，不能当硬件离线；用 `CGGetActiveDisplayList`/`CGDisplayIsOnline`/`CGDisplayIsAsleep` 与主显示 ID 判定。
- **日志覆盖**：`log show` 的 tail 可能裁掉换面窗口，本计划的 CoreDisplay 日志用 `--last 90s` 全量段（不再只取尾 200）。

---

### Task 1: `beringia-windowlist` 工具与镜像安装

**Files:**
- Create: `tools/macos/windowlist.c`
- Modify（仓库外）: `/home/solar/beringia-work/p1/run-p1.sh`（patch 链与动作）
- Modify（仓库外）: 重新生成 `tcc-observe-run.sh`（`sudo -n install -m 0755`）

**Interfaces:**
- Consumes: `tools/macos/build.sh windowlist` → `$BERINGIA_BUILD/tools/macos/windowlist`（ad-hoc 签名）；`tools/disk/copy-into.py SRC DEST MOUNT`；`tools/disk/probe-daemon.py --aqua LABEL PROGRAM [args] MOUNT`。
- Produces: `/usr/local/bin/beringia-windowlist`（run 镜像内）；launch agent `org.beringia.windowlist`（gui/501），日志 `/var/tmp/org.beringia.windowlist.log`；run-p1.sh 在 `boot_seconds>0` 时额外安装该 agent。

- [x] **Step 1: 写 `tools/macos/windowlist.c`** — `bd01b3b`

程序行为（CoreGraphics/CoreFoundation，ARC 不需要）：
1. `CGGetActiveDisplayList(kCGDisplayListOptionAll, ...)`：逐个打印 display id、`CGDisplayIsOnline`、`CGDisplayIsAsleep`、`CGDisplayIsActive`、`CGDisplayIsBuiltIn`、bounds（`CGDisplayBounds`）。
2. 打印 `CGMainDisplayID()` 与其 `CGDisplayIsOnline`。
3. `CGWindowListCopyWindowInfo(kCGWindowListOptionAll, kCGNullWindowID)`：逐窗口打印 window number、owner pid、owner name、layer、bounds、alpha、isOnscreen；`--verbose` 时对整个字典 `CFShow`（这样任何 display-id 类字段也被保留，不承诺特定键存在）。
4. 每个段首打印 `date` 与 `getpid()`，方便与 sid/日志对齐。

- [x] **Step 2: 构建与静态检查** — `bd01b3b`

Run: `tools/macos/build.sh windowlist`
Expected: `$BERINGIA_BUILD/tools/macos/windowlist` 生成，编译无 `-Werror` 报错。
Run: `file $BERINGIA_BUILD/tools/macos/windowlist`
Expected: Mach-O 64-bit executable x86_64。

- [ ] **Step 3: 接入 patch 链（仓库外）**

在 run-p1.sh 的 patch 链里加（位置在 `probe-daemon.py --aqua org.beringia.redwindow` 之前；`$mac` 已是 `$BERINGIA_BUILD/tools/macos`）：
```bash
python3 -I tools/disk/copy-into.py \"$mac/windowlist\" /usr/local/bin/beringia-windowlist \"\$m\" && \
[ "$boot_seconds" -gt 0 ] && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.windowlist \"$mac/windowlist\" \"\$m\" && \
```
二进制 copy-into 对所有 run 一致（只读工具）；**agent 只在 `boot_seconds>0` 时安装**，默认 gate 的 launchd 集合不变。

- [ ] **Step 4: 重新生成 observe 副本并验证**

Run: `cd /home/solar/beringia-work/p1 && sed "s/^export BERINGIA_GATE=p1-gpu$/export BERINGIA_GATE=/" run-p1.sh > tcc-observe-run.sh.new && chmod 755 tcc-observe-run.sh.new && sudo -n install -m 0755 tcc-observe-run.sh.new tcc-observe-run.sh && rm tcc-observe-run.sh.new && bash -n run-p1.sh && bash -n tcc-observe-run.sh && grep -n "windowlist" run-p1.sh tcc-observe-run.sh`
Expected: 两文件 patch 链都有 copy-into 与 probe-daemon 两行。

- [x] **Step 5: 提交** — `bd01b3b`

```bash
git add tools/macos/windowlist.c
git commit -m "feat(macos): a window/display state probe for the boot UI question"
```

### Task 2: 两次快照的短 boot 与证据采集

**Files:**
- Create: `tools/debug/boot-window-diag.sh`
- Modify（仓库外）: run-p1.sh（动作数组）
- Consumes: Task 1 的 agent、`tools/debug/login-sample.sh`、`tools/debug/boot-display-diag.sh`。

**Interfaces:**
- Consumes: gui/501 agent `org.beringia.windowlist`；`launchctl kickstart -k gui/501/org.beringia.windowlist`。
- Produces: `$ev/window-diag-<epoch>.log`（显示列表 + 窗口列表）、`$ev/ps-installer.log`、CoreDisplay 全量段；与 gpud FRAME sid 轨迹同轮。

- [x] **Step 1: 写 `tools/debug/boot-window-diag.sh`** — `bd01b3b`

复用 `boot-display-diag.sh` 的租约轮询、askpass、boottime/stale 检查与 `timeout`：
- 取 `date +%s.%N` 作为快照名；
- `echo beringia | sudo -S launchctl kickstart -k gui/501/org.beringia.windowlist`；
- `ps -A -o pid,stat,comm | grep -iE "InstallerProgress|loginwindow|WindowServer" > $ev/ps-installer-<ts>.log`；
- 读 `/var/tmp/org.beringia.windowlist.log` 到 `$ev/window-diag-<ts>.log`；
- 另抓 `log show --last 90s --info --debug --predicate 'subsystem == "com.apple.CoreDisplay"' | tail -400` 到 `$ev/coredisplay-<ts>.log`。
- 输出以 `== snapshot <ts>` 开头；无输出时写 `no output`。

- [ ] **Step 2: 接线动作数组**

`boot_seconds>0` 时：`actions+=(--do "15:tools/debug/boot-window-diag.sh $ev" --do "34:tools/debug/boot-window-diag.sh $ev")`，保留已有的 `5:login-sample` 与 `36:boot-display-diag`（36 s 那条只取 CoreDisplay 日志，不动）。两次快照：t0+15 s 与 t0+34 s；若第一条时 SSH 未就绪，第二条兜底。
Run: `bash -n tools/debug/boot-window-diag.sh` 与 usage（无参 rc 2）。

- [ ] **Step 3: 跑短 boot**

Run: `scripts/run/boot-visual.sh /home/solar/beringia-work/p1/run-boot-30.sh 90`（后台）
Expected: evidence 里有 `window-diag-*.log`（两段显示/窗口状态）、`ps-installer-*.log`、`coredisplay-*.log`、gpud.log 与 viewer dump。

- [x] **Step 4: 提交诊断脚本** — `bd01b3b`

```bash
git add tools/debug/boot-window-diag.sh
git commit -m "feat(debug): the window/display snapshot action for the boot UI question"
```

### Task 3: 判定与记录

**Files:**
- Create: `docs/research/2026-12-06-boot-ui-window-state.md`

- [ ] **Step 1: 显示集判定**

读 `window-diag-*.log` 的活动显示列表与主显示 ID：是否在线、是否 asleep、是否 BuiltIn、个数。
Expected: 明确“硬件显示在线（>0）/虚拟集被选”之一，并与日志里的 `Display: 0x13800040 woke on GPU: APV` 对照。

- [ ] **Step 2: 启动 UI 的窗口/进程判定**

读 `ps-installer-*.log` 与窗口字典：InstallerProgress 进程是否存活；列表里有无它的窗口、owner pid、layer、onscreen、bounds。
Expected: 三选一结论并附原始行：
(a) 进程活着但列表无其窗口 → 启动 UI 不是普通 CGWindow，走直接显示面路径，需 Task 4 的池/面生命周期测量；
(b) 窗口在且 onscreen，而呈现面为黑 → WindowServer/池问题（换面与合成分离）；
(c) 无任何 onscreen 窗口且桌面未绘 → “没有可合成内容”（登录慢），不是显示 bug。

- [ ] **Step 3: 写判定文档并提交**

`docs/research/2026-12-06-boot-ui-window-state.md`：快照原始行、sid 轨迹对照、结论与边界（SSH 起点、tail 覆盖、CGWindowList 的 session 归属）。
```bash
git add docs/research/2026-12-06-boot-ui-window-state.md
git commit -m "docs: the boot UI window/display state verdict"
```

### Task 4（仅在 Task 3 证据不足时）: 池/面生命周期插桩的可行性检查

**Files:**
- Create: `tools/macos/cdtrace.c`（DYLD interpose 探针，非必做）
- Modify（仓库外）: `tools/disk/windowserver-env.py` 的调用方式（仅 Task 4）

- [ ] **Step 1: 先验证 DYLD 插入在本 guest 是否可行**

不改 WindowServer：先对 `beringia-windowlist` 自身 `DYLD_INSERT_LIBRARIES=<探针> DYLD_PRINT_LIBRARIES=1` 运行，检查探针是否被加载（`DYLD_PRINT_LIBRARIES` 输出与探针日志文件）。若被 AMFI/SIP 拒绝，Task 4 结束，改走 kext 侧 per-present client/sid 记录。
Expected: 明确“可插桩 / 不可插桩”之一，附日志。

- [ ] **Step 2: 若可行，插桩点与判据**

插桩 `_CoreDisplay_Display_GetCurrentSurface`、`_CoreDisplay_Display_GetNextSurface`、`_CoreDisplay_Display_PresentDisplaySurface`、`_CGXSetDisplaySet`、`IOFBCreateSharedCursor`：各自记录时刻、入参（display set 的 0/1）、返回表面的 `IOSurfaceGetID`、以及 conn+0x9c 的值；与 sid 轨迹对比，判定 sid 2 是销毁、保留未呈现还是正常轮换。
Expected: 得到 sid 2 的生命周期结论；若不可行，退回 kext 的 per-present client/sid 记录方案并写入下一步文档。

- [ ] **Step 3: 提交与记录**

按结果提交探针与 `docs/research/2026-12-06-boot-ui-surface-lifecycle.md`；不可行时只提交文档（含不可行的日志证据）。
