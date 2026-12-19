<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 计划台账

2026-12-07 建立（整理计划 Task 8）。每份计划一行。

**状态**只用四个词：

- `active`：没有做完，仍是这个问题的现行计划；
- `done`：各 Task 都有提交；
- `superseded`：由另一份计划接手；
- `abandoned`：明确放弃。

**对勾的规则**：

- 对每个 Task，先用 `git log --oneline -- <它创建或修改的文件>` 找到提交，再读提交说明和 diff stat。只有提交做了 Task 写的事，才勾上它的步骤，并在行尾附 commit。
- 写代码、跑它的测试、提交，这几类步骤随提交一起勾。
- 产物在仓库外的步骤（run、证据目录、仓库外的 `run-p1.sh`），只在已提交的文档里有记录时才勾。
- 例外：计划本身就把产物放在 git 外的（未跟踪的 CLAUDE.md、Claude 的记忆文件、证据目录），在磁盘上核实后就勾，证据栏写明位置。
- 拿不准的不勾，原因写在下面“未勾的步骤”里。
- commit 一律写 work-144hz 上的 sha，即 2026-12-07 rebase 之后的 sha。rebase 前后的对照见 `docs/research/2026-12-06-branch-reconciliation.md` §3。
- 文件名日期：2026-12-07 把 6 份研究文件、4 份计划和 1 份 spec 从 `2026-12-07-*` 改名为 `2026-12-06-*`，依据是各自首次提交的本地日期，都是 2026-12-06 +0900。改名文件正文里的日期（如“2026-12-07。”“2026-12-07 更正”）照原样保留。2026-12-07-system-image-root-fix.md（`56d5204`）和 2026-12-07-t22-container-port.md（`82aee0b`）的首次提交都在 2026-12-07 +0900，名字不改。

**名称**（2026-12-12）：显示路径验收测试（`tests/acceptance/display-acceptance.sh`，gate `display-acceptance`）原名 P1（`run-p1.sh`、gate `p1-gpu`、`P1_*` 变量），2026-12-12 改名；Route C 的四道真机 gate 原名 P1、P2、P3、soak，现在是 `capture-probe`、`capture-agent`、`capture-presenter`、`capture-soak`。done、superseded 的计划和研究记录保留原来的叫法，active 的计划已改（`2026-12-05-route-c-v1.md` 除外，它剩下的 gate 由 `2026-12-12-seamless-windows.md` 接手）。

## 台账

