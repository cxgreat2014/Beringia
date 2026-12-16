<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 镜像构建器第 0 阶段的可行性实验（2026-12-12 起）

计划 `docs/superpowers/plans/2026-12-12-image-builder.md` 的 Task 4。每个实验一节：问题、读了什么、做了什么、结论。没有做完的实验写明停在哪里。现有镜像对苹果清单的偏差全表在 `docs/research/2026-12-12-image-audit.md`。

## S1 硬链接：linux-apfs-rw 写的硬链接在系统卷上能用

问题：`build-container.sh` 不保留硬链接（rsync 不带 `-H`），理由是 “macOS 26 执行不了 linux-apfs-rw 在卷组的系统卷上写的多链接文件：`execve` 报 ENOENT，而 `stat` 找得到”。它引用的 run 已经不在。这个说法今天还成立吗。

读到的：linux-apfs-rw v0.3.22（`/home/solar/beringia-work/deps/linux-apfs-rw-v0.3.22`）给多链接文件写 sibling link 和 sibling map 记录（`dir.c:455-564`），sibling id 取自卷的 `apfs_next_obj_id`（`dir.c:554-555`）。清单里每个文件的 inode 号已经给出了原生的链接分组，不需要另外的文件。

做法（任务 `image-s1-hardlinks-652172`，run `20261212-083028`，证据 `/home/solar/beringia-work/evidence/image-s1-hardlinks-202612120829/`）：复制一份黄金镜像，用 linux-apfs-rw 读写挂上系统卷，在 `/s1` 下建五组文件；在 Data 卷的 `/Users/Shared/s1` 下建同样的（除 B）；开机后在 macOS 里逐个检查。

| 组 | 内容 | macOS 里看到的 |
|---|---|---|
| A | 新文件两个名字（一个可执行文件） | 同一个 inode，链接数 2；两个名字都能执行；`cmp` 相同 |
| B | 给镜像里已有的 `/bin/sleep` 加第二个名字 | 链接数 2；新名字能执行 |
| C | 一个文件三个名字，其中一个在子目录 | 链接数 3；三个名字都能执行 |
| D | 数据文件两个名字 | 链接数 2；两个名字都能读 |
| E | 单链接的对照；开机后用 macOS 自己的 `ln` 加第二个名字 | 原生 `ln` 成功，两个名字都能执行 |

另外：按 `/.vol/<设备>/<inode>` 能找到 A、C；系统卷上跑 `fsck_apfs -n -l`，结果 “appears to be OK”，返回 0；统一日志里没有 apfs 关于这些文件的报错。Data 卷上结果相同。

结论：

- 旧说法**没有复现**。五组里没有一个名字执行失败。当时的失败是什么造成的，run 已不在，无从核对。
- 构建器按清单的 inode 号写硬链接（审计表第 10 行去掉）。这次只测了十几个名字；原生是 9 476 组，整卷写出来以后还要在第 1 阶段用 `fsck_apfs` 和逐组的链接数再验一次。
- 顺带看到的两点：
  - 根卷是以只读方式挂的活动卷（`/dev/disk1s1 on / (apfs, local, read-only, journaled)`），`mount -uw /` 能把它改成可写（返回 0）。原生系统的根是封印快照，改不了。这是 S4 那条偏差的直接表现。
  - Linux 这边的 `apfsck` 对这份副本和黄金镜像本身都报 “Keybag entry: is too big” 后退出（返回 1），查不了开过机的镜像；这类镜像的检查只能靠客体里的 `fsck_apfs`。

## S2 Data 卷从模板生成：能开到桌面，预热照常收敛

问题：今天的 Data 卷是从一份开过机的源镜像里复制 firmlink 目标的内容，再清掉开机状态。原生的 Data 卷由系统卷里的模板 `/System/Library/Templates/Data` 生成。只用模板能开到哪一步。

读到的：

- 清单里模板有 18 540 项（另有同级的 `Data.symlink-patterns` 一个文件）。按路径前两级分（名字在空格处截断）：`Library/Application…` 8 029、`System/Library` 4 988、`Library/Apple` 1 218、`Library/WebServer` 1 166、`Library/User…` 665、`Library/Documentation` 637、`private/var` 524、`Library/Ruby` 433、`private/etc` 257、`usr/share` 180，其余更少；`Users/Shared`、`Applications/Utilities` 各 2 项。
- 原生是谁生成 Data 卷的：`/usr/libexec/mobile_obliterator`（“抹掉所有内容和设置”用的守护进程）的字符串里有一串连着的步骤：新建 Data 卷（“About to create a new data volume named …”）、运行 `/System/Installation/CDIS/templateMigrator`（参数 `--silentExit`）、“Data-Volume template migrator failed”、`/System/Library/Templates/Data/`。所以做这件事的程序叫 `templateMigrator`。它不在系统卷上（清单里没有 `System/Installation`），也不在我们取到的恢复系统里（`assets/25A353/base-system`）：**它具体做什么读不到**。
- `Data.symlink-patterns` 是 9 行路径模式（`Library/User Pictures/**`、`Library/Application Support/Apple/Photos/Print Products/…/Contents/`、`System/Library/AssetsV2/PreinstalledAssetsV2/*/…/AssetData/` 等）。按文件名猜，是 Data 卷上这些位置不复制内容、而是做成指回模板的符号链接；**未核实**（要在一台苹果安装的系统上看，或读到 `templateMigrator`）。
- launchd 里另有一个与模板有关的启动模式：开机任务 `select-boot-mode` 在 `Preboot/<启动 UUID>/var/db/.com.apple.templatemigration` 这个标记文件存在时把启动模式设成第 3 种（反编译的 launchd，函数 `FUN_10002987c`）；`/usr/libexec/bootinstalld` 的字符串里有 `System/Volumes/Data/.com.apple.templatemigration.boot-install.plist`。这像是系统更新后把模板的变化迁移进已有 Data 卷的机制，不是从无到有生成；谁执行没有读到，**未核实**。

做了的（任务 `image-s2-template-734598`，证据 `/home/solar/beringia-work/evidence/image-s2-template-202612120904/`）：

`tools/disk/build-container.sh` 加了一个实验用的选项 `--data-from-template`（`a3d2df5`）：Data 卷只放模板的内容，firmlink 的目标目录里模板没有的就建空目录，不从源镜像带任何东西；后面清开机状态、停用两个服务、Safari 链接几步不变。用它建一个容器，走平常的预热（`tools/disk/warm-golden.sh`，账户、托管设置、GPU bundle 都由它写），再录一次开机。

