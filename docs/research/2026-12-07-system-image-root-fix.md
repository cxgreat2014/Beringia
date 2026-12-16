<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 系统镜像根治：研究记录

2026-12-07 起。计划见 [2026-12-07-system-image-root-fix.md](../superpowers/plans/2026-12-07-system-image-root-fix.md)。
本文按任务追加；第 1 节是 Task 1 的块分类，供 Task 2、4、5、8 使用。

## 1. rescue 分支 wip 的改动块分类（Task 1 Step 1）

**来源**：`rescue/image-20261206/wip`（`2b2a81d`，父提交 `69ded26`）。`git cherry work-144hz 69ded26` 没有 `+`。

**范围**：`git diff 69ded26 rescue/image-20261206/wip`，共 26 个文件、60 个块，另有 3 个文件改了模式。

**编号**：hN 按 diff 里的顺序编号，括号里是 `69ded26` 一侧的起始行（`@@ -L`）。

**判据**（计划 Task 1 Step 1）：块里涉及以下任一项即算 T22：

- container、`container-mount.sh`、`BERINGIA_SYSTEM_ROOT`、APFSPROGS；
- 卷组或 Data 卷、firmlink、`system.container.img`、mds。

“部分”表示一个块里两类都有，分别写去向。

**去向**：

| 去向 | 内容 |
|---|---|
| Task 1 | 本任务 |
| Task 2 | 挂载镜像的调用方 |
| Task 4 | golden 的选择 |
| Task 5 | 去掉每次 run 对操作系统的修补 |
| Task 8 | 文档 |
| 留在 rescue | 附一句理由 |

69ded26 之后 work-144hz 也改过其中 10 个文件。对这些文件，这里判的是 wip 的块，不是 work-144hz 自己的改动。

| 文件 | hunk | T22 | 去向 |
|---|---|---|---|
| docs/adr/0011-apfs-container-image.md | 模式 100644→100755 | 否 | 留在 rescue：文档被误设为可执行 |
| 同上 | h1（-1）Status 加“Phase 0 done offline” | 是 | Task 8 |
| 同上 | h2（-66）构建步骤 1：选定 mkapfs 补丁及理由 | 是 | Task 8 |
| 同上 | h3（-81）phase 0/1/2/2b/2c 的结果，phases 表 | 是 | Task 8（是先前 agent 的说法，引用前逐条核对） |
| 同上 | h4（-110）mds 假设一条的后果 | 是 | Task 8 |
| docs/current-issues.md | h1（-43）mds 行改为“容器已修”；新增 firmlink 行（已修）；新增 linux-apfs-rw 同时读写挂两个卷就 oops 的一行 | 是 | Task 8。mds 行按 Task 8 删掉；“同时读写挂两个卷”那行是长期约束，宜保留 |
| 同上 | h2（-204）“Two instances”行追加两件事：两实例时 Chrome 的 Share 子菜单卡死；harvest 和 e2e 日志拷贝停在 Preboot 的 `ro,vol=2` 挂载 | 部分 | Chrome 卡死留在 rescue：两实例的内存和 iconservices 问题，与镜像无关。`vol=2` 是容器挂载问题，由 Task 2 / Task 7 Step 4 核实，文档归 Task 8（未核实，见 N5） |
| docs/usage.md | 模式 100644→100755 | 否 | 留在 rescue：误设可执行位 |
| 同上 | h1（-103）以原生 viewer 为默认窗口 | 否 | 留在 rescue：viewer 与 FPS 显示 |
| 同上 | h2（-120）每次测试启动都自动开 viewer | 否 | 留在 rescue：viewer |
| 同上 | h3（-143）FPS 画在屏幕上 | 否 | 留在 rescue：viewer 与 FPS 显示 |
| 同上 | h4（-155）viewer.py 只作后备 | 否 | 留在 rescue：viewer |
| 同上 | h5（-169）Chrome 一节：viewer 命令、Baidu 搜索策略；fetch-chrome 条目的两行被并成一行 | 否 | 留在 rescue：viewer 与 Chrome omnibox。并行是 wip 的笔误 |
| 同上 | h6（-294）图标缓存默认开启，harvest 带上 LaunchServices 库；“harvest 经 container-mount.sh 挂载、容器的 Data 卷可用”半句 | 部分 | 开关和 LaunchServices 留在 rescue：图标缓存开关。container-mount 那半句是文档，归 Task 8（N1） |
| 同上 | h7（-363）Spotlight/mds：容器修好了 | 是 | Task 8 |
| 同上 | h8（-444）新增一节“The container image (T22, experimental)” | 是 | Task 8。文中“firmlink 未解决、apps-open 失败”已被 ADR 的 phase 2c 推翻，要重写 |
| scripts/lib/env.sh | h1（-26）`APFSPROGS_GIT`、`APFSPROGS_COMMIT` | 是 | Task 1（已移入） |
| 同上 | h2（-35）`BERINGIA_APFSPROGS` | 是 | Task 1（已移入） |
| scripts/run/chrome-demo.sh | h1（-1）文件头：改用原生 viewer | 否 | 留在 rescue：viewer |
| 同上 | h2（-12）“After:”一段：改用原生 viewer | 否 | 留在 rescue：viewer |
| 同上 | h3（-22）`BERINGIA_ICON_CACHES` 默认开启的说明 | 否 | 留在 rescue：图标缓存开关 |
| 同上 | h4（-61）用 `apfs-volumes.py` 数卷，容器就不加 `beringia_hide_preboot=1` | 是 | Task 4 / Task 5，不原样移植。Task 4 让容器成为唯一的 golden，按卷数分支就没有意义了；Task 5 无条件删掉 hide |
| 同上 | h5（-74）容器时跳过 `framework-links.py` 和 `app-cryptex.sh` | 是 | Task 5（无条件删掉） |
| 同上 | h6（-95）图标缓存默认为 1；容器时在 gui-user.py 之后再跑一次 hosted-settings.py | 部分 | 默认为 1 留在 rescue：图标缓存开关。再跑 hosted-settings 归 Task 2，但 chrome-demo.sh 不在 Task 2 的文件清单里（N1）；其他入口也有同样的问题（N3） |
| 同上 | h7（-122）`start_viewer` 和结尾提示 | 否 | 留在 rescue：viewer |
| scripts/run/experiment.sh | h1（-71）image patch 经 `container-mount.sh -o readwrite` 挂载；容器时另外只读挂 golden 的 System 卷，并设 `BERINGIA_SYSTEM_ROOT` | 是 | Task 2 |
| tests/README.md | h1（-5）`disk/` 一条和 `developer-tools.sh` 一条 | 部分 | `disk/` 归 Task 8；developer-tools 那条跟随该文件，留在 rescue |
| tests/disk/container.sh | 新文件 | 是 | Task 1（已移入） |
| tests/e2e/chrome-desktop.sh | h1（-364）日志拷贝经 container-mount.sh 挂载 | 是 | Task 2 |
| tests/e2e/developer-tools.sh | 新文件 | 否 | 留在 rescue。文件头自述为“T22 镜像之后的 app track”，经 SSH 检查 Command Line Tools、git、Homebrew、`brew install`。它不构建、不挂载、也不检查容器，只在输出里 `df -h / /System/Volumes/Data`，不属于本计划 |
| tools/README.md | h1（-6）input/、viewer/ 两行：原生 viewer 为默认 | 否 | 留在 rescue：viewer |
| tools/debug/harvest.sh | h1（-81）经 container-mount.sh 挂载 | 是 | Task 2 |
| 同上 | h2（-102）另外拷 `Users/*/Library/Logs/DiagnosticReports` | 否（在判据之外） | 留在 rescue。但它影响 Task 7 的 no-crash-loops，见 N2 |
| 同上 | h3（-117）`clear` 时也删用户目录下的 .ips | 否（在判据之外，与 h2 成对） | 同 h2 |
| tools/debug/run-files.sh | h1（-24）经 container-mount.sh 挂载 | 是 | Task 2 |
| tools/disk/README.md | 模式 100644→100755 | 否 | 留在 rescue：误设可执行位 |
| 同上 | h1（-58）icon-caches 一行：harvest 带 LaunchServices 库、经 container-mount 挂载 | 部分 | LaunchServices 与开关的说明留在 rescue：图标缓存。container-mount 那半句是文档，归 Task 8（N1） |
| 同上 | h2（-68）新增一节“The system image as an APFS container”的工具表 | 是 | Task 8 |
| tools/disk/apfs-inode-flags.py | 新文件 | 是 | Task 1（已移入） |
| tools/disk/apfs-volumes.py | 新文件 | 是 | Task 1（已移入） |
| tools/disk/apfs-xattr-flags.py | 新文件 | 是 | Task 1（已移入；build-container.sh 会调用它） |
| tools/disk/apfsprogs/0001-mkapfs-several-volumes-with-roles-and-a-volume-group.patch | 新文件 | 是 | Task 1（已移入） |
| tools/disk/build-apfsprogs.sh | 新文件 | 是 | Task 1（已移入） |
| tools/disk/build-container.sh | 新文件 | 是 | Task 1（已移入） |
| tools/disk/container-mount.sh | 新文件 | 是 | Task 1（已移入） |
| tools/disk/gui-user.py | h1（-17）用户模板从 `BERINGIA_SYSTEM_ROOT` 取 | 是 | Task 2 |
| tools/disk/hosted-settings.py | h1（-28）文档串加 Baidu 说明；`import errno` | 部分 | 文档串留在 rescue：Chrome omnibox。`import errno` 跟随 h2 的 EROFS 部分，归 Task 2（如果要的话） |
| 同上 | h2（-77）`classic_scrolling` 容忍只读（EROFS）的模板；新增 `chrome_search()` | 部分 | EROFS 归 Task 2，但在只读写挂 Data 卷时它是死代码（N3）。`chrome_search` 留在 rescue：Chrome omnibox |
| 同上 | h3（-114）调用 `chrome_search` 和输出文字 | 否 | 留在 rescue：Chrome omnibox |
| tools/disk/icon-caches.sh | h1（-19）状态说明（其中一段：harvest 经 container-mount.sh 挂载，容器的 Data 卷可用）；`BERINGIA_ICON_CACHES` 为 0 或 1 时表示默认目录；harvest 对快照 run 用 `disk-copy.sh --attach` | 部分 | 状态说明里 container-mount 那段注释归 Task 2（随 h2，N1）。开关、快照 attach 和其余状态说明留在 rescue：图标缓存开关 |
| 同上 | h2（-51）tmp 改成绝对路径；harvest 经 container-mount.sh 挂载 | 部分 | container-mount 归 Task 2，但不在 Task 2 清单里（N1）。realpath 留在 rescue |
| 同上 | h3（-68）harvest 带上 LaunchServices 库；把 container-mount.sh 的路径传进子 shell | 部分 | 传路径跟随 h2，归 Task 2。LaunchServices 留在 rescue：图标缓存 |
| 同上 | h4（-83）install 的检查另外接受有 `private` 的根（容器的 Data 卷） | 是 | Task 2。是防御性的：Data 卷的根很可能已有 `System/Library`（N1、N4） |
| 同上 | h5（-97）数 store 里的文件 | 否 | 留在 rescue：图标缓存日志 |
| 同上 | h6（-107）日志里带上文件数 | 否 | 留在 rescue：图标缓存日志 |
| tools/disk/launchd-disabled.py | h1（-26）另外接受有 `private/var/db` 的根（容器的 Data 卷） | 是 | Task 2。是防御性的：Data 卷的根很可能已有 `System/Library`，work-144hz 的检查就能通过（N4） |
| tools/viewer/viewer.c | h1–h7（-6、-52、-503、-548、-559、-582、-897）在屏幕上画 FPS | 否 | 留在 rescue：viewer 与 FPS 显示。work-144hz 已有等价实现（`tools/viewer/viewer.c:9`、`tools/viewer/viewer.c:58`、`tools/viewer/viewer.c:694-705`），dry-run 判为已应用 |

### 1.1 汇总

60 个块的判定：

| 判定 | 块数 |
|---|---|
| 是 | 27 |
| 否 | 23 |
| 部分 | 10 |

另有 3 处模式改动，全部判“否”。

T22 部分的去向：

| 去向 | 整块是 T22 | 部分块的 T22 一半 |
|---|---|---|
| Task 1 | 10：env.sh 2 个，新文件 8 个，均已移入 | — |
| Task 2 | 7：experiment.sh、chrome-desktop.sh、harvest h1、run-files.sh、gui-user.py、launchd-disabled.py、icon-caches h4 | 6：chrome-demo h6、hosted-settings h1/h2、icon-caches h1/h2/h3 |
| Task 4 / Task 5 | 1：chrome-demo h4 | — |
| Task 5 | 1：chrome-demo h5 | — |
| Task 8 | 8：ADR 4 个，current-issues h1，usage h7/h8，tools/disk/README h2 | 4：current-issues h2、tests/README h1、usage h6、tools/disk/README h1 |

留在 rescue 的是“否”的块，以及“部分”块里非 T22 的一半：

- **viewer 与 FPS 显示**：viewer.c ×7、usage h1–h5、chrome-demo h1/h2/h7、tools/README。
- **Chrome omnibox**：usage h5，hosted-settings h1/h2/h3 的非 T22 部分。
- **图标缓存开关**：chrome-demo h3、icon-caches h5/h6，以及 usage h6、chrome-demo h6、tools/disk/README h1、icon-caches h1/h2/h3 的非 T22 部分。
- **developer-tools.sh**：该文件和 tests/README 里它那一条。
- **harvest 的用户崩溃报告**：h2、h3。
- **两实例 Chrome 卡死**：current-issues h2 里的那段文字。
- **模式改动**：3 处。

### 1.2 wip 的块在 work-144hz 上能否直接应用

方法：`git diff 69ded26 rescue/image-20261206/wip -- FILE | patch -p1 --dry-run`，在 work-144hz `56d5204` 上执行。

| 文件 | 结果 |
|---|---|
| scripts/lib/env.sh、scripts/run/experiment.sh | 全部可应用 |
| docs/usage.md | h5（否）、h6（部分）失败；其余带偏移可应用（h8 fuzz 2） |
| scripts/run/chrome-demo.sh | h3、h7 失败，两个都是“否”；h4、h5、h6 可应用（h6 fuzz 1） |
| docs/current-issues.md | h1、h2 都失败 |
| tests/README.md、tools/README.md | 失败 |
| tools/disk/README.md | h1 可应用（fuzz 2），h2 失败 |
| tools/disk/hosted-settings.py | h1、h2 可应用（偏移 4），h3 失败 |
| tools/viewer/viewer.c | 判为已应用（reversed），work-144hz 已有 |
| ADR 0011、harvest.sh、run-files.sh、chrome-desktop.sh、gui-user.py、icon-caches.sh、launchd-disabled.py | 69ded26 之后 work-144hz 没改过，全部可应用 |

### 1.3 需要后续任务注意、或由控制者裁定的点

**N1：Task 2 的文件清单缺了三个文件。** `tools/disk/icon-caches.sh`、`tools/disk/hosted-settings.py`、`scripts/run/chrome-demo.sh` 不在清单里，但它们都有挂载调用方性质的 T22 块：icon-caches h1 的注释和 h2/h3/h4、hosted-settings h1/h2 的 EROFS、chrome-demo h6 的第二次 hosted-settings。

- work-144hz 的 `icon-caches.sh harvest` 仍然直接 `mount -t apfs -o ro,loop`，不带 `vol=`（`tools/disk/icon-caches.sh:60`）。对容器，这只会挂上卷 0，即 System 卷；而 `/Library` 是 firmlink，`Library/Caches/com.apple.iconservices.store` 在 Data 卷上。所以 harvest 会在 `tools/disk/icon-caches.sh:62` 报 "no … in the copy" 退出。wip 的 h2/h3 改为经 container-mount.sh 挂载，修的就是这一点。
- `install` 的检查（`tools/disk/icon-caches.sh:86`）是 `[ -d "$mnt/System/Library" ]`。在容器的 Data 卷根上它很可能能通过，理由同 N4（Task 3 已核实，见 4.4）。所以 wip 的 h4 是防御性的，不是修复。
- 图标缓存在 work-144hz 上默认关闭（`scripts/run/chrome-demo.sh:111`，`BERINGIA_ICON_CACHES` 默认 0），所以平时无害；开启后，harvest 在容器上是坏的。

是否并入 Task 2，由控制者决定。

**N2：harvest h2/h3（用户目录下的崩溃报告）。**

- `tests/e2e/chrome-desktop.sh:356` 和 `tests/e2e/chrome-desktop.sh:388` 只数 `$rd/macos-logs/DiagnosticReports`，这个目录由 harvest.sh 填。
- work-144hz 的 harvest 只拷 `/Library/Logs/DiagnosticReports`。按 wip h2 的注释，Finder 和 Safari 的报告写在 `~/Library/Logs/DiagnosticReports`（未核实）。
- 因此 Task 7 的 `no-crash-loops` 看不到用户级的崩溃。12-03 的 21/21 run 如果是用带 h2 的 harvest 跑的，两边就不是同口径比较。那个 run 的目录已不存在（`docs/runs-archived.txt:63`），无法核对它用的 harvest 和数到的报告，未核实。

h2/h3 在判据之外，但和 harvest h1 在同一个文件里。是否让 Task 2 一并带上，由控制者裁定。

**N3：容器上，新账户拿不到“经典滚动方向”。**

- 容器读写挂载时只挂 Data 卷（`tools/disk/container-mount.sh:57-61`）。挂载点下很可能有 `System/Library`（firmlink 目标，见 N4），但没有 `System/Library/User Template`：它不是 firmlink 目标，只在 System 卷上。
- 所有入口都在 gui-user.py 之前跑 hosted-settings.py，那时新 home 还不存在：
  - `scripts/run/chrome-demo.sh:78`、`scripts/run/chrome-demo.sh:112`
  - `gpu/dxg/scripts/remote-run.sh:129`、`gpu/dxg/scripts/remote-run.sh:133`
  - `gpu/dxg/scripts/ring-run.sh:45`、`gpu/dxg/scripts/ring-run.sh:47`
  - `gpu/dxg/scripts/ws-metal-trial.sh:68`、`gpu/dxg/scripts/ws-metal-trial.sh:97`
- wip 的做法是 chrome-demo h6：在 gui-user 之后再跑一次 hosted-settings。它只改了 chrome-demo。
- hosted-settings h2 的 EROFS 分支在这种挂载下走不到：模板目录不存在，`classic_scrolling` 直接跳过，所以是死代码。

可选的做法：

- build-container.sh 把这项偏好写进 System 卷的用户模板；
- 或者各入口统一在 gui-user 之后跑 hosted-settings。

由 Task 2 / Task 5 决定。

**N4：Data 卷的根带有 `System/Library`，所以 work-144hz 的检查能通过（已核实，见 4.4；下面是 Task 1 时的推断）。**

（第一版写的是“work-144hz 会拒绝 Data 卷的根，cloudd 不会被停用”，那个说法很可能是错的，按下面更正。）

- **Data 卷的根下有什么。**
  - build-container.sh 的 Data 一趟对每个 firmlink 都 `mkdir -p "$t/$target"`，再把源路径的内容拷过去（`tools/disk/build-container.sh:158-161`）。
  - firmlink 清单取自源镜像的 `/usr/share/firmlinks`（`tools/disk/build-container.sh:95`）。其中有 `/System/Library/Assets`、`/System/Library/AssetsV2`、`/System/Library/PreinstalledAssets`、`/System/Library/PreinstalledAssetsV2`、`/System/Library/CoreServices/CoreTypes.bundle/Contents/Library`，同一脚本按路径设标志的 `case` 就列了它们（`tools/disk/build-container.sh:137-140`）。
  - rescue 的 ADR 0011 在 Data 一条里列了 `System/Library/Caches`（`rescue/image-20261206/wip:docs/adr/0011-apfs-container-image.md:131-132`）。
  - 这些目标是相对 Data 卷根的路径，所以 Data 卷的根下很可能有 `System/Library`。
- **各处检查因此很可能通过。**
  - `tools/disk/build-container.sh:186` 以 Data 卷的根调用 `launchd-disabled.py com.apple.cloudd`。work-144hz 的检查是 `isdir(root/System/Library)`（`tools/disk/launchd-disabled.py:29`），很可能通过，cloudd 能被停用。wip 的 launchd-disabled h1 只是多接受一种根，是防御性的。
  - 同理，`tools/disk/hosted-settings.py:124` 调用的同一个检查，以及 icon-caches 的 install 检查（`tools/disk/icon-caches.sh:86`），在 Data 卷根上也很可能通过。
- **核实（Task 3）。** Task 1 不碰镜像，目标路径又来自源镜像的 firmlinks 文件，所以当时定为：要等 Task 3 Step 5 的构建日志里没有 `could not disable com.apple.cloudd`（`tools/disk/build-container.sh:187` 失败时打印的那一行），才算核实。结果如下：
  - 新容器的构建日志里，这一行出现 0 次，并且有 `disabled.plist: disabled ['com.apple.bluetoothd', 'com.apple.cloudd', 'com.apple.mdmclient.daemon.runatboot'], enabled []`（作业 `rootfix-t3-build-648080`）。
  - 新镜像的 Data 卷根下有 `System/Library`（作业 `rootfix-t3-inspect-669613`）。
  - 详见 4.4。
- **Task 3 与 Task 2 的顺序。** 按上面的推断，Task 3 不必等 Task 2 移入 launchd-disabled.py 的块。如果 Task 3 的日志里出现这条 warning，推断就不成立，要先做 Task 2 再重建。

**N5：Preboot 的 `ro,vol=2` 挂载失败，未核实。**

- current-issues h2 说，在它引用的两实例 run 中，harvest 和 e2e 日志拷贝停在 `mount -t apfs -o ro,vol=2`，报 "wrong fs type"。
- 那两个 run（rescue diff 里有 id）的目录在 `/mnt/c/Users/solar/xnu-work/runs` 下已经不存在，`docs/runs-archived.txt` 里也没有，无法核实。
- 如果属实，失败点是 `tools/disk/container-mount.sh:66`，即只读挂 Preboot。Task 2 Step 2 的只读挂载测试用的是镜像文件，不是 dm 快照。

建议 Task 2 或 Task 7 Step 4 也在快照设备上试一次只读挂载，并查看 `e2e/harvest.txt`。

**N6：补丁文件的邮件头容易让人认错版本。**

- 邮件头写的是 `From 58fdf52…`，和 D: 备份里那个旧的、有问题的提交同号。
- 内容却是修过的版本：补丁第 442 行为 `apfs_next_obj_id = 0x0FFFFFFF00000000ULL + APFS_MIN_USER_INO_NUM`。apfsprogs v0.2.1（上游提交 3721463）的 include/apfs/raw.h:330 里 `APFS_MIN_USER_INO_NUM` 为 16，所以起点是 0x0FFFFFFF00000010。
- 补丁的说明文字仍写“starts at 0x0FFFFFFF00000000”。

这里按原样移植（blob d5c99c8）。辨认版本时看 blob 或第 442 行，不要看 From 行。

**N7：模式改动不要带上。** 3 个文档的模式改动（100644→100755）没有移植。Task 8 改这些文档时不要带上。

**N8（给 Task 2）：container-mount.sh 出错时会漏掉 loop 设备。**

- 镜像文件的 loop 设备在 `tools/disk/container-mount.sh:43` 建立，只在 `lazy`（`tools/disk/container-mount.sh:45`）里分离；容器只读挂载的路径到末尾才调用它（`tools/disk/container-mount.sh:72`）。
- 脚本开了 `set -e`（`tools/disk/container-mount.sh:15`）。`tools/disk/container-mount.sh:62` 第一次挂载之后，`tools/disk/container-mount.sh:63-72` 里任何一步失败都会直接退出，不走 `lazy`。`tools/disk/container-mount.sh:64` 那个分支也只 umount 后 die。
- 结果是只读的 loop 设备留在系统里。

Task 2 应加一个清理 trap。

**N9（给 Task 3）：build-apfsprogs.sh 不需要覆盖 `APFSPROGS_GIT`，而且会重建旧的二进制。**

- `APFSPROGS_GIT` 只在 `$BERINGIA_APFSPROGS/.git` 不存在时用于克隆（`tools/disk/build-apfsprogs.sh:16-19`）。
- 固定的提交缺失时才 `fetch origin`（`tools/disk/build-apfsprogs.sh:20-21`）。
- 之后 checkout 固定提交，再 `reset --hard`、`clean -fdx`（`tools/disk/build-apfsprogs.sh:22-25`）。
- 2026-12-07 只读检查过 `/home/solar/beringia-work/deps/apfsprogs`：已有 `.git`，origin 是 github，提交 3721463 在库里。

所以 Task 3 Step 1 的 `APFSPROGS_GIT=…` 覆盖不起作用，也不需要，构建不用联网。12-03 的 `mkapfs`、`apfsck`（mtime 为 12 月 3 日 17:43）会被 `clean -fdx` 删掉并重新构建。

## 2. Task 1：移入的文件

从 wip 原样取出。blob 和模式都与 `git ls-tree rescue/image-20261206/wip` 一致：

| 模式 | blob | 文件 |
|---|---|---|
| 100644 | d5c99c8 | tools/disk/apfsprogs/0001-mkapfs-several-volumes-with-roles-and-a-volume-group.patch |
| 100755 | bb4708c | tools/disk/build-apfsprogs.sh |
| 100755 | e95392e | tools/disk/build-container.sh |
| 100755 | e3d4d80 | tools/disk/container-mount.sh |
| 100755 | 6b450f0 | tools/disk/apfs-volumes.py |
| 100755 | 0fea2a9 | tools/disk/apfs-inode-flags.py |
| 100755 | 2160e24 | tools/disk/apfs-xattr-flags.py |
| 100755 | 19ead71 | tests/disk/container.sh |

`scripts/lib/env.sh` 加了 wip 的三行（两个 wip 块都能在 work-144hz 上直接应用）：

```sh
: "${APFSPROGS_GIT:=https://github.com/eafer/apfsprogs.git}"           # mkapfs and apfsck, for the system image
: "${APFSPROGS_COMMIT:=3721463ba7f539e532907bc1d10ed5b9a97d0449}"      # v0.2.1, + tools/disk/apfsprogs/*.patch
: "${BERINGIA_APFSPROGS:=$BERINGIA_WORK/deps/apfsprogs}"           # tools/disk/build-apfsprogs.sh
```

离线检查都已通过，没有构建，也没有碰镜像：

- **语法**：4 个新 `.sh` 和 env.sh 过 `bash -n`；3 个 `.py` 过 `py_compile`。
- **shellcheck 0.9.0**：
  - `-S error`（CI 的级别）0 条，`scripts/ci/shellcheck.sh` 全树 rc=0。
  - 默认级别只有 info 和 style（SC1091、SC2012、SC2015、SC2181），没有 warning。
- **以非 root 运行**：脚本都拒绝执行，三个 `.py` 打印用法。
- **补丁**：用 `git apply --check` 检查，能应用到本机镜像 deps/apfsprogs-v0.2.1 的上游提交 3721463（在一份临时共享克隆里检查）。

## 3. Task 2：挂载镜像的地方都经 container-mount.sh

**范围**：计划 Task 2 的 6 个文件；控制者裁定 RF1 加上 icon-caches.sh、hosted-settings.py、chrome-demo.sh h6，RF2 加上 harvest h2/h3，RF3 要求根治新账户的滚动方向，N8 要求给 container-mount.sh 加清理 trap。

**作业**：都是 runq 的 bg 作业，经 `sudo -n` 以 root 执行，测试脚本在 `/home/solar/beringia-work/evidence/image-root-fix/`（t2-mount.sh、t2-n8.sh、t2-rf3.sh、t2-inspect.sh）。日志是 `/home/solar/beringia-work/runq/logs/` 下“作业号.log”，副本放在同一个 evidence 目录。作业号以开始时间开头，下文只写名字和末尾的 pid，免得证据检查把它当成 run id。

