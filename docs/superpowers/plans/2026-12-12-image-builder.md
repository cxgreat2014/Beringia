<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 镜像构建器：从苹果的原始文件一条命令构建原生布局的系统镜像（Rust） Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 一个 Rust 程序 `beringia`，在用户自己的机器上取苹果公开的更新文件，构建出与 Intel Mac 上原生安装布局一致的 macOS 磁盘镜像；与原生的每一处差异都是源码里“偏差清单”的一项（做什么、为什么、证据、怎么检查），构建完用苹果自己的文件清单核对。同一套代码以后承载管理命令和 Windows 启动器。

**Architecture:** 仓库根下新建 Cargo workspace `app/`，三个 crate：`beringia-formats`（苹果文件格式的读取，纯计算，无 I/O 策略）、`beringia-image`（资产仓、原生布局、偏差清单、写镜像、核对）、`beringia`（命令行）。镜像仍是 APFS 容器，写入仍经 `mkapfs` 与 linux-apfs-rw 内核模块（[ADR 0011](../../adr/0011-apfs-container-image.md)）；构建器按苹果的清单直接往卷里写，不经过手工维护的中间树。

**Tech Stack:** Rust 1.100（edition 2024，`/home/solar/.cargo/bin`，2026-12-12 核实）；依赖尽量少并锁定版本（`Cargo.lock` 入库）；测试用 `cargo test`，测试数据由测试自己生成，仓库里不放苹果的任何字节。

**Spec:** 没有单独的规格文档。本文件的“为什么”“现状”“原生布局”“用户的决定”四节就是规格；第 0 阶段的结果要补写进来，第 1 阶段起各立一份细化计划。

状态：2026-12-12 起草。2026-12-14 起主体已实现并在用（`beringia image build` 按原生布局从苹果的 26.5.1 更新包构建系统，
cryptex 原生嫁接，ADR 0016）；第 0 阶段只剩 S5 的完整清单和偏差表交用户确认（[image-deviations.md](../../image-deviations.md)）。
下文保留起草时的内容。文中标“未核实”的都是没有证据的判断，不能当事实引用。

---

## 为什么

1. **源头不可重现。** 今天的黄金镜像出自 `$BERINGIA_ASSETS/final-root`，那是移植早期手工拼出来的树（`docs/setup/macos-assets.md` 把镜像构建器记为待写）。拼它用过的原始文件大多没有留下（`installer/full-ota-base-payload/`、`stage/`、`cryptex/` 是空目录，2026-12-12 核实），解 `RIDIFF10` 的程序不在仓库里（未核实它在哪）。
2. **手工树里有不该有的东西。** 2026-12-12 的开机性能记录查出系统卷上多了一份 `/usr/lib/libSystem.B.dylib`（来自恢复系统的根，`runtime/manifest.json` 的 `files[]`），它让 dyld 放弃所有预构建的装载结果，每次启动进程多花约 17 ms（记录 `docs/research/2026-12-12-boot-record.md`）。同类问题只能靠逐条核对苹果的清单才查得全。
3. **一键安装需要它。** 苹果的文件不能随项目分发（[ADR 0014](../../adr/0014-distribution.md)），镜像必须在用户机器上从用户自己取得的文件构建；这一步要能无人值守、可续做、出错说得清。

## 用户的决定（2026-12-12）

| 问题 | 决定 |
|---|---|
| 用什么写 | Rust；并且 **Windows 启动器也改用 Rust**，客户端与 WSL 侧一套代码。这推翻 ADR 0014 第 4 条和启动器计划 D1 的 C#/.NET 8（那部分没有动工，没有代码作废）。 |
| 先后 | 两项开机等待的排查先做，再做构建器。 |
| 第一版的目标 | **直接按原生布局做**：现有偏差默认都不带，开不了机再逐条加回，每条加回都要有证据。 |
| 此前的决定仍然有效 | 不分发用 KDK 构建的东西；不换内核；客户入口的启动参数保持现状；macOS 与 KDK 的许可问题交给用户的律师。 |

