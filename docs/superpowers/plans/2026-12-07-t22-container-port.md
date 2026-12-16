<!-- SPDX-License-Identifier: GPL-2.0-only -->
# T22 容器镜像移植：4 卷 APFS 容器从 rescue 分支回到 work-144hz，并在当前栈上重新验证 Implementation Plan

> **状态：superseded**（2026-12-07）。这份计划没有执行过，已由 [2026-12-07-system-image-root-fix.md](2026-12-07-system-image-root-fix.md) 取代：后者不止移植和验证，而是把容器设为唯一的 golden，并删掉每次 run 的修补。

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把 T22 的 4 卷 APFS 容器镜像工作从 `rescue/image-20261206/wip` 移植到 work-144hz，用修正版 mkapfs 补丁在当前栈上重新构建，并用 e2e 重新验证。T22 曾经做到的是：一个容器、一个卷组（System 加 Data）、Preboot 和 VM，Safari 直接建在镜像里，挂载卷时 mds 不再崩溃。

**Architecture:**
- **只移 T22 本身。** rescue 的 wip 提交（`2b2a81d`）是 `/home/solar/wt/image` 在 `69ded26` 上的全部未提交改动。其中 T22 的部分（容器构建、挂载、检查，以及消费容器的脚本）逐块移植；同一个提交里混着的非 T22 改动不移，例如 viewer 的 FPS 显示、Chrome omnibox 设置、图标缓存开关。
- **基底与冲突面。** `69ded26` 和 work-144hz 在 patch-id 上等价（`git cherry work-144hz 69ded26`：0 个 `+`、100 个 `-`），所以不缺前置提交。冲突只出在 10 个已在 work-144hz 上改过的文件。
- **镜像是构建产物，不进 git。** 新镜像建成 `assets/25A353/system.container-20261207.img`，不覆盖 12-03 那份带 immutable 标志的镜像。是否把它设为默认 golden，由用户决定，不在本计划范围内。

**Tech Stack:** bash、Python 3 标准库、apfsprogs v0.2.1（`3721463`）加 `tools/disk/apfsprogs/*.patch`、linux-apfs-rw、runq（`r0/runq.sh`）、`tests/disk/container.sh`、`tests/e2e/chrome-desktop.sh`。

**Spec:** 没有单独的 spec。依据是下面“依据”一节，即 2026-12-07 对 rescue 分支和原始作业日志的复核，以及 rescue 版的 `docs/adr/0011-apfs-container-image.md`：用 `git show rescue/image-20261206/wip:docs/adr/0011-apfs-container-image.md` 读取。注意：rescue 版 ADR 是先前 agent 写的，只作为待核对的说法，不能当作结论。

## 依据（2026-12-07 已核实）

1. **来源。**
   - `rescue/image-20261206/wip` = `2b2a81d`，父提交是 `69ded26`，改了 26 个文件。
   - `git cherry work-144hz 69ded26`：0 个独有提交，100 个等价提交。
2. **12-03 的验证结果**，来自原始作业日志 `/home/solar/beringia-work/runq/logs/20261203-174937-image-t22-validate7c-290105.log`；run 目录 `20261203-180149` 已经不存在：
   - `tests/disk/container.sh`：17 项 PASS，`failed 0`。其中 layout 一项写着 “system inodes from 0x0FFFFFFF00000010”。
   - 构建出的容器有 4 个卷：System 和 Data 在同一卷组，另有 Preboot 和 VM。
   - e2e（run `20261203-180149`，树 `69ded26`）：`passed 21, failed 0, known 0`。包括 desktop-drawn、chrome-*、`safari-loads-page`（`Safari/605.1.15`）、`apps-open`、`windows-share` 和 clean-halt。
   - 挂着 Windows 共享时：`mds crash reports: 0`，`MDSDiskStorePolicy.m:608 assertions: 0`。
