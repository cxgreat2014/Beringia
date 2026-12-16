<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 构建产物卫生与测试运行标准（spec）

状态：implemented（2026-12-05；见 §7 实施记录）。范围：仓库与 `$BERINGIA_WORK` 的产物布局、构建入口、真实测试门禁、清理策略与文档规范。实现计划：`docs/superpowers/plans/2026-12-05-build-artifact-hygiene.md`。

## 1. 事故（为什么总会用到旧文件）

2026-12-05 的 P1 GPU（`pipe+present2`）连续两次 boot 都卡在 Apple 启动画面：

- guest 实际已到 loginwindow，但 WindowServer 在 Metal 合成路径反复 abort：
  `MetalTiledBacking::PrepareForUse` → `doesNotRecognizeSelector:`（crash report `consecutiveCrashCount=15`）。
- per-run 镜像复制的是 `$BERINGIA_WORK/gpu/dzn/remote-client/XnuCpuMetal.bundle`，其二进制 mtime 为 **2026-12-01**；
  源码 `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm` 在 **2026-12-04** 已加入
  `newTiledTextureWithDescriptor:offset:bytesPerRow:` 修复（正是针对 run `20261204-035059` 的同一崩溃）。
  构建产物从未重建，测试也没有任何新鲜度检查。
- 同一轮里 `tools/macos/build.sh` 的可执行位被编辑工具改成了 644，`build-remote-client.sh` 的最后一步
  （metaltest 构建）因此失败；但 XnuCpuMetal.bundle 在那之前已经复制完成，脚本仍被当作“构建过”继续使用——
  部分成功没有被门禁拦住。`$BERINGIA_WORK/gpu/dzn/remote-client/macos/metaltest` 至今仍是 12-01 的产物。
- 同一天 15:53 的 P1 GPU run 又是同一个模式：`run-p1.sh` 从
  `$BERINGIA_WORK/build/gpu/remote/beringia-gpud`（2026-12-02 14:15）取 gpud，而 `gpu/remote/scripts/build.sh`
  的当前产物在 `$BERINGIA_WORK/gpu/remote/beringia-gpud`（2026-12-05 14:36）。两份 gpud 同时存在，
  run 消耗了旧的一份；功能上 P1 的 capture 探测在 guest 内完成并通过，但它不能算作 HEAD 的证据。
- 根因不是某一个文件，而是**按路径取产物、无来源记录、无新鲜度门禁**。

## 2. 现状证据

- 两个构建根并存：`env.sh` 默认 `BERINGIA_BUILD=$BERINGIA_WORK/build`（53 GB，历史产物多），
  `local.env` 把它覆盖成 `/home/solar/beringia-work/wt/gpu-main/build`；文档与脚本混用两者。
- 共享产物目录被多个 worktree 直接消费：`$BERINGIA_WORK/gpu/remote`、`$BERINGIA_WORK/gpu/dist`、`$BERINGIA_WORK/gpu/dzn/remote-client`、
  `$BERINGIA_WORK/build/gpu/remote/beringia-gpud`，没有任何 manifest 记录它由哪个 commit/哪些源码构建。
- 构建入口分散：`gpu/remote/scripts/build.sh`、`gpu/cpu-metal/scripts/build-*.sh`、
  `gpu/dxg/scripts/build-remote-client.sh`、`tools/macos/build.sh`、`tools/winview/build.sh`、
  `tests/gpu/route-c-e2e.py` 的内置构建。没有单一入口按依赖顺序构建并登记。
- 运行元数据只有 `boot_args=`、`golden=`、`image_patch=`（`scripts/run/boot.sh` 写 `meta.txt`），
  没有 repo commit、dirty 状态、产物 manifest 哈希、golden 哈希。
- `$BERINGIA_WORK` 里有大量一次性目录（`build144-*`、`c0-*`、`c2-*`、`cleanup-*`、`build-main-final` 等，
  仅 build 根就 53 GB；`wt` 25 GB，其中包含多个 worktree 与 16 GB 的 `gpu-linux`），没有清理策略。
- 真实门禁文档里的启动变体、golden、产物路径分散在 acceptance/update/README，执行时靠人记住。

## 3. 需求

- **R1 来源可追溯**：每个被测试/运行消费的产物都有 `manifest.json`：artifact 名、构建命令、构建时间、
  repo commit 与 dirty、源码路径+sha256、输出路径+sha256、依赖产物的 manifest 哈希。
- **R2 陈旧即失败**：本地 e2e 与真实门禁在启动前调用同一个检查器；源码变化、依赖产物更新、commit 不匹配、
  输出缺失、manifest 缺失都失败，并打印确切的构建命令。
