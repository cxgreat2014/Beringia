<!-- SPDX-License-Identifier: GPL-2.0-only -->
# P1 guest present-path root-cause investigation Implementation Plan
**状态：** done（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用 guest Metal bundle 自带的 `XCM PERF` 直方图、kext/gpud 时序和 WindowServer 采样，把 guest 呈现只有 ~6–8/s 的根因定位到具体阶段（2v 完成等待、display 读回/上传、WindowServer CPU 或帧调度），并修好 phase B 的 tccd 重启；产出一份带数字的根因结论与下一修复范围，acceptance 只在 checker 真实 PASS 时改变。

**Architecture:** 三个测量源加一个小修复。`tools/disk/windowserver-env.py` 给镜像里的 WindowServer job 加 `XNU_CPU_METAL_PERF=1`，让 bundle 每 15 s 通过 `os_log` 输出 wait_async / writer_wait / get_bytes / display_fused / display_upload / flush_iosurfaces 的 mean/p50/p95/p99/max；`tools/debug/present_trace.py` 把 kext 的 presents 行与 gpud 的 display FRAME 行解析成呈现速率与 ring 延迟；`p1_check.py` 用 `tccd_restarted` marker 判定 tccd 重启。一次仪器化 gate run 同时采集三者与 `top`/`sample`，按阶段填一张延迟表并给出根因判定；只有证据显示 CPU 饱和时才追加一次 8 vCPU 佐证 run。

**Tech Stack:** Python 3 stdlib（plistlib、re、statistics）、Bash runbook、macOS guest 工具（`top`、`sample`、`log`、`pgrep`/`pkill`）、runq + 现有 gate 工具链。

**Spec:** `docs/research/2026-12-05-route-c-v1-acceptance.md`（P1 观测与 tccd 要求）、`docs/research/2026-12-06-p1-gpu-attribution.md`（6–8/s 的已知归因与未建立项）、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:231-336`（XCM PERF 的定义与 15 s 输出）。

## Global Constraints

- 所有 Python 检查/测试用 `python3 -I`；只用 stdlib。
- 真实 run 只走 `runq` 与 `/home/solar/beringia-work/p1/run-p1.sh`；每次 boot 必须有 live viewer，禁止 headless。
- 每次 run 前 host 安静：`load1 < 1.0`、无 `beringia_*` 模块、无残留 `beringia-gpud`/`beringia-viewer`；preflight 记录。
- 每次 run 前重建 gate 产物（HEAD 移动即 stale），`check_artifacts.py --gate p1-gpu` 必须 `OK 4 artifacts`。
- acceptance 的 P1 行只允许在 `p1_check.py` 判 PASS 后修改；`route-c-docs-check.py` 的 all-gates-PENDING 规则需在同一 commit 更新。
- 只 commit 不 push、不合并；不改 golden、不改 Windows 显示/网络设置；新文件带 `SPDX-License-Identifier: GPL-2.0-only`。

## Review Focus

- **`XCM PERF` 没有出现**（plist 没改到 / WindowServer 没重新加载 bundle / 谓词不对）：证据记录缺失原因，run 继续；根因文档明确写"该阶段未被测量"，不得用缺失数据下结论。
- **WindowServer job 的 plist 不存在、是二进制或结构不同**：`windowserver-env.py` 在 boot 前以清晰错误退出，不留下半个镜像修改。
- **tccd 进程找不到或 kill 后不重启**：`tccd_restarted=0`，checker 报 PENDING；run 不挂死、不误判 PASS。
- **`sample`/`top` 在 guest 失败（SIP/权限）**：证据目录记录失败文本，run 继续。
- **大文件**：`present_trace.py` 逐行流式读 2.5 GB console；`log show` 用 `--last` 限定窗口，输出重定向后不进入控制台。

---

### Task 1: Present-rate trace parser

**Files:**
- Create: `tools/debug/present_trace.py`
- Test: `tests/tools/test_present_trace.py`

**Interfaces:**
- Produces:
  - `parse_kext(text: str) -> dict`：`{"windows": [{"ms": int, "presents": int, "rate": float, "copied": int, "sent": int, "switches": int, "total": int, "ring_sent": int, "ring_full": int, "answers": int, "shown": int, "unknown": int, "dropped": int}], "rates": list[float], "median_rate": float|None, "max_rate": float|None}`。
  - `parse_frames(text: str) -> dict`：`{"frames": list[dict], "guest_interval_ms": {"p50": float|None, "p95": float|None, "max": float|None}, "host_latency_ms": {...}}`；FRAME 行含 `ring, seq, guest_ns, recv_ns, done_ns`，guest 间隔取相邻 `guest_ns` 差，host 延迟取 `done_ns - recv_ns`。
  - `summary(path: pathlib.Path) -> dict`；CLI `python3 -I tools/debug/present_trace.py FILE [--json]`，逐行流式读取任意大文件，退出 0。

- [x] **Step 1: Write the failing test** — `97bf67f`

```python
# tests/tools/test_present_trace.py
import pathlib, sys, unittest
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
from tools.debug.present_trace import parse_kext, parse_frames

