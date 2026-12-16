<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 系统镜像对苹果清单的偏差全表：构建脚本审核（2026-12-12）

状态：现有黄金镜像的系统卷已经和苹果随系统更新发布的文件清单逐项比过。偏差分 9 类，每类对到产生它的脚本或写“来源未核实”，并给出去留判断。判断里要动镜像的，都放到镜像构建器计划（`docs/superpowers/plans/2026-12-12-image-builder.md`）的后续阶段去做；本记录不改镜像。

起因是 `docs/research/2026-12-12-boot-record.md` 找到的那个文件：系统卷上多出的一份 `/usr/lib/libSystem.B.dylib` 让每次进程启动多花 17 ms。它在镜像里放了两周没人发现，因为没有东西拿镜像和原生系统比。

## 1. 方法

- 清单：`$BERINGIA_ASSETS/installer/ota-25A353-full/metadata/090-87660-607.dmg.aea.x86.mtree`，470 202 项（目录 165 486、文件 289 083、符号链接 15 633）。它是系统卷封印的输入，列的是原生系统卷上的每一个名字。
- 工具：`beringia image audit --manifest FILE ROOT`（`app/beringia-image/src/audit.rs`，`0bd7499`）。
- 对象一：黄金镜像 `system.warm.img`（`cold_sha256=a6759980…`，`warm_runs=20261212-071518 20261212-072155 20261212-072411`）的系统卷，用 `tools/disk/container-mount.sh -o ro` 只读挂载。
- 对象二：`$BERINGIA_ASSETS/final-root`，移植早期留下的系统树（ext4 上的目录，2026-11-27）。
- 任务 `image-audit-527417`；证据 `/home/solar/beringia-work/evidence/image-audit-202612120738/`（每个对象一份 JSON，带和不带扩展属性各一次）。

清单能比什么、不能比什么：每项只有路径、类型、inode 号、硬链接的兄弟号、扩展属性的个数和摘要。**属主、权限、BSD 标志、大小、链接目标、内容摘要都不在清单里**，所以这些本次没有比；它们要在构建器第 1 阶段对着更新包里的归档比。Data 卷和 Preboot 卷不在清单里，本次也没有比。

## 2. 结果总数

| | 黄金镜像的系统卷 | `final-root` |
|---|---|---|
| 清单里有、这里也有 | 470 142 | 446 775 |
| 缺 | 60（目录 55、文件 5） | 23 427（全是文件） |
| 多 | 136（目录 47、文件 54、链接 35） | 153 |
| 类型不同 | 36 | 0 |
| 硬链接不同 | 9 476 组 | 0 |
| 扩展属性个数不同 | 151 595 | 132 775 |

多出的目录只算一项，它下面的东西不另计（例如 `System/Applications/Safari.app` 一项下面有 2 167 个名字）。

## 3. 系统卷的偏差，逐类

