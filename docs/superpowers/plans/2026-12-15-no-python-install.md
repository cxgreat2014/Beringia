<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 安装全程不跑 Python：计划

> 2026-12-15，用户选定“第 2 层”：用户机器上从 `beringia setup` 到开机，Beringia 不执行任何 Python。Ubuntu 基础镜像自带的
> python3.12 留着（Canonical 的 WSL 根文件系统里有 `/usr/bin/python3.12`，`release/base/ubuntu-noble-wsl-amd64-wsl.rootfs.tar.gz`
> 里查到）。做完接着做一键安装。
> 2026-12-16 用户批准本计划；按用户同日定的工作顺序（[工作顺序](2026-12-13-work-order.md)），Task 1–5 在迁移第 9 步里做（不开机），
> Task 6 并入下一次合并开机。文中 file:line 是起草时 gpu-main `0b2b7ce` 的，动工时按当时的代码核对。

## 现状（2026-12-15 查过的，file:line 为 gpu-main `0b2b7ce`）

| 环节 | 跑的 Python | 来源 |
|---|---|---|
| `beringia start` | 发布包里不跑：`release_tree(&root) \|\| check_artifacts.py`（`crates/cli/src/desktop/desktop.rs:186`） | — |
| `setup` image.warm | `tools/build/check_artifacts.py`，没有短路（`crates/cli/src/install/warm.rs:520`） | Beringia |
| `setup` toolchain：droidvm | `DroidVM:scripts/setup-env.py sdks`、`DroidVM:compat/xnu-linux/scripts/setup-linux.py fetch`（`toolchain.rs:171`） | DroidVM `524d27b` |
| `setup` toolchain：appleclang | `setup-appleclang.py fetch`、`extract`（`toolchain.rs:449`） | DroidVM |
| `setup` xnu.build | `darwin-tool.py`：`binx86/{xcrun,target-clang,target-clang++,target-iig,plutil,ditto}` 都链到它（`toolchain.rs:384`），编译 XNU 时每次调编译器都经过它；它读 OpenStep 格式 plist 用 pip 包 openstep_parser（`toolchain.rs:38`） | DroidVM |
| XNU 的 makefile | `override PYTHON := /usr/bin/python3`（`toolchain.rs:523`）；XNU 里 `$(PYTHON)` 只见于 lldbmacros 的语法检查（`xnu-recover/makedefs/MakeInc.rule:133`）。会不会执行：未核实 | XNU |
| 面板 | 只在开发者模式的测试队列（`crates/app/src/backend/wsl.rs:533`） | Beringia（不在用户路径） |

DroidVM 这几个脚本共 908 行，读过后要做的事都不复杂：下载并核对、按固定提交 git 检出、从苹果 CLT 安装包的 PBZX 负载里解出
`libclang_rt.cc_kext.a`，以及编译期的参数转发和 plist 转换。我们只用到其中一部分：不用 Darling，不用 iig——我们给垫片的配置里
没有 `appleclang` 一项，`target-iig` 一被调用就会报错，而 XNU 一直编得过，说明它从未被调用（Task 6 用 strace 核实）。
DroidVM 顶层没找到许可证文件：这里是照它的行为用 Rust 重写，不复制代码。

## 目标

- 用户机器上 `beringia setup`（全部十步）和 `beringia start` 期间，没有一次 execve 运行 python。
- 发布包 `/opt/beringia` 里不再有 Beringia 的 .py；发布包与工具链的软件包清单不再列 `python3-pip`。
- 编译出的 XNU 与改动前一致：同一棵源码树，编译器收到的参数逐条相同。

非目标：开发者路径上的 Python（`artifacts.sh` 构建产物、调试和性能工具、测试）——留给迁移第 9 步。去掉 Ubuntu 自带的 python3。

## 任务

### Task 1：发布包上 setup 不再跑产物检查

`warm.rs` 与 `desktop.rs` 一样：发布包（`release_tree`）的产物由 `cargo xtask release` 构建并检查过，不再跑
`check_artifacts.py`。两处合成一个函数 `artifacts_fresh(env, owner) -> bool`（`crates/cli/src/desktop/display.rs` 或
`run/common.rs`），开发树照旧调用 Python。测试：发布树上该函数不起任何进程（注入的 `Sys` 记录为空）。

### Task 2：Darwin 工具适配器改成 Rust

`beringia` 程序按 argv[0] 分派（main 的第一件事，不读配置）：
- `target-clang`、`target-clang++`：去掉 `drop_args`，加 `extra_args`；没有 `-target` 时补 `GUNYAH_APPLE_TARGET`
  （默认 `arm64-apple-ios16.0`）；不是只编译时加 `-fuse-ld=<ld>`；只编译时补 `-Wno-error=unknown-warning-option`；
  `MACOS_CCACHE` 时走 ccache，`-MJ` 记录用 `-fdriver-only` 单独写；`GUNYAH_TOOL_TRACE` 记录命令行。最后 exec。
