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

- [x] 完成（2026-12-16，分支 `tmp/artifacts`，`646864c`）：做法比上面更彻底——构建产物的登记和检查整个迁成 Rust
  （`crates/artifacts`），`warm.rs`、`desktop.rs` 都在进程内检查（`crate::run::common::stale_artifacts`），开发树也不再跑
  Python；发布树照旧跳过。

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

- [x] 完成（2026-12-16，分支 `tmp/no-python`，`28aff0c`；shims 一步在 `e9f7dcb`）。`crates/cli/src/darwin/`：按启动路径
  （`AT_EXECFN`，即脚本看到的 argv[0]）分派。与 darwin-tool.py 并排比较（假编译器在 PATH 上，合成 plist）：501 组参数，489 组
  退出码、输出与文件相同；其余 12 组是认可的差异：XML 里带空格的 `<integer>`（Python 的 int() 容忍，Rust 拒绝）7 组；
  `-extract raw` 取字典、数组或数据（Python 打印 repr，Rust 报错，与 macOS 的 plutil 一样）4 组；ditto 复制文件进已有目录时目录的
  mtime 是运行时刻（比较脚本的产物）1 组。另外：exec 前 SIGPIPE 恢复默认；报错文字不同（都退出 1）；`target-iig` 都报错。
  这次比较用的是当时照 openstep_parser 逐步写的 OpenStep 读法，下一条换掉了它；换后重跑这 501 组（2026-12-16）：416 组相同，
  新多出的 73 组都是下一条列出的格式裁定（字典最后一项缺 `;`、不加引号的串里有 `?`、`=`，顶层值之后还有内容等，旧读法收下，新读法照格式拒绝）。
- [x] OpenStep 读法重写（用户 2026-12-16 决定）：旧的 `openstep.rs` 未读即删，按格式本身重写（苹果的 “Old-Style ASCII Property
  Lists”、GNUstep 与 CoreFoundation 对格式的描述：字典 `{ k = v; }` 每对以 `;` 结尾，数组 `( a, b )` 末尾可多一个逗号，带引号
  字符串的转义 `\\ \" \n \t \r \a \b \f \v`、一到三位八进制、`\U` 加一到四位十六进制（代理对合成一个字符），其他字符前的
  反斜杠去掉；不带引号的字符串只能是 `A-Z a-z 0-9 _ $ / : . -`；`<…>` 十六进制数据；`//`、`/* */` 注释；顶层任一值，之后只许空白
  与注释）。`LICENSES/openstep_parser.txt` 与 NOTICE.md 的那一条删掉。与 openstep_parser 2.0.3 黑盒比较（固定的 wheel，sha256
  核对过，装在临时 venv 里只调用 `OpenStepDecoder.ParseFromString`，不读其代码；比较 darwin-tool.py 的做法——解析后
  `plistlib.dumps` 成 XML——和 `beringia` 作 `plutil -convert xml1` 的输出、退出状态）：不含下列差异的随机 plist 6000 个全部相同；
  加上手写 84 个和含差异的随机及变异输入 9000 个，共 15084 个，13265 个相同，1819 个不同，每个都落在下面的类别里，裁定都是
  按格式（也是 macOS 的 plutil，即 CoreFoundation 的读法）：
  - 旧的不认、新的认：顶层 `{` 前的空白或注释；顶层不是字典（数组、字符串、数据）；`//` 注释；连着的两个 `/* */`（旧的读出空串
    或报错）；以 `\\` 结尾的字符串（旧的认为引号被转义，报错）；`<0F BD>` 这样带空格的数据。
  - 值不同：键里的转义（旧的原样保留，键里的 `\"` 还会报错）；`\r \a \b \f \v`、八进制、`\U`、其他字符前的反斜杠（旧的原样保留；
    `\a\b\f\v` 得到控制字符，转 XML 时照 plistlib 报错）；`\\t`、`\\n`（旧的先把 `\\` 变成 `\` 再当 `\t` 解一次）；`<hex>`
    （旧的是字符串 `"<…>"`，新的是数据）。
  - 旧的认、新的拒绝：`}` 前少了 `;`；顶层值之后还有文字；不带引号的字符串里有集合外的字符（`+ @ ! ' ( { = "`、非 ASCII）；空的
    键或值（`{ = b; }`、`{ a = ; }`、`(,)`）；单数位或非十六进制的 `<…>`；`\U` 后没有数字、落单的代理、大于 `\377` 的八进制。
  已知与 CoreFoundation 不同（未核实是否有输入用到）：八进制大于 `\177` 时取 Latin-1 字符，CF 按 NeXTSTEP 编码；`\U` 后没有数字、
  落单的代理 CF 照收，这里拒绝；CF 认可的 strings 文件写法（`key;`、顶层不带花括号）这里拒绝（旧的也拒绝）。

