<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 显示关联与登录慢的验证 boot Implementation Plan
**状态：** superseded，由 [2026-12-06-boot-black-screen.md](2026-12-06-boot-black-screen.md) 接手（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用一次 40 秒的短 boot 同时验证两件事：H1（display 的 online byte 在 IODisplay 出现前的早期 open 就被锁存为 0）是否成立，以及登录慢在 25–31 s 停顿窗口是“CPU 饱和”还是“组间等待”。

**Architecture:** 两个 host 侧诊断脚本作为 `experiment.sh --do` 定时动作在短 boot 内运行（t0+5 s 采样 guest 的 CPU/进程 25 秒；t0+36 s 抓 CoreDisplay 日志与 ioreg），输出写进 evidence 目录；判定用调研文档 §1.4/§2.3 预先写好的判据。

**Tech Stack:** runq/experiment.sh（`--do SECONDS:COMMAND` 动作）、run-p1.sh 短 boot（`P1_BOOT_SECONDS=40`）、guest ssh（密码）、guest `log show` / `ioreg`、Python 流式分析、viewer dump + `--boot-window 30`。

**Spec:** `docs/research/2026-12-06-display-association-and-login-rootcause.md`（§1.4 判据、§2.3 判别测量）

## Global Constraints

- 每次 boot 必须有 live viewer（无 headless）；只用 runq/experiment.sh 启动；抓屏走 `scripts/run/boot-visual.sh`（不置顶，viewer dump 进 `$out/viewer`）。
- 短 boot 参数固定：`BERINGIA_NCPUS=4`、`P1_BOOT_SECONDS=40`（`run-boot-30.sh` 已设）、停机用 `BERINGIA_SHUTDOWN=0`；验收窗口 30 s。
- 不把 Apple 二进制或 Apple 生成的伪代码放进仓库；仅本地 commit，不 push；运行输出不进 git（evidence 在 `$BERINGIA_WORK/p1/evidence-*`，抓屏在 C:）。
- guest 可能在 t0+5 s 还没起 sshd：**拿不到数据就如实记录“inconclusive”，不许编造或跳过判据**。
- 采样必须轻（单个 ssh 会话 + 每秒一次 `ps`/`loadavg`；不用 `top -o cpu`），避免测量本身扰动 CPU。
- 诊断动作从仓库根运行（experiment.sh 的 `--do` 在 `$root` 下 `bash -c`）；动作字符串里不得含冒号（时间线按第一个 `:` 切分）。

## Review Focus

- sshd 在 t0+5 s 未就绪 → 采样起点晚于 5 s 或完全没有样本。脚本必须轮询到截止时刻，并在日志里写明首个样本时间；没有样本时输出 `no ssh` 让 Task 2 判 inconclusive。
- 旧 dnsmasq lease 指向上一轮 guest（TCC 验证时踩过）→ 两个脚本都必须先取 `sysctl -n kern.boottime`，采样要求 uptime < 180 s，否则中止并记录。
- 采样自身扰动 → 只用单 ssh 会话里的 guest 端循环（`ps` + `sysctl vm.loadavg`），每秒一次；判定时在文档里注明。
- `log show` 的谓词字符串与 macOS 26 实际消息不符 → 除精确谓词外，另抓 `subsystem == "com.apple.CoreDisplay"` 的全量尾 200 行，分析时再 grep `offline`/`display pipe`。
- 40 s 停机切断诊断 → `--do` 动作在时间线里串行执行、晚于 40 s 的截图；ssh/log show 用 `timeout` 限时，保证动作在 ~10 s 内结束。

---

### Task 1: 诊断脚本与 run-p1 的 `--do` 接线

**Files:**
- Create: `tools/debug/login-sample.sh`
- Create: `tools/debug/boot-display-diag.sh`
- Modify（仓库外）: `/home/solar/beringia-work/p1/run-p1.sh`
- Modify（仓库外）: 重新生成 `tcc-observe-run.sh`（root 所有，用 `sudo -n install -m 0755`）

**Interfaces:**
- Consumes: `experiment.sh --do "SEC:CMD"`（t0+SEC 在 repo 根执行 CMD）；`/run/beringia/dnsmasq.leases` 的租约行（第 3 列 IP）；`BERINGIA_GUEST_PASSWORD`（默认 `beringia`）。
- Produces: `$ev/login-sample.log`（格式：`--` 分隔的样本块，每块首行 `T <epoch>.<ns>`，随后 `vm.loadavg` 与 `ps -A -o pid,stat,wchan=,pcpu,comm` 按 pcpu 降序前 12 行）；`$ev/display-diag.log`（boottime、ioreg 的 IOAccel/IODisplay 行、CoreDisplay 日志尾）；run-p1.sh 的 `actions` 数组（`boot_seconds>0` 时追加两条 `--do`）。

- [x] **Step 1: 写 `tools/debug/login-sample.sh`** — `07d3063`

