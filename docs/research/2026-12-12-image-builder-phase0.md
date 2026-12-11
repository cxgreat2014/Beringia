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

## S2 Data 卷从模板生成：实验未做，只有读到的

问题：今天的 Data 卷是从一份开过机的源镜像里复制 firmlink 目标的内容，再清掉开机状态。原生的 Data 卷由系统卷里的模板 `/System/Library/Templates/Data` 生成。只用模板能开到哪一步。

读到的：

- 清单里模板有 18 540 项（另有同级的 `Data.symlink-patterns` 一个文件）。按路径前两级分（名字在空格处截断）：`Library/Application…` 8 029、`System/Library` 4 988、`Library/Apple` 1 218、`Library/WebServer` 1 166、`Library/User…` 665、`Library/Documentation` 637、`private/var` 524、`Library/Ruby` 433、`private/etc` 257、`usr/share` 180，其余更少；`Users/Shared`、`Applications/Utilities` 各 2 项。
- launchd 里有一个与模板有关的启动模式：开机任务 `select-boot-mode` 在 `Preboot/<启动 UUID>/var/db/.com.apple.templatemigration` 这个标记文件存在时把启动模式设成第 3 种（反编译的 launchd，函数 `FUN_10002987c`）。`/usr/libexec/bootinstalld` 的字符串里有 `System/Volumes/Data/.com.apple.templatemigration.boot-install.plist`。这像是系统更新后由 macOS 自己把模板迁移进 Data 卷的机制；谁执行、做哪些事，没有读到，**未核实**。它同样要启动 UUID（S3 的第 2 项）。

没有做的：实验本身。打算这样做：冷镜像的副本上把 Data 卷换成“模板的内容，加上 firmlink 目标目录”，不带源镜像里的任何东西，开机看停在哪里（预期进首次开机的设置助理，因为没有用户账户），缺什么逐条记。账户怎么原生地建，是构建器第 1 阶段的另一个问题。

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
| preboot | 按角色找到 Preboot 卷并挂上；打开 `<Preboot>/<kern.bootuuid>` 这个目录 | 这个 sysctl（`bsd/kern/kern_sysctl.c:2957-2986`）的值来自设备树 `/chosen/boot-uuid`（`IOGetBootUUID`，`iokit/bsddev/IOKitBSDInit.cpp:428-452`），loader 今天没有给，sysctl 返回 `ENOENT`。这时按代码有两种走法：配置里的 UUID 指针为空，返回 90，dyld 停机（“ignition failed”）；指针指向空串，打开目录失败，返回 2，dyld 退回系统卷上的共享缓存。今天控制台上 `volume group uuid` 一行印的是空串而不是 `n/a`，推测是后一种，未实测 |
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
| `apticket.x86legacyap.im4m` | 苹果签名的清单；文件名由硬件目标 `x86legacyap` 拼出 | libignition 允许没有，但内核不允许（见下） |

内核这一侧：

- XNU 的 `graft_secureboot_cryptex`（`bsd/vfs/vfs_syscalls.c:624-712`）：清单或根哈希的描述符无效返回 `EINVAL`；映像所在的挂载带 `MNTK_VIRTUALDEV` 时返回 `ENODEV`（注释 “We do not allow grafts inside disk images”）；其余交给文件系统的 `FSIOC_GRAFT_FS`。
- apfs.kext 的 `apfs_graft`：没有封印的映像拒绝（“Graft of an unsealed image … is not allowed”）；`authenticate_root_hash` → `validate_payload_and_manifest` 用 AppleImage4 按 x86 的 cryptex1 环境验证清单和根哈希，再把根哈希与映像里的封印比对（`validate_on_disk_root_hash`）。`is_root_hash_authentication_required` 把卷分成七类（Root Volume 三种、BaseSystem、RSR Graft、Strict Graft、Generic）：Strict Graft 总要认证；BaseSystem、RSR Graft、Generic 只在 `csr_check(0x10)` 通过时跳过（`CSR_ALLOW_APPLE_INTERNAL`，`bsd/sys/csr.h:46`）。开机嫁接的映像属于哪一类没有读，但 loader 给的 `csrActiveConfig` 是 `0x6f`，没有 `0x10` 这一位，所以哪一类都不会跳过。

