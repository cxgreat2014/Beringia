# 读回成本测量运行（E1–E3）与 Z1/B7 决策计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在真机上跑三次受控测量（基线、read-whole A/B、flush trace），用已交付的工具产出可复核的数字，并按决策矩阵给出 Z1（host 写 guest 页 + PRESENT ACK）与 B7（异步重叠）的 go/no-go。

**Architecture:** 测量与实现分离。先修实验设计缺陷：flush trace 改为编译期定义 + `os_log`（WindowServer 的运行期 env 已被证明到不了进程），并加一个独立的 flush 变体 bundle；run-p1.sh 增加 `P1_READ_WHOLE`/`P1_BUNDLE_DIR`/`P1_FLUSH_TRACE` 三个开关，把开关状态写进证据。三次 run 依次为：perf bundle + read_whole=0（基线）、perf bundle + read_whole=1（A/B）、perf+flush bundle（次数追踪）。最后一份研究记录给出决定。

**Tech Stack:** Objective-C++（XnuCpuMetal bundle）、C（gpud）、Python（工具与 checker）、bash（run-p1.sh，仓库外）、runq 真机。

**Spec:** `docs/superpowers/plans/2026-12-06-144hz-readback-zerocopy.md`（E1–E5 的任务与决策矩阵）、`docs/research/2026-12-06-p1-present-root-cause.md`（每帧 85–135 ms 的测量）、`docs/research/2026-12-06-b4-capability-probe.md`（B4 关闭）、`docs/research/2026-12-06-zero-copy-protocol.md`（Z1 的 gate）、`drivers/hv/dxgkrnl`/`XnuCpuMetalPlugin.mm`/`client.c`/`server.c`（已读的源码链）。

## Global Constraints

- 只做本地 commit，不 push、不 merge；分支 `work-144hz`。
- 每个 macOS boot 必须有 live viewer（`beringia-viewer --view-only`），只用 runq。
- 标准产物必须由 `scripts/build/artifacts.sh --gate p1-gpu` 在当次 HEAD 构建并通过 `check_artifacts.py`；变体 bundle 放在独立目录（`remote-client-perf`、`remote-client-flush`），不改标准产物。
- `XCM PERF`/`XCM FLUSH` 只能来自编译期定义的 bundle；运行时 env 到不了 WindowServer（2026-12-06 已验证）。
- 测量 run 前 host load1 < 1.0，无 `beringia_*` 模块，无残留 gpud/viewer。
- 每次 run 的证据必须记录：`read_whole=`、`bundle_dir=`、guest bundle sha、`artifacts=`、phase A/B；缺一即 PENDING。
- 不修改 `.wslconfig`、Windows 图形/代理设置；不改 DSMOS/仓库边界规则。

## Review Focus

1. **观察者效应**：flush 变体只用于 E3，不能同时当作基线或 A/B 的测量 bundle；三次 run 的 bundle sha 必须在证据里区分。
2. **开关时序**：`/var/tmp/xm2v-read-whole` 由镜像 patch 在 boot 前写入，不在 run 中途 touch；client 每 64 次调用才重新 `access()`（`client.c:520-522`），中途切换会污染相位。
3. **日志量与截断**：flush trace 在 error 级每帧 5–9 行；`log show` 的 `tail` 上限要覆盖整个采集窗口（≥2000 行），否则 `flush_trace.py` 只看到尾部。
4. **A/B 顺序效应**：基线（read_whole=0）与 A/B 的 on 侧必须是两次独立 boot、同一脚本；比较时同时记录 phase A 与 phase B 的速率，不能只看一个。
5. **证据完整性**：`readback_ab.py` 必须从 `summary.txt` 读 `read_whole=` 并拒绝两侧状态相同的比较；缺失字段是 PENDING 理由，不是默认值。

---

### Task 1: flush trace 改为编译期 + os_log

**Files:**
- Modify: `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm`（`xcmFlushTraceOn`、`_flushIOSurfacesOnce`）
- Modify: `gpu/cpu-metal/scripts/build-bundle.sh`（新 define）
- Modify: `tools/debug/flush_trace.py`（解析 `log show` 行）
- Test: `tests/tools/test_flush_trace.py`