| 计划 | 状态 | 证据 | spec / 研究文档 |
|---|---|---|---|
| [2026-12-05-build-artifact-hygiene.md](2026-12-05-build-artifact-hygiene.md) | done | T1 `2df8e88`、T2 `27d268a`、T3 `cee937f`、T4 `a55a4ec`、T5 `98000a6`、T6 `7855a76`、T7 `3739ab0`、T8 `f5ea4f2`、T9 `e2781fa`（实施记录在 spec 的 §7）。各 Task 都有提交，所以是 done；但计划的目标“真机门禁只消费带 manifest 的产物”对 P1 入口不成立：整理计划 Task 9 在 2026-12-07 实测，`scripts/run/p1/run-p1.sh` 默认装入的 bundle 所在目录 remote-client-perf 没有 manifest.json，而 p1-gpu 的 preflight 检查的是标准的 remote-client 目录。补齐不属于这份计划，登记在“待办” | spec `docs/research/2026-12-05-build-artifact-hygiene.md` |
| [2026-12-05-route-c-v1.md](2026-12-05-route-c-v1.md) | active | A1 `62041c3`、A2 `900d83c`、A3 `19eaa9e`、A4 `b7fe849`、B1 `5c083be`、B2 `7b9a3cb`、B3 `60c2375`、C1 `a4bc3f6`、C0 `15d198f`、C2 `561a2f4`、C3 `3487bb6`（仅 Step 1、2、5）、C4 `7b1b590`。没做完的是 C3 的真实 gate：`docs/research/2026-12-05-route-c-update.md:3` 记“every real gate is PENDING” | `docs/research/2026-12-05-route-c-capture-plan.md`、`docs/research/2026-12-05-route-c-coverage-audit.md`；记录 `docs/research/2026-12-05-route-c-update.md`、`docs/research/2026-12-05-route-c-v1-acceptance.md` |
| [2026-12-06-144hz-readback-zerocopy.md](2026-12-06-144hz-readback-zerocopy.md) | done | T1 `712fc86`、T2 `a76b038`、T3 `067ad79`、T4 `3e2f5f4`（不含 Step 5）、T5 `9e993bd`。T4 的 Step 5（E4 探针实验）由 [2026-12-06-vail-recheck.md](2026-12-06-vail-recheck.md) 接手；E1–E3 的测量 run 列在 [2026-12-06-readback-cost-runs.md](2026-12-06-readback-cost-runs.md) 的 Task 4–6 | spec `docs/research/2026-12-06-p1-present-root-cause.md`；产出 `docs/research/2026-12-06-b4-capability-probe.md`、`docs/research/2026-12-06-zero-copy-protocol.md` |
| [2026-12-06-boot-black-screen.md](2026-12-06-boot-black-screen.md) | done | T1 `e4004d8`；T2 `841361d`、`4146e56`、`5c089ed`；T3 证据 run `20261207-213750`（不进 git）；T4 `4484d51`。结论：27.19–43.3 s 的黑来自 guest 提交的画面（排除 gpud→viewer），但在判读表第 1、2 行之间未判定，缺 25.3–43.3 s 的窗口列表；黑屏较 144859 推后约 7 s，原因未核实；要定论需另立计划补证据 | 研究文档 [../../research/2026-12-06-boot-black-screen.md](../../research/2026-12-06-boot-black-screen.md) |
| [2026-12-06-hosted-cpu-wedge-watch.md](2026-12-06-hosted-cpu-wedge-watch.md) | done | T1 `2b69177`、T2 `ca559aa`（修正 `d92deff`）；T3 `6306f5a`、`64fb1c3`、`cc189fd`；T3b `62dcaf0`、`93fb6f9`、`0415929`、`c4a9a59`、`86a645d`、`a077d47`；T3c `0d4da7a`、`5b946fa`；T3d `6b11b47`、`2c36ea6`、`fee3267`、`3c39d9a`、`18977d9`、`a72d0e3`、`0189bc9`、`5fd5e89`；T4 `1769de2`、`459eef3`。结论：3 次 P1 未复现（判读表第 7 行）；run `20261207-162831` 的 CPU 1 落第 1 行、CPU 0 落第 5 行，后续另立计划 | 研究文档 [../../research/2026-12-06-hosted-cpu-wedge.md](../../research/2026-12-06-hosted-cpu-wedge.md) |
| [2026-12-06-p1-gpu-rate-attribution.md](2026-12-06-p1-gpu-rate-attribution.md) | done | T1 `8623474`、T2 `962718d`、T3 `cf97ef7`、T4 `98254ca`、T5 `30af103`（run 20261206-013301，checker 判 PENDING，acceptance 的 P1 行按计划未改） | spec `docs/research/2026-12-05-route-c-v1-acceptance.md`、`docs/research/2026-12-05-build-artifact-hygiene.md`；记录 `docs/research/2026-12-06-p1-gpu-attribution.md` |
| [2026-12-06-p1-present-root-cause.md](2026-12-06-p1-present-root-cause.md) | done | T1 `97bf67f`（不含 Step 5）、T2 `b0ad812`（Step 5 的记录见 `7618432`）、T3 `0dffaa9`、T4 `7618432`（run 20261206-025613）、T5 只做了 Step 1：跳过的理由记在 `7618432` 的 §7 | spec `docs/research/2026-12-05-route-c-v1-acceptance.md`、`docs/research/2026-12-06-p1-gpu-attribution.md`；记录 `docs/research/2026-12-06-p1-present-root-cause.md` |
| [2026-12-06-project-consolidation.html](2026-12-06-project-consolidation.html) | done | T1 `88b347c`、`8937756`；T2 是 33 个 `rescue/*` ref；T3 `f7ac95e`、`2f7e0fd`、`1a5edfe`；T4 `b9b1394`、`836dcbf`；T5 `7c134d1`、`9c24720`；T6 `097d969`、`f55a4af`；T7 `43035a4`、`f09b3ab`。T8 `c1f0140`、`0853de4`（建立本台账，及其评审修正）；T9 `23c1da4`、`c0a9d10`（落到 work-144hz 之后，仓库外的旧路径 /home/solar/beringia-work/p1/run-p1.sh 已改成 exec 转发）；T10 `00256c8`（run 按保留规则移到 D:、未引用的构建目录删除，连同此前已删的旧树记在清理记录里）。T3 的 Step 2–3 和 T5 的 Step 5 的产物按计划在 git 外，已在磁盘上核实：Windows 检出的 CLAUDE.md（引用 ADR 0012，Step 2 的验证 grep 只剩第 14、15、37、88 行的归档描述）；记忆 wsl-run-tree.md（gpu-main + work-144hz）和 push-and-network-path.md（指向 r0/scripts/network/）；整理证据目录 /home/solar/beringia-work/evidence/consolidation-20261206/ 里的 check-evidence-baseline.txt | ADR `docs/adr/0012-trees-branches-and-run-locations.md`；`docs/research/2026-12-06-branch-reconciliation.md`、`docs/baseline.md`；清理记录 `docs/research/2026-12-07-cleanup-record.md` |
| [2026-12-06-readback-cost-runs.md](2026-12-06-readback-cost-runs.md) | superseded | 由 [2026-12-09-display-frame-rate.md](2026-12-09-display-frame-rate.md) 接手：daemon 读回异步化由它的 Task 2 完成，其余并入它的 Task 7–9。已做的部分：T1 `47ae306`（不含 Step 2）、T2 `fbe52df`（不含 Step 3、4）、T9 `a71a5ed`。T3–T8、T10–T13 没有提交，也没有已提交的记录：T13 的记录文档没写，metal2vulkan 的补丁只到 0004 | spec `docs/research/2026-12-06-p1-present-root-cause.md`、`docs/research/2026-12-06-b4-capability-probe.md`、`docs/research/2026-12-06-zero-copy-protocol.md` |
| [2026-12-06-vail-recheck.md](2026-12-06-vail-recheck.md) | superseded | 剩下的一步（抓能力位）由 [2026-12-09-display-frame-rate.md](2026-12-09-display-frame-rate.md) 的 Task 12 接手。2026-12-12 抓到了：`vail_supported=0`（[research](../../research/2026-12-06-vail-recheck.md)）。T1 `912e6b8`（Step 1 的 pahole.txt 在证据目录 /home/solar/beringia-work/evidence/vail-20261207-012913/，已读核实：`is_vail_supported` 在 12:2）、T2 `42c1ddf`（修正 `1583453`）。T3 的 Step 2 和 T4 `4000672`：ShareWithHost 仍回 0xc0000001，原始行在证据目录 /home/solar/beringia-work/evidence/vail-20261209-121522/。T3 的 Step 1 没做：抓取脚本拒绝执行（WSLg 的 Xwayland 开着 /dev/dxg），能力位仍未知 | 研究记录 [../../research/2026-12-06-vail-recheck.md](../../research/2026-12-06-vail-recheck.md) |
| [2026-12-06-boot-ui-iop.md](2026-12-06-boot-ui-iop.md) | superseded | 由 [2026-12-06-boot-black-screen.md](2026-12-06-boot-black-screen.md) 接手。已做的部分：T1 `760ce27`，T1 Step 4 的记录见 `afb79db`，T1 Step 2 记一笔“工具已支持，测试为回归护栏”（`760ce27` 只新增测试，`tools/disk/core-display-prefs.py` 的最后一次提交仍是 `e6861d8`）；T2–T3 `afb79db`，走的是 FAIL 分支，run 20261206-062759 | spec `docs/research/2026-12-06-boot-presentation-decision.md`、`docs/superpowers/specs/2026-12-06-boot-ui-pipe-continuity-design.md`；记录 `docs/research/2026-12-06-boot-ui-iop.md` |
| [2026-12-06-boot-ui-pipe-continuity.md](2026-12-06-boot-ui-pipe-continuity.md) | superseded | 由 [2026-12-06-boot-black-screen.md](2026-12-06-boot-black-screen.md) 接手。已做的部分：T1 `f3e71b7`；T2 由 `24be791` 换了做法，见下；T3 `7d75537`；T4 `b26e882`、`ad66b1c`；T5 `ad66b1c`，走的是 FAIL 分支。因果读法后来由 `79ba8ef` 更正 | spec `docs/superpowers/specs/2026-12-06-boot-ui-pipe-continuity-design.md`；记录 `docs/research/2026-12-06-boot-presentation-trace.md`、`docs/research/2026-12-06-boot-presentation-decision.md` |
| [2026-12-06-boot-ui-window-state.md](2026-12-06-boot-ui-window-state.md) | superseded | 由 [2026-12-06-boot-black-screen.md](2026-12-06-boot-black-screen.md) 接手，见该计划第 18 行。已做的部分：T1、T2 的脚本和工具 `bd01b3b`。T3 的判定文档没写，T4 没做 | spec `docs/research/2026-12-06-problem-audit.md`、`docs/research/2026-12-06-display-association-boot.md` |
| [2026-12-06-display-association-verification.md](2026-12-06-display-association-verification.md) | superseded | 由 [2026-12-06-boot-black-screen.md](2026-12-06-boot-black-screen.md) 接手。已做的部分：T1 `07d3063`；T2 `7d8f2d9`，run 20261206-113855 和 20261206-114103；T3 `7d8f2d9`、`d815851`。H1 的结论后来由 `79ba8ef` 撤回 | spec `docs/research/2026-12-06-display-association-and-login-rootcause.md`；记录 `docs/research/2026-12-06-display-association-boot.md`；更正 `docs/research/2026-12-06-problem-audit.md` |
| [2026-12-07-system-image-root-fix.md](2026-12-07-system-image-root-fix.md) | active | T1 `ed8587f`（`tools/disk/build-container.sh`、`tools/disk/container-mount.sh`、`tools/disk/build-apfsprogs.sh`、mkapfs 补丁、三个 apfs-*.py、`tests/disk/container.sh`、env.sh 的三行、研究文档的分类表），分类表的更正 `2b3ed0d`。T2 起没有提交：`tests/tools/` 下没有 test_one_golden.py。它的 Task 4 要用的 P1 入口已由整理计划 Task 9 纳入 git（`scripts/run/p1/run-p1.sh`）。文件名日期正确：首次提交 `56d5204` 是 2026-12-07 +0900 | 无单独 spec；依据是 rescue 版的 ADR 0011（待核对），work-144hz 上现有的是 `docs/adr/0011-apfs-container-image.md`；研究文档 `docs/research/2026-12-07-system-image-root-fix.md`（Task 1 起） |
| [2026-12-07-t22-container-port.md](2026-12-07-t22-container-port.md) | superseded | 由 [2026-12-07-system-image-root-fix.md](2026-12-07-system-image-root-fix.md) 接手（`56d5204`，它在本计划的计划头标了 superseded）。本计划没有执行过，没有以它的名义的提交；它的 Task 1（移植工具）由 root-fix 的 Task 1 完成：`ed8587f`、`2b3ed0d`（`tools/disk/build-container.sh`、`tools/disk/container-mount.sh` 等）。来源是 `rescue/image-20261206/wip`（`2b2a81d`）。文件名日期正确：首次提交 `82aee0b` 是 2026-12-07 +0900 | 无单独 spec；依据是 rescue 版的 ADR 0011（待核对） |
| [2026-12-07-artifact-dedupe.md](2026-12-07-artifact-dedupe.md) | done | T1 `ff42829`、T2 `4a707d7`；收尾计划 Task 1 `7953ff8`、Task 2 `3d7a458`、Task 3 `e4831b3`、Task 5 `80527c2`、Task 6 `7497bdb`、Task 8 `0f5d703`、dsc-only `b0b62d8`、uuidtext 选项 `8190e23`、known-map `7936b1e`。C: boot-visual、C: run raw、WSL evidence、E: raw、C: 30 个 run 的 logarchive、Task 6 真实 run、Task 8 真实移动已完成；E: dsc 169/169，uuidtext 170/170，store 3.2 GiB | 实测见 r0 整理台账；spec 即用户决定 |
| [2026-12-08-artifact-dedupe-completion.md](2026-12-08-artifact-dedupe-completion.md) | done | T1 `7953ff8`、T2 `3d7a458`、T3 `e4831b3`、T5 `80527c2`、T6 `7497bdb`、T8 `0f5d703`、dsc-only `b0b62d8`、uuidtext 选项 `8190e23`、known-map `7936b1e`；T4 完成，T6 真实 run 完成，T7 的 C 部分与 E dsc/uuidtext 全部完成，T8 真实移动完成，T9 文档完成 | 研究记录 `docs/research/2026-12-07-cleanup-record.md` 的 artifact-dedupe 节；证据 `/home/solar/beringia-work/evidence/artifact-dedupe-20261208/` |
| [2026-12-08-clean-desktop-entry.md](2026-12-08-clean-desktop-entry.md) | done | T1 `f7b36f1`、`9439045`、`4990c52`（viewer 的帧率叠加改为 --fps）；T2 `51fc522`（scripts/run/desktop.sh、tests/tools/test_desktop_entry.py）。验证 run 20261209-083259：补丁只有 bundle，画面只有 macOS 自己的东西，结束时有序关机且无残留。 | spec 即用户 2026-12-07 的决定；依赖 [ADR 0013](../../adr/0013-warm-golden.md) 的热 golden |
| [2026-12-08-boot-speed.md](2026-12-08-boot-speed.md) | active | 2026-12-08 用户要求（开机慢：测量、读逆向源码定位、根治）。进度（2026-12-09）：时间线工具已提交（`6d271fb`）；world switch 的根因已定位并修复（`9ae1247`，自测往返 20,086 → 1,347–1,403 ns），记录 `docs/research/2026-12-09-boot-speed.md`；修复前后的开机对比已读（各 CPU 数两次）：往返成本大降，开机时间没有可测的变化，去掉调试启动参数快约 3 s；2026-12-12：开机的完整性能记录（`tools/perf/boot-record.sh`，记录 `docs/research/2026-12-12-boot-record.md`）；第一个根因（系统卷上多出的 `libSystem.B.dylib` 让 dyld 弃用预构建 loader）在镜像构建里根治（`a57c4f2`），黄金镜像预热到不动点（`077cd7e`），重建后桌面可用从平均 31.2 s 到 21.7 s（run `20261212-072642` 等 4 次）；固定 5 s 等待与 launchd 到 WindowServer 的 4 s 已查明（记录第 9、10 节）。未做：登录后的满载、缺页成本、跨 CPU 路径、内核初始化（记录第 8 节）。2026-12-12 下午：默认 8 个托管 CPU（`10e7ef0`，用户决定）；8 核不比 4 核快，卡点排查与调优是 Task 5（内核跟踪对比已排队）；磁盘改直接 I/O（`de278c4`），开机前 33 s 的准备是新发现的卡点。已核实：CPU 未禁用（ncpus=4）；内核阶段快，慢在用户态（桌面 96 s，run 20261207-213750）；首要假设是多核扩展性与主机调用开销（world switch 约 20 us）。 | spec 即用户原话；控制者初查写在计划正文 |
| [2026-12-08-warm-golden.md](2026-12-08-warm-golden.md) | active | T1 实验（研究记录第 6 节，`6672b96`）；T2 `9a8da79`、`3a335ee`（warm-golden.sh、warm_settle.py、warm-check.py、scripts/lib/display.sh；预热 run 20261209-073412，验证 run 20261209-074641）；T3 `5a57724`（六个入口不再在 run 里建账户/写设置）；T4 `b08ea05`（默认 golden、门控、disk-copy 拒绝未预热镜像）、`13f4a51`（not-a-first-login 检查）、`692dea8`（ADR 0013）、`c72d289`（按路径打开应用；关机时的 SIGKILL 不算崩溃）。验证：P1 run 20261209-075829（默认门控，rc 0），e2e run 20261209-082008（23/0）。未做：旧的冷镜像 system.container.img 的去留（待用户确认）、把根治 Task 9 的容器放到 assets 作为冷镜像。 | 研究记录 [../../research/2026-12-08-first-login-black-screen.md](../../research/2026-12-08-first-login-black-screen.md)；[ADR 0013](../../adr/0013-warm-golden.md) |
| [2026-12-08-cpu-wedge-cross-world-deadlock.md](2026-12-08-cpu-wedge-cross-world-deadlock.md) | done | T1 `85ad569`（自测 selftest_logblock；6 轮里最长一行 511–2977 ms）、T2 `8c67f65`（bh_log 不在调用者路径上写文件；同样 6 轮 0–1 ms，7 个旧自测通过）。T3 `8cb3fb7`（自测 selftest_io：7,915 次睡眠式文件 I/O，旁边一个 CPU 关中断 10 s，最长 27 ms；清点表在研究记录）。T4 没有实现：isolated partition 在发行版的 cgroup 命名空间里建不出来，主机空闲时测不到要挡的东西，主机有负载时未核实。T5：修复后 9 次真实开机启动 27 个从 CPU、34 轮自测启动 102 个，运行期间监视 0 条报告（两次 halt 之后的召回不算）。依据：run 20261207-162831 的 trace.txt 写入顺序（14073.78 s 的两行在 62 s 后、NMI 行之后才写入）；`host/main.c:101-102` 的同步 flush_work。Linux 一侧是等 9p 回复的 trace 写入（Task 1 的 sysrq-w）；9p 为什么变慢未核实。 | 研究记录 [../../research/2026-12-08-cpu-wedge-cross-world-deadlock.md](../../research/2026-12-08-cpu-wedge-cross-world-deadlock.md) |
| [2026-12-09-display-frame-rate.md](2026-12-09-display-frame-rate.md) | active | T1 `6c4708f`；T2 `9d4f21e`、`b4f09f9`；T3 `ded2e1d`、`a8e51cb`；T4 `c540029`、`5ff25be`；T12 的前两步 `4000672`。P1 的窗口捕获：run 20261209-101249 是 13.4 / 14.8 帧/秒，run 20261209-115515 是 26.8 / 36.8，每一帧都显示（FRAME 行 unknown=0）。T5–T11、T13 没做；T12 的抓取要先关 WSLg，等用户决定 | 研究记录 [../../research/2026-12-09-display-frame-rate.md](../../research/2026-12-09-display-frame-rate.md) |
| [2026-12-09-one-click-launcher.md](2026-12-09-one-click-launcher.md) | active | 2026-12-09 用户要求（新用户下载一个程序、用图形界面配置和使用）。D1–D6 用户已决定（D2：不分发用 KDK 构建的东西）。第 0 阶段：I1（含真机实验，run `20261212-031326`）、I2、I6 完成，I3 只有离线证据，I4、I5 未开始。Task 1、2、3、4、6、8 有初版代码（`2fa3b5d`，2026-12-12 按用户决定原样合入 main）；Task 3 重做并在真机上通过（阶段在到达时报告，run `20261212-041733`、`20261212-043157`；客户入口装通道守护进程是用户 2026-12-12 的决定），Task 4、6、8 没有在真机上运行过，已知缺陷见 [current-issues.md](../../current-issues.md)；Task 5、7 未动工 |
| [2026-12-12-seamless-windows.md](2026-12-12-seamless-windows.md) | active | 2026-12-12 用户要求（macOS 的每个窗口是一个 Windows 窗口，像 WSLg）。第 0 阶段 2026-12-13 完成（`docs/research/2026-12-13-seamless-windows-phase0.md`），用户的五项决定写在计划里；GPU 层取帧的窗口配对正在核实 | 沿用 Route C 的 `docs/research/2026-12-05-route-c-v1-acceptance.md` |
| [2026-12-13-work-order.md](2026-12-13-work-order.md) | active | 用户 2026-12-13 定的工作顺序：A 段（1–10）、B 段（启动器、镜像构建器、cryptex 嫁接）、C 段（声音延迟和麦克风；向外 ssh 和屏幕共享已移出）、D 段其余。2026-12-15：A 段剩第 3、8、9 项和新增的 4b（偶发关机卡死）；B 段的启动器由控制面板取代，剩新机器安装、覆盖用户数据的系统更新、发布流程 | `docs/plan.md` 的表 |
| [2026-12-13-borderless-windows.md](2026-12-13-borderless-windows.md) | active | 独立窗口第 1 阶段：无边界（桌面加拖出的独立窗口）和纯独立窗口两种模式，基于第二块虚拟显示器（用户 2026-12-13）。用户 2026-12-14 改为先于迁移做。无边界模式验收 8/8（runq `20261215-011253`）并合入 `a30e95e`；用户试用（run `20261215-023247`）发现的两处问题已在 `tmp/panel-mode` 修好（`40e6615a`、`15857c95`），待验收开机；纯独立窗口模式没有画面（`docs/current-issues.md`） | [独立窗口计划](2026-12-12-seamless-windows.md)、工作顺序 6b |
| [2026-12-13-rust-migration.md](2026-12-13-rust-migration.md) | in progress | 整个项目迁成 Rust（ADR 0015，用户 2026-12-13）：九步路线，第 1 步仓库骨架的细化计划。2026-12-15：第 1–6 步完成并合入；2026-12-16：第 9 步进行中（9a 第一组 `crates/runs`、第二组 `crates/perf`；9b 的证据检查 `crates/checks`、调试工具 `beringia debug`、输入注入 `beringia input`、查看窗口 `beringia-viewer`、tests/tools 的 Python 测试、Route C 的运行器和文档检查；只剩 `gen_ioaf2_aux.py` 是 Python），第 7、8 步未开始 | [ADR 0015](../../adr/0015-rust-first-layout.md) |
| [2026-12-13-rust-migration.md](2026-12-13-rust-migration.md) | in progress | 整个项目迁成 Rust（ADR 0015，用户 2026-12-13）：九步路线，第 1 步仓库骨架的细化计划。2026-12-15：第 1–6 步完成并合入；2026-12-16：第 9 步进行中（9a 第一组 `crates/runs`、第二组 `crates/perf`、第三组 `crates/artifacts`（2026-12-16 开机验证后合入）；9b 的证据检查 `crates/checks`、调试工具 `beringia debug`、输入注入 `beringia input`、tests/tools 的 Python 测试），第 7、8 步未开始 | [ADR 0015](../../adr/0015-rust-first-layout.md) |
| [2026-12-15-windows-only-mode.md](2026-12-15-windows-only-mode.md) | done | 纯独立窗口模式，按 Q-B2 的方案 A（用户 2026-12-15）：显示器 1 仍为主显示器并隐藏，代理把窗口搬到显示器 2，显示器 1 的菜单切成独立窗口；排在迁移第 7 步之前。 |
| [2026-12-15-app-icon.md](2026-12-15-app-icon.md) | done | Windows 程序的图标（用户 2026-12-15 选定“雪原远山”悬索桥）：crates/icon 存源 SVG 和生成的 ICO、PNG（`cargo xtask icons [--check]`）；四个 exe 用 windres 编进图标；面板窗口、beringia-windows 的窗口和托盘都用上 | [设计](../specs/2026-12-15-app-icon-design.md) |
| [2026-12-15-combined-investigations.md](2026-12-15-combined-investigations.md) | active | 工作顺序 A 段第 3、4b–4f、9 项与 D 段第 21–23 项合并排查（用户 2026-12-15：能合并的合并）：被动采集挂在本来就要做的开机上；一次长会话加十次短开机取证；修复按根因另写。排在迁移第 7–9 步之后。 |
| [2026-12-15-no-python-install.md](2026-12-15-no-python-install.md) | done (2026-12-17) | 用户机器上从 `beringia setup` 到开机不跑 Python（用户 2026-12-15 选定“第 2 层”，2026-12-16 批准）：Task 1–5、7 不开机（Task 7：苹果的三个 Python 构建脚本改成 Rust），Task 6 并入合并开机 | [工作顺序](2026-12-13-work-order.md) |
| [2026-12-17-run-owns-its-pieces.md](2026-12-17-run-owns-its-pieces.md) | stopped at Task 1 (its claim not confirmed); replaced by the two plans below | 一次运行拥有它的全部部件：显示 section 按实例和运行命名（中继、窗口、面板预览共用），窗口在运行结束时自己关（issue #1），桌面等窗口有上限并看 Windows 进程，stop 结束显示侧，preflight 不算僵尸，net up/down 处理不是自己起的 dnsmasq；修新装停在登录窗口、窗口见不到中继的 surface、dnsmasq 残留（2026-12-17） | `docs/current-issues.md` |
| [2026-12-17-fresh-install-login.md](2026-12-17-fresh-install-login.md) | done (2026-12-17) | 结果：原因是开机没有 DSMOS key（setup 从环境变量拿到 key，配置里没记，`beringia start` 不带 key 开机，loginwindow 卡在解密页的 pager）；修复 `7db30be`、`28bb118`（没有 key 拒绝开机并说明；setup 把 key 的路径写进配置）；新装两次到桌面 25.8 s、12.7 s（run `20261217-095404`、`20261217-095448`）。原计划：新装的发行版到不了登录：原因未知，按固定顺序二分——不开机对比两个镜像和两个环境，把新镜像拿到用户的发行版里开机（镜像还是环境），再在出问题的一半里逐项缩小；查明后在本计划里补写修复任务（先写失败的测试），最后新装两次都在 60 s 内到桌面（2026-12-17） | `docs/current-issues.md` |
| [2026-12-17-stop-and-leftovers.md](2026-12-17-stop-and-leftovers.md) | done (2026-12-17) | 结果：五处修复 `5b785f0`、`8d9c91a`、`ac45221`、`aa5311e`、`75c3d66`；开机核对（run `20261217-094432` 到 `20261217-095811`）：连开两次干净，杀掉桌面进程后 `beringia stop` 7 s 停干净，macOS 内关机三次窗口都关（issue #1 在 `beringia desktop` 下不重现），别的发行版的 dnsmasq 被指出。原计划：stop 说停就是停了：preflight 不算僵尸，`stop --run` 结束桌面进程死后留下的显示侧，`beringia stop` 查模块、必要时强制、做不到就报错，`net up` 结束本实例残留的 dnsmasq 并指出别的发行版的；开机核对里把 issue #1（关机后窗口还在）按正确的启动方式重现并归类（2026-12-17） | `docs/current-issues.md` |
| [2026-12-17-self-setup-default.md](2026-12-17-self-setup-default.md) | done (2026-12-17) | 用户决定：新安装默认由用户自己走 macOS 的 Setup Assistant（ADR 0018）。Task 1 的开机核实先没过（建账户那一屏崩在 Metal 层），用户决定先修：五处修复后 run `20261217-162339` 从欢迎屏走到桌面。结果：`beringia setup` 末步是 `image.prepare`，17 分 08 秒（原 33 分 08 秒）；第一次启动停在 `setup` 阶段等用户，不限时；系统盘保留。端到端（新发行版，run `20261217-222617` 起）：Setup Assistant 由用户本人在窗口里走完（不算脚本驱动），其余各行见计划末尾的结果表；`ready` 模式照旧 |
| [2026-12-18-renderer-death.md](2026-12-18-renderer-death.md) | done (2026-12-18) | gpud 的渲染进程在 NVIDIA D3D12 驱动里崩溃（run `20261218-000812`，core 在 `E:\beringia-archive\evidence\gpud-crash-20261218\`）。结果：C 测试（`test-abandon.sh`）复现不了；同一崩溃在 Setup Assistant 选“From a Mac…”再“Not Now”后必现（未打补丁 3 次里 3 次），以脚本走查为失败用例。原因是 dozen 在 `dzn_cmd_buffer_reset` 里对仍在录制的 D3D12 命令列表调用 `Close`；把 `Close` 提前无效（6 次里仍 1 次），改为释放该列表并新建（`patches/mesa-dzn/0004`，`49948256`、`57817476`）后 7 次走查无一崩溃。启动失败时错误里指出渲染进程已死（`576c2d6c`）。新增不占用用户键盘、鼠标和窗口的 Setup Assistant 脚本 `tests/acceptance/setup-walk.sh`（读 gpud 的 present dump + `beringia input`，全在 WSL 内；GPU 显示路径下 `beringia debug fbshot` 是空白）。不含“渲染进程死后重连”。详见计划开头的 Outcome。 |
| [2026-12-18-first-run-install.md](2026-12-18-first-run-install.md) | done (2026-12-18; a real install passed at `8ea3872d`: 48 min, 94.7 GB; the user's own walk and the first start in the new distribution not yet) | 新用户的安装体验（用户 2026-12-18：“the user exp is too difficult”）：`beringia-ui.exe` 自己完成安装——首次运行页只问 DSMOS key 和安装位置，之后导入运行环境包、写 `.wslconfig` 的内存保留（先给用户看改动）、下载苹果的更新包和 KDK、存 key、跑 `beringia setup` 并显示进度；失败可重试，关掉再开可继续；`--install` 不开窗口走同一套阶段，用于验收。安装路线 B2 的内容；B1、B3（没有本机镜像时的引导阶段）不在内。未开始。 |
| [2026-12-18-drag-shake-one-clock.md](2026-12-18-drag-shake-one-clock.md) | done (2026-12-19) | 用户报告：无边框模式下把 macOS 窗口拖到桌面窗口外，拖动时抖动、闪烁。两个原因都已找到并修复（`docs/research/2026-12-18-drag-shake.md`）：Metal 插件把 display 2 画布的一次过期拷贝当成一帧发出（每个真帧之前一张两帧前的画面）；呈现端用最新的窗口列表而不是该帧合成时刻的列表来切图。现在列表与帧带同一个时间戳计数器的时间，呈现端按帧配对（`crates/windows/src/pairing.rs`）。脚本移动实测：500 px/s 时 278 个移动帧全部在 4 px 以内（run `20261219-015758`），windows 模式平均 1.3 px（run `20261219-014032`）；1500 px/s 时仍有 61/164 帧超过 4 px（最大 18），留在 `docs/current-issues.md`。标题栏用 `poke bar` 实测通过（run `20261219-013246`、`20261219-013635`）。未核实：用户亲手拖动；按角缩放窗口。 |
| [2026-12-12-image-builder.md](2026-12-12-image-builder.md) | active | 2026-12-12 用户要求（镜像的源头系统树可重现；用 Rust 写，同一套代码以后承载管理命令和 Windows 启动器；直接按原生布局做，偏差逐条加回）。第 0 阶段 Task 1–3 完成：Rust 工作区 `app/`（`f2c57e2`）、清单读取（`fdf1221`，与真实清单 470 202 项逐行一致）、`beringia image audit`（`0bd7499`）和现有镜像的偏差全表（任务 `image-audit-527417`，记录 `docs/research/2026-12-12-image-audit.md`）。Task 4（记录 `docs/research/2026-12-12-image-builder-phase0.md`）：S1 硬链接能用（run `20261212-083028`）、S4 封印留作偏差、S6 角色与卷组都能写，三项完成；S3 查到今天不嫁接扩展映像的根源（BeringiaDisk 把磁盘报成虚拟接口）和原生路径逐项的要求，实验的前两步做了（run `20261212-085819`：磁盘不报虚拟、给 `boot-uuid`，libignition 走原生规格并自己退回，开机正常），并按用户的决定改成默认（`d203c78`；五次开机 run `20261212-122620` 至 `20261212-124054`，显示路径验收测试 run `20261212-124404`，e2e run `20261212-124954` 通过 22 项、失败 1 项，失败的是已知的控制中心扩展崩溃）；更新包里有不绑定机器的 Cryptex1 票据；苹果原样的 OS 映像还没有还原出来（实验在做）；S2 做了（run `20261212-092217`：Data 卷只用模板也能预热收敛、开到桌面）；S5 只做了阅读部分。未做：S3 放映像的一步、第 0 阶段结束时交用户确认的偏差表、第 1–5 阶段。 |
| [2026-12-12-sound.md](2026-12-12-sound.md) | active | 2026-12-12 用户要求（声音）。用户决定 macOS 一侧用 HAL 插件（AudioServerPlugIn，公开 API）。输出已通（run `20261212-185010`，e2e `sound-plays` 过、经 PulseAudio 播出）；剩用户试听一次；麦克风另列 | spec 即用户原话；`docs/plan.md` 能力表第 4 行 |

## 未勾的步骤

没有列出的计划，各 Task 要么全部勾上，要么一步都没有提交。

- **2026-12-05-route-c-v1**：C3 的 Step 3、4 没勾。真实 run（T-P2、T-P3、30 分钟 soak）没有做，P1/P2/P3/soak 的 gate 仍是 PENDING（`docs/research/2026-12-05-route-c-update.md:73`）。
- **2026-12-06-144hz-readback-zerocopy**：T4 的 Step 5 没勾。`854bfb3` 写下的 `vail_supported=0` 没有原始输出（`docs/superpowers/plans/2026-12-06-vail-recheck.md:31-35`），这一步由 vail-recheck 接手。
- **2026-12-06-p1-present-root-cause**：
  - T1 的 Step 5 没勾。这一步要在 run 20261206-013301 的 console 上跑 present_trace，`97bf67f` 里没有这次运行的记录；`7618432` 用的是 run 20261206-025613 的 console，不是这一步。
  - T5 的 Step 2–4 没勾。Step 1 的跳过条件成立（`docs/research/2026-12-06-p1-present-root-cause.md` §7），计划写明此时停止。
- **2026-12-06-readback-cost-runs**：
  - T1 的 Step 2 没勾。`tools/debug/flush_trace.py` 没改，它原有的 `cb=(\S+)` 已能解析 log show 的行，所以新测试不会先失败。
  - T2 的 Step 3、4 没勾。这两步有一半是仓库外 `run-p1.sh` 的 `read_whole=`/`bundle_dir=`，没有任何已提交的文档记录过。
  - T3–T8、T10–T13 是 run、补丁和设计文档，都没有提交或记录。
- **2026-12-06-vail-recheck**：T3 的 Step 1 在 2026-12-12 做了（用户同意临时关 WSLg）：主机答复 `vail_supported=0`，原始答复在 `/home/solar/beringia-work/evidence/vail-20261212-032715/`，见 [research/2026-12-06-vail-recheck.md](../../research/2026-12-06-vail-recheck.md)。
- **2026-12-09-display-frame-rate**：T3 没有先写失败的单元测试（guest 里没有能跑这段逻辑的测试，它的 Task 5 补）；T5–T11、T13 没做。
- **2026-12-06-boot-ui-iop**：
  - T1 的 Step 5（核对默认 patch 仍展开为 `1 0`）没有记录，没勾。
  - T3 的 Step 1 是 PASS 分支，没有发生，没勾。
- **2026-12-06-boot-ui-pipe-continuity**：
  - T2 一步都没勾。计划要在 gpud 的 `display_publish()` 里加 trace，再写对应的解析器和测试。实际 `gpu/remote/gpud.c` 没有改；`24be791` 改成解析 gpud 已有的 FRAME 行，测试也不是计划里的那三个。研究文档写明“不新增 gpud 代码”（`docs/research/2026-12-06-boot-presentation-trace.md:8`）。
  - T3 的 Step 3（`run-p1.sh` 传 trace 变量）随 T2 一起没做，没勾。
  - T5 的 Step 1 是 PASS 分支，没有发生，没勾。
- **2026-12-06-boot-ui-window-state**：
  - T1 的 Step 3、4（仓库外的 patch 链）没勾。
  - T2 的 Step 2、3（动作接线和计划里的那次短 boot）没勾。这几步都没有已提交的记录。run 20261206-144859 的 window-diag 日志是之后另一次 run 的，动作时刻也和本计划不同（`docs/superpowers/plans/2026-12-06-boot-black-screen.md:37`）。
- **2026-12-06-display-association-verification**：
  - T1 的 Step 5（核对默认路径逐字节未变）没有记录，没勾。
  - T3 的 Step 2 是“H1 不成立”分支，当时没有走到，没勾。H1 后来被撤回，替代的测量写在 `docs/research/2026-12-06-display-association-boot.md` §3。
- **2026-12-06-project-consolidation**：T8、T9、T10 已勾。T10 的 Step 3 已勾，但它预期的“全部文档 DANGLING 0”没有达到：全部文档 DANGLING 295，均为此前已有，没有一条来自 run 的移动（`docs/research/2026-12-07-cleanup-record.md` §2）。T10 的 Step 2 按用户 2026-12-07 的原话改为直接删除，没有移到计划写的 D:\beringia-archive\trees-20261206\，各树的 bundle 即归档（`docs/research/2026-12-07-cleanup-record.md` §1）。T3 的 Step 2–3 和 T5 的 Step 5 按规则里的例外已勾，位置写在台账的证据栏。

## 待办（还没有计划的已知问题）

问题本身和它的证据都在 `docs/current-issues.md`，这里只登记“还没有计划”这件事。

### bundle 的 manifest 缺口

由整理计划 Task 9 Step 3 登记（2026-12-07）。原样输出在 /home/solar/beringia-work/evidence/consolidation-20261206/task9-step3.txt。

- `python3 tests/tools/test_check_artifacts.py -v`：3 个测试，OK。
- 用该测试导入的检查器 `tools/build/check_artifacts.py` 检查 remote-client-perf：注册表只把 remote-client 的 manifest_dir 换成 `{work}/gpu/dzn/remote-client-perf`，结果是 `STALE remote-client: manifest: no manifest at /home/solar/beringia-work/gpu/dzn/remote-client-perf/manifest.json`，exit 2。`tools/build/manifest.py check` 的结果相同。
- P1 入口默认把这个目录的 bundle 装进镜像（`scripts/run/p1/run-p1.sh:43`、`scripts/run/p1/run-p1.sh:59`、`scripts/run/p1/run-p1.sh:104`）。p1-gpu 的 preflight 只检查注册表里的标准 remote-client 目录（`tools/build/artifacts.py:63`、`tools/build/artifacts.py:133`、`tests/gates/preflight.py:119`），记进 meta.txt 的 `artifacts=` 也是对这个目录的 manifest.json 取的哈希（`tests/gates/preflight.py:155-157`，经 preflight.env 写入，`scripts/run/experiment.sh:104`）。所以 `artifacts=` 里的 remote-client 哈希说的不是实际装入的 bundle。例子是 run 20261206-025613：它的 `image_patch=` 拷的是 remote-client-perf 的 bundle，`artifacts=` 记的是标准 remote-client 的 manifest 哈希。
- 2026-12-07 比较两个目录里 XnuCpuMetal 可执行文件的 sha256，结果不同（remote-client-perf 是 56cfca0b…，remote-client 是 0278f512…）。两个目录都在 12-06 03:52 重建过，晚于 run 20261206-025613，所以这组哈希说的是现在的文件，不是那次 run 装入的 bundle。
- 同一次检查里，`--gate p1-gpu` 的四个标准产物全部 STALE，原因是 commit 检查：它们的 manifest 记的是 rebase 前的提交 `b1f854a`（只在 tag archive/work-144hz-pre-rebase-20261207 里），HEAD 变了就拒绝，这是预期行为，不算缺口。
- 补齐的办法（给变体 bundle 写 manifest，或者让 preflight 检查实际装入的目录）不在整理计划的范围内，目前没有计划。

### 其他

下列各项在 current-issues 的“对应计划”一栏都是“None”或写明没有计划。mds 崩溃循环原来也在此列，现在由 2026-12-07-system-image-root-fix.md 处理，所以不再列出。

- 登录慢：Dock 在第一条日志后 41–60 s 才出现。黑屏一行写明“the login stall has no plan”（`docs/current-issues.md:26`）。
- 网络：macOS 运行时 WSL 自己的新连接停滞；有些站点从 WSL 访问超时。
- 托管 CPU 在 halt 之后没有回来（没有复现）。
- 崩溃与退出循环（distnoted）。
- 环 run 结束时 WSL 挂起（出现过一次）。
- linux-apfs-rw 读某些压缩文件时 oops。
- 欢迎屏的文字；没有 Metal 时的 Language Chooser。
- 分享菜单里 Notes、Freeform、Reminders 的图标。
- TextEdit 冻结（出现过一次）。
- 托管 CPU 对应的 Linux CPU 上 pending 的 softirq（P6）。
- 还没试过的：从 macOS ssh 出去、屏幕共享、不经代理用 Safari 打开网页。

### 已有计划，在此提醒

- Safari 在 P1 run 里显示 ? 图标：根治见 2026-12-07-system-image-root-fix.md（不再给入口加 safari-app 补丁）