- **R3 单一构建入口**：`scripts/build/artifacts.sh` 按依赖顺序构建指定产物集（gate 集或单个），
  只有全部成功才写 manifest；部分失败不产生“可用”标记。
- **R4 运行可证明**：每个真实 run 的 `meta.txt`/`preflight.json` 记录 commit、dirty、产物 manifest 哈希、
  golden 路径与 sha256、启动参数；gate 名与 acceptance 的变体一致。
- **R5 目录规范**：源码（repo/worktree）、构建（每 tree 的 `BERINGIA_BUILD` 与共享 GPU 产物）、运行
  （`BERINGIA_RUNS_DIR` + evidence）、归档（`$BERINGIA_WORK/archive/`）四层分离；仓库内不得出现构建产物、
  镜像或 Apple 二进制。
- **R6 清理可逆**：清理工具先 dry-run，受保护路径（golden、`secrets/`、deps、toolchain、worktree 源码、
  当前构建根）永不删除；一次性实验目录按前缀+年龄归档到 `archive/YYYY-MM-DD/`，运行目录按保留数清理。
- **R7 文档即门禁**：`docs/development/layout.md` 与 `docs/development/testing.md` 是标准来源；
  runbook 必须写 `BERINGIA_GATE=<name>`，docs checker 校验其存在。
- **R8 不改变产品行为**：本工作只改构建/测试基础设施与文档，不改 GPU/捕获/显示协议、不改 Windows 设置、
  不 push、不合并。

## 4. 设计决定

- **D1 注册表是唯一事实来源**：`tools/build/artifacts.py` 用声明式表描述每个 artifact 的 builder、输出、
  源码根、依赖与门禁集合；构建、检查、preflight 都读它，避免三处各写一份路径。
- **D2 manifest 放在产物目录**（如 `$BERINGIA_WORK/gpu/dzn/remote-client/manifest.json`），schema 1；
  共享产物必须带 manifest 才能被 gate 消费，跨 worktree 使用时 commit 必须等于当前 HEAD（dirty 允许但记录）。
  依赖关系进入 manifest（`deps` 记录依赖 manifest 的 sha256）：`cpu-bundle` 重建后 `remote-client` 立即变 stale，
  避免“bundle 是新的、复制进 remote-client 的还是旧的”。
- **D3 检查器双入口**：`check_artifacts.py --need/--gate/--all` 给人和脚本用；`tests/gates/preflight.py`
  在其上加 golden 哈希、启动变体、run 目录记录。
- **D4 显式 gate 表**：`p1`/`p1-gpu`/`p2`/`p3`/`soak` 各自的 artifact 集与启动变体写在 preflight 里，
  与 acceptance 表一一对应；未知 gate 立即失败。
- **D5 清理先归档**：一次性目录移入 `$BERINGIA_WORK/archive/<date>/`，不直接 `rm`；运行目录按
  `$BERINGIA_RUNS_DIR` 的保留数（默认 3）与年龄清理，快照设备只按记录过的 run id 解除。

## 5. 非目标

- 不重构各 builder 的编译逻辑，不迁移 `wt/*` 的源码目录，不改 golden 镜像内容。
- 不引入 CI 服务、新语言或第三方依赖；只用 Python 3 stdlib + 现有 Bash。
- 不改变 Route C 的协议、产物格式或 Windows 侧行为。
- 不在本 spec 里删除任何文件；清理由计划中的任务在 dry-run 报告后执行。

## 6. 验收

1. `scripts/build/artifacts.sh --gate p1-gpu` 一次构建出 gpud、cpu-bundle、remote-client、macos probes
   及其依赖 `m2v-bridge`，每个产物目录有 `manifest.json`；构建中任一环节失败则该产物无新 manifest。
2. 修改 `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm` 后，`check_artifacts.py --gate p1-gpu` 立即失败，
   并提示重建 `remote-client`（含依赖 cpu-bundle）。
3. 一个真实 P1 GPU run 的 `meta.txt`/`preflight.json` 含 commit、manifest 哈希、golden sha256、boot args；
   `BERINGIA_GATE=p1-gpu` 在 boot 前执行检查。
4. 本地 `route-c-e2e.py` 6/6 通过，summary 含 commit 与产物哈希。
5. `tools/worktree/clean.py --dry-run` 列出可归档目录与受保护目录；`--apply` 后受保护路径不变，
   归档可在 `archive/<date>/` 找回。
6. `docs/development/layout.md`、`docs/development/testing.md` 存在并被 docs checker 引用；
   P1/P2/P3 runbook 含 `BERINGIA_GATE` 与 preflight 命令。

## 7. 实施记录（2026-12-05）