3. **补丁有两个版本。**
   - wip 树里的 `tools/disk/apfsprogs/0001-mkapfs-several-volumes-with-roles-and-a-volume-group.patch` 让卷组 System 卷的 inode 从 `0x0FFFFFFF00000010` 起步。
   - `D:\beringia-backup-20261206\wt-leftovers\` 里的旧克隆提交 `58fdf52` 用的是 `APFS_UNIFIED_ID_SPACE_MARK`，会让 Finder 的 firmlink 解析失败。
   - 只用 wip 树里的那一版。
4. **冲突面**：把 work-144hz 和 `69ded26` 对比：
   - **wip 新增、work-144hz 上没有的**：
     - `tools/disk/apfsprogs/0001-*.patch`
     - `tools/disk/build-apfsprogs.sh`、`build-container.sh`、`container-mount.sh`
     - `tools/disk/apfs-volumes.py`、`apfs-inode-flags.py`、`apfs-xattr-flags.py`
     - `tests/disk/container.sh`、`tests/e2e/developer-tools.sh`
   - **work-144hz 上没改过的，可以直接取 wip 版本，但仍要逐块判断是否属于 T22**：
     - `docs/adr/0011-apfs-container-image.md`、`tests/e2e/chrome-desktop.sh`
     - `tools/debug/harvest.sh`、`tools/debug/run-files.sh`
     - `tools/disk/gui-user.py`、`tools/disk/icon-caches.sh`、`tools/disk/launchd-disabled.py`
   - **work-144hz 上改过的，要合并**：
     - `docs/current-issues.md`、`docs/usage.md`
     - `scripts/lib/env.sh`、`scripts/run/chrome-demo.sh`、`scripts/run/experiment.sh`
     - `tests/README.md`、`tools/README.md`、`tools/disk/README.md`
     - `tools/disk/hosted-settings.py`、`tools/viewer/viewer.c`
5. **现存资产。**
   - `/home/solar/beringia-work/assets/25A353/system.container.img`：12-03 18:00 构建，40 GiB，带 `chattr +i`。
   - 同目录还有 `system.cryptex.img`，是当前的单卷 golden。
   - `/home/solar/beringia-work/deps/apfsprogs-v0.2.1`：v0.2.1 的本地克隆，提交 `3721463`。
   - gpu-main 的 `local.env:34` 已经设了 `BERINGIA_APP_CRYPTEX`。
   - `/home` 剩余 536 GB。
6. **已知风险。** rescue 版 `docs/current-issues.md` 记录：同一个容器的两个卷同时以读写方式挂载时，linux-apfs-rw 会 oops，并把整台机器的 writeback 卡死，必须重启 WSL。`container-mount.sh` 的设计是只读写挂 Data 卷。
7. **WSL 不能直连 github.com**（见记忆 push-and-network-path）。`build-apfsprogs.sh` 默认从 `APFSPROGS_GIT=https://github.com/eafer/apfsprogs.git` 克隆。

## Global Constraints

- **提交**：只做本地提交，不 push。以 solar 用户执行 git，提交信息用 `type(scope): …` 风格，按文件名 `git add`。gpu-main 里不属于本任务的未提交改动不碰。
- **仓库禁入**：不把 Apple 二进制、反编译伪代码、镜像、构建产物或 run 输出放进仓库。apfsprogs 补丁是 GPL-2.0 的源码补丁，可以入库。
- **只移 T22**：每个移植的改动块都必须是“构建、挂载、检查 4 卷容器，或者为了消费容器而改的脚本”。其他块留在 rescue 分支，并在研究文档的“未移植”表里逐条列出。
- **机器操作排队**：容器构建、`tests/disk/container.sh`、任何以读写方式挂载 APFS 的操作、e2e，一律经 `r0/runq.sh` 排队执行（构建和测试用 `--class bg`，启动 macOS 的用 run 类）。永远不同时以读写方式挂载同一个容器的两个卷。
- **不覆盖旧镜像**：12-03 的 `system.container.img` 和 `system.cryptex.img` 原样保留。
- **文档措辞**：状态陈述必须引用现存证据（run id、commit、file:line），否则写“未核实”。rescue 版 ADR 里的说法要核实后才能写成事实。
- **禁止事项**：不改 `.wslconfig`，不重编 WSL 内核。WSL 重启不需要事先请示，但事后要报告。