| # | 偏差 | 数量 | 来源 | 判断 |
|---|---|---|---|---|
| 1 | 缺 `System/Volumes` 下的 9 个空挂载点目录：`BaseSystem`、`FieldService`、`FieldServiceDiagnostic`、`FieldServiceRepair`、`Hardware`、`Recovery`、`Update`、`iSCPreboot`、`xarts` | 9 | `tools/disk/build-container.sh`：复制时排除 `/System/Volumes/*`，之后只建回 `Data`、`Preboot`、`VM` 三个 | **去掉这个偏差。** 没有理由，是排除规则写宽了。2026-12-13 已改：`build-container.sh` 只排除挂载点里的内容。 |
| 2 | 根目录多出 `.TemporaryItems`、`home`、`mnt`、`sw`（空目录） | 4 | 移植早期的系统树（`final-root` 里就有，日期 2026-11-27 01:39）。是哪一步建的：来源未核实（当时的工具不在 git 里） | **去掉。** 原生系统卷上没有这些名字。2026-12-13 已改：`build-container.sh` 不复制它们。 |
| 3 | 根目录多出 `Firmware/`（7 个文件，三份 trust cache 和它们的原始形式）和 `manifest.json` | 2 | 移植早期的“runtime”提取步骤把自己的输出目录整个盖进了系统树（`$BERINGIA_ASSETS/runtime/` 里有同样的 `Firmware/`、`manifest.json`，后者的 `output_root` 就指向那个目录）。工具不在 git 里 | **去掉。** 是提取工具的产物，不是 macOS 的文件。2026-12-13 查过：仓库里的加载器、宿主模块和脚本都不读它（`grep` 无结果）；已改，`build-container.sh` 不复制它们。 |
| 4 | 根目录多出 `AppleInternal`（firmlink 目录） | 1 | `build-container.sh` 给镜像里 `/usr/share/firmlinks` 的每一行建目录（18 行）；苹果更新包的 `firmlinks_payload` 只有 17 个目录（2026-12-12 用 `app/beringia-formats/examples/aar-list.rs` 读），清单里也没有 `/AppleInternal` | **去掉。** firmlink 以更新包的载荷为准，不以那个文件为准。2026-12-13 已改：`tools/disk/firmlinks-payload.py` 读 `firmlinks_payload`（17 个），`build-container.sh` 只建这些。 |
| 5 | 36 个框架在原生系统里是符号链接，镜像里是目录；连带多出它们的 `Versions` 目录和顶层的 `Resources`、`XPCServices` 等链接。WebKit、JavaScriptCore、Safari 系列、AuthenticationServices 系列，`/System/Library` 下 21 个，`/System/iOSSupport` 下 15 个 | 类型 36；多出的目录 37、链接 35 | 移植早期把系统扩展映像（OS cryptex）的内容合并进了系统树，原来指向扩展映像的链接被内容替换；顶层链接是 `tools/disk/framework-links.py` 后补的 | **取决于实验 S3**（按原生方式挂扩展映像）。做得到就全部去掉，连同 `framework-links.py`。 |
| 6 | 多出 `System/Library/dyld`（共享缓存，9 个文件）和 `System/DriverKit/System/Library/dyld`（3 个） | 2 | 同第 3 行的“runtime”提取步骤（`final-root` 里就有） | **取决于 S3。** 清单说明原生系统卷上没有这两个目录：原生的共享缓存在 OS 扩展映像里，嫁接后从那里找。系统卷上的这个位置是 libignition 在“根在磁盘映像上”时找的地方，我们今天走的正是这条路径（见 3.1）。 |
| 7 | 多出 53 个二进制文件：`usr/lib` 下 15 个 dylib（`libMainThreadChecker`、`libBacktraceRecording`、`libLogRedirect`、`libMTLHud` 等），`PrivateFrameworks` 下 20 个框架的主文件，`Extensions`、`HIDPlugins`、`MediaCapture`、`iOSSupport` 下若干 | 53 | 来源未核实。`final-root` 里没有它们，所以是在 `final-root` 之后、`system.cryptex.img` 之前进来的；推测（未核实）是扩展映像里不在共享缓存中的文件 | **取决于 S3。** `tools/disk/cache-shadows.py` 已确认它们都不站在共享缓存的库路径上，所以不是 libSystem 那一类问题。 |
| 8 | 多出 `System/Applications/Safari.app`（2 167 个名字） | 1 | `build-container.sh`：从 App 扩展映像复制进系统卷，Data 卷的 `/Applications/Safari.app` 指向它。理由写在脚本的文件头：只能经 Preboot 到达的应用 LaunchServices 不登记。它引用的 run 已不在，未核实 | **取决于 S3。** 原生方式挂上 App 扩展映像后这个理由是否还在，要重新验证。 |
| 9 | 缺 `BTAudioHALPlugin.driver`（51 个名字），多出 `HAL.beringia-disabled`（同样 51 个） | 51 + 1 | `build-container.sh` 的 `bringup_system`：没有蓝牙硬件，这个插件不停重试，每秒约 7 000 条日志 | **有现行理由，暂留。** 是对原生系统的改动，列入第 0 阶段结束时交用户确认的偏差表；更原生的替代办法（未核实）是让 bluetoothd 能正常回答“没有控制器”。 |
| 10 | 硬链接：原生 9 476 组名字各指向同一个文件，镜像里每个名字是一份独立的文件 | 9 476 组 | `build-container.sh`：rsync 不带 `-H`。理由写在脚本的文件头：linux-apfs-rw 写出的多链接文件在卷组的系统卷上 `execve` 报 ENOENT。它引用的 run 已不在，未核实 | **取决于 S1。** 系统卷因此多约 1 GiB。S1 证实可行后，2026-12-13 已改：`rsync -H`。 |
| 11 | 扩展属性：清单里 151 595 项带 1 或 2 个属性（两个的 121 181 项，一个的 30 413 项），镜像里是 0 个 | 151 595 | `build-container.sh`：复制不带扩展属性（文件头的说明：压缩文件的属性就是它的压缩数据，而复制出来的已经是解压后的） | 清单只给个数和摘要，不给名字。推测是透明压缩的属性：系统 payload 的归档里有 78 862 项带 `UF_COMPRESSED`（`0x20`，XNU `bsd/sys/stat.h:481`；分布见 `docs/research/2026-12-07-system-image-root-fix.md` 9.3 节），而归档自己的属性里只有 `com.apple.rootless` 和 1 个 `com.apple.fs.altlink`，可见压缩是安装时做的。若是，偏差的实质是“镜像里的文件没有压缩”。两边的数字没有逐项对上（那份归档只有 213 939 项），**第 1 阶段核实后再判断。** 另有 1 个文件（`System/Library/LaunchDaemons/com.apple.UpdateSettings.plist`）清单里 3 个、镜像里只有 `com.apple.rootless`。 |