内容要点（精确行为）：
- `usage: login-sample.sh EVIDENCE_DIR [SECONDS]`（默认 25），参数缺失 rc 2。
- 轮询（≤30 s，1 s 间隔）：从 `/run/beringia/dnsmasq.leases` 取最后一个 `192.168.77.*`，`timeout 2 bash -c "echo >/dev/tcp/IP/22"` 探活；失败写 `no ssh before deadline` 到 `$ev/login-sample.log` 并 rc 0 退出。
- 建 `$ev/askpass.sh`（内容同 run-p1.sh 的 askpass，700），导出 `SSH_ASKPASS`/`SSH_ASKPASS_REQUIRE=force`/`DISPLAY=:0`。
- 取 `sysctl -n kern.boottime`；解析 uptime，>`180` s 时写 `stale guest (uptime N s)` 并 rc 0 退出。
- **单个** ssh 会话执行 guest 端循环（不得每样本新开 ssh）：
  `i=0; while [ $i -lt SECONDS ]; do date +%s.%N; sysctl -n vm.loadavg; ps -A -o pid,stat,wchan=,pcpu,comm | sort -k4 -nr | head -12; echo --; sleep 1; i=$((i+1)); done`
- 输出追加到 `$ev/login-sample.log`，并写一行 `sampling from IP for SECONDS s`。

- [x] **Step 2: 写 `tools/debug/boot-display-diag.sh`** — `07d3063`

内容要点：
- `usage: boot-display-diag.sh EVIDENCE_DIR`；同样轮询租约+端口（≤20 s），同样 askpass；日志写 `$ev/display-diag.log`。
- 取 `sysctl -n kern.boottime`（uptime > 180 s → `stale guest` 退出）。
- 单个 ssh 会话跑一段 stdin 脚本（`ssh ... 'bash -s'`），内容：
  - `ioreg -l -w0 -p IOService -r -n BeringiaAppleParavirtFramebuffer` 中 `grep -E "IOAccel|IODisplay|AppleParavirt"`（前 20 行）；
  - `echo beringia | sudo -S log show --last 90s --info --debug --predicate 'eventMessage CONTAINS "AddCGXDisplayDeviceToDeviceList" OR eventMessage CONTAINS "setup_virtual_framebuffers" OR eventMessage CONTAINS "Unable to find display pipe"' | tail -120`；
  - `echo beringia | sudo -S log show --last 90s --info --debug --predicate 'subsystem == "com.apple.CoreDisplay"' | tail -200`；
  - `echo beringia | sudo -S log show --last 90s --info --debug --predicate 'eventMessage CONTAINS "WILL_SPAWN" OR eventMessage CONTAINS "SPAWNED"' | tail -400`（同一 boot 的 launchd spawn 时间线，验证 25–31 s 停顿在本轮复现）。
- 整段 ssh 用 `timeout 25` 包裹，保证动作限时结束。

- [x] **Step 3: 语法与用法检查** — `07d3063`

Run: `bash -n tools/debug/login-sample.sh && bash -n tools/debug/boot-display-diag.sh`
Expected: rc 0。
Run: `tools/debug/login-sample.sh; echo rc=$?` 与 `tools/debug/boot-display-diag.sh; echo rc=$?`
Expected: 打印 usage，rc 2。

- [x] **Step 4: 接线 run-p1.sh（仓库外）** — `7d8f2d9`

把 experiment.sh 的调用改成动作数组：
```bash
actions=(--do "3:tools/net/beringia-net.sh up")
if [ "$boot_seconds" -gt 0 ]; then
  actions+=(--do "5:tools/debug/login-sample.sh $ev 25")
  actions+=(--do "36:tools/debug/boot-display-diag.sh $ev")
fi
scripts/run/experiment.sh --note "P1 capture-probe" --keep-running --shots "$shots" \
  "${actions[@]}" --image-patch "$patch" 2>&1 | tee -a "$ev/experiment.log"
```

- [ ] **Step 5: 重新生成 tcc-observe-run.sh 并验证默认路径未变**

Run: `cd /home/solar/beringia-work/p1 && sed "s/^export BERINGIA_GATE=p1-gpu$/export BERINGIA_GATE=/" run-p1.sh > tcc-observe-run.sh.new && chmod 755 tcc-observe-run.sh.new && sudo -n install -m 0755 tcc-observe-run.sh.new tcc-observe-run.sh && rm tcc-observe-run.sh.new && bash -n run-p1.sh && bash -n tcc-observe-run.sh`
Expected: rc 0。
Run: `grep -n "login-sample\|boot-display-diag\|actions=" run-p1.sh tcc-observe-run.sh`
Expected: 两处都只有 `boot_seconds -gt 0` 条件下的两条 `--do`；默认（boot_seconds=0）的 experiment.sh 调用与现在逐字节一致（`--do "3:tools/net/beringia-net.sh up"`）。

- [x] **Step 6: 提交** — `07d3063`

```bash
git add tools/debug/login-sample.sh tools/debug/boot-display-diag.sh
git commit -m "feat(debug): in-guest login sampler and display-association diag for the short boot"
```