### Task 3：DroidVM 的三个下载脚本改成 Rust

`toolchain.rs` 的 droidvm、appleclang 两步不再调 Python，改为读 DroidVM 检出里的锁文件，自己做：
- SDK：`DroidVM:configs/env.lock.json` 的 `downloads.macosx-sdk`——下载（固定版本的静态 aria2c，见下）、
  核对 sha256、`tar -x`；`git.ios-sdks` 按固定提交检出（sparse、`--filter=blob:none`）。
- Linux 工具源码：`DroidVM:compat/xnu-linux/linux/sources.json` 里不带 `sparse_path` 的各项，按固定提交检出并核对干净。
- AppleClang 的内核运行库：`DroidVM:compat/xnu-linux/linux/appleclang-sources.json` 的 `apple` 一项——下载、核对大小与 sha256，
  从 `payload_offset` 处的 PBZX 负载（`crates/formats` 的 pbzx、cpio）只解出 `usr/lib/clang/*/lib/darwin/libclang_rt.cc_kext*.a`。
  不下载 Darling（我们不用）。`kext_runtime()` 照旧找 `libclang_rt.cc_kext.a`。

检出的公共部分（init、remote、fetch 固定提交、检出、核对 HEAD）与现有 `refs()` 合成一个函数。下载一律用一个固定的静态
aria2c（用户 2026-12-16 决定：不用 apt 的 `aria2`，不用系统里的 aria2c，大文件不退回 curl）：`toolchain setup` 先用 curl 取
一个静态 x86_64 Linux 构建（版本、URL、大小、sha256 像 `DROIDVM_COMMIT` 一样固定在 `crates/core/src/rules.rs`），核对大小与
sha256，解开、加执行权限，放在工具链目录下，再用它下 SDK 和 CLT 包。测试：三个锁文件的解析（测试里现做的合成锁文件，形状与
`524d27b` 的相同、值是编的，仓库里不放 DroidVM 的文件；另一条测试核对合成文件用到 `524d27b` 用到的每个键，每个键要么被读、
要么列为不读）；PBZX 负载按文件名筛选（合成的小样本）；aria2c 固定版本的核对（合成的 zip：大小错、sha256 错、正确的，不联网）。

- [x] 完成（2026-12-16，`e9f7dcb`）。`pinned()` 统一所有检出（含 `refs()`），锁里带 `also`、`submodules`、`am`、`apply`、
  `ancestor` 的项拒绝（Beringia 取的项都没有）。测试：本地仓库检出（稀疏、无 blob、换提交、脏树、缺提交），合成文件的下载核对，
  做出来的 SDK 包解开一次，合成 PBZX/cpio 负载只解出 `libclang_rt.cc_kext*.a`（`crates/testdata` 加 `pbzx`、`cpio_odc`）。
  与 Python 版产出同一棵树，Task 5 在用户机器上核对（真下载 SDK 与 CLT 包没有在这里做）。