核对工具自己的一个限制：`container-mount.sh` 把 Data 卷绑定挂在 firmlink 目录上，所以第 11 行的 30 413 项里包含了那 17 个 firmlink 目录（看到的是 Data 卷那一侧的目录，没有 `com.apple.fs.firmlink`）。系统卷那一侧的属性由 `tools/disk/apfs-volumes.py` 在构建时检查。

除上表外，系统卷的 470 142 个名字和清单一致：没有别的多出或缺少的文件。

### 3.1 第 5–8 行的共同根源（2026-12-12 补）

第 5、6、7、8 行都是“把扩展映像的内容合并进系统卷”的结果。为什么要合并，实验 S3 读代码查到了源头（`docs/research/2026-12-12-image-builder-phase0.md` 的 S3 一节）：`kexts/BeringiaDisk/BeringiaDisk.cpp:185-201` 把磁盘报成“虚拟接口”，apfs.kext 因此认为根在磁盘映像上，dyld 里的 libignition 就选没有嫁接阶段的启动规格，到系统卷的 `/System/Library/dyld` 找共享缓存。扩展映像不嫁接，它里面的东西只能事先合并进系统卷。

所以这四行不能各自单独去掉：要么都留（维持今天的路径），要么走原生路径一起消失。原生路径要的东西（磁盘不报成虚拟、设备树给 `boot-uuid`、苹果原样的映像和签名文件放在 Preboot 的原生位置）列在 S3 一节，其中苹果原样的 OS 映像目前还原不出来。

2026-12-13：第 1–4、10 行改过的构建（`f840f0f`）已重建成现用的黄金镜像，系统卷核对结果见工作顺序计划第 2 项（`docs/superpowers/plans/2026-12-13-work-order.md`）。

## 4. 清单比不出来的构建步骤

`build-container.sh` 里还有一些步骤改的是清单不记录的东西。逐条列出，判断同样留给后续阶段：