## Review Focus

1. **单卷 golden 必须照常可用。** `container-mount.sh` 替换了 `experiment.sh`、`harvest.sh`、`run-files.sh`、`chrome-desktop.sh` 里的直接挂载。对单卷镜像，它必须表现得和原来一样：挂上就能看到 `/System/Library`。由 Task 2 的双镜像挂载测试覆盖。
2. **不得同时读写挂载两个卷。** `container-mount.sh -o readwrite` 只能读写挂 Data 卷，System 卷必须只读。由 Task 2 的测试覆盖：对容器读写挂载后，`/proc/mounts` 里只有一个以 rw 挂载的 vol。
3. **离线构建 apfsprogs。** github 不可达时，`build-apfsprogs.sh` 必须能从本地镜像构建。由 Task 3 Step 1 覆盖：设 `APFSPROGS_GIT=/home/solar/beringia-work/deps/apfsprogs-v0.2.1` 后构建成功，并且 `mkapfs -h` 里有 `-V`。
4. **输出已存在时拒绝构建。** 如果目标镜像已经存在，`build-container.sh` 必须拒绝执行，不能覆盖。由 Task 3 Step 2 覆盖：先对已有的 12-03 镜像路径跑一次，预期得到 “exists” 并以非 0 退出。
5. **非 T22 改动不得夹带。** viewer.c、hosted-settings.py 和 icon-caches.sh 的非 T22 块都不移。由 Task 1 和 Task 2 的块分类表覆盖，审查逐块核对。

---

### Task 1: 移植 T22 的构建与检查工具（离线，无需启动）

**Files:**
- Create（取 wip 的版本）：
  - `tools/disk/apfsprogs/0001-mkapfs-several-volumes-with-roles-and-a-volume-group.patch`
  - `tools/disk/build-apfsprogs.sh`、`tools/disk/build-container.sh`、`tools/disk/container-mount.sh`
  - `tools/disk/apfs-volumes.py`、`tools/disk/apfs-inode-flags.py`、`tools/disk/apfs-xattr-flags.py`
  - `tests/disk/container.sh`
- Modify：
  - `scripts/lib/env.sh`：只加 wip 的 3 行，即 `APFSPROGS_GIT`、`APFSPROGS_COMMIT`、`BERINGIA_APFSPROGS`；
  - `docs/adr/0011-apfs-container-image.md`：取 wip 版本，但其中的状态陈述按 Global Constraints 核实，核实不了的写“未核实”；
  - `tools/disk/README.md`、`tools/README.md`、`tests/README.md`：只合并 T22 的行。
- Create：`docs/research/2026-12-07-t22-port.md`，内容是块分类表和未移植清单。

**Interfaces:**
- Produces（供 Task 2–4 使用）：
  - `tools/disk/container-mount.sh [-o ro|readwrite] IMAGE MOUNTPOINT` 和 `tools/disk/container-mount.sh -u MOUNTPOINT`，用法以 wip 文件头为准；
  - `tools/disk/build-apfsprogs.sh`；
  - `tools/disk/build-container.sh [--size SIZE] SOURCE_IMAGE OUTPUT_IMAGE`（需 root）；
  - `tests/disk/container.sh`（需 root，PASS 或 FAIL 逐行输出，末行 `failed N`）。

- [ ] **Step 1：块分类。**
  - 对 wip 的 26 个文件，逐个看 `git diff 69ded26 rescue/image-20261206/wip -- <file>` 的每个改动块，判定是不是 T22。
  - T22 的判据：块里涉及 container、`container-mount.sh`、`BERINGIA_SYSTEM_ROOT`、APFSPROGS、卷组或 Data 卷、firmlink、`system.container.img`，或者 mds 那一行。
  - 结果写进 `docs/research/2026-12-07-t22-port.md` 的表格，列为：文件 · 块（hunk 头）· T22 是/否 · 去向（本计划哪个 Task / 留在 rescue）。
  - `tests/e2e/developer-tools.sh` 也要判定：读它的文件头，看它是否依赖容器。