**Interfaces:**
- Consumes: `os_log_error`（文件已用于 `XCM PERF`）、`getenv` 回退（非 WindowServer 进程可用）。
- Produces: `xcmFlushTraceOn()` 在 `XCM_FLUSH_TRACE_DEFAULT` 定义时恒真；flush 行格式 `XCM FLUSH cb=0x<hex> sid=0x<hex> bytes=<n>`，以 `%{public}` 输出；`summary(path)` 的键不变。

- [ ] **Step 1: 写失败测试**（`log show` 带时间戳前缀的行）

```python
def test_summary_parses_a_log_show_line(self):
    with tempfile.TemporaryDirectory() as d:
        p = pathlib.Path(d) / "c.log"
        p.write_text("2026-12-05 10:00:43.123456-0800 0x1 Error 0x0 139 0 WindowServer: "
                     "(XnuCpuMetal) XCM FLUSH cb=0x7f1a sid=0x2a bytes=4096000\n")
        s = summary(p)
        self.assertEqual(s["flushes"], 1)
        self.assertEqual(s["by_sid"][0x2a], 1)
```

- [ ] **Step 2: 跑测试确认失败**

Run: `python3 -I tests/tools/test_flush_trace.py`
Expected: FAIL（当前正则要求行首匹配或 `cb=(\S+)` 取到 `0x7f1a` 可转 int；若已通过，把正则改为 `cb=(?:0x)?([0-9a-fA-F]+)` 并确认 RED 原因）

- [ ] **Step 3: 实现**

`xcmFlushTraceOn` 增加 `#if defined(XCM_FLUSH_TRACE_DEFAULT) static bool on = true; #else getenv ... #endif`；`_flushIOSurfacesOnce` 的 `fprintf` 换成
`os_log_error(OS_LOG_DEFAULT, "XCM FLUSH cb=0x%{public}llx sid=0x%{public}x bytes=%{public}zu", (unsigned long long)(uintptr_t)(__bridge void *)self, [tex iosurfaceID], [tex iosurfaceAllocSize]);`
`build-bundle.sh`：`[ -z "${BERINGIA_XCM_FLUSH_TRACE_DEFAULT:-}" ] || perf_flags+=(-DXCM_FLUSH_TRACE_DEFAULT=1)`。

- [ ] **Step 4: 跑测试确认通过 + 编译**

Run: `python3 -I tests/tools/test_flush_trace.py && . scripts/lib/env.sh && BERINGIA_XCM_PERF_DEFAULT=1 BERINGIA_XCM_FLUSH_TRACE_DEFAULT=1 gpu/cpu-metal/scripts/build-bundle.sh`
Expected: OK；`==> built .../XnuCpuMetal.bundle`

- [ ] **Step 5: 提交**

```bash
git add gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm gpu/cpu-metal/scripts/build-bundle.sh tools/debug/flush_trace.py tests/tools/test_flush_trace.py
git commit -m "feat(plugin): compile-time flush trace through os_log"
```

---

### Task 2: run-p1.sh 开关与证据字段

**Files:**
- Modify: `/home/solar/beringia-work/p1/run-p1.sh`（仓库外，运维）
- Modify: `tools/debug/readback_ab.py`（读 `read_whole=`）
- Test: `tests/tools/test_readback_ab.py`

**Interfaces:**
- Consumes: 现有 `summary.txt` 写块、镜像 patch 的 `$m` 挂载点。
- Produces: `summary.txt` 新增 `read_whole=0|1`、`bundle_dir=<path>`；`compare()` 返回 `off_read_whole`/`on_read_whole`。

- [ ] **Step 1: 写失败测试**

```python
def test_compare_reads_the_switch_state(self):
    with tempfile.TemporaryDirectory() as d:
        off = make_evidence(pathlib.Path(d) / "off", 9.0, 10.0, 9.5)
        on = make_evidence(pathlib.Path(d) / "on", 10.5, 8.0, 7.5)
        (off / "summary.txt").write_text("read_whole=0\n")
        (on / "summary.txt").write_text("read_whole=1\n")
        r = compare(off, on)
        self.assertEqual(r["off_read_whole"], 0)
        self.assertEqual(r["on_read_whole"], 1)
```