- [x] 下载与夹具（用户 2026-12-16 决定）：下载只用固定的静态 aria2c——abcfy2/aria2-static-build 的 1.37.0 发布附件
  `aria2-x86_64-linux-musl_static.zip`（5407608 字节，sha256 `e0a09b12…b499a`，`rules.rs` 的 `ARIA2C_*`），curl 取来、核对、
  解到 `$BERINGIA_TOOLCHAIN/aria2/aria2c`；`aria2` 从工具链和发布包的 `PACKAGES` 都去掉（发布包里再没有用它的地方；
  `cargo xtask release` 在构建机上用 aria2c 取基础镜像，那是构建机自己的，不变），工具链的清单加 `curl`。这个附件在这里
  真下载过一次：大小与 sha256 与固定值相同，`aria2c --version` 是 1.37.0（静态链接，OpenSSL 3.6），并用它经 HTTPS 下载了同一
  文件、sha256 一致。aria2 是 GPL-2.0-or-later 加 OpenSSL 例外，记在 NOTICE.md。DroidVM 的三个锁文件
  （`crates/cli/tests/fixtures/droidvm-524d27b/`）删掉，测试改用现做的合成锁文件（见 Task 3 正文）。

### Task 4：发布包与清单

- `xtask/src/release.rs` 的 `PACKAGES` 和 `toolchain.rs` 的 `PACKAGES` 去掉 `python3-pip`（`python3` 也从我们的清单去掉：
  我们不再需要它，基础镜像里仍有）。
- `/opt/beringia`：`git archive` 排除 `*.py`（release.rs），`cargo xtask release --check` 加一条：包里没有 `.py`。
- 文档：`docs/release.md`、`crates/cli` 里写着“DroidVM's own Python”的注释、`docs/current-issues.md` 若有相关行。

- [x] 完成（2026-12-16，`9d08556`）。发布包与工具链的清单去掉 `python3`、`python3-pip`。`/opt/beringia` 删去 `*.py`，
  `prebuilt/`、`kernel/` 之外；`--check` 查同一条。不留例外：Task 1 在下面，
  `warm.rs` 不再跑 `check_artifacts.py`（测试 `xtask/tests/release.rs` 查这两处）。
- [x] 计划外的一处（2026-12-16，`62f3a4a`）：setup 的 kc.link 一步跑 `native/macos/kexts/*/build.sh`，八个脚本都用
  `python3 -I -c 'import plistlib…'` 检查 Info.plist，改为 `$BERINGIA_TOOLCHAIN/binx86/plutil -lint -s`。

### Task 5：XNU 编译一致性（不开机）

改动前后各编一次 XNU（同一源码树），用 `GUNYAH_TOOL_TRACE` 记下 target-clang 收到并转出的命令行，两份逐行相同；
内核与 kext 的 Mach-O 段大小一致（时间戳、UUID 之外）。