| | 从源镜像复制（今天的黄金镜像） | 只用模板 |
|---|---|---|
| Data 卷建好时 | 21 570 项，7.3 GB | 18 542 项，1.0 GB |
| 预热 | 3 次开机收敛（368、120、134 秒；run `20261212-071518` 起） | 3 次开机收敛（400、120、121 秒；run `20261212-091030`、`20261212-091738`、`20261212-091955`） |
| 预热后的检查（账户、自动登录、已登录、日志已清） | 通过 | 通过 |
| 预热后 Data 卷占用 / 容器剩余 | 12 GB / 约 4 GB | 6.4 GB / 9.3 GB |
| 录的一次开机：WindowServer / 登录完成 / 桌面，秒 | 6.27 / 18.39 / 23.37（run `20261212-085214`） | 5.52 / 15.93 / 22.92（run `20261212-092217`） |

- 两种建法只差在源镜像多出来的 3 034 项，几乎都是开过机留下的状态：`private/var/db` 1 424、`private/var/dirs_cleaner` 816、`private/var/root` 282、`private/var/folders` 281，其余各几十项以内。模板里有而源镜像里没有的 6 项是空目录和两个 plist（`mnt`、`sw`、`home`、`.TemporaryItems`、`Library/LaunchDaemons` 下两个）。
- firmlink 的 18 个目标里只有 `AppleInternal` 不在模板里，建了空目录。
- 没有进设置助理，是因为账户仍由预热脚本写进去（审计表里的偏差，这次没有动）。
- 开机时间各一次，只能说没有变慢。控制中心的三个扩展照旧崩溃。

结论：构建器的 Data 卷可以只从模板生成，不需要一份开过机的源镜像；容器还因此多出 5 GB 空间。

没有做的：

- 模板里 `Data.symlink-patterns` 列的位置这次是照抄内容（客体里 `/Library/User Pictures` 是普通目录）。原生是不是符号链接，未核实。
- 只验证到“开到桌面、预热收敛、四项检查通过”；应用、网络这些门槛测试没有在这个镜像上跑。
- 账户怎么原生地建，是构建器第 1 阶段的另一个问题。

## S6 卷的角色与卷组：做得到

问题：`mkapfs` 能不能写出原生容器里各卷的角色和 System/Data 卷组。

- 仓库给上游 apfsprogs v0.2.1 的补丁 `tools/disk/apfsprogs/0001-mkapfs-several-volumes-with-roles-and-a-volume-group.patch`：`-V 名字:角色[:group]`，可重复 8 次；角色有 `none`、`system`、`data`、`preboot`、`vm`、`recovery`（补丁第 189–190 行）；`group` 只能给一个 system 卷和至多一个 data 卷（第 217–218、270–272 行），两者得到同一个卷组 UUID 和 `APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE`，system 卷的 `apfs_next_obj_id` 从 `0x0FFFFFFF00000000` 起。
- 今天的容器这样建：`mkapfs -V BeringiaSystem:system:group -V "BeringiaSystem - Data:data:group" -V Preboot:preboot -V VM:vm`（`tools/disk/build-container.sh`）。
- 黄金镜像里读到的（`tools/disk/apfs-volumes.py system.warm.img`，2026-12-12）：

  | 序号 | 名字 | 角色 | 卷组 |
  |---|---|---|---|
  | 0 | BeringiaSystem | system | 7299f3a4-… |
  | 1 | BeringiaSystem - Data | data | 同上 |
  | 2 | Preboot | preboot | 无 |
  | 3 | VM | vm | 无 |
  | 4 | Update | update | 无 |

  第 4 个卷不是我们建的：冷镜像只有 4 个卷，`Update` 是 macOS 在预热开机时自己建的（2 个文件、2 个目录）。

结论：

- System、Data、Preboot、VM、Recovery 五种角色和卷组，`mkapfs` 的补丁都能写。今天没有建 Recovery 卷；原生容器有。建一个空的 Recovery 卷零成本，是否要它的内容（恢复系统）是另一个问题，归实验 S5。
- 补丁不认识的角色：`update`、`xart`、`hardware`、`baseband`、`prelogin` 等（apfsprogs 的 `include/apfs/raw.h` 第 1075–1085 行有定义，补丁的表里没有）。`Update` 卷 macOS 自己会建，不需要我们写。`xart`、`hardware` 是 Apple 芯片机器上的卷；这台虚拟的 Intel 机器上原生有没有，未核实。
- 系统卷清单里 `System/Volumes` 下的 9 个挂载点目录（`BaseSystem`、`Hardware`、`Recovery`、`Update`、`iSCPreboot`、`xarts` 等）是系统卷上的空目录，和容器里有没有对应的卷无关；构建器照清单建目录即可。

## S4 封印：现有工具写不出，留作偏差；内核在这个平台上不要求它

问题：不封印时系统在哪里走了不同的分支，今天靠什么绕过，能不能做到封印。

读到的（XNU 源码 `/home/solar/w/xnu-recover`，那个仓库的提交 6785437）：

- 内核挂上根之后是否要求根卷通过认证：`bsd/kern/bsd_init.c:942-962`。`require_rootauth` 只在 Apple 芯片的 macOS（且不是 imageboot）和非 macOS 平台上为真；x86_64 的 macOS 上它保持 `FALSE`，不调用 `FSIOC_KERNEL_ROOTAUTH`。所以在我们的平台上，XNU 自己不因为根卷没有封印而走别的分支，也不 panic。
- SIP 的配置在 x86_64 上取自启动参数结构里的 `csrActiveConfig`（`bsd/kern/kern_csr.c:293-297`）。loader 给的是 `0x6f`（`loader/boot.c:462-475`），其中没有 `CSR_ALLOW_UNAUTHENTICATED_ROOT`（`bsd/sys/csr.h:54`，第 11 位）。也就是说，今天不封印也能开机，不是靠这一位。
- 写入工具：linux-apfs-rw 0.3.22 能读封印的卷（`extents.c:48-78`、`extents.c:123-141`，走 fext 树），没有写封印元数据的代码；`mkapfs` 里搜不到 integrity、seal。

apfs.kext 这一侧（2026-12-12 反编译了 KDK 里带符号的那份，见 S3）：`apfs_vfsop_mount` 挂根卷时，设备是虚拟的（`nx_is_virtual`，今天就是）就跳过找根快照这一段；设备不是虚拟的才按名字找根快照，找不到时只有卷带封印标志才 panic（“Rooting from the live fs of a sealed volume is not allowed on a RELEASE build”），没有封印的卷照样从活动卷挂上。也就是说没有封印、没有快照的系统卷，在虚拟和非虚拟两种设备上都能当根。它在别处还看不看封印状态，没有逐一读，**未核实**。

结论：