所以嫁接只接受**苹果原样的映像**：映像里的封印要和苹果签名的根哈希对上。

### 我们手里有什么

| 要的东西 | 现状 |
|---|---|
| 磁盘不报成虚拟 | 改 BeringiaDisk 的一处属性。改了以后 APFS 的另外三处行为也跟着变（根快照、`handle_mount`、损坏时是否 panic），要实测。苹果自己给虚拟机用的磁盘驱动有先例：KDK 里的 `AppleVirtIOStorage.kext` 的字符串表里有 `Protocol Characteristics`、`Physical Interconnect Location`、`Internal`、`Medium Type`、`Solid State`，没有 `Physical Interconnect` 和 `Virtual Interface`（只看了字符串，没有反编译）；`nx_is_virtual` 取不到 `Physical Interconnect` 时返回假 |
| `/chosen/boot-uuid` | loader 没有给；要加（值是系统卷所在卷组的 UUID，`mkapfs` 建卷时就有） |
| `os.dmg.root_hash`、`os.dmg.trustcache`、清单 | 更新包里有：`090-87704-616.dmg.root_hash`、`.trustcache`、`.trustcache.x86legacyap.im4m`（已在资产目录 `installer/ota-25A353-full/x86-sidecars/`）。清单里是否同时覆盖 App 映像的对象，未核实 |
| `os.dmg` 本身 | 更新包里只有补丁格式（`RIDIFF10`），没有现成的映像。早先的笔记（见下）说还原不出逐字节相同的映像。**这是唯一没有路的一项** |
| `app.dmg` 及其根哈希 | 资产里有一份完整映像（`app-patch/reference/090-87766-656.dmg`），来源未核实；根哈希文件不在已取的文件里 |
| AppleImage4 在这台机器上能否通过验证 | 它加载了（控制台 “Darwin Image4 Extension Version 7.0.0”）；验证能否通过未核实，要有了映像才能试 |

### OS 映像的还原（S3 的 a 部分；线索，本次没有重做）

移植早期有人分析过补丁格式，留下一份笔记和中间文件（`/home/solar/beringia-work/analysis/p3-cryptex/notes.md`，2026-11-28；工具没有进仓库）。按“先前的结论不经核实不照搬”，下面只当线索：

- `RIDIFF10` 解开后是两部分：全部文件的未压缩内容（OS 映像 2 757 个 fork，5.6 GB），和一份“模板”（映像的 APFS 元数据，各 fork 所在的区段清零）。
- 映像里 fork 是压缩存放的。要还原出与苹果相同的映像，得用和苹果完全一致的压缩器把每个 fork 压回去；笔记里试过的开源实现压出来的长度对不上（“overflows the Apple extent capacities”），所以当时没有做出来。
- 苹果自己的安装器就是从这个补丁还原出映像的，所以算法是确定的；差的是一个与苹果逐位一致的压缩器。验收标准是现成的：还原出的映像算出的封印根哈希等于 `090-87704-616.dmg.root_hash` 里的值。

### 由此得到的三个选项（留给第 0 阶段出口的决定）

| 选项 | 做什么 | 得到什么 | 代价与风险 |
|---|---|---|---|
| A 维持今天的路径 | 不改磁盘属性；构建器照今天的办法把 OS 映像的内容合并进系统卷 | 能开机，已验证 | 审计表第 5–8、10 行的偏差全部保留；内核继续把系统盘当磁盘映像 |
| B 磁盘改成非虚拟，给出 `boot-uuid`，不放 `cryptex1` | 一处 kext 属性、一处 loader 设备树 | 内核和各服务看到的是一块内部磁盘和一个有启动 UUID 的系统；libignition 自己退回系统卷上的共享缓存（“ignition disabled”，是它自带的分支） | 镜像里的偏差一条不少；APFS 另外三处行为变化要实测。便宜，可以先做 |
| C 完全原生 | B，加上还原出苹果原样的 `os.dmg`、`app.dmg`，按原生位置放进 Preboot | 审计表第 5–8、10 行的偏差消失；信任缓存、共享缓存都走原生路径 | 要一个与苹果逐位一致的压缩器（工作量未知，有明确的验收标准）；AppleImage4 的验证在这台机器上能否通过未核实 |