| 作业 | 开始（2026-12-07） | rc | 内容 |
|---|---|---|---|
| `rootfix-t2-id-558104` | 02:57:27 | 0 | 只验证 bg 作业里 `sudo -n` 可用（`uid=0`） |
| `rootfix-t2-mount-572086` | 03:07:16 | 0 | Step 2，见 3.4 |
| `rootfix-t2-n8-574394` | 03:07:35 | 0 | N8，见 3.3 |
| `rootfix-t2-rf3-584865` | 03:21:16 | 0 | RF3 和 RF5，见 3.2、3.5 |
| `rootfix-t2-fix1-615802` | 03:36:18 | 0 | 修复第 1 轮：experiment.sh 的清理 trap，见 3.1 |

**冲突**：这些文件里，69ded26 之后 work-144hz 只改过 `scripts/run/experiment.sh`（GATE 预检、`BERINGIA_RUNS_DIR`、console 偏移）和 `tools/disk/hosted-settings.py`（siriactionsd、`BERINGIA_DISABLE_ICONSERVICES`、模式 100644），都不在 wip 块的范围内，所以没有文本冲突。下表的“处理”一栏是合并时的取舍，按“work-144hz 现有行为 + 经 container-mount 挂载”的原则做出。

### 3.1 各块的去向

| 文件 | 块 | 处理 |
|---|---|---|
| scripts/run/experiment.sh | h1 | 移入。改了一处：读写检查用 work-144hz 原来的 `" $m apfs rw"`，没有用 wip 的 `" $m(/System/Volumes/Data)? apfs rw"`。原因是 `-o readwrite` 把 Data 卷挂在挂载点本身（`tools/disk/container-mount.sh:72-77`），wip 多出的那个分支永远匹配不到。原 trap 里的全局 `sync` 按 wip 去掉了，umount 会写回本卷。文件头 `--image-patch` 的说明补了容器的情况和 `BERINGIA_SYSTEM_ROOT`。修复第 1 轮：清理 trap 移到第一次挂载之前，只卸载确实是挂载点的目录（`container-mount.sh -u` 对非挂载点会打印 “not mounted” 并返回 1）。这样挂载失败时不再留下两个 mktemp 目录：作业 `rootfix-t2-fix1-615802` 里 HEAD 的版本留下 2 个，新版本 0 个 |
| tests/e2e/chrome-desktop.sh | h1 | 原样移入 |
| tools/debug/harvest.sh | h1 | 原样移入，文件头补了一句 |
| 同上 | h2、h3（RF2） | 原样移入：用户目录下的 `.ips` 也拷出；`--clear` 时一并删除 |
| tools/debug/run-files.sh | h1 | 原样移入，文件头补了一句 |
| tools/disk/gui-user.py | h1 | 原样移入（`tools/disk/gui-user.py:22-24`）。另有 RF3 的改动，见 3.2 |
| tools/disk/launchd-disabled.py | h1 | 原样移入，文件头补了一句 |
| tools/disk/icon-caches.sh | h1 中 container-mount 那段 | 周围的状态说明留在 rescue，所以改写成独立的一段（`tools/disk/icon-caches.sh:27-29`） |
| 同上 | h2 中 container-mount 部分 | 移入：`cm=$4`，挂载和 trap 经 container-mount。`realpath` 留在 rescue |
| 同上 | h3 中传路径部分 | 移入 `"$here/container-mount.sh"` 这个参数。LaunchServices 库留在 rescue |
| 同上 | h4 | 检查原样移入。注释改为“where /private is”：wip 写的是“its root has Library and private, not System”，但作业 `rootfix-t2-mount-572086` 显示 12-03 容器的 Data 卷根下有 `System/Library` |
| tools/disk/hosted-settings.py | h1 的 `import errno`、h2 的 EROFS 部分 | 不移入，被 RF3 取代。按 3.2 的做法，hosted-settings 不再写用户模板，EROFS 分支保护的那一步已经删掉。而且在读写挂载 Data 卷时这个分支本来就走不到：挂载点下没有 `System/Library/User Template`（同一作业） |
| scripts/run/chrome-demo.sh | h6 的“容器时在 gui-user 之后再跑一次 hosted-settings” | 不移入，被 RF3 取代：这是只加在一个入口的修补。chrome-demo.sh 本任务没有改动 |

另外三处改动不来自 wip：

- **`tools/disk/container-mount.sh`**：N8 的清理 trap，见 3.3。
- **`tools/disk/hosted-settings.py:64-66`**：根目录检查与 `launchd-disabled.py` 一致，也接受有 `private/var/db` 的根（容器的 Data 卷）。hosted-settings 会以同一个根调用 `launchd-disabled.update()`，两处检查不该不一样。12-03 容器的 Data 卷根下有 `System/Library`，所以这一项和 wip 的 launchd-disabled h1、icon-caches h4 一样是防御性的。
- **措辞随 RF3 移动**：`tools/disk/README.md` 的 gui-user、hosted-settings 两行，`tools/input/inject.py:27`，`tests/e2e/chrome-desktop.sh:234`。

### 3.2 RF3：经典滚动方向改由 gui-user.py 随账户写入

**根源。**

- work-144hz 上，`hosted-settings.py` 的 `classic_scrolling` 把 `com.apple.swipescrolldirection = false` 写进 `<挂载点>/System/Library/User Template/*/Library/Preferences/.GlobalPreferences.plist`，以及已有的 home。gui-user.py 建 home 时复制模板（`tools/disk/gui-user.py:75-79`）。
- 容器读写挂载时只挂 Data 卷（`tools/disk/container-mount.sh:72-77`），模板在 System 卷上，经 `BERINGIA_SYSTEM_ROOT` 只读提供（`scripts/run/experiment.sh:88`）。所以 hosted-settings 在挂载点下找不到模板。
- 各入口都先跑 hosted-settings，再跑 gui-user，那时账户还不存在：
  - `scripts/run/chrome-demo.sh:78` 和 `:112`
  - `gpu/dxg/scripts/remote-run.sh:129`、`:133`
  - `gpu/dxg/scripts/ring-run.sh:45`、`:47`
  - `gpu/dxg/scripts/ws-metal-trial.sh:68`、`:97`
  - `tests/gpu/joint.sh:207`
  - P1 入口 `scripts/run/p1/run-p1.sh:112-113`（work-144hz `c0a9d10` 起在 git 里；之前是 `/home/solar/beringia-work/p1/run-p1.sh:101-102`）

**考虑过的做法。**

1. **构建时写进 System 卷的模板。** 没有采用：
   - 这项偏好是 Beringia 为托管机器定的，不是操作系统本身的东西；System 卷在 macOS 上是密封的。
   - 单卷镜像仍要每次 run 去写模板。
   - build-container.sh 是 Task 1/3 的文件。
2. **调整顺序。** 没有采用：顺序写在上面 7 个入口里，没有一处共用的代码同时调用这两个工具（experiment.sh 只执行一条不透明的 patch 命令串）。改顺序就得逐个改入口，这正是 RF3 不允许的。
3. **由 gui-user.py 写进新账户自己的偏好。** 采用：
   - gui-user.py 在复制完模板之后，本来就读写同一个文件，即 home 的 `.GlobalPreferences.plist`（`WebKit2GPUProcessForDOMRendering`）。现在在同一处多写一个键（`tools/disk/gui-user.py:112-121`）。
   - 这样做与镜像结构无关，与 hosted-settings 和 gui-user 的先后也无关。home 已经存在时同样生效（`tools/disk/gui-user.py:75` 只在没有 home 时复制模板，`:117-121` 总会执行）。
   - English.lproj 自带 `.GlobalPreferences.plist`、会盖掉 Non_localized 的问题（hosted-settings 原注释，run 20261201-103204）在这里不存在，因为写在两次复制之后。

**删掉的旧做法。** `classic_scrolling` 整个函数及其文档串一条从 hosted-settings.py 里删掉了，输出文字里的“classic scroll direction”也去掉了。依据如下：

- 两个 golden 的 `/Users` 下只有 `.localized` 和 `Shared`，没有已有的 home；模板里也都没有这个键（作业 `rootfix-t2-mount-572086`）。所以这个函数唯一起作用的对象就是 gui-user 的账户。
- 在容器上它什么也不做，却仍然打印“classic scroll direction”（下面 red 一例的输出）。

**离线测试**：作业 `rootfix-t2-rf3-584865`。

- 方法：从树里的 `scripts/run/experiment.sh` 原样截取 image-patch 那一段。在 dm 快照上执行，快照的做法与 `scripts/run/disk-copy.sh` 相同（P，32 扇区 chunk）。patch 按入口的顺序：先 hosted-settings.py，再 gui-user.py，最后用一个检查脚本读新账户的 plist。

| 例子 | 工具 | 新 home 的 `.GlobalPreferences.plist` | 其他 |
|---|---|---|---|
| red-container | wip 的 gui-user.py、launchd-disabled.py，work-144hz 的 hosted-settings.py（即没有 RF3 的移植） | `swipescrolldirection: None`，`WebKit2GPUProcessForDOMRendering: True` | 复现了回归。hosted-settings 仍打印“classic scroll direction” |
| green-container | 本任务的树 | `swipescrolldirection: False`，`WebKit2GPUProcessForDOMRendering: True`，501:20，0600 | `BERINGIA_SYSTEM_ROOT` 已设置；读写的 apfs 挂载只有 1 个，`vol=1`；golden 的模板没有变 |
| green-single | 本任务的树，`system.cryptex.img` 的快照 | `swipescrolldirection: False`，`WebKit2GPUProcessForDOMRendering: True`，501:20，0600 | `BERINGIA_SYSTEM_ROOT` 未设置（单卷有 `usr/share/firmlinks`）；读写挂载 1 个 |

三例的 sysctl.conf、disabled.501.plist（ContextStoreAgent、tipsd、siriactionsd）、`.AppleSetupDone`、kcpassword 都已写入 Data 卷。

### 3.3 N8：container-mount.sh 的清理 trap

**改动。**

- `tools/disk/container-mount.sh:51-59` 加了 `undo`，作为 EXIT trap。
- 以非 0 退出时（`set -e` 或 `die`），它先 `umount -R` 本次挂上的东西（`mounted` 在第一次挂载成功后置位，`:62`、`:74`、`:79`），再 `lazy` 分离 loop 设备。
- 超时（`t` 设置 `wedged`，`:19-25`）时什么也不碰，原有的规矩是超时之后不再做任何 APFS 操作。
- Task 1 版本里两处“挂载失败就 `lazy; exit 1`”（原 `:47`、`:58`）和一处“先 umount 再 die”（原 `:64`），现在都交给 trap 处理。

**测试**：作业 `rootfix-t2-n8-574394`。

- 方法：只读挂载 12-03 的容器。PATH 前面放一个假的 `mount`，选项里含 `FAIL_ON` 的那次挂载让它失败，其余照常转给真的 mount。container-mount 的每次挂载都经 `timeout`，`timeout` 会按 PATH 查找 mount，所以能拦到。
- 每例前后比较 `losetup -j <镜像>` 的结果。

| 例子 | 结果 |
|---|---|
| red，在 `vol=1` 处失败（HEAD 即 Task 1 的版本） | rc=32；命名空间里留下 1 个挂载；**漏掉 `/dev/loop2`** |
| red，在 `vol=2` 处失败 | rc=32；留下 2 个挂载；**漏掉 `/dev/loop2`** |
| green，在 `vol=1` 处失败 | rc=32；挂载 0 个；没有遗留的 loop 设备 |
| green，在 `vol=2` 处失败 | rc=32；挂载 0 个；没有遗留的 loop 设备 |
| green，不注入失败 | rc=0，21 个挂载（3 个卷加 18 个 firmlink bind）；`-u` 的 rc=0；没有遗留的 loop 设备 |

red 两例漏掉的 loop 设备由测试脚本自行分离。作业前后 `losetup -a` 都只有 loop0、loop1，即基线 run 的两个设备。

### 3.4 Step 2：两种镜像的只读挂载

作业 `rootfix-t2-mount-572086`，用的是本任务的 container-mount.sh。

- **单卷 `system.cryptex.img`**：rc=0，`/proc/mounts` 里是 `ro,relatime`，`System/Library` 存在；`-u` 之后挂载点下 0 个挂载。
- **12-03 的 `system.container.img`**（chattr +i）：
  - rc=0，`System/Library` 存在。
  - `System/Volumes/Data` 是挂载点，选项为 `ro,relatime,vol=1`。
  - `System/Volumes/Preboot` 为 `vol=2`，里面有 `Cryptexes/App/System/Applications/Safari.app`。
  - 共 20 个挂载在挂载点之下；`-u` 之后 0 个。
- 作业前后 loop 设备没有变化。

同一作业顺带记下的事实（只针对 12-03 的容器；Task 3 新建的镜像要另行核对）：

- **N4 已核实。** Data 卷根下有 `System/Library`，内含 Assets、AssetsV2、Caches、CoreServices、PreinstalledAssets、PreinstalledAssetsV2、Speech。所以 work-144hz 原来对 `System/Library` 的检查在 Data 卷根上也能通过。12-03 容器的 `disabled.plist` 里 `com.apple.cloudd: True`。
- **N3 已核实。** Data 卷根下没有 `System/Library/User Template`，也没有 `usr/share/firmlinks`。后者正是 experiment.sh 判断“这是 Data 卷，要另挂 golden”的依据（`scripts/run/experiment.sh:88`）；单卷镜像有这个文件。
- **bring-up overrides 已在两个镜像里。** `BTAudioHALPlugin.driver` 已移到 `HAL.beringia-disabled`，`com.apple.bluetoothd: True`。容器是从单卷镜像构建的，所以继承了这两项（见 3.6）。

### 3.5 RF5：dm 快照上的只读 Preboot 挂载

作业 `rootfix-t2-rf3-584865` 的第一例：

- 对 12-03 容器的一个 dm 快照（`/dev/mapper/rootfix-t2-c1`，做法同 disk-copy.sh）执行 `container-mount.sh -o ro`。
- 结果 rc=0，`System/Volumes/Preboot` 以 `ro,relatime,vol=2` 挂上，内容为 `Cryptexes` 和 `com.apple.security.cryptexd`；卸载后 0 个挂载。

所以单个快照上没有复现 N5 说的“wrong fs type”。两实例的情形（两个快照共用 golden 的只读 loop）没有测，仍归 Task 7 Step 4。

### 3.6 还直接挂载镜像的地方

`git grep -n -E 'mount -t apfs|,loop'` 的结果，本任务都没有改动：

- **`90ead74:tools/disk/overrides.sh:39`**（Task 5 删除了这个文件）：以 `readwrite,loop` 不带 `vol=` 挂载 IMAGE（默认 `$BERINGIA_DISK`，再默认 `$BERINGIA_GOLDEN`）。
  - 对容器，这会以读写方式挂上 System 卷：`disabled.plist` 会写到 System 卷上被 firmlink 遮住的 `/private` 目录里，HAL 插件也是在 System 卷上移动。
  - container-mount 的读写模式只挂 Data 卷，没法代替它。
  - 按 3.4，容器已经从源镜像继承了这两项 override。
  - 交给控制者裁定：让它拒绝容器（指向 build-container.sh），或者改由构建负责。
- **`90ead74:tools/disk/app-cryptex.sh:27`**：挂的是 App cryptex 镜像，不是系统镜像。Task 5 删除。
- **`tools/disk/build-container.sh`、`tests/disk/container.sh`**：构建和测试容器本身，按卷单独挂载是有意的。

### 3.7 dmesg

| 作业 | `dmesg \| grep -cE 'BUG\|Oops'` 之前 | 之后 |
|---|---|---|
| `rootfix-t2-id-558104`（只验证 runq 里能用 sudo） | 0 | — |
| `rootfix-t2-mount-572086` | 0 | 0 |
| `rootfix-t2-n8-574394` | 0 | 0 |
| `rootfix-t2-rf3-584865` | 0 | 0 |
| `rootfix-t2-fix1-615802` | 0 | 0 |

rf3 作业的 dmesg 里有 `APFS (dm-1:0): can't clone a file with no dstream` 12 行和 `clones can only replace freshly created files` 1 行。

- 它们出现在 `dm-1:0`，即单卷快照的读写挂载上，不是 BUG 或 Oops。
- 那时模板和新 home 在同一个文件系统里，gui-user.py 的 `cp -a`（`tools/disk/gui-user.py:79`）很可能先尝试 clone，失败后退回普通复制。这一点未核实。
- 容器那两例的模板在另一个设备上，没有这类行。
- 新 home 的内容正常（见 3.2 的表）。

## 4. Task 3：构建并检查新的 golden 容器

**作业**：

- Step 1 不经队列，以 solar 在 `/home/solar/wt/gpu-main` 直接执行。
- 其余都是 runq 的 bg 作业。bg 作业以提交者的身份运行（作业文件里 `user=solar`），所以脚本开头经 `sudo -n` 转为 root，与 Task 2 相同。
- 脚本（t3-step2-test.sh 至 t3-step6-rw.sh）、Step 1 的日志 t3-step1-apfsprogs.log，以及各作业日志的副本，都在 `/home/solar/beringia-work/evidence/image-root-fix/`。作业日志按作业号命名。
- 与第 3 节一样，下文只写作业名和末尾的 pid。

| 作业 | 运行（2026-12-07） | 树 | rc | 内容 |
|---|---|---|---|---|
| Step 1（不经队列） | 03:41:48 起 | `ea96cbe` | 0 | 构建 apfsprogs，见 4.1 |
| `rootfix-t3-test-641412` | 03:43:21–03:43:23 | `ea96cbe` | 0 | Step 2，见 4.2 |
| `rootfix-t3-refuse-643657` | 03:43:37–03:43:39 | `6306f5a` | 2 | Step 3，见 4.3。rc 来自脚本最后那条 `ls`，它确认没有 `.tmp` 文件；`build-container.sh` 本身是 rc=1 |
| `rootfix-t3-rename-645950` | 03:44:04–03:44:06 | 不用树里的工具 | 0 | Step 4，见 4.3。只有 `chattr`、`mv` |
| `rootfix-t3-build-648080` | 03:44:19–03:51:28 | `6306f5a` | 0 | Step 5 构建，`build-container.sh` 本身用时 428 s，见 4.4 |
| `rootfix-t3-inspect-669613` | 03:51:40–03:52:10 | `6306f5a` | 0 | Step 5 的检查：sha256、卷、N3、N4、RF7，见 4.4 |
| `rootfix-t3-rw-673222` | 03:52:23–03:54:47 | `6306f5a` | 0 | Step 6，见 4.5 |

- **时间。** 作业的起止取自 runq 作业文件里的 `started=` 和 `ended=`。Step 1 的时间取自它日志的第一行。第一版这一栏写的是提交时间，也就是作业号里的时间，修复第 1 轮已改正。
- **树。** 各作业运行的树，是日志第二行记下的 gpu-main HEAD；Step 1 的记在它日志的第一行。
  - 期间 work-144hz 由别的 agent 前进了两个提交：`4093219`、`6306f5a`。
  - 这两个提交只改了 host/、loader/、docs/debugging.md、tests/host/。
  - 所以 `tools/disk/` 和 `scripts/lib/` 在这两棵树上相同。

### 4.1 Step 1：apfsprogs

- **命令。** 执行的是 `tools/disk/build-apfsprogs.sh`，没有覆盖 `APFSPROGS_GIT`（N9）。输出两行：`applied 0001-mkapfs-several-volumes-with-roles-and-a-volume-group.patch`，`mkapfs and apfsck in /home/solar/beringia-work/deps/apfsprogs (3721463 + 1 patch(es))`。
- **源码。** 打过补丁的源码前后一致：
  - 构建前后，`git diff` 的 sha256 都是 409dbbbff314c2b801d173a4e1aef5fc65285944ba7762ccba15ba6611bc976f；
  - diffstat 都是 6 个文件，+200/−74。
  - 所以 12-03 那次构建用的，就是现在这份补丁打出的源码。
- **二进制。** `mkapfs` 和 `apfsck` 重新构建了，mtime 为 12-07 03:41。sha256 与 12-03 的旧二进制逐字节相同：
  - mkapfs 34ba3cc9dce5dfa2eb9c2a5c89d3894b9f5512d62cdacb7533fc1b6f9b546817
  - apfsck 2a8bceb10c9e095de9790269605a248cd65782ff1932b0d3be4bbcbcdc470668
- **验收。** `mkapfs -h 2>&1 | grep -c -- '-V'` 为 2，预期 ≥ 1。

### 4.2 Step 2：`tests/disk/container.sh`

作业 `rootfix-t3-test-641412`：

- 17 项 PASS，最后一行 `failed 0`。
- layout 一行是 `System and Data in group cf40fa95-50a9-422d-b2c7-1229f50d639f; Preboot, VM; system inodes from 0x0FFFFFFF00000010`。
- `write-vol0` 的 inode 是 1152921500311879697，即 0x0FFFFFFF00000011；其余三个卷是 17。
- 作业开始时，没有加载 macOS 模块。

### 4.3 Step 3、Step 4：拒绝覆盖，旧镜像改名

**Step 3**（作业 `rootfix-t3-refuse-643657`）：

- 输出 `error: /home/solar/beringia-work/assets/25A353/system.container.img exists (remove it first: chattr -i, rm)`，`build-container.sh rc=1`。
- 这个检查在 `tools/disk/build-container.sh:44`，在任何写入之前。
- 12-03 镜像的 inode（2863815）、大小和 mtime（2026-12-03 18:00:46）前后不变。
- 没有留下 `system.container.img.tmp`。

**Step 4**（作业 `rootfix-t3-rename-645950`）：

- 改名前检查过：`losetup -j` 显示没有 loop 设备挂着这个文件，目标名也还不存在。
- 依次执行 `chattr -i`、`mv -n`、`chattr +i`，rc=0。
- `system.container-20261203.img` 的 inode 仍是 2863815，mtime 不变，lsattr 为 `----i---------e-------`。

### 4.4 Step 5：新镜像

**构建**（作业 `rootfix-t3-build-648080`）：

- 命令：`tools/disk/build-container.sh $BERINGIA_ASSETS/system.cryptex.img $BERINGIA_ASSETS/system.container.img`。`BERINGIA_APP_CRYPTEX` 取自 local.env：`.../installer/ota-25A353-full/app-patch/reference/090-87766-656.dmg`。
- 各阶段的起点：System 03:44:20，Data 03:48:18，Preboot 03:49:17；末行是 `==> built /home/solar/beringia-work/assets/25A353/system.container.img`。
- **macOS 模块和缓存清理。**（第一版写“构建期间没有加载 macOS 模块”，这不对，修复第 1 轮改正如下。）
  - **作业开始时。** 03:44:19，没有加载 macOS 模块。
  - **缓存清理。** `drop_cache_if_idle`（`tools/disk/build-container.sh:112-123`）打印了 7 行 `drop caches: done`，都在 03:44:20 到 03:48:18 之间；`skipped` 0 行。
  - **构建期间的模块加载。** 构建作业运行于 03:44:19–03:51:28。其间，wedge 计划的 selftest run 作业（slot whole）先后执行，加载 beringia_host。时间取自各作业文件，加载记录取自各作业日志里的 `beringia_host 1 loading` 和 `insmod rc=`：

    | 作业 | 运行 | insmod |
    |---|---|---|
    | `wedge-w5-bootidt-655616` | 03:50:22–03:50:39 | rc=0 |
    | `wedge-w5-control-655572` | 03:50:45–03:50:57 | rc=0 |
    | `wedge-w5-green-655550` | 03:51:01–03:51:18 | rc=0 |
    | `wedge-w5-nonmis-655638` | 03:51:23–03:51:25 | rc=1，“Invalid parameters”，模块开始加载但没有留下 |
    | `wedge-w5-restart-655594` | 03:51:29–03:51:48 | rc=0；在构建结束之后，与检查作业（03:51:40–03:52:10）重叠 |

  - **镜像为什么不受影响。**
    - 模块最早在 03:50:22 加载，晚于拷贝结束（`== done copying: 03:49:17`，`tools/disk/build-container.sh:198`）。清缓存的后台循环在拷贝结束时已由 unshare 那段的 EXIT trap 停掉（`tools/disk/build-container.sh:81`）。所以有模块加载时，这个检查已经不再运行，`skipped` 是 0 并不说明模块没有加载过。
    - 清缓存防的是：经 linux-apfs-rw 拷贝时内存分配失败，挂载变成只读（`tools/disk/build-container.sh:105-109`）。03:49:17 之后再没有经 linux-apfs-rw 的写入。
    - 之后的标志修正，由 `tools/disk/apfs-inode-flags.py:116` 和 `tools/disk/apfs-xattr-flags.py:37` 以 `r+b` 直接写镜像文件（`tools/disk/build-container.sh:200-215`）。apfsck 和 apfs-volumes.py 只读。
    - 镜像的最后一次写入在 03:50:05（文件 mtime），早于模块第一次加载。
    - 结果经过检查：apfsck 没有发现问题，每个卷的 files、dirs、next_obj_id 都与 12-03 的容器相同（见下）。
    - 检查作业只读挂载，不清缓存。它与 restart 作业重叠，不影响读到的内容。
- `framework-links: 25 framework(s), 60 link(s)`；firmlinks 18 条，`com.apple.fs.firmlink flags 0x4 set on 18 of 18 records`。
- apfsck 没有报告问题：`tools/disk/build-container.sh:218` 只在有发现时打印 warning，日志里没有这一行。

**镜像。**

| 项 | 值 |
|---|---|
| 路径 | `/home/solar/beringia-work/assets/25A353/system.container.img`，lsattr `----i---------e-------` |
| 大小 | 42949672960 字节（40 GiB，稀疏），实际占用 32G |
| mtime | 2026-12-07 03:50:05 |
| sha256 | `cf8657a992dad96ecb54959a66e1e2cf8d122553ffdb53982194648c1dffe1b2` |
| sha256 文件 | `/home/solar/beringia-work/evidence/image-root-fix/system.container.img.sha256`。内容是检查作业日志里 `sha256:` 那一行的原样（没有重新计算），格式与 `sha256sum` 的输出相同，可以直接用 `sha256sum -c` 核对 |

`tools/disk/apfs-volumes.py` 的输出（作业 `rootfix-t3-inspect-669613`；构建日志里的一样）：

```
container: xid 301, block size 4096, 4 volume(s)
  0 'BeringiaSystem'         role system   group e8211baf-75bf-4f0a-967e-fc5fc65ee268 next_obj_id 0xfffffff00074669 files 294180 dirs 166924
  1 'BeringiaSystem - Data'  role data     group e8211baf-75bf-4f0a-967e-fc5fc65ee268 next_obj_id 0x5464 files 14548 dirs 6516
  2 'Preboot'                role preboot  no group next_obj_id 0xc98 files 2635 dirs 573
  3 'VM'                     role vm       no group next_obj_id 0x10 files 0 dirs 0
```

- 4 个卷；System 和 Data 在同一卷组。
- 与 12-03 的容器（作业 `rootfix-t2-mount-572086` 里的同一输出）相比：每个卷的 files、dirs、next_obj_id 都相同；不同的只有卷组 UUID，以及 xid（301 对 304）。12-03 那份多出的 3 个事务从哪来，未核实。

**只读挂载**（作业 `rootfix-t3-inspect-669613`，经 `tools/disk/container-mount.sh -o ro`）：

- rc=0。卷 0 挂在挂载点，`System/Volumes/Data` 为 `ro,relatime,vol=1`，`System/Volumes/Preboot` 为 `ro,relatime,vol=2`。
- 挂载点下共 20 个挂载，没有一个是 rw。
- `-u` 之后剩 0 个挂载，作业前后 loop 设备不变。

**N4：核实。**

- 构建日志里，Data 一趟打印的是 `disabled.plist: disabled ['com.apple.bluetoothd', 'com.apple.cloudd', 'com.apple.mdmclient.daemon.runatboot'], enabled []`。
- `could not disable com.apple.cloudd`（`tools/disk/build-container.sh:186-187`）出现 0 次。
- 构建用的是 Task 2 之后的 `tools/disk/launchd-disabled.py:31-33`，它也接受有 `private/var/db` 的根。work-144hz 原先只查 `System/Library`，这个检查同样能通过，因为新镜像的 Data 卷根下有 `System/Library`（见下面 N3 一段）。
- 只读挂载里，Data 卷的 `private/var/db/com.apple.xpc.launchd/disabled.plist` 为 root:root 0644，内容是 `{'com.apple.bluetoothd': True, 'com.apple.cloudd': True, 'com.apple.mdmclient.daemon.runatboot': True}`。经 `/private` 这个 firmlink 读到的也是这份。