- `xcrun`：`-sdk`/`--sdk`、`-verbose`；`--show-sdk-path`、`--show-sdk-version`；`-find`；`dwarfdump`、`c++filt`
  转给 LLVM；其余按 `tools` 表 exec，不认识的报错。
- `plutil`：`-lint [-s] FILE`；`-convert binary1|xml1|json -o OUT|- FILE`，以及 `-convert FMT -s FILE`（原地）；
  `-extract KEY raw -n FILE`。读 XML、二进制（`plist` crate，cli 已依赖）和 OpenStep 格式（新写一个小解析器）。
- `ditto SRC DST`：复制目录（保留符号链接）或文件。
- `target-iig`：报错“不支持”（与现在一样会失败；Task 6 核实从未调用）。

`toolchain setup` 的 shims 一步把这六个名字链到 `beringia` 本身（`std::env::current_exe()`），不再下载 openstep 的 wheel，
`linux-toolchain.json` 去掉 `python_deps`。测试：每个分支按上面的规则各一条（参数进、命令出，不真 exec）；OpenStep 解析
（字典、数组、带引号与不带引号的字符串、`<…>` 数据、注释）；plist 三种格式互转。

### Task 3：DroidVM 的三个下载脚本改成 Rust

`toolchain.rs` 的 droidvm、appleclang 两步不再调 Python，改为读 DroidVM 检出里的锁文件，自己做：
- SDK：`DroidVM:configs/env.lock.json` 的 `downloads.macosx-sdk`——下载（aria2c，没有就先取静态版本，按用户 2026-12-13 的规定）、
  核对 sha256、`tar -x`；`git.ios-sdks` 按固定提交检出（sparse、`--filter=blob:none`）。
- Linux 工具源码：`DroidVM:compat/xnu-linux/linux/sources.json` 里不带 `sparse_path` 的各项，按固定提交检出并核对干净。
- AppleClang 的内核运行库：`DroidVM:compat/xnu-linux/linux/appleclang-sources.json` 的 `apple` 一项——下载、核对大小与 sha256，
  从 `payload_offset` 处的 PBZX 负载（`crates/formats` 的 pbzx、cpio）只解出 `usr/lib/clang/*/lib/darwin/libclang_rt.cc_kext*.a`。
  不下载 Darling（我们不用）。`kext_runtime()` 照旧找 `libclang_rt.cc_kext.a`。

检出的公共部分（init、remote、fetch 固定提交、检出、核对 HEAD）与现有 `refs()` 合成一个函数。测试：三个锁文件的解析
（用 DroidVM `524d27b` 的真实文件做夹具，不含苹果的内容）；PBZX 负载按文件名筛选（合成的小样本）。

### Task 4：发布包与清单

- `xtask/src/release.rs` 的 `PACKAGES` 和 `toolchain.rs` 的 `PACKAGES` 去掉 `python3-pip`（`python3` 也从我们的清单去掉：
  我们不再需要它，基础镜像里仍有）。
- `/opt/beringia`：`git archive` 排除 `*.py`（release.rs），`cargo xtask release --check` 加一条：包里没有 `.py`。
- 文档：`docs/release.md`、`crates/cli` 里写着“DroidVM's own Python”的注释、`docs/current-issues.md` 若有相关行。

### Task 5：XNU 编译一致性（不开机）

改动前后各编一次 XNU（同一源码树），用 `GUNYAH_TOOL_TRACE` 记下 target-clang 收到并转出的命令行，两份逐行相同；
内核与 kext 的 Mach-O 段大小一致（时间戳、UUID 之外）。

### Task 6：端到端核实（一次开机批次，和一键安装的首次验收合并）

1. 在这个提交上跑显示路径验收（`cargo xtask release` 要它），再 `cargo xtask release --version 0.1.0` 出运行环境包。
2. 导入成一个新发行版（`wsl --import BeringiaTest2 …`），以用户身份 `strace -f -e trace=execve -o …` 跑
   `beringia setup`（十步，含三次预热开机）和 `beringia start --json` 到桌面。
3. 通过标准：strace 里没有任何 `python` 的 execve；桌面在 60 s 内出现；`target-iig` 与 `$(PYTHON)` 都没被执行。

这一步要几次开机（上次同样的 setup 用了约 2.5 小时：runq `20261214-115340`…`140141`）。一键安装的首次验收也要从发布包装起，
到时候复用这次的发行版和记录，不再重复从头装。

## 风险

- XNU 编译里有 Python 垫片之外的地方调 python（Task 6 的 strace 会暴露）：出现就按同样办法改，或在计划里加一项。
- OpenStep 解析与 openstep_parser 行为不同：Task 5 的逐条比较与 plutil 输出比较能发现。