- [ ] **Step 2: 跑测试确认失败**

Run: `python3 -I tests/tools/test_readback_ab.py`
Expected: FAIL `KeyError: 'off_read_whole'`

- [ ] **Step 3: 实现工具与脚本**

`readback_ab.py`：从每个目录的 `summary.txt` 用 `re.search(r"^read_whole=([01])", text, re.M)` 取状态；CLI 打印；两侧状态相同则打印 `warning: both sides have the same read_whole state`。
`run-p1.sh`：
- 顶部 `read_whole=${P1_READ_WHOLE:-0}; bundle_dir=${P1_BUNDLE_DIR:-$BERINGIA_WORK/gpu/dzn/remote-client-perf}`，把 `perf_rc` 的引用改为 `$bundle_dir`；
- 镜像 patch 末尾加 `[ "$read_whole" = 1 ] && touch "$m/private/var/tmp/xm2v-read-whole" || rm -f "$m/private/var/tmp/xm2v-read-whole"`；
- `summary.txt` 写块加 `echo "read_whole=$read_whole"` 与 `echo "bundle_dir=$bundle_dir"`；
- `P1_FLUSH_TRACE=1` 时在 xcm-perf harvest 后追加
  `ssh_run 'echo beringia | sudo -S log show --last 30m --predicate "eventMessage CONTAINS \"XCM FLUSH\"" 2>/dev/null | tail -n 5000' > "$ev/xcm-flush.log"`。

- [ ] **Step 4: 跑测试确认通过 + 语法检查**

Run: `python3 -I tests/tools/test_readback_ab.py && bash -n /home/solar/beringia-work/p1/run-p1.sh`
Expected: OK；无输出

- [ ] **Step 5: 提交**

```bash
git add tools/debug/readback_ab.py tests/tools/test_readback_ab.py
git commit -m "feat(tools): read the read-whole switch state in the A/B comparison"
```

---

### Task 3: 在 HEAD 构建标准产物与两个变体

**Files:** 无仓库文件；产物在 `$BERINGIA_WORK/gpu/dzn/{remote-client,remote-client-perf,remote-client-flush}`。

**Interfaces:**
- Consumes: Task 1 的 `BERINGIA_XCM_FLUSH_TRACE_DEFAULT`；现有 `build-bundle.sh`/`build-remote-client.sh`/`artifacts.sh`。
- Produces: 两个变体目录与它们的 `Contents/MacOS/XnuCpuMetal` sha256。

- [ ] **Step 1: 标准产物**

Run: `. scripts/lib/env.sh && scripts/build/artifacts.sh --gate p1-gpu && python3 -I tools/build/check_artifacts.py --gate p1-gpu`
Expected: `OK 4 artifacts`

- [ ] **Step 2: perf 变体**

Run: `BERINGIA_XCM_PERF_DEFAULT=1 gpu/cpu-metal/scripts/build-bundle.sh && BERINGIA_REMOTE_CLIENT_OUT=$BERINGIA_WORK/gpu/dzn/remote-client-perf gpu/dxg/scripts/build-remote-client.sh`
Expected: 两行 `==> built`；`sha256sum .../remote-client-perf/XnuCpuMetal.bundle/Contents/MacOS/XnuCpuMetal`

- [ ] **Step 3: perf+flush 变体**

Run: `BERINGIA_XCM_PERF_DEFAULT=1 BERINGIA_XCM_FLUSH_TRACE_DEFAULT=1 gpu/cpu-metal/scripts/build-bundle.sh && BERINGIA_REMOTE_CLIENT_OUT=$BERINGIA_WORK/gpu/dzn/remote-client-flush gpu/dxg/scripts/build-remote-client.sh`
Expected: 同上；记录两个 sha 到下一步的 run 记录里

- [ ] **Step 4: 恢复标准 dist**

Run: `scripts/build/artifacts.sh --gate p1-gpu && python3 -I tools/build/check_artifacts.py --gate p1-gpu`
Expected: `OK 4 artifacts`（变体目录不受影响）

---

### Task 4: 基线 run（E1）

**Files:** 证据目录 `$BERINGIA_WORK/p1/evidence-<run>`。

