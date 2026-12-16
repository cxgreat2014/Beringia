<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 系统镜像根治：一个按 macOS 方式组织的镜像，取代每次 run 的修补 Implementation Plan
**状态：** active（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让每一个启动入口都启动同一个系统镜像：一个 APFS 容器，内含卷组（System 卷加 Data 卷）、带 App cryptex 的 Preboot 卷，以及 VM 卷，由一条命令构建出来。随后删掉每次 run 对操作系统的修补（framework links、拷入 Safari、隐藏 Preboot）、XNU 补丁 0039/0049、测试里的 `KNOWN mds-crash-loop` 例外，以及各入口自带的 golden 默认值。最后让文档讲清楚这个镜像，删掉过时的绕路说明。

**Architecture:**
- **镜像层负责操作系统。** 操作系统本身该有的东西（卷组、firmlink、Preboot 里的 cryptex、Safari、framework links）全部在构建时由 `tools/disk/build-container.sh` 做进镜像，任何 run 都不再修补操作系统。每次 run 的 image patch 只保留测试和工具用的东西，比如 GPU bundle、探针、Chrome、SSH key、共享目录。
- **选 golden 只有一个地方。** `scripts/lib/env.sh` 定义 `BERINGIA_GOLDEN` 的默认值；local.env 可以覆盖。所有入口都读它，不再各自写死镜像路径。
- **XNU 去掉只为单卷镜像存在的补丁**（0039/0049），重建 XNU 和 KC。`CSR_ALLOW_UNRESTRICTED_FS` 先按事先写好的判读表做一次实验：能去掉就去掉；去不掉，就把原因写进文档并登记为未决问题，不再默默保留。

**Tech Stack:** bash、Python 3 标准库和 unittest、apfsprogs v0.2.1 + `tools/disk/apfsprogs/*.patch`、linux-apfs-rw、`scripts/xnu/{prepare,build}.sh`、`scripts/kc/`、runq（`r0/runq.sh`）、`tests/disk/container.sh`、`tests/e2e/chrome-desktop.sh`。

**Spec:** 没有单独的 spec。依据是下面“依据”一节（2026-12-07 复核），以及 rescue 版的 `docs/adr/0011-apfs-container-image.md`（用 `git show rescue/image-20261206/wip:docs/adr/0011-apfs-container-image.md` 读）。rescue 版 ADR 是先前 agent 写的，只作为待核对的说法。本计划取代 `2026-12-07-t22-container-port.md`（那份没有执行过）。

## 要根治的问题（2026-12-07 已核实）

| 现象 | 根源 | 证据 |
|---|---|---|
| Safari 在 Dock 上显示“?”，打不开 | Safari 在 App cryptex 里，单卷镜像没有 Preboot 卷，每个入口要自己拷入 Safari，显示路径验收测试入口没拷 | 现存 95 个 run 的 `meta.txt`：34 个 display acceptance run 全部没有 `safari-app`/`app-cryptex`；`tools/disk/safari-app.sh:7-12` |
| 挂载任何卷时 mds 崩溃循环（e2e 里记为 `KNOWN mds-crash-loop`） | 启动卷组里没有 Data 卷 | 12-03 的容器 run：`mds crash reports: 0`（作业日志 `runq/logs/20261203-174937-image-t22-validate7c-290105.log`）；`tests/e2e/chrome-desktop.sh:398` |
| XNU 补丁 0039/0049 和启动参数 `beringia_hide_preboot=1` | 单卷镜像里的 `/System/Volumes/Preboot` 只是个普通目录 | `xnu/series:43,53`；`scripts/run/chrome-demo.sh:69`、`gpu/dxg/scripts/{remote-run,ring-run,ws-metal-trial}.sh`、显示路径验收测试入口里的启动参数 |
| 每次 run 都要跑 `framework-links.py` | OS cryptex 合并进单卷时丢了符号链接 | `scripts/run/chrome-demo.sh:81`、`gpu/dxg/scripts/ws-metal-trial.sh:74`、显示路径验收测试入口 `display-acceptance.sh:98` |
| 5 个入口各自写死 golden | 没有统一的默认值 | `chrome-demo.sh:67`、`remote-run.sh:63`、`ring-run.sh:36`、`ws-metal-trial.sh:58`、显示路径验收测试入口 `:52`，默认都是 `system.cryptex.img` |
| `csrActiveConfig = 0x6f`，含 `CSR_ALLOW_UNRESTRICTED_FS` | 在 Linux 上写入的文件没有 SIP 标志，dyld shared cache 因此被拒 | `loader/boot.c:462-469` |