## 现状（2026-12-12 核实；路径在 `$BERINGIA_ASSETS` = `/home/solar/beringia-work/assets/25A353` 下）

| 环节 | 今天 | 问题 |
|---|---|---|
| 取文件 | `scripts/assets/ota.py`（HTTP range 取 OTA ZIP 的成员，核对大小与 CRC32）、`decode-pbzx.py` | 只管取和解一层；没有“取哪些、放哪里、是否齐全”的定义 |
| 系统树 | `final-root`（手工） | 不可重现 |
| 源镜像 | `system.cryptex.img`（单卷，手工） | 不可重现 |
| 容器 | `tools/disk/build-container.sh` → `system.container.img`（System、Data、Preboot、VM） | 输入是上面两样；偏差散在脚本各处 |
| 黄金 | `tools/disk/warm-golden.sh` → `system.warm.img` | 账户、设置、GPU bundle 在这里写入 |

完整 OTA（`scripts/assets/sources.json` 的 `25A353-full`）里 Intel 镜像要用的成员（成员清单的副本在 `/home/solar/beringia-work/evidence/image-builder-research/ota-25A353-full-members.txt`）：

| 成员（`AssetData/` 下） | 大小 | 是什么 |
|---|---|---|
| `payloadv2/payload.000` … `.101` | 7.32 GiB | 系统卷的全部文件：pbzx 分块的 Apple Archive（`YAA1`） |
| `payloadv2/links.txt`、`fixup.manifest`、`firmlinks_payload`、`data_payload`、`prepare_payload`、`payload_chunks.txt` | 小 | 硬链接表、修正清单、firmlink 表（`YAA1`，已核实文件头）等；各自的确切含义未核实 |
| `payloadv2/image_patches/cryptex-system-x86_64` | 1.48 GB | 系统扩展映像（OS cryptex）；`RIDIFF10` 格式（已核实文件头） |
| `payloadv2/image_patches/cryptex-app` | 31 MB | 应用扩展映像（App cryptex，Safari 等） |
| `boot/Firmware/090-87660-607.dmg.aea.x86.mtree` | 68 MB | 苹果给系统卷的文件清单：IM4P（类型 `xmtr`），内容是 `pbze` 封装的 LZFSE 块（已核实文件头），里面是 Apple Archive，含 `mtree.txt` 与 `digest.db`（后半句出自早期记录，未核实） |
| `boot/Firmware/090-87660-607.dmg.aea.x86.{root_hash,trustcache}` | 小 | 系统卷封印的根哈希（IM4P `xsys`）与信任缓存 |
| `boot/Firmware/090-87704-616.dmg.*`、`090-87766-656.dmg.*` | 小 | 两个扩展映像的根哈希与信任缓存 |
| `boot/Firmware/Manifests/Boot/**.x86legacyap.im4m` | 每个 3.7 KB | 苹果给没有 T2 的 Intel Mac 的签名清单，每台机器相同；两个扩展映像、`boot.efi`、根哈希各有一份 |
| `boot/System/Library/KernelCollections/BootKernelExtensions.kc` | 66 MB | 苹果的内核扩展集合 |

## 原生布局与今天的偏差

下表是起草时已知的；第 0 阶段的 Task 3 用苹果的清单把它补全，Task 4 逐条判断能否去掉。