- 封印**留作偏差**。理由：现有写入工具写不出封印（哈希树、fext 树、integrity 元数据）；而要让苹果签过名的根哈希（更新包里的 `090-87660-607.dmg.aea.x86.root_hash`）对得上，写出的卷得和苹果的逐记录相同（清单给每个文件列出 inode 号，推测正是为此，未核实）。这是一个独立的大工程，不在构建器第一版里。
- 这个偏差今天不靠内核补丁或启动参数维持：上面第一、二条，加上 `xnu/patches/hosted/` 里搜不到与根卷认证、封印有关的改动。代价是系统卷可写、没有完整性校验。写进偏差清单时照此说明。
- 与封印相关、但可以先对齐的：系统卷的内容按清单逐项相同（文件、类型、硬链接、inode 号）。这样以后要做封印时，缺的只是封印本身。

## S3 原生的扩展映像：今天为什么不嫁接，原生路径要哪几样

问题：macOS 原生是把 OS、App 两个扩展映像（cryptex）嫁接到 Preboot 上的目录；我们是把内容合并进系统卷。原生路径在这台机器上卡在哪里。

2026-12-12 为此新做了三份反编译（Ghidra 12.2，x86_64；输出在 `/home/solar/beringia-work/analysis/s3-launchd`、`s3-dyld`、`s3-apfs-kext`，不进仓库）：`/sbin/launchd`、`/usr/lib/dyld`（libignition 静态链接在里面，符号还在）、KDK 里带符号的 `apfs.kext`。下面的函数名都是这三份里的；数据表（各启动规格的阶段、各映像的文件名）是从 dyld 的数据段按符号读出来的。

### 结论先说

今天不嫁接，根源是一处我们自己的设定：**BeringiaDisk 把磁盘报成“虚拟接口”**。由此 APFS 认为根在一个磁盘映像上，libignition 走“disk image”启动规格，这个规格没有嫁接阶段，直接到系统卷的 `/System/Library/dyld` 找共享缓存。“把 OS 扩展映像合并进系统卷、把共享缓存放到系统卷上”（审计表第 5–8 行）是配合这条路径的结果，不是独立的偏差。

因果链，每一环都是读到的代码：

1. `kexts/BeringiaDisk/BeringiaDisk.cpp:185-201`：给磁盘设 `Protocol Characteristics` → `Physical Interconnect` = `Virtual Interface`（`kIOPropertyPhysicalInterconnectTypeVirtual`）、位置 `Internal`。注释是 “Make the standard driver and filesystems see an internal virtual disk”。
2. apfs.kext 的 `nx_is_virtual`：沿设备树向上取 `Protocol Characteristics` 的 `Physical Interconnect`，字符串里有 `Virtual Interface` 就返回真。用到它的有四处：`handle_get_dev_info`（即对卷做 `fsctl` 0x40084a6a）、`apfs_vfsop_mount`（虚拟设备上跳过“按名字找根快照”）、`handle_mount`、`nx_panic_on_corruption`。
3. libignition 的 `configuration_init` 对 `/` 做这个 `fsctl`，结果记为 “root device info”；`boot_select_spec` 在没有特殊启动环境时只看它的第 0 位：为 1 选 `disk image` 规格，为 0 选 `local` 规格。今天的控制台（run `20261212-073430`）：`root device info : 0x1`、`boot spec name : disk image`、`stage count : 0x3`。
4. 两个规格的阶段表：

   | 规格 | 阶段 |
   |---|---|
   | `disk image` | hello → dylib_cache → goodbye |
   | `local` | hello → preboot → cryptex1 sniff → graft mkdir → graft → graft select → dylib_cache → goodbye |

   `dylib_cache` 阶段在没有嫁接出来的根时，到系统卷的 `System/Library/dyld/` 找共享缓存（控制台：“finding shared cache on system volume”）。

早先一稿把原因写成“设备树里没有 `boot-uuid`，launchd 因此找不到扩展映像”，不对：launchd 那句 “Unable to get boot-object-path. Giving up” 出自开机任务 `detect-installed-roots`，它只是在 Preboot 上找 `.roots-installed` 标记文件；嫁接不是 launchd 做的。`boot-uuid` 确实缺，也确实是原生路径要的（下表第 2 项），但不是今天不嫁接的原因。

### `local` 规格逐阶段要什么

| 阶段 | 做什么 | 缺了会怎样 |
|---|---|---|
| preboot | 按角色找到 Preboot 卷并挂上；打开 `<Preboot>/<kern.bootuuid>` 这个目录 | 这个 sysctl（`bsd/kern/kern_sysctl.c:2957-2986`）的值来自设备树 `/chosen/boot-uuid`（`IOGetBootUUID`，`iokit/bsddev/IOKitBSDInit.cpp:428-452`），loader 今天没有给，sysctl 返回 `ENOENT`。这时按代码有两种走法：配置里的 UUID 指针为空，返回 90，dyld 停机（“ignition failed”）；指针指向空串，打开目录失败，返回 2，dyld 退回系统卷上的共享缓存。今天控制台上 `volume group uuid` 一行印的是空串而不是 `n/a`，推测是后一种，没有单独测。给了 `boot-uuid` 而 Preboot 上没有这个目录时是实测过的：返回 2，dyld 退回系统卷（run `20261212-085819`，见“B 的实验”） |
| cryptex1 sniff | 看这个目录下有没有 `cryptex1` | 没有：返回 8，dyld 记 “ignition disabled”，退回到系统卷的 `/System/Library/dyld/`（即今天的布局） |
| graft mkdir | 把 Preboot 改成可写，建 `Cryptexes`、`Cryptexes/Incoming`、`Cryptexes/OS`、`Cryptexes/App` | 建不了就停机 |
| graft | 依次对 os、app：在 `cryptex1/current/` 里打开下表的文件，调用 `graftdmg` 把映像嫁接到 `<Preboot>/Cryptexes/OS`（`App`） | os 的任何一步失败都停机（`cryptex_graft_failure_recovery`） |
| graft select、dylib_cache | 共享缓存改从嫁接出来的 OS 根里找 | 返回 0x55 时停机（“no shared cache in cryptex”） |

`cryptex1/current/` 里的文件（`__object_spec_*` 表）：

| 文件 | 内容 | libignition 的要求 |
|---|---|---|
| `os.dmg`、`app.dmg` | 映像 | 必须有 |
| `os.dmg.root_hash`、`app.dmg.root_hash` | 封印的根哈希（IM4P） | 必须有 |
| `os.dmg.trustcache`、`app.dmg.trustcache` | 信任缓存 | 必须有（除非根上有 `com.apple.root.cryptex` 扩展属性指到别处） |
| `apticket.x86legacyap.im4m` | 苹果签名的清单（扩展映像的“票据”）；文件名由硬件目标 `x86legacyap` 拼出 | libignition 允许没有，但内核不允许（见下） |

内核这一侧：