**N3：在新镜像上复核，结果与 12-03 的容器（3.4）相同。**

- Data 卷根下有：AppleInternal、Applications、Library、System、Users、Volumes、cores、opt、private、usr。
- Data 卷根下的 `System/Library` 里是 firmlink 的目标：Assets、AssetsV2、Caches、CoreServices、PreinstalledAssets、PreinstalledAssetsV2、Speech。
- Data 卷根下没有 `System/Library/User Template`，也没有 `usr/share/firmlinks`。
- 用户模板在 System 卷上，有 42 项；System 卷的 `usr/share/firmlinks` 有 18 条。
- `/Users` 下只有 `.localized` 和 `Shared`。

**RF7：`90ead74:tools/disk/overrides.sh`（Task 5 删除）的两项 bring-up 改动都在新镜像里。**

| 项 | 有没有 | 证据（作业 `rootfix-t3-inspect-669613`） |
|---|---|---|
| bluetoothd 在 `/private/var/db/com.apple.xpc.launchd/disabled.plist` 中为停用 | 有 | `com.apple.bluetoothd: True` |
| `BTAudioHALPlugin.driver` 从 `System/Library/Audio/Plug-Ins/HAL` 移到 `HAL.beringia-disabled` | 有 | `HAL.beringia-disabled` 里有 `BTAudioHALPlugin.driver`；`HAL` 里没有它，有其余 11 个插件 |

- 这两项来自源镜像：`system.cryptex.img` 本来就有这两项（作业 `rootfix-t2-mount-572086`），rsync 把它们带进了容器。
- build-container.sh 自己不做这两项：`git grep -i -E 'bluetooth|BTAudio'` 在 `tools/disk/build-container.sh` 里没有结果。
- 换一个没有手工执行过 overrides.sh 的源镜像来构建，结果就会缺这两项。是否改由构建来做，由 Task 5 决定。

**Safari 和 cryptex。**

- Preboot 卷里有 `Cryptexes` 和 `com.apple.security.cryptexd`，App cryptex 里有 `Safari.app`。
- System 卷上有 `/System/Applications/Safari.app`，`/Applications/Safari.app` 指向 `../System/Applications/Safari.app`。

**备注。** `tools/disk/build-container.sh:30-31` 说 SOURCE_IMAGE 也是 chattr +i。但本节所有作业里，`system.cryptex.img` 的 lsattr 都是 `--------------e-------`，没有 i。

### 4.5 Step 6：读写挂载只挂 Data 卷

作业 `rootfix-t3-rw-673222`：

- **拷贝。** 用 `cp --sparse=always` 把新镜像拷到 `/var/tmp` 下的一个临时目录，用时 126 s。拷贝实际占用 30G，没有 i 属性。
- **挂载。** 在私有挂载命名空间里执行 `tools/disk/container-mount.sh -o readwrite`，rc=0。
- **/proc/self/mounts。** 里面只有一行 apfs：`/dev/loop3 <挂载点> apfs rw,relatime,vol=1 0 0`。读写的 apfs 挂载 1 个，是 `vol=1`，符合 `tools/disk/container-mount.sh:72-77`。
- **内容。** 挂载点下是 Data 卷的根，与 4.4 列出的相同。
- **清理。** `-u` 的 rc=0，之后剩 0 个挂载；loop 设备不变；拷贝和临时目录已删除。

### 4.6 dmesg

| 作业 | `dmesg \| grep -cE 'BUG\|Oops'` 之前 | 之后 |
|---|---|---|
| `rootfix-t3-test-641412` | 0 | 0 |
| `rootfix-t3-build-648080` | 0 | 0 |
| `rootfix-t3-inspect-669613` | 0 | 0 |
| `rootfix-t3-rw-673222` | 0 | 0 |

构建作业结束时，dmesg 里没有 apfs 的行（作业末尾 `dmesg | grep -i apfs | tail -30` 的输出为空）。

## 5. Task 4：golden 只在一处定义，所有入口都读它

**范围**：只改代码和几处直接描述 golden 来源的文档，不启动 macOS，不动启动参数、`beringia_hide_preboot` 和每次 run 的 image patch（那些归 Task 5）。本任务与 Task 5 在同一个临时分支上，两者一起合入（RF11）。

### 5.1 定义

- `scripts/lib/env.sh:48-52` 定义默认值 `: "${BERINGIA_GOLDEN=$BERINGIA_ASSETS/system.container.img}"`，即 Task 3 构建的容器（4.4）。`scripts/lib/env.sh:57` 把它加进 export。
- **local.env 仍可覆盖。** env.sh 先读 local.env（`scripts/lib/env.sh:10`），再给默认值。
- **用 `=` 而不是 `:=`。**
  - 未设置时取默认值；设为空（`BERINGIA_GOLDEN=`）表示不要 golden。
  - 这样 `scripts/run/boot.sh:117` 原有的“没有 `BERINGIA_DISK` 也没有 golden 就不拷盘”的启动方式还能用。
  - `scripts/run/experiment.sh:48` 和 `scripts/run/disk-copy.sh:39` 对空值照旧拒绝，只是提示改为指向 env.sh。
- **export 的理由。** 入口在日志里打印的值，就是它启动的 experiment.sh、boot.sh 实际用的值。测试检查了子进程看到的是同一个值。

### 5.2 各入口：之前 → 之后

“之前”的行号是 `de7d8d9` 上的，“之后”的行号是本任务提交上的。

| 入口 | 之前 | 之后 |
|---|---|---|
| `scripts/run/chrome-demo.sh` | `:67` `BERINGIA_GOLDEN=${BERINGIA_CHROME_GOLDEN:-$BERINGIA_ASSETS/system.cryptex.img}`；`:18` 文件头说明这个变量；`:137` 日志只打印文件名 | 删掉这一行。`:18` 改为说明 golden 由 env.sh 选定。`:136` 打印完整路径。`:43` 的注释不再列 `BERINGIA_GOLDEN`，因为本入口不再 export 它 |
| `gpu/dxg/scripts/remote-run.sh` | `:63` `${BERINGIA_REMOTE_GOLDEN:-…/system.cryptex.img}`；`:8`、`:21` 文件头 | 删掉这一行。`:8` 改为“the golden image”，`:21` 删掉这个变量。`:137` 打印完整路径 |
| `gpu/dxg/scripts/ring-run.sh` | `:36` 同上；`:9` 文件头 | `:36` 改为 `log "golden: $BERINGIA_GOLDEN"`；`:9` 改为“the golden image” |
| `gpu/dxg/scripts/ws-metal-trial.sh` | `:58` 同上 | `:58` 改为 `log "golden: $BERINGIA_GOLDEN"` |
| `scripts/run/p1/run-p1.sh` | `:63` 写死 `$BERINGIA_ASSETS/system.cryptex.img`；`:60-62` 关于 `system.golden.img` 的注释 | 删掉这四行，保留 `say "golden: $BERINGIA_GOLDEN"`（现 `:62`） |
| `tests/gpu/joint.sh`（brief 没列，守卫命中） | `:199` `${BERINGIA_JOINT_GOLDEN:-…/system.cryptex.img}`，用于 part b；part a 经 ring-run.sh | `:199` 改为 `log "part b boots a copy of $BERINGIA_GOLDEN"`，两部分用同一个 golden |
| `tests/gates/preflight.py`（brief 没列，守卫命中） | `:42` p1-gpu 门禁要求 golden 名为 `system.cryptex.img`；`:10` 文档串 | `:44` 改为 `system.container.img`。不改的话，P1 入口在容器上会被自己的门禁拒绝。文档串写明：local.env 指向别的镜像时，门禁不通过 |

**文档和注释，跟着改。** 这几处只描述 golden 从哪里来：

- `scripts/run/boot.sh:24-25`、`scripts/run/disk-copy.sh:9`，以及 `docs/debugging.md` 里 `BERINGIA_GOLDEN` 那一行和 `chattr` 那一行；
- `docs/development/testing.md` 的 p1-gpu 一行；
- `docs/usage.md` 里 chrome-demo 的那一条。

usage.md 的镜像一节、ADR 0011、`docs/baseline.md` 仍写着 `system.cryptex.img`，归 Task 8。

**rescue 的 chrome-demo h4 不移植。** 它数卷数，容器就不加 `beringia_hide_preboot=1`（见第 1 节）。golden 只有容器一种，按卷数分支就没有要区分的情况；去掉 hide 归 Task 5。

### 5.3 P1 注释里的理由（未核实；不保留）

- 被删的注释说两件事，都没有 run id：
  - `system.cryptex.img` 的用户空间与 remote-client bundle 相配；
  - `system.golden.img` 让 WindowServer 在 `MetalTiledBacking::PrepareForUse` 抛异常（`consecutiveCrashCount=15`）。
- `docs/research/2026-12-05-build-artifact-hygiene.md:7-14` 对同样的症状给出另一个原因：每次 run 拷入的是旧的 `XnuCpuMetal.bundle`（12-01 构建），缺 12-04 加的 `newTiledTextureWithDescriptor:offset:bytesPerRow:`。那也是先前 agent 的记录。
- 两种说法都未核实。
- 而且本任务之后，入口不再能自己选镜像；`system.golden.img` 只剩几个工作树的 local.env 还指向它，不止 gpu-main 一个（见 5.5）。所以那条注释不留，也不改写成一行说明。
- P1 的 GPU 路径在容器上能否工作，由 Task 7 Step 3 验证（计划 Review Focus 2）。

### 5.4 测试

`tests/tools/test_one_golden.py`，三个测试：

- **`test_env_default_is_container`。**
  - 把 `scripts/lib` 复制到一个没有 local.env 的临时根，以 `env -i HOME=… BERINGIA_ROOT=<临时根> bash -c '. …/env.sh; …'` 运行。
  - 检查：值以 `/system.container.img` 结尾；等于 `$BERINGIA_ASSETS/system.container.img`；子进程看到同一个值。
- **`test_local_env_and_the_caller_override_the_default`**（brief 之外加的）。
  - 检查：local.env 的 `:=` 覆盖默认值；调用者给的值覆盖默认值；设为空时保持为空。
  - 它在实现之前也能通过，守护的是 5.1 的 `=` 写法：若改成 `:=`，空值一项会失败。
- **`test_no_entry_picks_its_own_golden`。**
  - 执行 `git grep -n -I -E <正则> -- scripts/*.sh scripts/*.py gpu/*.sh gpu/*.py tests/*.sh tests/*.py ':(exclude)scripts/lib/env.sh'`。git pathspec 里的 `*` 可以跨目录。
  - 预期没有输出（rc=1）。

**正则**：计划给的是 `(CHROME|REMOTE)_GOLDEN|GOLDEN[:=-]+[$]BERINGIA_ASSETS|system[.](cryptex|golden)[.]img`，这里另加了一项 `BERINGIA_[A-Z0-9]+_GOLDEN`。

- 加它是为了守住任何“入口自己的 golden 变量”，例如 `BERINGIA_JOINT_GOLDEN`。
- 它不匹配 `BERINGIA_GOLDEN` 本身，所以只会更严，不会放宽。

**范围的判定**：

- 改完之后，范围内命中 0 行。
- 除了 `scripts/lib/env.sh`，不需要按路径排除任何文件。`tests/disk/container.sh` 自己做临时镜像，不含这些名字。
- `tools/` 不在范围内（计划原样）。下面这几处都不是在选 golden：

  | 位置 | 是什么 | 去向 |
  |---|---|---|
  | `tools/disk/build-container.sh:7` | 用法说明，`system.cryptex.img` 是构建输入（SOURCE） | 不动 |
  | `tools/disk/framework-links.py:9` | 描述源镜像的文档串 | Task 5 改写文件头 |
  | `90ead74:tools/disk/overrides.sh:28` | 回退到 `$BERINGIA_GOLDEN`，只读取 | Task 5 退役它（RF8） |

**RED**：在 `de7d8d9` 上只加测试文件，`python3 tests/tools/test_one_golden.py -v`：

```
test_env_default_is_container ... FAIL          (AssertionError: False is not true : BERINGIA_GOLDEN='')
test_local_env_and_the_caller_override_the_default ... ok
test_no_entry_picks_its_own_golden ... FAIL     (12 行：remote-run.sh:21,63  ring-run.sh:36  ws-metal-trial.sh:58
                                                 chrome-demo.sh:18,67  run-p1.sh:60,61,63  preflight.py:10,42  joint.sh:199)
Ran 3 tests ... FAILED (failures=2)
```

**GREEN**（改完之后，同一条命令）：`Ran 3 tests … OK`。`python3 -m unittest discover -s tests/tools -p 'test_*.py'`：`Ran 118 tests … OK`。

**其他检查**：

- 改过的 10 个 shell 文件都通过 `bash -n`。
- `shellcheck -S warning` 的结果与 `de7d8d9` 相同：逐文件比较去掉行号的输出，差异为 0。

**rebase 之后**：分支 rebase 到 work-144hz 的 `3443838`，重跑同两条命令：`Ran 3 tests … OK`，全套 `Ran 132 tests … OK`。全套多出的 14 个测试来自基底上的新提交，本任务没有改动它们。

- 这两次重跑是在 03f42ef 上做的（两个输出文件的首行都写着 `tree 03f42ef`）。之后提交又 amend 了一次，成为 44c37a0。amend 只改了本文（+5/−1），代码和测试与 03f42ef 相同，所以这份 GREEN 也适用于 44c37a0。
  - 这两个是历史改写（2026-12-07 去掉提交信息里的署名行）之前的 id。改写时它们已不在任何分支上，shamap 里没有，所以这里不加代码格式。
- Task 5 把分支 rebase 到 work-144hz 的 `e4004d8`（改写前是 34b328c），这个提交随之成为 ce69b9c（改写前是 95fa865）。Task 5 修复第 1 轮又 rebase 到 main（最后是 `86a645d`），现为 `7443d98`。

**证据链接**：`tools/docs/check_evidence.py` 检查本文：DANGLING 0。`docs/usage.md`（11）和 `docs/debugging.md`（1）的 DANGLING 数与 `3443838` 上的相同，都不在本任务改的行里。

**输出原文**：`/home/solar/beringia-work/evidence/image-root-fix/` 下的 `t4-red.txt`、`t4-green.txt`、`t4-suite.txt`，以及 rebase 之后的 `t4-green-rebased.txt`、`t4-suite-rebased.txt`。

### 5.5 local.env（不进 git，本任务不改）

gpu-main 的 `local.env:20` 是 `: "${BERINGIA_GOLDEN:=/home/solar/beringia-work/assets/25A353/system.golden.img}"`，上面 `:18-19` 是它的注释。没有设置 `BERINGIA_CHROME_GOLDEN`、`BERINGIA_REMOTE_GOLDEN`、`BERINGIA_JOINT_GOLDEN`。

指向 `system.golden.img` 的不只 gpu-main 的 local.env。（第一版写成“只有 gpu-main 一个”，这不对。Task 4 的审查指出了另外两个，修复写在 Task 5。）

| 工作树的 local.env | 那一行 | 现状（Task 5 时查看，2026-12-07） |
|---|---|---|
| `/home/solar/wt/gpu-main/local.env` | `:20` | 仍在 |
| `/home/solar/wt/gpu12/local.env` | `:20`，同一行；`:22` 的启动参数也有 `beringia_hide_preboot=1` | 仍在。gpu12 是冻结的树，只作记录，不改 |
| `/home/solar/wt/tmp-bs1/local.env` | `:20`（据 Task 4 审查） | 这个目录已不存在，无法复核，未核实 |

- 以前各入口用自己的默认值盖过这一行，所以它们启动的是 `system.cryptex.img`。
- 本任务之后，入口不再设置 golden，local.env 这一行就会生效，启动 `system.golden.img`。p1-gpu 的门禁会拒绝它，其他入口不会。
- 所以合入时必须同时删掉 `local.env:18-20`。按 RF11，由控制者在合入 Task 4、5 时做。
- 同一文件 `:22` 的 `BERINGIA_BOOT_ARGS` 里也有 `beringia_hide_preboot=1`。不自己设置启动参数的运行（直接调用 experiment.sh 或 boot.sh）会用到它，归 Task 5 和控制者。

## 6. Task 5：入口不再修补操作系统，去掉 XNU 补丁 0039/0049

**范围**：计划 Task 5，加上台账里转给本任务的几项：RF8（bring-up overrides 改为构建步骤，`overrides.sh` 退役）、RF9、RF10（build-container.sh 的注释），整理计划 Task 9 审查转来的 P1 image patch 命令链，以及 Task 4 审查的文档和测试修正。

**树**：与 Task 4 同一分支 `tmp/rootfix-t45`（RF11），worktree `/home/solar/wt/tmp-rootfix45`。

- 第一次 rebase 到 work-144hz 的 34b328c（改写后为 `e4004d8`）。
- 之后历史改写，去掉了提交信息里的署名行。树没有变，id 都变了。
- 修复第 1 轮再 rebase 到 main，最后一次是 `86a645d`（wedge 计划的 XNU 补丁合入之后）。

本节一律写最后的 id。证据文件（`t5-*.txt`）的首行、作业日志和 run 的 `meta.txt` 里，记的是当时的 id，对照如下：

| 提交（现在） | 改写前 | 内容 |
|---|---|---|
| `7443d98` | 95fa865 | Task 4（第 5 节） |
| `c1db91f` | 9f710c7 | Task 4 审查的几项（6.7） |
| `99c9acb` | 5ed439e | P1 image patch 的命令链（6.5） |
| `d9b1bde` | b252103 | bring-up overrides 成为构建步骤，`overrides.sh` 删除（6.4） |
| `df2b8dd` | 2f174e1 | 入口、删除的文件、XNU series、e2e（6.1–6.3），提交信息用 brief 给的那一句 |
| `2a3f5c7` | afa5558 | 本节的初版 |
| `92f87bb` | — | 修复第 1 轮：没有 Preboot 卷的盘被拒绝（6.10 第 1 项） |
| `847b6ed` | — | 修复第 1 轮：两处守卫（6.10 第 4、5 项） |
| `c1d8b38` | — | 修复第 1 轮：重新导出的 series（6.10 第 8 项） |
| `8543fbd` | — | 修复第 1 轮：补丁号的引用跟着改（6.10 第 8 项）；修复第 2 轮改了提交标题（原 04581fd） |
| `1f768d0` | — | 修复第 1 轮：mds 的说法和本节 6.10；修复第 2 轮改了提交标题（原 e9976a4） |
| `bcb616d` | — | 修复第 2 轮：撤掉 boot.sh 的检查（6.11） |
| `b45d312` | — | 修复第 2 轮：守卫也认 Python 的写法（6.11） |
| `ae7049c` | — | 修复第 2 轮：ADR 0011、plan.md 的补丁号，current-issues 的 mds 一行（6.11） |

`r0/scratchpad/sdd/2026-12-06-project-consolidation/shamap.txt` 给的是改写前到改写后的对应，那时还没有 rebase 到 main，例如 95fa865 → ce69b9c。rebase 到 main 又换了一次 id，树不变。

**构建隔离**：worktree 有自己的 local.env（git 忽略，不入库），由 gpu-main 的 local.env 改出：

- `BERINGIA_BUILD=/home/solar/beringia-work/wt/tmp-rootfix45/build`；
- `BERINGIA_KERNEL` 指向这个构建根下的 `kc/prelinkedkernel`。gpu-main 的那一行指向 gpu-main 的 KC，照抄就会启动旧内核；
- `BERINGIA_XNU_SRC=/home/solar/beringia-work/wt/tmp-rootfix45/xnu-src`，这棵树自己的 XNU 源码。gpu-main 用的是 `/home/solar/w/xnu-recover`，`scripts/xnu/prepare.sh` 会在那里 `checkout -B beringia` 并重打补丁，不能碰；
- 没有 `BERINGIA_GOLDEN` 那三行，golden 取 env.sh 的默认值，即容器；
- 启动参数里没有 `beringia_hide_preboot=1`。

gpu-main 的构建根和 local.env 都没有写过。

### 6.1 各入口：之前 → 之后

“之前”的行号是 `7443d98` 上的（run-p1.sh 的 `:105` 是 `99c9acb` 上的），“之后”指 `df2b8dd`。

| 入口 | 之前 | 之后 |
|---|---|---|
| `scripts/run/chrome-demo.sh` | `:68` 启动参数带 `beringia_hide_preboot=1`；`:80` `framework-links.py`；`:81-87` 有 `BERINGIA_APP_CRYPTEX` 就 `app-cryptex.sh`，没有就打印 “no Safari”；`:40-41` 文件头说明 `BERINGIA_APP_CRYPTEX` | 启动参数（`:66`）不带 hide；image patch 里没有这两步；文件头不再提 `BERINGIA_APP_CRYPTEX`，这个变量只有 build-container.sh 读 |
| `scripts/run/p1/run-p1.sh` | `:61` hide；`:105` `framework-links.py`；`:14` 文件头说 per-run image 里有 framework links | 三处都去掉 |
| `gpu/dxg/scripts/remote-run.sh` | `:64` hide | 去掉 |
| `gpu/dxg/scripts/ring-run.sh` | `:38` hide | 去掉 |
| `gpu/dxg/scripts/ws-metal-trial.sh` | `:60` hide；`:74` `framework-links.py`；`:79-81` 有 `BERINGIA_APP_CRYPTEX` 就 `safari-app.sh`；`:327-336` 汇总里找 `safari-app: Safari installed`，找不到记 FAILLINE | 全部去掉。汇总里那项检查只是在确认每次 run 的拷贝步骤做了，步骤没有了，检查也就没有意义 |
| `tests/gpu/joint.sh` | `:201` hide | 去掉 |
| `tests/e2e/chrome-desktop.sh` | `:255-258`、`:383` 的注释写 `app-cryptex.sh`、`framework-links.py`；`:382-400` `KNOWN mds-crash-loop` 分支；`:262` 镜像里没有 Safari 时 SKIP | 注释改为镜像自带（build-container.sh）。KNOWN 分支删掉，mds 崩溃循环和其他进程一样直接 FAIL（`:383-390`）。KNOWN 这一类结果只为它存在，`res`、计数和末行的 “known N” 一并删掉。镜像里没有 Safari 改为 FAIL（`:263`）：Safari 现在是镜像的一部分 |

`tests/README.md` 跟着改：结果类别只剩 PASS、FAIL、SKIP；`safari-loads-page`、`no-crash-loops` 两行按上面改写。

### 6.2 删掉和保留的文件

- **删除** `tools/disk/` 下的 `safari-app.sh`、`app-cryptex.sh`（删前的内容见 main 上的 `90ead74:tools/disk/safari-app.sh` 等）。删前确认过没有构建脚本调用它们：`git grep` 只在入口、e2e 注释、README 里出现。build-container.sh 自己挂 App cryptex，再 `cp -R` 到 Preboot 的 `Cryptexes/App`（`tools/disk/build-container.sh:220-221`）。
- **保留** `tools/disk/framework-links.py`，它是 build-container.sh 的构建步骤（`tools/disk/build-container.sh:178`）。文件头改为“构建时运行一次”，删掉了 “Meant for experiment.sh --image-patch”。
- `tools/disk/README.md` 和 `tools/README.md` 里指向被删文件的条目已改：app-cryptex 一行删掉，framework-links 移到“构建时的改动”一节。其余文档里的旧说法留给 Task 8，见 6.9。

### 6.3 测试：`test_no_entry_repairs_the_os`

在 `tests/tools/test_one_golden.py`：

- 正则 `beringia_hide_preboot|framework-links[.]py|app-cryptex[.]sh|safari-app[.]sh`，范围同 Task 4（`scripts gpu tests` 下的 `*.sh`、`*.py`），注释也算。
- 测试文件自身被排除。正则原文里有 `beringia_hide_preboot`，不排除就会匹配到自己。
- build-container.sh 在 `tools/` 下，不在范围内，它调用 framework-links.py 是合法的。

**RED**（`c1db91f` 加上这个测试，`/home/solar/beringia-work/evidence/image-root-fix/t5-red.txt`）：`test_no_entry_repairs_the_os ... FAIL`，16 行：

```
gpu/dxg/scripts/remote-run.sh:64  ring-run.sh:38  ws-metal-trial.sh:60,74,81
scripts/run/chrome-demo.sh:40,68,80,84  scripts/run/p1/run-p1.sh:61,105
tests/e2e/chrome-desktop.sh:255,256,383  tests/gpu/joint.sh:201
```

**GREEN**（改完之后，`t5-green.txt`）：`Ran 5 tests … OK`。全套 `python3 -m unittest discover -s tests/tools -p 'test_*.py'`：`Ran 143 tests … OK`（`t5-suite.txt`；132 个加上本任务的 11 个）。

**其他检查**：

- 改过的 7 个 shell 文件都过了 `bash -n`；
- `shellcheck -S warning`：去掉行号之后，每个文件的结果都与 `HEAD` 上的相同；`scripts/ci/shellcheck.sh` 的 rc 为 0。

### 6.4 RF8–RF10：build-container.sh

**RF8：bring-up overrides 成为构建步骤。**

- `bringup_system ROOT`（`tools/disk/build-container.sh:119-127`）：如果 `System/Library/Audio/Plug-Ins/HAL` 下有 `BTAudioHALPlugin.driver`，就移到同级的 `HAL.beringia-disabled`，在 System 一趟 framework-links 之后调用（`:179`）。
- `bringup_data ROOT`（`:128`）：用 launchd-disabled.py 停用 `com.apple.bluetoothd`，在 Data 一趟 cloudd 之后调用（`:214`）。失败会让构建失败。cloudd 那一行原样保留，失败时只警告。
- 两项都是幂等的：源镜像里已经做过的（`system.cryptex.img` 就是这样，见 4.4 的 RF7），照原样拷过去。
- 这两项的理由取自 `overrides.sh` 的文件头，原样搬过来，没有重新核实。
- `tools/disk/` 下的 `overrides.sh` 删除。`tools/disk/README.md` 那一节、`tools/disk/hosted-settings.py:26` 的指向都改为 build-container.sh。研究文档里的旧提法是历史记录，不改。

**离线测试** `tests/tools/test_build_container.py`：从 build-container.sh 原样截取两个函数，在临时目录上运行，不需要镜像，也不需要 root。

| 测试 | 内容 |
|---|---|
| `test_system_moves_the_bluetooth_plugin_out_once` | 干净的源：插件被移走，另一个插件留在 HAL；第二次运行，目录树不变 |
| `test_system_keeps_a_source_that_has_it_moved` | 已经移过的源：目录树不变 |
| `test_data_disables_bluetoothd` | Data 卷的根，带一个二进制格式的 `disabled.plist`（cloudd）：之后两项都是 True，仍是二进制格式；第二次运行，字节不变 |
| `test_each_runs_in_its_volumes_pass` | `bringup_system "$t"` 在 `vol 0` 与 `vol 1` 之间，`bringup_data "$t"` 在 `vol 1` 与 `vol 2` 之间 |

RED（只加测试，`t5-bringup-red.txt`）：4 个全失败，原因是 “no bringup_system or bringup_data”。GREEN（`t5-bringup-green.txt`）：4 个都 OK。

**没有做的。** 本任务没有用新脚本重建镜像，所以新的构建步骤在真实镜像上的效果，未核实。

- 第一版在这里写的理由不对：要先 `chattr -i` 再删掉现有的 golden。实际上 build-container.sh 接受任何一个还不存在的 OUTPUT 路径（`tools/disk/build-container.sh:44-49` 只拒绝已存在的），完全可以构建到别的路径，不碰现有的 golden。
- 没有做，只是因为本任务的验收不需要它：现在的 golden 已经从源镜像带着这两项（4.4）。代价是一次约 7 分钟的 `--slot whole` 构建，外加约 32 GiB 的空间。
- **下一次构建镜像时必须核对两件事**：
  - 构建日志里，System 一趟有 `HAL plug-ins disabled: BTAudioHALPlugin.driver` 这一行；
  - Data 一趟 `bringup_data` 打印的 `disabled.plist: disabled [...]` 里有 `com.apple.bluetoothd`（Task 3 的源镜像上，这一行是 `['com.apple.bluetoothd', 'com.apple.cloudd', 'com.apple.mdmclient.daemon.runatboot']`），镜像里 Data 卷的 `private/var/db/com.apple.xpc.launchd/disabled.plist` 中 `com.apple.bluetoothd` 为 True。

