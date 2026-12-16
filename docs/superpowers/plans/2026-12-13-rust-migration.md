<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Rust 迁移路线，以及第 1 步：仓库骨架 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans (the main session implements; the user said no subagents, 2026-12-08). Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把仓库改成 [ADR 0015](../../adr/0015-rust-first-layout.md) 定的布局。第 1 步只搭骨架，不改任何组件的行为：
- 根目录一个 Cargo 工作区；
- 必须留在别的语言里的部分归到 `native/` 和 `patches/`；
- 共用的配置与路径（`beringia-core`）和 ABI（`beringia-abi`）各只有一份定义。

**Architecture:** 只搬家和接线，行为不变。
- 每个任务做完，现有的测试（`tests/tools`、`cargo test`、模块和 kext 的构建、GPU 回环测试）照旧全绿。
- 第 1 步结束时排一次真机开机，跑端到端测试，确认客户路径没坏。

**Tech Stack:** Rust（stable，edition 2021），`bindgen`（只在 `xtask` 里用，libclang 18），bash 和 Python 只做过渡。

**Spec:** [ADR 0015](../../adr/0015-rust-first-layout.md)。

## 迁移路线（ADR 0015 的顺序）

每一步开工时写自己的细化计划，挂在这里。

| 步 | 内容 | 计划 | 状态 |
|---|---|---|---|
| 1 | 骨架：根工作区，`app/*` 移入 `crates/`，`native/`、`patches/`，`beringia-core`、`beringia-abi`、`xtask` | 本文下半部分 | 完成：`b92af15`，e2e 26/26（run `20261213-071506`） |
| 2 | `beringia-gpud`（xnulinux 的协议代码按用户 2026-12-13 的选择保留为 C，经 FFI 调用）、`beringia-wire` | 本文“第 2 步”一节 | 完成：`7d7fe9d`，e2e 26/26（run `20261213-140542`），显示验收帧率不低于 C 版（run `20261213-141835`：viewer 41.8，探针 35.8/36.9） |
| 3 | Windows 一侧：`beringia-relay`、`beringia-windows`（桌面窗口取代 WSLg viewer 和 C++ presenter；声音播放器并入） | 本文“第 3 步”一节 | 完成：`8498c51`，e2e 26/26（run `20261213-193310`），显示验收（run `20261213-203838`：桌面窗口 42.0，探针 37.3/40.1，输入经窗口到 macOS） |
| 4 | `beringia-audiod`、`beringia-fsd` | 细化计划在会话工作区（未入库）；见下“第 4 步的执行记录” | 完成：`1985ec6`，e2e 27/27（run `20261214-161455`，新增 `beringia-fs`；控制面板开着），显示验收的声音和输入通过（run `20261214-160759`），帧率低于第 3 步，见执行记录 |
| 5 | 入口：`scripts/run`、`scripts/lib` 并入 `beringia` | 细化计划在会话工作区（未入库） | 完成：`2a9037b`、`6b6dc4c`、`91b06c4`（WSL 一侧的入口都是 Rust 的 `beringia`，Python CLI 和 `scripts/run` 删除；Windows 一侧 `beringia.exe`、`beringiad.exe`），e2e 26/26（run `20261214-192133`），`beringia start`（run `20261214-194125`），显示验收（run `20261214-193511`：桌面窗口 38.0，输入和声音通过） |
| 6 | 镜像：`tools/disk`、`tools/kc`、`build-container.sh`、`warm-golden.sh` 并入 `beringia-image` | 细化计划在会话工作区（未入库） | 完成（2026-12-15）：`54a9be1` 镜像补丁和镜像构建，`255d24c` cryptex 恢复和预热，`8153a28` 内核、内核集合和工具链的构建，`e77fab4`、`2c86576`（关机超时时留下 XNU 的线程栈）。验证任务 runq `20261215-041013`（证据 `rust-step6-final-202612150410`）：Rust 构建器的容器与旧构建器的按 Apple 清单对照相同；预热三次开机；e2e 27/27（run `20261215-043408`）；显示验收 run `20261215-044808`（窗口 38.0，探针 35.6、36.8）；`beringia start` run `20261215-045733`（第一次 run `20261215-045431` 停在托管 CPU 启动超时，见 `docs/current-issues.md`）。它预热的黄金镜像 2026-12-15 起为正式镜像。此前两次验证被早于第 6 步的问题挡住：关机卡死（`docs/current-issues.md`）、linux-apfs-rw 分配失败（换上游 `756ccb7`，`docs/setup/wsl2.md`） |
| 7 | macOS 里的程序：`beringia-guest`（chand、捕获、声音插件、测试窗口和探针） | 草稿在会话工作区，2026-12-15 按现状复核；开工时写细化计划 | 在纯独立窗口模式之后（用户 2026-12-15） |
| 8 | Metal 插件（`objc2`） | 草稿在会话工作区，2026-12-15 复核 | |
| 9 | `xtask`（构建产物、调试、性能工具）和剩下的测试；仓库里不再有 Python | 草稿（9a 工具、9b 测试）在会话工作区，2026-12-15 复核：两实例测试去掉 | 进行中（2026-12-16）：9a 第一组完成，文档的证据检查、run 归档和日志存储的镜像并入 `crates/runs`（`cargo xtask docs evidence`、`cargo xtask runs archive`；ADR 0015“step 9a”一节），新旧两版对同一输入的输出相同后删去 Python 版；第二组完成，九个离线分析工具并入 `crates/perf`（`beringia perf TOOL`；ADR 0015“step 9a, the offline analysers”一节），`tools/debug/rates.py` 等 `display_check.py`、`readback_ab.py`（引用它的解析函数）在 9b 迁走后再删（已删）；9b 第一批完成：七个证据检查工具并入 `crates/checks`（`beringia check TOOL`，显示验收、e2e 和压力测试经 `BERINGIA_CLI` 调用；ADR 0015“step 9b, the evidence checkers”一节），新旧并排 391 例，尚未在开机里跑过；9b 第二批完成：调试工具（截图格式和读法、fbshot、dyldsym、symbolize、vail-probe、gpud 的 snap2png 与 trace-summary、压力测试的汇总等）成为 `beringia debug TOOL`，截图格式归 `crates/shots`（ADR 0015“step 9b, the debug tools”一节），新旧并排 422 例；9b 第三批：`tools/input/inject.py` 成为 `beringia input`（记录格式只取自 abi.h，新旧并排 381 例写给设备的字节相同），`viewer.py`（软件显示路径的查看窗口）暂留 Python；9b 第四批：`tests/tools` 里 29 个 Python 测试成为 Rust 测试（132 例逐一对应，CI 上能跑），`tree_inventory.py`、`clean.py` 成为 `cargo xtask tree-inventory`、`clean`；`scripts_lib_copy.py` 等构建产物登记的分支合入时随 `test_artifacts.py` 删去。仍是 Python 的：`tests/gpu/route-c-*.py`（等构建产物登记的分支）、`tools/build/gen_ioaf2_aux.py`（要 KDK）；`experiments/windows-display/` 整个删去（`5e0aac18b8`，用户 2026-12-16 决定）；`viewer.py` 改写成 Rust（用户同日决定）：`beringia-viewer`（`crates/viewer`，与 `beringia input` 共用 `crates/input` 的记录和键名；对脚本自身的类重放 367 组事件、Xvfb 下并排 570 条记录相同，滚轮横向 6、7 键按脚本自己的表） |
| 9 | `xtask`（构建产物、调试、性能工具）和剩下的测试；仓库里不再有 Python | 草稿（9a 工具、9b 测试）在会话工作区，2026-12-15 复核：两实例测试去掉 | 进行中（2026-12-16）：9a 第一组完成，文档的证据检查、run 归档和日志存储的镜像并入 `crates/runs`（`cargo xtask docs evidence`、`cargo xtask runs archive`；ADR 0015“step 9a”一节），新旧两版对同一输入的输出相同后删去 Python 版；第二组完成，九个离线分析工具并入 `crates/perf`（`beringia perf TOOL`；ADR 0015“step 9a, the offline analysers”一节），`tools/debug/rates.py` 等 `display_check.py`、`readback_ab.py`（引用它的解析函数）在 9b 迁走后再删（已删）；9b 第一批完成：七个证据检查工具并入 `crates/checks`（`beringia check TOOL`，显示验收、e2e 和压力测试经 `BERINGIA_CLI` 调用；ADR 0015“step 9b, the evidence checkers”一节），新旧并排 391 例，尚未在开机里跑过；9b 第二批完成：调试工具（截图格式和读法、fbshot、dyldsym、symbolize、vail-probe、gpud 的 snap2png 与 trace-summary、压力测试的汇总等）成为 `beringia debug TOOL`，截图格式归 `crates/shots`（ADR 0015“step 9b, the debug tools”一节），新旧并排 422 例；9b 第三批：`tools/input/inject.py` 成为 `beringia input`（记录格式只取自 abi.h，新旧并排 381 例写给设备的字节相同），`viewer.py`（软件显示路径的查看窗口）暂留 Python；9b 第四批：`tests/tools` 里 29 个 Python 测试成为 Rust 测试（132 例逐一对应，CI 上能跑），`tree_inventory.py`、`clean.py` 成为 `cargo xtask tree-inventory`、`clean`；`scripts_lib_copy.py` 等构建产物登记的分支合入时随 `test_artifacts.py` 删去。仍是 Python 的：`tests/gpu/route-c-*.py`（等构建产物登记的分支）、`tools/input/viewer.py`、`tools/build/gen_ioaf2_aux.py`（要 KDK）；`experiments/windows-display/` 整个删去（`5e0aac18b8`，用户 2026-12-16 决定）；`viewer.py` 改写成 Rust（用户同日决定）；9a 第三组完成：构建产物的登记、manifest、新鲜度检查和 gate 的 preflight 并入 `crates/artifacts`（`cargo xtask artifacts`，`beringia` 进程内检查），新旧并排 82 例输出相同，`tools/build` 只剩 `gen_ioaf2_aux.py`（要 KDK 才能核对）；开机前要用，等合并开机验证后合入 |
| 9 | `xtask`（构建产物、调试、性能工具）和剩下的测试；仓库里不再有 Python | 草稿（9a 工具、9b 测试）在会话工作区，2026-12-15 复核：两实例测试去掉 | 进行中（2026-12-16）：9a 第一组完成，文档的证据检查、run 归档和日志存储的镜像并入 `crates/runs`（`cargo xtask docs evidence`、`cargo xtask runs archive`；ADR 0015“step 9a”一节），新旧两版对同一输入的输出相同后删去 Python 版；第二组完成，九个离线分析工具并入 `crates/perf`（`beringia perf TOOL`；ADR 0015“step 9a, the offline analysers”一节），`tools/debug/rates.py` 等 `display_check.py`、`readback_ab.py`（引用它的解析函数）在 9b 迁走后再删（已删）；9b 第一批完成：七个证据检查工具并入 `crates/checks`（`beringia check TOOL`，显示验收、e2e 和压力测试经 `BERINGIA_CLI` 调用；ADR 0015“step 9b, the evidence checkers”一节），新旧并排 391 例，尚未在开机里跑过；9b 第二批完成：调试工具（截图格式和读法、fbshot、dyldsym、symbolize、vail-probe、gpud 的 snap2png 与 trace-summary、压力测试的汇总等）成为 `beringia debug TOOL`，截图格式归 `crates/shots`（ADR 0015“step 9b, the debug tools”一节），新旧并排 422 例；9b 第三批：`tools/input/inject.py` 成为 `beringia input`（记录格式只取自 abi.h，新旧并排 381 例写给设备的字节相同），`viewer.py`（软件显示路径的查看窗口）暂留 Python；9b 第四批：`tests/tools` 里 29 个 Python 测试成为 Rust 测试（132 例逐一对应，CI 上能跑），`tree_inventory.py`、`clean.py` 成为 `cargo xtask tree-inventory`、`clean`；`scripts_lib_copy.py` 随构建产物登记的分支和 `test_artifacts.py` 一起删去。仍是 Python 的：`tests/gpu/route-c-*.py`（等构建产物登记的分支）、`tools/input/viewer.py`、`tools/build/gen_ioaf2_aux.py`（要 KDK）；`experiments/windows-display/` 整个删去（`5e0aac18b8`，用户 2026-12-16 决定）；`viewer.py` 改写成 Rust（用户同日决定）；9a 第三组完成：构建产物的登记、manifest、新鲜度检查和 gate 的 preflight 并入 `crates/artifacts`（`cargo xtask artifacts`，`beringia` 进程内检查），新旧并排 82 例输出相同，`tools/build` 只剩 `gen_ioaf2_aux.py`（要 KDK 才能核对）；开机前要用，等合并开机验证后合入 |