- XNU 的 `graft_secureboot_cryptex`（`bsd/vfs/vfs_syscalls.c:624-712`）：清单或根哈希的描述符无效返回 `EINVAL`；映像所在的挂载带 `MNTK_VIRTUALDEV` 时返回 `ENODEV`（注释 “We do not allow grafts inside disk images”）；其余交给文件系统的 `FSIOC_GRAFT_FS`。
- apfs.kext 的 `apfs_graft`：没有封印的映像拒绝（“Graft of an unsealed image … is not allowed”）；`authenticate_root_hash` → `validate_payload_and_manifest` 用 AppleImage4 按 x86 的 cryptex1 环境验证清单和根哈希，再把根哈希与映像里的封印比对（`validate_on_disk_root_hash`）。`is_root_hash_authentication_required` 把卷分成七类（Root Volume 三种、BaseSystem、RSR Graft、Strict Graft、Generic）：Strict Graft 总要认证；BaseSystem、RSR Graft、Generic 只在 `csr_check(0x10)` 通过时跳过（`CSR_ALLOW_APPLE_INTERNAL`，`bsd/sys/csr.h:46`）。loader 给的 `csrActiveConfig` 是 `0x6f`，没有 `0x10` 这一位，所以哪一类都不会跳过。
- 开机嫁接属于哪一类（2026-12-12 补读 dyld 的 `__cryptex_spec_os`、`__cryptex_spec_app` 两张表和 `cryptex_graft`）：两个映像的嫁接类型都是 1（`GRAFTDMG_CRYPTEX_BOOT`，`bsd/sys/mount.h:1504`），OS 的标志是 `0x25`（保留挂载、系统内容、保留嫁接），App 的是 `0x6`（另一个共享区、系统内容），根哈希的四字符码是 `cssy`、`casy`。都没有“严格认证”（`0x10`）和“认证失败就 panic”（`0x8`）两位（`bsd/sys/_types/_graftdmg_un.h:39-44`），所以在 `apfs_graft` 里算第 4 类，认证是要的，失败时返回错误而不 panic。
- 认证的两步：`handle_fsioc_graft` 先调 `validate_payload_and_manifest`，类型 1 走 `img4_chip_select_cryptex1_boot()` 选出的环境，用 AppleImage4 验票据的签名和根哈希文件的摘要，取出根哈希；失败时它记一行 “Failed to validate image4 payload and manifest for grafting”，仍然往下调 `apfs_graft`，只是不带根哈希，`authenticate_root_hash` 就以 “could not authenticate personalized root hash” 返回 80。验过以后 `validate_on_disk_root_hash` 把根哈希与映像自己的封印逐字节比。

所以嫁接只接受**苹果原样的映像**：映像里的封印要和苹果签名的根哈希对上。

### 我们手里有什么

| 要的东西 | 现状 |
|---|---|
| 磁盘不报成虚拟 | 改 BeringiaDisk 的一处属性。改了以后 APFS 的另外三处行为也跟着变（根快照、`handle_mount`、损坏时是否 panic），要实测。苹果自己给虚拟机用的磁盘驱动有先例：KDK 里的 `AppleVirtIOStorage.kext` 的字符串表里有 `Protocol Characteristics`、`Physical Interconnect Location`、`Internal`、`Medium Type`、`Solid State`，没有 `Physical Interconnect` 和 `Virtual Interface`（只看了字符串，没有反编译）；`nx_is_virtual` 取不到 `Physical Interconnect` 时返回假 |
| `/chosen/boot-uuid` | loader 没有给；要加（值是系统卷所在卷组的 UUID，`mkapfs` 建卷时就有） |
| `os.dmg.root_hash`、`os.dmg.trustcache` | 更新包里有：`090-87704-616.dmg.root_hash`、`.trustcache`（资产目录 `installer/ota-25A353-full/x86-sidecars/`），SHA-384 与票据里的 `cssy`、`trcs` 相同 |
| 票据 `apticket.x86legacyap.im4m` | 更新包里有，见下面“票据”一小节。资产目录里原有的 `*.trustcache.x86legacyap.im4m`（3 658 字节）不是它：那是整机的票据，里面没有扩展映像的对象 |
| `os.dmg` 本身 | 更新包里只有补丁格式（`RIDIFF10`），没有现成的映像。早先的笔记（见下）说还原不出逐字节相同的映像；第二条路是 macOS 自己的 `RawImagePatch`（下文）。验收标准：还原出的文件的 SHA-384 等于票据里的 `csos` |
| `app.dmg` 及其根哈希 | 资产里的完整映像 `app-patch/reference/090-87766-656.dmg` 就是苹果的原样（SHA-384 等于票据里的 `caos`，2026-12-12 核对）；根哈希 `090-87766-656.dmg.root_hash` 从更新包取到了，SHA-384 等于 `casy` |
| AppleImage4 在这台机器上能否通过验证 | 它加载了（控制台 “Darwin Image4 Extension Version 7.0.0”）；验证能否通过未核实，要有了映像才能试 |

### 票据：更新包里有一张不绑定机器的（2026-12-12 补）

用 `scripts/assets/ota.py list 25A353-full` 列出完整更新包的 2 655 个成员（只读它的目录，不下载整包）。`AssetData/boot/Firmware/Manifests/` 下每种用途一个目录，每个硬件目标一份签名；`x86legacyap` 的有 90 份。其中：

- `Manifests/Cryptex1Boot/apticket.x86legacyap.im4m`（3 175 字节，sha256 `1947de15…`）就是 libignition 要的那个文件名。`Manifests/Boot/restore/cryptex1/` 等四个目录下还有同名的（都是 3 175 字节）；读了 `Boot/restore/cryptex1/` 那一份，属性里只有 `srvn` 一项不同，对象的摘要没有比。
- 其余 3 658 字节的 `*.x86legacyap.im4m`（包括资产目录里早先取的那两份，它们是同一个文件）是整机的票据：对象是 `efib`、`mkrn`、`xbtc`、`xmtr`、`xrtc` 等，没有扩展映像的。

`Cryptex1Boot` 那一份的内容（按 DER 逐项读出；取到的文件在 `analysis/s3-rawimage/ota-cryptex1/`）：

| 项 | 值 | 对应 `BuildManifest.plist` 里 `x86legacyap` 的 |
|---|---|---|
| `CHIP` / `BORD` / `SDOM` | `0x8012` / `0xf0` / `1` | `ApChipID`、`ApBoardID`、`ApSecurityDomain` |
| `fchp` / `clas` / `type` / `styp` | `0xff11` / `0xf0` / `1` / `1` | `Cryptex1,ChipID`、`ProductClass`、`Type`、`SubType` |
| `vnum`、`pave` | `25.1.353.0.0,0` | `Cryptex1,Version`、`PreauthorizationVersion` |
| `csos` / `caos` | OS、App 映像文件的 SHA-384（`b1db32d7…`、`31281781…`） | `Cryptex1,SystemOS`、`Cryptex1,AppOS` |
| `cssy` / `casy` | 两个根哈希文件的 SHA-384（`c6603b12…`、`3979b112…`） | `Cryptex1,SystemVolume`、`Cryptex1,AppVolume` |
| `trcs` / `trca` | 两个信任缓存的 SHA-384（`b3004d47…`、`99f8d565…`） | `Cryptex1,SystemTrustCache`、`Cryptex1,AppTrustCache` |

