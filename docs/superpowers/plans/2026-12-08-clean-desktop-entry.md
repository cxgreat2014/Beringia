<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 干净的默认桌面入口 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 给用户一个默认入口：一条命令把 macOS 启动到干净的桌面，显示走 GPU 路径，画面上没有任何测试内容。viewer 的帧率叠加默认关闭。

**Architecture:**
- 新入口 `scripts/run/desktop.sh` 复用 P1 的启动配置：`beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2`、XnuCpuMetal bundle、CoreDisplay prefs、beringia-gpud、实时 viewer。只是 image patch 只写产品需要的东西。
- P1（`scripts/run/p1/run-p1.sh`）保留，定位为测试，在文档和文件头里写明。
- viewer 加 `--fps`，帧率叠加默认不画。

**Tech Stack:** bash、C（viewer）、Python（image patch 工具、测试）。

**Spec:** 用户 2026-12-07 的决定（AskUserQuestion 原话）：
- “新增干净入口 (推荐)”：入口走与 P1 相同的 GPU 显示路径，不装任何测试探针，不预授权限，不开 ssh，启动到桌面并保持运行；文档里作为默认用法；P1 保留为测试；
- FPS “默认关，--fps 打开 (推荐)”；
- 桌面小组件“保留 macOS 默认”。

调查记录：
- 截图里的测试内容来自 P1 的 image patch（`run-p1.sh:109-119`）：
  - redwindow，`tools/macos/redwindow.m:3-21`；
  - redwindow2；
  - capture-probe，`tools/macos/capture-probe.m:3-15`；
  - tcc-grant、remote-login。
- “FPS 12”来自 `tools/viewer/viewer.c:9`、`:698-705`、`:823`。

## Global Constraints
- **干净**：新入口的 image patch 不安装任何 `org.beringia.*` 探针 daemon/agent，不写 TCC，不开 Remote Login。也不写只为测试服务的东西：windowlist、redwindow、capture-probe、`xm2v-read-whole` 标记。
- **保留**：产品需要的部分照常写入：
  - GPU bundle（`copy-into.py` XnuCpuMetal）；
  - `core-display-prefs.py`；
  - `display-stable.py`，需要的话；
  - `hosted-settings.py`；
  - `gui-user.py`，账户和自动登录。

  逐项写明为什么需要，依据 P1 的注释和研究文档。不确定的标“未核实”，并说明怎么核实。
- **门控**：沿用 p1-gpu 门控，因为它们是同一套 GPU 产物；不提供绕过。
- **viewer**：只有加 `--fps` 时才画帧率叠加。依赖叠加的调用方（测试、boot-visual 的捕获分析）要显式加 `--fps`，或者证明它们不依赖叠加。
- 提交按文件名 `git add`，以 solar 身份，**不得有任何 Claude/Anthropic 协作行**。

## Review Focus
1. 新入口的 image patch 里没有任何测试内容。用一个守卫测试锁住，仿照 `tests/tools/test_image_patch_data_only.py`。
2. 关掉叠加后，现有读 viewer 捕获的工具结果不变。`boot_ui_check.py` 的分类会不会把叠加区域算进去，要逐个确认。
3. 保持运行和退出：关掉 viewer 窗口之后，run 干净地停下，GPU 守护进程和网络都要收掉，不留在 run 队列里。

---

### Task 1: viewer 的帧率叠加默认关闭
**Files:**
- 修改：`tools/viewer/viewer.c`（加 `--fps`，文件头和用法说明同步改）。
- 修改：显式需要叠加的调用方（grep 找 `beringia-viewer` 的所有调用）。
- 修改：`docs/usage.md` 里 viewer 那一节。

- [ ] 测试，先看它失败：
  - 不带 `--fps` 时，叠加区域的像素等于帧缓冲原样；
  - 带 `--fps` 时画出 “FPS N”。

  用 `tools/viewer/fbgen` 加 `--fb`/`--size` 做离线测试，或者用现有的 viewer 测试框架。
- [ ] 实现；逐个确认调用方是否需要叠加。提交：`fix(viewer): the frame-rate overlay is opt-in (--fps)`。

### Task 2: `scripts/run/desktop.sh`，干净的默认桌面
**Files:**
- 新建：`scripts/run/desktop.sh`；`tests/tools/test_desktop_entry.py`，守卫测试：image patch 里没有测试内容，并且产品项都在。
- 修改：`scripts/run/p1/run-p1.sh` 的文件头，写明它是 GPU 路径的验收测试，客户用 `desktop.sh`。
- 修改：`README.md`、`docs/usage.md`。默认用法改成 `desktop.sh`，并说明画面上是什么；P1 和 e2e 放到“测试”一节。

- [ ] 先读 `run-p1.sh`，把启动配置和测试探针分开。共用的部分如果适合抽成函数，就放进 `scripts/lib/`，避免两份复制慢慢走样；判断依据写进报告。
- [ ] 写守卫测试，先看它失败，再实现。行为：
  - 构建或门控检查；
  - 启动，并打开实时 viewer（不带 `--fps`）；
  - 保持运行，直到 viewer 窗口关闭，或者收到 `desktop.sh --stop`；
  - 然后干净地停下：`stop.sh`、gpud、网络。
- [ ] 验证 run（走 runq，`--slot whole`）：
  - 启动到桌面；
  - 截图里没有红绿测试窗口、没有权限弹窗、没有 FPS 叠加；
  - 关掉 viewer 后 run 正常结束；
  - 结果在 `r0/experiments.tsv` 追加一行。
- [ ] 提交：`feat(run): desktop.sh boots to a clean desktop on the GPU path; P1 is the test`，连同文档。