无边界窗口（[2026-12-13-borderless-windows.md](2026-12-13-borderless-windows.md)）原定排在第 9 步之后；用户 2026-12-14 改为先做，迁移停在第 6 步。无边界模式 2026-12-15 验收通过并合入（`a30e95e`），之后接着做第 6 步。

## Global Constraints

- **行为不变**：第 1 步不改任何组件的功能。客户路径（`scripts/run/desktop.sh` 开机到桌面）、端到端测试和显示验收测试的结果不变。
- **一次搬完，不留两份**：旧路径不留符号链接，也不留转发脚本。
  - 仓库里所有现行的引用（脚本、构建文件、测试、README、现行文档）一起改。
  - 有日期的记录不改：`docs/research/<日期>-*`、`docs/superpowers/plans/<日期>-*` 中已完成的计划、旧 ADR 的正文。它们引用的是当时的提交。
  - 路径对照表写进 ADR 0015 的“搬到了哪里”一节。
- **包名和程序名不变**：`beringia`、`beringia-image`、`beringia-formats`、`beringia-sound`、`beringia-testdata`。
- **构建产物仍在 `$BERINGIA_BUILD` 下**：`CARGO_TARGET_DIR` 是 `$BERINGIA_BUILD/target`，代替原来的 `$BERINGIA_BUILD/app`。
- **提交**：信息不带任何 Claude/Anthropic 的协作行；按文件名 `git add`，搬家用 `git mv`。
- **合并和推送**：合入 gpu-main 前确认没有 run 在跑（`/proc/modules` 里没有 `beringia_`）。只做快进推送。

## Review Focus

1. **还有地方用旧路径**（脚本里拼出来的路径，如 `"$root/xnu/include"`、`$(src)/../xnu/include`、`$BERINGIA_ROOT/kexts/...`）：只有在运行时才会坏。Task 3 的测试 `test_no_old_paths` 扫描仓库里的现行文件，只放过有日期的记录。
2. **runq 里排着的任务、`r0/` 里的作业脚本用旧路径**：它们在仓库外，搬家后会坏。Task 3 的 Step 5 列出 `r0/scratchpad/sdd/*/*.sh` 里用到旧路径的作业，逐个改掉。
3. **内核模块的就地构建产物**（`host/*.o`、`*.ko`，被 git 忽略）：`git mv` 不搬它们。旧目录里会剩下产物，新目录要重新构建。Task 3 的 Step 4 先 `make clean`，搬完再构建。
4. **`beringia` 程序的安装位置**：别的脚本找 `$BERINGIA_BUILD/app/release/beringia`。Task 1 的测试 `test_scripts_find_the_new_binary` 断言没有脚本再拼 `$BERINGIA_BUILD/app/`。
5. **ABI 头文件改了，生成的 Rust 却没跟着重生成**：两边会悄悄不一致。Task 4 的 `abi_is_current` 测试重新生成一遍，和提交的文件比较。

---

### Task 1: 根工作区和 `xtask`

**Files:**
- Move（`git mv`）：
  - `app/beringia` → `crates/cli`
  - `app/beringia-image` → `crates/image`
  - `app/beringia-formats` → `crates/formats`
  - `app/beringia-sound` → `crates/sound`
  - `app/beringia-testdata` → `crates/testdata`
  - `app/Cargo.toml`、`app/Cargo.lock`、`app/rustfmt.toml` → 根目录
  - `app/README.md` → `crates/README.md`
- Create: `xtask/Cargo.toml`, `xtask/src/main.rs`, `.cargo/config.toml`（`[alias] xtask = "run -q -p xtask --"`）
- Delete: `app/build.sh`（由 `cargo xtask build` 取代）
- Modify:
  - 根 `Cargo.toml`：members 是 `crates/*` 和 `xtask`，路径依赖改为新位置；
  - `.github/workflows/ci.yml`：`app` 一节改在根目录跑；
  - 所有调用 `app/build.sh` 或拼 `$BERINGIA_BUILD/app/` 的脚本；
  - `tests/tools/test_audiod.py:220`；
  - 现行文档：`README.md`、`docs/architecture.md`、`docs/usage.md`、`tools/audio/README.md`、`crates/README.md`。
- Test: `tests/tools/test_layout.py`（新建）

**Interfaces:**
- Produces:
  - `cargo xtask build [cargo build 的参数]...`：以 `CARGO_TARGET_DIR=$BERINGIA_BUILD/target` 运行 `cargo build --locked`。`BERINGIA_BUILD` 暂时从环境变量取，没设就报错退出，并提示先 `. scripts/lib/env.sh`；Task 2 改为从 `beringia-core` 取。
  - `beringia` 程序的路径：`$BERINGIA_BUILD/target/release/beringia`。

- [x] **Step 1: 写失败的测试** `tests/tools/test_layout.py`
  - `test_workspace_at_the_root`：根目录有 `Cargo.toml`，其 `[workspace] members` 含 `crates/*` 和 `xtask`；`app/` 不存在。
  - `test_scripts_find_the_new_binary`：`git grep -n 'BERINGIA_BUILD/app/\|app/build.sh'` 在现行文件里没有结果。现行文件指不在 `docs/research/`、不在有日期的计划里、也不是 ADR 0001–0014 的文件。
- [x] **Step 2:** 运行 `python3 -I -m unittest tests.tools.test_layout`，两个都应失败。
- [x] **Step 3:** 搬家、写 `xtask`、改引用。
- [x] **Step 4:** 检查：
  - `cargo fmt --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked` 全部通过；
  - `cargo xtask build --release` 生成 `$BERINGIA_BUILD/target/release/beringia`；
  - `python3 -I -m unittest discover -s tests/tools` 全部通过。