- [ ] **Step 2：拷入新增文件，合并 env.sh 和三个 README 的 T22 行，ADR 0011 取 wip 版本并按依据核实。**
  - 文件用 `git show rescue/image-20261206/wip:<path>` 取出，保持原有的可执行位：`git ls-tree` 显示 `100755` 的文件，装成 755。
- [ ] **Step 3：离线检查。**
  - `bash -n` 每个新 `.sh`；
  - `python3 -m py_compile` 每个新 `.py`；
  - 本机若有 shellcheck，对新 `.sh` 跑一遍，结果写进报告；
  - 预期全部通过。
- [ ] **Step 4：Commit**：`git commit -m "feat(disk): the T22 container tools (multi-volume mkapfs patch, container build, mount and checks) from the rescued image tree"`

### Task 2: 移植容器的使用方（脚本改用 container-mount.sh），并验证两种镜像都能挂载

**Files:**
- Modify（只取 T22 的块，按 Task 1 的分类表）：
  - 直接取 wip 版本的 T22 块：`scripts/run/experiment.sh`、`tests/e2e/chrome-desktop.sh`、`tools/debug/harvest.sh`、`tools/debug/run-files.sh`、`tools/disk/gui-user.py`、`tools/disk/launchd-disabled.py`；
  - 需要合并的：`scripts/run/chrome-demo.sh` 里以容器作 golden 的部分、`docs/usage.md` 里的容器一节。
- Test：一个排队执行的作业，脚本放证据目录，不进 git。

**Interfaces:**
- Consumes：Task 1 的 `container-mount.sh`。

- [ ] **Step 1：移入使用方的 T22 块。** 遇到冲突就按“work-144hz 现有行为加上 T22 的挂载方式”合并，每处冲突都记进研究文档。
- [ ] **Step 2：双镜像挂载测试**，以 root 作为 runq bg 作业执行，镜像都只读：
  - `container-mount.sh -o ro <system.cryptex.img> M`：`M/System/Library` 存在，然后 `container-mount.sh -u M`。
  - `container-mount.sh -o ro <12-03 的 system.container.img> M`：`M/System/Library` 存在，`M/System/Volumes/Data` 是挂载点，并且 `/proc/mounts` 里能看到 `vol=1`。之后卸载。
  - 读写测试不要用 12-03 的镜像，它是 immutable 的。改用 Task 1 的 `tests/disk/container.sh` 自带的临时容器；如果 container.sh 没有覆盖“读写挂载时只有 Data 卷是 rw”，就在研究文档里记为待测，留到 Task 3 用新镜像的一份拷贝来测。
  - 预期：两种镜像都能挂载，卸载干净，dmesg 里没有 `BUG` 或 `Oops`。
- [ ] **Step 3：单卷回归。** 用 `tools/debug/run-files.sh` 对基线 run `20261207-012709` 的 golden（单卷）读一个文件，预期结果和移植前一致。
- [ ] **Step 4：Commit**：`git commit -m "feat(run): experiment, harvest, run-files and the e2e mount a container's Data volume over the firmlinks"`

### Task 3: 构建 apfsprogs 和新容器镜像，跑 container.sh

**Files:**
- 产物：`$BERINGIA_APFSPROGS`（`deps/apfsprogs`），以及 `assets/25A353/system.container-20261207.img`。都不进 git。
- 证据：`/home/solar/beringia-work/evidence/t22-20261207/`。

