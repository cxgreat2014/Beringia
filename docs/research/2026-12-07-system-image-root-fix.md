# 系统镜像根治：研究记录

2026-12-07 起。计划见 [2026-12-07-system-image-root-fix.md](../superpowers/plans/2026-12-07-system-image-root-fix.md)。
本文按任务追加；第 1 节是 Task 1 的块分类，供 Task 2、4、5、8 使用。

## 1. rescue 分支 wip 的改动块分类（Task 1 Step 1）

**来源**：`rescue/image-20261206/wip`（`e099dba`，父提交 `4f3417f`）。`git cherry work-144hz 4f3417f` 没有 `+`。

**范围**：`git diff 4f3417f rescue/image-20261206/wip`，共 26 个文件、60 个块，另有 3 个文件改了模式。

**编号**：hN 按 diff 里的顺序编号，括号里是 `4f3417f` 一侧的起始行（`@@ -L`）。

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

4f3417f 之后 work-144hz 也改过其中 10 个文件。对这些文件，这里判的是 wip 的块，不是 work-144hz 自己的改动。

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

方法：`git diff 4f3417f rescue/image-20261206/wip -- FILE | patch -p1 --dry-run`，在 work-144hz `b8d7442` 上执行。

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
| ADR 0011、harvest.sh、run-files.sh、chrome-desktop.sh、gui-user.py、icon-caches.sh、launchd-disabled.py | 4f3417f 之后 work-144hz 没改过，全部可应用 |

### 1.3 需要后续任务注意、或由控制者裁定的点

**N1：Task 2 的文件清单缺了三个文件。** `tools/disk/icon-caches.sh`、`tools/disk/hosted-settings.py`、`scripts/run/chrome-demo.sh` 不在清单里，但它们都有挂载调用方性质的 T22 块：icon-caches h1 的注释和 h2/h3/h4、hosted-settings h1/h2 的 EROFS、chrome-demo h6 的第二次 hosted-settings。

- work-144hz 的 `icon-caches.sh harvest` 仍然直接 `mount -t apfs -o ro,loop`，不带 `vol=`（`tools/disk/icon-caches.sh:60`）。对容器，这只会挂上卷 0，即 System 卷；而 `/Library` 是 firmlink，`Library/Caches/com.apple.iconservices.store` 在 Data 卷上。所以 harvest 会在 `tools/disk/icon-caches.sh:62` 报 "no … in the copy" 退出。wip 的 h2/h3 改为经 container-mount.sh 挂载，修的就是这一点。
- `install` 的检查（`tools/disk/icon-caches.sh:86`）是 `[ -d "$mnt/System/Library" ]`。在容器的 Data 卷根上它很可能能通过，理由同 N4（未核实）。所以 wip 的 h4 是防御性的，不是修复。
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

**N4：Data 卷的根很可能带有 `System/Library`，所以 work-144hz 的检查很可能能通过（未核实）。**

（第一版写的是“work-144hz 会拒绝 Data 卷的根，cloudd 不会被停用”，那个说法很可能是错的，按下面更正。）

- **Data 卷的根下有什么。**
  - build-container.sh 的 Data 一趟对每个 firmlink 都 `mkdir -p "$t/$target"`，再把源路径的内容拷过去（`tools/disk/build-container.sh:158-161`）。
  - firmlink 清单取自源镜像的 `/usr/share/firmlinks`（`tools/disk/build-container.sh:95`）。其中有 `/System/Library/Assets`、`/System/Library/AssetsV2`、`/System/Library/PreinstalledAssets`、`/System/Library/PreinstalledAssetsV2`、`/System/Library/CoreServices/CoreTypes.bundle/Contents/Library`，同一脚本按路径设标志的 `case` 就列了它们（`tools/disk/build-container.sh:137-140`）。
  - rescue 的 ADR 0011 在 Data 一条里列了 `System/Library/Caches`（`rescue/image-20261206/wip:docs/adr/0011-apfs-container-image.md:131-132`）。
  - 这些目标是相对 Data 卷根的路径，所以 Data 卷的根下很可能有 `System/Library`。
- **各处检查因此很可能通过。**
  - `tools/disk/build-container.sh:186` 以 Data 卷的根调用 `launchd-disabled.py com.apple.cloudd`。work-144hz 的检查是 `isdir(root/System/Library)`（`tools/disk/launchd-disabled.py:29`），很可能通过，cloudd 能被停用。wip 的 launchd-disabled h1 只是多接受一种根，是防御性的。
  - 同理，`tools/disk/hosted-settings.py:124` 调用的同一个检查，以及 icon-caches 的 install 检查（`tools/disk/icon-caches.sh:86`），在 Data 卷根上也很可能通过。
- **为什么仍是未核实。** 目标路径来自源镜像的 firmlinks 文件，本任务不碰镜像。Task 3 Step 5 检查构建日志里没有 `could not disable com.apple.cloudd`（`tools/disk/build-container.sh:187` 失败时打印的那一行），才算核实。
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