| 项 | 原生 | 今天 | 去掉它需要什么 |
|---|---|---|---|
| 共享缓存与扩展映像 | OS cryptex 是 Preboot 上的一个映像，开机时由 dyld 里的 libignition 嫁接到 `/System/Cryptexes/OS`；共享缓存在它里面 | 映像内容合并进系统卷（缓存在 `/System/Library/dyld`，库在 `/usr/lib`）；App cryptex 是 Preboot 上的普通目录，Safari 另拷一份进 `/System/Applications` | 根源曾是 BeringiaDisk 把磁盘报成“虚拟接口”（apfs.kext 因此认为根在磁盘映像上，libignition 走没有嫁接阶段的启动规格）。`d203c78` 起磁盘不报成虚拟、设备树给 `boot-uuid`，libignition 走原生规格（五次开机，run `20261212-122620` 至 `20261212-124054`）。还差：苹果原样的映像与签名文件放在 `Preboot/<启动 UUID>/cryptex1/current/`；内核嫁接时用 AppleImage4 验证票据和根哈希；苹果原样的 OS 映像要在客体里用 macOS 自己的库还原（实验在做）。全过程和三个选项见 `docs/research/2026-12-12-image-builder-phase0.md` 的 S3 |
| 系统卷封印 | 只读快照，带哈希封印，开机验证 | 普通可写卷，不封印；loader 关掉 SIP 的文件系统保护 | linux-apfs-rw 写不出封印（未核实是否有别的办法）；多半要留作偏差并写明 |
| 硬链接 | 有（清单的 inode 号给出分组，9 476 组） | 系统卷上没有（脚本说 macOS 执行不了这样的文件） | 实验 S1（run `20261212-083028`）没有复现那个失败：按清单写硬链接 |
| Data 卷 | 安装器从 `/System/Library/Templates/Data` 生成 | 从手工树里拷，再清掉开机状态 | S2 |
| 框架符号链接 | 原样 | `framework-links.py` 补合并丢掉的链接 | 不合并就不需要 |
| 蓝牙音频插件、bluetoothd、cloudd 等 | 都在 | 停用或挪走 | 逐条实验 |
| 账户 | 设置助理创建 | 离线写入（`gui-user.py`：账户、自动登录、跳过设置助理） | 这是产品需要的偏差，留下，写进清单 |
| 托管设置、GPU bundle、通道守护进程 | 没有 | `hosted-settings.py`、`copy-into.py`、`chan-daemon.py` | 逐条写进清单，各自带现行理由 |

## Global Constraints

- 仓库、构建产物、发行包里不出现苹果的任何文件或其片段；测试数据由测试用代码生成。
- 构建只用用户机器上取得的文件；下载只连苹果的更新服务器，请求里不带用户或项目的任何信息。
- 不打印、不记录 DSMOS 密钥。
- 写 APFS 只经 `mkapfs` 与 linux-apfs-rw 模块；同一个容器任何时刻只有一个卷以读写方式挂载；需要 root 的步骤集中在一处，命令行说明为什么要。
- 偏差只能出现在 `app/beringia-image/src/deviations/` 里，每项带：标识、做什么、为什么、证据（run id、commit 或 file:line）、核对方法。别处改镜像内容视为缺陷。
- 状态陈述引用现存证据，否则写“未核实”；涉及 macOS、XNU 行为先读源码或逆向并写明 file:line。
- 提交信息 `type(scope): …`，不带任何 Claude/Anthropic 的署名；在 `tmp/*` 分支上开发，合入 main 后快进推送。
- 运行一律经队列（`r0/runq.sh`）；主会话自己执行，不派子代理（用户 2026-12-08）。

## Review Focus

- 下载中断或文件损坏：续传后结果与一次取完逐字节相同；CRC 或哈希不符时停下并指出是哪个成员，不留半成品冒充完整文件。
- 磁盘空间不够（下载约 9 GiB，镜像 40 GiB 稀疏）：开工前估算并拒绝，而不是写到一半失败。
- 路径里的非 ASCII 字符、vis(3) 转义、超长路径、以 `..` 或绝对路径开头的归档成员：前三种原样还原，后一种拒绝。
- 构建被打断后再运行：从完成的步骤接着做，不重做已核对过的大步骤，也不在脏的卷上继续。
- 苹果换了版本（成员名、清单编号都变）：版本相关的名字只出现在一个数据文件里，缺成员时报出缺哪个。

---

## 第 0 阶段：规格与可行性（结果决定后面的范围，先做）

### Task 1: workspace 与命令行骨架

