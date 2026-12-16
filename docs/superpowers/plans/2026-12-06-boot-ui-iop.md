<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 启动 UI 的 DisplaySurfacePool 实验 Implementation Plan
**状态：** superseded，由 [2026-12-06-boot-black-screen.md](2026-12-06-boot-black-screen.md) 接手（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 验证打开 CoreDisplay 的 DisplaySurfacePool 路径（`useIOP` + `displaySurfaceUsesIOSurface`）能否让 WindowServer 从 boot 起就用 pipe 提交的那种 pooled IOSurface 作显示面，从而把启动 UI 连续呈现到桌面。

**Architecture:** 在 run-p1.sh 加 `P1_COREDISPLAY=default|iop` 开关（iop 把 `core-display-prefs.py` 的参数从 `1 0` 改为 `1 1`），用 boot-only runner（约 3 分钟/次）做 A/B；验收沿用上一计划的 oracle（`tests/gpu/boot_ui_check.py`）与呈现面时间线（`tools/debug/present_trace.py`）；结果写进新的证据文档并决定是否把 iop 设为默认。

**Tech Stack:** macOS 26 guest（25A353）、runq/experiment.sh、run-p1.sh harness、Python 3 工具、Windows PowerShell 逐秒抓 viewer 窗口。

**Spec:** `docs/research/2026-12-06-boot-presentation-decision.md`（上一阶段结论与候选排序）+ `docs/superpowers/specs/2026-12-06-boot-ui-pipe-continuity-design.md`（方案 A 的设计）

## Global Constraints

- 每次 macOS boot 必须有 live viewer（无 headless）；只用 runq/experiment.sh 启动。
- 不改 Windows 显示模式（1920x1080 桌面，2560x1440@144 活动信号）。
- 不把 Apple 二进制或 Apple 生成的伪代码放进仓库；反编译产物留在仓库外。
- 仅本地 commit，不 push；源码/构建/运行/归档四层分离；运行输出不进 git。
- DSMOS key 不读不打印（`BERINGIA_OSK_FILE` 只 stat）。
- 观测与 A/B run 用 `BERINGIA_NCPUS=4`、`P1_BOOT_ONLY=1`（boot-only：boot 到桌面、settle 20 s、stop）；A/B 期间默认显示配置（`P1_COREDISPLAY=default`，即 `core-display-prefs.py "$m" 1 0`）不得被改变，是否把 iop 设为默认只在 Task 3 决定。
- 运行输出在 `$BERINGIA_WIN_DIR/boot-visual/<ts>`（Windows 侧）。
- 上一计划（`2026-12-06-boot-ui-pipe-continuity`）的整分支最终评审必须先处理完（其 findings 可能触及 oracle/trace/harness），再执行本计划 Task 2。
- 验收只认 `tests/gpu/boot_ui_check.py` 在真实 boot 上的 PASS；不允许为通过而放宽 gap-max。

## Review Focus

- iop 预置写错域或路径（WindowServer 以 root 读 `/Library/Preferences/com.apple.CoreDisplay.plist`）——Task 1 的单元测试断言文件路径与键集合（`useIOP`、`useIOP_onNVIDIA/AMD/APV/IG`、`displaySurfaceUsesIOSurface`）。
- iop 变体让桌面起不来（WindowServer 崩溃/卡登录，已知 `system.golden.img` 的 MetalTiledBacking 先例）——Task 2 以 checker 的 desktop 帧与运行 rc 判定；无 desktop 帧即记录为回归，不继续。
- iop 开关泄漏进默认 run（默认必须仍是 `1 0`）——Task 1 校验默认 patch 字符串与 iop summary 的 `coredisplay=iop`。
- 池路径下启动画面出现新外观导致 checker 误分类——Task 2 必须读 checker 的分类转移行；若 boot 类识别失败，只在真实 capture 上按上一计划的标定方式调整，并记录。
- 一次 iop boot 不足以判定（抖动）——Task 2 结论只按“换面是否改变”定性；若介于两者之间，Task 3 增加第二次 boot 再定。