- [x] **Step 5:** 提交。

### Task 2: `beringia-core`：配置和路径只有一份

**Files:**
- Create: `crates/core/Cargo.toml`, `crates/core/src/lib.rs`, `crates/core/src/env.rs`
- Modify: `xtask/Cargo.toml`, `xtask/src/main.rs`（从 core 取构建根）
- Test: `crates/core/tests/env.rs`

**Interfaces:**
- Produces:
  ```rust
  pub struct Env { /* root, vars */ }
  impl Env {
      pub fn load(root: &Path) -> Result<Env, EnvError>;                 // 本进程的环境
      pub fn load_with(root: &Path, vars: impl IntoIterator<Item = (OsString, OsString)>) -> Result<Env, EnvError>;
      pub fn get(&self, name: &str) -> Option<&str>;
      pub fn root(&self) -> &Path;
      pub fn path(&self, name: &'static str) -> Result<PathBuf, EnvError>;   // 设了且非空
      pub fn build(&self) -> Result<PathBuf, EnvError>;                      // BERINGIA_BUILD
  }
  ```
- 规则（账本里的裁决，改自原计划“Rust 解析 local.env 并和 env.sh 核对一致”）：
  - 第 5 步之前，`scripts/lib/env.sh`（连同它调用的 `config.py`）仍是配置规则的唯一定义；
  - `Env::load` 以 `set -a` 运行它，收下它留下的环境（`env -0`）；
  - 第 5 步把定义搬进 core，同时删掉 env.sh。
  - 不让两份定义并存：`local.env` 本身是 shell，用了 `: "${X:=...}"` 这种写法，另写一个解析器只能模仿它。

- [x] **Step 1: 写失败的测试** `env.rs`：
  - `local_env_sets_the_build_root`：`local.env` 里有注释、`$VAR` 展开和 `:=` 写法；
  - `defaults_without_a_local_env`；
  - `environment_wins_over_a_default_in_local_env`；
  - `a_bad_instance_is_an_error`：`BERINGIA_INSTANCE=7` 时报 env.sh 自己的错。
- [x] **Step 2:** `cargo test -p beringia-core`：编译失败（没有 `load_with`）。
- [x] **Step 3:** 实现；`xtask` 改用 `Env::load`。
- [x] **Step 4:** `cargo test --workspace` 通过；在没有加载 env.sh 的 shell 里，`cargo xtask build --release` 也能找到构建根。
- [x] **Step 5:** 提交。

### Task 3: `native/` 和 `patches/`

**Files:**
- Move（`git mv`）：
  | 旧 | 新 |
  |---|---|
  | `host/` | `native/linux/host/` |
  | `loader/` | `native/linux/loader/` |
  | `kexts/` | `native/macos/kexts/` |
  | `gpu/cpu-metal/src/bundle/` | `native/macos/metal-plugin/`（第 8 步迁成 Rust 前暂放这里） |
  | `xnu/include/beringia/` | `native/include/beringia/` |
  | `xnu/patches/`, `xnu/series` | `patches/xnu/`, `patches/xnu/series` |
  | `gpu/dxg/patches/mesa/` | `patches/mesa-dzn/` |
  | `gpu/dxg/patches/xnulinux/` | `patches/xnulinux/` |
  | `gpu/cpu-metal/patches/mesa/` | `patches/mesa-lavapipe/` |
  | `gpu/cpu-metal/patches/metal2vulkan/` | `patches/metal2vulkan/` |
  `xnu/` 里剩下的（`xnu/build`、`xnu/hosted` 等）留在原处，第 5、6 步再看去向。
- Modify: 所有引用旧路径的现行文件，包括：
  - `host/Kbuild` 的 `-I$(src)/../xnu/include`，改为 `-I$(src)/../../include`；
  - kext 的 `build.sh`；
  - `gpu/*/scripts/*.sh`、`gpu/dxg/test/ring/run.sh`；
  - `scripts/**`、`tests/**`；
  - CI 的 `xnu-patches` 和 `modules` 两节；
  - 现行文档。
- Test: `tests/tools/test_layout.py` 加 `test_no_old_paths`

- [x] **Step 1:** 写失败的测试 `test_no_old_paths`：现行文件（定义同 Task 1）里，正则 `(^|[^A-Za-z0-9_/])(host|loader|kexts)/|xnu/include|xnu/patches|xnu/series|gpu/dxg/patches|gpu/cpu-metal/patches|gpu/cpu-metal/src/bundle` 没有匹配。`native/`、`patches/` 内部的相对引用不算。
- [x] **Step 2:** 运行 `python3 -I -m unittest tests.tools.test_layout`，该项应失败。
- [x] **Step 3:** 写一个一次性的改写脚本（放 `%TEMP%`，用完删）：按上表替换引用，再逐个看 `git diff`，修正脚本里用相对路径拼出来的位置（如 `$here/../../xnu/include`）。
- [x] **Step 4:** 检查：
  - 先在旧位置 `make clean`，再 `git mv`；
  - `bash scripts/ci/modules.sh` 编出两个模块（两个实例）；
  - `bash scripts/ci/macos-cross.sh` 编出全部 kext 和插件；
  - `bash gpu/remote/scripts/test-loopback.sh dzn` 通过；
  - `git -C /tmp/xnu apply` 全部 `patches/xnu` 能套上（CI 同款）；
  - `tests/tools` 全部通过。
- [x] **Step 5:** 改 `r0/` 里用到旧路径的作业脚本（`grep -l` 列出，逐个改）。`CLAUDE.md`（未跟踪）和 `r0/lessons.md` 里的路径一并改。
- [x] **Step 6:** 提交。

### Task 4: `beringia-abi`：从 C 头文件生成

**Files:**
- Create: `crates/abi/Cargo.toml`, `crates/abi/src/lib.rs`, `crates/abi/src/generated.rs`（生成，提交进仓库，文件头标明“由 `cargo xtask abi` 生成，勿手改”）
- Modify: `xtask/src/main.rs`（`abi` 子命令，依赖 `bindgen`）、根 `Cargo.toml`
- Test: `xtask/tests/abi.rs`

**Interfaces:**
- Produces:
  - `cargo xtask abi`：用 bindgen 处理 `native/include/beringia/abi.h` 和 `bfs.h`，写出 `crates/abi/src/generated.rs`；
  - `cargo xtask abi --check`：不写文件，有差异就以非零退出。
  - `beringia_abi::*`：头文件里的结构体（`#[repr(C)]`，bindgen 自带大小和偏移测试）和常量。

- [x] **Step 1:** 写失败的测试 `abi_is_current`：运行 `cargo xtask abi --check`，退出码为 0。
- [x] **Step 2:** 运行 `cargo test -p xtask`，结果应失败（子命令不存在）。
- [x] **Step 3:** 实现，生成并提交 `generated.rs`。头文件里 bindgen 处理不了的内核类型（若有）用 `blocklist` 加手写的等价定义，写在 `lib.rs` 里并注明原因。
- [x] **Step 4:** `cargo test --workspace` 通过，包括 bindgen 生成的布局测试；CI 的 `app` 一节加 `cargo xtask abi --check`（CI 装 `libclang-dev`）。
- [x] **Step 5:** 提交。

### Task 5: 文档、开机验证、合入

**Files:**
- Modify:
  - `README.md`：仓库结构一节，按 ADR 0015 重写；
  - `docs/architecture.md`：各组件的路径；
  - `docs/adr/0015-rust-first-layout.md`：加“搬到了哪里”对照表；
  - `docs/plan.md`、`docs/superpowers/plans/INDEX.md`；
  - `CLAUDE.md`（r0，未跟踪）：仓库内容一节。

- [x] **Step 1:** 改文档。
- [x] **Step 2:** 排一次开机：一个任务里依次跑 `tests/e2e/chrome-desktop.sh` 和显示验收测试（`ACCEPT_GATE=` 不跑门控）。端到端测试 26/26，显示验收测试的结果和上一次一致。
- [x] **Step 3:** 合入 gpu-main，推送 GitHub main，实验台账记一行，本表第 1 步标为完成。

---

## 第 2 步：`beringia-gpud` 细化计划

**Goal:** `beringia-gpud` 改用 Rust 实现（`crates/gpud`），行为与现有 C 版一致：
- 命令行、环境变量、socket 路径、日志行格式都不变；
- 显示路径的帧率不下降。

做完后删掉 `gpu/remote` 的 C 代码和它的构建脚本。

**Architecture:**
- **上游协议代码保留为 C**（用户 2026-12-13 选择）：
  - xnulinux 的 `server.c` 仍从上游取，用 `patches/xnulinux` 打补丁；
  - 由 `crates/gpud/c/server_glue.c` 编译（`build.rs` 用 `cc` crate）。
- **胶水文件**：
  - 只保留现在 `gpud.c:160-262` 的那组宏重定向（`recv`、`send`、`pthread_create`、46 个 `xm2v_*` 调用、`XR_DISPLAY_*`），然后 `#include "server.c"`；
  - 重定向的目标全部由 Rust 以 `extern "C"` 实现；
  - 钩子的 C 声明放在 `crates/gpud/c/hooks.h`，Rust 一侧的声明由 `cargo xtask bindings` 从它生成，两边不会悄悄不一致。