- [ ] **Step 1：构建 apfsprogs。** 以 solar 用户执行 `APFSPROGS_GIT=/home/solar/beringia-work/deps/apfsprogs-v0.2.1 tools/disk/build-apfsprogs.sh`。
  - 如果脚本要求的是干净克隆，而 `$BERINGIA_APFSPROGS` 已经存在，按脚本说明处理，不要手工打补丁。
  - 预期：`$BERINGIA_APFSPROGS/mkapfs/mkapfs -h 2>&1 | grep -c -- '-V'` ≥ 1。
- [ ] **Step 2：拒绝覆盖。** 以 root 排队执行 `tools/disk/build-container.sh <system.cryptex.img> <12-03 的 system.container.img>`。预期输出包含 `exists`，退出码不为 0。
- [ ] **Step 3：`tests/disk/container.sh`**，以 root 排队执行。预期 17 项 PASS 加 `failed 0`，其中 layout 一行写着 `system inodes from 0x0FFFFFFF00000010`。
- [ ] **Step 4：构建新镜像。** 以 root 排队执行 `tools/disk/build-container.sh <system.cryptex.img> /home/solar/beringia-work/assets/25A353/system.container-20261207.img`，`BERINGIA_APP_CRYPTEX` 从 local.env 取。
  - 预期：apfsck 列出 4 个卷，System 和 Data 在同一卷组；最后输出 `==> built`。
  - 完整日志存进证据目录。
- [ ] **Step 5：读写挂载检查**（Review Focus 2）。在新镜像的一份 reflink 或稀疏拷贝上执行 `container-mount.sh -o readwrite`，预期 `/proc/mounts` 里只有一个 rw 的 apfs 挂载，而且是 `vol=1`。之后卸载，并删掉这份拷贝。
- 这个 Task 只产出证据，不改代码，所以没有 commit。有代码改动的话归入 Task 1 或 Task 2 的修复轮。

### Task 4: 当前栈上的 e2e 验证与记录

**Files:**
- Modify：`docs/research/2026-12-07-t22-port.md`，加验证结果；
- Modify：`docs/adr/0011-apfs-container-image.md` 的状态行；
- Modify：`docs/current-issues.md` 的 mds 一行，引用新 run；
- Modify：`docs/superpowers/plans/INDEX.md` 里本计划那一行。

- [ ] **Step 1：测试用 SSH key。** 在 `/home/solar/beringia-work/keys/e2e_ed25519` 生成一把新的 ed25519 key，权限 600，不进仓库，也不复制到别处。`chrome-demo.sh` 每次 run 都会安装它的公钥。
- [ ] **Step 2：e2e。** 用 runq 提交：
  `env BERINGIA_NO_BUILD=1 BERINGIA_CHROME_GOLDEN=/home/solar/beringia-work/assets/25A353/system.container-20261207.img BERINGIA_SSH_KEY=/home/solar/beringia-work/keys/e2e_ed25519 tests/e2e/chrome-desktop.sh`
  - 用作业日志里记下的 `BERINGIA_CHROME_GOLDEN` 实际值，确认 golden 确实是新镜像。
  - 预期 `safari-loads-page`、`windows-share`、`apps-open` 都是 PASS，mds 没有崩溃循环。
  - 有失败就原样记录，不为了通过去改代码；失败的原因另写计划。
- [ ] **Step 3：单卷对照。** 用同一把 key、单卷 golden（默认）再跑一次 e2e。这样 Safari 和共享两项在两种镜像下各有一个结果。
- [ ] **Step 4：记录。**
  - 研究文档写入两次 run 的 `result.txt` 原样行、mds 崩溃数（来自 e2e 的 crash-reports 项和统一日志里 `MDSDiskStorePolicy.m:608` 的计数），以及与 12-03 结果的差异。
  - ADR 0011 的状态行改成与证据一致。
  - current-issues 的 mds 一行引用新 run。
  - 在 INDEX 里登记：“是否把容器设为默认 golden”待用户决定。
- [ ] **Step 5：Commit**：`git commit -m "docs: T22 container re-validated on the current stack; ADR 0011 status and the mds row follow the runs"`
