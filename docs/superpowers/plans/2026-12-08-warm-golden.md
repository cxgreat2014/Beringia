<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 热 golden：首次开机和首次登录放到镜像构建期 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 每个 run 都从“已经开过机、登录过”的系统状态启动。登录后大约 27 s 的黑屏，以及首次登录的各项重建工作，不再每次开机重复。

**Architecture:**
- 现在的 golden 由 `tools/disk/build-container.sh` 离线拼出来，从没启动过。账户又是每个 run 的镜像补丁里由 `gui-user.py` 新建的。所以每次开机都是首次开机加首次登录。
- 新的做法：
  1. 账户和托管设置在构建期写进镜像；
  2. 构建的最后一步用整份可写副本启动一次，等首次登录的工作收尾；
  3. 有序关机，清掉这一次的日志；
  4. 封存为 golden。
- 每个 run 的补丁只剩随提交变化的 GPU bundle 和测试探针。

**Tech Stack:** bash（构建和 run 脚本）、Python 3 标准库（镜像工具、时间线检查、测试）。

**Spec:** 研究记录 [../../research/2026-12-08-first-login-black-screen.md](../../research/2026-12-08-first-login-black-screen.md)。同一块盘连续开两次，冷 run `20261208-025945`，热 run `20261208-030415`：

| | 冷 | 热 |
|---|---|---|
| UserAccountUpdater | 运行 29.6 s | 完全不运行 |
| 会话开始到 Dock | 31.5 s | 1.5 s |
| 没有新画面的那一段 | 27 s | 不到 2 s |

用户 2026-12-08 的要求：先查清根因，再做计划；排序上客户路径优先。

## Global Constraints
- **根治在构建期**：不在每个 run 里伪造“已登录”的状态，例如逐个写 UAU、LaunchServices、钥匙串的标记。状态由 macOS 自己在一次真实的开机里生成。
- **每个 run 的日志只属于自己**：封存之前必须清掉预热这一次的统一日志、launchd 日志和崩溃报告（`tools/debug/harvest.sh --clear`）。对新 golden 的第一个 run 做 harvest，结果里不得出现预热那次的 boot_uuid。
- **可追溯**：golden 旁边留一份 provenance 文件，写明冷镜像的 sha256、预热 run 的 id、仓库提交、预热时长和收尾判据的读数。golden 仍然 `chattr +i`。
- **不绕过门控**：预热那次开机用和客户入口相同的启动参数和 GPU 路径，要有实时 viewer。
- 涉及 macOS 行为的判断，要有日志原文或源码的 file:line；没有的写“未核实”。
- 提交按文件名 `git add`，以 solar 身份，**不得有任何 Claude/Anthropic 协作行**。run 走 `r0/runq.sh`，实验记进 `r0/experiments.tsv`。

## Review Focus
1. **预热之后再由 linux-apfs-rw 写这块盘**：每个 run 仍要把 GPU bundle 和探针写进 Data 卷，而这个卷已经被 macOS 的 apfs.kext 写过。写完要 `apfsck` 干净，下一次开机要正常。已有一个未决问题：linux-apfs-rw 读某些压缩文件会 oops。
2. **机器身份**：平台 UUID 来自 loader 的 `system-id`（`loader/boot.c:142-158`）。它在各个 run 之间、两个实例之间是否不变，决定了 ByHost 首选项和钥匙串能不能复用。
3. **收尾判据**：封存得太早，首次开机的工作会留到每个 run；等得太久，构建就太慢。判据要可测量，并且有上限。
4. **时间跳变**：golden 是某一天预热的，以后每次开机日期都更晚。按日期触发的后台任务会不会每次开机重跑，要量。
5. **两个实例共用一个热 golden**：身份相同时，两个实例同时登录有没有冲突。

---

### Task 1：把四个未知数量清楚（实验，不改产品代码）
- [ ] **重复冷热对比**：
  - 在安静的主机上再做两对（`r0/scratchpad/sdd/2026-12-08-investigations/boot/warm-boot-job.sh`，修掉它热启动 harvest 的那个错）；
  - 打开 viewer 的帧 dump（`BERINGIA_VIEWER_DUMP`、`BERINGIA_VIEWER_DUMP_MS=250`），留下屏幕证据；
  - 三对的数字进研究记录。
- [ ] **预热之后再写盘**：
  - 在热的那块盘上，用显示路径验收测试现在的补丁步骤（`copy-into.py` 拷 bundle、`probe-daemon.py` 写一个探针），经 `tools/disk/container-mount.sh` 写入；
  - 然后 `apfsck`，再开第三次机，确认 bundle 被加载（插件日志 `XnuCpuMetal` 行数大于 0）、探针启动。
  - 失败就原样记录。这一条决定 Task 2 里 bundle 怎么送进 guest。