**Files:**
- Create: `app/Cargo.toml`（workspace）、`app/beringia-formats/{Cargo.toml,src/lib.rs}`、`app/beringia-image/{Cargo.toml,src/lib.rs}`、`app/beringia/{Cargo.toml,src/main.rs}`、`app/README.md`
- Modify: `.github/workflows/` 里跑用户态测试的那个工作流（加 `cargo fmt --check`、`cargo clippy -D warnings`、`cargo test`）、`README.md` 的目录表
- Test: `app/beringia/tests/cli.rs`

**Interfaces:**
- Produces: 可执行文件 `beringia`；`beringia --version` 打印 `beringia <版本> (<git 短哈希>)`；未知子命令退出码 2 并把用法写到 stderr。子命令组 `image`（本计划）预留，`beringia image` 无参数时列出它的子命令。

- [x] 写失败的测试：`version_names_the_program`（stdout 以 `beringia ` 开头，退出码 0）、`unknown_command_is_usage_error`（退出码 2，stderr 含 `usage`）
- [x] 运行 `cargo test -p beringia`，确认失败
- [x] 实现；参数解析用 `clap`（derive）
- [x] `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`，确认通过
- [x] 提交 `feat(app): the Rust workspace and the beringia command's skeleton`

完成：`f2c57e2`。输出目录由 `app/build.sh` 定在 `$BERINGIA_BUILD/app`；行宽 120（`app/rustfmt.toml`）。

### Task 2: 读苹果的文件清单

**Files:**
- Create: `app/beringia-formats/src/{error.rs,der.rs,im4p.rs,pbze.rs,aar.rs,mtree.rs}`、`app/beringia-formats/examples/aar-list.rs`、`app/beringia-image/src/manifest.rs`、`app/beringia-testdata/`（测试数据的生成库：DER、IM4P、pbze、Apple Archive，各 crate 的测试共用）
- Modify: `app/beringia/src/main.rs`（`image manifest list`）
- Test: 各模块内的单元测试；`app/beringia-formats/tests/mtree_chain.rs`；`app/beringia/tests/cli.rs`

**Interfaces（实现时按真文件修订，2026-12-12）:**
- `im4p::parse(bytes: &[u8]) -> Result<Im4p<'_>, FormatError>`，`Im4p { kind: [u8; 4], description: &str, payload: &[u8] }`
- `pbze::Reader<R: Read>: Read`。格式读自真文件：`pbze`、块大小（8 字节大端），每块是解开后的长度、存放的长度（各 8 字节大端）和数据；别的压缩返回 `FormatError::Unsupported`，带偏移。存放长度等于解开长度的块按未压缩处理（沿用 `pbzx` 的约定；25A353 的清单里没有这样的块，**未在真文件上核实**）
- `aar::Reader<R: Read>`：`next_entry() -> Result<Option<Entry>, FormatError>`，`Entry { kind, path, uid, gid, mode, flags, size, xattrs: Vec<Xattr>, link_target }`；内容经 `Reader::data()`（借用）或 `Reader::into_data()`（带走读取器）流式读取。不认识的字段按形状字母跳过；绝对路径、带 `..` 或 NUL 的路径拒绝；扩展属性排在内容之后的条目返回 `Unsupported`（不悄悄丢掉）
- `mtree::Parser`（有状态：苹果的清单是嵌套式的，有 `/set`、`..` 和续行，单行无法独立解析）与 `mtree::records(impl BufRead) -> impl Iterator<Item = Result<Record, FormatError>>`；`Record { path, kind: Option<Kind>, inode, sibling_id, nxattr, xattrs_digest }`。25A353 的清单里只有这些关键字（外加个别条目的时间）：**没有属主、权限、大小、标志、链接目标**；这些要从更新包的归档条目里取（第 1 阶段）
- `beringia_image::manifest::records(file: &[u8]) -> Result<Records<'_>, FormatError>`：IM4P（类型 `xmtr`）→ pbze → 归档里的 `mtree.txt` → 记录
- 命令 `beringia image manifest list FILE`：每条一行 `类型 inode 路径`（空格分隔），与 `tools/disk/mtree.py list` 对同一份清单的输出逐字节相同