容器方案的既有证据，来自上面那份 12-03 作业日志：
- `tests/disk/container.sh` 17 项 PASS；
- e2e `passed 21, failed 0`，包括 Safari、应用、共享；
- 用容器启动时，`chrome-demo.sh` 已经不传 `beringia_hide_preboot`，也不跑 `framework-links.py` 和 `app-cryptex.sh`。

T22 的代码在 `rescue/image-20261206/wip`（`2b2a81d`）里。它的基底 `94553fb` 和 work-144hz 在 patch-id 上等价（0 个 `+`、100 个 `-`）。补丁取 wip 树里的 `tools/disk/apfsprogs/0001-*.patch`，它让 inode 从 `0x0FFFFFFF00000010` 起步；不要用 D: 上的 `58fdf52`。

## Global Constraints

- **提交**：只做本地提交，不 push。以 solar 用户执行 git，提交信息用 `type(scope): …` 风格，按文件名 `git add`，不碰别人的未提交改动。
- **仓库禁入**：不把 Apple 二进制、反编译伪代码、镜像、构建产物或 run 输出放进仓库。apfsprogs 补丁是 GPL-2.0 的源码补丁，可以入库。
- **只移 T22**：从 rescue 分支只取 T22 的改动块。非 T22 的块（viewer FPS 显示、Chrome omnibox、图标缓存开关）留在 rescue 分支，并在研究文档里逐条列出。
- **机器操作排队**：镜像构建、`tests/disk/container.sh`、XNU/KC 构建（`--class bg`）、所有启动，一律经 `r0/runq.sh` 排队。永远不同时以读写方式挂载同一个容器的两个卷，否则 linux-apfs-rw 会 oops 并卡死整台机器。
- **镜像资产**：`system.cryptex.img` 是构建输入，保留。没有引用的旧镜像（`system.golden.img`、`system.container.img.pre-*`）在 Task 8 删除，并在报告里列出。
- **根治，不加新补丁**：不得再新增任何每次 run 修补操作系统的步骤。某一步做不到根治时，停下来写清证据，交给控制者裁定。
- **文档措辞**：状态陈述必须引用现存证据（run id、commit、file:line），否则写“未核实”。research 目录下的旧文档是历史记录，不改写。
- **禁止事项**：不改 `.wslconfig`，不重编 WSL 内核。WSL 重启不需要事先请示，但事后要报告。
- **依赖**：整理计划的 Task 9 把显示路径验收测试入口纳入 git（`tests/acceptance/display-acceptance.sh`）之后，本计划才能执行 Task 4。

## Review Focus

1. **每个入口都启动容器。** 包括 chrome-demo、显示路径验收测试、trial、remote-run、ring-run、两实例测试，并且没有一个入口还在修补操作系统。由 Task 4 的 grep 守卫和 Task 7 的 display acceptance run 覆盖。
2. **显示路径验收测试 的 GPU 路径在容器上照常工作。** 显示路径验收测试 入口的注释记录过：`system.golden.img` 曾让 WindowServer 在 `MetalTiledBacking` 处抛异常。容器上必须看到桌面和 present。由 Task 7 Step 3 覆盖。
3. **两实例共用一个 golden。** 两个实例各自的磁盘副本，都要是同一个容器的快照或拷贝。由 Task 7 Step 4 覆盖。
4. **去掉 0039/0049 之后 XNU 仍能启动容器。** cryptexd 不再需要例外。由 Task 5 和 Task 7 的启动覆盖。
5. **文档里不再出现过时说法。** 指 hide_preboot、每次 run 拷 Safari、`KNOWN mds-crash-loop`、`system.cryptex.img` 作为 golden。research 目录的历史记录除外。由 Task 8 的 grep 守卫覆盖。