- 注意（2026-12-16 核对 darwin-tool.py 与 Rust 版）：`GUNYAH_TOOL_TRACE` 只记不含 `-c` 的命令行，编译行不在里面。
  比较改用 `strace -f -e trace=execve`：两版最后都以同样的 argv exec LLVM 的 clang 与 ld64，比这些 execve 即可。
  改动前后各编一次到不同的 `BERINGIA_BUILD`，把两个目录名换成同一个记号后排序逐行比较；再比较内核与 kext（先 `cmp`，
  不同再比 `llvm-size -m`）。Task 3 同时在这里核对：用新程序在另一个目录取一遍 DroidVM 的依赖，和 Python 取的比。命令
  （WSL，solar；`NEW` 是本分支 release 构建的 `beringia`；`DV`、`TC` 取 `beringia env --shell` 里的 `BERINGIA_DROIDVM`、
  `BERINGIA_TOOLCHAIN`；每次改 `BERINGIA_BUILD` 后先用 `beringia env --shell` 确认生效）：

  ```sh
  T=/home/solar/beringia-work/t5; mkdir -p $T
  # Task 3：同样的检出、同样的文件
  BERINGIA_DROIDVM=$T/dvm $NEW toolchain setup droidvm appleclang
  for d in toolchains/sdks/ios-sdks toolchains/linux-sources/bootstrap_cmds-linux toolchains/linux-sources/cctools-port-linux; do
    echo "$d $(git -C $DV/$d rev-parse HEAD) $(git -C $T/dvm/$d rev-parse HEAD)"; done
  tree() { (cd $1 && find toolchains/sdks toolchains/linux-sources -name .git -prune -o -printf '%p %s %m %l\n' | sort); }
  diff <(tree $DV) <(tree $T/dvm)
  kext() { (cd $1/toolchains/linux/appleclang/apple-tools && find . -name 'libclang_rt.cc_kext*' -exec sha256sum {} + | sort -k2); }
  diff <(kext $DV) <(kext $T/dvm)
  # Task 2：改动前（binx86 链到 darwin-tool.py）编 XNU 与 kext，记下 execve
  readlink $TC/binx86/target-clang
  BERINGIA_BUILD=$T/before strace -f -qq -s 65536 -e trace=execve -o $T/before.xnu beringia xnu build
  for k in native/macos/kexts/*/build.sh; do   # 在 main 的树里跑
    BERINGIA_BUILD=$T/before BERINGIA_CLI=$(command -v beringia) strace -f -qq -s 65536 -e trace=execve -o $T/before.$(basename $(dirname $k)) $k; done
  # 改动后：shims 链到 NEW，同样编一次（kext 用本分支树里的 build.sh）
  $NEW toolchain setup shims; readlink $TC/binx86/target-clang
  BERINGIA_BUILD=$T/after strace -f -qq -s 65536 -e trace=execve -o $T/after.xnu $NEW xnu build
  for k in native/macos/kexts/*/build.sh; do
    BERINGIA_BUILD=$T/after BERINGIA_CLI=$NEW strace -f -qq -s 65536 -e trace=execve -o $T/after.$(basename $(dirname $k)) $k; done
  # 比较：编译器与链接器收到的参数（去掉 pid、环境块、目录名）
  norm() { grep -E 'execve\("[^"]*/(clang|clang\+\+|x86_64-apple-darwin-ld)",.* = 0$' $1 |
    sed -E "s/^[0-9]+ +//; s#, 0x[0-9a-f]+ /\* [0-9]+ vars \*/\)#)#; s#$2#BUILD#g" | sort; }
  for f in $T/before.*; do x=${f##*/before.}; diff <(norm $f $T/before) <(norm $T/after.$x $T/after) >/dev/null && echo "$x same" || echo "$x DIFFERENT"; done
  K=xnu/obj/DEVELOPMENT_X86_64/kernel.development
  cmp $T/before/$K $T/after/$K || diff <(llvm-size-21 -m $T/before/$K) <(llvm-size-21 -m $T/after/$K)
  for k in $T/before/kexts/*/*.kext/Contents/MacOS/*; do a=${k/before/after}; cmp $k $a || diff <(llvm-size-21 -m $k) <(llvm-size-21 -m $a); done
  ```

  `strace` 未必装着（`sudo apt install strace`）。apple-tools 里 Python 版解出整个 CLT 负载、新版只解出 kext 运行库，所以只比
  `libclang_rt.cc_kext*`。

- [x] 完成（2026-12-16，不在用户 PC 上，在 GitHub 的 ubuntu-24.04 上：`.github/workflows/toolchain-compare.yml`、
  `scripts/ci/toolchain-compare.sh`，手动触发；用户同日同意临时把分支推上 GitHub 跑完即删）。运行 49871778331（`fresh=true`：
  setup 自己下载一切，curl 取固定的 aria2c，aria2c 取 SDK 与 CLT 包），改动前为 main `d3587ab`：
  - Task 3：7 个检出的 `git rev-parse`、101,934 行的 `find` 清单、kext 运行库的 sha256 都相同；
  - 编译与链接命令：setup 493、fakeroot 64、XNU 1275 条、每个 kext 都逐条相同（临时文件名与 strace 的对齐空白归一后）；
  - 二进制：内核只有 `__TEXT,__const` 里版本串的编译时间和随之变的 LC_UUID 不同，`llvm-size -m`、其余各节、装载命令、符号表都同；
    kext 只有调试映射里目标文件的修改时间不同；`target-iig` 两边都没被执行。

### Task 6：端到端核实（一次开机批次，和一键安装的首次验收合并）

1. 在这个提交上跑显示路径验收（`cargo xtask release` 要它），再 `cargo xtask release --version 0.1.0` 出运行环境包。
2. 导入成一个新发行版（`wsl --import BeringiaTest2 …`），以用户身份 `strace -f -e trace=execve -o …` 跑
   `beringia setup`（十步，含三次预热开机）和 `beringia start --json` 到桌面。