- [x] 测试（数据由测试生成，38 个）：DER 长度的短式与长式、每个截断点；IM4P 的类型与载荷边界、每个截断点；`pbze` 往返（LZFSE 由测试生成）、不可压缩的块、别的压缩、撒谎的头、每个截断点；Apple Archive 的目录、文件、符号链接、扩展属性、不认识的字段、离开根的路径、每个截断点；mtree 的嵌套、默认值、续行、`\040`、`\\`、`\M-C`、`\M^X`、`\^A` 转义与非法行；命令行的输出与出错时的退出码
- [x] 实现。LZFSE 用 `lzfse_rust` 0.2.1（纯 Rust，MIT OR Apache-2.0，见 `app/README.md`）；DER、IM4P、Apple Archive、mtree 自己写
- [x] 在真文件上核对（不进 git）：`beringia image manifest list` 读 `$BERINGIA_ASSETS/installer/ota-25A353-full/metadata/090-87660-607.dmg.aea.x86.mtree`（68 MB），0.51 s、76 MiB，输出 470 202 行（目录 165 486、文件 289 083、符号链接 15 633），sha256 `57f395de5152d93d93d8be3f1b15fa9642708fe2307e2656b1f13999836b4376`，与 Python 版对先前解出的 `mtree.txt` 的输出相同。`aar-list` 读同一更新包的 `patch-metadata/firmlinks_payload`（`YAA1`）：17 个目录，每个带 `com.apple.fs.firmlink`，值的长度等于目标路径加结尾的 0，标志 `0x900000` 等；扩展属性的布局由此核实
- [x] 提交 `feat(app/formats): Apple's system-volume manifest: IM4P, pbze, Apple Archive, mtree`

说明：测试与实现是一起写的，没有单独留下“先失败”的一步。

### Task 3: 用清单核对一棵树：现有镜像的偏差全表

**Files:**
- Create: `app/beringia-image/src/{audit.rs,walk.rs}`、research 目录下的 `2026-12-12-image-audit.md`
- Modify: `app/beringia/src/main.rs`（`image audit`）
- Test: `app/beringia-image/tests/audit.rs`

**Interfaces:**
- Consumes: Task 2 的 `mtree::Record` 流
- 范围修订（2026-12-12，Task 2 的发现）：苹果的清单只给出路径、类型、inode（硬链接分组）、扩展属性个数与摘要；所以这一步能核对的是**缺什么、多什么、类型、硬链接、扩展属性个数**。属主、权限、标志、大小、内容摘要要对着更新包的归档条目和 `digest.db` 核对，放到第 1 阶段取得这些输入之后；下面 `What` 里的 `Mode`、`Owner`、`Flags`、`Size`、`Digest` 到那时才有数据来源。
- Produces: `audit::compare(records: impl Iterator<Item = Record>, root: &Path, opts: &Options) -> Report`；`Report { missing: Vec<Finding>, extra: Vec<Finding>, differing: Vec<Finding> }`，`Finding { path, what: What, expected: String, found: String }`，`What` 取 `Type | Mode | Owner | Flags | Size | LinkTarget | LinkCount | Digest`；`Options { digests: bool, ignore: Vec<Glob> }`。命令 `beringia image audit --manifest M.im4p ROOT [--json OUT] [--digests]`，无差异退出 0，有差异退出 1。

- 实际接口（2026-12-12）：`audit::compare(records, root: &Path, options: &Options) -> Result<Report, AuditError>`；`Report { entries, present, missing, extra, differing }`；`What` 取 `missing | extra | type | links | xattrs | unreadable`；`Options { xattrs: bool, ignore: Vec<Vec<u8>> }`（`ignore` 是路径前缀，不是通配符）。命令 `beringia image audit --manifest FILE [--json OUT] [--xattrs] [--ignore PATH]... ROOT`：一致退出 0，有差异 1，做不成 2（`diff` 的约定）。只在 Unix 上编译。