- **跨进程或跨 guest 边界的格式**：
  - 环、显示、捕获、viewer-link v1/v2 这些格式，从 `gpu/remote/*.h` 移到 `native/include/beringia/` 的 C 头文件，因为 kext 和远端客户端永远是 C/C++；
  - `beringia-wire` 由 bindgen 从这些头文件生成。规则同 `beringia-abi`：kext 或 C 协议代码用到的格式，C 头文件是唯一定义；只在 Rust 程序之间流动的格式，在 Rust 里定义。
- **m2v-bridge 保持现状**：仍是独立 cargo 项目，因为它依赖打过补丁的 metal2vulkan 检出。gpud 照旧链接它的 `libxnu_m2v.so`。
  - 裁决：ADR 0015 写的“含 m2v-bridge”改为第 8 步再定，那时 macOS 一侧也迁过来，两边一起处理。

**Tech Stack:** Rust（`libc`、`cc`、`bindgen`），C 胶水一个文件。

### Global Constraints（第 2 步）

- **对外接口逐项不变**：
  - 命令行：`beringia-gpud [-i N] [-d DEVICE] LOADER ICD_JSON [CACHE_DIR]` 和 `[ADDRESS:]PORT LOADER ICD_JSON [CACHE_DIR]`；
  - 环境变量：`gpu/remote/README.md` 列出的全部，包括 `BERINGIA_GPUD_TRACE`、`BERINGIA_GPUD_DUMP_LIBS`、`BERINGIA_GPUD_PIPELINES`、`DZN_PSO_*` 的设置；
  - socket 路径（`link2_socket_path`）；
  - 每 10 秒的计数行，以及 `tools/perf` 与 `tests` 解析的所有日志行。
- **进程模型不变**：
  - supervisor 为每个 OPEN fork 一个服务进程，`PR_SET_PDEATHSIG`；
  - CLOSE 时 SIGTERM，500 ms 后 SIGKILL；
  - 自己死掉的环标 DEAD；
  - 显示环由 supervisor 自己服务；
  - 第一个暖进程带管线日志（`warm_pipelines`）。
- **性能不退步**：
  - 显示验收测试的帧率，不低于迁移前最后一次的 95%；迁移前在同一镜像上先测一次作基线；
  - 回环 bench 的每次调用耗时不高于 C 版的 110%。
- **测试跟着搬**：`gpu/remote/test/*.c` 的每个测试都在 Rust 里有对应，测试名写在各任务里；`gpu/remote/scripts/test-loopback.sh`、`test-alloc-churn.sh` 照旧能跑（改为调用 Rust 程序）。

### Review Focus（第 2 步）

1. **在多线程进程里 fork 后继续跑 Rust 代码**：子进程里只有 fork 的那个线程，锁的状态可能不一致。测试 `fork_while_stats_thread_runs`：统计线程持锁时开环，子进程照常服务。
2. **guest 那边没了，环的映射失效**（SIGBUS）：supervisor 要把那个环标成 DEAD，不能崩。测试 `ring_sigbus_marks_dead`：在回环设备上截断映射。
3. **钩子签名在 C 和 Rust 之间漂移**：测试 `hooks_are_current`，`cargo xtask bindings --check`。
4. **环的读写序号的内存序**：C 用 volatile 加屏障，Rust 用 `AtomicU32` 的 Acquire/Release。测试 `ring_concurrent_producer_consumer`：两个线程各传 1e6 条消息，不丢不乱。
5. **工具解析的日志行**：测试 `log_lines_parse`。用 Rust 版输出的样本行，跑 `tools/perf` 里各解析器的现有测试。

### Task 2.1: 线上格式进 `native/include`，`beringia-wire`

**Files:**
- 移动：`gpu/remote/{ring,display,capture,viewer_link,viewer_link2}.h` 中跨进程的结构和常量，移到 `native/include/beringia/{ring,display,capture,link,link2}.h`；只属于 C 实现的函数原型留在原处，到 2.8 随 C 代码一起删。
- 修改：所有用到它们的 C/C++（kext 的 `BeringiaFramebuffer`、`gpu/dxg` 的远端客户端、`tools/viewer`、`tools/winview`、`tools/macos`）的 `-I` 和 `#include`。
- 新建：`crates/wire`（MIT，同头文件）。`xtask` 的 `abi` 子命令改名为 `bindings`，一次生成 abi 和 wire 两份，`--check` 同前；CI 跟着改。
- 测试：
  - `xtask/tests/bindings.rs`：`abi_is_current`、`wire_is_current`；
  - `crates/wire/tests/constants.rs`：环头大小、`BGR_SURFACE_*`、`BGR_LINK_F_IN_FB == BGR_DISPLAY_IN_FB`（原 `gpud.c:103` 的静态断言）。

验证：kext、远端客户端、viewer、relay 都能编译（`native/macos/kexts/*/build.sh`、`scripts/build/artifacts.sh --gate display-acceptance`、`make -C tools/viewer`、`tools/winview` 的构建）。

### Task 2.2: `crates/gpud` 骨架：C 胶水和 TCP 模式

**Files:** `crates/gpud/{Cargo.toml,build.rs,src/main.rs,src/hooks.rs,c/server_glue.c,c/hooks.h}`

**Interfaces:**
- `build.rs`：
  - 从环境变量 `BERINGIA_XNULINUX`（xnulinux 检出）和 `BERINGIA_M2V_BRIDGE`（`libxnu_m2v.so` 所在目录）取路径，没设就报错并说明由谁设置；
  - 设置者是 2.8 的构建入口，入口照旧调用 `gpu/dxg/scripts/xnulinux.sh` 准备检出。
- 胶水导出：`int xm2v_server_main(int, char **)`，以及服务一个连接的 `serve`（xnulinux `server.c` 原有的函数，签名照抄）。
- Rust 实现 `hooks.h` 的全部函数：
  - `gpud_recv`、`gpud_send`、`gpud_spawn`；
  - 46 个 `gpud_<op>` 包装，用宏生成，先只透传，2.7 再加追踪；
  - `gpud_display_acquire`、`gpud_display_release`、`gpud_display_upload`；
  - `bgr_gpud_image_register`、`bgr_gpud_image_register_sync`、`bgr_gpud_ring_id`；
  - `gpud_budget_{readback,wait,commit,upload}`。
  这一任务里，没有环时 recv/send 就是 socket 调用；显示钩子返回“不支持”，与现在 TCP 模式下一致。

**测试（先失败）：**
- `tcp_mode_runs_t2_t3`：`test-loopback.sh` 的 TCP 部分（xnulinux 的 t2、t3 走 TCP）用 Rust 程序通过；
- `hooks_are_current`。

### Task 2.3: 环的传输、设备、回环客户端

**Files:** `crates/gpud/src/{ringio.rs,device.rs}`，`crates/gpud-loopclient`（cdylib，产出 `libxnu_m2v_ring.so`，取代 `loopclient.c`）

**Interfaces:**
- `ringio`：
  - 在一块共享内存上读写消息，去掉或加上 T1 的 8 字节对齐填充（行为同 `ringio.c`）；
  - eventfd 门铃；
  - `pub struct RingIo` 的 `recv(&mut self, buf: &mut [u8]) -> io::Result<usize>`、`send(&mut self, buf: &[u8]) -> io::Result<usize>`。
- `device`：
  - 打开 `/dev/beringia-gpuN` 或 `loop:PATH`；
  - 读记录（`beringia_gpu_rec`）；
  - ioctl `BERINGIA_GPU_IOC_CLOSED` 等，常量取自 `beringia-abi`。

**测试（先失败）：**
- `ringtest` 的各项（原 `test/ringtest.c`），改写为 Rust 单元测试；
- `ring_concurrent_producer_consumer`；
- `loop_device_records`；
- `test-loopback.sh` 的 `t2-ring`、`t3-ring`、`bench-ring`，用 Rust 的回环客户端。

### Task 2.4: supervisor

**Files:** `crates/gpud/src/{supervisor.rs,serving.rs,warm.rs}`

**行为：** 同 `gpud.c` 的以下函数：
- `on_record`、`serve_ring`、`mark_dead`、`reap`；
- `warm_start`、`warm_hand`、`warm_pipelines`；
- `on_ring_sigbus`、`shutdown_rings`、`supervise`；
- 实例的选择：`-i`，否则 `BERINGIA_INSTANCE`，否则 0。

**测试（先失败）：**
- `close_kills_after_500ms`；
- `dead_ring_waits_for_guest_close`；
- `fork_while_stats_thread_runs`；
- `ring_sigbus_marks_dead`；
- `warm_process_takes_the_first_open`；
- `test-loopback.sh` 的 supervisor 被 kill -9 那一项（客户端 12 ms 内看到连接重置）；
- `test-alloc-churn.sh`；
- `capture_open`（原 `test/capture_open_test.c`）。

### Task 2.5: 显示环

**Files:** `crates/gpud/src/display/{mod.rs,images.rs,present.rs,fb.rs,link1.rs}`