### Task 2: 验证 boot 与判定

**Files:**
- Consumes: `tools/debug/login-sample.sh`、`tools/debug/boot-display-diag.sh`、`/home/solar/beringia-work/p1/run-boot-30.sh`（P1_BOOT_SECONDS=40）、`tests/gpu/boot_ui_check.py --boot-window 30`。
- Produces: 一次短 boot 的 evidence（`login-sample.log`、`display-diag.log`、viewer dump、窗口抓屏）与 `docs/research/2026-12-06-display-association-boot.md` 的判定。

- [x] **Step 1: 跑验证 boot** — `7d8f2d9`

Run: `scripts/run/boot-visual.sh /home/solar/beringia-work/p1/run-boot-30.sh 90`（后台执行）
Expected: run rc=0；`run.log` 有 `short-boot: 40 s up`；evidence 目录出现 `login-sample.log` 与非空 `display-diag.log`；`$out/viewer` 有 `cap-*.bmp`。

- [x] **Step 2: 采集完整性检查** — `7d8f2d9`

Run: `wc -l <ev>/login-sample.log; grep -c '^--$' <ev>/login-sample.log; head -3 <ev>/display-diag.log; python3 -I tests/gpu/boot_ui_check.py <out>/viewer --boot-window 30`
Expected: ≥20 个样本块（或日志明确 `no ssh`/`stale guest`）；display-diag 有 boottime 行与 ioreg/log 段；oracle 判 FAIL 于 +18 s 左右（当前已知状态，仅作上下文）。若 SSH 未就绪，记录 inconclusive 并进入 Task 3 的“重试或放宽”分支。

- [x] **Step 3: 登录停顿的判定** — `7d8f2d9`

用 Python 解析 `login-sample.log`：对每个样本取时间戳、loadavg、pcpu 前 12 行；汇总 T+24..31 s 窗口的（a）loadavg 均值、（b）前 3 个进程的 pcpu 与 wchan、（c）逐秒 pcpu 总和。再用 `display-diag.log` 里的 WILL_SPAWN/SPAWNED 行核对本轮停顿窗口是否与 023527 一致。
Expected: 明确回答“停顿窗口是 CPU 饱和（前 3 进程 pcpu 合计 ≥ ~3 或 loadavg ≥ 8 且有可运行任务）还是空闲等待（pcpu 低、进程集中在固定 wchan）”，并记录本轮 spawn 停顿区间；写进 Task 2 的文档。

- [x] **Step 4: 显示关联的判定** — `7d8f2d9`

grep `display-diag.log`：`AddCGXDisplayDeviceToDeviceList`、`setup_virtual_framebuffers`、`offline`、`Unable to find display pipe`；核对 ioreg 的 IODisplay/IOAccel 行。
Expected: H1 判定条件 = boot 窗口内仍出现 display 0 被标 offline / setup_virtual_framebuffers 强制离线（成立）或没有（不成立，转 H2）；同时记录 boottime 与采样时刻。

- [x] **Step 5: 写判定文档并提交** — `7d8f2d9`

新建 `docs/research/2026-12-06-display-association-boot.md`：run id、两项判据的原始行摘录（guest 日志文本）、结论（H1 成立/不成立；登录机制 1/2）、边界（SSH 起点、采样扰动、谓词覆盖面）。
```bash
git add docs/research/2026-12-06-display-association-boot.md
git commit -m "docs: the display-association and login boot verification"
```

### Task 3: 决策与下一步

**Files:**
- Modify: `docs/research/2026-12-06-display-association-boot.md`（结论段）
- Modify: `docs/current-issues.md`（boot 行 / T13 行的 Next）
- Modify（仓库外）: 无（本任务不改 run-p1.sh）

- [x] **Step 1: H1 成立时记录修复实验** — `7d8f2d9`

在判定文档与 current-issues 记：下一步 A/B = “让 IODisplayConnect 在 2 s 早期 open 之前存在，或去掉那次早期 open”，用同一短 boot + `--boot-window 30` 判定（预期 +14/+18 s 不再丢启动 UI 面）。不在本计划实施。

- [ ] **Step 2: H1 不成立时记录 H2 方向**

记：转向 DisplayPipe 注册（pipe 的 provider/registry ID 为 0、FindDisplayPipeForService 在 fb regID 下找不到 pipe），下一步读 `IOPAttachment` 构造的调用方与 CoreDisplay 的 pipe 枚举。

- [x] **Step 3: 登录机制落账** — `7d8f2d9`、`d815851`

按 Task 2 Step 3 的结论，在 current-issues 的慢启动行写明机制（CPU 饱和 / 组间等待）与下一个测量或优化方向。

- [x] **Step 4: 提交** — `7d8f2d9`

```bash
git add docs/research/2026-12-06-display-association-boot.md docs/current-issues.md
git commit -m "docs: the verification verdict and the next display/login target"
```