KEXT = """[67419.175610] beringia: xnu1: BeringiaDisplayPipe: 10252 ms: 27 presents (2.6/s), 0 copied, 27 sent, 27 surface changes; 971 in all; display ring open: 972 sent, 0 not sent (full), 971 answers: 971 shown, 0 unknown surfaces, 0 dropped
[67429.238299] beringia: xnu2: BeringiaDisplayPipe: 10062 ms: 114 presents (11.3/s), 0 copied, 114 sent, 114 surface changes; 1085 in all; display ring open: 1086 sent, 0 not sent (full), 1085 answers: 1085 shown, 0 unknown surfaces, 0 dropped
"""

FRAMES = """[683467] FRAME ring=1 seq=1 sid=8 seed=0x2 guest_ns=1000000000 recv_ns=2000000000 done_ns=2001000000 sent=1 answers=1 shown=1 unknown=0 dropped=0
[683467] FRAME ring=1 seq=2 sid=8 seed=0x2 guest_ns=1180000000 recv_ns=2180000000 done_ns=2181000000 sent=2 answers=2 shown=2 unknown=0 dropped=0
"""

class PresentTraceTest(unittest.TestCase):
    def test_kext_windows_and_rates(self):
        p = parse_kext(KEXT)
        self.assertEqual(len(p["windows"]), 2)
        self.assertAlmostEqual(p["windows"][1]["rate"], 11.3)
        self.assertEqual(p["windows"][1]["shown"], 1085)
        self.assertAlmostEqual(p["median_rate"], 6.95, places=2)
        self.assertAlmostEqual(p["max_rate"], 11.3)

    def test_frame_intervals_and_host_latency(self):
        p = parse_frames(FRAMES)
        self.assertEqual(len(p["frames"]), 2)
        self.assertAlmostEqual(p["guest_interval_ms"]["max"], 180.0, places=1)
        self.assertAlmostEqual(p["host_latency_ms"]["max"], 1.0, places=1)

    def test_no_lines_is_none_not_error(self):
        p = parse_kext("nothing here\n")
        self.assertEqual(p["windows"], [])
        self.assertIsNone(p["median_rate"])

if __name__ == "__main__":
    unittest.main()