**行为：** 同 `gpud.c:674-1880`：
- 图像表：通过 socketpair 和 memfd 登记；
- 同步登记和它的确认；
- PRESENT 的处理：图像与 PRESENT 的关系、待定帧、seed 差；
- 帧缓冲的回退；
- PRESENTED 回答，没有空位时丢弃并计数；
- viewer-link v1 的发布（原 `viewer_link.c`）；
- 显示统计。

**测试（先失败）：**
- 各种关系与待定帧的单元测试（用 `display_image_relation`、`display_pending_resolve` 的现有注释列出的情形）；
- `display-readback-ring` 和 `display-readback-local`（原 `test/display_readback.c`）；
- `readback-offload`（原 `test/readback_offload.c`）；
- `bgr10-ring`（原 `test/bgr10.c`）。

### Task 2.6: 捕获环、surface 表、viewer-link v2

**Files:** `crates/gpud/src/capture/{mod.rs,ring.rs,surface.rs}`, `crates/gpud/src/link2.rs`

**测试（先失败）：**
- `capture_ring_*`（原 `test/capture_ring_test.c`）；
- `capture_surface_*`（原 `capture_surface_test.c`）；
- `capture_rings_*`（原 `capture_rings_test.c`）；
- `capture_chain_*`（原 `capture_chain_test.c`，包括 1080p 端到端速率那一项）。

### Task 2.7: 诊断：追踪、预算、库转储、快照

**Files:** `crates/gpud/src/{trace.rs,budget.rs,shots.rs,present_dump.rs}`

**行为：** 同 `gputrace.c`、`shots.c`、`present_dump.c`，以及 `gpud.c` 的 budget 函数。环境变量和输出格式按 `gpu/remote/README.md`。

**测试（先失败）：**
- `log_lines_parse`；
- `trace_lines_match_readme`；
- `budget_percentiles`。

### Task 2.8: 切换、删除旧代码、文档、开机验证

**Files:**
- 修改：`tools/build/artifacts.py`。`gpud` 的构建者改为 `cargo xtask build --release -p beringia-gpud -p beringia-gpud-loopclient`，由它准备 xnulinux 检出和 bridge 路径（取代 `gpu/remote/scripts/build.sh`）。
- 修改：`gpu/remote/scripts/test-loopback.sh`、`test-alloc-churn.sh`，改用 Rust 的产物。
- 删除：`gpu/remote/*.c`、`*.h`（已移走的格式除外）、`gpu/remote/test/*.c`、`gpu/remote/scripts/build.sh`。
- 修改：`gpu/remote/README.md`（移到 `crates/gpud/README.md`），以及 `docs/architecture.md` 和 `tests/tools` 里引用旧文件的测试。

**开机：** 一个任务，在同一个镜像上两次开机：
- 端到端测试 26/26；
- 显示验收测试（`ACCEPT_GATE=`），帧率不低于基线的 95%。

基线在 2.1 开工前用 C 版测一次，同一任务的形式。

**收尾：** 合入 main、推送，实验台账记一行，路线表第 2 步标为完成。

### 第 2 步的执行记录（与上文计划不同的地方）

- 驱动 gpud 的 C 测试程序（`bench.c`、`bgr10.c`、`display_readback.c`、`readback_offload.c`、`capture_*_test.c`）没有删，
  移到 `crates/gpud-loopclient/tests/c`，由 `cargo xtask gpud` 构建：它们是照 `xnu_m2v.h` 的 C API 写的 guest 替身，删掉就少了
  守护进程的集成测试。其余测试按模块迁成 Rust（`crates/gpud/tests`）。
- 回环设备的消息格式进了 `native/include/beringia/gpu_loop.h`（C 测试程序和 Rust 都用，一处定义）。
- 两条帧链路的客户端一半在 `native/linux/link`，`shots.c` 在 `tools/viewer`，捕获代理的发送端在 `tools/macos`；
  `tools/winview` 的 `vail-feed`（假守护进程）改成 `crates/gpud/examples/vail-feed.rs`，用守护进程自己的服务端。
- `BERINGIA_GPUD_OUT` 默认改为每个 worktree 自己的 `$BERINGIA_BUILD/gpud`（原来的 `$BERINGIA_WORK/gpu/remote` 是所有 worktree 共用的）。
- 发现并根治的旧问题：`_FORTIFY_SOURCE` 下胶水文件的 `#define recv` 会把 glibc 的内联包装改名；`test-loopback.sh` 的
  `capture-open` 在 `pipefail` 下必然中途退出；C 版的追踪文件在进程结束时丢掉缓冲的尾部。


## 第 3 步：Windows 一侧细化计划

**Goal:** macOS 的桌面改由 Windows 上的 Rust 程序 `beringia-windows.exe` 显示（一个普通的 Windows 窗口，带标题栏），取代 WSLg 里的
viewer；帧经 Rust 的 `beringia-relay` 从 gpud 到 Windows，键盘和指针沿同一条路回到 macOS。声音播放器并入 `beringia-windows.exe`。
`tools/winview` 里还在用的 C/C++（relay、presenter）迁成 Rust；已有结论的实验程序移进存档文件夹 `experiments/windows-display/`，不迁也不删。

**用户的决定（2026-12-13）：**
- “桌面改由 Windows 窗口显示”：WSLg viewer（`tools/viewer`）删掉，不迁。
- “放个实验程序存档文件夹，这些不迁移也不删”：144 Hz 生成器 `winview.exe`、`feed-server`、`shm-server`、`winfeed`、VAIL v1 的
  relay/pool 和 `vail_share/import/map/open/sections/views`、`vail_pool_matrix`、`dxgi_capture`，以及只服务于它们的文件。

**现状（2026-12-13 核实）：**
- 客户路径：`scripts/run/desktop.sh` → `scripts/lib/display.sh` 的 `display_side_start` 启动 WSLg viewer（`tools/viewer/viewer.c`，
  Wayland 客户端，读 viewer link v1，键盘指针直接写 `/dev/beringia-input`）、gpud 和声音（`beringia-audiod` → `beringia-sound.exe`）。
  viewer 的窗口关掉，运行就结束（`desktop.sh:138`）。
- 显示验收测试自己启动 viewer（`tests/acceptance/display-acceptance.sh:74-85`，`--view-only --fps`），帧率从 `viewer.log` 量
  （`tools/debug/rates.py`）。端到端测试走软件帧缓冲路径（`chrome-demo.sh` → `experiment.sh`，没有 gpud、没有 viewer），这一步不碰它。
- 原生 Windows 一路只跑通过实验：gpud → viewer link v2 → `vail-relay2`（在 WSLg 的 system distribution 里，因为只有那里挂着
  `/mnt/shared_memory`，`virtiofs dax`）→ VAIL v2 共享段 → `beringia-presenter.exe`；两个窗口 23.2 fps（run `20261213-051207`）。
- **relay 写不到输入设备**：system distribution 里 `/mnt/wslg/distro/dev` 只读，只有 14 个基本设备节点，没有 `beringia-*`
  （2026-12-13 在本机看过）。所以 `vail-relay2 --input-device` 的默认值 `/dev/beringia-input` 在那里不存在，原生一路的输入从来没有到过
  macOS。本步从根上改：输入记录沿 viewer link v2 上行交给 gpud，由 gpud 写进本实例的输入设备。
- 同一条输入记录现在有三份定义：主机模块的 `struct bh_input_event`（`native/linux/host/include/beringia/host.h:234`）、
  `vail_pool_v2.h` 的 `input_event_wire`、`tools/input/inject.py` 的 `struct.Struct("<IIiiIIQ")`。

**Architecture:**
- **一条帧路径**：gpud 把显示环的帧作为 viewer link v2 的 **surface 0** 发布（现在发给 link v1 的同一处），窗口捕获的 surface 仍是
  1..16。relay 把它们都写进同一个 VAIL v2 段；`beringia-windows` 把 surface 0 显示在桌面窗口里，其余照旧是各自的无边框窗口
  （Route C 的窗口路径，搬自 `presenter_v2.cpp`）。viewer link v1 没有用户了，连同它的头文件和 C 客户端一起删。
- **一条控制连接**：Windows → relay 的 AF_HYPERV 连接带 ACK、STOP 和输入；relay 把 ACK 和输入经 link v2 的 socket 上行给 gpud。
- **一处定义**：VAIL v2 段的格式进 `native/include/beringia/vail2.h`，输入记录用 `host.h` 的 `bh_input_event`，都由
  `cargo xtask bindings` 生成进 `beringia-wire`；Windows 和 Linux 两端都用这份 Rust 定义。
- **crate：**
  - `crates/relay`（`beringia-relay`）：Linux 程序，目标 `x86_64-unknown-linux-musl`，静态链接，因为它在 system distribution
    （另一个发行版、另一份 libc）里运行。
  - `crates/windows`（`beringia-windows`）：Windows 程序，目标 `x86_64-pc-windows-gnu`，`windows` crate（Win32、D3D11、DXGI、WASAPI）。
    `crates/sound` 的代码并进来，成为它的 `sound` 模块，`crates/sound` 删除。
  - `crates/shots`（`beringia-shots`）：截图和 `frames.tsv` 的格式，从 `crates/gpud/src/shots.rs` 移出，gpud 的帧转储和桌面窗口的
    帧转储共用。