---

### Task 1: 移植 T22 的构建与检查工具（离线）

**Files:**
- Create（取 `rescue/image-20261206/wip` 的版本，保持可执行位）：
  - `tools/disk/apfsprogs/0001-mkapfs-several-volumes-with-roles-and-a-volume-group.patch`
  - `tools/disk/build-apfsprogs.sh`、`tools/disk/build-container.sh`、`tools/disk/container-mount.sh`
  - `tools/disk/apfs-volumes.py`、`tools/disk/apfs-inode-flags.py`、`tools/disk/apfs-xattr-flags.py`
  - `tests/disk/container.sh`
- Modify：`scripts/lib/env.sh`，加 wip 的 `APFSPROGS_GIT`、`APFSPROGS_COMMIT`、`BERINGIA_APFSPROGS` 三行。
- Create：`docs/research/2026-12-07-system-image-root-fix.md`。第一节写 wip 每个改动块的分类表，列为：文件 · hunk · T22 是/否 · 去向。

**Interfaces:**
- Produces：
  - `tools/disk/container-mount.sh [-o ro|readwrite] IMAGE MNT` 和 `-u MNT`。对单卷镜像也能用，读写挂载容器时只读写挂 Data 卷。
  - `tools/disk/build-container.sh [--size SIZE] SOURCE_IMAGE OUTPUT_IMAGE`（需 root）。
  - `tests/disk/container.sh`（需 root，逐行 PASS/FAIL，末行 `failed N`）。

- [x] **Step 1：块分类。**（`ed8587f`；分类更正 `2b3ed0d`）对 wip 的 26 个文件逐块判定，写进研究文档。T22 的判据：块里涉及 container、`container-mount.sh`、`BERINGIA_SYSTEM_ROOT`、APFSPROGS、卷组或 Data 卷、firmlink、`system.container.img`、mds。`tests/e2e/developer-tools.sh` 读文件头后判定。
- [x] **Step 2：拷入新增文件，合并 env.sh 的三行。** — `ed8587f`
- [x] **Step 3：离线检查。** — `ed8587f`（结果记在 `docs/research/2026-12-07-system-image-root-fix.md:253-255`）
  - `bash -n` 每个新 `.sh`，`python3 -m py_compile` 每个新 `.py`；
  - 本机有 shellcheck 就跑一遍；
  - 预期全部通过。
- [x] **Step 4：Commit**：`git commit -m "feat(disk): the container tools (multi-volume mkapfs patch, container build, mount and checks)"` — `ed8587f`

### Task 2: 让所有挂载镜像的地方经 container-mount.sh

**Files:**
- Modify（T22 的块，按 Task 1 的分类表）：
  - `scripts/run/experiment.sh`、`tests/e2e/chrome-desktop.sh`
  - `tools/debug/harvest.sh`、`tools/debug/run-files.sh`
  - `tools/disk/gui-user.py`、`tools/disk/launchd-disabled.py`
- 测试脚本放证据目录 `/home/solar/beringia-work/evidence/image-root-fix/`，不进 git。

**Interfaces:**
- Consumes：Task 1 的 `container-mount.sh`。

- [ ] **Step 1：移入这些块。** 冲突按“work-144hz 现有行为 + 经 container-mount 挂载”合并，每处冲突记进研究文档。
- [ ] **Step 2：双镜像只读挂载测试**，以 root 作 runq bg 作业执行：
  - `container-mount.sh -o ro <system.cryptex.img> M`：`M/System/Library` 存在，卸载干净；
  - `container-mount.sh -o ro <12-03 的 system.container.img> M`：`M/System/Library` 存在，`M/System/Volumes/Data` 是挂载点，`/proc/mounts` 里有 `vol=1`；之后卸载；
  - 预期 dmesg 里没有 `BUG` 或 `Oops`。
