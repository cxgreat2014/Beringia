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
| 1 | 骨架：根工作区，`app/*` 移入 `crates/`，`native/`、`patches/`，`beringia-core`、`beringia-abi`、`xtask` | 本文下半部分 | 完成：`ffdca86`，e2e 26/26（run `20261213-071506`） |
| 2 | `beringia-gpud`（含 m2v-bridge）、`beringia-wire`（第一个用户是 gpud，所以在这一步建） | 待写 | |
| 3 | Windows 一侧：`beringia-relay`、`beringia-windows`（桌面窗口取代 WSLg viewer 和 C++ presenter；声音播放器并入） | 待写 | |
| 4 | `beringia-audiod`、`beringia-fsd` | 待写 | |
| 5 | 入口：`scripts/run`、`scripts/lib` 并入 `beringia` | 待写 | |
| 6 | 镜像：`tools/disk`、`tools/kc`、`build-container.sh`、`warm-golden.sh` 并入 `beringia-image` | 待写 | |
| 7 | macOS 里的程序：`beringia-guest`（chand、捕获、声音插件、测试窗口和探针） | 待写 | |
| 8 | Metal 插件（`objc2`） | 待写 | |
| 9 | `xtask`（构建产物、调试、性能工具）和剩下的测试；仓库里不再有 Python | 待写 | |

无边界窗口（[2026-12-13-borderless-windows.md](2026-12-13-borderless-windows.md)）排在第 9 步之后，届时按新布局改写它的文件表。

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
