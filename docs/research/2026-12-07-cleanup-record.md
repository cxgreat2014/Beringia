<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 2026-12-07 清理记录：旧树、run 和构建目录去了哪里

整理计划（[2026-12-06-project-consolidation.html](../superpowers/plans/2026-12-06-project-consolidation.html)）Task 10 的记录。
决定见 `docs/adr/0012-trees-branches-and-run-locations.md` 的 D4、D6，执行方式是用户 2026-12-07 的原话：旧树“能删的就删”，
run“按规则直接移”，构建目录“未引用的直接删除”。下文的日志都在整理证据目录
`/home/solar/beringia-work/evidence/consolidation-20261206/`（不在 git 里），简称“证据目录”。

本文不列被保留的 run id（基线除外）：文档里出现的 run id 会进入保护清单，列出来就会让它们永远留在 C:。

## 1. 旧树（D4）

2026-12-07 01:56–02:00（+0900）删除了 20 棵旧树。每棵删除前都重跑了 `tools/repo/tree_inventory.py`，结果为 0，
并核对了它的 bundle，然后才删（证据目录的 deleted-trees.txt，逐棵有一行）。“删”是直接 `rm`，没有移到计划原文写的
`D:\beringia-archive\trees-20261206\`：用户的原话是删，bundle 就是归档。

| 删除的树 | 备份（都在 `D:\beringia-backup-20261206\`） |
|---|---|
| `/home/solar/wt/` 下的 15 个独立克隆：apps、console、cpu、fb、fs、gpu-linux、gpu-xnu、halt、image、input、multi、perf、remote、stress、tboot | `<名字>.bundle` |
| `/home/solar/beringia-tidy`、`/home/solar/beringia-r0`、`/home/solar/beringia-tidy2` | `beringia-tidy.bundle`、`beringia-r0.bundle`、`beringia-tidy2.bundle` |
| `/home/solar/Beringia` | `home-beringia.bundle` |
| Windows 检出里的 `r0/wt/gpu12` | `windows-gpu12.bundle` |

- 各树的独有内容（独有提交、未提交改动、未跟踪文件、stash）在删除前已救进 gpu12 的 `.git`：
  `refs/heads/rescue/<tree>-20261206/*`，共 33 个 ref（`git for-each-ref refs/heads/rescue | wc -l`，2026-12-07）。
- 同一目录里还有各树的 `.patch`（未提交改动）和 `.tar`（未跟踪文件），以及 `backup.txt`（备份清单）。
- 清点工具不看 git 忽略的文件，所以各树的 `local.env` 单独存了：`D:\beringia-backup-20261206\local-env\<名字>.local.env`，19 份。
- 这些树的构建目录 `/home/solar/beringia-work/wt/<tree>/build` 一起删了（每个 540–795 MB，构建产物，没有备份）。
- `/home/solar/beringia-work/wt/<tree>/` 里构建目录之外的遗留（日志、笔记、xnu-src、apfsprogs 克隆等，共 15 个目录和 1 个文件，
  约 16 GB，其中 gpu-linux 15G）在 02:00 删除。删之前存了 `D:\beringia-backup-20261206\wt-leftovers\`：`apfsprogs.bundle`、3 个 patch、
  `small-files.tar.gz`（658 个小于 2 MB 的文件，不含测试用的 ssh 私钥）和 `SHA256SUMS`。
- gpu12 的 `origin` 改指 `/mnt/d/beringia-backup-20261206/beringia-tidy2.bundle`，`origin/*` 的 ref 保留。
- 留下的树：`/home/solar/wt/gpu12`（持有 `.git`）、`/home/solar/wt/gpu-main`、`/home/solar/wt/main-integrate`，
  以及各任务临时的 `tmp-*` worktree。`/home/solar/beringia-work/wt/` 下只剩 gpu-main 和 gpu12。

## 2. run（D6）

规则：保留 **最近 10 个 run ∪ 保护清单 ∪ 基线 `20261207-012709`**（`docs/baseline.md`），其余从
`/mnt/c/Users/solar/xnu-work/runs/` 移到 `D:\beringia-archive\runs\`（WSL 路径 `/mnt/d/beringia-archive/runs/`）。
移动不是删除：run 目录整个搬过去，内容不变。

工具是 `tools/docs/archive_runs.py`（测试 `tests/tools/test_archive_runs.py`）：

- 保护清单由它自己算：对仓库工作树里所有 `*.md`、`*.html`（已跟踪的，以及未跟踪且未被忽略的）调用
  `tools/docs/check_evidence.py` 的扫描，取被引用且在 runs 目录里的 run id，和 `--protect-list` 是同一份逻辑。
- 目录里有 `armed` 文件（`armed.*` 不算）的 run，runq 的 running/、pending/ 里有作业在 `cwd=` 或 `cmd=` 里提到的 run，
  以及 id 不早于某个正在跑的作业开始时刻（`started=`，没有就用 `submitted=` 或作业文件的修改时间）的 run，算正在使用，
  不动：最后这条让作业自己新建的 run 即使不在最近 10 个里也留着。
- 默认只打印计划；加 `--apply` 才移。逐个 run 先复制（边读边算 sha256），再比对两边的文件清单、类型、大小和链接目标，
  并逐个文件重算副本的 sha256，全部一致才改名到位、删除源目录。任何一步失败就停下，已移走的照常记录。
- 显式点名一个规则要保留的 run，它报错退出（退出码 1），什么都不改。
- 每移走一个，就在 `docs/runs-archived.txt` 写一行 `<id> /mnt/d/beringia-archive/runs/<id>（移动于 <日期>，<备注>）`；
  同一个 id 已有的行被替换，不会重复。

2026-12-07 的执行（在 work-144hz `ea96cbe` 的工作树里）：

```
python3 -I tools/docs/archive_runs.py --runs /mnt/c/Users/solar/xnu-work/runs --dest /mnt/d/beringia-archive/runs \
  --protect 20261207-012709 --note "Task 10"            # 计划：证据目录 task10-runs-plan.txt
python3 -I tools/docs/archive_runs.py ... --apply       # 同样的参数；日志：证据目录 task10-runs-apply.txt
```

- 执行时 runs 目录有 96 个 run。保护清单 53 个（扫描了 101 份文档）。runq 里有一个作业在跑，pending 为空；
  它的 `cwd=`、`cmd=` 没有提到任何 run，最新的 run 本来就在最近 10 个里。
- 保留 56 个：最近 10 个、保护清单、基线三者的并集。
- 移走 40 个，共 49281471113 字节（45.9 GiB），03:42–03:56 完成，每个都通过了逐文件 sha256 校验。id 和去向逐行写在
  `docs/runs-archived.txt` 末尾，备注为“Task 10”。事后另行核对（证据目录 task10-runs-verify.txt）：40 个都在 D:，
  各自的 `du -sb` 和移动前相同；runs 目录里一个也不剩，还有 56 个；再跑一次计划，要移的是 0 个。
- 空间（`df -h`）：D: 剩余从 54G 降到 7.7G，已经满了，下一次按规则移动前要先腾空间；工具在每个 run 复制前检查，放不下就停
  （保留 1 GiB 余量）。C: 剩余移动前后都是 52G：40 个目录在 C: 上确实没有了（Windows 侧也只列出 56 个），空间却没有
  释放出来，原因未核实。可能是系统还原的卷影副本保留了被删文件的块，要用管理员权限的 `vssadmin list shadowstorage` 查。
- 仓库里没有任何文件（文档或代码）提到这 40 个 id，`docs/runs-archived.txt` 除外（`git grep`，移动之后）。
- 检查器对全部文档（工作树里所有 `*.md`、`*.html`，加上 `docs/runs-archived.txt`）报 DANGLING 299。对 Task 10 改动之前的树
  （`ea96cbe`，它的 runs-archived.txt 里还没有这 40 个 id）、同一组文档、同一个 runs 目录是 300，两边逐行相同，只差本次在
  ADR 0012 里改掉的 docs/status.md 一条。所以这 299 条都是此前就有的（不存在的旧 run、改名或尚未产出的路径、别的仓库的
  commit），没有一条来自这次移动。输出在证据目录的 task10-check-evidence-all-docs.txt 和 task10-check-evidence-all-docs-before.txt。
  本记录落地前在 work-144hz `48acded` 上重跑，是 DANGLING 295：少掉的 4 条是 wedge 计划引用的 tests/host/wedge-check.sh，
  之后的提交建了它；其余逐行相同（证据目录 task10-check-evidence-all-docs-fix1.txt）。
- 以后按规则清理，用同样的命令（`--note` 写当次的来由；`--dest` 自 2026-12-07 起是 `/mnt/e/beringia-archive/runs`，见第 6 节），
  但要注意两点：
  - 保护清单来自运行它的那棵树的文档（当前目录所在的仓库，或 `--repo` 指定的），所以要在 `/home/solar/wt/gpu-main`
    （work-144hz）里运行，或在检出 work-144hz 最新提交的树里运行。在旧提交或别的分支上运行，那里没有的文档引用就保护不到。
    新的文档引用会自动进入保护清单。
  - Windows 检出里的 CLAUDE.md（D6 一节）规定每次迁移都要用户确认：先跑不带 `--apply` 的计划给用户看，得到同意再加 `--apply`。
- 移动开始后的任何失败（复制或校验失败、放不下、读不了 runq、写不了 `docs/runs-archived.txt`）都以退出码 3 停下；
  已移走却没能记进清单的 run，会在 stderr 上写明 id、去向和要补的那一行。

## 3. 构建目录

Task 9 列出 19 个构建根，14 个没有被引用（证据目录的 build-roots.txt）。2026-12-07 03:43 删除了这 14 个，每个删除前都按
build-roots.txt 的范围重查了一遍引用（各树的 `local.env`、runq 的 pending/running 作业和 config/README、
`r0/scratchpad/gpu12-agent/*.sh`、`beringia-work/p1/*.sh`、gpu-main 和本任务工作树的 scripts/gpu/tests/tools 与 `git grep`）。
没有新出现的引用。唯一的命中是 build-artifact-hygiene 研究文档第 35 行把 build-main-final 当作一次性目录的例子，
Task 9 已把它列为泛指（build-roots.txt 第 42–44 行），不是引用。日志：证据目录的 task10-build-roots-deleted.txt。

| 删除的目录（`/home/solar/beringia-work/` 下） | 字节 |
|---|---|
| build144 | 119376923 |
| build144-b3 | 1746638 |
| build144-defer-event | 117832217 |
| build144-display-diag | 1551149 |
| build144-g0 | 1584469 |
| build144-g1 | 1690517 |
| build144-map-compare | 1558181 |
| build144-memfd-control | 1551293 |
| build144-ringfix | 117832073 |
| build144-ringfix-cpuicons | 117832361 |
| build144-serial | 117832217 |
| build144-stable-display | 1550589 |
| build-main-final | 117867083 |
| wt/gpu12/build-check | 2745827 |
| **合计** | **722551537（约 689 MiB）** |

- build-main-final 里两份手写脚本 `net-host-check.sh`、`net-proxy-check.sh` 先复制到证据目录的
  build-main-final-scripts/（带 SHA256SUMS，已校验）。它的 `uncommitted.patch` 逐文件 patch-id 与 `c8882aa` 相同，没有另存。
- 没动的 5 个：`wt/gpu-main/build`（当前构建根）、`build`（旧默认构建根，仍有脚本默认值和 `local.env` 引用）、
  `wt/gpu12/build`（gpu12 归档入口用）、`build144-b4` 和 `build144-family`（被研究文档引作证据）。

## 4. 没有处理的

- `/home/solar/beringia-work/runs`（ADR 0012 的风险一节）：不是 run 的位置，本任务没有动它。
- run 迁到 ext4 是另一项工作（ADR 0012 D6）。

## 5. 磁盘缓解 2026-12-07

计划任务 `BeringiaDiskWatch`（Windows 检出的 r0\diskwatch\diskwatch.py）在 10:52 报 C: 剩 41.2 GiB、D: 剩 22.1 GiB，都低于 50 GiB。
用户事先授权：低于 50 GiB 时把项目数据挪到 E:，只挪不删，不用再确认，挪完更新文档里的路径。本节只记 C:，D: 由另一个任务处理。

- **挪了什么**：`/mnt/c/Users/solar/xnu-work/runs/` 里 53 个 run，共 48807878218 字节（45.46 GiB），挪到 `E:\beringia-archive\runs\`
  （WSL 路径 `/mnt/e/beringia-archive/runs/`）。时间是 11:30–12:24，从大的挪起。按 §2 的规则一个也挪不了：不在最近 10 个和基线里的
  run 全都被文档引用。所以 `tools/docs/archive_runs.py` 加了 `--include-cited`：被引用的 run 也挪，但最近 10 个、基线、`--protect`
  指定的和正在用的不挪。文档还是按 id 引用这些 run，检查器通过 `docs/runs-archived.txt` 里的行找到它们（备注“磁盘缓解 C:”）。
  每个 run 的复制、核对（文件清单、大小、逐文件 sha256）和删源都和 §2 一样，由工具完成。命令（在本任务的 worktree 里，每次一个 id）：

  ```
  python3 -I tools/docs/archive_runs.py --runs /mnt/c/Users/solar/xnu-work/runs --dest /mnt/e/beringia-archive/runs \
    --protect 20261207-012709 --include-cited --note '磁盘缓解 C:' --apply <id>
  ```

- **文档里写了完整路径的**只有一处：`docs/superpowers/plans/2026-12-06-p1-present-root-cause.md` 第 100 行的 console.log 路径，已改成 E: 上的路径。
- **空间**（Windows 侧 DriveInfo 的 AvailableFreeSpace）：开始前（11:28）3.80 GiB，12:21 挪完 52 个后是 36.3–41.1 GiB，12:26 是 66.30 GiB。最后这段上涨里约 9.7 GiB 来自同一时刻 WSL 重启：vhdx 的实际分配从 478.76 GiB
  降到 469.06 GiB。还有 1 个可挪的 run 没挪成：一个 wedge 作业让 WSL 反复重启，复制两次都被打断，源目录没动，临时副本也已清掉。
  更早一次尝试（11:05–11:21）没挪成：另一个复制任务把 E: 写满（只有 1.3–4 MB/s）。那个任务暂停之后，速度约 35 MB/s。
  占用最多的是 WSL 虚拟盘 ext4.vhdx：文件 487.74 GiB，实际分配约 478 GiB。在 WSL 里删文件不会让它缩小，要关掉 WSL 再压缩，这由用户决定。
  12-07 这段时间 C: 剩余空间掉得快，原因有两个。一是每个新 run 都带一份 2.6 GiB 的整机控制台日志：watchdog 把 wsl-console.log 整个复制进 run 目录，
  出事故时再复制一份。二是内存提交逼近上限，自动管理的页面文件随之变大，剩余空间几秒内能来回摆动约 16 GiB。
  这次挪走 run 之后，空间确实回来了（第一个 run 挪完，3.36 GiB 变成 8.88 GiB）；§2 里“移走后 C: 不涨”的原因仍未核实。
- **没处理的**：最近 10 个 run 和基线留在 C:。`r0\archive` 约 0.02 GiB、`r0\plan-archive` 约 0 GiB，太小，没挪。
  完整报告在 Windows 检出的 r0\diskwatch\relief-20261207-1052.md。

## 6. D: 盘清理

2026-12-07 10:31–16:20（+0900）。用户原话：“D盘过时数据、日志数据、冗余备份清理一下”；“不常用的有价值的数据可以存到E盘去，
无价值的冗余备份直接删除”。清点 D: 之后拟了逐项清单，用户确认后执行。清单之外的目录（`D:\ws\host-notes\`，Windows
计划任务 assistwatch 在用；`D:\Cage`、`D:\WSL`；与 Beringia 无关的目录）没有动。

E: 是一块 USB 移动硬盘（Seagate Portable 4 TB，exFAT），归档在 `E:\beringia-archive\`（WSL `/mnt/e/beringia-archive/`），
盘没接上时这些数据不可用。

### 找到的旧 run

清点 D: 时找到了第 2 节之前那次查找（`docs/runs-archived.txt` 文件头）没有覆盖的三处 run：`D:\xnu-work\runs`（343 个，
2026-11-26..12-04）、`D:\xnu-work-archive`（2 个）、`D:\ws\evidence\runs`（3 个）。`docs/runs-archived.txt` 里标 †
（未找到副本）的 20 个 id 有 19 个、标 ‡（只剩统一日志）的 28 个 id 全部，在这里有完整的 run 目录；只有 `20261204-051045`
仍然没有找到。这 47 行改成了 E: 上的位置，README、ROADMAP、`docs/plan.md`、`docs/current-issues.md`、
`docs/zh-CN/README.md` 去掉了它们的 †/‡ 标记，图例改为指向 E: 上的归档。依赖这些 run 的结论没有因此重新核实。

### 移到 `E:\beringia-archive\`

做法：Windows 侧 robocopy（`/E /COPY:DAT /DCOPY:T /R:1 /W:1 /MT:4`）复制。每个来源复制完，两边各列一遍全部条目的
“相对路径|字节数”（目录记 D），排序后逐条比较，完全一致才删源；run 按目录逐个比较，比完一致就删这一个，不一致的不删。复制前
查过：这些目录里没有名为 `armed` 的文件，runq 没有正在跑或排队的作业，四处 run 的 388 个 id 互不重复；E: 上另有第 5 节从 C:
移来的 53 个 run，与这 388 个 id 也不重叠。11:28–12:30 应控制者要求暂停过复制（C: 告急，第 5 节要用 E: 的带宽），重跑时 robocopy
跳过已复制的文件；核对都在复制全部结束之后做。日志和每项的
比较结果在 Windows 检出的 `r0/scratchpad/sdd/2026-12-06-project-consolidation/dclean/`（不在 git 里）。

| 来源 | 目标（`E:\beringia-archive\` 下） | 比较结果 | 字节 |
|---|---|---|---|
| `D:\xnu-work\runs\`（343 个 run，2026-11-26..12-04） | `runs\` | 343 个一致并删源（最后一个由控制者完成，见下） | 177844114655 |
| `D:\beringia-archive\runs\`（第 2 节 Task 10 移来的 40 个） | `runs\` | 40 个一致并删源 | 49281471113 |
| `D:\xnu-work-archive\` 的 2 个 run | `runs\` | 一致并删源 | 6040702780 |
| `D:\ws\evidence\runs\` 的 3 个 run | `runs\` | 一致并删源 | 433452138 |
| `D:\beringia-archive\macos-logs\`（按 run 存的 macOS 统一日志） | `macos-logs\` | 一致并删源 | 2636976785 |
| `D:\beringia-archive\macos25A353-intel\`（Apple 资产） | `macos25A353-intel\` | 一致并删源 | 6490203801 |
| `D:\macos25A353\full-payload\`（51 个文件，见下） | `macos25A353-payload\` | 一致并删源 | 7808850260 |
| `D:\beringia-backup-20261206\local-env\`（19 份 local.env）、`wt-leftovers\small-files.tar.gz` | `backup-20261206-keep\` | 一致并删源（small-files.tar.gz 的 sha256 与原 SHA256SUMS 相同） | 5140696 |
| `D:\beringia-25A353-disk\compact-vdisk.txt`（diskpart 脚本） | `notes\` | 一致并删源 | 118 |
| **合计** | | | **250540912346（233.3 GiB）** |

### 删除

删前核对：两个备份目录的 25 个 git bundle（`D:\beringia-backup-20261204` 3 个，`D:\beringia-backup-20261206` 22 个）共
260 个 head 行，`git bundle list-heads` 列出的每个 sha 都在 `git -C /home/solar/wt/gpu12 rev-list --all` 里。
`wt-leftovers\apfsprogs.bundle` 是 apfsprogs 仓库的（下面两个提交号属于 apfsprogs，不在本仓库）：它的 tag v0.2.1（acabdd5）在本地镜像
`/home/solar/beringia-work/deps/apfsprogs-v0.2.1` 里，HEAD 58fdf52 是有缺陷的旧补丁版本，修正版在
`tools/disk/apfsprogs/0001-mkapfs-several-volumes-with-roles-and-a-volume-group.patch`。

gpu12 的 `origin` 远端指向 `beringia-tidy2.bundle`，有 7 个提交只能经由 `origin/*` 到达。删 bundle 之前，为每个
`origin/<name>` 建了 `refs/heads/rescue/gpu12-origin-20261207/<name>`（9 个：cage-main、draft5、draft5t1、draft6、
draft6t1、main、tidy、wip/cpu-metal-binary-archives、work-gpu12；`origin/HEAD` 是指向 `origin/tidy` 的符号引用，没有单建），
然后 `git remote remove origin`（`branch.tidy` 的上游设置随之去掉）。`git rev-list --all` 前后都是 665 个提交，那 7 个都还可达。

| 删除的 | 文件数 | 字节 |
|---|---|---|
| `D:\beringia-backup-20261204\`（3 个 bundle、main-untracked.tgz、main-worktree.patch） | 5 | 3971359 |
| `D:\beringia-backup-20261206\` 的 `*.bundle` | 22 | 24172940 |
| 同上 `*.patch`（各树的未提交改动） | 21 | 2013765 |
| 同上 `*.tar`（各树的未跟踪文件） | 18 | 2324480 |
| 同上 `backup.txt` | 1 | 10806 |
| `wt-leftovers\` 的 apfsprogs.bundle、apfsprogs-58fdf52-mkapfs-volumes.patch、两个 xnu-abi-sync-variant-*.patch、SHA256SUMS | 5 | 269660 |
| **合计** | **72** | **32763010** |

`D:\beringia-backup-20261206\` 里留下的 `local-env\`（19 份 `local.env`）和 `wt-leftovers\small-files.tar.gz` 是唯一副本，移到了
`E:\beringia-archive\backup-20261206-keep\`（上表），之后目录整个删除。第 1 节里“备份在 `D:\beringia-backup-20261206\`”
的 bundle 因此已不存在：各树的独有内容在 gpu12 `.git` 的 `rescue/*` 分支里。

`D:\macos25A353\full-payload\`（51 个文件）只有在 WSL 资产里有逐文件相同的副本时才删。
`/home/solar/beringia-work/assets/25A353/installer/` 的 `ota-25A353-full/` 和其他子目录里都没有 payload 文件，按
payload.000、.003、.050 的字节数在整个 `/home/solar/beringia-work/assets` 里也找不到，所以没有删，按清单的退路移到了 `E:\beringia-archive\macos25A353-payload\`（上表）。

### 空间

| 盘 | 之前空闲 | 之后空闲 |
|---|---|---|
| D: | 8066314240（7.5 GiB） | 258524057600（240.8 GiB；控制者删完 20261201-233146 后 241.0 GiB） |
| E: | 3487740067840（3.17 TiB） | 2831666380800（2.58 TiB） |

E: 的“之后”还包含第 5 节同一天从 C: 移来的 53 个 run（48807878218 字节）。exFAT 按簇分配，E: 上实际占用比上表的字节数多。

### 以后

- 按 ADR 0012 D6 移 run，`--dest` 用 `/mnt/e/beringia-archive/runs`（ADR 已改）。E: 没接上时不要跑：工具会自己建
  `--dest`（`tools/docs/archive_runs.py:408` 的 `os.makedirs`），不会发现它不在 E: 上；先确认
  `/mnt/e/beringia-archive/runs` 存在。
- 从 D: 移来的 run 里，`docs/runs-archived.txt` 只逐行列了上面的 47 个和第 2 节的 40 个；其余的在
  `/mnt/e/beringia-archive/runs/<id>/`，研究和计划文档引用它们时检查器仍按不存在报出（全部文档 DANGLING 287，与清理前逐行相同；其中 run 引用涉及 135 个 id，
  97 个就在这些 run 里）。
- `20261201-233146`：本任务删它时，删源进程删掉 10 个文件后中止（E: 副本在删除开始前已与完整的源逐条比对一致），
  第二遍核对因 D: 上只剩真子集而报不一致，按规则没有再删。控制者随后把 D: 上剩下的 963 个文件逐个与 E: 比对（相对路径、大小、
  SHA-256；其中 `e2e\log.` 以点结尾，要用 `\\?\` 路径访问，两边都是 365 字节、SHA-256 相同），全部一致后删除这个目录，
  并删掉变空的 `D:\xnu-work\runs`、`D:\xnu-work`（日志：Windows 检出的
  `r0/scratchpad/sdd/2026-12-06-project-consolidation/dclean/finish-233146.txt`）。所以 343 个 run 都已移到 E: 并从 D: 删除。
- 按清单留在原处的：`D:\ws\evidence\` 里其余的空目录和标记文件；`D:\macos25A353\` 在 payload 移走后是空目录，不在清单的空目录名单里，没删。
- `20261204-051045`（ADR 0012 里的旧里程碑 run）在 D: 上也没有找到，`docs/runs-archived.txt` 里仍是“已不存在”。

## artifact-dedupe 的存量迁移（2026-12-08）

证据目录：`/home/solar/beringia-work/evidence/artifact-dedupe-20261208/`（`summary.txt`）。

| 位置 | 迁移前 | 迁移后 / 删除 |
|---|---|---|
| C: `xnu-work/boot-visual` | 2,883 BMP、5,942,603,756 字节；1,630 个不同画面 | 2,882 张转为 PNG（64,142,469 字节），删除 5,940,379,628 字节；1 张 `20261206-145440/viewer/cap-1796536485375.bmp` 数据不足，保留并记录 |
| C: run 目录旧 raw | 207 个、847,872,000 字节 | 全部删除；9 个 PNG 按 raw 重写为 RGBA |
| WSL `beringia-work/evidence` | 592 BMP、2,056,223,968 字节；395 个不同画面 | 全部转为 PNG（30,141,729 字节），BMP 全部删除；0 个 raw |
| E: 归档 raw | 733 个、4,421,427,200 字节 | 全部删除；12 个 PNG 按 raw 重写为 RGBA；0 个失败 |
| C: 30 个 run 的 `logarchive` | 23,580 个文件、7,015,366,772 字节 | 共享存储 1,390 个文件、约 719 MiB；每 run 只留 `refs.tsv`；000931 的 refs 893 条数据行，解码归一化 SHA-256 `a9995b47…`（622,456 行） |
| 13 个 `boot-visual` 目录 | C: 上约 5.6 GiB | 复制到 `E:\beringia-archive\boot-visual`（381 MiB），`diff -r` 为 0 后删除 C: 源 |
| E: 169 个 run 的 `logarchive` | 169 份相同 dsc 共 25.97 GiB；uuidtext 约 10.8 GiB | dsc 169/169 已共享：每 run 的 dsc 删除，E: store 保留一份 157.4 MiB。uuidtext 170/170 个 run 已共享（known-map 快速路径 + 前台分块补齐），E: store 目前 3.2 GiB；剩余 0 |
| Task 8 真实移动 | run `20261207-121012` 50 个文件、59,212,529 字节 | `mirror_refs` 复制 23,568,941 字节；run 移到 E: 后 assemble 885 个文件、解码 607,774 行，归一化 SHA-256 `e67c94fc…` 与原始一致；`docs/runs-archived.txt` 已记录 |

**范围决定**：截图去重按目录（`frames.tsv` 的 `file` 列只支持本目录）；语义命名的 e2e raw 不去重不改名，只核对后删 raw；`gputrace` 的 `cC-tT-WxH-fF-ROLE.raw` 是 GPU texture 快照，不是截图，且 `snap2png.py` 丢 alpha，排除在本计划外。

**执行记录**：C 的 `logarchive` 第一次 apply 在 E raw 同时运行时遇到一次瞬时 OSError ENOMEM（无文件丢失、无 `.tmp`），随后续做成功。WSL evidence 的目录由 root 的 harvest 创建，迁移以 root 执行。E 的 `logarchive` 改用“一次一个 run、一个 Python 进程”的分块迁移，并在块间 drop caches；dsc 已全部共享。uuidtext 阶段用 known-map 快速路径（1,039 个已知路径，36 个冲突剔除，116,334 个文件命中，其中 115,751 个已在 E: store、583 个从 C: store 复制，只有 3,824 个新文件 / 2.37 GiB 需要读取；抽样 20/20 哈希一致），之后用前台 8-run 分块补齐剩余 run；最终 170/170。中断的 run `20261202-134105` 在 refs 写完后被修复（438 个文件，assemble 927，解码 753,820 行）；所有 run 的 assemble/解码抽样通过，无数据丢失。

## 7. 2026-12-12：旧镜像、已合并的分支（用户逐项决定）

**系统镜像**（`$BERINGIA_ASSETS`，即 `/home/solar/beringia-work/assets/25A353/`；不在 git 里）：

- 根治计划 Task 9 构建的容器（带 SIP 标志）从临时目录 `/home/solar/beringia-work/wt/tmp-rootfix9/golden/` 移到
  `$BERINGIA_ASSETS/system.container.img`，成为正式的冷镜像。移动前核对 SHA-256：
  `486dac20a1fec078d9be76733faa13b79b713e09609d9b7a2dae8aef1e4e00e7`，与 warm 镜像的 provenance 里的 `cold_sha256` 相同。
  provenance 的 `cold_image=` 一行仍是预热当时的旧路径，这是当时的记录，没有改。
- 删除（用户决定不留存档）：原来的 `system.container.img`（2026-12-07，Task 9 之前构建，没有 SIP 标志）、
  `system.golden.img`（2026-11-28）、`system.container-20261203.img`。WSL 磁盘可用空间 438 GiB → 531 GiB。
- 留下的：`system.cryptex.img`（构建输入）、`system.container.img`（冷镜像）、`system.warm.img` 和它的 provenance。

**分支与工作树**：下列分支都已是 main 的祖先（`git merge-base --is-ancestor`），用 `git branch -d` 删除；括号里是删除时的提交。

`feat/launcher`（`2fa3b5d`）、`tmp/boot-t1`（`f51438f`）、`tmp/boot-timeline`（`6d271fb`）、`tmp/buffer-meter`（`5ff25be`）、
`tmp/display-docs`（`c527905`）、`tmp/display-hops`（`ff99e97`）、`tmp/display-meters`（`56965b7`）、`tmp/display-ops`（`2259d60`）、
`tmp/display-thread`（`b4f09f9`）、`tmp/dzn-upload-bufs`（`6c4708f`）、`tmp/surface-root`（`c540029`）、`tmp/surface-sync`（`a8e51cb`）、
`tmp/warm-golden`（`51fc522`）、`tmp/wedge-docs`（`9f96d1d`）、`tmp/wedge-t3`（`8cb3fb7`）。

工作树 `/home/solar/wt/` 下的 `launcher`、`tmp-boot1`、`tmp-warm`、`tmp-wedge3` 一并移除（`tmp-boot1` 里两个未跟踪文件与 main 的同名文件逐字节相同）。
`tmp/conslog-e` 的一个提交核对后合入 main：它写的数字对着 `E:\beringia-archive\console-logs\run-console-dedupe-20261207.tsv`
和磁盘上的文件核对过（119 份副本，大小与 SHA-256 全部相符；C: 11 份、E: 108 份；保留的字节从 0 接到 2,815,461,811）。

还在的：`main`、工作分支 `tmp/world-switch`（工作树 `tmp-display`）、`rescue/image-20261206/wip`（待审查）。
各工作树在 `/home/solar/beringia-work/wt/` 下的构建目录没有动。

## 2026-12-15 的删除（用户 2026-12-15 逐项确认）

记录：`r0/scratchpad/sdd/2026-12-15-cleanup/deletions.log`。删除前确认没有加载的模块、没有运行中的任务。

- `E:\beringia-archive\images\`：12-03、12-12 换下的四个镜像（`system.container.img.pre-202612031559`、`.pre-202612031744`、
  `.pre-202612120610`，`system.warm.img.pre-202612120610`，各 40 GB）及其 `.provenance` 和 `SHA256SUMS`；目录随之删除。
- `/home/solar/beringia-work` 的遗留：`restore-cryptexes`（12-14 留下的 `bootstrap.img.tmp` 等，30 GB；`beringia image cryptexes`
  下次自己重建）、`tmp-dyld`（5.5 GB）、`icon-caches`（工具已于 `b29c482` 删除）、`c0-*`、`c1-vail2`、`c2-*`、`cleanup-*`、
  `integrate`、`filter-repo-20261207`，和顶层 25 个旧脚本、日志（`run-*.sh`、`msg-*.txt`、`viewer.log` 等）。
- `build144-b4`、`build144-family` 被研究文档和 ROADMAP 引作证据：先打成 `E:\beringia-archive\evidence\build144-20261215.tar`
  （`tar --compare` 一致，sha256 在同目录 `SHA256SUMS`；套接字文件不入包），再从 WSL 删除。文档里的
  `build144-b4/...`、`build144-family/...` 路径现在在这个包里。
- 配置备份：gpu-main 的 `local.env.before-25f80-20261214`、`.before-mem16-20261212`、`.before-stock-20261212`，
  `beringia-work/local.env.bak-20261130`，`C:\Users\solar\.wslconfig.bak-*` 六份和 `.wslconfig.lead-overwrite-20261212`。
- 工作树 `/home/solar/wt/main-integrate`（分离 HEAD `e79eb0c`，已是 main 的祖先，没有未提交的改动）；`gpu12` 没有动。