```

- [x] **Step 2: Run test to verify it fails** — `97bf67f`

Run: `python3 -I tests/tools/test_present_trace.py`
Expected: FAIL with `ModuleNotFoundError: No module named 'tools.debug.present_trace'`

- [x] **Step 3: Implement `tools/debug/present_trace.py`** — `97bf67f`

Stream lines with `for line in f`; regexes exactly as the fixtures: kext `BeringiaDisplayPipe: (\d+) ms: (\d+) presents \(([\d.]+)/s\), (\d+) copied, (\d+) sent, (\d+) surface changes; (\d+) in all; display ring open: (\d+) sent, (\d+) not sent \(full\), (\d+) answers: (\d+) shown, (\d+) unknown surfaces, (\d+) dropped`; FRAME `\[(\d+)\] FRAME ring=(\d+) seq=(\d+) sid=\d+ seed=\S+ guest_ns=(\d+) recv_ns=(\d+) done_ns=(\d+)`. `median_rate` uses `statistics.median`; empty -> None. CLI prints `kext presents: median X.X/s max Y.Y/s (N windows); frames: guest interval p50 … ms, host latency p50 … ms`.

- [x] **Step 4: Run test to verify it passes** — `97bf67f`

Run: `python3 -I tests/tools/test_present_trace.py`
Expected: `Ran 3 tests ... OK`

- [ ] **Step 5: Run it on the last run's console (streaming, no copy)**

Run: `python3 -I tools/debug/present_trace.py /mnt/e/beringia-archive/runs/20261206-013301/console.log`
Expected: median/max present rates near the kext's own values (roughly 2–11/s), `host latency p50` around 1 ms; no traceback.

- [x] **Step 6: Commit** — `97bf67f`

```bash
git add tools/debug/present_trace.py tests/tools/test_present_trace.py
git commit -m "tools: trace the guest pipe's present rate and ring latency"
```

---

### Task 2: WindowServer perf enablement and harvest

**Files:**
- Create: `tools/disk/windowserver-env.py`
- Test: `tests/tools/test_windowserver_env.py`
- Modify (outside the repo): `/home/solar/beringia-work/p1/run-p1.sh`（image patch + `log show` harvest）

**Interfaces:**
- Produces:
  - `find_windowserver_plist(mount: pathlib.Path) -> pathlib.Path`：先找 `System/Library/LaunchDaemons/com.apple.WindowServer.plist` 与 `System/Library/LaunchAgents/com.apple.WindowServer.plist`；都没有时扫描这两个目录里 `Label == "com.apple.WindowServer"` 的 plist；找不到抛 `SystemExit` 并列出扫过的目录。
  - `set_env(plist_path: pathlib.Path, values: dict[str, str]) -> bool`：并入顶层 `EnvironmentVariables`，值相同则返回 False（幂等）；按原格式写回（文件头是 `bplist00` 时用 `plistlib.FMT_BINARY`，否则 `FMT_XML`）。
  - CLI：`windowserver-env.py KEY=VALUE... MOUNTPOINT`，打印修改的 plist 与键值。

- [x] **Step 1: Write the failing test** — `b0ad812`

```python
# tests/tools/test_windowserver_env.py
import importlib.util, pathlib, plistlib, sys, tempfile, unittest
repo = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(repo))
spec = importlib.util.spec_from_file_location("windowserver_env", repo / "tools/disk/windowserver-env.py")
we = importlib.util.module_from_spec(spec)
spec.loader.exec_module(we)

class WindowServerEnvTest(unittest.TestCase):
    def make_mount(self, binary=False):
        tmp = tempfile.TemporaryDirectory(); self.addCleanup(tmp.cleanup)
        mount = pathlib.Path(tmp.name)
        d = mount / "System/Library/LaunchDaemons"; d.mkdir(parents=True)
        p = d / "com.apple.WindowServer.plist"
        data = {"Label": "com.apple.WindowServer", "Program": "/System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer", "EnvironmentVariables": {"EXISTING": "1"}}
        p.write_bytes(plistlib.dumps(data, fmt=plistlib.FMT_BINARY if binary else plistlib.FMT_XML))
        return mount, p

    def test_adds_and_merges_environment(self):
        mount, p = self.make_mount()
        self.assertTrue(we.set_env(p, {"XNU_CPU_METAL_PERF": "1"}))
        data = plistlib.loads(p.read_bytes())
        self.assertEqual(data["EnvironmentVariables"]["XNU_CPU_METAL_PERF"], "1")
        self.assertEqual(data["EnvironmentVariables"]["EXISTING"], "1")
        self.assertFalse(we.set_env(p, {"XNU_CPU_METAL_PERF": "1"}))

    def test_binary_plist_stays_binary(self):
        mount, p = self.make_mount(binary=True)
        we.set_env(p, {"XNU_CPU_METAL_PERF": "1"})
        self.assertTrue(p.read_bytes().startswith(b"bplist00"))

    def test_find_by_label_and_missing(self):
        mount, p = self.make_mount()
        self.assertEqual(we.find_windowserver_plist(mount), p)
        empty = pathlib.Path(tempfile.mkdtemp())
        with self.assertRaises(SystemExit):
            we.find_windowserver_plist(empty)