- [ ] **机器身份**：
  - 读 `loader/boot.c:142-158`，以及 `system-id` 的来源；
  - 比较两个 run 的统一日志里的 IOPlatformUUID；
  - 写明它是不是常量，实例 1 是否相同。
- [ ] **收尾要多久**：
  - 首次开机之后，loader 的每 CPU idle 占比（`stats_secs` 的统计行）什么时候稳定在 85% 以上；
  - gui 域什么时候 `exiting ondemand mode`；
  - `iconservicesagent` 什么时候安静；
  - 给出判据和上限。
- [ ] 结果写进研究记录，提交。有需要用户拍板的（例如 bundle 的送达方式要变），交控制者 ask。

### Task 2：`tools/disk/warm-golden.sh`，以及构建流程
**Files:**
- 新建：`tools/disk/warm-golden.sh`、`tests/disk/warm-golden.sh` 或 `tests/tools/test_warm_golden.py`。
- 修改：`tools/disk/build-container.sh` 的头部说明（它产出的是冷镜像）、`scripts/lib/env.sh`（golden 的路径和冷镜像的路径分开）。

- [ ] 测试先行。离线检查函数对一个假的挂载树判断：
  - 账户存在；
  - 自动登录已配置；
  - provenance 文件字段齐全；
  - 统一日志目录是空的。
- [ ] 实现：
  1. 冷镜像复制成可写副本，放在 ext4 上，用 `BERINGIA_DISK_MODE=copy` 那种整份文件；
  2. 写入 `hosted-settings.py`、`core-display-prefs.py`、`display-stable.py`（按当前默认）、`gui-user.py`；
  3. 用客户入口的参数启动（复用 `scripts/run/boot.sh`、gpud、viewer）；
  4. 等到收尾判据满足，有上限；超时就失败，不封存；
  5. `scripts/run/stop.sh` 有序关机。输出不是 `XNU shut down and halted` 就失败；
  6. `harvest.sh --clear`，`apfsck`，写 provenance，移到位，`chattr +i`。
- [ ] 作为 runq 的整机作业跑一次，产出新的热 golden，放在隔离路径；共享 golden 的替换交给 Task 4。提交。

### Task 3：各入口去掉每个 run 的账户和设置补丁
**Files:**
- `tests/acceptance/display-acceptance.sh`、`tests/e2e/chrome-desktop.sh`、`scripts/run/chrome-demo.sh`、`gpu/dxg/scripts/{remote-run,ring-run,ws-metal-trial}.sh`、`tests/gpu/joint.sh`、`docs/usage.md`；
- 守卫测试 `tests/tools/test_image_patch_data_only.py`、`test_display_acceptance_image_patch.py`。

- [ ] 守卫测试先改，先看它失败：每个 run 的补丁里不再有 `gui-user.py`、`hosted-settings.py`、`core-display-prefs.py`、`display-stable.py` 的默认值。A/B 开关（`ACCEPT_DISPLAY=stable`、`ACCEPT_COREDISPLAY=iop`）仍然可以在 run 里覆盖，并写明这是覆盖。
- [ ] 各入口改完，逐个跑通：
  - 显示路径验收测试；
  - e2e（22/0）；
  - 两实例 e2e，按现在已知的失败项对照。
- [ ] 提交。

### Task 4：门控、替换共享 golden、文档
- [ ] **门控**：
  - 一个检查读 run 的统一日志，判定“不是首次登录”：没有 UserAccountUpdater 的 `was newUser: true`，会话开始到 Dock 派生不超过 5 s；
  - 时间线取法沿用开机速度计划 Task 1 的工具；
  - 接进 e2e 和显示路径验收测试的收尾检查。
  - 测试：用冷、热两个 run 的日志片段，各判一次。
- [ ] **替换共享 golden**：
  - 这一步连同根治计划 Task 9 的 SIP 标志一起生效；
  - 旧 golden 的处置按用户确认；
  - 基线 run 重新做。
- [ ] **文档**：
  - 新 ADR `docs/adr/0013-warm-golden.md`：决定、依据、provenance、何时必须重新预热（冷镜像变了，账户或设置变了）；
  - `docs/usage.md`；
  - `docs/current-issues.md` 的黑屏行按证据更新；
  - `docs/superpowers/plans/INDEX.md`。
- [ ] 检查器结果 DANGLING 0，提交。