**RF9。** `tools/disk/build-container.sh:34-35` 原来说 “SOURCE_IMAGE … (it is chattr +i too)”，改为：只经只读 loop 设备、只读挂载读取，本脚本不改它的属性。`system.cryptex.img` 实际上没有 +i（4.4 的备注），由 Task 8 设置。

**RF10。** 文件头（`:36-38`）改为：排队时用 `runq.sh submit --slot whole`，因为 bg 类与 run 并行，挡不住 run。清缓存那段（`:135-136`）改为：用 `--slot whole` 排队时，构建独占整台机器；不经队列启动的 run 仍要保住它的页缓存，所以检查留着。仓库里没有别的文档写了构建命令（`git grep build-container -- '*.md'` 只命中 research 和 plans）。本任务的 XNU/KC 构建和冒烟启动都用 `--slot whole` 排队。

### 6.5 P1 的 image patch 命令链

整理计划 Task 9 的审查指出，`scripts/run/p1/run-p1.sh:100-102` 的写法是 `copy-into && copy-into && [ $boot_seconds -le 0 ] || probe-daemon … && …`，会掩盖 copy-into 的失败。实际比这更宽：

- `a && b && [ … ] || c && d …` 按 `((a && b && [ … ]) || c) && d …` 结合。a 失败时，短启动才需要的 windowlist 探针 c 照样会跑，然后继续往下。
- 函数的最后一条命令是 `; if [ read_whole ] … fi`，它的退出码就是函数的退出码。因此链上任何一步失败，函数都返回 0。

改法（`99c9acb`，`scripts/run/p1/run-p1.sh:99-118`）：

- 整条用 `&&` 连起来；
- windowlist 那一步放进 `{ [ N -le 0 ] || …; }`；
- 最后的 `if` 也用 `&&` 接上。

**测试** `tests/tools/test_p1_image_patch.py`：

- 截取 run-p1.sh 里构造命令的那几行（从 “# ---- image patch” 到 `say "booting`），带上入口的开关运行，得到命令。
- 再按 experiment.sh 的方式执行这条命令：在末尾加上挂载点，从仓库根目录执行。PATH 里放一个替身 python3，它记下每一步，遇到指定的那一步就失败。
- RED（`t5-p1-red.txt`）：16 步里任一步失败，命令的退出码都是 0，16 个子测试全部失败。
- GREEN（`t5-p1-green.txt`）：每一步失败都让命令失败，之后的步骤都没有运行；开关检查也通过（windowlist 只在短启动时安装，`read_whole` 会建立或删除那个文件）。

### 6.6 XNU：去掉 0039、0049

- `xnu/series` 删掉这两行，两个补丁文件也删掉，剩下 69 个补丁。当时编号不连续，0039、0049 两个号空着。修复第 1 轮按 RF12 从去掉这两个提交的 XNU 源码重新导出之后，编号连续了（见 6.10）。本节和前几节写的补丁号，都是重新导出之前的编号。
- **构建**：作业 `rootfix-t5-xnu-kc2-381278`，`--slot whole`。作业本身以 root 运行，构建步骤经 `runuser -u solar` 执行；脚本是本 SDD 目录下的 `t5/build-job.sh`。
- **构建用的树**：`7443d98`（作业日志第一行记的是改写前的 95fa865）加上当时未提交的改动。
  - 未提交的改动里，影响构建的只有 `xnu/`：series 删了两行，两个补丁文件删了。这与 `df2b8dd` 的 `xnu/` 相同：`git diff 7443d98 df2b8dd -- xnu` 正好是这三处。
  - 其余未提交的文件，是测试、本文和 `test_preflight.py`（作业日志里的 `git status`）。
  - 构建读到的其他目录，`7443d98` 到 `df2b8dd` 之间都没有改动：`scripts/xnu`、`scripts/kc`、`kexts`、`host`、`loader`、`tools/macos`、`tools/beringia`（`git diff --stat 7443d98 df2b8dd -- <这些目录>` 为空）。
- 作业的内容：`XNU_GIT=/home/solar/w/xnu-recover scripts/xnu/prepare.sh`（WSL 连不上 github，从本机的 XNU 树克隆）、`scripts/xnu/build.sh`、`scripts/kc/build-full.sh`、host 和 loader 模块、`tools/macos/build.sh`、`tools/beringia/build.sh`。
- 第一次提交的作业 `rootfix-t5-xnu-kc-375675` 打补丁成功，但脚本把日志写进一个还不存在的目录，rc=1。
- **结果**：rc=0，10:48:13 到 10:51:38。
  - 69 个补丁都能打上，没有一个需要改动。
  - KC 有 61 个 kext。
  - `vfs_syscalls.c` 里 `beringia_preboot_hidden` 出现 0 次。

| 文件 | 本任务 sha256 | gpu-main 现有的 |
|---|---|---|
| `$BERINGIA_BUILD/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped` | `e8cb35f97c553f050b38e02ce2a3c19a75bdcc87ed70a6d7210f522f065d0f11` | `4c489920eba684ad38f0fb9383aa33183e3d70b4250ac7e6ef4653b74f7076b9` |
| `$BERINGIA_BUILD/kc/prelinkedkernel` | `9cc14e6f550b42661b45d3e748415e641e41e56ede325a26eee68ff8b22279f3` | `57e91550d40e1fbc3fd7aa62388d65ba8afa5251664c3a344a649b547c077966` |

- 字符串 `beringia_hide_preboot` 在新内核里出现 0 次，在 gpu-main 的内核里出现 1 次。
- **源码差异**：新源码与 xnu-recover 的提交 81eb555（series 最后一个补丁 0068 对应的提交；xnu-recover 的提交号不在本仓库里，所以不加代码格式）相比，只差 `bsd/vfs/vfs_syscalls.c` 的 45 行删除，正好是 0039 和 0049 的内容（在 xnu-src 里执行 `git diff --stat 81eb555 beringia`）。
- xnu-recover 的 `beringia-hosted` 现在已到 37b0d51（wedge 计划，还没导出到 series），见 6.9。

### 6.7 Task 4 审查的几项（`c1db91f`）

- `test_one_golden.py`：OWN_GOLDEN 加了赋值的写法：`export BERINGIA_GOLDEN=`、行首的 `BERINGIA_GOLDEN=`、`${BERINGIA_GOLDEN=`、`${BERINGIA_GOLDEN:=`。不管赋的是哪个镜像，都算入口自己选 golden。
  - 测试文件自身被排除。
  - 新加 `test_the_pattern_tells_a_choice_from_a_read`：用 6 行“在选”和 4 行“只读”的样例核对这个正则。
  - 加上之后，范围内命中 0 行。
- `test_preflight.py`：p1-gpu 的 golden 名检查加了两个用例。名为 `system.container.img` 时 rc=0；名为 `other.img` 时 rc=2，报 `golden is other.img, expected system.container.img`，不建 run 目录。用例名没有写 `system.cryptex.img`，否则会被上面的 golden 守卫命中。
- 本文 5.3、5.5：`system.golden.img` 不只 gpu-main 的 local.env 指向它；“13 行”改为 12；rebase 之后的 GREEN 是在 03f42ef 上跑的（见 5.4 末尾）。

### 6.8 冒烟启动

作业 `rootfix-t5-smoke-413403`：

- 提交方式：`--slot whole`，cwd 为本 worktree，命令 `env BERINGIA_NO_BUILD=1 tests/e2e/chrome-desktop.sh`。
- run `20261207-105547`，10:55:47 到 11:05:14，rc=0。
- 没有 SSH key，所以凡是要 ssh 的检查都是 SKIP。

**这次启动用的是什么**（取自 run 的 `meta.txt`）：

| 项 | 值 |
|---|---|
| golden | `/home/solar/beringia-work/assets/25A353/system.container.img` |
| 内核 | `kernel_sha256=9cc14e6f…`，即 6.6 里新建的 KC；`xnu_rev=xnu-12377.1.9-69-g8341e51` |
| 启动参数 | 不含 `beringia_hide_preboot` |
| 树 | `beringia_rev=2f174e1`，即现在的 `df2b8dd` |
| image patch | 依次是 copy-into、hosted-settings、copy-into ×2、probe-daemon ×2、chan-daemon、gui-user、remote-login；没有 framework-links、app-cryptex、safari-app |

`e2e/result.txt` 原文：

```
e2e run 20261207-105547, https://www.baidu.com, 2026-12-07T11:03:59+09:00, tree 2f174e1
PASS xnu-running                state running
PASS vmbus-off-hosted-cpus      moved: none recorded
PASS macos-dhcp-lease           192.168.77.42
SKIP ssh-into-macos             no BERINGIA_SSH_KEY (a private key whose .pub chrome-demo.sh installs)
PASS beringia-exec              Darwin 25.0.0; stdin and exit status 3 through the channel
SKIP ssh-password-refused       needs BERINGIA_SSH_KEY and an address
SKIP windows-share              no shares (BERINGIA_SHARES=none, no smbd, or beringia-share.sh prepare did not run)
PASS desktop-drawn              13663 colours
PASS dock-icons                 4535 colours in the Dock's strip
PASS chrome-takes-typing        0.262 of the area under the address bar changed
PASS chrome-file-menu           1.000 of the menu's area changed
PASS chrome-share-submenu       1.000 of the submenu's area changed
PASS chrome-scrolls             1.000 of the page changed scrolling down, 0.000 differs back at the top
SKIP safari-loads-page          needs BERINGIA_SSH_KEY and an address
SKIP apps-open                  needs BERINGIA_SSH_KEY and an address
PASS clean-halt                 XNU shut down and halted (launchd's path)
PASS modules-unloaded           beringia_xnu and beringia_host
PASS linux-log-clean            dmesg after the shutdown
PASS desktop-services-stable    crashes/throttled: iconservicesagent 0/0, windowserver 0/0, com.apple.dock 0/0, com.apple.finder 0/0
PASS no-bluetooth-spin          171 failed lookups of com.apple.server.bluetooth.general.xpc (WindowServer 170, corespeechd 1)
SKIP crash-reports              none
PASS chrome-requested-url       www.baidu.com in Chrome's log
PASS no-crash-loops             no process with 3 or more crash reports
passed 17, failed 0 (/mnt/c/Users/solar/xnu-work/runs/20261207-105547/e2e/result.txt)
```

**与基线对比。** 基线 run `20261207-012709` 用的是单卷镜像，带 hide 和每次 run 的修补。它也是 17 PASS、0 FAIL、6 SKIP，SKIP 的是同样 6 项。

**几件事单独查了 run 里的统一日志**（`macos-logs/unifiedlog.jsonl.gz`）：

- **cryptexd**（0049 当初为它而加）：从启动到关机只有一个进程（pid 216），关机时被 launchd 以 SIGKILL 结束。`Failed to copy grafted system cryptexes` 出现 0 次。
- **mds**：pid 95 运行 527 s，关机时 exit(0)。`MDSDiskStorePolicy.m:608` 出现 0 次。没有 `.ips` 崩溃报告。
- 但这次 run 没有挂载 Windows 共享：没有 SSH key 时，默认不共享。所以“启动后再挂卷时 mds 崩溃循环”的情形，这次没有触发。带共享的检查归 Task 7。
- **Safari**：`safari-loads-page` 是 SKIP（要 ssh），所以这次 run 没有验证容器上的 Safari。归 Task 7（带 key 的 run），未核实。

dmesg：`linux-log-clean` PASS。

### 6.9 留给合入和后续任务

- **合入时（控制者）**：
  - gpu-main 的 `local.env:18-20`（golden）、`:22`（启动参数里的 `beringia_hide_preboot=1`）照 RF11 的清单处理；
  - `:33` 的注释 “Safari comes from the App cryptex (tools/disk/safari-app.sh)” 指向已删的文件，也应一并改掉；
  - gpu-main 的 `:21` `BERINGIA_KERNEL` 仍指向带 0039/0049 的 KC（`57e91550…`）。合入之后要在 gpu-main 重建 XNU 和 KC，才会用上本任务的内核。
- **xnu-recover 里仍有 0039、0049 两个提交。**
  - gpu-main 的 `BERINGIA_XNU_SRC` 是 `/home/solar/w/xnu-recover`，分支 `beringia-hosted`。wedge 计划直接在那里提交，再用 `scripts/xnu/export.sh` 导出。
  - export.sh 按 `XNU_COMMIT..HEAD` 逐个导出，并按位置给补丁编号（`scripts/xnu/export.sh:19-36`）。所以下一次从 xnu-recover 导出，0039、0049 会回到 series 里。
  - 从去掉这两个提交的树导出，0040–0068 又会整体改号成 0039–0066，而文档里引用的补丁号都会失效。
  - 两件事都需要控制者和 wedge 计划商定：在 xnu-recover 里去掉这两个提交（它上面还有没导出的 37b0d51），以及 export.sh 是否保留现有编号。本任务没有碰 xnu-recover。
  - 控制者的裁定（RF12）：等 wedge 计划 Task 3b 修复轮的 XNU 补丁合入 main 之后，由本任务去掉这两个提交，重新导出。
  - 修复第 1 轮已经导出，series 编号连续（6.10 第 8 项）。xnu-recover 只加了重排好的分支 `rf12/beringia-hosted-without-0039-0049`，它的 `beringia-hosted` 要在合入时由控制者移过去。在那之前，从 xnu-recover 导出仍会带回这两个补丁，`test_the_preboot_hide_stays_out_of_xnu` 会因此失败。
- **Task 8 的文档**：以下各处仍写着每次 run 的修补、hide、0039/0049 或已删的脚本，研究目录除外：
  - `docs/adr/0011-apfs-container-image.md`，第 18-19、27-28、77、82、90-91 行
  - `docs/baseline.md:41`
  - `docs/current-issues.md`，第 29、48、354 行
  - `docs/plan.md:146`
  - `docs/usage.md`，第 91、423、428 行（修复第 1 轮之后的行号）
  - 其中 `docs/usage.md` 第 423 行指向已删的 `app-cryptex.sh`，是本分支上 usage.md 唯一多出来的 DANGLING。另外几处多出来的，是 `tools/viewer/` 下的 beringia-viewer、fbgen 和 `tools/perf/` 下的 fbperf：它们是构建产物，本 worktree 没有构建它们

### 6.10 修复第 1 轮

审查重跑了测试，核对了证据，结论成立。以下几项按审查意见改动。修复期间分支 rebase 到 main 两次（`cbb3e11`，然后 `86a645d`），最后的 id 见本节开头的对照表。

**1. 没有 Preboot 卷的镜像被拒绝（Important）。**

- **问题**：0039/0049 去掉之后，单卷镜像的 `/System/Volumes/Preboot` 只是一个目录，XNU 不再把它藏起来。
  - 按 0049 的补丁头，这样的启动会在 `init_featureflags` panic。补丁头见 `90ead74:xnu/patches/hosted/0049-let-cryptexd-stat-the-hidden-preboot-directory.patch`；它引的 run 已不存在，未核实。
  - 而 local.env 仍然可以指向单卷镜像，任何地方都不会拒绝。
- **检查本身**：`tools/disk/apfs-volumes.py` 新加 `--require ROLE[,ROLE...]`（`missing_roles()`）。只读容器超级块、对象映射和各卷的超级块，不挂载。
- **在哪里检查**：
  - `scripts/run/disk-copy.sh` 在做任何一份盘之前检查 golden（`--attach` 除外）。experiment.sh 和 boot.sh 从 golden 做盘都经过它，所以这两条路都在第一步就被拒绝。
  - 第一版还让 `scripts/run/boot.sh` 检查它要启动的每一份盘，包括调用者直接给的 `BERINGIA_DISK`。修复第 2 轮撤掉了这一处（6.11）：它挡住了文档里写的恢复 ramdisk 启动，而且“这样的盘启动不了”本身未核实。
- **拒绝时的输出**：
  - 先是 apfs-volumes.py 的一行：`<image>: no preboot volume (its volumes: 'BeringiaSystem' none)`；
  - 再是 disk-copy.sh 的：`error: <golden> is no golden image: it has no Preboot volume (build the container with tools/disk/build-container.sh)`。
- **测试** `tests/tools/test_golden_check.py`，5 个：
  - 用假的卷列表测 `missing_roles()`；
  - 用假的 `Container` 走 `main()`：容器通过，单卷被拒绝，消息原样核对；
  - 不是 APFS 的文件：rc=1，`not an APFS container`；
  - 在临时根上运行 disk-copy.sh：被拒绝，不打印盘的路径，不建 `runs` 目录。
  - RED（只加测试，`t5-f1-golden-red.txt`）：5 个全失败。GREEN（`t5-f1-green.txt`）：5 个 OK。
- **真实镜像**（只读超级块，`t5-f1-real-images.txt`）：`system.cryptex.img` 得到 rc=1，`no preboot volume (its volumes: 'BeringiaSystem' none)`；`system.container.img` 得到 rc=0。
- **在机器上**：作业 `rootfix-t5-f1-smoke-106175`，`--slot whole`，以 root 运行，脚本 `t5/smoke2-job.sh`。
  - 先用 `system.cryptex.img` 调用 disk-copy.sh：上面两行消息都出现，rc=1，没有建 run 目录，也没有建 dm 设备。
  - 再在容器上跑 e2e，run `20261207-113130`：`passed 17, failed 0`，6 个 SKIP 与之前相同（没有 ssh key）。这次经过了新的 disk-copy.sh 检查，以及当时还在的 boot.sh 检查。
  - **run 的 `meta.txt` 记的是 `beringia_rev=378e8a9-dirty`。**
    - 378e8a9 后来 rebase 成为 `847b6ed`，两者在 `scripts tools tests` 下没有差别（`git diff 378e8a9 847b6ed -- scripts tools tests` 为空）。
    - 当时未提交的是 5 个文件：本文、`docs/usage.md`、`tests/README.md`、`tools/disk/README.md`、`tests/e2e/chrome-desktop.sh`，后来在修复第 1 轮的最后一个提交里提交。
    - 其中唯一可执行的 `chrome-desktop.sh`，只改了 `no-crash-loops` 上面的注释（4 行）。所以 run 执行的代码就是 378e8a9 的代码。
- 单卷镜像配新内核到底会不会 panic，没有拿 run 去试。按规则，不靠 run 试错。

**2、3. mds 的说法改为有出处，或写明未核实。** 涉及四处：

- `tools/disk/README.md` 里 windows-share.py 那一行；
- `docs/usage.md` 的 Spotlight 一条；
- `tests/README.md` 的 `no-crash-loops` 一行；
- `tests/e2e/chrome-desktop.sh` 的注释。

现在都写成：

- 单卷镜像上 mds 会崩溃循环（usage.md 原有的 run 记录照留）；
- 2026-12-03 的容器上，挂着共享时没有。证据是 run `20261203-180149`，即作业 image-t22-validate7c-290105 的日志：`mds crash reports: 0`、`MDSDiskStorePolicy.m:608 assertions: 0`，日志从 368 s 到 861 s 的 9 次采样里，mds 一直是 pid 95，同时 `smbfs 1`；
- 现在的 golden 挂着共享时怎样，未核实，归 Task 7。本任务的冒烟启动没有挂共享（6.8）。

**4. 防止 0039/0049 回到 series。** 新测试 `test_the_preboot_hide_stays_out_of_xnu`：`git grep -E 'beringia_hide_preboot|preboot_hidden' -- xnu/series xnu/patches`，预期没有命中。

- RED：同一条 grep 在 main 的 `90ead74` 上命中两个补丁文件里的 7 行（`t5-f1-xnu-guard-red.txt`）。
- GREEN：本分支 0 行。
- 这条守卫也挡住从还带着这两个提交的 xnu-recover 导出（6.9）。

**5. `OWN_GOLDEN` 漏掉行中间的赋值。** 赋值那一项改为 `^([^#]*[^A-Za-z0-9_$#])?BERINGIA_GOLDEN:?=`。

- 行中任何位置的赋值都算：`env … BERINGIA_GOLDEN=`、`&& BERINGIA_GOLDEN=`、`;BERINGIA_GOLDEN=`、`export`、`${…=}`、`${…:=}`。
- 只有 `#` 之后的不算。第一版写的是 `(^|[^A-Za-z0-9_$])`，它命中了 `scripts/run/boot.sh:24` 文件头的 `BERINGIA_GOLDEN=PATH`，那是变量说明，不是赋值。
- 旧正则对 3 条行中赋值的样例都没有命中（`t5-f1-own-golden-red.txt`）。样例表加了这 3 条和那行文件头。

**6.** 6.4 “没有做的”一段改了理由，并写明下一次构建镜像时必须核对的两件事。

**7.** 6.6 补了构建用的树（`7443d98` 加上与 `df2b8dd` 的 `xnu/` 相同的未提交改动）。

**8. RF12：从去掉 0039/0049 的 XNU 源码重新导出 series，再构建一次。**

- **时机**：wedge 计划 Task 3b 修复轮的 XNU 补丁合入 main（`86a645d`）之后才做。xnu-recover 当时状态干净，HEAD 是 9cbb8d1。它的 72 个提交与 main 的 series 按 patch-id 逐个相同（`t5-f1-rf12.txt` 之前的检查）。
- **在哪里改**：没有在 xnu-recover 的检出上 rebase，而是在它的一个临时克隆上做（`/home/solar/beringia-work/wt/tmp-rootfix45/xnu-rf12`），理由如下：
  - gpu-main 的 XNU 构建直接用 xnu-recover 的工作树；
  - 在 Tasks 4+5 合入之前，gpu-main 的 local.env 仍然启动单卷的 `system.golden.img`；
  - 这时 xnu-recover 去掉 hide，gpu-main 下一次重建的内核启动单卷镜像，就会走 0049 补丁头说的那条 panic 路径（未核实，但不该拿别的计划的 run 去碰）。
- **具体步骤**：
  - 克隆里用 `git rebase -i xnu-12377.1.9`，由 `GIT_SEQUENCE_EDITOR` 删掉 7d7be54（hide）、2d30532（cryptexd）两行，不交互。之后有 70 个提交。
  - 与 xnu-recover 的 `beringia-hosted` 相比，树只差 `bsd/vfs/vfs_syscalls.c` 的 45 行。
- **xnu-recover 里只加了两个引用**，它的 HEAD、检出和工作树都没动：
  - `rf12/beringia-hosted-without-0039-0049` → fb25efd，即重排后的历史；
  - `backup/pre-rf12-20261207` → 9cbb8d1，即原来的 tip。
  - 合入时由控制者在 xnu-recover 的 `beringia-hosted` 上执行 `git reset --keep rf12/beringia-hosted-without-0039-0049`。前提是 `beringia-hosted` 那时仍是 9cbb8d1；否则先把多出来的提交 cherry-pick 上去。
- **导出**：`BERINGIA_XNU_SRC=<克隆> scripts/xnu/export.sh`。为了能这样覆盖，本 worktree 的 local.env 里这一行改成了 `:=` 写法，git 忽略这个文件，不入库。导出了 3 个 build、67 个 hosted，共 70 个补丁（`t5-f1-rf12.txt`）。
- **核对**：
  - 70 个 patch-id 按顺序等于 main 的 series 去掉 0039/0049 之后的 70 个；
  - 每个文件的内容与 main 上对应的文件逐字节相同；
  - 只有 29 个文件改了编号：0040–0048 → 0039–0047，0050–0069 → 0048–0067。0001–0038 和 3 个 build 补丁不变；
  - git 把这 29 个记为 rename，内容 0 改动；
  - `scripts/xnu/prepare.sh --check` 70 个都是 `ok`。
- **重新构建**：作业 `rootfix-t5-f1-xnu-kc-124600`，`--slot whole`，脚本 `t5/build2-job.sh`，树 `c1d8b38`。
  - 本 worktree 的 xnu-src 由 prepare.sh 打上新 series 之后，与克隆的 HEAD 相比树完全相同（`git diff --stat` 为空）；
  - 与第一次 Task 5 构建的源码（8341e51）相比，只差 wedge 计划新合入的那个补丁（`osfmk/i386/mp_desc.c`、`osfmk/x86_64/idt64.s`）。所以新内核的 sha256 与 6.6 的不同，原因就是这个补丁，不是重新编号。
  - 结果：rc=0，11:44:27 到 11:48:01。KC 有 61 个 kext。字符串 `beringia_hide_preboot` 在内核里出现 0 次。
  - kernel.development.unstripped 的 sha256 是 `527a68525fc307a3a3bc576e38ecf7fe164a6edc13b4ee9973037ec4dde59517`，prelinkedkernel 是 `aed79161a897a5212adb88c1561387aa3d3c85e76aa56c2130312bdccf755a30`。
  - 这个 KC 还没有启动过。6.8 和修复第 1 轮的冒烟启动，用的都是 6.6 的 KC `9cc14e6f…`。
- **补丁号的引用跟着改**：
  - 重新编号后，文档和代码注释里引用的 0040–0069 指向别的补丁，`docs/debugging.md`、`docs/current-issues.md`、`gpu/dxg/README.md` 里的补丁文件路径也会悬空。
  - 下列文件里的引用都逐个核对过（都是 hosted 补丁号，且与补丁内容相符），再按 0040–0048 → 减 1、0050–0069 → 减 2 改写，共 62 处：`ROADMAP.md`、`docs/current-issues.md`、`docs/debugging.md`、`docs/usage.md`、`gpu/dxg/README.md`、`host/fb.c`、`kexts/BeringiaFramebuffer/BeringiaFramebuffer.cpp`、`kexts/BeringiaFramebuffer/README.md`、`loader/cpustats.c`、`loader/hostcalls.c`、`tools/perf/chrome-set.sh`、`tools/perf/hcstats.py`。
  - 例外是 `docs/adr/0008-remote-metal-device.md` 的 “patch 0061”（写回帧缓冲）。它原本就过时了：按旧编号，写回帧缓冲是 0063。重新编号后它恰好成了 0061，所以不改。
  - `docs/research/`、`docs/audit/`、计划文件里的补丁号是历史记录，不改。补丁文件自身的说明文字（来自 XNU 提交）也不改。
  - 0039/0049 在 `docs/adr/0011-apfs-container-image.md` 里的提法，留给 Task 8。

**全套测试**（`t5-f1-suite.txt`）：`Ran 149 tests … OK`。比修复前多 6 个：test_golden_check 5 个，XNU 守卫 1 个。

**其他检查**：

- shellcheck：`disk-copy.sh`、`boot.sh`、`chrome-desktop.sh` 去掉行号之后与 HEAD 相同，`scripts/ci/shellcheck.sh` 的 rc 为 0；
- 本文 DANGLING 0；`tests/README.md`、`tools/disk/README.md` 与 main 上的数目相同；`docs/usage.md` 见 6.9。

### 6.11 修复第 2 轮

复审确认第 1 轮的 8 项都已改好，RF12 的做法也成立：patch-id、两个引用、重新构建，以及 `reset --keep` 是安全的。本轮的改动：

1. **撤掉 `scripts/run/boot.sh` 对 `BERINGIA_DISK` 的检查（`bcb616d`）。**
   - 它拒绝任何没有 Preboot 卷的盘，不只是 golden。这样会挡住文档里写的恢复 ramdisk 启动：`docs/debugging.md` 和 `kexts/BeringiaDisk/README.md` 都写了 `BERINGIA_DISK=…/x86_64SURamDisk.dmg`。
   - 它的注释把“这样的盘启动不了”当作事实，其实未核实。
   - 检查只留在 golden 变成 run 盘的地方：`scripts/run/disk-copy.sh:46-50`。experiment.sh 和 boot.sh 从 golden 做盘都经过它。
   - apfs-volumes.py 和 `test_golden_check.py` 的说明跟着改。boot.sh 的文件头本来就没有写这项检查。
   - 现在 boot.sh 与 main 的差别，只剩 Task 4 改的 `BERINGIA_GOLDEN` 说明。