里面没有机器编号（`ECID`），也没有一次性随机数：这是一张对所有这类机器都有效的票据，不需要向苹果的签名服务器申请。六个摘要与 `BuildManifest.plist` 的逐项相同；手里的根哈希文件、信任缓存、App 映像的 SHA-384 也都对得上。根哈希文件是 IM4P，载荷 208 字节，里面是 32 字节的封印哈希。

所以原生布局要的文件，除了 `os.dmg`，都是苹果更新包里的原件，取下来不改就能用；`os.dmg` 要从补丁还原，票据里的 `csos` 就是它的验收标准。AppleImage4 在我们的平台上认不认这张票据（芯片号 `0x8012` 是 T2 的，我们没有那块芯片），仍要实测。

### OS 映像的还原（S3 的 a 部分；线索，本次没有重做）

移植早期有人分析过补丁格式，留下一份笔记和中间文件（`/home/solar/beringia-work/analysis/p3-cryptex/notes.md`，2026-11-28；工具没有进仓库）。按“先前的结论不经核实不照搬”，下面只当线索：

- `RIDIFF10` 解开后是两部分：全部文件的未压缩内容（OS 映像 2 757 个 fork，5.6 GB），和一份“模板”（映像的 APFS 元数据，各 fork 所在的区段清零）。
- 映像里 fork 是压缩存放的。要还原出与苹果相同的映像，得用和苹果完全一致的压缩器把每个 fork 压回去；笔记里试过的开源实现压出来的长度对不上（“overflows the Apple extent capacities”），所以当时没有做出来。
- 苹果自己的安装器就是从这个补丁还原出映像的，所以算法是确定的；差的是一个与苹果逐位一致的压缩器。验收标准是现成的：还原出的映像算出的封印根哈希等于 `090-87704-616.dmg.root_hash` 里的值。

### 由此得到的三个选项（留给第 0 阶段出口的决定）

| 选项 | 做什么 | 得到什么 | 代价与风险 |
|---|---|---|---|
| A 维持今天的路径 | 不改磁盘属性；构建器照今天的办法把 OS 映像的内容合并进系统卷 | 能开机，已验证 | 审计表第 5–8、10 行的偏差全部保留；内核继续把系统盘当磁盘映像 |
| B 磁盘改成非虚拟，给出 `boot-uuid`，不放 `cryptex1` | 一处 kext 属性、一处 loader 设备树、预链接内核加一个苹果的 kext | 内核和各服务看到的是一块内部磁盘和一个有启动 UUID 的系统；libignition 走原生规格，找不到映像时自己退回系统卷上的共享缓存。**已实验，能开到桌面**（下一小节） | 镜像里的偏差一条不少。**2026-12-12 已按用户的决定改成默认**（“改成默认”小节） |
| C 完全原生 | B，加上苹果原样的 `os.dmg`、`app.dmg`、根哈希、信任缓存和票据，按原生位置放进 Preboot | 审计表第 5–8 行的偏差消失；信任缓存、共享缓存都走原生路径 | 除 `os.dmg` 外都是更新包里的原件；`os.dmg` 用客体里的 `RawImagePatch` 还原（做了，能还原）；AppleImage4 的验证今天不通过，缺的是 NVRAM 里的 Apple Secure Boot 变量（“还原和原生布局的实验”小节）；嫁接失败会停机 |

B 是 C 的前两步，已经做了实验，见下一小节。

### B 的实验（S3 的 c 部分的前两步）：做了，四次开机都到桌面

改动（`803add3`，默认行为都不变）：

- loader 的模块参数 `boot_uuid=`（`BERINGIA_BOOT_UUID`）：在设备树 `/chosen` 里写 `boot-uuid` 和 `apfs-preboot-uuid`，两个值相同。Intel Mac 的启动器就是这样给的（XNU `bsd/kern/kern_sysctl.c:3069-3071` 的注释：“bootuuid and apfsprebootuuid are populated by efiboot and they are alias”）。
- 有 `/chosen/boot-uuid` 时 XNU 不再按 `rd=` 找根设备，而是等资源 `boot-uuid-media`（`iokit/bsddev/IOKitBSDInit.cpp:744-757`）。发布这个资源的是苹果的 `AppleFileSystemDriver.kext`（KDK 里带符号，反编译在 `analysis/s3-afsd`）：有 `apfs-preboot-uuid` 时，它找 `VolGroupUUID` 等于该值、角色是 System 的 APFS 卷（`start`、`volumeMatchesAPFSUUID`）。这个 kext 以前不在我们的预链接内核里，现在加进了 `scripts/kc/full-system.kexts`（62 个）。它匹配资源 `boot-uuid`，按 `rd=` 开机时不启动。
- BeringiaDisk 读两个启动参数，只为这次实验：`beringia_disk_virtual=0` 不发布接口类型，`beringia_disk_ssd=1` 发布介质类型 `Solid State`。IOStorageFamily 的 `dkioctl` 就是按这两个字典回答 `DKIOCISVIRTUAL` 和 `DKIOCISSOLIDSTATE` 的（反编译在 `analysis/s3-iostorage`）。

卷组 UUID 取自镜像本身：`tools/disk/apfs-volumes.py --json` 读得出（卷超级块偏移 1008 的 16 字节）；这次实验是手填的，客体里 `diskutil apfs listVolumeGroups` 的输出与之一致。

任务 `image-s3c-bootuuid-717956`，证据 `/home/solar/beringia-work/evidence/image-s3c-bootuuid-202612120851/`。同一份黄金镜像开四次，每次只多一项：