- [x] 测试（`app/beringia-image/tests/audit.rs` 10 个，`app/beringia/tests/cli.rs` 1 个）：临时目录里造一棵小树和对应的清单；分别删文件、删目录、加文件、加目录、加非 UTF-8 名字的文件、换类型、把硬链接拆开、把两个文件并成硬链接、加扩展属性，每种各断言对应的 `Finding`；`ignore` 命中的路径两个方向都不报；清单中途出错与根不存在各返回对应的错误；JSON 的形状；命令的退出码 0/1/2 与摘要
- [x] 实现（只读；对 ROOT 不做任何修改；不跨出 ROOT 所在的文件系统）
- [x] 排队在真镜像上运行：把黄金镜像的 System 卷只读挂载（`tools/disk/container-mount.sh -o ro`），`beringia image audit` 的 JSON 存到 `$BERINGIA_WORK/evidence/`；再对 `final-root` 跑一次
- [x] 写 research 目录下的 `2026-12-12-image-audit.md`：把差异归类（多出的、缺的、不同的），每类对到产生它的脚本行或写“来源未核实”，给出去留判断；这就是用户要的“构建脚本审核”的结果
  - 完成（2026-12-12）：任务 `image-audit-527417`，证据 `/home/solar/beringia-work/evidence/image-audit-202612120738/`；记录 [../../research/2026-12-12-image-audit.md](../../research/2026-12-12-image-audit.md)。系统卷 470 202 项里缺 60、多 136、类型不同 36、硬链接不同 9 476 组、扩展属性个数不同 151 595；`final-root` 不是今天镜像的来源（少 23 427 个文件）。
- [x] 提交 `feat(app/image): audit a tree against Apple's manifest`（文档随真镜像的结果另行提交）

### Task 4: 可行性实验（每个一条实验台账、一段记录；先读源码再跑）

记录写进 research 目录下新建的 `2026-12-12-image-builder-phase0.md`。每个实验先在 `r0/experiments.tsv` 里查重。

- [x] **S1 硬链接。** linux-apfs-rw 上建硬链接，macOS 里 `fsck_apfs -n` 与 `stat` 看到的是否正确。结果（2026-12-12，run `20261212-083028`）：五组都正常，能执行，`fsck_apfs` 通过；旧脚本里的 ENOENT 没有复现。链接分组取清单的 inode 号，`links.txt` 不在已取的文件里，也不需要。
- [x] **S2 Data 卷从模板生成。** 用系统卷里的 `/System/Library/Templates/Data` 生成 Data 卷（加 firmlink），不带手工树里的任何东西，看能开到哪一步；缺什么逐条记。结果（2026-12-12，run `20261212-092217`）：只用模板的 Data 卷照常预热收敛、开到桌面，Data 卷小 5 GB；不需要开过机的源镜像。`Data.symlink-patterns` 的原生含义未核实。
- [ ] **S3 原生的扩展映像。** （a）写出 `RIDIFF10` 的格式并把 `cryptex-system-x86_64` 还原成映像，与现有合并结果里的文件逐个比对；（b）读 launchd 与 `libignition` 找映像的全过程（launchd 不在现有逆向语料里，需要先反编译）；（c）映像与苹果的清单放到 Preboot 的原生位置，磁盘不报成虚拟，设备树加 `boot-uuid`，系统卷不再带合并的内容，看 libignition 是否嫁接成功、dyld 是否用上缓存。失败时记下卡在哪一步的原话。（2026-12-12：（b）做完，嫁接是 dyld 里的 libignition 做的，不是 launchd，起因和逐阶段的要求已写进记录；（c）的前两步做了（run `20261212-085819`）：磁盘不报成虚拟、设备树给 `boot-uuid` 以后 libignition 走原生的 `local` 规格，Preboot 上没有映像时自己退回系统卷，开机正常。（a）和（c）放映像的那一步未做；共享缓存里导出了 `RawImagePatch`，在客体里还原映像是一条可试的路。）（2026-12-12 续：前两步按用户的决定改成默认，`d203c78`，验证见记录的“改成默认”小节。更新包里有一张不绑定机器的 Cryptex1 票据，六个摘要与手里的文件一致。还原映像并放进 Preboot 的实验在做。）
- [x] **S4 封印。** 读 XNU 与 APFS 的相关路径，写明不封印时系统在哪些地方走了不同的分支、今天靠哪些开关绕过；判断在现有写入工具下能否做到，给出结论与依据。结果（2026-12-12）：写不出，留作偏差；XNU 在 x86_64 上不要求，apfs.kext 对没有封印的卷从活动卷挂根。
- [ ] **S5 Preboot 的原生内容。** 原生 Preboot 上有哪些文件、开机时谁读（设备树、`boot.efi` 不参与我们的启动，但 launchd 与内核会读其中一些）。（2026-12-12：扩展映像一组文件和 launchd 读的标记文件已查清；其余文件的完整清单未做。）
- [x] **S6 卷的角色与卷组。** `mkapfs` 能否写出 System/Data/Preboot/Recovery/VM 的角色和卷组；不能的写明今天怎么处理。结果（2026-12-12）：都能写；`Update` 卷 macOS 自己建。