- [ ] **Step 1: 安静 host 检查**

Run: `cat /proc/loadavg; lsmod | grep -c beringia; pgrep -af beringia-gpud`
Expected: load1 < 1.0；0；无输出

- [ ] **Step 2: 跑基线**

Run（root，后台）: `cd /home/solar/beringia-work/p1 && P1_READ_WHOLE=0 P1_BUNDLE_DIR=/home/solar/beringia-work/gpu/dzn/remote-client-perf exec bash ./run-p1.sh`
Expected: `P1 job done`；`summary.txt` 含 `read_whole=0`、`bundle_dir=...remote-client-perf`、`tccd_restarted=1`

- [ ] **Step 3: 解析 E1**

Run: `python3 -I tools/debug/rates.py DIR` and `grep -m5 "BUDGET readback" DIR/gpud.log`
Expected: `probe A/B` 速率、`readback` 行存在；记录 readback 均值

---

### Task 5: read-whole A/B run（E2）

- [ ] **Step 1: 跑 on 侧**

Run: `cd /home/solar/beringia-work/p1 && P1_READ_WHOLE=1 P1_BUNDLE_DIR=.../remote-client-perf exec bash ./run-p1.sh`
Expected: `summary.txt` 含 `read_whole=1`

- [ ] **Step 2: 比较**

Run: `python3 -I tools/debug/readback_ab.py --off DIR_BASE --on DIR_ON`
Expected: 打印 `probe rate/get_bytes/readback` 两侧；无 `same read_whole state` 警告

- [ ] **Step 3: 判定**

若 `get_bytes` 或 `readback` 均值下降 ≥2 ms → 记录“显示路径改整张读”；否则保留 changed-page。写进 Task 7 的记录。

---

### Task 6: flush trace run（E3）

- [ ] **Step 1: 跑 flush 变体**

Run: `cd /home/solar/beringia-work/p1 && P1_READ_WHOLE=0 P1_BUNDLE_DIR=.../remote-client-flush P1_FLUSH_TRACE=1 exec bash ./run-p1.sh`
Expected: 证据含 `xcm-flush.log`，行数 >1000

- [ ] **Step 2: 汇总**

Run: `python3 -I tools/debug/flush_trace.py DIR/xcm-flush.log`
Expected: `flushes > 0`；`by_sid` 中显示 surface 占绝大多数；`per_cb` 显示多个命令缓冲读同一 sid

- [ ] **Step 3: 每帧次数**

用相位窗口（与根因文档相同的 guest 墙钟区间）统计 `flushes` 与 `present_trace` 的 presents，算 flushes/present；写进 Task 7。

---

### Task 7: 决策记录与更新

**Files:**
- Create: `docs/research/2026-12-06-readback-cost-runs.md`

- [ ] **Step 1: 写记录**（三次 run 的 id/commit/bundle sha/read_whole、E1 的 readback 均值、E2 的 A/B 表、E3 的 flushes/present 与 by_sid、按决策矩阵的结论）
- [ ] **Step 2: 提交**

```bash
git add docs/research/2026-12-06-readback-cost-runs.md
git commit -m "docs: readback cost measurement runs and the Z1/B7 decision"
```

## 自评

- **Spec 覆盖**：E1（Task 4）、E2（Tasks 2/5）、E3（Tasks 1/6）、决策（Task 7）；E4 已在上一计划完成（B4=0），E5 的协议/ gate 已交付，本计划不重复。
- **步骤扫描**：每个代码/脚本步骤给出精确文件、开关名、正则与运行命令；三次 run 各自有可核对的证据字段；没有“TBD/处理边界”式空步。
- **类型一致**：`read_whole` 字段、`bundle_dir`、`summary()`/`compare()` 的键在工具、脚本、测试之间一致。
- **Review Focus**：观察者效应（Task 3 的 sha 记录）、开关时序（镜像 patch）、日志截断（5000 行）、A/B 顺序（两次 boot）、证据完整性（read_whole 必填）均有对应步骤。
- **比例**：计划只给接口、开关、命令与判据；不改动实现代码以外的路径，Z1/B7 的实现留给决策后的下一份计划。