2. **提交标题按 `type(scope):` 改写。** 分支没有推送过，在 rebase 里改，正文不动：
   - 04581fd 改为 `docs(xnu): hosted patch numbers follow the re-exported series in docs and comments`，现为 `8543fbd`；
   - e9976a4 改为 `docs(tests,research): mds with a share mounted cited from the 2026-12-03 container run; research §6 fix round 1`，现为 `1f768d0`。
3. **冒烟 run 的树带未提交的改动。** 已写进 6.10 第 1 项：run `20261207-113130` 的 `beringia_rev=378e8a9-dirty`，未提交的部分不涉及可执行代码。
4. **ADR 0011 和 plan.md 里的 “patch 0039/0049”（`ae7049c`）。** 重新编号之后，0039 是 core-dump 那个补丁，0049 是启动从 CPU 那个补丁。
   - `docs/adr/0011-apfs-container-image.md` 的 stopgap 表、构建步骤 5、阶段 2 和 3，以及 `docs/plan.md` 的 stopgap 一行，改称“Preboot-hide 补丁（原 hosted 0039/0049，root-fix Task 5 删除）”。
   - ADR 0011 里其余的旧说法（每次 run 的 framework-links、app-cryptex）仍留给 Task 8。
5. **`docs/current-issues.md` 的 mds 一行（`ae7049c`）。**
   - 改写为：单卷镜像上的证据照留；`KNOWN mds-crash-loop` 已从 e2e 删掉；`tools/disk/build-container.sh` 已在仓库里。
   - 引用 2026-12-03 容器的作业日志（image-t22-validate7c-290105）：挂着共享时 `mds crash reports: 0`、`MDSDiskStorePolicy.m:608 assertions: 0`，mds 一直是 pid 95。
   - 现在的 golden 挂着共享时怎样，未核实，归 Task 7。
6. **`OWN_GOLDEN` 也认 Python 的写法（`b45d312`）。**
   - 新加两项：dict 里的 `"BERINGIA_GOLDEN":`（例如交给 subprocess 的 env），以及元素赋值 `["BERINGIA_GOLDEN"] =`（不含 `==`）。
   - 取值（`env["BERINGIA_GOLDEN"]`、`.get("BERINGIA_GOLDEN")`）和比较不算。
   - 第 1 轮的正则对 3 条新样例都没有命中（`t5-f2-own-golden-red.txt`）。样例表加了这 3 条，以及 3 条取值和比较。
   - `tests/tools/test_golden_check.py` 故意交给 disk-copy.sh 一个假的 golden，看它被拒绝，所以按文件名排除。

## 7. Task 6：`CSR_ALLOW_UNRESTRICTED_FS` 能不能去掉

问题：loader 设 `csrActiveConfig = 0x6f`（`loader/boot.c:475`；本任务之前在 `:469`），其中的 `CSR_ALLOW_UNRESTRICTED_FS`（0x2）是不是容器镜像上也必需。按计划先读源码、写下预测，再查镜像上的标志，最后用 0x6d 跑一次 e2e，按判读表下结论。

### 7.1 源码：SIP 在哪里要求 `SF_RESTRICTED`

XNU 源码均指 `/home/solar/w/xnu-recover`（分支 beringia-hosted，提交 6785437）。作业的日志在 `/home/solar/beringia-work/runq/logs/`，文件名是作业的提交时间加名字。

**x86 上 SIP 配置从哪里来。**

- loader 在 boot_args 里置 `kBootArgsFlagCSRActiveConfig`（`pexpert/pexpert/i386/boot.h:142`），并写 `csrActiveConfig`（`:192`）。
- `bsd/kern/kern_csr.c:296-297`：有这个标志时，配置就是 `csrActiveConfig & CSR_VALID_FLAGS`。
- `bsd/kern/kern_csr.c:328`：`csr_check(mask)` 在 `(config & mask) != mask` 时返回 `EPERM`。
- `CSR_ALLOW_UNRESTRICTED_FS` 是 `1 << 1`（`bsd/sys/csr.h:43`）。0x6d 与 0x6f 只差这一位，所以 0x6d 下 `csr_check(CSR_ALLOW_UNRESTRICTED_FS)` 由 0 变成 `EPERM`，其余各位不变。

**shared region 映射 dyld shared cache 时的检查**（`bsd/vm/vm_unix.c:1152` `shared_region_map_and_slide_setup`，对每个 cache 文件依次做）：

1. 属主必须是 uid 0（`:1403-1429`）。之前那段 trust cache 的捷径只在 `__arm64__` 上编译，x86 没有。
2. `:1436-1469`：`csr_check(CSR_ALLOW_UNRESTRICTED_FS) != 0`，也就是 SIP 的文件系统保护开着时，取文件的 `va_flags`；`:1453` 不含 `SF_RESTRICTED`（0x00080000，`bsd/sys/stat.h:502`）就返回 `EPERM`，并打印 `shared_region: … map(…:'<文件名>'), vnode is not SIP-protected.`（`:1461`）。
3. `:1504-1542`：文件必须在 `scdir_path` 列出的目录里。x86_64 上 `scdir_enforce = 1`（`:518-519`），目录是 `/System/Library/dyld/`、`/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld`、`/System/Cryptexes/OS/System/Library/dyld`（`:524-529`）。这一项与 SIP 无关。

这些拒绝经 `SHARED_REGION_TRACE_ERROR` 走 `printf`（`osfmk/vm/vm_shared_region.h:67-78`）。默认级别就是 ERROR（`osfmk/vm/vm_shared_region.c:177`），所以拒绝会出现在 run 的 `console.log` 里。

**XNU 里其他看这一位的地方**（0x6d 时也一起变）：

| 位置 | 0x6d 时的变化 |
|---|---|
| `libkern/c++/OSKext.cpp:13558-13579`（`loadKCFileSet`，调用处 `:13271` Pageable KC、`:13376` Aux KC） | 映射的 KC 文件必须有 `SF_RESTRICTED`，否则 `Path to KC '…' is not SIP-protected` |
| `osfmk/kern/ipc_tt.c:3893-3897` `SIP_is_enabled()`，用在 `:3915` | 对启用 `IPC_POLICY_ENHANCED_V1` 的任务，拒绝暴露受保护端口、又不是 identity-protected behavior 的 exception port |
| `osfmk/ipc/mach_port.c:2517-2521` | 只多一次 guard exception 遥测 |
| `bsd/vm/vm_unix.c:555-563` | `vm.enforce_shared_cache_dir` 不能再改 |
| `iokit/Kernel/IOPlatformExpert.cpp:141-143` | 启动参数 `dart=0` 不再生效（x86 用不到） |

**XNU 之外。** Sandbox.kext（rootless）、AMFI 和 dyld 也会读 SIP 配置，但 ghidra-dump 的 30 个组件（`/home/solar/beringia-work/analysis/ghidra-dump/`）里没有它们。所以 dyld 拿到 `EPERM` 之后怎么做、Sandbox 在 0x6d 下多保护哪些路径，未核实。

**旧记录。** `docs/research/m5-userspace-bringup.md:151` 记过 2026-11-27 的一次：`csrActiveConfig` 没有生效（等于全部 SIP 都开），launchd 出现 `vnode is not SIP-protected`，随后 `Library not loaded: /usr/lib/libobjc.A.dylib`。那次的原始日志没有找；它只是先前的说法，未核实。

### 7.2 预测（实验前写下）

- 镜像上：`tools/disk/build-container.sh` 只给 System 卷上 `/usr/share/firmlinks` 的 18 个目录设 BSD 标志（`:159-170` 选值，`:228-235` 写入）。其中 5 个带 `SF_RESTRICTED`（`0x00880000`，`:165`）。其余文件都是经 linux-apfs-rw 拷进去的，而它只映射 immutable、append、nodump 三个标志（`tools/disk/apfs-inode-flags.py` 的说明）。所以预测 dyld shared cache 的各个文件都没有 `SF_RESTRICTED`。
- 0x6d 的启动：launchd 第一次映射 shared cache 时，在 `vm_unix.c:1453` 被拒，`console.log` 里出现 `vnode is not SIP-protected`；launchd 没有 cache 就加载不了系统库而退出，XNU panic，桌面不出现。对应判读表第 2 行。
- dyld 拿到 `EPERM` 之后不退回私有映射、而是失败：这一点读不到源码，是推断，依据只有 7.1 的旧记录。

### 7.3 Step 1：镜像上的标志

**rescue 版 ADR 0011 怎么说**（`git show rescue/image-20261206/wip:docs/adr/0011-apfs-container-image.md`）：

- 第 26 行把 0x6f 列为单卷镜像的 stopgap：卷上没有 sealed System 那样的 SIP 标志，shared region 因此拒绝 dyld cache。
- 第 188-190 行：容器上仍保留 0x6f，因为文件还是在 Linux 上写的，没有 SIP 标志；在 OTA 设标志的地方设 `SF_RESTRICTED` 是以后的事。
- 第 298 行（阶段 3）：“`CSR_ALLOW_UNRESTRICTED_FS` if the SIP flags can be set”。

这些都是先前的说法，下面逐项核对。

**`build-container.sh` 在哪里设 BSD 标志。** 只有两处，都只针对 System 卷（vol 0）上 `/usr/share/firmlinks` 列出的 18 个目录：

- `tools/disk/build-container.sh:159-170` 按路径选值；
- `:228-235` 交给 `tools/disk/apfs-inode-flags.py` 写进卸载后的镜像。

其中 5 个目录（`:163-165`）的值是 `0x00880000`，含 `SF_RESTRICTED`。镜像里别的文件都没有设过 BSD 标志。

**读法。**

- `tools/disk/apfs-inode-flags.py` 没有读取模式（`:108-139` 只写），所以写了一个临时脚本 `read-flags.py`。它放在 r0 的 SDD 工作区，不进仓库。
- 它借用 apfs-inode-flags.py 的 `find_inode`，以 `rb` 打开镜像，读出 `j_inode_val_t` 的 `bsd_flags`（偏移 68）、属主（72/76）和 mode（80）。
- inode 号来自 `container-mount.sh -o ro` 下的 `stat`，卷号来自 `findmnt` 的 `vol=`。
- 对照组：另外 bind 一次 vol 0 的根（不带子挂载），读两个 firmlink 目录本身。

作业 `rootfix-t6-prep2-8486`（`--slot whole`；它补跑作业 `rootfix-t6-prep-9396` 没跑完的部分，见 7.4）：

- golden：`/home/solar/beringia-work/assets/25A353/system.container.img`，`chattr +i`，sha256 `cf8657a992dad96ecb54959a66e1e2cf8d122553ffdb53982194648c1dffe1b2`，与 Task 3 记录的相同。
- dyld shared cache 在 System 卷的 `/System/Library/dyld/`，共 9 个文件，在 `scdir_path` 的第一个目录里。
- Preboot 卷的 `Cryptexes/` 下只有 `App`，没有 `OS`。`/System/Cryptexes/OS` 是指向 `../../System/Volumes/Preboot/Cryptexes/OS` 的符号链接，目标不存在。OS cryptex 在源镜像里已经并进 System 卷。

| 卷 | inode | 路径 | bsd_flags | SF_RESTRICTED | 属主 |
|---|---|---|---|---|---|
| 0 | 0xfffffff00068fd5 | `/System/Library/dyld/dyld_shared_cache_x86_64h` | 0x00000000 | 无 | 0:0 |
| 0 | 0xfffffff00068fd6–…fdb | 同目录 `.01`–`.06`（6 个） | 均为 0x00000000 | 无 | 0:0 |
| 0 | 0xfffffff00068fdc、…fdd | 同目录 `.atlas`、`.map` | 0x00000000 | 无 | 0:0 |
| 0 | 0xfffffff000059f5 | `/System/Library/Assets`（对照） | 0x00880000（SF_RESTRICTED\|SF_FIRMLINK） | 有 | 0:0 |
| 0 | 0xfffffff00000019 | `/Applications`（对照） | 0x00900000（SF_NOUNLINK\|SF_FIRMLINK） | 无 | 0:80 |

两个对照与 `build-container.sh:165`、`:168` 写入的值一致，说明读法是对的。dyld cache 的文件属主是 0，过得了 `vm_unix.c:1403-1427`，但都没有 `SF_RESTRICTED`。与 7.2 的预测相同。

### 7.4 Step 2：实验

**做法。** 在 pid 1 第一次映射 shared cache 之前能起作用的条件，两次 run 都相同：golden、KC 的字节、host 模块、SSH key 和共享；loader 只差一条指令（见下面的核对）。不同的有两处，都只可能在那之后起作用：

- macOS 侧的工具（cgprobe、beringia-chand 等）来自两个构建根，没有逐字节比对；
- `meta.txt` 的 `xnu_src` 与 `xnu_rev`：基线是 `/home/solar/w/xnu-recover`、`xnu-12377.1.9-71-g6785437`；实验的 local.env 把 XNU 源码目录指到本树构建根旁一个不存在的目录（防止误跑 prepare.sh），所以记为 `unknown`。KC 的字节相同。


| | 基线 | 实验 |
|---|---|---|
| 作业 | `rootfix-t6-base-5428` | `rootfix-t6-exp-5450` |
| 树 | gpu-main（`841361d`，有别人未提交的 `host/cpu.c`） | `/home/solar/wt/tmp-rootfix6`（`841361d`，只改了 `loader/boot.c:469`） |
| `csrActiveConfig` | 0x6f | 0x6d |
| loader 模块 | gpu-main 树里构建好的 beringia_xnu.ko（sha256 `a3daebc1…`） | 本树构建（`f6993a57…`） |
| host 模块 | `3eb091ab…` | 同一文件，从 gpu-main 复制（连同 `Module.symvers`），逐字节相同 |
| KC | `kernel_sha256=5f4c72fc…`，即合入时的 KC（main 的 XNU）。gpu-main 自己的 KC 那时已被 wedge 计划重建（`be08f6f9…`，带它未提交的补丁），所以两次都用 `BERINGIA_KERNEL` 指向固定在 `/home/solar/beringia-work/wt/tmp-rootfix6/build/kc/` 的一份拷贝 | 同左 |
| golden、SSH key、共享 | 新容器；`/home/solar/beringia-work/keys/e2e_ed25519`；默认的 Windows Desktop | 同左 |

**loader 的核对**（作业 `rootfix-t6-prep-9396` 的日志）：

- 本树先按 main 原样（0x6f）构建，`objdump -d` 与 gpu-main 树里的 beringia_xnu.ko 对比：0 行不同。
- 再改成 0x6d 构建，与 0x6f 的构建只差一条指令：`movl $0x6f,0x498(%rbx)` → `movl $0x6d,0x498(%rbx)`。
- 这个作业在这之后因为 `diff` 的退出码 1 碰上 `set -e` 停了（rc=1）。剩下的步骤（工具构建、7.3 的读取）由作业 `prep2-8486` 补跑，它没有再碰 loader。

两次 run 都用 `--slot whole`，命令是 `env BERINGIA_NO_BUILD=1 tests/e2e/chrome-desktop.sh`。作业开始时 C: 分别剩 67 GiB、49 GiB。

**基线**：run `20261207-123444`，`e2e/result.txt` 原文：

```
e2e run 20261207-123444, https://www.baidu.com, 2026-12-07T12:42:52+09:00, tree 0d4da7a
PASS xnu-running                state running
PASS vmbus-off-hosted-cpus      moved: 18:1->0 19:2->5 20:3->6 21:4->7 10:2->8 11:3->9 12:4->10 9:1->11
PASS macos-dhcp-lease           192.168.77.42
PASS ssh-into-macos             Darwin 25.0.0, macOS 26.0 (25A353)
PASS beringia-exec              Darwin 25.0.0; stdin and exit status 3 through the channel
PASS ssh-password-refused       beringia@192.168.77.42: Permission denied (publickey).
PASS windows-share              /Volumes/Desktop = /mnt/c/Users/solar/Desktop both ways; read 33.6 MB/s write 31.0 MB/s
PASS desktop-drawn              13723 colours
PASS dock-icons                 4535 colours in the Dock's strip
PASS chrome-takes-typing        0.262 of the area under the address bar changed
PASS chrome-file-menu           1.000 of the menu's area changed
PASS chrome-share-submenu       1.000 of the submenu's area changed
PASS chrome-scrolls             1.000 of the page changed scrolling down, 0.000 differs back at the top
PASS safari-loads-page          0.999 of the middle changed; its script ran: Safari/605.1.15
PASS apps-open                  windows: Notes, Calculator, TextEdit, System Settings
PASS clean-halt                 XNU shut down and halted (launchd's path)
PASS modules-unloaded           beringia_xnu and beringia_host
PASS linux-log-clean            dmesg after the shutdown
PASS desktop-services-stable    crashes/throttled: iconservicesagent 0/0, windowserver 0/0, com.apple.dock 0/0, com.apple.finder 0/0
PASS no-bluetooth-spin          315 failed lookups of com.apple.server.bluetooth.general.xpc (WindowServer 314, corespeechd 1)
SKIP crash-reports              none
PASS chrome-requested-url       www.baidu.com in Chrome's log
PASS no-crash-loops             no process with 3 or more crash reports
passed 22, failed 0 (/mnt/c/Users/solar/xnu-work/runs/20261207-123444/e2e/result.txt)
```

- 第一行的 `tree 0d4da7a` 是 e2e 开始那一刻 gpu-main 的 HEAD（wedge 计划在 run 进行中提交了 `0d4da7a`）。启动时的树以 `meta.txt` 为准：`beringia_rev=841361d-dirty`。所用模块的 sha256 见上表，在作业开始时记下。
- 这是第一次带 SSH key、挂着共享跑容器 golden。它的统一日志里 `MDSDiskStorePolicy.m:608` 出现 0 次（`zgrep -c`，`macos-logs/unifiedlog.jsonl.gz`）。这一点供 Task 7 参考，不替代 Task 7 的检查。

**实验**：run `20261207-124923`，`e2e/result.txt` 原文：

```
e2e run 20261207-124923, https://www.baidu.com, 2026-12-07T12:49:33+09:00, tree 841361d
FAIL xnu-running                state halted
PASS vmbus-off-hosted-cpus      moved: none recorded
FAIL macos-dhcp-lease           no lease given during this run in /run/beringia/dnsmasq.leases
FAIL ssh-into-macos             no address for macOS
FAIL beringia-exec              uname rc 255 (beringia: macOS's end of the channel did not answer in 60 s (is the run up and beringia-chand running? --wait SECS waits longer)); stdin rc 255 'beringia: macOS's end of the channel did not answer in 60 s (is the run up and beringia-chand running? --wait SECS waits longer)'; 'exit 3' gave 255
SKIP ssh-password-refused       needs BERINGIA_SSH_KEY and an address
SKIP windows-share              needs BERINGIA_SSH_KEY and an address
FAIL desktop-drawn              6 colours
FAIL dock-icons                 1 colours in the Dock's strip
FAIL chrome-takes-typing        0.000 of the area under the address bar changed
FAIL chrome-file-menu           0.000 of the menu's area changed
FAIL chrome-share-submenu       0.000 of the submenu's area changed: is Chrome hung?
FAIL chrome-scrolls             0.000 of the page changed scrolling down, 0.000 differs back at the top
SKIP safari-loads-page          needs BERINGIA_SSH_KEY and an address
SKIP apps-open                  needs BERINGIA_SSH_KEY and an address
PASS clean-halt                 XNU shut down and halted (launchd's path)
PASS modules-unloaded           beringia_xnu and beringia_host
PASS linux-log-clean            dmesg after the shutdown
SKIP desktop-services-stable    no decoded unified log (BERINGIA_UNIFIEDLOG; see /mnt/c/Users/solar/xnu-work/runs/20261207-124923/e2e/harvest.txt)
SKIP no-bluetooth-spin          no decoded unified log
SKIP crash-reports              none
FAIL chrome-requested-url       no request for www.baidu.com in Chrome's log (/mnt/c/Users/solar/xnu-work/runs/20261207-124923/e2e/chrome-log.txt)
PASS no-crash-loops             no process with 3 or more crash reports
passed 5, failed 11 (/mnt/c/Users/solar/xnu-work/runs/20261207-124923/e2e/result.txt)
```

**原因在 `console.log` 里**（run `20261207-124923`，第 4247-4261 行，节选）：

```
[  932.146220] beringia: xnu1: shared_region: 0xdea1fdb747703e69 [1(launchd)] map(0xdea1fdbc14635159:'dyld_shared_cache_x86_64h'), vnode is not SIP-protected.
[  932.147910] beringia: xnu1: dyld cache '(null)' not loaded: syscall to map cache into shared region failed
[  932.150795] beringia: xnu1: Library not loaded: /usr/lib/libobjc.A.dylib
[  932.151266] beringia: xnu1:   Referenced from: <2091F16A-B56F-38E8-BB5E-EE83CAE8435C> /sbin/launchd
[  932.151893] beringia: xnu1:   Reason: tried: '/usr/lib/libobjc.A.dylib' (no such file, no dyld cache)
[  932.152588] beringia: xnu1: pid 1 exited -- exit reason namespace 6 subcode 0x1, description Library not loaded: /usr/lib/libobjc.A.dylib
[  932.154819] beringia: xnu1: BERINGIA panic: initproc failed to start -- exit reason namespace 6 subcode 0x1 description: Library not loaded: /usr/lib/libobjc.A.dylib
[  932.157188] beringia: xnu1: panic(cpu 1 caller 0xffffff802095aff3):  initproc failed to start -- exit reason namespace 6 subcode 0x1 description: Library not loaded: /usr/lib/libobjc.A.dylib
```

- 被拒的是 shared cache 的主文件，消息就是 `vm_unix.c:1461` 那一行。
- dyld 没有退回私有映射：`dyld cache '(null)' not loaded`。launchd 随后找不到 libobjc，退出，XNU panic。
- 同一位置上，基线的 `console.log` 只有 `check_np` 和 libignition 打开 `/System/Library/dyld` 的行，没有 `not SIP-protected`。
- 不是磁盘或 IO 的问题：作业开始时 C: 剩 49 GiB，diskwatch 在 12:53:59 记 C: 53.4G。两份 dmesg（`dmesg.txt`、`dmesg-stop.txt`）里 I/O error、ENOSPC 一类的行为 0，`linux-log-clean` 是 PASS。12:43 之后 C: 掉到 2 GiB 的事发生在这次 run 结束（12:53）之后。
- 统一日志没有解出来（`harvest.txt`：`unifiedlog_iterator failed`）。launchd 在写出任何日志之前就退出了，结论不依赖它。

### 7.5 Step 3：判读

| 观测 | 判读表的哪一行 | 判读 |
|---|---|---|
| 0x6d：无法启动；console 里有 shared region 的拒绝 `vnode is not SIP-protected`（run `20261207-124923`）。0x6f 在同一镜像、同一 key、同一 KC 上 22 PASS（run `20261207-123444`） | 第 2 行 | 镜像缺少 SIP 标志 |

与 7.2 的预测一致。

### 7.6 处理

按第 2 行：

- 保留 0x6f。`loader/boot.c` 的注释改为写明原因与证据：上面的源码位置、两个 run id，以及本节。
- 旧注释说 0x6f 是“除 `CSR_ALLOW_APPLE_INTERNAL` 外的每个 `CSR_ALLOW_*` 位”，这不对：bit 7-12 都不在里面。0x6f 是 `csrutil disable` 设的 `CSR_DISABLE_FLAGS`（`bsd/sys/csr.h:74`，0x7f）去掉 0x10。注释一并改正。
- `docs/current-issues.md` 加一行未决问题：“构建时设置 SIP 标志”。
- `docs/plan.md` 的 stopgap 表里，`CSR_ALLOW_UNRESTRICTED_FS` 的替代办法原写“a real APFS container (P3)”，改为“镜像带上 SIP 标志”，并注明光有容器不够。

**后续计划（未立项）要回答的事：**

1. 哪些文件需要 `SF_RESTRICTED`。这次只证实了 dyld shared cache 的主文件会被拒。`.01`–`.06` 也没有这个标志，按 `vm_unix.c` 的逐文件检查同样会被拒，但没有实际观测到。
2. OTA 在哪里记录每个文件的标志。ADR 0011 提到 `firmlinks_payload` 带 FLG，整个 payload 是否也有，未核实。
3. 0x2 去掉之后，launchd 之后的各步会不会遇到别的 SIP 检查：Sandbox 的 rootless、AMFI，以及 Pageable/Aux KC（`OSKext.cpp:13558-13579`）。都未核实。
   - 基线 run 里，Pageable KC 在 SIP 检查之前就失败了：`console.log:6241-6242`，`Could not get memory control object for file /System/Library/KernelCollections/SystemKernelExtensions.kc.development`，返回 -603947003。
4. 设标志用 `tools/disk/apfs-inode-flags.py` 的第一种写法就够（按 inode 逐个 OR），build-container.sh 已经这样给 firmlink 目录设过。

## 8. Task 7：所有入口在新镜像上的验证

### 8.1 做法

- **树**：worktree `/home/solar/wt/tmp-rootfix7`，分支 `tmp/rootfix-t7`，从 main `0189bc9`（含托管 CPU 卡死计划 Task 3d 的 host call NMI 改动）起。验证用的提交是 `c5239f3`，即 main 加上本任务的三个修复（8.2、8.7）。
- **隔离**：gpu-main 的构建根里有 Task 3d 的实验内核，所以本任务全部从这个 worktree 自己构建，构建根是 `/home/solar/beringia-work/wt/tmp-rootfix7/build`。local.env 从 gpu-main 复制，改了三行：`BERINGIA_BUILD` 和 `BERINGIA_KERNEL` 指向本构建根；`BERINGIA_XNU_SRC` 指向本构建根旁自己的 XNU 克隆。原因是 `prepare.sh` 会在源码目录里重置 `beringia` 分支（`scripts/xnu/prepare.sh:33`），不能碰共享的 `/home/solar/w/xnu-recover`。共享的 golden 没有改。
- **构建 A**（作业 `rootfix-t7-build-a-82551`，`0189bc9`，rc=0）：
  - `prepare.sh`：71 个补丁，克隆来源是 `XNU_GIT=/home/solar/w/xnu-recover`；
  - XNU：`kernel.development.unstripped` 的 sha256 是 `e5c84721…`；
  - KC（`build-full.sh`）：`dcec1456…`；
  - 两个实例的 host 模块与 loader：`beringia_host.ko` `cab33b7f…`，`beringia_xnu.ko` `79014560…`；
  - macOS 侧工具、beringia-chand、viewer、fbperf。
  - XNU 里 `beringia_hide_preboot` 字符串数为 0。
- **构建 B**（作业 `rootfix-t7-build-b2-162398`，`c5239f3`，rc=0；按裁定 RF-6b-2 重建共享 GPU 产物）：
  - 先建 P1 默认用的 `remote-client-perf`，做法照 `docs/superpowers/plans/2026-12-06-readback-cost-runs.md:141`；
  - 再跑 `scripts/build/artifacts.sh --gate p1-gpu`，按依赖顺序建 macos、cpu-bundle、remote-client、m2v-bridge、gpud，各自写 manifest；
  - `check_artifacts.py --gate p1-gpu`：`OK 4 artifacts`。
  - 第一次尝试（作业 `rootfix-t7-build-b-158542`）在 m2v-bridge 停下：`cargo: command not found`。runuser 起的环境里没有 rustup 的 PATH；作业补上 `$HOME/.cargo/bin` 后重跑。
- 所有 run 都用 `--slot whole`，cwd 是本 worktree，golden 是 env.sh 的默认值 `system.container.img`，KC 是 `dcec1456…`（每个 run 的 `meta.txt` 都记了 `golden=` 和 `kernel_sha256=`）。

### 8.2 判读之前先修的测试缺陷：panic 也算 clean-halt

**问题。** run `20261207-124923` 在启动时 panic 了（`initproc failed to start … Library not loaded: /usr/lib/libobjc.A.dylib`），它的 `e2e/result.txt` 却是 `PASS clean-halt  XNU shut down and halted (launchd's path)`。原因有两层：