| | 对照 | 加 `boot_uuid` | 再加 `beringia_disk_virtual=0` | 再加 `beringia_disk_ssd=1` |
|---|---|---|---|---|
| run | `20261212-085214` | `20261212-085511` | `20261212-085819` | `20261212-090120` |
| 根设备 | `BSD root: disk0`（按 `rd=`） | `rooting via boot-uuid from /chosen`，`AppleFileSystemDriver: publishing boot-uuid-media=disk1s1`，`BSD root: disk1s1` | 同左 | 同左 |
| `kern.bootuuid`、`kern.apfsprebootuuid`、`kern.bootobjectspath` | 空 | 卷组 UUID | 同左 | 同左 |
| launchd 的 `detect-installed-roots` | “Unable to get boot-object-path. Giving up” | 正常查完：“No cookie: /System/Volumes/Preboot/<UUID>/.roots-installed” | 同左 | 同左 |
| libignition：`root device info` / 启动规格 | `0x1` / `disk image`，3 个阶段 | `0x1` / `disk image`，3 个阶段 | `0x0` / `local`，8 个阶段 | 同左 |
| libignition 走到哪 | 直接从系统卷找共享缓存 | 同左 | 挂上 Preboot，然后 “failed to open preboot group directory: 2”；dyld 打印 “ignite() returned 2”，退回 `/System/Library/dyld/` | 同左 |
| APFS 挂根 | 不找快照，从活动卷挂 | 同左 | 先找根快照（“failed to find named root snapshot: Need authenticator (81)”），找不到，从活动卷挂 | 同左 |
| Preboot 卷 | 只读 | 只读 | 可写（libignition 挂的） | 同左 |
| VM 卷 | 没有挂 | 没有挂 | 挂在 `/System/Volumes/VM`（内核 `mount_by_role`） | 同左 |
| `diskutil info`：协议 / 虚拟 / 固态 | Disk Image / Yes / Info not available | 同左 | 空 / 无此行 / Info not available | 空 / 无此行 / Yes |
| WindowServer / 登录完成 / 桌面，秒 | 6.27 / 18.39 / 23.37 | 6.25 / 18.27 / 22.41 | 6.33 / 17.62 / 21.05 | 6.26 / 15.80 / 22.45 |
| 内核 panic | 0 | 0 | 0 | 0 |

读法：

- 每一步都按读到的代码发生了。磁盘不再报成虚拟以后，libignition 选的是原生的 `local` 规格；它在第二个阶段停下，是因为 Preboot 上没有以卷组 UUID 命名的目录（今天的镜像没有，见 S5）。这个错误码 dyld 不当回事，照旧从系统卷加载共享缓存，所以系统正常。
- 顺带变回原生的三件事，都不用改镜像：launchd 能查它的标记文件了；VM 卷由系统自己挂上了（以前交换文件没有自己的卷）；`diskutil` 不再说这是磁盘映像。
- 时间各只有一次，差别在各次之间的波动之内，只能说没有变慢。四次开机里控制中心的三个扩展都崩了（对照那次也是），与这次改动无关（`docs/current-issues.md` 的那一行）。
- 没有测的：`beringia_disk_ssd=1` 对内核读盘策略的实际影响（XNU 按 `MNTK_SSD` 选预读和限速，`bsd/vfs/vfs_subr.c:4542-4546`、`bsd/vfs/vfs_cluster.c:450-474`）；只读到苹果自己的虚拟磁盘驱动 AppleVirtIOStorage 带 `Solid State` 字样。
- 下一级台阶没有做：给 Preboot 建 `<UUID>` 目录而不放 `cryptex1`，按读到的代码 libignition 会走到 “ignition disabled”（返回 8），同样退回系统卷；放了 `cryptex1` 就必须有苹果原样的 `os.dmg`，否则它停机。

### 改成默认（2026-12-12，用户的决定）

`d203c78` 做了三件事：

- `scripts/run/boot.sh:137-143` 每次启动用 `tools/disk/apfs-volumes.py --boot-group` 从镜像读出启动卷组的 UUID，交给 loader 的 `boot_uuid=`。镜像没有卷组（旧的单卷镜像）时记一行日志，照旧按 `rd=` 找根。手填 UUID 的开关删了。
- BeringiaDisk 不再发布接口类型，也不发布介质类型（`kexts/BeringiaDisk/BeringiaDisk.cpp:186-200`）；`beringia_disk_virtual`、`beringia_disk_ssd` 两个实验用的启动参数删了。
- 测试：`tests/tools/test_boot_group.py`。

落地前的验证（任务 `image-bdefault-974313`，证据 `/home/solar/beringia-work/evidence/image-bdefault-202612121225/`）：同一份黄金镜像连开五次，再跑显示路径验收测试和 e2e。

| run | WindowServer / 登录完成 / 桌面可用，秒 |
|---|---|
| `20261212-122620` | 6.19 / 20.49 / 23.98 |
| `20261212-122929` | 6.60 / 20.42 / 23.60 |
| `20261212-123253` | 6.58 / 19.04 / 23.85 |
| `20261212-123738` | 5.96 / 17.64 / 22.19 |
| `20261212-124054` | 5.85 / 17.72 / 25.97 |

- 五次都正常结束，内核 panic 0 次。控制台每次都是 `rooting via boot-uuid from /chosen`、`AppleFileSystemDriver: publishing boot-uuid-media=disk1s1`，libignition 的 `root device info : 0x0`、`stage count : 0x8`、`preboot: failed to open preboot group directory: 2`，然后 dyld 的 `ignite() returned 2`。
- 五次的预热检查都是“这次开机的日志里没有首次开机的工作”：黄金镜像不用重做。
- 第三次从开始到结束用了 4.6 分钟，其余四次约 3.1 分钟；时间线上的三个时刻正常，多出来的时间在哪没有查。
- 显示路径验收测试（run `20261212-124404`）：两段都是 `TCC preflight=1`，2144 和 2219 帧全部完整、空白 0 帧，平均 35.6 和 36.9 帧/秒（最低 22.8 和 32.5）。2026-12-09 的三次是 21.6–34.3 和 30.9–37.8（run `20261209-114741`、`20261209-115515`、`20261209-120701`）。没有变化。
- e2e（run `20261212-124954`）：22 项通过、1 项失败、1 项跳过。Chrome、Safari、四个应用、Windows 共享、关机都通过。失败的是 `no-crash-loops`（`ScreenshotControls` 崩了 3 次），这是控制中心扩展那条已知问题，改动之前的 run 里每次也是 3 到 5 份报告（`docs/current-issues.md` 的那一行），不是这次改动带来的。

### 控制台上的 “grafting is not allowed on a software crypto DATA volume”

四次开机都有这句（每次 4 行，出自 `MobileAssetEarlyBootTask` 想把上次开机留下的“安全资产”嫁接到 Data 卷上）。读 apfs.kext 的 `apfs_is_graft_supported`：卷完全不加密、容器走软件加密（容器标志的软件加密位，或者没有硬件加密设备）、卷的角色是 Data，三样都成立就拒绝。能装 macOS 26 的 Intel Mac 都带 T2 芯片，磁盘加密在硬件里（按苹果公开的机型支持列表，未另行核对）；我们的平台没有，所以这是平台的差别，不是镜像的偏差，构建器改不了。它只管宿主文件在 Data 卷上的嫁接：扩展映像放在 Preboot 卷上（角色不是 Data，卷不加密），不受这一条限制。那个开机任务本身这次也没有东西可嫁接（“Unable to determine graft list from previous boot”）。

### 还原 OS 映像的第二条路：用 macOS 自己的库（2026-12-12 补；实验见下一小节）