- **构建**：`cargo xtask windows` 产出 `$BERINGIA_BUILD/windows/beringia-windows.exe` 和 `beringia-relay`；
  `cargo xtask test-windows` 交叉编译 `beringia-windows` 的测试，复制到 `$BERINGIA_WIN_DIR` 后经 WSL 互操作在 Windows 上运行。

**Tech Stack:** Rust（`windows` 0.62，与 `crates/sound` 同版本；`libc`；musl 目标），`bindgen`。

### Global Constraints（第 3 步）

- **入口和用法不变**：用户照旧运行 `sudo scripts/run/desktop.sh`，不多一步；关掉桌面窗口就结束运行（同 `desktop.sh:138` 对 viewer 的处理）。
  Windows 程序照 `beringia-sound.exe` 的做法复制到 `$BERINGIA_WIN_DIR` 再启动（`display.sh` 的注释：Windows 程序要从 Windows 盘上运行）。
- **按键**：同 `viewer.c:13-14`：Windows 键是 Command，Alt 是 Option；按键按位置（扫描码）换成 HID usage，不按字符。
- **画面**：桌面窗口按 macOS 显示器的宽高比缩放，居中，多出的部分留黑；指针坐标经同一个变换换算到 macOS 的点。
  进程声明 Per-Monitor V2 DPI 感知。
- **实例**：都按实例编号 N 区分（`docs/adr/0009-two-instances.md`）：link v2 socket 不变（`crates/gpud/src/display/link2.rs` 的
  `socket_path`），段名 `beringia-vail2`（N ≥ 1 时 `beringia-vail2-N`），控制端口 `47839 + N`，声音端口照旧 `47851 + N`。
- **格式版本**：`BGR_LINK2_VERSION` 3 → 4，`VAIL2_VERSION` 3 → 4；surface 表从 16 项扩到 17 项（下标就是 surface id，0 是桌面），
  两种头都要放得进各自的 4 KiB 头页（静态断言）。
- **性能门槛**（基线：第 2 步验收 run `20261213-141835`）：桌面窗口每秒显示的新帧数不低于 39.71（viewer 41.8 的 95%）；
  capture-probe 两段不低于 34.01 和 35.06（35.8、36.9 的 95%）。
- **测试跟着搬**：`vail_relay2_test.py` 的每一项在 `crates/relay/tests` 里有对应；`vail2_present_test.py` 的每一项在
  `crates/windows/tests` 里有对应；测试名写在各任务里。仓库里不新增 Python。
- **删除和存档**：本计划列出的删除，用户确认计划即确认删除；存档文件夹里的文件用 `git mv` 移入，保留历史。
- **许可证**：新 crate 用它们取代的 C/C++ 的许可证（GPL-2.0-only），`crates/wire` 不变。
- **提交**：信息不带任何 Claude/Anthropic 的协作行；按文件名 `git add`；开发在 `tmp/sound`，第 3.8 的开机验证通过前不合入 main。

### Review Focus（第 3 步）

1. **Windows 缩放不是 100%，或窗口不是 16:9**：画面要按比例居中，指针点在黑边上要夹到画面边上，不能偏。
   测试 `pointer_maps_through_letterbox_at_150_percent`（3.5）。
2. **按着键或鼠标键时切走焦点**（Alt+Tab、点到别的窗口）：macOS 收不到抬起，键会一直按着。失去焦点时，所有按着的键和鼠标键都要发抬起。
   测试 `focus_loss_releases_held_keys_and_buttons`（3.5）。
3. **Windows 键**：窗口有焦点时它是 Command，不能弹开始菜单；窗口没焦点时不拦截。
   测试 `windows_key_is_command_only_while_focused`（3.5）。
4. **上一次运行留下的 relay 或段**（崩溃、强退以后再开）：新 relay 要么替换掉死掉的那个留下的段文件和 socket，要么在另一个活着的
   relay 占着同一实例时拒绝启动并说明原因，不能两个 relay 写同一个段。
   测试 `stale_section_of_a_dead_relay_is_replaced`、`second_relay_for_an_instance_refuses`（3.3）。
5. **桌面窗口最小化或卡住、不再 ACK**：gpud 的显示环照常应答 PRESENT，帧按计数丢弃，不阻塞；恢复后一帧之内显示最新的帧。
   测试 `unacked_desktop_frames_are_dropped_not_blocking`（3.2）、`restore_shows_the_newest_frame`（3.5）。

### Task 3.1: 格式：VAIL v2 段、输入记录、link v2 第 4 版

**Files:**
- 移动：`tools/winview/vail_pool_v2.h` → `native/include/beringia/vail2.h`。`input_event_wire` 去掉，改用 `host.h` 的 `bh_input_event`；
  `VAIL2_INPUT_*`、`VAIL2_INPUT_KEEP` 改为 `host.h` 里输入类型的常量（若 `host.h` 没有，就加在 `host.h`，主机模块是第一使用者）。
- 修改：`native/include/beringia/link2.h`：第 4 版；surface 0 是桌面（显示器 1），1..16 是窗口；`BGR_LINK2_MAX_SURFACES` 17；
  新消息 `BGR_LINK2_INPUT`（7，客户端 → 服务端）：消息头加一条 `bh_input_event`。
- 修改：`xtask` 的 bindings 输入加 `vail2.h` 和 `host.h`，重新生成 `crates/wire`。
- 测试 `crates/wire/tests/constants.rs`：
  - `vail2_header_fits_its_page`：`VAIL2_SURFACE_OFF + 17 * VAIL2_SURFACE_BYTES <= VAIL2_DATA_OFF`；
  - `link2_header_fits_its_page`；
  - `input_record_is_32_bytes`：`size_of::<bh_input_event>() == 32`，字段偏移与 `inject.py` 的 `"<IIiiIIQ"` 一致；
  - `xtask/tests/bindings.rs` 的 `wire_is_current` 照旧。

验证：主机模块照旧编译（`make -C native/linux/host`），`cargo test -p beringia-wire`。

### Task 3.2: gpud：桌面走 link v2，输入写进设备，link v1 删除

**Files:**
- 修改：`crates/gpud/src/display/`：显示环发布帧的地方（现在调 `LinkServer::publish` 的那处）改为 `Link2Server` 发布 surface 0；
  surface 0 的两个槽没有空闲时（Windows 一侧没 ACK），这一帧丢弃并计数，不等待。
- 修改：`crates/gpud/src/display/link2.rs`：收 `BGR_LINK2_INPUT`，按 `vail_relay2.c:555-577`（`relay_input_valid`）的规则校验，
  写进本实例的输入设备（`/dev/beringia-input`，N ≥ 1 时 `/dev/beringia-inputN`）；设备第一次打不开时记一行原因，之后计数。
  每 10 秒的计数行加 `inputs`、`input_invalid`、`input_errors`、`desktop_dropped`。
- 删除：`crates/gpud/src/display/link.rs`、`crates/gpud/tests/link.rs`、`native/include/beringia/link.h`、`native/linux/link/viewer_link.{c,h}`。
- 移动：`native/linux/link/viewer_link2.{c,h}` → `crates/gpud-loopclient/tests/c/`（只剩 `capture_chain_test.c` 用它）；
  `native/linux/link/` 删除。
- 移动：`crates/gpud/src/shots.rs` → `crates/shots/src/lib.rs`（`beringia-shots`），gpud 改为依赖它。
- 测试（先失败）`crates/gpud/tests/link2.rs`：
  - `desktop_frames_are_surface_0`：显示环发布一帧，客户端收到 surface 0 的 FRAME，几何与显示器一致；
  - `unacked_desktop_frames_are_dropped_not_blocking`：客户端不 ACK，连发 10 帧，发布调用都在 1 ms 内返回，`desktop_dropped == 8`；
  - `input_record_is_written_to_the_device`：客户端发一条 `BGR_LINK2_INPUT`，临时文件（代替设备）里恰好是那 32 字节；
  - `invalid_input_is_counted_not_written`：类型为 9 的记录不写入，`input_invalid == 1`。

验证：`crates/gpud/scripts/test-loopback.sh dzn` 全部通过（同第 2 步）；`cargo xtask bindings --check`；三种 clippy 配置。

### Task 3.3: `beringia-relay`

**Files:** `crates/relay/{Cargo.toml,src/main.rs,src/section.rs,src/link.rs,src/control.rs}`，`crates/relay/tests/relay.rs`

**Interfaces:**
- 命令行：同 `vail-relay2`（`vail_relay2.c:931-963`）去掉 `--input-device`、`--object-root`，加 `--instance N`：
  `beringia-relay --instance N --vm GUID [--link PATH] [--section NAME] [--section-bytes N] [--mount DIR] [--port N]
  [--control PATH] [--connect-timeout S] [--stall-ms MS]`；`--link`、`--section`、`--port` 的默认值由实例编号推出（见全局约束）。
- 行为：同 `vail_relay2.c` 的文件头注释：每个 surface 两个 VAIL 槽、seqlock、按 `{surface_id, frame, epoch}` 收 ACK 后释放并上行、
  重复或过期的 ACK 不释放不上行、UNMAP、STOP、500 ms 未 ACK 的槽释放；另外把控制连接上的输入记录原样经 link v2 上行。