- 工具：`tools/build/{artifacts,manifest,check_artifacts,build_artifacts,e2e_provenance}.py`、
  `scripts/build/artifacts.sh`、`tests/gates/preflight.py`、`tools/worktree/clean.py`；
  `scripts/lib/env.sh` 现在导出 `BERINGIA_BUILD`；runbook 与计划里的直接命令先 `. scripts/lib/env.sh`。
- 构建：在 HEAD `cac2bcd` 上 `scripts/build/artifacts.sh --gate p1-gpu` 构建 macos、cpu-bundle、
  remote-client、gpud，winview 单独构建；五个 `manifest.json` 全部通过 `check_artifacts.py --all`。
- 陈旧负例：给 `XnuCpuMetalPlugin.mm` 追加一行后，`--gate p1-gpu` 返回 2：
  `STALE cpu-bundle: source changed: gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm` 与
  `STALE remote-client: dependency stale: cpu-bundle`；随后已恢复该文件。
- 本地 e2e：Windows 运行 6/6 PASS；summary 记录 commit 与 `git_dirty=0`，以及 gpud 与 7 个 winview
  二进制的 sha256；日志在 `C:\Users\solar\.claude\jobs\b3eead4b\tmp\route-c-e2e-hygiene-final`。
- 真机 P1 GPU：job `20261205-161614-p1-gpu-gated2-683226`（evidence
  `$BERINGIA_WORK/p1/evidence-20261205-161618`）。preflight 在 boot 前 PASS，`meta.txt` 含
  `gate=p1-gpu`、`commit=cac2bcd`、`git_dirty=0`、四个 artifact manifest 哈希、`golden_sha256` 与完整
  boot args。boot 成功，viewer 6492 帧/1009 s；gpud 日志 **0** 次 render-pipeline 拒绝。phase B
  （tccd 重启后的第二次 probe 启动）807 帧全部 complete，avg 13.4 / min 10.0 / best 18.2 fps，
  resize/hide/show/close 均处理；phase A 在 `--delay 30` 下 `startCapture timed out`，没有 SUMMARY。
  P1 GPU 的 gate 状态保持 **PENDING**：功能路径通过，但 phase A 未完成，且帧率低于 acceptance 的
  ≥55 fps（GPU 变体的 WindowServer 渲染速率）。acceptance 表未改动。
- 事故与修复：首次 fresh-gpud run（`20261205-160132`）的 gpud 日志出现
  `2v_render_pipeline_new failed ... VK_FORMAT_A2R10G10B10_UNORM_PACK32`，probe 停滞。根因是
  metal2vulkan patch 0004（BGR10A2 在 dzn 上以 A2B10G10R10 承载）没有应用到 fetched tree
  （`RedBlueExchanged` 缺失），2026-12-05 06:46 构建的 bridge 因此缺少该路径。已把 0004 应用到
  `$BERINGIA_WORK/gpu/src/metal2vulkan`，用 `test-m2v.sh setup` 刷新
  `$BERINGIA_WORK/gpu/dzn/metal2vulkan`，重建 bridge；`bgr10-ring` / `bgr10-local` 在 dzn 上 PASS
  （0 failures），随后 gate run 的 pipeline 拒绝为 0。
- preflight 的第二个问题：runq 以 root 运行，`git` 对 solar 拥有的仓库报 dubious ownership
  （`20261205-161509` 的 gate 在 boot 前被拒绝）。`manifest._git` 现在传
  `-c safe.directory=<repo>`；新增测试 RED→GREEN，并以 root + `env -i HOME=/root` 单独验证 preflight
  通过（commit `cac2bcd`、四个 manifest 哈希、`git_dirty=0`）。
- 清理：`clean.py --work ... --runs ... --older-than 1 --dry-run` 得到 69 个动作（2 个 archive、
  67 个 run 候选），dry-run 存 `/home/solar/beringia-work/p1/clean-dry-run.json`；`--apply` 把
  `build144-cpuicons`、`build144-perf` 归档到 `archive/2026-12-05/`，受保护路径未动，run 候选未删除。
- metal2vulkan bridge 已注册为 `m2v-bridge` artifact（应用 `gpu/cpu-metal/patches/metal2vulkan` + cargo
  build），`gpud` 依赖它；之前 bridge-only 变化对 manifest 不可见的问题已修复。仍开放：`cpu-bundle`
  直接复制的 `$dist/{m2v,vulkan-loader,lavapipe}` 预编译库尚未注册为 artifact；kernel/loader 模块与 Linux
  viewer 也不在 gate 产物内。本记录提交后 HEAD 前移，下一次 gate 必须先重建（manifest 的 commit 检查会拒绝
  旧产物，这是预期行为）。