- [ ] **Step 3：Commit**：`git commit -m "feat(run): every image mount goes through container-mount.sh (a container's Data volume over the firmlinks)"`

### Task 3: 构建 apfsprogs 和新的 golden 容器

**Files:**
- 产物（不进 git）：
  - `$BERINGIA_APFSPROGS`；
  - `$BERINGIA_ASSETS/system.container.img`（新构建）；
  - 12-03 那份改名为 `$BERINGIA_ASSETS/system.container-20261203.img`，保留作对照。
- 证据目录：`/home/solar/beringia-work/evidence/image-root-fix/`。

- [ ] **Step 1：构建 apfsprogs。** 以 solar 执行 `APFSPROGS_GIT=/home/solar/beringia-work/deps/apfsprogs-v0.2.1 tools/disk/build-apfsprogs.sh`（WSL 连不上 github）。预期 `$BERINGIA_APFSPROGS/mkapfs/mkapfs -h 2>&1 | grep -c -- '-V'` ≥ 1。
- [ ] **Step 2：容器测试。** 以 root 排队执行 `tests/disk/container.sh`。预期 17 项 PASS 加 `failed 0`，其中 layout 一行包含 `system inodes from 0x0FFFFFFF00000010`。
- [ ] **Step 3：拒绝覆盖。** 以 root 排队执行 `tools/disk/build-container.sh <system.cryptex.img> <12-03 的 system.container.img>`。预期输出含 `exists`，退出码不为 0。
- [ ] **Step 4：把 12-03 的镜像改名。** 依次执行 `chattr -i`、`mv` 到 `system.container-20261203.img`、`chattr +i`。
- [ ] **Step 5：构建新镜像。** 以 root 排队执行 `tools/disk/build-container.sh $BERINGIA_ASSETS/system.cryptex.img $BERINGIA_ASSETS/system.container.img`，`BERINGIA_APP_CRYPTEX` 从 local.env 取。
  - 预期 apfsck 列出 4 个卷，System 和 Data 在同一卷组，最后输出 `==> built`。
  - 记下镜像的 sha256。
- [ ] **Step 6：读写挂载检查。** 在新镜像的一份稀疏拷贝上执行 `container-mount.sh -o readwrite`。预期 `/proc/mounts` 里只有一个 rw 的 apfs 挂载，而且是 `vol=1`。之后卸载，并删掉这份拷贝。

### Task 4: golden 只在一个地方定义，所有入口都读它

**Files:**
- Modify：`scripts/lib/env.sh`，`BERINGIA_GOLDEN` 默认值设为 `$BERINGIA_ASSETS/system.container.img`。
- Modify，删掉各自的 golden 默认值：
  - `scripts/run/chrome-demo.sh`（`BERINGIA_CHROME_GOLDEN`）；
  - `gpu/dxg/scripts/remote-run.sh`、`gpu/dxg/scripts/ring-run.sh`、`gpu/dxg/scripts/ws-metal-trial.sh`（`BERINGIA_REMOTE_GOLDEN`）；
  - `tests/acceptance/display-acceptance.sh`（写死的 `system.cryptex.img`，以及关于 `system.golden.img` 的注释）。
- Modify：gpu-main 的 `local.env`，如果里面设了 `BERINGIA_GOLDEN` 就删掉那一行。local.env 不进 git，在报告里写明。
- Create：`tests/tools/test_one_golden.py`（unittest）。