```

- [x] **Step 2: Run test to verify it fails** — `b0ad812`

Run: `python3 -I tests/tools/test_windowserver_env.py`
Expected: FAIL because `tools/disk/windowserver-env.py` does not exist.

- [x] **Step 3: Implement `tools/disk/windowserver-env.py`** — `b0ad812`

As the interfaces block; `set_env` compares the merged dict before writing; write through a temporary file in the same directory and `os.replace` so a failed write never leaves a truncated plist. Print `windowserver-env: <path>: KEY=VALUE` for each changed key.

- [x] **Step 4: Run test to verify it passes** — `b0ad812`

Run: `python3 -I tests/tools/test_windowserver_env.py`
Expected: `Ran 3 tests ... OK`

- [x] **Step 5: Wire the image patch and the harvest into `run-p1.sh`** — `7618432`

In the `patch()` function (after `sandbox-allow-jit.py`):
```bash
python3 -I tools/disk/windowserver-env.py XNU_CPU_METAL_PERF=1 "$m" && \
```
After phase B's probe log is copied, harvest the bundle's histograms:
```bash
ssh_run 'log show --last 20m --predicate "eventMessage CONTAINS \"XCM PERF\"" 2>/dev/null | tail -n 200' > "$ev/xcm-perf.log" 2>&1
```
Expected after a run: `xcm-perf.log` contains `XCM PERF wait_async ...` lines; if it is empty, the run's report records that the perf path was not exercised.

- [x] **Step 6: Commit the repo files** — `b0ad812`

```bash
git add tools/disk/windowserver-env.py tests/tools/test_windowserver_env.py
git commit -m "tools: enable the Metal bundle's perf histograms for WindowServer"
```

---

### Task 3: tccd restart by process and the checker marker

**Files:**
- Modify: `tests/gpu/p1_check.py`、`tests/tools/test_p1_check.py`
- Modify (outside the repo): `/home/solar/beringia-work/p1/run-p1.sh`
- Modify: `docs/research/2026-12-05-route-c-v1-acceptance.md`（P1 程序）

**Interfaces:**
- Produces: `_tccd_restart_reason(evidence)` 优先读 `summary.txt` 的 `tccd_restarted=`：`=1` 通过；`=0` -> `phase B: tccd restart failed (marker)`；无 marker 时沿用 `tccd-restart.log` 启发式（missing / Could not find service / Could not kickstart / No such process）。
- `run-p1.sh` phase B：`pgrep -x tccd` 取 before；`sudo pkill -x tccd`；2 s 后取 after；两者不同且非空才写 `tccd_restarted=1`，否则 `=0`；before/after 写入 `$ev/tccd-restart.log`。

- [x] **Step 1: Write the failing tests (marker rule)** — `0dffaa9`

```python
def test_marker_one_overrides_a_failed_log(self):
    with tempfile.TemporaryDirectory() as d:
        ev = pathlib.Path(d) / "ev"; write_evidence(ev, PASS_A, PASS_A)
        (ev / "summary.txt").write_text("redwindow_events=" + EVENTS.strip() + "\ntccd_restarted=1\n")
        (ev / "tccd-restart.log").write_text("Could not find service\n")
        verdict, reasons = check_evidence(ev)
        self.assertEqual(verdict, "PASS", reasons)

def test_marker_zero_is_pending(self):
    with tempfile.TemporaryDirectory() as d:
        ev = pathlib.Path(d) / "ev"; write_evidence(ev, PASS_A, PASS_A)
        (ev / "summary.txt").write_text("redwindow_events=" + EVENTS.strip() + "\ntccd_restarted=0\n")
        verdict, reasons = check_evidence(ev)
        self.assertEqual(verdict, "PENDING")
        self.assertTrue(any("tccd restart failed (marker)" in r for r in reasons))