### 第 0 阶段的出口

把 Task 3 的全表与 S1–S6 的结论合成一张“原生 / 做得到 / 留作偏差及理由”的表，交用户确认留下哪些偏差（用提问框）。然后为第 1 阶段写细化计划。

## 第 1 阶段：资产（细化计划待第 0 阶段后写）

- `beringia image fetch`：按一个数据文件（`app/beringia-image/data/25A353.toml`：来源 URL、成员名、大小、哈希）取齐所需成员；HTTP range、可续传、逐成员核对；`--offline DIR` 用已有文件。
- pbzx → Apple Archive 的流式读取；`RIDIFF10` → 映像。
- `beringia image fetch --check`：只核对，不下载。

## 第 2 阶段：写镜像

- 建容器与各卷；系统卷按归档流直接写入（不落中间树），硬链接、扩展属性、BSD 标志按清单；Preboot 按原生内容；Data 卷从模板生成。
- 偏差清单的第一批：只有产品必需的（账户与自动登录、通道守护进程、托管设置、GPU bundle），各自成一个模块。
- 结束时自动跑 `image audit`：差异必须都能对到偏差清单里的某一项，否则构建失败。

## 第 3 阶段：开机与收敛

- 新镜像走现有的桌面入口与门槛测试；开不了机的地方，先查原因（读源码、读日志），确认是原生布局与我们的平台不合，才把对应的偏差加回清单，带 run id。
- 与现有黄金镜像对比开机时间线（`tools/perf/boot-record.sh`）。

## 第 4 阶段：替换

- 黄金镜像改由构建器产出；`tools/disk/build-container.sh` 及它独用的 Python 脚本退役；`final-root` 与 `system.cryptex.img` 的去留问用户。
- 文档：重写 `docs/setup/macos-assets.md` 与 `tools/disk/README.md`；更新 ADR 0011；新写 ADR 0015（面向用户的工具用 Rust，取代 ADR 0014 第 4 条的 C#）；`docs/usage.md` 的镜像一节。

## 第 5 阶段：管理命令与启动器（各自立计划）

- 把 Python 版 `tools/beringia` 的命令逐个迁入 Rust 的 `beringia`，迁完一个删一个。
- 修订 [2026-12-09-one-click-launcher.md](2026-12-09-one-click-launcher.md)：图形程序与主机准备改用 Rust，直接链接 `beringia-image` 等 crate。

## 先后顺序与依赖

第 0 阶段的 Task 1 → 2 → 3 顺序做；Task 4 的 S1、S2、S6 只依赖现有工具，可以与 Task 2、3 穿插排队；S3 最重，放在 Task 3 之后。第 1–4 阶段依次进行。第 5 阶段不挡前面。