---

### Task 1: `P1_COREDISPLAY` 开关与 core-display-prefs 的 iop 回归测试

**Files:**
- Create: `tests/tools/test_core_display_prefs.py`
- Modify（仓库外）: `/home/solar/beringia-work/p1/run-p1.sh`
- Create（仓库外）: `/home/solar/beringia-work/p1/run-boot-only-iop.sh`

**Interfaces:**
- Consumes: `tools/disk/core-display-prefs.py MOUNT [GPUWRANGLER] [IOPRESENTMENT]`（`1 1` 写 `useIOP`、`useIOP_on*`、`displaySurfaceUsesIOSurface`；`1 0` 无写入）。
- Produces: 单元测试；run-p1.sh 的 `coredisplay=${P1_COREDISPLAY:-default}`；patch 链里 `core-display-prefs.py "$m" 1 $([ "$coredisplay" = iop ] && echo 1 || echo 0)`；summary 增加 `coredisplay=$coredisplay`；`run-boot-only-iop.sh`（`P1_BOOT_ONLY=1 P1_COREDISPLAY=iop`）。

- [x] **Step 1: 写失败测试** — `760ce27`

`tests/tools/test_core_display_prefs.py`（unittest 或脚本式均可，与 `tests/tools/` 现有风格一致）：
- `test_iop_writes_the_pool_keys`：临时 mnt 运行 `core-display-prefs.py MNT 1 1` → `<mnt>/Library/Preferences/com.apple.CoreDisplay.plist` 存在，含 `useIOP`、`useIOP_onNVIDIA`、`useIOP_onAMD`、`useIOP_onAPV`、`useIOP_onIG`、`displaySurfaceUsesIOSurface` 均为 True。
- `test_default_writes_nothing`：`core-display-prefs.py MNT 1 0` → 退出码 0，plist 不存在（或未含 iop 键）。
- `test_gpuwrangler_zero`：`core-display-prefs.py MNT 0 0` → `useGPUWrangler` 为 False。

- [x] **Step 2: 跑测试确认失败** — `760ce27`

Run: `python3 -I tests/tools/test_core_display_prefs.py`
Expected: 断言失败（若工具已完整实现 iop 模式，三条测试会立即通过——那是既有行为的特征化护栏，属正常；在 ledger 记一笔“工具已支持，测试为回归护栏”即可，不要为制造红色去改测试）。如失败原因不是“断言不符”，修正测试。

- [x] **Step 3: 实现（如有缺口）并跑通** — `760ce27`

若 Step 2 暴露工具缺口，最小修改 `tools/disk/core-display-prefs.py`；否则不改。
Run: `python3 -I tests/tools/test_core_display_prefs.py` → PASS。

- [x] **Step 4: 给 run-p1.sh 加开关（仓库外）** — `afb79db`

1. 开关列表加一行注释与 `coredisplay=${P1_COREDISPLAY:-default}`。
2. patch 链里 `core-display-prefs.py \"\$m\" 1 0` 改为 `core-display-prefs.py \"\$m\" 1 $([ "$coredisplay" = iop ] && echo 1 || echo 0)`（默认时展开为 `1 0`，与现在逐字节一致）。
3. summary 增加 `echo "coredisplay=$coredisplay"`。
4. 创建 `run-boot-only-iop.sh`（`cd "$(dirname "$0")"`；`export P1_BOOT_ONLY=1 P1_COREDISPLAY=iop`；`exec bash ./tcc-observe-run.sh`），并重新生成 `tcc-observe-run.sh`（gate 关闭的 sed 副本）。

- [ ] **Step 5: 验证开关不影响默认**