- panic 也会把 loader 的状态置为 `halted`（`loader/hostcalls.c:520-523`，`BERINGIA_CALL_PANIC`）。stop.sh 请求关机后马上看到 `halted`，就打印“shut down and halted (launchd's path)”（`0189bc9` 的 `scripts/run/stop.sh:55-65`）。
- `tests/e2e/chrome-desktop.sh:317`、`tests/gpu/joint.sh:405` 只看 stop.sh 的这一行。

**修复**（`f58bcd9`）：

- `scripts/lib/env.sh` 加 `beringia_panicked [LOG]`。它在本实例前缀下、本 run 的开始标记之后找 loader 的 `XNU PANIC` 行；开始标记由 boot.sh 写入。LOG 可以是 dmesg，也可以是保存下来的 console 副本，CR 行尾也认。
- stop.sh 只有在“请求之后停下、并且没有 panic”时才说 “shut down and halted”。panic 报 “XNU panicked”；请求之前就已停下的报 “had halted before the shutdown request”。
- 两处 clean-halt 检查先问 `beringia_panicked`。chrome-desktop.sh 在 stop.sh 之后立刻保存内核日志（`e2e/dmesg-after-stop.txt`），用它来判断。experiment.sh 与 remote-run.sh 的 `--wait` 原来各写一份 grep，现在都改用这个函数。
- 测试 `tests/tools/test_halt_report.py`，10 个用例全部通过：
  - 函数本身：用构造的日志行，覆盖本 run 的 panic、上一个 run 的 panic、另一个实例的 panic、CR 行尾、没有开始标记；
  - 守卫：每个 clean-halt 检查和 stop.sh 都调用了这个函数。

**用真实 run 的文件复核**（`t7/halt-test.sh`，改前与改后的判读用同一组文件）：

| run | 改前 | 改后 |
|---|---|---|
| `20261207-124923`（启动时 panic） | `PASS clean-halt XNU shut down and halted (launchd's path)` | `FAIL clean-halt XNU panicked: [  932.157188] beringia: xnu1: panic(cpu 1 caller 0xffffff802095aff3):  initproc failed to start -- exit reason namespace 6 subcode 0x1 description: Library not loaded: /usr/lib/libobjc.A.dylib` |
| `20261207-123444`（Task 6 基线） | PASS | PASS |
| `20261207-012709`（基线） | PASS | PASS |

这三个 run 的 `dmesg-after-stop.txt`（约 260 KiB，即内核日志环形缓冲区的大小）里都没有开始标记，标记只在 `console.log` 里。没有标记时，函数检查整个缓冲区。标记已被挤出，说明更早的 run 的行也已被挤出，所以检查整个缓冲区不会误算到别的 run。

### 8.3 Step 2：完整 e2e

作业 `rootfix-t7-e2e-167146`，run `20261207-203058`，命令 `env BERINGIA_NO_BUILD=1 tests/e2e/chrome-desktop.sh`。带 SSH key `/home/solar/beringia-work/keys/e2e_ed25519`，并挂上默认的 Windows 共享（`/Volumes/Desktop`）。rc=0。

`e2e/result.txt` 原文：

```
e2e run 20261207-203058, https://www.baidu.com, 2026-12-07T20:39:03+09:00, tree c5239f3
PASS xnu-running                state running
PASS vmbus-off-hosted-cpus      moved: none recorded
PASS macos-dhcp-lease           192.168.77.42
PASS ssh-into-macos             Darwin 25.0.0, macOS 26.0 (25A353)
PASS beringia-exec              Darwin 25.0.0; stdin and exit status 3 through the channel
PASS ssh-password-refused       beringia@192.168.77.42: Permission denied (publickey).
PASS windows-share              /Volumes/Desktop = /mnt/c/Users/solar/Desktop both ways; read 33.0 MB/s write 22.3 MB/s
PASS desktop-drawn              13685 colours
PASS dock-icons                 4537 colours in the Dock's strip
PASS chrome-takes-typing        0.262 of the area under the address bar changed
PASS chrome-file-menu           1.000 of the menu's area changed
PASS chrome-share-submenu       0.999 of the submenu's area changed
PASS chrome-scrolls             1.000 of the page changed scrolling down, 0.000 differs back at the top
PASS safari-loads-page          0.999 of the middle changed; its script ran: Safari/605.1.15
PASS apps-open                  windows: Notes, Calculator, TextEdit, System Settings
PASS clean-halt                 XNU shut down and halted (launchd's path)
PASS modules-unloaded           beringia_xnu and beringia_host
PASS linux-log-clean            dmesg after the shutdown
PASS desktop-services-stable    crashes/throttled: iconservicesagent 0/0, windowserver 0/0, com.apple.dock 0/0, com.apple.finder 0/0
PASS no-bluetooth-spin          325 failed lookups of com.apple.server.bluetooth.general.xpc (WindowServer 324, corespeechd 1)
SKIP crash-reports              none
PASS chrome-requested-url       www.baidu.com in Chrome's log
PASS no-crash-loops             no process with 3 or more crash reports
passed 22, failed 0 (/mnt/c/Users/solar/xnu-work/runs/20261207-203058/e2e/result.txt)
```

- `KNOWN` 行：0。
- 统一日志：`MDSDiskStorePolicy.m:608` 出现 0 次（`zgrep -c`），`Couldn't create MDSDisk` 0 次。mds 从启动到关机一直是 pid 95，统一日志里 launchd 没有记 mds 退出；没有 mds 的崩溃报告。
- `meta.txt`：`golden=/home/solar/beringia-work/assets/25A353/system.container.img`，`kernel_sha256=dcec1456…`，`beringia_rev=c5239f3`。
- 本 run 的 console.log 里没有 panic（`beringia_panicked`）。
- DiagnosticReports 里有 `shutdown_stall_….shutdownStall`、`STExtractionService.privileged_….diag` 和 `Analytics-Census`。基线 `012709` 和容器上的 run `123444`、`105547`、`121012` 也都有 shutdownStall，所以它不是本次新出现的。

### 8.4 Step 3：P1

作业 `rootfix-t7-p1-167168`，run `20261207-204257`（P1 证据 `/home/solar/beringia-work/p1/evidence-20261207-204257`，包装证据 `/home/solar/beringia-work/evidence/image-root-fix/t7-p1-20261207-204257`）。命令是 `bash scripts/run/p1/run-p1.sh`，用默认参数，门控为默认的 `p1-gpu`，没有设 `P1_GATE=`。另加了 `BERINGIA_VIEWER_DUMP`，每 30 s 存一帧。

- **门控**：`meta.txt` 记 `gate=p1-gpu`、`commit=c5239f34…`、`git_dirty=0`，`artifacts=` 列了 macos、cpu-bundle、remote-client、m2v-bridge、gpud 的 manifest 哈希。run-p1.sh 退出码为 0。
- **桌面**：viewer dump 有 11 帧。第 11 帧（20:48:41，P1 的探针阶段结束之后）是完整的桌面：墙纸、Finder 菜单栏、小组件，以及 Dock。第 6 帧（20:46:10，探针阶段中）有菜单栏、redwindow，没有墙纸和 Dock，与 Task 6b 的帧相同。framebuffer 截图停在开机画面（裁定 RF-6b-3）。
- **present**（裁定 RF-6b-3 的三项）：
  - gpud：`FRAME … sent=3056 answers=3056 shown=3056`，结束时 `ring 1 (display): 3060 sent, 3060 answers, 3060 shown, 0 unknown, 0 dropped`；
  - viewer：`3336 frames in 335.3 s: 9.9 fps`；
  - capture-probe：A 阶段 `frames=574 … avg_fps=9.4`，B 阶段 `frames=684 … avg_fps=11.4`；两次都是 `TCC preflight=1`；`tccd_restarted=1`。
- **Safari**（ssh，密码登录，与 run-p1.sh 的 ssh_run 相同）：`safari: test -x ok`。`/Applications/Safari.app -> ../System/Applications/Safari.app`。
- **Dock**：Dock 在运行（pid 424）。它的 persistent-apps 里 Safari 的路径是 `/System/Cryptexes/App/System/Applications/Safari.app`，`/System/Cryptexes/App -> ../../System/Volumes/Preboot/Cryptexes/App`。第 11 帧里 Dock 的 Safari 是指南针图标，不是“?”。
- WindowServer 只有 pid 138 一个进程，已运行 3 分钟，没有重启；它开了 ring（`AGXDISC: 138 WindowServer ring #1 ring 0 open`）；崩溃报告只有 Analytics-Census 和 shutdownStall。
- gpud 正常退出：`ring 1 closed`，`stopped (0 serving processes, 0 supervisor-served rings ended)`，没有新的崩溃转储（见 8.7）。
- `MDSDiskStorePolicy.m:608`：0；没有 panic。

与 Task 6b 的 E1（run `20261207-155131`，`P1_GATE=`，b1f854a 的产物）和旧 golden 上最后一次 P1（run `20261207-110949`）对比：

| | 旧 golden `110949` | 6b E1 `155131` | 本次 `204257` |
|---|---|---|---|
| capture-probe A | 536 帧，8.9 fps | 447 帧，7.4 fps | 574 帧，9.4 fps |
| capture-probe B | 474 帧，7.8 fps | 659 帧，11.0 fps | 684 帧，11.4 fps |
| viewer | 5.5 fps | 8.5 fps | 9.9 fps |
| gpud shown | 2369 | 2414 | 3060 |
| 门控 | P1_GATE= | P1_GATE= | p1-gpu |

### 8.5 Step 4：两实例

作业 `rootfix-t7-two-167190`，runs `20261207-210240` 与 `20261207-210240-i1`，命令 `env BERINGIA_NO_BUILD=1 tests/e2e/two-instances.sh`，同样带 key 和默认共享。rc=1。

**两个实例都从新容器启动**：两份 `meta.txt` 都记 `golden=/home/solar/beringia-work/assets/25A353/system.container.img`、`kernel_sha256=dcec1456…`、`image_patch=`；console.log 里都没有 panic；`MDSDiskStorePolicy.m:608` 各 0 次；没有 `.ips`。**但测试没有通过**，按 Step 5 原样记录，作为阻塞交给控制者。

`two/result.txt` 原文：

```
two instances, https://www.baidu.com, 2026-12-07T21:02:39+09:00
PASS boot-0                   chrome-demo.sh (instance 0)
PASS boot-1                   chrome-demo.sh (instance 1)
runs 20261207-210240 and 20261207-210240-i1
SKIP linux-memory             Linux with both running: 16975 MiB, 16150 MiB available
PASS running-0                beringia_host and beringia_xnu, running
PASS devices-0                /dev/beringia-fb /dev/beringia-input beringia0
PASS memory-0                 20000000-2fffffff 40000000-8fffffff 400000000-47fffffff as beringia
FAIL cpus-0                   0 of 4 CPU threads seen, all on their own Linux CPU
PASS running-1                beringia_host1 and beringia_xnu1, running
PASS devices-1                /dev/beringia-fb1 /dev/beringia-input1 beringia1
PASS memory-1                 30000000-3fffffff 480000000-4ffffffff 90000000-dfffffff as beringia1
FAIL cpus-1                   0 of 4 CPU threads seen, all on their own Linux CPU
PASS memory-disjoint          no claim of one inside the other's
PASS cpus-disjoint            Linux CPUs 1-4 and 5-8
PASS vmbus-off-both           no channel on CPUs 1-4 5-8
PASS lease-0                  192.168.77.42 in /run/beringia/dnsmasq.leases
PASS desktop-0                5010 colours in /dev/beringia-fb
PASS ssh-0                    Darwin 25.0.0, hw.memsize 3.50 GiB, 4 CPUs
       instance 0: Load Avg: 16.58, 45.09, 39.49 
       instance 0: PhysMem: 3445M used (948M wired, 1641M compressor), 52M unused.
       instance 0: vm.swapusage: total = 0.00M  used = 0.00M  free = 0.00M  (encrypted)
       instance 0: System-wide memory free percentage: 26%
PASS lease-1                  192.168.78.42 in /run/beringia1/dnsmasq.leases
PASS desktop-1                5012 colours in /dev/beringia-fb1
PASS ssh-1                    Darwin 25.0.0, hw.memsize 3.50 GiB, 4 CPUs
       instance 1: Load Avg: 48.53, 47.41, 37.69 
       instance 1: PhysMem: 3487M used (948M wired, 1658M compressor), 22M unused.
       instance 1: vm.swapusage: total = 0.00M  used = 0.00M  free = 0.00M  (encrypted)
       instance 1: System-wide memory free percentage: 26%
FAIL e2e-0                    passed 18, failed 4 (/mnt/c/Users/solar/xnu-work/runs/20261207-210240/e2e/result.txt); failed: chrome-file-menu chrome-share-submenu chrome-scrolls safari-loads-page 
FAIL e2e-1                    passed 19, failed 3 (/mnt/c/Users/solar/xnu-work/runs/20261207-210240-i1/e2e/result.txt); failed: chrome-file-menu chrome-share-submenu safari-loads-page 
PASS modules-unloaded         no Beringia module
PASS nothing-left             no network device, dnsmasq, NAT table or claim; forwarding and settings back
passed 19, failed 4
-- two/result.txt
two instances, https://www.baidu.com, 2026-12-07T21:02:39+09:00
PASS boot-0                   chrome-demo.sh (instance 0)
PASS boot-1                   chrome-demo.sh (instance 1)
```

各实例 `e2e/result.txt` 里失败的行：

```
20261207-210240:
FAIL chrome-file-menu           0.036 of the menu's area changed
FAIL chrome-share-submenu       0.085 of the submenu's area changed: is Chrome hung?
FAIL chrome-scrolls             0.109 of the page changed scrolling down, 0.223 differs back at the top
FAIL safari-loads-page          0.062 of the middle changed; script: no report (e2e/safari*.txt, safari-http.log)
20261207-210240-i1:
FAIL chrome-file-menu           0.003 of the menu's area changed
FAIL chrome-share-submenu       0.000 of the submenu's area changed: is Chrome hung?
FAIL safari-loads-page          0.999 of the middle changed; script: no report (e2e/safari*.txt, safari-http.log)
```

其余检查在两个实例上都 PASS：ssh、仅密钥、共享（读 16.7/17.2 MB/s，写 22.4/18.1 MB/s）、apps-open、clean-halt（新判读）、desktop-services-stable、no-crash-loops。

**判读**：

- `cpus-0`、`cpus-1`：测试缺陷，与镜像无关。`two-instances.sh` 用 sed 匹配 `^cpu N: thread on Linux CPU L$`（`tests/e2e/two-instances.sh:87`）。但从 `249c19d`（2026-12-04）起，`host/cpu.c:137` 在这行后面多打一段 `(N us after the wake)`，所以一行也匹配不上。两个 run 的 trace.txt 里各有 4 行，例如 `cpu 0: thread on Linux CPU 1 (30 us after the wake)`、`cpu 0: thread on Linux CPU 5 (14 us after the wake)`，数目和位置都对。这一项没有改。
- e2e 的输入检查和 Safari：两个实例同时登录时负载很重。ssh 检查时 load average 为 45–48，可用内存 52 MB / 22 MB，compressor 各 1.6 GB。旧 golden 上没带 key 的两实例 run，Chrome 的 share-submenu 与 scrolls 也常失败：
  - `20261202-024130`：实例 0 失败这两项；
  - `20261203-123215`：实例 1 失败这两项；
  - `20261203-131923`：实例 0 失败这两项；
  - `20261203-130745`：全部通过。
  
  本次另外失败的 chrome-file-menu 和 safari-loads-page，在旧 golden 上没有带 key 的两实例记录可比（Safari 的检查要 ssh）。这两项失败的原因未核实，不能排除与容器有关。比如容器上 mds 不再崩溃，Spotlight 会真的去索引，会多占负载，但这只是猜测，没有核对。
- 下一步建议：先修好 `cpus-N` 的匹配，再重跑两实例两三次，看 file-menu 和 Safari 是不是稳定失败。

### 8.6 remote-run、ring-run（计划 Review Focus 1）

两个入口都是单独跑一次，命令前加了 `env BERINGIA_NO_BUILD=1`，用各自的默认参数。

**remote-run**：作业 `rootfix-t7-remote-167212`，run `20261207-204930`。
- 启动正常：`meta.txt` 记了 `image_patch=`，experiment.sh 退出码 0，`kernel: clean`，没有 `.ips`。`fb-240s.png` 是 Finder 桌面（菜单栏、小组件）。
- metaltest 共 6 轮：
  - CPU 设备 3 轮（llvmpipe）都是 0 failed；
  - 远程设备 3 轮（经 TCP 的 xm2v-server，`Microsoft Direct3D12 (NVIDIA GeForce RTX 3060 Ti)`）都失败：`compute status 4 mismatches 1024`，`getBytes … centre bgra 0 0 0 0 -> FAIL`（3、3、2 failed）。
- 这与镜像无关：同一次启动里 CPU 设备通过，远程设备能拿到，失败出在主机一侧的数据。原因未核实。线索是 xm2v-server 是 2026-12-05 06:46 构建的，它不在产物注册表里，门控不会重建它；而 bridge 和客户端是在 `c5239f3` 重建的，此后 `a71a5ed`、`216ebb3`、`d80fe60` 都改过 xnulinux 补丁。上一次有记录的通过是 runs `20261201-102728`、`20261201-104554`（`docs/zh-CN/README.md:85`）。下一步：用 `gpu/dxg/scripts/test-m2v-remote.sh` 重建服务器，再跑一次 remote-run。

**ring-run**：作业 `rootfix-t7-ring-167234`，run `20261207-205416`。
- 启动正常：记了 `image_patch=`，退出码 0，`kernel: clean`，没有 `.ips`。`fb-300s.png` 是 Finder 桌面，Dock 里的 Safari 是正常图标。
- ABI 5，device events 已开启；`BeringiaDeviceEvents` 从 0 变为 3；metaltest 在 CPU 设备上、以及在 `XM2V_REMOTE=ring` 下（回退到 CPU 设备）都是 0 failed。
- gpuring：在无沙盒和只放行 AGXDeviceUserClient 的沙盒里，都报 `FAIL OPEN failed otherwise (0xe00002d9)`。这是因为主机上没有 beringia-gpud：loader 已经有调用 39-41，没有 daemon 时 OPEN 既不成功也不是 unsupported，文件头写的 `--either` 管不到这种情况。全部拒绝的沙盒里是 PASS。带 gpud 的跑法是 `tests/gpu/joint.sh` 的 part a，这次没有跑。

### 8.7 trial：默认的 gpud，以及拆除时的 SIGBUS

**默认 gpud 的根治**（`10cfab2`）：
- trial 的默认 gpud 原来是 `$BERINGIA_WORK/build/gpu/remote/beringia-gpud`，即旧默认构建根里 2026-12-02 的二进制，不是 `gpu/remote/scripts/build.sh` 和 gpud 产物生成的那个。
- 现在 `scripts/lib/env.sh` 定义 `BERINGIA_GPUD_OUT`，默认 `$BERINGIA_WORK/gpu/remote`，与原来的值相同。构建脚本、P1、trial、loopback 和 kmod 测试、joint.sh、Route C 链都从这里取。原来各写了一遍：`run-p1.sh:38`、`tests/gpu/run.sh:27`、`route-c-e2e.py:62-75` 等。产物注册表原来也写死了这个目录（`tools/build/artifacts.py` 的 gpud `manifest_dir="{work}/gpu/remote"`），修复第 3 轮（审查 I1）改为读同一个变量：模板 `{gpud_out}` 取 env.sh 导出的 `BERINGIA_GPUD_OUT`。这样设了这个变量的树，门控核对的就是 P1 实际运行的 gpud；`tests/tools/test_artifacts.py` 的 `GpudDirectoryTest` 检查这一点。
- `BERINGIA_GPUD` 仍然可以给 trial 指定别的二进制。

**SIGBUS 的原因**（核心转储，`C:\Users\solar\AppData\Local\Temp\wsl-crashes`，gdb，`t7/gdb1.sh`）：
- 文件夹里有 10 个 beringia-gpud 的 signal 7 转储，最早的是 2026-12-06 14:43。读了 4 个：pid 207619 是 6b 的 trial；pid 9091、175934、219367 是 P1 run `110949`、`155131`、`160300`。
- 4 个转储完全一样：`supervise()` 在 `gpud.c:2598` → `bgr_sleep_end`（`ring.h:339`，对显示 ring 状态字做 `lock and`），`si_code=2`。`si_addr` 落在 `/dev/beringia-gpu` 偏移 0x1000000 的映射里，即 ring 1（显示 ring，stride 16 MiB）。
- 机理：loader 卸载时，`bh_gpu_reset`（`host/gpu.c:614-650`）给每个 ring 排一条 CLOSE，然后立刻收回全部映射，这是 `gpu/remote/README.md` 写明的约定；收回后再碰这页，就由 `gpu_fault` 返回 SIGBUS。supervisor 被这些记录唤醒，先对显示 ring 做 `bgr_sleep_end`，之后才读 CLOSE。
- viewer 的 SIGBUS 是它自己处理掉的：framebuffer 撤销后打印 “the framebuffer went away (SIGBUS on its mapping)”（`tools/viewer/viewer.c:445`；`host/fb.c:249`）。这是正常行为，不用修。

**修复**（`c5239f3`）：supervisor 接管 SIGBUS。如果出错地址落在它自己服务的显示 ring 或 capture ring 里：
- 在原地映射匿名页，让这次访问完成；
- 把这个 ring 标为 revoked；
- 循环不再 drain 它、也不再等它，在确认 CLOSE 之前先 unmap。

其他地址上的 SIGBUS 仍按默认处理，serving 子进程也保持默认。

**验证**：

- **确定性的复现与回归测试**（`8cc2ccf`、`90c1607`）：`tests/gpu/run.sh` 新加第 3b 段，经测试模块与真实的 `host/gpu.c` 运行。步骤：
  1. gpud 服务一个显示 ring（`capture-open-test 1`，即 `BERINGIA_GPU_OPEN_DISPLAY`）；
  2. 把 supervisor 停在 poll 里（SIGSTOP），杀掉客户端；
  3. 等 1 s 后 ring 被强制收回；
  4. SIGCONT，supervisor 醒来时 ring 的页已经不在。
  
  作业 `rootfix-t7-gputest3-450235` 跑了两遍。gpud 二进制都编在本树构建根里，没有用也没有改共享的 gpud 产物：
  - 修复后（`90c1607` 的 gpud.c）：`PASS the supervisor took the revoked ring and confirmed its close: beringia-gpud: ring 0: display ring revoked before its close was read beringia-gpud: ring 0 closed`；
  - 修复前（`10cfab2` 的 gpud.c）：`FAIL the supervisor after the revocation (exit 135)`，即 128+7，SIGBUS。
- 第一次跑（作业 `rootfix-t7-gputest2-441511`）时 supervisor 也活了下来，但没打印 revoked 那一行：循环先读设备记录，CLOSE 先把 ring unmap 掉了，revoked 的检查就没轮到。`90c1607` 改成在 `display_unmap` 和 `capture_close` 里打印，不管 CLOSE 和这次检查谁先到。
- 两遍里第 2b 段（capture-open）都失败：`FAIL capture-open: flags 4: capture-open-test: flags 0x4: Invalid argument`。两遍里修复前后的 gpud 都是这个结果，所以与本修复无关。测试为什么判它 FAIL、从什么时候开始失败，都未核实。其余各段两遍都 PASS，包括 `test-loopback.sh --kmod dzn` 和 linux-log-clean。
- 旁证：21:19 之后共享的 gpud 换成了 main `1a7b711` 的构建，不带修复。21:25、21:31、21:37 又各出现一个这个二进制的 signal 7 转储。那段时间队列里跑的是别的计划的 run，具体是哪一个，未核实。本测试修复前那一遍留下的两个转储已删除。

trial 本身：作业 `rootfix-t7-trial-167256`，run `20261207-210001`，`ws-metal-trial.sh pipe+present2`（`BERINGIA_TRIAL_SHOTS=60,120 BERINGIA_TRIAL_SETTLE=3 BERINGIA_TRIAL_DO=`）。
- 没有设 `BERINGIA_GPUD`，用的是默认路径上的 gpud 产物。
- 结果：`Metal compositor activated.`，17 个 ring，`presents=589 submit=589`，0 dropped，`present-path: daemon`，`kernel: clean`，没有 `.ips`。
- gpud 正常退出：`stopped (0 serving processes, 0 supervisor-served rings ended)`，没有新的转储。
- 这次和 P1 的 gpud 日志里都没有 “revoked before its close was read”。但这说明不了 handler 有没有触发：`c5239f3` 只在循环的检查先于 CLOSE 时才打印这一行，下面第一次 kmod 测试就是这样漏打的（`90c1607` 已修）。这两次能证明的只是 gpud 正常退出、没有留下转储。修复本身的证明是下面的 kmod 测试。

### 8.8 Dock

Task 6b 的 viewer 帧里没有 Dock。对比：

| run | 时间点 | Dock |
|---|---|---|
| 基线 `20261207-012709`（单卷，e2e） | fb-240s | 没有 Dock，背景是深灰色 |
| 基线 `20261207-012709` | fb-480s | 有，Safari 是指南针 |
| 本次 e2e `20261207-203058` | fb-240s / fb-480s | 同上：240 s 时没有，480 s 时有，Safari 是指南针 |
| 本次 P1 `20261207-204257` | 第 6 帧 / 第 11 帧 | 探针阶段中没有；结束后有，Safari 是指南针 |
| ring-run `20261207-205416` | fb-300s | 有，Safari 是指南针 |

旧 golden 上的 P1（`110949`、`20261206-023527`）与容器上的 P1（`155131`、`160300`、`204257`），capture-probe 列出的窗口里都有同样的 Dock 窗口：`layer=20 onscreen=1 1280x800`，标题 “Dock”；另有两个 Wallpaper 窗口。

结论：Dock 和墙纸本来就要过几分钟才画出来，基线也是这样。6b 的帧都在这之前，所以不是回归。原因未核实。

### 8.9 与基线 `20261207-012709` 逐项对比（e2e）

| 项 | 基线（单卷，无 key，无共享） | 本次（容器，key，共享） |
|---|---|---|
| 结果 | passed 17, failed 0, known 0（6 项 SKIP） | passed 22, failed 0（只有信息性的 crash-reports 是 SKIP） |
| 原 SKIP、现在跑了的 | ssh-into-macos、ssh-password-refused、windows-share、safari-loads-page、apps-open | 全部 PASS |
| desktop-drawn / dock-icons | 13836 / 4535 | 13685 / 4537 |
| no-bluetooth-spin | 173（WindowServer 172） | 325（WindowServer 324）；容器上带 key 和共享的 `123444` 是 315，不带的 `105547` 是 171 |
| MDSDiskStorePolicy.m:608 | 0（没有共享） | 0（有共享） |
| clean-halt 等 3 项 | PASS | PASS（新判读） |
| DiagnosticReports | shutdownStall、.diag、Analytics | 同样 |

### 8.10 留下的问题

- **阻塞**：两实例没有通过（8.5）。`cpus-N` 是测试的匹配过时；e2e 的 file-menu 与 Safari 失败原因未核实。
- remote-run 的远程设备 3 轮失败，原因未核实（8.6）。
- ring-run 单独跑时，`--either` 管不到“没有 daemon”这种情况（8.6）。
- **共享 GPU 产物与按 commit 精确匹配的门控耦合在一起**（给 Task 8）。p1-gpu 门控检查的产物有 macos、cpu-bundle、remote-client、gpud，外加 gpud 依赖的 m2v-bridge。其中只有 macos 在各树自己的构建根里，其余都放在共享的 `$BERINGIA_WORK/gpu`（`tools/build/artifacts.py:37-133` 的 manifest_dir 和 GATES）。门控要求 manifest 的 commit 等于当前 HEAD（`tools/build/manifest.py` 的 `check_manifest`）。所以同一时间只能有一棵树通过门控，别的树一重建，就把它挤掉。本任务的经过如下：
  - 20:29：按 RF-6b-2，从 `c5239f3` 重建了这些产物；
  - 20:42–20:49：P1 用它们跑；
  - 21:17–21:18：托管 CPU 卡死计划的作业 `wedge-t4-p1-1-174050`、`-p1-2-174072` 停在 `build failed (rc 2): stopping (no P1_GATE= bypass)`，与本任务的重建有没有关系未核实；
  - 21:19：这些产物被从 main `1a7b711` 重建（共享目录里 gpud 的 `manifest.json`：`$BERINGIA_WORK/gpu/remote/manifest.json`），本任务的 gpud 修复因此不在共享 gpud 里，8.7 的 kmod 测试改用本树构建根里自己编译的 gpud。
  - 控制者 21:4x 的排序裁定（先等启动黑屏计划 Task 3 的 P1 跑完，再重建共享产物、跑 P1）到达时，本任务的重建和 P1 已经做完了。

### 8.11 修复第 1 轮（控制者裁定之后）

**提交与 rebase。** 分支 rebase 到 main `8244f13`，`experiment.sh`、`stop.sh`、`tests/README.md` 都自动合并，没有冲突。rebase 时顺带改写了 `c5239f3` 的提交说明：原来写 “every P1 and T12 trial run”，现在写“读了十个转储里的四个”。本节以前引用的 sha 都是 rebase 之前的，对应关系：

| 之前 | 之后 |
|---|---|
| `f58bcd9` | `f59fed3` |
| `10cfab2` | `90aa6c9` |
| `c5239f3`（各入口 run 的 `beringia_rev`） | `ee9a620` |
| `8cc2ccf` | `8422186` |
| `90c1607` | `95a19cf` |
| `3eca73d` | `579ef2c` |
| `7aa6f7b` | `9529ec0` |

**`cpus-N` 的匹配**（`9529ec0`）：
- 改成只匹配稳定的部分 `cpu K: thread on Linux CPU L`，后面跟什么都行。
- 用 run `20261207-210240` 和 `-i1` 的 trace.txt 复核：旧写法各找到 0/4，新写法各找到 4/4（`0 1;1 2;2 3;3 4`、`0 5;1 6;2 7;3 8`）。两位数的 CPU 号和 CR 行尾也都认。

**两实例重跑两次**（作业 `rootfix-t7f1-two1-470109`、`rootfix-t7f1-two2-470131`，树 `7aa6f7b`）。表中 load average 和空闲内存取自 `two/result.txt` 里 ssh 检查时的 `top`：

| run | file-menu | share-submenu | scrolls | safari | load avg（1/5/15 min） | 空闲内存，compressor | 该实例 e2e |
|---|---|---|---|---|---|---|---|
| `20261207-210240` | FAIL 0.036 | FAIL 0.085 | FAIL 0.109 | FAIL 0.062，无报告 | 16.6 / 45.1 / 39.5 | 52 MB，1641 MB | 18/4 |
| `20261207-210240-i1` | FAIL 0.003 | FAIL 0.000 | PASS | FAIL 0.999，无报告 | 48.5 / 47.4 / 37.7 | 22 MB，1658 MB | 19/3 |
| `20261207-215908` | PASS 1.000 | PASS | PASS | FAIL 0.999，无报告 | 39.4 / 70.8 / 57.5 | 92 MB，1322 MB | 21/1 |
| `20261207-215908-i1` | PASS 1.000 | FAIL | FAIL | FAIL 0.000，无报告 | 12.6 / 37.3 / 31.4 | 54 MB，1465 MB | 19/3 |
| `20261207-221459` | PASS 0.229 | FAIL | FAIL | FAIL 0.000，无报告 | 13.6 / 47.3 / 42.3 | 37 MB，1605 MB | 19/3 |
| `20261207-221459-i1` | PASS 1.000 | FAIL | FAIL | FAIL 0.501，无报告 | 11.7 / 34.0 / 28.3 | 51 MB，1493 MB | 19/3 |

- `two/result.txt` 的结果：两次重跑分别是 passed 20, failed 3 和 passed 21, failed 2。`cpus-0`、`cpus-1` 两次都 PASS；第一次的 `nothing-left` 报 `ip_forward`，旧 golden 的 run `20261203-123215` 也出现过。六个 run 都没有 panic，`MDSDiskStorePolicy.m:608` 都是 0，都没有 `.ips`。
- **阻塞：Safari 在每次两实例 run 里都失败**（6 个实例次，6 次失败）。
  - Safari 的三个进程每次都在（`safari.txt`）；
  - 页面被请求了 3 次（`safari-http.log` 里有 `GET /e2e.html`）。40 s 帧中间区域变化 0.999、0.999、0.501，这是 Safari 自己的窗口，不是页面：这几次页面的提交都在 40 s 帧之后（见 8.12）。
  - 页面脚本的报告一次都没有在检查的 40 s 之内到达。
  - 同一镜像上的单实例 e2e（run `20261207-203058`）这一项是 PASS。旧 golden 上没有带 key 的两实例记录，这一项没有可比的。
  - 原因未核实。看到的现象是重负载下慢（同一时刻 load average 12–70，空闲内存 22–92 MB），但没有证据证明就是慢。没有改检查。
- file-menu：只在 `20261207-210240` 失败（两个实例都失败），重跑的 4 个实例次都通过，不算每次都失败。
- share-submenu 和 scrolls：4 个实例次里 3 次失败。旧 golden 上没带 key 的两实例 run，4 次里有 3 次在某个实例上失败（`20261202-024130`、`20261203-123215`、`20261203-131923`；`20261203-130745` 全部通过），和这次相当。

**控制者裁定 RF-7-1**：
- remote-run 的远程设备失败和 kmod 第 2b 段，已记入 `docs/current-issues.md`（`24e5e03`），不算 Task 7 的阻塞。
- ring-run 单独跑、没有 gpud 时返回 `0xe00002d9`，是预期的。

**控制者裁定 RF-7-2**：共享 GPU 产物与门控的耦合，留给 Task 8。

**rebase 之后重跑单元测试**（树 `24e5e03`）：
- `tests/tools` 29 个文件全部通过，其中 `test_halt_report.py` 10 个用例 OK；
- `bash tests/run/console-check.sh` 10 项检查 0 失败；
- 改过的 shell 脚本 `bash -n` 全部通过；
- kmod 套件（作业 `rootfix-t7f1-gputest-544136`）：修复后的 gpud 在第 3b 段 PASS（`display ring revoked before its close was read`，`ring 0 closed`）；修复前的 gpud 在第 3b 段 FAIL，exit 135；第 2b 段两个 gpud 都 FAIL，即 `docs/current-issues.md` 里记的那一项；其余各段都 PASS。修复前那一遍留下的转储已删除。

### 8.12 修复第 2 轮：两实例下 Safari 为什么失败（裁定 RF-7-3；修复第 3 轮按审查 I2 改写）

**结论，按证据能撑到哪里来写：**
- **有证据的部分。** 两实例时，每个 3.5 GiB 的客机都处在 critical 内存压力下：
  - 压力等级 4，四次采样都是；
  - compressor 1.6–1.8 GB，单实例 P1 只有 32K；
  - jetsam 的 idle-exit kill 约 200 次，单实例是 0。
  
  六次失败里有四次，页面或报告来得晚，晚于检查的 40 s。检查到 40 s 就取结果、停掉本地 HTTP 服务器，晚到的东西没处可去。诊断 run 加长了等待，两个实例的报告都到了。
- **未核实的部分。**
  - run `20261207-215908-i1` 和 `20261207-221459` 在 300 s 内根本没有开始加载页面，WebContent 在约 +73 s 变得 unresponsive，之后 300 s 里再没有加载、提交或恢复的行。是晚还是挂住，未核实。
  - 这与新镜像有没有关系，也未核实：旧 golden 上没有同样条件的对照（见“与旧镜像的关系”）。
- 检查和它的等待时间都没有改。

**每次失败的时间线**：来自各 run 统一日志里 Safari 和 WebKit 的行（`macos-logs/unifiedlog.jsonl.gz`），以及检查自己的文件。时间相对检查的 `before-safari` 帧，这一帧在 `open -a Safari` 之前约 1 s。
- WebContent 就绪：`WebProcessProxy::didFinishLaunching`。
- 请求页面：`WebPageProxy::loadRequest`。
- 页面到达服务器：`safari-http.log` 的 `GET /e2e.html`。这份日志在 40 s 点之后、停服务器之前拷出。
- 页面提交 / 完成：`didCommitLoadForFrame` / `didFinishLoadForFrame`。
- 脚本报告：网络进程里第二个非主资源的 `NetworkResourceLoader::startWithServiceWorker`，即脚本里 `fetch('/js-ran…')` 那一次请求。

| run | WebContent 就绪 | 请求页面 | 页面到达服务器 | 页面提交 / 完成 | 脚本报告 | 判读 |
|---|---|---|---|---|---|---|
| 对照：单实例 `20261207-203058`（PASS） | +4.7 s | +4.5 s | +7 s | +10.7 / +10.7 s | +12 s 到达（`GET /js-ran`） | 正常 |
| `20261207-210240` | +22.8 s | +34.7 s | 没有。服务器约在 +43 s 停掉，+48.5 s 时才开始加载，随即 `didFailProvisionalLoadForFrame: … code=-1004`（`NSURLErrorCannotConnectToHost`，SDK 的 `NSURLError.h:109`） | — | 没有 | 晚：加载在服务器停掉之后才开始 |
| `20261207-210240-i1` | +27.1 s | +25.0 s | +44 s（21:14:56） | +68.9 / +69.9 s | 没有（服务器已停） | 晚 |
| `20261207-215908` | +19.3 s | +18.1 s | +29 s（22:11:00） | +46.5 / +49.5 s | +70.3 s 发出请求（服务器已停） | 晚，约 30 s |
| `20261207-215908-i1` | +38.4 s | +66.5 s | 300 s 内没有开始加载（没有 `didStartProvisionalLoadForFrame`） | — | — | 300 s 内没有开始加载；+73.9 s unresponsive；晚还是挂住，未核实 |
| `20261207-221459` | +36.0 s | +65.0 s | 300 s 内没有开始加载 | — | — | 同上，+73.4 s unresponsive；未核实 |
| `20261207-221459-i1` | +21.7 s | +36.3 s | +49 s（22:27:33） | +68.8 / +69.6 s | +108.0 s 发出请求（服务器已停） | 晚，约 68 s |

- 六次都有 `Page (pid: N) did become unresponsive`，时间在 +24 s 到 +74 s 之间。例如 run `20261207-215908` 在 +24.2 s：`WebPageProxy::processDidBecomeUnresponsive`。
- 检查的 40 s 帧里，中间区域的变化（0.999、0.999、0.501）是 Safari 自己的窗口，不是页面：这几次页面的提交都在 40 s 帧之后。
  - `215908`：帧 +41.6 s，提交 +46.5 s；
  - `210240-i1`：帧 +42.7 s，提交 +68.9 s；
  - `221459-i1`：帧 +43.5 s，提交 +68.8 s。
  
  所以 `safari-loads-page` 的像素那一半不靠页面也能满足，真正决定 PASS 的是脚本报告。8.11 里“这 3 次也都画出来了”的说法不对。
- 窗口里没有找到 sandbox 拒绝、TCC 或共享相关的失败，Safari 和 WebKit 进程也没有崩溃报告（`.ips`）。唯一的网络错误是上面的 -1004，出现在服务器停掉之后。
- run `20261207-215908` 的 WebContent 在 +166 s，也就是检查结束很久以后，被报告为 `WebProcessProxy::processDidTerminateOrFailedToLaunch: reason=Crash`，没有 `.ips`。原因未核实。
- 统计脚本：`t7f2/webkit_load.py`、`t7f2/safari_timeline.py`，输出 `t7f2/step1b.out`（Cage 的 `r0/scratchpad/sdd/2026-12-07-system-image-root-fix/`）。

**能区分一个实例和两个实例的证据：只有内存。**

| | 单实例 | 两实例（每个客机） | 来源 |
|---|---|---|---|
| 物理内存 | 7164 MB | 3580 MB | console.log 的 `Physical memory` |
| compressor | 32K | 1638–1800M | 单实例：P1 run `20261207-204257` 的 `guest-top.log`。两实例：诊断 run 的四次采样（`safari-diag-guest-{before,after}.txt`）；同一 run 的 ssh 检查（`two/result.txt`）是 1717M 和 1630M |
| 空闲 | 299M | 48–105M（同一组四次采样）；ssh 检查时 45M、66M | 同上 |
| 压力等级 `kern.memorystatus_vm_pressure_level` | 没有量 | 4，四次采样都是，即 `NOTE_MEMORYSTATUS_PRESSURE_CRITICAL`（`bsd/sys/event_private.h:303`；sysctl 在 `bsd/kern/kern_memorystatus_notify.c:1885-1905` 经 `convert_internal_pressure_level_to_dispatch_level` 转换） | 诊断 run |
| launchd 的 `JETSAM_REASON_MEMORY_IDLE_EXIT` 退出（`bsd/sys/kern_memorystatus.h:281`；是哪条路径触发的这些 kill，未核实） | 0：runs `20261207-203058`、`-123444`、`-105547` | 每个 run 197–200 次，其中 Safari 窗口里 6–100 次：上面六个 run | 统一日志，`t7f2/jetsam.py` |

- **load 和 sys% 不算证据。**
  - 两实例的客机 load average 是 51–229，sys 81–84%（诊断 run 的四次采样）。
  - 但单实例 P1 的 `guest-top.log` 也有 `Load Avg: 134.94, 134.25, 62.52`，sys 44–45%。
  - 这两个数字分不出一个实例和两个实例，这里只列出来，不作依据。
- 主机不缺资源：两实例同时运行时 Linux 有约 16 GiB 可用，load 约 10。

**与旧镜像的关系（未核实）。**
- 旧单卷 golden 上的两实例 run `20261203-131923` 有 130 次 idle-exit 退出，数字来自本任务的计数，审查没有复核，因为那个 run 在 E: 上。所以两实例时内存紧张，在旧镜像上就已存在。
- 但那个 run 没有带 key，没有跑 Safari 检查，只有一个 run。容器上的 197–200 次比它多约 50%。容器上 mds 不再崩溃，Spotlight 真的在索引，这可能额外占内存，但没有量过。
- 所以“不是镜像回归”不能下结论，未核实。能裁定的对照：
  1. 在根治前的树（旧 KC、旧 golden、每次 run 的 Safari 拷贝）上，带 key 跑同样的两实例测试，比较 Safari 时间线和 jetsam 次数；
  2. 或在两种镜像上，同样的两实例负载下，各按进程量一次客机内存。

**诊断 run**：作业 `rootfix-t7f2-safari-diag-561745`，runs `20261207-224253` 与 `-i1`，树 `6a5c0fc`。
- 唯一的变量是时间。tests/e2e 两个脚本的副本放在 `/home/solar/beringia-work/evidence/image-root-fix/t7-safari-diag/`，没有提交，与仓库的差异见同目录的 `*.diff`。副本里的 Safari 检查最多等 300 s 等报告，服务器活 420 s。判读仍按 40 s 时的帧和 HTTP 日志，所以两个实例照旧 FAIL。
- 另外在打开 Safari 之前和等待结束之后，各用一次 ssh 读客机的内存；主机的 load 和内存每 5 s 记一次。这两次 ssh 算一点额外负载。
- 结果，时间相对 `open -a Safari` 返回：
  - 实例 0：页面在 +41.8 s 请求，报告在 +41.8 s 到达；
  - 实例 1：页面在 +60.3 s 请求，报告在 +78.4 s 到达（`safari-diag.txt`；`safari-http-late.log`：`GET /e2e.html` 22:55:27，`GET /js-ran?ua=…AppleWebKit/605…` 22:55:46）。
- 这个 run 里两个实例都只是晚，没有挂住。但只有两个实例次，说明不了上面那两个 300 s 内没有开始加载的 run 是怎么回事。

| 实例 | 时间点 | PhysMem | compressor | 空闲 | 压力等级 |
|---|---|---|---|---|---|
| 0 | 打开 Safari 前 | 3474M | 1638M | 77M | 4（critical） |
| 0 | 等待结束后 | 3454M | 1800M | 105M | 4 |
| 1 | 打开 Safari 前 | 3510M | 1739M | 48M | 4 |
| 1 | 等待结束后 | 3518M | 1672M | 48M | 4 |

- `hw.memsize` 两个都是 3753902080；swap 0。
- 同一组采样里，load average 是 63.0/53.4/41.8、86.7/63.2/46.4、51.2/54.9/43.7、229.4/104.0/63.1，sys 81–84%。前面说过，这两个数字没有对照，不作依据。
- 主机（WSL VM）在等待期间 load 9.9–10.3，16975 MiB 里可用约 16200 MiB。
- 诊断 run 的 `two/result.txt`：passed 21, failed 2，只有两个 `e2e-N` 因 Safari 失败；`cpus-N` PASS；file-menu、share-submenu、scrolls 两个实例都 PASS。

**处理**：
- 记入 `docs/current-issues.md`，作为未决问题，附上述证据和每个实例的内存数字。那两个“300 s 内没有开始加载”的 run 和“与镜像的关系”都标为未核实，并写明哪种对照能裁定。
- 没有改检查，也没有改它的等待时间。
- 留给 Task 8：在 tests/README 里写一句，`safari-loads-page` 的像素那一半不靠页面也能满足，真正决定 PASS 的是脚本报告。

## 9. Task 9：golden 带上 SIP 的文件保护；加载器能不能改用 0x6d

问题：第 7 节证实，镜像没有 SIP 标志，所以加载器保留了 `CSR_ALLOW_UNRESTRICTED_FS`（0x6f）。用户 2026-12-07 决定把后续并入本计划。目标是让 golden 在构建时就带上真实 macOS 上的 SIP 保护，加载器改用 0x6d，不加每次 run 的修补，也不在 XNU 里加例外。按要求先读源码和资产，由证据定方案，再实现和验证。

XNU 源码指 `/home/solar/w/xnu-recover`（`xnu-12377.1.9-71-g6785437`）。

提交号：本节的 run 是在 rebase 之前做的，`meta.txt` 记的是当时的提交号。rebase 到 main `c5e971c` 之后，`7f33e6e`（镜像步骤加 0x6d）变为 `8865409`，`22566c9`（加载器改回 0x6f）变为 `ab8a74a`，内容不变。分析脚本只放在 r0 的工作区 `r0/scratchpad/sdd/2026-12-07-system-image-root-fix/t9/`，不进仓库。它们的输出放在 `/home/solar/beringia-work/evidence/image-root-fix/t9/analysis/`（原在 `wt/tmp-rootfix9/analysis/`，2026-12-14 挪来），镜像的证据放在 `/home/solar/beringia-work/evidence/image-root-fix/t9/`。

### 9.1 XNU：什么样的 vnode 算 “SIP-protected”

- **shared region 的检查**，`bsd/vm/vm_unix.c` 里对每个 cache 文件依次做：
  - `:1342-1401`：trust cache 的捷径，只在 `XNU_TARGET_OS_OSX && __arm64__` 下编译，x86 没有。
  - `:1403-1429`：属主必须是 uid 0。
  - `:1435-1469`（`CONFIG_CSR`）：`csr_check(CSR_ALLOW_UNRESTRICTED_FS) != 0` 时，用 `vnode_getattr` 取 `va_flags`，`:1453` 只看 `va.va_flags & SF_RESTRICTED`。不看扩展属性，也不看卷是否 sealed、卷的 role。
  - `:1470-1502`：没有 `CONFIG_CSR` 的设备才检查卷，x86 macOS 不走这里。
  - `:1504-1542`：目录检查，与 SIP 无关（7.1）。
- **KC 的检查**，`libkern/c++/OSKext.cpp:13558-13579`：写法相同，只看 `SF_RESTRICTED`。
  - 只用于 Pageable KC 和 Aux KC。
  - 镜像里没有 Aux KC：源树 `final-root/Library/KernelCollections/` 是空的。
- **XNU 里用到 `CSR_ALLOW_UNRESTRICTED_FS` 的全部位置**（`grep -rn CSR_ALLOW_UNRESTRICTED_FS`）：
  - `osfmk/ipc/mach_port.c:2519`
  - `osfmk/kern/ipc_tt.c:3896`
  - `libkern/c++/OSKext.cpp:13561`
  - `bsd/vm/vm_unix.c:558`、`:1436`
  - `iokit/Kernel/IOPlatformExpert.cpp:142`

  其中只有 `vm_unix.c:1436` 和 `OSKext.cpp:13561` 两处看文件，看的都是 `SF_RESTRICTED`。
- **`CSR_ALLOW_UNAUTHENTICATED_ROOT`（0x800）**：XNU 里没有任何地方检查它。
  - 只在 `bsd/kern/kern_csr.c:222-227` 出现：设备树的 `lp-sip1` 为真时把它置上。这段在 `CONFIG_CSR_FROM_DT`（`:36-339`）里，x86 不编译。
  - 0x6f 和 0x6d 都不含这一位。ADR 0011 原来写“加载器加了这一位”，这不对，本任务一并改正（Task 6 审查的 m5）。
- **ghidra-dump 里调用 `csr_check` 的 kext**（各组件 `index.txt` 里的 `_csr_check`）：
  - `IOGPUFamily` 的 `IOGPU::start`（`IOGPU__start.c:78`）
  - `IOAcceleratorFamily2` 的 `IOGraphicsAccelerator2::start`（`IOGraphicsAccelerator2__start.c:158`）

  两处都只查 0x10（`CSR_ALLOW_APPLE_INTERNAL`），与 0x2 无关。Metal、SkyLight、QuartzCore、TCC 的反编译里，没有 `csr_check`、`rootless` 或 `GPUBundles` 的引用。

### 9.2 APFS 怎样把这一位报给 VFS

- **apfs.kext 不在 ghidra-dump 里**（30 个组件中没有）。它的 getattr 怎样拼出 `va_flags`，是直接用 inode 的 `bsd_flags`，还是会为 sealed 卷或 System role 另加标志，**未核实**。
  - 下一步：用 Ghidra 打开 KDK 里的 `apfs.kext`，读它的 vnop_getattr。
- **Apple 自己的 APFS 镜像把这一位存在 inode 里。** 用只读脚本 `a02-walk.py` 读 catalog：
  - **OS cryptex 镜像**：`build/full-system-rebuild/system-cryptex-metadata.dmg`，是由 OTA 的 RIDIFF 模板还原出来的，见 `analysis/p3-cryptex/notes.md`。
    - `/System/Library/dyld/dyld_shared_cache_x86_64h`，以及 `.01`、`.02`、`.04`–`.06`、`.atlas`、`.map`，`bsd_flags` 都是 `0x00080020`，即 `SF_RESTRICTED|UF_COMPRESSED`。
    - `.03` 读不到：还原的模板里有 9 个 catalog 节点不在对象映射中，它的记录在其中。notes.md 也记录了 linux-apfs 读它时报 EIO。
  - **App cryptex 镜像**：`installer/ota-25A353-full/app-patch/reference/090-87766-656.dmg`，是 Apple 的原始 dmg。Safari 的文件是 `0x00080000` 或 `0x00080020`。
  - 读这两个 sealed 卷时，catalog 索引节点里的子节点 oid 要加上根节点的 oid（linux-apfs-rw 0.3.22 `btree.c:43-51`）。
- **linux-apfs-rw 不会丢这一位。** 读 inode 时保留全部 `bsd_flags`（`inode.c:819`），写回时原样写出（`:1577`），只改它映射到 Linux 的 immutable、append、nodump 三位（`:2376-2412`）。之后再以读写方式挂载 System 卷，标志也还在。
- **结论**：按 Apple 镜像的做法，把 `SF_RESTRICTED` 写进 inode。如果 apfs.kext 把 inode 的 `bsd_flags` 原样报给 VFS，0x6d 下 shared region 就会接受这些文件。9.7 的 run 直接检验这一点。

### 9.3 真实 macOS 上哪些文件带这一位（25A353 的资产）

| 来源 | 记录了什么 | 结果 |
|---|---|---|
| OTA mtree `090-87660-607.dmg.aea.x86.mtree`（`analysis/mtree-25A353/x/mtree.txt`） | 路径、类型、inode | 没有 `flags=` 关键字（`grep -c` 为 0），不能用作依据 |
| 系统 payload 的 Apple Archive `build/full-system-rebuild/full-system-25A353.aar`（由 `scripts/assets/decode-pbzx.py` 从 payload 分块解出，`docs/setup/macos-assets.md:13-18`），以及它的逐项扫描 `.scan.jsonl` | 213 939 项都有 `FLG` | 见下表。`XAT` 中有 752 个 `com.apple.rootless` 和 1 个 `com.apple.fs.altlink` |
| OTA 的 `firmlinks_payload`（YAA） | 18 项的 `FLG` 和 `XAT` | 与 `build-container.sh:162-169` 的取值一致；4 个 Assets 目录还带 `com.apple.rootless` = `MobileAsset` |
| OS cryptex 镜像（9.2） | 7 651 个名字的 inode `bsd_flags` | 除 `/` 和 `/System/Library/Extensions`（这两个是 `0x00100000`，即 `SF_NOUNLINK`）外，都带 `SF_RESTRICTED` |
| App cryptex 镜像（9.2） | 3 205 个名字 | 不带 `SF_RESTRICTED` 的：`/`、`/Library` 及其下、`/usr/share/man` 及其下、`SafariForWebKitDevelopment` |
| 镜像自己的 `/System/Library/Sandbox/rootless.conf`（106 行，sha256 `28fbeb65…`） | SIP 保护哪些路径、豁免哪些路径、每处的存储类 | 规则见 9.4 |

**payload 的 FLG 分布**（`a01-aarflags.py`）：

| 值 | 个数 |
|---|---|
| `0x80000` | 134 767 |
| `0x80020` | 76 846 |
| `0x20` | 2 016 |
| `0x0` | 301 |
| `0x88000`（`/bin`、`/etc`、`/sbin`、`/tmp`、`/usr`、`/var` 等） | 8 |
| `0x100000`（根目录） | 1 |

- 不带 `SF_RESTRICTED` 的共 2 317 项，其中 1 537 项在 `System/Library/Templates/Data` 下，780 项在 `usr/share/man` 下。
- `usr/share/man` 下的 780 项全都不带。`Templates/Data` 下有带的，也有不带的。

**rootless.conf 的规则和 Apple 的数据对得上**（`a08-rootless.py`、`a09-xpred.py`）。规则按 9.4 的写法，对每个路径取最具体的条目：

| 对照 | 条目数 | 与规则不符 |
|---|---|---|
| payload 的 `SF_RESTRICTED` | 213 939 | 1：`/System/Library/Templates/Data/usr`。Apple 给了 `0x88000`，配置却豁免整个 `Templates/Data` |
| OS cryptex 镜像 | 7 651 | 0 |
| App cryptex 镜像 | 3 205 | 0。`rootless.py check` 读这个镜像：`differences: none`，连 2 个 `com.apple.rootless` 也一致 |
| payload 的 `com.apple.rootless`（放在哪些 inode 上、值是什么） | 752 | 1：同一个 `Templates/Data/usr` |

- 规则预测的 751 个属性，位置和类名与 payload 逐个相同。值为空的 719 个；有类名的包括 `apfs_boot_mount` 7 个、`KernelExtensionManagement` 6 个、`MobileStorageMounter` 4 个、`MobileAsset` 4 个、`early_boot_mount` 2 个等。
- Apple 镜像里这个属性的记录是 flags 2（`DATA_EMBEDDED`），空值的长度为 0（`a10-cxattr.py`）。

**旧 golden**（`cf8657a9…`，`rootless.py check`，输出在 `analysis/check-golden-cf8657a9.txt`）：

- System 卷有 476 763 个 inode，其中 461 429 个按规则受保护。
- 只有 5 个带 `SF_RESTRICTED`，就是 `build-container.sh` 设过的 5 个 firmlink 目录；其余 461 424 个都没有。
- 应有的 746 个 `com.apple.rootless` 一个也没有。

**逐项用 Apple 的数据覆盖不了这个镜像**（`a04-cmp.py`、`a05-none.py`）：

- 旧 golden 的 System 卷有 476 762 个名字。
  - 只在 payload 里的有 213 855 个；
  - 在 OS cryptex 里的有 4 564 个，其中 69 个 payload 里也有；
  - 来自 App cryptex（Safari）的有 2 168 个；
  - 另有 30 379 个目录只是上述路径的上级目录；
  - 剩下 225 796 个（文件 128 390 个）在哪份 Apple 数据里都没有，例如 `System/Library/PrivateFrameworks` 下的 62 444 个。
- 这些文件当初是怎么进入 `system.cryptex.img` 的，未核实（M5 时手工构建）。
- 所以按 payload 逐项照抄 FLG，有一半以上的文件没有依据可查。rootless.conf 的规则则对每个路径都有答案，并且在 Apple 有数据的 224 795 项上与之相符（只差上面那一项）。

### 9.4 方案

**选定：构建时按 System 卷自带的 rootless.conf 设置 SIP 的文件保护**（`tools/disk/rootless.py`，由 `build-container.sh` 调用）。

- **规则。**
  - 每行是 `类<TAB>路径`。类为 `*` 表示豁免；为空表示保护；其他类名表示保护，并允许该存储类的持有者写入。
  - 一个条目覆盖该路径及其下的全部内容，最具体的条目优先；`路径/*` 只覆盖路径下的内容，不含路径本身。
  - 没有任何条目覆盖的路径，不受保护。
- **写入。**
  - 每个受保护的 inode：`SF_RESTRICTED`。
  - 每个保护条目所指的 inode（`路径/*` 则是路径下的每一项）：`com.apple.rootless` 属性，值为类名。
- **为什么是它。**
  - 它是镜像自带的 Apple 配置，不需要新的构建输入。
  - 每个路径都有答案（9.3）。
  - 在 Apple 有数据的地方，它与 Apple 的标志和属性一致（9.3）。
  - XNU 的两处检查只看这一位（9.1）。
- **没有选的做法。**
  - 只给 dyld cache 设标志：与真实系统不一致，下一处检查（例如 KC）还会缺。
  - 按 payload 的 FLG 逐项照抄：覆盖不到一半（9.3），还要把 9.4 GB 的归档当作构建输入。
  - 在 XNU 里加例外，或每次 run 修补：违反本计划的全局约束。
- **范围。**
  - 只做 System 卷。XNU 的两处检查看的文件都在 System 卷上。
  - Data 卷上 rootless.conf 也保护了一些位置，例如 `/Library/Apple`、`/Library/GPUBundles`、`/private/var/db/SystemPolicyConfiguration`。在 Mac 上，这些位置在安装时由 `Templates/Data` 带着标志拷过去；这里还没有设，见 9.9。
  - 不改与 SIP 无关的位：`/bin` 等的 `UF_HIDDEN`、根目录的 `SF_NOUNLINK`。也不设 `UF_COMPRESSED`：镜像里的文件是解压后的。
- **加载器**：
  - 0x6f 改为 0x6d（`7f33e6e`），即 `CSR_DISABLE_FLAGS`（0x7f）去掉 0x10 和 0x2；其余几位保持 `csrutil disable` 的设置，与原来相同。
  - 结果：系统能启动，但用户空间有失败（9.7、9.8）。提交里又改回 0x6f（9.10）。

### 9.5 实现与测试

分支 `tmp/rootfix-t9`，worktree `/home/solar/wt/tmp-rootfix9`，构建根 `/home/solar/beringia-work/wt/tmp-rootfix9/build`。提交 `7f33e6e`：

- **`tools/disk/rootless.py`**，三种用法：
  - `xattrs CONF ROOT`：在已挂载的卷上，经 linux-apfs-rw 的 `osx.` 前缀写 `com.apple.rootless`。
  - `flags CONF IMAGE VOLUME`：在卸载后的镜像上，遍历 catalog，给受保护的 inode OR 上 `SF_RESTRICTED`，并重算改过的节点的校验和。写法与 `apfs-inode-flags.py` 相同。
  - `check CONF IMAGE VOLUME [PATH...]`：只读。每个 inode 的这一位、每个 `com.apple.rootless`，都要与配置一致，有一处不一致就 rc=1；同时打印所列路径的标志。
- **`tools/disk/build-container.sh`**：
  - System 卷拷完、卸载之前，取卷上自己的 rootless.conf，写属性；
  - 卸载之后，写标志，再检查，检查不过就 `die`；
  - 文件头加一条说明。
- **`loader/boot.c`**：`csrActiveConfig` 由 0x6f 改为 0x6d，注释按新事实重写。
- **`tools/disk/README.md`**：新增一节 `rootless.py`。
- **`tests/tools/test_rootless.py`**，11 项：
  - 规则（用自拟的 rootless.conf，不用 Apple 的文件）；
  - 属性的位置（在临时目录树上）；
  - 在 mkapfs 建的容器上运行 `flags` 和 `check`，之后 apfsck 通过；`flags` 跑第二遍不改任何字节；
  - build-container.sh 在 System 卷那一遍里调用这些步骤，并且 check 不过就失败；
  - 加载器的值不含 0x2 和 0x10。这一项在 `22566c9` 里随加载器改回 0x6f 删去，剩下 10 项。

**先失败后通过：**

- 只放入测试时：`Ran 11 tests … FAILED (failures=4, errors=7)`。errors 是因为工具不存在；failures 是构建脚本的 3 项和加载器的 1 项。
- 实现之后：`Ran 11 tests … OK`；`python3 -m unittest discover -s tests/tools`：`Ran 179 tests … OK`。

**linux-apfs-rw 写这个属性**（作业 `rootfix-t9-build-a-505995`，用临时 mkapfs 容器，不是 run）：

- 在目录、文件和符号链接上各写一个，其中一个带类名 `apfs_boot_mount`，其余为空值，全部成功。
- 读回的记录是 flags 2，长度 0 或 15，与 Apple 镜像里的记录形状相同；apfsck 通过。
- 空值能写成功，是因为内核把长度为 0 的值当作空属性，而不是删除（WSL 内核 `fs/xattr.c:198-199`）。

### 9.6 新 golden

作业 `rootfix-t9-golden-613193`（`--slot whole`，root，树 `7f33e6e`，干净）：

- **命令**：`tools/disk/build-container.sh $BERINGIA_ASSETS/system.cryptex.img /home/solar/beringia-work/wt/tmp-rootfix9/golden/system.container.img`，用时 241 s。
  - 构建输入与 Task 3 相同：同一个 `system.cryptex.img`，`BERINGIA_APP_CRYPTEX` 也相同。
  - 共享的 golden 没有动。
- **构建日志**：
  - `com.apple.rootless set on 746 entries (28 with a storage class)`
  - `volume 0: SF_RESTRICTED set on 461424 of the 461429 protected inodes (476763 inodes)`
  - `volume 0: 476763 inodes, 461429 protected, 746 com.apple.rootless attributes; differences: none`
  - apfsck 没有报告问题。
- **新 golden**：sha256 `486dac20a1fec078d9be76733faa13b79b713e09609d9b7a2dae8aef1e4e00e7`，`chattr +i`。
- **与共享 golden 对比**：4 个卷的 files、dirs、next_obj_id 都相同。不同的只有卷组 UUID，以及 xid（285 对 301）。
- **离线复查**（同一作业）：
  - 以只读方式挂载新镜像，取回 rootless.conf；它的 sha256 `28fbeb65…` 与 `final-root` 里的那份相同。
  - 再跑一次 `rootless.py check`：`differences: none`，rc=0。
  - 所列路径的结果（`evidence/image-root-fix/t9/check-new-golden.txt`）：

| 路径 | bsd_flags | com.apple.rootless |
|---|---|---|
| `/System/Library/dyld/dyld_shared_cache_x86_64h`，以及 `.01`–`.06`、`.atlas`、`.map`（9 个） | 均为 `0x00080000` | — |
| `/System/Library/KernelCollections/SystemKernelExtensions.kc` | `0x00080000` | — |
| `/System`、`/etc` | `0x00080000` | `''` |
| `/System/Library/Extensions`（配置豁免）/ `.../IOGraphicsFamily.kext` | `0` / `0x00080000` | — / `''` |
| `/System/Volumes/Data` / `/System/Volumes/Preboot` | `0x00080000` | `apfs_boot_mount` / `early_boot_mount` |
| `/System/Library/Assets`（firmlink） | `0x00880000` | `MobileAsset` |
| `/System/Library/Caches`（firmlink，豁免）、`/usr/share/man`（豁免） | `0x00900000`、`0` | — |
| `/System/Applications/Safari.app` / `.../SafariForWebKitDevelopment`（豁免） | `0x00080000` / `0` | — |

- **旧 golden 的同一检查**（9.3）：rc=1，461 424 个 inode 缺这一位，746 个属性缺失。这就是 golden 这一层的“先失败后通过”。

### 9.7 run：0x6d 与 0x6f，同一个新 golden

所有作业都用 `--slot whole`，用本树的构建：KC `8f625294…`、host 模块 `160077a4…`；`BERINGIA_GOLDEN` 指向新 golden，`meta.txt` 的 `golden=` 记的就是它。

**e2e**：命令是 `env BERINGIA_NO_BUILD=1 tests/e2e/chrome-desktop.sh`，树是 `7f33e6e`，SSH key 和共享与 Task 6、7 相同。

| | 0x6d | 0x6f（对照） |
|---|---|---|
| 作业 / run | `rootfix-t9-e2e-6d-615353` / `20261207-235719` | `rootfix-t9-e2e-6f-615408` / `20261208-000931` |
| loader | 本树构建，`movl $0x6d,0x498(...)`，sha256 `4e02774a…` | 同一棵树，`boot.c` 临时改成 0x6f 构建一次后立即还原，`movl $0x6f`，`c5864165…`；run 之后重新构建回 0x6d（`e109458a…`） |
| console 中的 `not SIP-protected` | 0 | 0 |
| console 中的 `panic(cpu` | 0 | 0 |
| 结果 | `passed 15, failed 6` | `passed 22, failed 0` |

**0x6d**，`e2e/result.txt` 原文（`ssh-password-refused` 一行末尾的 `\r` 未保留，两份都是；这一份 `crash-reports` 一行末尾的空格也未保留）：

```
e2e run 20261207-235719, https://www.baidu.com, 2026-12-08T00:05:28+09:00, tree 7f33e6e
PASS xnu-running                state running
PASS vmbus-off-hosted-cpus      moved: none recorded
PASS macos-dhcp-lease           192.168.77.42
PASS ssh-into-macos             Darwin 25.0.0, macOS 26.0 (25A353)
PASS beringia-exec              Darwin 25.0.0; stdin and exit status 3 through the channel
PASS ssh-password-refused       beringia@192.168.77.42: Permission denied (publickey).
PASS windows-share              /Volumes/Desktop = /mnt/c/Users/solar/Desktop both ways; read 33.9 MB/s write 34.9 MB/s
FAIL desktop-drawn              1038 colours
FAIL dock-icons                 42 colours in the Dock's strip
FAIL chrome-takes-typing        0.000 of the area under the address bar changed
PASS chrome-file-menu           1.000 of the menu's area changed
PASS chrome-share-submenu       1.000 of the submenu's area changed
FAIL chrome-scrolls             0.000 of the page changed scrolling down, 0.000 differs back at the top
PASS safari-loads-page          0.602 of the middle changed; its script ran: Safari/605.1.15
PASS apps-open                  windows: Notes, Calculator, TextEdit, System Settings
PASS clean-halt                 XNU shut down and halted (launchd's path)
PASS modules-unloaded           beringia_xnu and beringia_host
PASS linux-log-clean            dmesg after the shutdown
FAIL desktop-services-stable    crashes/throttled: iconservicesagent 0/0, windowserver 0/0, com.apple.dock 0/0, com.apple.finder 1/0
SKIP no-bluetooth-spin          no failed lookup of com.apple.server.bluetooth.general.xpc counted (has launchd's message changed?)
SKIP crash-reports              ExcUserFault_system_installd x1, Google x25,
PASS chrome-requested-url       www.baidu.com in Chrome's log
FAIL no-crash-loops             Google x25
passed 15, failed 6 (/mnt/c/Users/solar/xnu-work/runs/20261207-235719/e2e/result.txt)
```

**0x6f**，`e2e/result.txt` 原文：

```
e2e run 20261208-000931, https://www.baidu.com, 2026-12-08T00:17:39+09:00, tree 7f33e6e
PASS xnu-running                state running
PASS vmbus-off-hosted-cpus      moved: none recorded
PASS macos-dhcp-lease           192.168.77.42
PASS ssh-into-macos             Darwin 25.0.0, macOS 26.0 (25A353)
PASS beringia-exec              Darwin 25.0.0; stdin and exit status 3 through the channel
PASS ssh-password-refused       beringia@192.168.77.42: Permission denied (publickey).
PASS windows-share              /Volumes/Desktop = /mnt/c/Users/solar/Desktop both ways; read 35.2 MB/s write 35.6 MB/s
PASS desktop-drawn              13695 colours
PASS dock-icons                 4537 colours in the Dock's strip
PASS chrome-takes-typing        0.262 of the area under the address bar changed
PASS chrome-file-menu           1.000 of the menu's area changed
PASS chrome-share-submenu       1.000 of the submenu's area changed
PASS chrome-scrolls             1.000 of the page changed scrolling down, 0.000 differs back at the top
PASS safari-loads-page          0.999 of the middle changed; its script ran: Safari/605.1.15
PASS apps-open                  windows: Notes, Calculator, TextEdit, System Settings
PASS clean-halt                 XNU shut down and halted (launchd's path)
PASS modules-unloaded           beringia_xnu and beringia_host
PASS linux-log-clean            dmesg after the shutdown
PASS desktop-services-stable    crashes/throttled: iconservicesagent 0/0, windowserver 0/0, com.apple.dock 0/0, com.apple.finder 0/0
PASS no-bluetooth-spin          311 failed lookups of com.apple.server.bluetooth.general.xpc (WindowServer 310, corespeechd 1)
SKIP crash-reports              none
PASS chrome-requested-url       www.baidu.com in Chrome's log
PASS no-crash-loops             no process with 3 or more crash reports
passed 22, failed 0 (/mnt/c/Users/solar/xnu-work/runs/20261208-000931/e2e/result.txt)
```

- **镜像这一层：**
  - 0x6d 下 launchd 映射 shared cache 成功，系统启动；ssh、beringia-exec、共享、Safari、四个应用都 PASS。
  - Pageable KC 在两个 run 里都停在 SIP 检查之前：`Could not get memory control object for file /System/Library/KernelCollections/SystemKernelExtensions.kc.development`，与 7.6 记录的相同。
  - 结论：XNU 的检查认可了 inode 里的 `SF_RESTRICTED`，9.2 的推断成立。
- **对照：** 0x6f 下，同一个新 golden 是 22/0，与旧 golden 上的结果相同：Task 6 的 run `20261207-123444`，Task 7 的 run `20261207-203058`。镜像的改动本身没有破坏任何东西。

**P1**：入口 `scripts/run/p1/run-p1.sh`，默认参数，门控为 `p1-gpu`。启动参数含 `beringia_accel=1 beringia_metal=2 beringia_present=2`。每次 run 之前，都先在当时的 HEAD 重建共享的 GPU 产物，`check_artifacts.py` 输出 `OK 4 artifacts`。在 run 进行中，经 ssh 检查 Safari 和 Dock。

| | 0x6d | 0x6f（对照） |
|---|---|---|
| 作业 / run | `rootfix-t9-p1-6d-b-810639` / `20261208-012807`（`gate=p1-gpu commit=7f33e6e…`） | `rootfix-t9-p1-6f-868536` / `20261208-021740`（`commit=22566c9…`） |
| `run-p1.sh` 的退出码 | 0 | 0 |
| WindowServer | 崩溃 17 次（`WindowServer-2026-12-07-082913.000.ips` 起），ssh 检查时没有 WindowServer 和 Dock 进程 | pid 138，已运行 3 分钟；Dock pid 411；崩溃报告 0 |
| 画面 | viewer 的最后一帧仍是启动画面（1278 帧，1.0 fps，0.0% 的 tile 有变化） | 桌面、Dock、探针窗口都在（8.8 fps）；gpud `sent=2655 shown=2655 dropped=0` |
| 统一日志里 `XnuCpuMetal` 的行数 | 0 | 197 |
| Safari `test -x` | ok | ok |
| `not SIP-protected` 行数 / panic | 0 / 0 | 0 / 0 |
| 来宾里的 `ls -lO` | `/System`、`dyld_shared_cache_x86_64h` 显示 `restricted`（macOS 自己读到了这个标志），`/usr/share/man` 显示 `-` | 同左 |
| `csrutil status` | `unknown (Custom Configuration)` | `disabled` |

- **0x6d 下 WindowServer 的崩溃**：17 份报告都是 `EXC_CRASH`/`SIGABRT`。触发崩溃的线程依次是 `__assert_rtn` < `CoreDisplay_CreateDisplayForCGXDisplayDevice + 3359` < `UpdateCGXDisplayDevice` < `AddCGXDisplayDeviceToDeviceList` < `CGXDisplayDriverInitialize` < `WS::Displays::CoreDisplayManager::initialize()` < `WSInitialize`。
  - 这个函数为显示器创建 Metal 设备：ghidra-dump 的 `CoreDisplay/_CoreDisplay_CreateDisplayForCGXDisplayDevice.c:173` 调用 `CoreDisplay::CreateMetalDevice(unsigned int)`。
  - 断言的具体条件，反编译里看不到：`__assert_rtn` 那一支被 Ghidra 略去，**未核实**。
  - 同一个 run 里没有任何一条插件自己的 `XnuCpuMetal` 日志，0x6f 下有 197 条。所以最可能的解释是：WindowServer 拿不到 remote 版 CPU Metal bundle 提供的 Metal 设备，在建显示器时断言失败。这与 9.8 第 2 条的 e2e 情况相同。
- **e2e 的 0x6d run**（`20261207-235719`）没有 WindowServer 的崩溃报告：e2e 的 WindowServer 走软件合成（`beringia_metal=1`，JIT 被拒）。那次的崩溃报告是 Chrome helper 25 份、`system_installd` 1 份（9.8）。
- **结论：0x6d 与 0x6f 不等价。** 镜像这一层，两者都通过：shared cache 能映射，KC 的检查在两者下也一样。但 0x6d 下，e2e 有 6 项失败，P1 没有桌面。

### 9.8 0x6d 下用户空间的失败（统一日志和崩溃报告）

**比较方法：** 统一日志取自两个 run 的 `macos-logs/unifiedlog.jsonl.gz`。`a12-diff.py` 和 `a13-proc.py` 按进程和 `format_string` 分组，只列出在 0x6d 的 run 里出现、而在 0x6f 的 run 里没有的条目。

1. **Chrome 的 helper 在启动时被 dyld 拒绝。**
   - 25 份崩溃报告全部相同：`Google Chrome Helper (Aperitif Renderer)`，`"termination": {"namespace":"DYLD","indicator":"Library missing"}`。
   - 原因写的是 `Library not loaded: @executable_path/../../../../Libraries/libaperitif.dylib … Reason: , (security policy does not allow @ path expansion)`。
   - 它的 `codeSigningFlags` 是 570506001（0x22013b11），其中有 `CS_RESTRICT`、`CS_REQUIRE_LV`、`CS_RUNTIME`；`codeSigningTeamID` 为空。
   - Chrome 渲染不出页面，所以 chrome-takes-typing、chrome-scrolls、no-crash-loops 失败。0x6f 下同一个二进制正常。
   - dyld 允不允许展开 @ 路径，是 AMFI 告诉它的（dyld 的 `ProcessConfig::Security`）。AMFI 按什么条件决定，AMFI、dyld 都不在 ghidra-dump 里，**未核实**。
2. **没有 Metal 设备，所以 Dock 没有画出来。**
   - iconservicesagent 打出 `No Metal renderer available.` 和 `No accelerated OpenGL renderer available.`（14:58:20），然后是 411 条 `Failed to serialize finalized icon for named: … TextureIOError Code=6` 和 37 条同类错误。
   - 整个 run 没有一条 `XnuCpuMetal` 的日志。0x6f 下有 4 条：WindowServer、WebKit.GPU、Chrome 都留下了插件自己的行。
   - 也就是说，0x6d 下没有任何进程加载 `/Library/GPUBundles/XnuCpuMetal.bundle`。这个 bundle 是每次 run 由 `copy-into.py` 拷进 Data 卷的。
   - desktop-drawn 和 dock-icons 失败（`e2e/desktop.png`：没有 Dock，Chrome 的页面是空白），很可能就是这个原因，但没有单独证实。
   - P1（0x6d，run `20261208-012807`）的 WindowServer 要用 remote 版的同一个 bundle 拿 Metal 设备。这次没有任何 `XnuCpuMetal` 行，WindowServer 在 CoreDisplay 里 abort 了 17 次，没有桌面（9.7）。
   - 没有这一位时，是哪项检查拒绝了这个 bundle，**未核实**。可能是 Metal 自己的检查，可能是 AMFI 的库验证（dyld 的 @ 路径策略在同一个 run 里也变了，见第 3 条），也可能是因为 `/Library/GPUBundles` 没有受到保护（rootless.conf 有一行 `KernelExtensionManagement	/Library/GPUBundles`）。9.1 里 ghidra-dump 中的 Metal 没有相关字符串。`gpu/cpu-metal/README.md:10` 说插件靠 `CSR_ALLOW_UNRESTRICTED_FS` 才被信任，这两个 run 与它相符，只是相关，不能说明原因。
3. **XProtect 拒绝它的规则文件。**
   - XprotectService 打出 `Rule path is not System Integrity Protected: /Library/Apple/System/Library/CoreServices/XProtect.bundle/Contents/Resources/XProtect.yara`，然后是 `No usable yara rules available, failing`。屏幕上出现 “"XProtect" is damaged and can't be opened.” 的提示（`e2e/desktop.png`）。
   - `/Library/Apple` 是 rootless.conf 保护的 Data 卷位置（一行 `\t/Library/Apple`）。在 Mac 上，它由 `Templates/Data/Library/Apple` 带着 `SF_RESTRICTED` 和 `com.apple.rootless` 建立（9.3：payload 里这一项是 `0x80000`，属性值为空）。本镜像的 Data 卷上没有这些标志（9.4 的范围）。
4. **mobileassetd 写不进 `/System/Library/AssetsV2`。**
   - 日志有 `The attempt to create data vault failed, path: /System/Library/AssetsV2/com_apple_MobileAsset_DuetExpertCenterAsset , mode: 755, errno: 1`，还有 27 次删除失败、26 次移动失败（`NSCocoaErrorDomain Code=513`）。
   - 0x6f 下它打的是 4110 次 `[ROOTLESS_REPO_FIXUP]: Repairing: (/System/Library/AssetsV2)`。
   - `/System/Library/AssetsV2` 是 firmlink，它在 Data 卷上的目标在 Mac 上带存储类 `MobileAsset`（payload 的 `Templates/Data/System/Library/AssetsV2`）。这里同样没有。
   - e2e 的检查项里没有一项直接取决于它。
5. **XNU 里不看文件的那几处检查**（9.1）：0x2 关闭后，XNU 开始执行异常端口的身份保护（`osfmk/kern/ipc_tt.c:3909-3920`），也会多一份遥测（`osfmk/ipc/mach_port.c:2517-2522`）。这两个 run 的 26 + 17 份崩溃报告里没有 `EXC_GUARD`，所以没有迹象表明它们参与了失败，但也没有逐项排除。
6. **其他：**
   - Finder 被记了 1 次 crash（desktop-services-stable），但没有对应的 `.ips` 文件。
   - `no-bluetooth-spin` 为 SKIP：launchd 那条消息一次都没有出现。
   - 两者的原因都未查。

**判读：**

- 镜像这一层，即 System 卷上的标志，已经做好：launchd 和 XNU 的检查都通过。
- 0x6d 不能用，是因为另外三件事：
  - Data 卷上受 SIP 保护的位置没有标志：XProtect、mobileassetd 受影响，也可能是 GPU bundle 的原因；
  - 每次 run 拷进 Data 卷的 CPU Metal bundle 不被采用；
  - 测试用的 Chrome 的 helper 被 dyld 的安全策略拒绝。
- 第一件可以在构建时按同一份 rootless.conf 解决。后两件涉及每次 run 安装的第三方组件，要先读 AMFI 和 Metal 的代码，才知道正确的做法是什么。这时直接改代码再跑 run 去试，就是猜测参数，违反项目规则。
- 按要求，结果原样记录，交控制者裁定。

### 9.9 文档里的其他说法

- **ADR 0011 里的 `CSR_ALLOW_UNAUTHENTICATED_ROOT`**（Task 6 审查的 m5）：
  - 原文写“加载器加了这一位”（`:56`），步骤 5 也列了它（`:81`）。0x6f、0x6d 都不含这一位，XNU 也不检查它（9.1）。
  - apfs.kext 会不会检查它，未核实。
  - 已改：写明没有设这一位，未封印的卷照样启动。`:47` 的背景说明和 `:106` 的风险一并改。`:26` 的 stopgap 行补了 System 卷标志的现状。
- **`gpu/cpu-metal/README.md:10`**：原文说 macOS 靠 `CSR_ALLOW_UNRESTRICTED_FS` 信任 `/Library/GPUBundles/XnuCpuMetal.bundle`。
  - 9.8 第 2 条的两个 run 与这句话相符：0x6d 下没有任何进程加载这个插件，0x6f 下加载了。
  - 但 Metal 具体检查什么，未核实。
  - 已改：写明这里只有在 `CSR_ALLOW_UNRESTRICTED_FS` 时插件才被加载，并引用两个 run；拒绝它的是哪项检查（Metal、AMFI 的库验证，或未受保护的 `/Library/GPUBundles`），未核实（审查的 m1）。
- **`docs/plan.md`**：P3 行和 stopgap 表改为：System 卷的标志已经由构建写入，`CSR_ALLOW_UNRESTRICTED_FS` 仍然保留，原因见 current-issues。
- **`docs/current-issues.md`**：原来的未决行（“镜像没有 SIP 标志”）改写为现在的未决问题：0x6d 下用户空间的失败，附 9.7、9.8 的证据。
- `ROADMAP.md` 的 Code signing 一段，以及 `CSR_ALLOW_UNRESTRICTED_FS` 仍在使用，都仍然成立，没有改。
- 研究文档第 7 节和 `docs/audit/` 是历史记录，没有改。

### 9.10 处理与后续

- **提交（分支 `tmp/rootfix-t9`）：**
  - `7f33e6e` 是实验用的那一版：镜像构建步骤加上加载器的 0x6d。
  - 之后的提交把加载器改回 0x6f，删去测试中针对加载器的那一项，注释和文档按 9.7、9.8 改写。
  - 所以分支的最新提交可以单独合入：镜像的改动在 0x6f 下是 22/0。
  - 再用 0x6d 时，只需重新应用 `7f33e6e` 里 `loader/boot.c` 那一处，以及那一项测试。
- **合入时：** 共享 golden 要用合入后的 `build-container.sh` 重建，或换上本任务的 golden。加载器仍是 0x6f，新旧 golden 都能启动。
- **用户的决定（2026-12-08）：暂缓，保持 0x6f，暂不立项。** 控制者向用户说明了以下几点：0x6f 是 `csrutil disable` 去掉 `CSR_ALLOW_APPLE_INTERNAL`；0x6d 只是重新打开文件系统保护；它暴露出三处与真机的不同（9.8）。用户的答复是：“暂缓，保持 0x6f”。`docs/current-issues.md` 的那一行仍然开着。
- **将来重新拿起时，要做的事，按顺序：**
  1. **Data 卷上受保护的位置。** 构建时按同一份 rootless.conf 设置，路径经 `/usr/share/firmlinks` 换算到 Data 卷。验证可以离线做：与 payload 里 `Templates/Data` 下的 FLG 和 XAT 比对。
  2. **AMFI 的 dyld 策略。** 用 Ghidra 读 KDK 中的 AppleMobileFileIntegrity.kext，加上开源的 dyld（`ProcessConfig::Security`），弄清何时拒绝 @ 路径展开。还要弄清这里的 Chrome 为什么没有 team ID。
  3. **Metal 对 `/Library/GPUBundles` 的检查。** 弄清 Metal 加载 GPU bundle 时检查什么：是要求该位置受 SIP 保护，还是要求存储类，或者别的条件。之后再决定 CPU Metal bundle 应该怎么安装。
  4. 以上都查清之后，再用 0x6d 跑 e2e 和 P1。
- **apfs.kext 的 getattr**：仍未核实（9.2）。9.7 的 run 已经表明，inode 里有这一位，XNU 的检查就会通过。