- 启动时在 `--mount` 下取实例锁（`beringia-relay-N.lock`，`flock`）：拿不到就退出，说明哪个进程占着；拿到后删掉旧的段文件再建。
- 就绪行照旧：`VAIL2_RELAY_READY file=... path=...`。

**测试（先失败）**：`vail_relay2_test.py` 的每一项，对着 `beringia-gpud` 库里真的 `Link2Server`，段建在临时目录，控制走 `--control` 的
unix socket；名字沿用原测试的阶段名：`setup_maps_the_pool`、`frame_is_copied_into_a_vail_slot`、`ack_frees_and_goes_upstream`、
`duplicate_late_and_wrong_epoch_acks_are_dropped`、`unmap_frees_the_region`、`stop_freezes_the_section`、`stall_releases_after_500_ms`、
`surface_that_does_not_fit_is_refused_whole`，加上：
- `input_goes_upstream`：控制连接发一条输入，`Link2Server` 收到同样的 32 字节；
- `stale_section_of_a_dead_relay_is_replaced`；
- `second_relay_for_an_instance_refuses`。

验证：在本机 system distribution 里实际启动一次（`wsl.exe --system -u wslg -- /mnt/wslg/distro$BERINGIA_BUILD/windows/beringia-relay ...`），
看到就绪行。

### Task 3.4: `beringia-windows`：段、控制连接、窗口 surface、声音

**Files:** `crates/windows/{Cargo.toml,src/main.rs,src/section.rs,src/hvsock.rs,src/control.rs,src/render.rs,src/surfaces.rs,src/sound/}`；
`crates/sound/src/{jitter,wire,win}.rs` 移到 `crates/windows/src/sound/`，`crates/sound` 删除；`xtask/src/windows.rs`

**Interfaces:**
- 命令行：`beringia-windows.exe --instance N --vm GUID [--view-only] [--fps] [--seconds N] [--title TEXT] [--no-sound]
  [--control-tcp HOST:PORT]`。`--control-tcp` 只给测试用（同 `presenter_v2.cpp` 的说明）。
- `section`：按会话的 `BaseNamedObjects` 打开 `WSL\<VM>\wslg\<段名>`，只读映射；按 `vail2.h` 的 seqlock 读一个 surface 的最新帧；
  魔数、版本、大小、槽偏移不对时报错退出（同 `vail_map2.cpp` 的检查）。
- `hvsock`：AF_HYPERV 连接（VM GUID + 由端口推出的服务 GUID），声音和控制共用，代码来自 `crates/sound/src/win.rs`。
- `surfaces`：surface 1..16 的窗口，行为同 `presenter_v2.cpp` 和 `window_manager.cpp`（epoch 或几何变化时重建、离开段时销毁、
  16 个上限和驱逐、Alt+F11、Alt+拖动、关窗口只隐藏并停止 ACK），输入映射同 `input_bridge.cpp`。
- `sound`：同现在的 `beringia-sound.exe`（连 `47851 + N`，断了重连，audiod 消失 10 s 后结束），在后台线程里运行；`--no-sound` 关掉它。
- `cargo xtask windows`、`cargo xtask test-windows`（见 Architecture）。

**测试（先失败）**，`crates/windows/tests/`，经 `cargo xtask test-windows` 在 Windows 上运行：
- `section.rs`：测试进程自己建一个页文件段（`CreateFileMapping`）当假生产者；`vail2_present_test.py` 第 1 阶段的每一项：
  `surfaces_are_listed`，以及 `missing_section`、`bad_magic`、`bad_version`、`size_over_256_mib`、`size_over_the_mapping`、
  `slot_out_of_bounds` 都报错；
- `surfaces.rs`：第 2、3 阶段的每一项，经 `--control-tcp`：`one_borderless_topmost_window_per_surface`、
  `each_frame_presented_once_and_acked_after_present`、`epoch_change_rebuilds_the_window`、`surface_leaving_destroys_its_window`、
  `cap_evicts_hidden_then_rejects`、`alt_f11_hides_and_shows`、`input_is_mapped_onto_the_hid_axes`；
  另加 `control_connects_after_the_relay_starts_late`（先启动程序，2 s 后才开控制端点）；
- 声音：`crates/sound` 的现有测试（`jitter`、`wire`）随代码移过来，在 Linux 上照跑。

### Task 3.5: 桌面窗口

**Files:** `crates/windows/src/{desktop.rs,input.rs,keyhook.rs,dump.rs}`；`crates/windows/examples/poke.rs`

**Interfaces:**
- `desktop`：surface 0 的窗口。普通的可调大小的窗口，标题 `Beringia`（N ≥ 1 时 `Beringia N`）加每秒的帧率；起始时最大化；
  按全局约束缩放和留黑；没有 surface 0 时显示黑色和一行“等待 macOS”。窗口关掉，进程退出（码 0）。
- 帧率：每秒在日志打一行；进程结束时打 `beringia-windows: N frames in S s: R fps`（同 viewer 的 `beringia-viewer: ...` 行，
  `rates.py` 改读它）。`--fps` 只决定每秒那一行，不在画面上画（Windows 窗口有标题栏，viewer 画角标是因为 WSLg 不显示标题）。
- `input`：`pub fn map_pointer(client: (i32, i32), client_size: (u32, u32), guest: (u32, u32)) -> (u32, u32)` 返回 HID 0..32767；
  按键扫描码 → HID usage 的表（与 `inject.py` 的 HID 码一致）；滚轮 120 单位一格；失去焦点时发出所有按着的键和鼠标键的抬起。
  `--view-only` 时不发任何输入。
- `keyhook`：窗口有焦点时装低级键盘钩子，Windows 键交给 macOS 当 Command；失去焦点时卸下。
- `dump`：环境变量 `BERINGIA_WINDOWS_DUMP=DIR`、`BERINGIA_WINDOWS_DUMP_MS`：把显示过的帧按 `beringia-shots` 的格式写出（取代
  `BERINGIA_VIEWER_DUMP`）。
- `examples/poke.rs`：`poke --instance N move X Y | click X Y | key NAME`，用 `PostMessage` 把合成输入发给桌面窗口（3.8 的开机验证用）。
- viewer 的 `--bench`、`--read`、`--no-flush`、`--fb`、`--size`、`--link` 不搬：它们属于读帧缓冲的 Wayland 路径，那条路径删了。

**测试（先失败）**：
- `pointer_maps_through_letterbox_at_150_percent`：窗口 2400x1500，画面 1920x1080：(0, 75) → (0, 0)，(2399, 1424) → (32767, 32767)，
  黑边上的点夹到边上；
- `focus_loss_releases_held_keys_and_buttons`：按下 A 和左键后失去焦点，输出依次是 A 抬起、左键抬起；
- `windows_key_is_command_only_while_focused`；
- `restore_shows_the_newest_frame`（经 `--control-tcp`）：最小化期间假生产者发 30 帧，恢复后下一次 Present 的是第 30 帧；
- `frame_count_line_parses`：结束行能被 `rates.py` 的新规则读出。

### Task 3.6: 不开机的吞吐量检查（门槛）

**Files:** `crates/gpud/examples/link2-feed.rs`（假 gpud：用 `Link2Server` 按给定帧率发布 surface 0，1920x1080，每帧内容不同）；
`crates/windows/tests/README` 里写明怎么跑。

- 在本机：`link2-feed` 在用户 distribution，`beringia-relay` 在 system distribution，`beringia-windows.exe` 在 Windows，
  各跑 60 s。
- **通过条件**：源 60 fps 时，桌面窗口每秒新帧 ≥ 57（95%）；relay 每帧拷贝 p95 < 8 ms；没有被拒的 ACK。
- 源 144 fps 时只记录，不作门槛（以后 144 Hz 的工作用）。
- 不通过就停下，把测得的各段耗时报给用户，不进 3.7（那时整个方案要重新看）。
- 结果记进实验台账。

### Task 3.7: 切换客户路径、删除、存档、文档

**Files:**
- 修改 `scripts/lib/display.sh`：
  - `display_prereq` 查 `beringia-windows.exe`、`beringia-relay`、WSL 互操作和 `/mnt/wslg`；
  - `display_side_start` 启动 gpud（不变）、relay（`wsl.exe --system -u wslg`，实例锁已在 relay 里）、`beringia-windows.exe`
    （复制到 `$BERINGIA_WIN_DIR`，传 `--instance`、`--vm "$(wslinfo --vm-id -n)"` 和调用者给的选项）和 audiod（只剩 Linux 一侧，
    播放由 `beringia-windows.exe` 负责）；
  - `display_side_stop` 结束它们。
- 修改 `scripts/run/desktop.sh`：等的是 `beringia-windows.exe` 的进程。
- 修改 `tests/acceptance/display-acceptance.sh`：不再自己启动 viewer，改用 `display_side_start DIR acceptance --view-only --fps`；
  测完两段之后加一段输入检查（3.8）。