苹果自己把 `RIDIFF10` 补丁还原成映像的函数就在系统里：`/usr/lib/libParallelCompression.dylib` 导出 `RawImagePatch`、`RawImageGetPatchInfo`、`RawImageDiff`（25A353 的 x86_64 共享缓存；从缓存里取出这个库的代码段反编译，在 `analysis/s3-rawimage`）。所以不必先写出与苹果逐位一致的压缩器：在已经开起来的客体里写一个小程序调用它，得到的就是苹果的代码压出来的 `os.dmg`。

读到的 `RawImagePatch`：

- 只有一个参数，指向一个结构：进度回调和它的上下文（两个指针，可以为空；回调返回负数就中止）、输入映像路径（为空时取输出路径，即原地打补丁）、输出映像路径、补丁文件路径、标志（32 位；第 0 位是读写不走缓存）、线程数（0 为默认，最多用 2 个）、日志详细程度。
- 补丁头的魔数是 `RIDIFF10`，里面有若干“变体”；只有一个变体时日志称 “full replacement”，不需要输入映像。更新包里 OS 和 App 两个映像的补丁都是这种（文件头偏移 8 的变体数都是 1，2026-12-12 读文件头核对）。
- 映像里文件的 fork 由库自己的 fork 输出流写（`aaForkOutputStreamOpen`），压缩用库里的 `PCompressLZBITMAPEncode` 等编码器，就是先前开源实现对不上的那一种。
- 它自己校验：补丁里带摘要，还原完比对，对不上报 “digest mismatch”。所以结果对不对，函数的返回值就说明了；封印根哈希相等是第二道验收。

这条路的代价：构建分两段（先用今天的办法做出能开机的镜像，在客体里还原映像，再做原生布局的镜像），客体里要放得下补丁（OS 的 1.5 GB）和输出（2.4 GB），今天的容器只剩 4 GB。在主机上直接跑这个库要一个能运行 macOS 用户态程序的环境，我们没有。

### 还原和原生布局的实验（2026-12-12，做了）：映像还原得出来，嫁接被 AppleImage4 拒绝，因为这个平台没有 NVRAM

三个任务（`image-s3-cryptex-1027093`、`-1128380`、`-1149920`；证据在 `/home/solar/beringia-work/evidence/image-s3-cryptex-2026121213*`，脚本和日志在 `r0/scratchpad/sdd/2026-12-08-boot-speed/cx-job.sh`、`cx-job.log`，不进仓库）。

**还原（run `20261212-130910`）。** 客体里一个 40 行的小程序调用 `RawImagePatch`（输入为空，输出文件不存在）：

| 映像 | 结果 | 大小 | 用时 |
|---|---|---|---|
| `app.dmg` | 返回 0，日志 “ImagePatch: Digest match. Output reconstructed.” | 48 234 496 字节 | 5 s |
| `os.dmg` | 同上 | 2 350 907 392 字节 | 128 s |

- 还原出的文件整体的 SHA-384 不等于票据里 `caos`、`csos` 两项的摘要。`RawImagePatch` 自己的摘要只覆盖它经 fork 流读写的区段（`rawimg_get_digests`、`rawimg_digest_worker`），不是整个文件。
- 和苹果的原件比（更新包里 App 映像有一份原件，`app-patch/reference/090-87766-656.dmg`，大小相同）：86 421 个字节不同，分布在 1 101 个 4 KiB 块里，都是还原的文件为零、原件有数据的短区段。为什么：未核实（猜测是 fork 之外的填充）。
- 签名的根哈希在两份文件里的同一个偏移各出现一次（App 1335424；`os.dmg` 的在 30220416）。内核嫁接时比的是这个封印，不是整个文件的摘要。
- 票据签的是根哈希文件：`cssy`、`casy` 两项的摘要等于 `090-87704-616.dmg.root_hash`、`090-87766-656.dmg.root_hash` 的 SHA-384。

**原生布局的开机（run `20261212-132556`）。** 黄金镜像的一份临时副本，Preboot 里放 `<卷组 UUID>/cryptex1/current/`：还原的 `os.dmg`、苹果原件 `app.dmg`、两个根哈希、两个信任缓存、票据。

- libignition 走了原生路径：“cryptex1 sniff”、“created graft point: Cryptexes/OS”、打开四个对象、“grafting: method = syscall”，然后 **“graft: os: graftdmg: 80”**。另有一行 “livefs boot; skipping app cryptex”（根卷不是从快照挂载的，App 映像这次不嫁接；它的条件还没读）。
- 内核：`AppleImage4: odometer[CHIP_CRYPTEX1_BOOT_X86]: failed to query odometer cylinder: CPRO: 2` → `failed to prepare anti-replay: 2` → `root_hash_execution_cb: img4_firmware_execute: failed to authenticate root-hash` → `handle_fsioc_graft: Failed to validate image4 payload and manifest for grafting: 2` → `apfs_graft: Failed to authenticate root hash (volume type 4): 80`。
- OS 映像嫁接失败以后 libignition 停机（上文“缺了会怎样”一栏说的那样），这次开机到此为止。**所以原生布局不能在嫁接能通过之前发布。**

**AppleImage4 在查什么**（KDK 里带符号的 `AppleImage4.kext`，反编译在 `/home/solar/beringia-work/analysis/s3-image4/`；数据段里的表用 `machodata.py` 按符号读）：

- 验证清单之前它先做防回滚检查（代码里叫 odometer），依次问三个属性：混搭防护（`AMNM`）、证书的生产状态（`CPRO`）、证书的安全模式（`CSEC`）。x86 的 cryptex1 芯片（`CHIP_CRYPTEX1_BOOT_X86`）自己没有这些值，交给平台。
- x86 的平台实现（`darwin_cpl0_query_property_bool`、`_uint32`、`_uint64`）从 `/options`（NVRAM）读变量，名字都以 `94B73556-2197-4702-82A8-3E1337DAFBFB:` 开头：`ApProductionStatus`、`ApSecurityMode`、`EffectiveProductionStatus`、`EffectiveSecurityMode`、`ApChipID`、`ApBoardID`、`ApSecurityDomain`、`ApECID`、`CertificateEpoch`。这一组是 Apple Secure Boot 的变量，Intel Mac 上由启动器在开机时写进 NVRAM。读不到就返回 2（`ENOENT`），就是控制台上那一行。
- 票据（`apticket.x86legacyap.im4m`）要的值：`CHIP` 0x8012、`BORD` 0xf0、`SDOM` 1、`CPRO` 1、`CEPO` 1；没有 `ECID`，不绑定机器。
- 我们的平台没有 NVRAM：XNU 的 `IODTNVRAM` 被托管补丁做成了空壳（`xnu/patches/hosted/0016-make-iodtnvram-a-stub-no-nvram-on-the-hosted-pla.patch`），任何变量都读不到，写入返回 78（libignition 想记下嫁接失败时也是这个错误）。