- [ ] **Step 1：先写测试** `tests/tools/test_one_golden.py`：
  - `test_env_default_is_container`：以 `env -i HOME=$HOME bash -c '. scripts/lib/env.sh; echo "$BERINGIA_GOLDEN"'` 运行，输出以 `/system.container.img` 结尾。为了不受本机配置影响，测试时临时把 `BERINGIA_ROOT` 指向一个没有 local.env 的副本，用 `tempfile` 复制 `scripts/lib`。
  - `test_no_entry_picks_its_own_golden`：只查代码文件（pathspec `'*.sh' '*.py'`，范围 `scripts gpu tests`，排除 `scripts/lib/env.sh`），正则为 `(CHROME|REMOTE)_GOLDEN|GOLDEN[:=-]+[$]BERINGIA_ASSETS|system[.](cryptex|golden)[.]img`。预期没有任何匹配行。`${BERINGIA_GOLDEN:-}` 这种只读取变量的写法不算，所以正则里要求紧跟 `$BERINGIA_ASSETS`。
- [ ] **Step 2：运行**：`python3 tests/tools/test_one_golden.py -v`。预期两个测试都失败。
- [ ] **Step 3：实现。** 修改上面列出的文件；各入口只在日志里打印 `$BERINGIA_GOLDEN` 的值，不再设置它。
- [ ] **Step 4：运行。** 同一条命令，预期 2 个测试 OK。另外 `python3 -m unittest discover -s tests/tools -p 'test_*.py'` 全部 OK。
- [ ] **Step 5：Commit**：`git commit -m "feat(run): one golden image, defined in env.sh, for every entry point"`

### Task 5: 删掉每次 run 的操作系统修补，以及 XNU 补丁 0039/0049

**Files:**
- Modify：`scripts/run/chrome-demo.sh`、`tests/acceptance/display-acceptance.sh`、`gpu/dxg/scripts/{remote-run,ring-run,ws-metal-trial}.sh`。从启动参数里删掉 `beringia_hide_preboot=1`，从 image patch 里删掉 `framework-links.py`、`app-cryptex.sh`、`safari-app.sh`。
- Delete：
  - `tools/disk/safari-app.sh`；
  - `tools/disk/app-cryptex.sh`（`build-container.sh` 自己拷 cryptex。删前先确认没有构建脚本调用它；如果有，保留它，并把文件头改成“构建步骤”）。
- Keep：`tools/disk/framework-links.py`，它是 `build-container.sh` 的一个构建步骤。文件头改写为构建时使用。
- Modify：`xnu/series`，删掉 `hosted/0039-…` 和 `hosted/0049-…` 两行。Delete：这两个补丁文件。
- Modify：`tests/e2e/chrome-desktop.sh`，删掉 `KNOWN mds-crash-loop` 分支（`:383-398`），mds 崩溃改为直接 FAIL。同步改 `tests/README.md:49`。
- Modify：`tests/tools/test_one_golden.py`，加 `test_no_entry_repairs_the_os`。

- [ ] **Step 1：先写测试** `test_no_entry_repairs_the_os`：
  - 只查代码文件（pathspec `'*.sh' '*.py'`，范围 `scripts gpu tests`），正则为 `beringia_hide_preboot|framework-links[.]py|app-cryptex[.]sh|safari-app[.]sh`。代码里的注释也算，过时的注释要一并改掉。
  - 预期没有匹配行。`tools/disk/build-container.sh` 调用 `framework-links.py` 是合法的，它不在这个范围里。
  - 运行后确认失败。
- [ ] **Step 2：改入口，删文件。** 运行测试，预期 OK。
- [ ] **Step 3：XNU。**
  - 从 series 去掉 0039 和 0049，然后用 `scripts/xnu/prepare.sh` 和 `scripts/xnu/build.sh` 重建 XNU，用 `scripts/kc/` 的构建入口重建 KC。都以 solar 身份、作 runq bg 作业执行；具体命令以各脚本文件头为准。
  - 预期构建 rc=0，新 kernel 的 sha256 与旧的不同。
  - 如果去掉这两个补丁后别的补丁打不上，停下来报告，不要改补丁去凑。