| 步骤 | 作用 | 与原生的关系 |
|---|---|---|
| firmlink 目录的 BSD 标志和 `com.apple.fs.firmlink` 属性（`apfs-inode-flags.py`、`apfs-xattr-flags.py`） | apfs.kext 的 firmlink 表要这些标志（脚本注释；它引用的 run 已不在，未核实） | 值取自更新包的 `firmlinks_payload`，是对齐原生的；只是写入方式是事后改盘，因为 linux-apfs-rw 写不出这些标志。 |
| 每个目录置 `INODE_NO_RSRC_FORK` | 苹果的 `fsck_apfs` 要求 | 对齐原生；同样是事后改盘。 |
| `com.apple.rootless` 属性和 `SF_RESTRICTED`（`rootless.py`） | SIP 的文件保护；XNU 只映射带这个标志的共享缓存文件（run `20261207-124923`） | 由系统卷自己的 `rootless.conf` 推出来。和苹果归档里的值比过：213 939 项里只有 1 项不符（`/System/Library/Templates/Data/usr`），752 个属性里同样只有这 1 个（`docs/research/2026-12-07-system-image-root-fix.md` 9.3 节；本次没有重做）。对齐原生；构建器直接用归档里的值，就不需要这条推导。 |
| 不封印（没有 seal、没有快照） | 没有工具能写 | 偏离原生。实验 S4。 |
| Data 卷：从源镜像复制 firmlink 目标的内容，再清掉源镜像的开机状态（LaunchServices 库、图标缓存、日志、崩溃报告） | 源镜像是开过机的 | 偏离原生：原生的 Data 卷由系统卷里的模板生成。实验 S2；做得到，“清掉开机状态”这一整段就不需要了。 |
| Data 卷：停用 `com.apple.cloudd` | 卷不支持数据保护，cloudd 开机时崩溃 12 次（脚本注释；它引用的 run 已不在，未核实） | 有现行理由的改动，列入交用户确认的偏差表。 |
| Data 卷：停用 `com.apple.bluetoothd` | 没有蓝牙控制器，bluetoothd 永不回答，语言选择器卡住 | 同上，与第 3 节第 9 行是一件事。 |
| Preboot 卷：源镜像的 `/System/Volumes/Preboot`，加 App 扩展映像的内容展开在 `Cryptexes/App` | `/System/Cryptexes/App` 指向这里 | 偏离原生（原生是嫁接上去的映像，不是展开的目录；嫁接点由 libignition 开机时自己建）。实验 S3、S5。 |
| 不在镜像里、但决定镜像布局的一处：BeringiaDisk 报的磁盘类型 | 2026-12-12 之前它报“虚拟接口”，APFS 和 libignition 因此走“根在磁盘映像上”的路径 | 已对齐原生（`d203c78`）：不报接口类型（`kexts/BeringiaDisk/BeringiaDisk.cpp:186-200`），启动脚本给出启动卷组的 UUID，libignition 走内部磁盘的 `local` 规格（五次开机，run `20261212-122620` 至 `20261212-124054`）。镜像里合并进系统卷的内容还在，见 3.1 和实验 S3。 |

## 5. `final-root` 不是今天镜像的来源

`final-root` 比清单少 23 427 个文件（`.plist` 7 218 个、`.strings` 2 437 个，遍布各应用和框架），而黄金镜像的系统卷只少 5 个。所以今天的镜像不是从 `final-root` 建的；`build-container.sh` 的输入 `system.cryptex.img` 是怎么来的，没有脚本，没有记录：**来源未核实**。

这就是“源头系统树不可重现”的具体含义：今天重建镜像，只能从这个来历不明的 `system.cryptex.img` 开始。第 3 节第 2、3、5、6、7 行的偏差全部出自它之前的步骤。构建器直接从苹果的更新包生成系统树，这些偏差就没有来处。

脚本注释里作为理由引用的 run（2026-12-02、2026-12-03 的四个）都已不在 runs 目录，也不在 `docs/runs-archived.txt` 里。这些理由在各自的实验（S1、S3）里要重新量，不能照搬。

## 6. 下一步

- 第 3 节第 1、2、3、4 行不依赖任何实验，构建器第一版就不会有它们。
- 第 5、6、7、8 行是一件事（3.1），去留取决于第 0 阶段出口对 S3 三个选项的决定；第 10 行等实验 S1 的结论。
- 第 9 行和第 4 节的两个停用项是有现行理由的改动，在第 0 阶段结束时连同实验结论一起交用户确认。
- 属主、权限、标志、内容，以及 Data、Preboot 两个卷，在第 1 阶段对着更新包的归档比。
