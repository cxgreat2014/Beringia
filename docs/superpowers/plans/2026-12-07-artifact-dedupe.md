<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 截图与日志符号的去重存储 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 截图改为无损 PNG，内容相同的帧只存一份；每个 run 里那份相同的日志符号文件（logarchive 的 `uuidtext`/`dsc`）只存一份。新产生的和已有的都这样处理，范围包括 C:、WSL 和 E:。

**Architecture:**
- 生产端直接写 PNG，并记一份逐帧清单 `frames.tsv`：与上一帧像素完全相同的帧只记一行，不再存文件。读截图的工具同时认 PNG 和清单。
- 已有的截图用一个迁移工具逐张转换：先核对像素一致，再删原 BMP/raw；完全相同的帧只留一份。
- `uuidtext`/`dsc` 进按内容哈希的共享存储，run 里只留引用；解码统一日志时，在临时目录里拼出完整的 logarchive。

**Tech Stack:** C（gpud、viewer-dump），Python 3 标准库（zlib 写和读 PNG，hashlib），bash，PowerShell 5.1。

**Spec:** 用户 2026-12-07 的决定（AskUserQuestion 原话）：
- “生产端+存量都改 (推荐)”；
- “PNG (推荐)”；
- 日志符号“一起做 (推荐)”；
- 范围“全部一起做”。

依据的实测见 `r0/scratchpad/sdd/2026-12-06-project-consolidation/progress.md`：
- 黑屏样本 518 张 BMP，共 1.63 GiB，按内容去重后 360 张；无损压缩后每帧 4.1 MB → 0.005–0.09 MB；
- C: 的 `boot-visual` 5.54 GiB，WSL 证据 1.72 GiB，C: 各 run 0.39 GiB；
- 每个 P1 run 都带一份 165 MB 的 `macos-logs/logarchive/dsc/B6C58…`。

## Global Constraints
- **无损**：
  - PNG 解码后的每个像素（含 alpha 字节）必须和原 BMP/raw 完全一致；行序（BMP 是自下而上）和通道顺序（BGRA 转 RGBA）要按图像语义还原，不能按字节照搬。
  - `uuidtext`/`dsc` 按字节核对 SHA-256。
- **先核对再删**：每个原文件都要先核对，确认转换结果或共享副本一致，才能删。核对不通过的文件保持原样，记录下来。
- **E:**：USB exFAT 盘，12-07 16:59 蓝屏时正在对它做大批量读，原因未核实。
  - 一次只处理一个文件；
  - 出现 I/O 错误，这个文件就停下不动；连续两次 I/O 错误，就停掉整批，然后报告。
  - 和其他任务并行时也遵守这一条（用户选了“全部一起做”）。
- **文档里的文件名引用**：按名字引用截图的地方（如 `cap-<ms>.bmp`）要同步改，或者通过 `frames.tsv` 能找到新文件。用 `check_evidence.py` 验证。
- 仓库里不放截图、日志或 Apple 二进制。提交按文件名 `git add`，以 solar 身份，**不得有任何 Claude/Anthropic 协作行**。
- 根治：生产端必须改，不能只靠事后转换。旧的 BMP 写法和相关说明一并删除。

## Review Focus
1. **PNG 像素是否一致**：32 bpp 的 BMP，行序自下而上，alpha 可能全为 0。转换后逐像素比对，任何一种组合都不能出错。
2. **`frames.tsv` 的重复帧**：时间轴上被省略的帧要能还原，`boot_ui_check.py` 的分类和计数与改造前一致。
3. **日志解码一致**：`uuidtext` 改成引用之后，同一个 run 解码出的 JSON 与改造前逐行一致。
4. **迁移中断后能续做**：迁移工具做到一半被中断，重跑时不会重复删除，也不会丢文件。
5. **E: 上的 I/O 错误**：按上面的规则停下，原文件不变。

---

### Task 1: 生产端写 PNG，并记逐帧清单
**Files:**
- 修改：`gpu/remote/present_dump.{c,h}`、`tools/viewer/viewer-dump.c`、`gpu/remote/gpud.c` 的说明、`tools/debug/boot-visual.ps1`、`scripts/run/boot-visual.sh`、`tests/e2e/fbcheck.py`（不再写 `.raw`，像素核对改为读 PNG）。
- 测试：`tests/gpu/present-dump.c`、`tests/tools/test_viewer_dump.py`，以及新写的 PNG 编码自检。