- [ ] **Step 4：Commit**：`git commit -m "fix(run,xnu): no per-run OS repair and no Preboot hide; the image carries Safari, the framework links and a real Preboot"`

### Task 6: `CSR_ALLOW_UNRESTRICTED_FS` 能不能去掉（实验 + 判读表）

**Files:**
- Modify（视结果而定）：`loader/boot.c:462-469`。
- Modify：研究文档，加入“SIP”一节。

- [ ] **Step 1：查证。** 读 rescue 版 ADR 0011 对 SIP 标志的说明，以及 `build-container.sh` 设置 BSD 标志的位置。确认新镜像里 dyld shared cache 文件（`/System/Volumes/Preboot/Cryptexes/OS/...` 或 `/System/Library/dyld/`，以实际路径为准）有没有 `SF_RESTRICTED`：用只读方式 `container-mount.sh` 挂载后，以 `tools/disk/apfs-inode-flags.py` 的读取模式查看。
- [ ] **Step 2：实验。**
  - 建一个只用于这次实验的 loader 构建，`csrActiveConfig` 改为 `0x6d`（去掉 `0x2`）。
  - 用新 golden 排队跑一次 `tests/e2e/chrome-desktop.sh`，带 Task 7 生成的 SSH key。
  - 实验 loader 不提交。
- [ ] **Step 3：按判读表下结论。** 表里没有的情况记为“未判定”。

| 观测 | 判读 | 处理 |
|---|---|---|
| e2e 结果和 `0x6f` 时一样，desktop-drawn 和 apps-open 都 PASS | 镜像里的标志已经够用 | 把 `0x6d` 写进 `loader/boot.c`，注释改为说明原因；commit |
| 无法启动，或 dyld shared cache 被拒（console 或统一日志里有 shared region 相关的拒绝） | 镜像缺少 SIP 标志 | 保留 `0x6f`；在 `loader/boot.c` 的注释和文档里写明原因与证据；在 current-issues 登记“构建时设置 SIP 标志”为未决问题，并指向后续计划 |
| 其他失败 | 未判定 | 保留 `0x6f`，原样记录 |

- [ ] **Step 4：Commit**（仅当 loader 或文档有改动时）：`git commit -m "fix(loader): csrActiveConfig follows the image's SIP flags (or docs: why 0x6f stays)"`

### Task 7: 所有入口在新镜像上的验证

**Files:**
- Modify：研究文档，加入“验证”一节。
- 证据目录：`/home/solar/beringia-work/evidence/image-root-fix/`。

- [ ] **Step 1：测试用 SSH key。** 在 `/home/solar/beringia-work/keys/e2e_ed25519` 生成 ed25519 key，权限 600，不进仓库。在 gpu-main 的 `local.env` 里设置 `BERINGIA_SSH_KEY` 指向它，并在报告里说明。
- [ ] **Step 2：完整 e2e。** 用 runq 提交 `env BERINGIA_NO_BUILD=1 tests/e2e/chrome-desktop.sh`，并挂上 Windows 共享（默认就会挂）。预期：
  - `safari-loads-page`、`apps-open`、`windows-share`、`no-crash-loops` 都是 PASS；
  - 没有 `KNOWN` 行；
  - 统一日志里 `MDSDiskStorePolicy.m:608` 的计数为 0；
  - meta.txt 的 `golden=` 是新容器。
- [ ] **Step 3：显示路径验收测试入口。** 用 runq 提交 `bash tests/acceptance/display-acceptance.sh`，用它的默认参数。预期：
  - 桌面出现（run 的截图或 viewer dump）；
  - present 正常（`present.log` 有帧率）；
  - 通过 SSH 执行 `test -x /Applications/Safari.app/Contents/MacOS/Safari` 成功；
  - Dock 截图里 Safari 不是“?”。
- [ ] **Step 4：两实例。** 用 runq 提交 `tests/e2e/two-instances.sh`，以它的文件头说明为准。预期两个实例都从新容器启动，并且通过。
- [ ] **Step 5：记录。** 研究文档写入每次 run 的 `result.txt` 原样行、mds 计数、Safari 检查结果，并与基线 `20261207-012709` 逐项对比。有失败就原样记录，并作为阻塞交给控制者，不在这里加补丁。