3. 通过标准：strace 里没有任何 `python` 的 execve；桌面在 60 s 内出现；`target-iig` 与 `$(PYTHON)` 都没被执行。

- 不开机的一半已在 Task 5 的同一次运行里查过（2026-12-16，运行 49871778331，改动后的 setup、KDK 导入、`xnu prepare`、
  kext 都没有 Python）：**不通过**。`xnu.build` 一步里有 19 次 Python 的 execve，都是苹果自己的构建脚本，不是 Beringia 的或
  DroidVM 的：
  - `xnu fakeroot` 的 AvailabilityVersions（12 次）：它的 Makefile 跑 `python3 refer-AvailabilityVersions/availability
    --av_version Local --preprocess …` 一次，再对 11 个模板各跑一次 `build/availability/availability --preprocess`；
  - `availability.pl`（6 次）：装进 SDK 的 `usr/local/libexec/availability.pl` 就是同一个 Python 脚本（shebang
    `#!/usr/bin/env python3`），XNU 的 `bsd/sys/make_symbol_aliasing.sh:79,97` 以 `--ios`、`--macosx` 调它；
  - XNU 的 `$(PYTHON)`（1 次）：`osfmk/mach/Makefile:464` 跑 `xnu:tools/vm_sanitize_enforcement.py`（`makedefs/MakeInc.cmd:329`
    定义 `PYTHON`）——起草时“未核实”的那一条，它会跑。
  用户 2026-12-16 定的做法：改成 Rust（Task 7）。开机的一半仍并入合并开机。

- [x] 开机的一半（2026-12-17，用户的 PC，发行版 `BeringiaTest`，`D:\wsl\BeringiaTest`；本分支的 0.1.0 运行环境包）：
  - **没有 Python**：两次 `beringia setup`（第一次 image.warm 因另一发行版留下的 dnsmasq 占了 192.168.77.1 失败，去掉它后重跑
    只补 image.warm）共 39,772 次成功的 execve，`python` 的 execve 0 次（连失败的尝试也没有），`.py` 0，`target-iig` 0，
    cmake/ninja 0；`beringia start` 的 strace 同样没有。setup 约 75 分钟（不是 2.5 小时）。
  - 首个包缺 `beringia-displays-agent`，`beringia start` 一开始就拒绝：已在 main 修（`7be96993`，包里带上它、显示门控要它），
    重出的包按控制面板的更新办法换进 `/opt/beringia`，`runtime.link` 链好。
  - **桌面**：同一代码在用户原有发行版和黄金镜像上，`beringia start` 19.4 s 到桌面（login 18.2 s；runq
    `20261217-045803`）。新装的发行版里停在登录窗口：两个镜像的登录状态（autoLoginUser、kcpassword 的散列、设置完成标记）逐项
    相同；不同在 Windows 窗口：它一直在等中继的显示 section（`NtOpenSection … beringia-vail2: 0xc0000034`），中继发的 8 帧没人
    确认，WindowServer 停住，loginwindow 不登录。手动起同一个窗口立即连上。这是窗口与中继的问题（`docs/current-issues.md`），
    不在本计划的改动里（窗口和中继与 main 相同），所以本计划合入，桌面一项随那个问题核实。
    **2026-12-17 更正并结项**：原因不是窗口，是那次安装开机时没有 DSMOS key——setup 的 key 来自命令行环境变量，配置里没有
    `paths.osk_file`，`beringia start` 就不带 key 开机，苹果的受保护程序（loginwindow 在内）卡在解密页的 pager 里
    （`2026-12-17-fresh-install-login.md` Task 4）。修复后（`7db30be`、`28bb118`）新装的发行版两次到桌面：25.8 s、12.7 s
    （run `20261217-095404`、`20261217-095448`）。

这一步要几次开机（上次同样的 setup 用了约 2.5 小时：runq `20261214-115340`…`140141`）。一键安装的首次验收也要从发布包装起，
到时候复用这次的发行版和记录，不再重复从头装。

### Task 7：苹果的三个 Python 构建脚本改成 Rust（不开机）