**下一步的实验（已排队，任务 `nvram-graft-1254909`）**：加载器像 Apple 芯片上的 iBoot 那样，在设备树 `/chosen` 里交给内核一份 NVRAM 镜像（`nvram-proxy-data`，格式见 `iokit/Kernel/IONVRAMV3Handler.cpp`），里面是上面这组变量；XNU 去掉空壳补丁，用它自己的 `IODTNVRAM`。在独立的工作树里做（`tmp/nvram`），先看普通开机，再看嫁接。


## S5 Preboot 的原生内容（阅读部分；未做完）

今天黄金镜像的 Preboot 卷（2026-12-12 只读挂载 `system.warm.img` 的第 2 个卷）只有两样：

- `Cryptexes/App`：App 扩展映像的内容，展开成目录（3 206 个名字，`build-container.sh` 放的）。这个位置本身是原生的：launchd 的二进制里有 `/System/Volumes/Preboot/Cryptexes/App/System/Library`、`/System/Volumes/Preboot/Cryptexes/OS/System/Library` 这些搜索路径（对 `/sbin/launchd` 做 `strings`），`/System/Cryptexes/App`、`/System/Cryptexes/OS` 是指向它们的符号链接。不原生的是内容的来法：原生是把映像嫁接到这个目录上，我们是把文件直接放在里面；`Cryptexes/OS` 我们没有，内容合并在系统卷里。
- `com.apple.security.cryptexd/Cryptexes`：空目录，cryptexd 开机时自己建的。

没有以启动卷 UUID 命名的目录，也就没有原生放在它下面的任何东西。launchd 在它下面找几个标记文件（`var/db/.com.apple.eacs`、`var/db/.com.apple.templatemigration`，格式串 `/System/Volumes/Preboot/%s/%s`，UUID 取自 `kern.apfsprebootuuid`，取不到再用 `kern.bootuuid`），据此选启动模式。

开机时谁去读 Preboot，从一次开机的日志里能看到的（run `20261212-073430` 的统一日志和 launchd 日志）：

| 谁 | 读什么 | 日志原话 |
|---|---|---|
| launchd（开机任务 `detect-installed-roots`） | `<启动对象目录>/.roots-installed` 标记文件 | “Unable to get boot-object-path. Giving up”；给了 `boot-uuid` 以后是 “No cookie: /System/Volumes/Preboot/<UUID>/.roots-installed”（run `20261212-085511`） |
| softwareupdated、mobileassetd | `<启动 UUID>/cryptex1/current/rollback` | “Checking if rollback objects are present in preboot at path: /System/Volumes/Preboot//cryptex1/current/rollback, exists: NO”（两个斜杠之间本该是启动 UUID，取不到所以是空的），以及 “Cryptex1 RestoreVersion ((null)) … not present” |
| storagekitd | 把 Preboot 当作一个可清理缓存的卷 | “CACHE_DELETE_ERROR = Bad volume: /System/Volumes/Preboot” |
| AppSSODaemon | 卷的 Preboot 密钥 | “copyPrebootKeysForVolumeUUID:” |

扩展映像的原生位置是 `Preboot/<启动 UUID>/cryptex1/current/`，里面的文件见 S3 的表；`<Preboot>/Cryptexes/OS`、`Cryptexes/App`、`Cryptexes/Incoming` 是 libignition 开机时自己建的嫁接点，不用构建器建。

还没有做的：原生 Preboot 上其余的文件（启动器、内核缓存、系统版本、加密用户信息等）的完整清单。它们由安装器写，更新包里没有现成的列表；哪些在我们的启动方式下有读者，要靠上表这种办法逐个确认。`boot.efi` 和内核缓存不参与我们的启动（loader 直接加载内核）。

顺带看到的：容器里 macOS 自己建的 `Update` 卷里有 `last_update_result.plist`、`restore.log`、`Controller/`、`Firmware/`。

## 第 0 阶段的出口：原生 / 做得到 / 留作偏差

把审计表（`2026-12-12-image-audit.md` 的行号）和上面各节的结论合在一起。“第一版”指构建器写出的第一个镜像。

| 项 | 依据 | 第一版怎么做 |
|---|---|---|
| 系统卷上多出或缺少的目录和文件（审计第 1–4 行） | 没有理由的偏差 | 原生：按清单写，不会再有 |
| 硬链接（第 10 行，9 476 组） | S1：linux-apfs-rw 写得出，macOS 里正常 | 原生 |
| 卷的角色与卷组 | S6：`mkapfs` 都能写 | 原生 |
| firmlink 的标志与属性、目录的 `INODE_NO_RSRC_FORK`、`com.apple.rootless` | 值对齐原生，写入方式是事后改盘 | 值原生；写法不变。rootless 的值在第 1 阶段对着归档逐项比 |
| Data 卷 | S2：只用模板能预热收敛、开到桌面 | 从模板生成；“清开机状态”一段不再需要。`Data.symlink-patterns` 的含义未核实，先照抄内容 |
| 扩展属性（第 11 行，151 595 项） | 推测是透明压缩，未核实 | 第 1 阶段读归档确认后再定 |
| 磁盘类型与启动 UUID | S3 的 B：已是默认（`d203c78`）；五次开机、显示路径验收测试、e2e 都没有因它出问题 | 原生：启动脚本从镜像读卷组 UUID，磁盘不报成虚拟 |
| 固态标志 | 对读盘策略的影响没有测；没有证据 | 不发布（实验开关已删） |
| 扩展映像的内容（第 5–8 行：36 个框架、共享缓存、53 个二进制、Safari） | S3：映像用 macOS 自己的 `RawImagePatch` 还原出来了；AppleImage4 拒绝嫁接，因为平台没有 NVRAM，读不到 Apple Secure Boot 变量；嫁接失败会停机 | 未定：先做托管 NVRAM 的实验（方向是原生，用户 2026-12-12）；嫁接通过之前沿用合并的做法 |
| Preboot 的内容 | S5：位置清楚了，完整清单未做 | 以卷组 UUID 命名的目录由构建器建；其余跟着上一行 |
| 封印与快照 | S4：没有工具能写；XNU 在 x86_64 上不要求 | 留作偏差 |
| 蓝牙的 HAL 插件挪开、停用 `cloudd`、停用 `bluetoothd`（第 9 行和第 4 节） | 各有 run 记录的理由，都是在旧镜像上得到的 | 第一版不带；新镜像上问题重现了再逐条加回，带 run id（用户 2026-12-12 的决定） |
| 账户与自动登录、托管设置、GPU bundle | 产品必需 | 留，各自成一个模块（预热脚本今天做的事） |
| Data 卷上不能嫁接（software crypto） | 平台没有硬件加密 | 不属于镜像，改不了 |