```

- [x] **Step 2: Run test to verify it fails** — `0dffaa9`

Run: `python3 -I tests/tools/test_p1_check.py`
Expected: the two new tests FAIL (marker ignored; the `1` case falls back to the failed log -> PENDING, the `0` case passes).

- [x] **Step 3: Implement the marker rule** — `0dffaa9`

Parse `tccd_restarted=(\d)` from `summary.txt` in `_tccd_restart_reason`; if present, `1` -> None, `0` -> the marker reason; only when absent use the existing `tccd-restart.log` logic. Keep the reason strings from the interface block.

- [x] **Step 4: Update `run-p1.sh` and the acceptance procedure** — `0dffaa9`、`7618432`

Replace the phase-B kickstart block with the process restart and marker; record `before=<pid> after=<pid>` in `$ev/tccd-restart.log`. In the acceptance P1 procedure, state that the restart is by process (`pkill -x tccd`, launchd relaunches it) and that the checker requires `tccd_restarted=1`. Gate rows stay PENDING.

- [x] **Step 5: Run the tests and the docs checker** — `0dffaa9`

Run: `python3 -I tests/tools/test_p1_check.py && python3 -I tests/gpu/route-c-docs-check.py`
Expected: `Ran 10 tests ... OK`（原 8 + 2）；docs checker PASS。

- [x] **Step 6: Commit the repo files** — `0dffaa9`

```bash
git add tests/gpu/p1_check.py tests/tools/test_p1_check.py docs/research/2026-12-05-route-c-v1-acceptance.md
git commit -m "tests: take the tccd restart from the run marker"
```

---

### Task 4: Instrumented root-cause run

**Files:**
- Create: `docs/research/2026-12-06-p1-present-root-cause.md`

- [x] **Step 1: Preconditions and build** — `7618432`

Run: quiet host check (`load1 < 1.0`, no modules/stray), `. scripts/lib/env.sh`, `scripts/build/artifacts.sh --gate p1-gpu`, `python3 -I tools/build/check_artifacts.py --gate p1-gpu` -> `OK 4 artifacts`. The artifact build must include the Task 2 `run-p1.sh` patch (no bundle rebuild needed; the perf is opt-in by env).

- [x] **Step 2: Add `top`/`sample` to the phase-B harvest (if not already added by Task 2)** — `7618432`

```bash
ssh_run 'hostname; sysctl -n hw.ncpu; top -l 2 -s 1 -o cpu | head -40' > "$ev/guest-top.log" 2>&1
ssh_run 'echo beringia | sudo -S sample WindowServer 3 1 -file /var/tmp/ws.sample >/dev/null 2>&1; cat /var/tmp/ws.sample' > "$ev/windowserver-sample.txt" 2>&1
```

- [x] **Step 3: Run the gate** — `7618432`

Run `/home/solar/beringia-work/p1/run-p1.sh` in the background and wait for completion (~15–25 min). Confirm `xcm-perf.log` contains `XCM PERF` lines and `tccd-restart.log`/summary carry the marker.

- [x] **Step 4: Parse and fill the stage table** — `7618432`

Run with the newest evidence dir:
```bash
python3 -I tools/debug/present_trace.py /mnt/c/Users/solar/xnu-work/runs/<run>/console.log
python3 -I tools/debug/rates.py /home/solar/beringia-work/p1/evidence-<run>
python3 -I tests/gpu/p1_check.py --evidence /home/solar/beringia-work/p1/evidence-<run>
```
`docs/research/2026-12-06-p1-present-root-cause.md` must hold one table with these rows and a measured value for each (or "not measured" + the reason):

| stage | source | measured |
|---|---|---|
| app/CA window update | probe `seed_changes/s` | |
| WindowServer CPU vs wait | `guest-top.log` + `windowserver-sample.txt` | |
| 2v command completion wait | `XCM PERF wait_async` (mean/p95/max) | |
| display readback/upload | `XCM PERF display_fused`, `display_upload`, `get_bytes` | |
| IOSurface flush | `XCM PERF flush_iosurfaces` | |
| display pipe present cadence | `present_trace` kext median/max | |
| gpud ring processing | gpud `BUDGET register_total`, `display_process` | |
| viewer | `viewer.log` fps | |

Then one root-cause paragraph: name the stage with the dominant share of the 1/6–8 fps period (≈125–165 ms/frame) and state what it rules out. Example criteria: `wait_async` mean ≈ the frame period and WindowServer low CPU -> the guest waits on the host GPU completion; `display_fused`/`display_upload`/`get_bytes` dominate -> the bundle's display path is the cost; WindowServer CPU near 100% with small waits -> guest CPU-bound; none of them near the period -> frame pacing (WindowServer deliberately not compositing), and the open question moves to its scheduler.

- [x] **Step 5: Commit the root-cause record** — `7618432`

```bash
git add docs/research/2026-12-06-p1-present-root-cause.md
git commit -m "docs: locate the guest present bottleneck"
```

---

### Task 5: Corroboration run at 8 vCPU (only if Task 4 says CPU-bound)

**Files:**
- Modify: `docs/research/2026-12-06-p1-present-root-cause.md`（追加一节）

- [x] **Step 1: Decide whether the task applies** — `7618432`

Run it only when Task 4's `top` shows WindowServer (or its CA/2v threads) at or near the 4-vCPU capacity and the XCM waits are small; otherwise record `corroboration skipped: <reason>` in the root-cause doc and stop.

- [ ] **Step 2: Run the A/B**

Export `BERINGIA_NCPUS=8` before `run-p1.sh` (local.env's `:=` keeps it); rebuild artifacts; confirm `meta.txt` `ncpus=8` and gpud on CPUs 0,9–19. Parse with the same commands as Task 4.

- [ ] **Step 3: Record and decide**

Append the 8-vCPU row/table to the root-cause doc. If 8 vCPU raises the present median and the probe rates to ≥55/s and the checker exits 0, the guest is CPU-bound: adopt `BERINGIA_NCPUS>=8` in the gate runbook and update the acceptance P1 row (run id/commit), `docs/development/testing.md`, and the docs-checker all-PENDING rule in the same commit. Otherwise the root cause stands as Task 4 measured it; keep P1 PENDING.

- [ ] **Step 4: Run all checks and commit**

```bash
python3 -I tests/tools/test_present_trace.py && python3 -I tests/tools/test_windowserver_env.py && \
python3 -I tests/tools/test_p1_check.py && python3 -I tests/tools/test_rates.py && \
python3 -I tests/gpu/route-c-docs-check.py
git add docs/research/2026-12-06-p1-present-root-cause.md
git commit -m "docs: corroborate the root cause at 8 vCPU"
```

---

## Self-Review

**1. Spec coverage:** the existing XCM PERF instrumentation -> Task 2; the present/kext/gpud timing -> Task 1; the tccd restart requirement -> Task 3; the root-cause verdict and next scope -> Task 4; the CPU-bound corroboration (only when warranted) -> Task 5. No acceptance change without a real checker PASS.

**2. Step scan:** every code step names its file, signature, regex and test; the run steps have exact commands and expected evidence files. The conditional Task 5 has an explicit trigger and a skip record, not a TBD.

**3. Type consistency:** `parse_kext`/`parse_frames` keys match the tests and CLI; `find_windowserver_plist`/`set_env` are used by the CLI and tests; `tccd_restarted` is the same key in run-p1.sh, the checker and the tests; the XCM PERF names match `XnuCpuMetalPlugin.mm:251-257`.

**4. Review Focus:** missing XCM PERF (Task 4 records "not measured"), plist missing/binary (Task 2 tests), tccd not found (Task 3 tests), sample failure (Task 2/4 evidence), huge files (Task 1 streaming, Task 2 `--last`).

**5. Proportion:** two small tools, one checker rule, one run record and one optional corroboration; no builder, protocol or dzn changes.