用户 2026-12-16 定：Task 6 查出的三个脚本改成 Rust，setup 里不再跑 Python。三个都是苹果的，许可证是 APSL 2.0，和 Beringia 的
GPL-2.0-only 不兼容，所以**不读、不译它们的代码**：只读它们的用法、它们读的数据和模板、它们写出的东西和调用它们的地方
（AvailabilityVersions 的 Makefile、CMakeLists.txt，XNU 的 `make_symbol_aliasing.sh`、`osfmk/mach/Makefile`），脚本本身当黑盒
（`python3 -I`）在大量输入上运行，和 Rust 版逐字节比。

| 原来跑的 Python | 换成 | 接入处 |
|---|---|---|
| AvailabilityVersions 的 `availability --preprocess`（CMake、Ninja 调 12 次） | `crates/cli/src/darwin/availability.rs`：读 `availability.dsl`，九个模板指令，`install` 按 CMakeLists.txt 的布局安装 11 个头文件、Kernel.framework 的 8 个链接和 `AppleInternal` | `beringia xnu fakeroot` 进程内调用，这一步不再跑 make、cmake、ninja |
| SDK 里的 `usr/local/libexec/availability.pl --ios`、`--macosx`（`make_symbol_aliasing.sh` 调） | 同一模块的查询：`beringia` 以 `availability.pl` 为名启动时（`darwin/mod.rs`，按 AT_EXECFN）读身旁的 `availability.dsl` 作答 | fakeroot 与 SDK 里的 `availability.pl` 改成链到 `beringia` 的链接，旁边放一份 `availability.dsl`（setup 原本就替换 SDK 里这个文件） |
| XNU 的 `$(PYTHON) tools/vm_sanitize_enforcement.py X_server.c …` | `crates/cli/src/darwin/vm_sanitize.rs`，即 `beringia xnu vm-sanitize-check` | makeconfig：`override PYTHON := <beringia>`、`override VM_SANITIZE_ADOPTION_CHECK := xnu vm-sanitize-check`；别的 `$(PYTHON)` 规则（lldbmacros 的语法检查，没被执行）会因为没有这个子命令而失败，不会跑 Python |

XNU 的编译不再设 `PYTHONPATH`（DroidVM 的 pyhook，只对 Python 有用）。

行为怎么定的（都是黑盒运行加比较）：

- AvailabilityVersions：数据文件逐种写法（注释、空白、`-flag`、`k=v`、参数个数、平台重定义、版本格式与顺序检查、版本集）、
  每个指令的每个参数、命令行（argparse 的前缀匹配、互斥、重复的选项名）都单独试过，再做随机差分：随机的数据文件（合法的
  与故意写错的）和随机的模板，比退出码、stdout、写出的文件（stderr 只比有没有，参考实现那里是 Python 的 traceback）。
  结果：真实数据上 11 个模板逐字节相同，27 种命令行里只有 `-h` 的帮助文字不同（argparse 的排版，不复刻）；最终版本上随机
  差分 2 个种子共 6,000 次比较（其中 624 次产出非平凡的头文件），0 处不同。之前的种子查出并改掉了两类不同（共 33 处）：
  选项名重复时参考实现建不起命令行解析器，任何调用都以 1 退出（21 处）；版本号里两个数之间可以是任意一个非数字字符、数字
  可以是任何文字的十进制数字（`1-2`、`0x10.1`、`٣.0`，12 处）。
- vm_sanitize：参数检查、豁免名单（按参数原样匹配）、`.c` 换成 `.h` 读、25 个“安全类型”及其顺序（从 XNU 里 2,993 个
  `_t` 名字逐个试出）、分隔符（空白、`,`、`:`、`;`；括号、`*`、`[` 不算）、MIG 回复结构里 `reserved` 一行的例外、最后的
  说明文字都单独试过；再对本地用 MIG 生成的 20 个真实服务端文件，以及随机改坏的（安全类型插在随机位置、`_ut` 改成 `_t`）
  做差分：最终版本上 2 个种子共 366 次比较，0 处不同（之前 `-h` 被 clap 当成帮助，已关掉）。