- [ ] 写测试，先看它失败：
  - 写出的是 PNG，解码后逐像素等于输入缓冲，覆盖行序、BGRA、alpha 三种情况；
  - 与上一帧相同时不写文件，`frames.tsv` 里多一行；
  - 文件名的形式保持不变，只把扩展名改为 `.png`。
- [ ] 实现：
  - 无损 PNG 编码器：zlib，8 位 RGBA，过滤器自选，测试只看解码结果；
  - 重复帧判定：按像素哈希；
  - `frames.tsv` 的列：时间、文件名或 `=prev`、像素 SHA-256、宽、高。
- [ ] 跑测试，确认通过。提交：`fix(gpu,viewer): screenshots are lossless PNG and a repeated frame is a line, not a file`。

### Task 2: 读截图的工具认 PNG 和清单
**Files:**
- 修改：`tests/gpu/boot_ui_check.py`、`tools/input/viewer.py`、`gpu/remote/scripts/snap2png.py`，以及 grep 找到的其他读 `.bmp`/`.raw` 的地方。
- 测试：`tests/tools/test_boot_ui_check.py`，以及其他相关测试。

- [ ] 测试：
  - PNG 加 `frames.tsv` 的目录，与等价的 BMP 目录，分类和计数完全相同；
  - 旧的 BMP 目录仍能读，因为迁移前的目录要可读。
- [ ] 实现：只用标准库 zlib 解码 PNG（只需支持我们写出的格式，外加 fbshot 的 PNG）。提交。

### Task 3: 迁移已有截图（C:、WSL、E:）
**Files:**
- 新建：`tools/archive/shots_to_png.py` 和 `tests/tools/test_shots_to_png.py`。
- 文档：引用了截图文件名的文档，按 `frames.tsv` 更新。

- [ ] 测试：
  - 逐张转换并核对像素；
  - 完全相同的帧只留一份，并写进 `frames.tsv`；
  - 中断后重跑能续做；
  - 默认干跑，`--apply` 才动手；
  - 核对不通过的文件保持原样。
- [ ] 依次在下面四处运行，每处记下转换前后的字节数和失败清单：
  - C: `xnu-work\boot-visual\`（Windows 侧用 Python，原生 I/O）；
  - C: 的 run 目录；
  - WSL 证据 `/home/solar/beringia-work/evidence/`；
  - E: 归档的 run 和 `boot-visual`（按 E: 规则）。
- [ ] 12-06 的 13 个 `boot-visual` 目录，用户已决定挪到 E:。先在 C: 上转换成 PNG，再挪到 `E:\beringia-archive\boot-visual\`：复制、核对、删源。
- [ ] 提交：`tools: old screenshots become lossless PNG, each distinct frame once`，连同文档引用的更新。

### Task 4: `uuidtext`/`dsc` 按内容共享
**Files:**
- 修改：`tools/debug/harvest.sh`；解码时拼装 logarchive，放在 harvest 和解码调用的地方。
- 新建：`tools/archive/logarchive_cas.py` 和它的测试。

- [ ] 先读清楚：harvest 怎样复制 `uuidtext`，`$BERINGIA_UNIFIEDLOG` 怎样读 logarchive，以及它对路径和目录布局有什么要求。
- [ ] 设计：
  - 共享存储放在同一块盘上：C: 的 run 用 `xnu-work\shared\uuidtext\<sha256>`，E: 用 `E:\beringia-archive\shared\uuidtext\<sha256>`；
  - run 里留 `logarchive/uuidtext.refs`，每行是相对路径和 sha256；
  - 解码时在临时目录里用符号链接或复制拼出完整布局。
- [ ] 测试：
  - 同一个 run 在改造前后解码出的 JSON 逐行一致；
  - 新 run 不再复制已经在存储里的文件；
  - 缺失的哈希要报错，不能静默。
- [ ] 迁移已有 run：C: 和 E:，先核对哈希再换成引用。记下腾出的字节数。提交。

### Task 5: 文档与收尾
- [ ] `docs/usage.md`、`docs/debugging.md`、`tools/README.md`：讲清楚截图的格式、`frames.tsv` 和共享存储。
- [ ] 研究记录：`docs/research/2026-12-07-cleanup-record.md` 加一节，写各处转换前后的字节数和失败清单。
- [ ] `docs/superpowers/plans/INDEX.md` 改状态。
- [ ] 跑检查器，结果应为 DANGLING 0。提交。
