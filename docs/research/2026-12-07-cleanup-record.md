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

2026-12-07 的执行（在 work-144hz `998524d` 的工作树里）：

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
  （`998524d`，它的 runs-archived.txt 里还没有这 40 个 id）、同一组文档、同一个 runs 目录是 300，两边逐行相同，只差本次在
  ADR 0012 里改掉的 docs/status.md 一条。所以这 299 条都是此前就有的（不存在的旧 run、改名或尚未产出的路径、别的仓库的
  commit），没有一条来自这次移动。输出在证据目录的 task10-check-evidence-all-docs.txt 和 task10-check-evidence-all-docs-before.txt。
  本记录落地前在 work-144hz `dca499d` 上重跑，是 DANGLING 295：少掉的 4 条是 wedge 计划引用的 tests/host/wedge-check.sh，
  之后的提交建了它；其余逐行相同（证据目录 task10-check-evidence-all-docs-fix1.txt）。
- 以后按规则清理，用同样的命令（`--note` 写当次的来由），但要注意两点：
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