B 是 C 的前两步，本身也是一次便宜的实验（S3 的 c 部分）：改两处、开一次机、看 libignition 的日志走到哪一阶段、APFS 的三处行为各自怎样。还没有做。

## S5 Preboot 的原生内容（阅读部分；未做完）

今天黄金镜像的 Preboot 卷（2026-12-12 只读挂载 `system.warm.img` 的第 2 个卷）只有两样：

- `Cryptexes/App`：App 扩展映像的内容，展开成目录（3 206 个名字，`build-container.sh` 放的）。这个位置本身是原生的：launchd 的二进制里有 `/System/Volumes/Preboot/Cryptexes/App/System/Library`、`/System/Volumes/Preboot/Cryptexes/OS/System/Library` 这些搜索路径（对 `/sbin/launchd` 做 `strings`），`/System/Cryptexes/App`、`/System/Cryptexes/OS` 是指向它们的符号链接。不原生的是内容的来法：原生是把映像嫁接到这个目录上，我们是把文件直接放在里面；`Cryptexes/OS` 我们没有，内容合并在系统卷里。
- `com.apple.security.cryptexd/Cryptexes`：空目录，cryptexd 开机时自己建的。

没有以启动卷 UUID 命名的目录，也就没有原生放在它下面的任何东西。launchd 在它下面找几个标记文件（`var/db/.com.apple.eacs`、`var/db/.com.apple.templatemigration`，格式串 `/System/Volumes/Preboot/%s/%s`，UUID 取自 `kern.apfsprebootuuid`，取不到再用 `kern.bootuuid`），据此选启动模式。

开机时谁去读 Preboot，从一次开机的日志里能看到的（run `20261212-073430` 的统一日志和 launchd 日志）：

| 谁 | 读什么 | 日志原话 |
|---|---|---|
| launchd（开机任务 `detect-installed-roots`） | `<启动对象目录>/.roots-installed` 标记文件 | “Unable to get boot-object-path. Giving up” |
| softwareupdated、mobileassetd | `<启动 UUID>/cryptex1/current/rollback` | “Checking if rollback objects are present in preboot at path: /System/Volumes/Preboot//cryptex1/current/rollback, exists: NO”（两个斜杠之间本该是启动 UUID，取不到所以是空的），以及 “Cryptex1 RestoreVersion ((null)) … not present” |
| storagekitd | 把 Preboot 当作一个可清理缓存的卷 | “CACHE_DELETE_ERROR = Bad volume: /System/Volumes/Preboot” |
| AppSSODaemon | 卷的 Preboot 密钥 | “copyPrebootKeysForVolumeUUID:” |

扩展映像的原生位置是 `Preboot/<启动 UUID>/cryptex1/current/`，里面的文件见 S3 的表；`<Preboot>/Cryptexes/OS`、`Cryptexes/App`、`Cryptexes/Incoming` 是 libignition 开机时自己建的嫁接点，不用构建器建。

还没有做的：原生 Preboot 上其余的文件（启动器、内核缓存、系统版本、加密用户信息等）的完整清单。它们由安装器写，更新包里没有现成的列表；哪些在我们的启动方式下有读者，要靠上表这种办法逐个确认。`boot.efi` 和内核缓存不参与我们的启动（loader 直接加载内核）。

顺带看到的：容器里 macOS 自己建的 `Update` 卷里有 `last_update_result.plist`、`restore.log`、`Controller/`、`Firmware/`。