- 已知差异，都不在真实数据和模板里：`--help` 的文字；失败时 stderr 的文字（参考实现是 traceback，退出码相同）；
  `minVersion` 这类选项只收整数写法（参考实现按 Python 字面量求值）；数字 64 位；vm_sanitize 最后一段说明里脚本路径换成
  `beringia xnu vm-sanitize-check`。

本地另外核对（不在仓库里，苹果的文件只放在临时目录）：在同一份 refer-AvailabilityVersions 上，`make install`（CMake、Ninja）
装出的目录树与 `beringia xnu fakeroot` 装出的逐项相同（模式、链接目标、sha256），只差 `availability.pl`（文件换成链接）和多出的
`availability.dsl`；XNU 的 `make_symbol_aliasing.sh` 用两种 `availability.pl` 生成的 `_symbol_aliasing.h` 相同。单元测试用合成数据
（`crates/cli/tests/fixtures/availability/`，期望输出是参考实现对同一合成数据的输出）；变异检查 6 处（版本顺序的比较、短版本号
的范围、`maxVersion` 的开闭、`;` 是否分隔、`reserved` 例外、`AppleInternal` 的模式）都被测试抓到。

- [x] GitHub 核实（2026-12-16，`toolchain-compare.yml` 加了这一项的比较：两边各记下 build/availability 的头文件、fakeroot 的
  整棵树〔模式、链接目标、sha256〕、SDK 里 `availability.pl` 的回答；AFTER 上再把苹果的脚本本身〔`python3 -I`，不在 strace
  里〕和 `beringia` 在同样的真实输入上对比）。运行 49894295355（改动前为 main `d3407f6`）通过：
  - AFTER 的 setup、KDK 导入、`xnu prepare`、fakeroot、XNU、kext 里 **没有一次 Python 的 execve**（成功的、失败的都没有）；
    改动前 1,320 次；
  - 编译与链接命令：setup 493、fakeroot 64、XNU 1275 条、每个 kext 都逐条相同；二进制的差别与 Task 5 相同（内核版本串的
    编译时间与 LC_UUID、kext 调试映射里的目标文件时间）；
  - 11 个生成的头文件两边逐字节相同；fakeroot 3,475 个文件、281 个目录、13 个链接里只有三处不同：`availability.pl`（文件换成
    链到 `beringia` 的链接）、多出的 `availability.dsl`，以及 `libfirehose_kernel.a`（cctools 的 ar 记下成员的修改时间；
    里面的 `firehose_buffer.o` 两边相同，与本项无关）；Task 3 的清单里 SDK 的 `usr/local/libexec` 同样是这两处；
  - SDK 里 `availability.pl` 对 `--ios`、`--macosx`、`--macos`、`--sets` 的回答两边相同；
  - AFTER 上苹果的脚本与 `beringia`：11 个模板、12 种查询（含一个不存在的平台，退出码 2）、vm_sanitize 在编译出的 20 个
    MIG 服务端文件上（0 个错误，退出码 0）和把其中两个头文件的 `_ut` 改成 `_t` 之后（502 个错误，退出码 1，消息逐字相同），
    全部相同。
  前一次运行 49891303075 结果相同，只是 vm_sanitize 那一项没找到 MIG 服务端（它们在
  `obj/DEVELOPMENT_X86_64/osfmk/DEVELOPMENT/mach`，脚本找错了路径，已改）。

## 风险

- XNU 编译里有 Python 垫片之外的地方调 python：2026-12-16 已出现（Task 6 下的三处，都是苹果的脚本），改成 Rust（Task 7）。
  苹果更新 AvailabilityVersions 或 XNU 时，新的模板指令、数据写法或 `$(PYTHON)` 规则要再按黑盒补上：未知的指令和命令会报错停下，
  不会静默产出不同的头文件。
- OpenStep 解析与 openstep_parser 行为不同（已知的差异见 Task 2，都按格式裁定）：XNU 编译里真读到的 OpenStep plist 是否落在
  这些差异里未核实，Task 5 的逐条比较与 plutil 输出比较能发现。
- 静态 aria2c 的发布附件被上游替换（1.37.0 的附件发布于 2026-05-10，晚于 aria2 1.37.0 本身，说明重新上传过）：sha256 不符时
  setup 报错停下，要重新固定。