### Task 8: 文档、清理与新基线

**Files:**
- Modify：
  - `docs/usage.md`：重写“系统镜像”一节，讲清楚镜像里有什么、怎么一条命令构建、为什么是容器；删掉 Safari 和 framework links 那两节里每次 run 的说明。
  - `docs/adr/0011-apfs-container-image.md`：用 rescue 版加上本计划的结果，状态改为 accepted。
  - `docs/baseline.md`：新 golden 和它的 sha256，以及新的基线 run，即 Task 7 Step 2 那次。
  - `README.md`、`ROADMAP.md`、`docs/zh-CN/README.md`、`docs/plan.md`。
  - `docs/current-issues.md`：删掉 mds 一行和 Safari 一行，写明证据；Task 6 的结论按判读表处理。
  - `tools/disk/README.md`、`tools/README.md`、`tests/README.md`。
  - `docs/superpowers/plans/INDEX.md`：本计划 done；`2026-12-07-t22-container-port.md` 标为 superseded。
- Delete（镜像资产，不在 git 里）：`$BERINGIA_ASSETS/system.golden.img`、`$BERINGIA_ASSETS/system.container.img.pre-202612031559`、`$BERINGIA_ASSETS/system.container.img.pre-202612031744`。删之前用 `grep -rn` 查一遍 `scripts gpu tests tools`，加上 gpu-main 的 `local.env`、`/home/solar/beringia-work/p1/*.sh`、`r0/*.sh`，确认都没有引用。 （2026-12-09 更新：两个 `.pre-*` 镜像已在磁盘缓解中核对后挪到 `E:\beringia-archive\images\`，哈希在该目录的 `SHA256SUMS`，不再在 `$BERINGIA_ASSETS` 下；`system.golden.img` 仍在原处。）

- [ ] **Step 1：过时说法守卫。** 在 `tests/tools/test_one_golden.py` 加 `test_docs_have_no_stopgaps`：
  - 正则为 `beringia_hide_preboot|app-cryptex|safari-app|KNOWN mds|system[.]golden[.]img`，范围是 `README.md ROADMAP.md docs/*.md docs/zh-CN tools/*/README.md tests/README.md`，排除 `docs/research/` 和 `docs/superpowers/`。
  - 预期没有匹配。
  - 运行后确认失败。
- [ ] **Step 2：改文档。**
  - 每个状态陈述都引用 Task 3–7 的证据。
  - `docs/usage.md` 的镜像一节要写给第一次接触本项目的开源用户：镜像里有哪些卷、各自存什么，以及为什么不能用单卷镜像（mds、Safari、Preboot 三个具体原因，各引一个 run）。
  - 运行测试，预期 OK。
- [ ] **Step 3：证据链接。** `python3 -I tools/docs/check_evidence.py --runs /mnt/c/Users/solar/xnu-work/runs` 检查所有改过的文档，预期 `DANGLING 0`。
- [ ] **Step 4：删除旧镜像。** 查过无引用之后，依次 `chattr -i`、`rm` 上面列出的三个文件。在研究文档里记下删了哪些、各多大。
- [ ] **Step 5：Commit**：`git commit -m "docs: the system image explained; stopgaps and their notes removed; new baseline on the container"`

### Task 9: golden 带上 SIP 的文件保护，加载器去掉 `CSR_ALLOW_UNRESTRICTED_FS`

用户 2026-12-07 决定把 Task 6 的后续并入本计划，执行顺序是 Task 7 → Task 9 → Task 8。依据和全部记录在研究文档第 9 节。

**方案：** 构建时按 System 卷自带的 `/System/Library/Sandbox/rootless.conf` 设置 SIP 的文件保护，和真实 macOS 上的文件一致。
- 规则：每行是 `类<TAB>路径`。类为 `*` 表示豁免，为空表示保护，其他类名表示保护、并允许该存储类的持有者写入。一个条目覆盖该路径及其下的全部内容，最具体的条目优先；`路径/*` 只覆盖路径下的内容，不含路径本身。
- 写入：被保护的 inode 设 `SF_RESTRICTED`。每个保护条目所指的 inode 设 `com.apple.rootless` 属性，值为类名（可以为空）；`路径/*` 则是路径下的每一项。
- 依据（研究文档 9.1–9.3）：
  - SIP 的文件系统保护打开时，XNU 只看 `SF_RESTRICTED`（`bsd/vm/vm_unix.c:1436-1469`，`libkern/c++/OSKext.cpp:13558-13579`）。
  - 在 25A353 上，这条规则给出的标志和 Apple 自己的文件一致：系统 payload 213 939 项的 FLG 只差 1 项（`System/Library/Templates/Data/usr`）；OS cryptex 镜像 7 651 项、App cryptex 镜像 3 205 项全部一致；payload 的 752 个 `com.apple.rootless` 只差同一项。
- 没有选的做法：
  - 只给 dyld cache 设标志：和真实系统不一致，下一处检查还会缺。
  - 按 Apple payload 的 FLG 逐项设：payload 只覆盖 System 卷 476 762 个名字里的 213 855 个，OS cryptex 并进来的文件和其他来源的文件它都没有。
  - 在 XNU 里加例外，或每次 run 修补：违反全局约束。

**Files:**
- Create：`tools/disk/rootless.py`（`xattrs`、`flags`、`check` 三种用法）、`tests/tools/test_rootless.py`。
- Modify：
  - `tools/disk/build-container.sh`：System 卷拷完、卸载之前写属性；卸载之后写标志，再检查，检查不过就失败。
  - `loader/boot.c`：试过 0x6d（`8865409`，rebase 前是 `7f33e6e`），结果见 Step 4；保留 0x6f，注释按新事实重写。
  - `tools/disk/README.md`。
  - 文档：`docs/current-issues.md`、`docs/plan.md`、ADR 0011、`gpu/cpu-metal/README.md`、研究文档第 9 节。

- [x] **Step 1：查源码和资产**，写下依据（研究文档 9.1–9.4）。
- [x] **Step 2：先写测试**，确认失败，再实现，确认通过（9.5）。
- [x] **Step 3：在隔离路径构建新 golden**（只覆盖 `BERINGIA_GOLDEN`，不动共享的 golden），离线检查 dyld cache 等文件已带上标志（9.6）。
- [x] **Step 4：验证**：0x6d 下 e2e、显示路径验收测试各跑一次；对照：同一个 golden 在 0x6f 下跑一次 e2e（9.7）。
  - 结果：0x6d 下系统能启动，dyld cache 也不再被拒，但用户空间失败，e2e 为 15/6（run `20261207-235719`）。0x6f 对照为 22/0（run `20261208-000931`）。
  - 失败的原因有三（9.8）：Data 卷上受保护的位置没有标志、CPU Metal bundle 不被采用、Chrome 的 helper 被 dyld 的安全策略拒绝。
  - 按全局约束，没有加绕路：加载器改回 0x6f，交控制者裁定（9.10）。
- [x] **Step 5：改文档并提交。**
- **合入时由控制者处理**：用合入后的 `build-container.sh` 重建共享 golden，或换上本任务构建的 golden（`/home/solar/beringia-work/wt/tmp-rootfix9/golden/system.container.img`，sha256 `486dac20…`）。加载器仍是 0x6f，新旧 golden 都能启动。
- **后续**：用户 2026-12-08 决定“暂缓，保持 0x6f”，不立项；`docs/current-issues.md` 的那一行仍然开着。将来重新拿起时要做的事见研究文档 9.10：Data 卷、AMFI 的 dyld 策略、Metal 对 GPU bundle 的检查，然后再试 0x6d。