- 修改：`tools/debug/rates.py`（读 `windows-*.log` 的结束行；字段 `viewer` 改名为 `window`，同时改它的使用者）、
  `tests/tools/test_rates.py`、`tests/gates/preflight.py`（`beringia-viewer` 换成 `beringia-windows.exe`）、
  `tests/gpu/display_write_check.py`（窗口帧率经 `rates.py`）、`tools/build/artifacts.py`（新的 `windows` 构建项；去掉 viewer、
  winview、sound 三项；两个 gate 的输入）、`tools/build/e2e_provenance.py`、`tests/gpu/route-c-e2e.py` 和
  `route-c-docs-check.py`（relay 和 presenter 两段改跑 `cargo test -p beringia-relay` 和 `cargo xtask test-windows`）、
  `tests/tools/test_desktop_entry.py`、`tests/tools/test_audiod.py`。
- 删除：`tools/viewer/`（`viewer.c`、`viewer-dump.{c,h}`、`fbgen.c`、`shots.{c,h}`、`Makefile`、`.gitignore`）、
  `scripts/lib/viewer.sh`、`tests/tools/test_viewer_{check,overlay,dump}.py`、`tools/audio/build-windows.sh`、
  `tools/winview/{vail_relay2.c,presenter_v2.cpp,window_manager.{cpp,h},input_bridge.{cpp,h},vail_relay2_test.py,vail2_present_test.py}`、
  `tools/winview/`。`tests/tools/test_shots.py` 去掉对 C 的对照，只留 `shots.py` 和 `beringia-shots` 的对照。
- 存档（`git mv` 到 `experiments/windows-display/`）：`winview.cpp`、`feed_server.c`、`feed_protocol.h`、`shm_server.c`、
  `shm_protocol.h`、`winfeed.c`、`vail_relay.c`、`vail_pool.h`、`vail_share.cpp`、`vail_import.cpp`、`vail_map.cpp`、`vail_map2.cpp`、
  `vail_open.cpp`、`vail_sections.cpp`、`vail_views.cpp`、`vail_pool_write.c`、`vail_pool_read.cpp`、`vail_pool_matrix.py`、
  `vail_present_test.py`、`vail_relay_test.py`、`dxgi_capture.cpp`、`build.sh`、`build-vail.sh`、`crates/gpud/examples/vail-feed.rs`、
  `tools/perf/link-fps.c`，以及它们要的 link v1 文件的副本（`viewer_link.{c,h}`、`link.h`，取自 3.2 删除前的提交）。
  `experiments/windows-display/README.md`：每个程序是什么、证明了什么、记录在哪（README 原有的测量段落搬过来，带 run id 和日期）、
  最后一次能构建的提交；写明不在任何构建和测试里、不维护。
- 文档：`README.md` 和 `docs/zh-CN/README.md` 的目录表（`crates/relay`、`crates/windows`、`crates/shots`、`experiments/`；去掉
  `tools/viewer`、`tools/winview`、`native/linux/link`）、`crates/README.md`、`crates/windows/README.md`（新：用法、按键、帧和输入的路径）、
  `crates/relay/README.md`（新）、`docs/usage.md`、`docs/debugging.md`、`tools/README.md`、`tools/audio/README.md`、
  ADR 0015 加“第 3 步搬了什么”一表、`docs/current-issues.md`（原生一路的输入问题如在其中，按 3.8 的结果更新）、
  `scripts/run/chrome-demo.sh` 的提示（软件帧缓冲路径照旧指向 `tools/input/viewer.py`，那是第 9 步的事）。

验证：Linux 一侧全部测试和三种 clippy；`cargo xtask test-windows`；`route-c-docs-check --skip-probes`；`test_layout`；
`git grep` 查不到 `tools/viewer`、`tools/winview`、`beringia-viewer`、`viewer_link`（存档文件夹、`docs/research`、已完成的计划除外）。

### Task 3.8: 开机验证与收尾

**开机：** 一个任务，同一个镜像上两次开机：
1. 端到端测试（`tests/e2e/chrome-desktop.sh`，软件帧缓冲路径，这一步没有改它，照例作为门槛）：26/26，0 panic。
2. 显示验收测试（`ACCEPT_GATE=`）：
   - 帧率达到全局约束的门槛（桌面窗口、capture-probe 两段）；
   - 两段测完以后的输入检查：`poke` 把指针移到 (200, 200) 再到 (1500, 800)，各点一次空白桌面；gpud 的 `inputs` 计数增加，
     `tests/e2e/fbcheck.py` 看到两处 64x64 的框里指针出现；
   - 0 panic。
   `desktop.sh` 与验收测试共用 `display_side_start`，所以不单独再开一次机；它自己的接线由 `test_desktop_entry.py` 查。

**收尾：** 合入 main、推送，实验台账记一行，路线表第 3 步标为完成，ADR 0015 和本节写执行记录。

### 第 4 步的执行记录

- 测试先搬：`crates/audiod/tests/audiod.rs`、`crates/fsd/tests/protocol.rs`（15 项）先对 C 守护进程通过，再换成 Rust 的。
- 设备路径（`tests/fs/run.sh`，经 `native/linux/host/fs.c` 和测试模块 `tests/fs/kmod`）第一次是 14/15：`daemon_alive` 第三次打开
  `/dev/beringia-fs-guest` 时一直 busy。对照任务（job `fsd-device-ab`）里 C 版和 Rust 版各两次都一样失败，是测试客户端的缺陷：
  关闭设备客户端只放下自己的句柄，读线程还停在测试模块的 `g_read` 里（它在环存在期间一直等），文件没有释放（`g_release` 才清
  `g_open`）。`1985ec6` 让关闭时用信号叫醒读线程。旧的 `fstest.py` 从不在流结束前关闭设备客户端，所以以前没碰到。
- e2e 第一次是 24/27（run `20261214-155412`）：`beringia-exec`、`beringia-fs`、`sound-plays` 都是 `/dev/beringia-chan` busy。控制面板
  以 solar 身份开着通道多路复用器，e2e 以 root 另开一个（多路复用器的 socket 按 uid 分）。`be0fe52` 让 e2e 以树的所有者身份用
  通道，与面板共用；复跑 27/27（run `20261214-161455`）。
- 显示验收（run `20261214-160759`）：声音（播放器连上，窗口收到 4586 ms）和输入通过；帧率是窗口中位数 36.0、探针 33.9/33.8，
  低于第 3 步定的门槛（39.90/35.44/38.10）。第 3 步的 run 是 macOS 25A353、内核 `e3ea48f1`，现在是 25F80、内核 `31ba86f9`；
  这一步只换了主机上的声音和文件守护进程。原因未核实，记在 `docs/current-issues.md`，第 5 步的开机验证关掉面板再比。

### 第 3 步的执行记录（与上文计划不同的地方）

- 输入检查不看 `fbcheck.py` 的指针框：present2 下帧缓冲里是旧帧（`docs/research/2026-12-04-06-worklog.md`），看不到指针。改看三处：
  gpud 的 `inputs` 计数、主机输入环取空（`queued 0`）、macOS 输入 kext 的 `BeringiaHIDDevice: first input record`
  （`native/macos/kexts/BeringiaInput/BeringiaInput.cpp:249`）。验收窗口保持 `--view-only`，`poke` 用注册消息 `BeringiaPoke`
  送指针，它在 view-only 下也收，之后走真实路径（letterbox、控制连接、relay、gpud、设备）。
- gpud 以树的所有者身份写输入设备，所以 `boot.sh` 把 `/dev/beringia-input`（0660 root）也交给所有者，与 gpu/chan/fs/audio 一样。
- 链路没有空位的帧（窗口还没显示前两帧）回答 DROPPED 并计入显示环统计行末的 `link_full`，不再回答 UNKNOWN（UNKNOWN 的意思是
  “没有 GPU 图像，显示帧缓冲”，`native/include/beringia/display.h:48`）。
- relay 不再校验输入，由 gpud 在写设备前校验（`crates/gpud/src/display/link2.rs` 的 `input_valid`）；relay 的实例锁是以段文件命名的
  抽象 unix socket，不是挂载目录里的锁文件。
- `display.sh` 拆出 `display_window_start`（只起窗口和 relay），给自己起 gpud 的 T12 试验（`ws-metal-trial.sh`）用；WSLg
  PulseAudio 的兜底去掉（窗口是必需的，它播放声音），audiod 的 PulseAudio 模式留给手工使用。
- `tools/perf/chrome-set.sh` 的 drag-viewer 测量随 WSLg viewer 删除；`tools/build/e2e_provenance.py` 只留 `summary`
  （Windows 一侧是登记的构建产物 `windows`，由 `check_artifacts` 核对）。
- 3.4 与 3.5 合成一次提交：桌面窗口和窗口 surface 共用程序的循环、窗口过程和输入路径。
- 开机：第一次显示验收（run `20261213-194559`）在启动第 6 个托管 CPU 时结束（XNU 10 s 内等不到它，`docs/current-issues.md`
  的已知问题，第二次出现）；任务被 WSL 重启打断后自动重跑，重跑的 e2e 在正常关机时一个托管 CPU 卡在 XNU 的自旋锁里，Linux
  RCU 停顿而 panic（run `20261213-200519`，同一文件的另一条）。两者都不经过这一步改的代码；显示验收单独再跑一次通过。