Run: `bash -lc 'cd /home/solar/beringia-work/p1 && grep -n "core-display-prefs" run-p1.sh tcc-observe-run.sh'`
Expected: 两处都是 `core-display-prefs.py \"\$m\" 1 $([ "$coredisplay" = iop ] && echo 1 || echo 0)`；用 `coredisplay=default` 展开的结果是 `1 0`（在 Step 3 的 shell 里 `echo` 验证一次）。

- [x] **Step 6: 提交** — `760ce27`

```bash
git add tests/tools/test_core_display_prefs.py tools/disk/core-display-prefs.py
git commit -m "test(disk): pin the CoreDisplay DisplaySurfacePool preference writes"
```

### Task 2: iop 变体的 A/B boot 与判定

**Files:**
- Consumes: `tests/gpu/boot_ui_check.py`、`tools/debug/present_trace.py`、`scripts/run/boot-visual.sh`、`run-boot-only-iop.sh`（Task 1）、上一计划的基线数据（`20261206-052328`/`052329`）。
- Produces: 一次 iop boot 的 capture 与 gpud.log；判定结果（checker PASS/FAIL、sid 时间线是否改变）。

- [x] **Step 1: 跑 iop boot** — `afb79db`

Run: `scripts/run/boot-visual.sh /home/solar/beringia-work/p1/run-boot-only-iop.sh 240`
Expected: run rc=0；capture 目录有约 230 个 `cap-*.bmp` 与 fb 帧；evidence 的 summary 记 `coredisplay=iop`、`display=default`、`boot_only` 生效。

- [x] **Step 2: oracle 与时间线** — `afb79db`

Run: `python3 -I tests/gpu/boot_ui_check.py <capture dir>`
Run: `python3 -I tools/debug/present_trace.py <evidence>/gpud.log`
Expected: 记录 verdict 与分类转移；`surfaces`/`transitions` 时间线与基线（sid 2 @14.75 s、2→3 @16.5 s、3→5 @18.7 s）对比。

- [x] **Step 3: 核验桌面未破坏** — `afb79db`

检查 capture 的 desktop 帧（1280x800、content ≥3%）与 run 的 guest-diag（若 boot-only 跳过了 SSH，则用 capture 的桌面帧与 run rc 作判据）。
Expected: 桌面正常出现；checker 有 desktop 帧；run rc=0。

- [x] **Step 4: 记录判定** — `afb79db`

把三项结果（checker verdict、sid 时间线、桌面核验）写进 `docs/research/2026-12-06-boot-ui-iop.md`（新建，引用 run id/文件名/相对秒数）。
Expected: 文档明确回答“iop 是否改变了换面/黑屏”。

### Task 3: 决策与（通过时）默认化

**Files:**
- Modify: `docs/research/2026-12-06-boot-ui-iop.md`
- Modify: `docs/current-issues.md`（boot 行）
- Modify（仓库外）: `/home/solar/beringia-work/p1/run-p1.sh`（仅 PASS 分支）

- [ ] **Step 1 (PASS 分支): 默认化并二次验收**

把默认 patch 的 `core-display-prefs` 参数改为 `1 1`（或让 `P1_COREDISPLAY` 默认 `iop`），再跑一次 `scripts/run/boot-visual.sh /home/solar/beringia-work/p1/run-boot-only.sh 240`；两次 iop boot 的 checker 都须 PASS。
Expected: 2/2 PASS；桌面正常。

- [x] **Step 2 (FAIL 分支): 记录下一步** — `afb79db`

保持默认 `1 0`；在 `2026-12-06-boot-ui-iop.md` 记录：换面是否改变、sid 时间线、以及下一步（逐帧 present trace 定位 `sid 2` 最后一次 present；kext 的 `setDisplayMode`/online 通知时序）。

- [x] **Step 3: 更新 current-issues 并提交** — `afb79db`

boot 行补 iop A/B 的结论与下一步。提交：
```bash
git add docs/research/2026-12-06-boot-ui-iop.md docs/current-issues.md
git commit -m "docs: the DisplaySurfacePool A/B for the boot UI handoff"
```
