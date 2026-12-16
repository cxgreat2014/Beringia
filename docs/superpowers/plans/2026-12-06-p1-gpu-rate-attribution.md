<!-- SPDX-License-Identifier: GPL-2.0-only -->
# P1 GPU 捕获速率归因与收口 Implementation Plan
**状态：** done（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让 P1 GPU gate 从"失败不可解释"变成"可测量、可归因、可重复"：给 capture-probe 的冷启动加可测试的重试，给每次 run 补上 guest present rate / viewer rate / probe rate 的统一解析与验收判定，并在受控 host 上跑一次 gate，由检查器输出决定 P1 是 PASS 还是 PENDING。

**Architecture:** 四个互相独立的小件加一次真实 run。`tools/debug/rates.py` 把 evidence 目录解析成统一的速率字典；`tests/gpu/p1_check.py` 把 acceptance 文档的 P1 规则编码成 PASS/PENDING；`tests/gates/preflight.py` 增加 host 忙碌/残留进程与已加载模块的硬检查；`tools/macos/capture-start.{h,c}` 是纯 C 的重试状态机（Linux 上可单测），capture-probe 用它把 `startCapture` 的 10 s 超时扩展为两轮 45 s 尝试。最后在无构建/无 e2e/load1<1 的 host 上跑一次 `run-p1.sh`，用 rates + checker 归因，写 `docs/research/2026-12-06-p1-gpu-attribution.md`；只有 checker 判 PASS 才改 acceptance 的 P1 行。

**Tech Stack:** Python 3 stdlib（unittest、re、json、pathlib）、C99（`cc` 在 Linux 编译测试；probe 由 DroidVM 工具链交叉编译）、Bash（runbook）、ScreenCaptureKit（Objective-C/ARC）。

**Spec:** `docs/research/2026-12-05-route-c-v1-acceptance.md`（P1 观测规则、`--animate 120`、`--fps 120`、`≥55 frames with a surface per second`）与 `docs/research/2026-12-05-build-artifact-hygiene.md`（R1–R8：manifest、preflight、run provenance）。

## Global Constraints

- 所有 Python 检查/测试用 `python3 -I`；只用 stdlib，不引入第三方依赖。
- 产物只能从 manifest 消费：本计划任何 commit 之后、真实 run 之前，必须 `scripts/build/artifacts.sh --gate p1-gpu && python3 -I tools/build/check_artifacts.py --gate p1-gpu`。
- 真实 run 只走 `runq` 与 `/home/solar/beringia-work/p1/run-p1.sh`；每次 boot 必须有 live viewer（`beringia-viewer --view-only`），禁止 headless。
- 不修改 golden、不修改 Windows 显示/网络设置；只 commit，不 push、不合并。
- 新文件带 `SPDX-License-Identifier: GPL-2.0-only`；`tests/gpu/route-c-docs-check.py` 必须 PASS。
- acceptance 的 P1 行只允许在 checker 对真实 evidence 判 PASS 后修改，并记录 run id 与 commit。
- 既有证据只读：`$BERINGIA_WORK/p1/evidence-*` 是运行记录，测试可引用其片段作为 fixture 文本，但不复制整录。

## Review Focus

- **冷启动两轮都超时**：期望 probe 打印最终的 `startCapture failed: timed out after 2 attempts` 并以 5 退出；checker 报 PENDING，run 不挂死。
- **viewer/display 背压**：viewer 只有 1–6 fps、guest window 的 `seed_changes` 同速下降时，期望 rates 同时给出 viewer、guest present、probe 三个速率，归因不写成"SCK 慢"。
- **残留的上一轮 gpud/viewer**：期望 preflight 在拷贝磁盘前拒绝并指出 pid，不创建 run 目录。
- **probe 日志缺失/截断**：期望 rates 与 checker 输出"missing/empty"原因并以 2 退出，不抛 traceback。
- **旧脚本的 evidence（无 gpud.log、无 viewer-link 行）**：期望 rates 把缺失字段标成 `None`，仍返回已有字段。

---

### Task 1: Evidence rates parser

**Files:**
- Create: `tools/debug/rates.py`
- Test: `tests/tools/test_rates.py`

**Interfaces:**
- Produces:
  - `parse_probe(text: str) -> dict`：`{"seconds": int|None, "summary": dict|None, "start_error": str|None, "fps_series": list[float]}`；summary 含 `frames, complete, idle, blank, started, stopped, other, seed_changes, no_surface, lock_failed, avg_fps, best_fps, last_dirty, stopped_withError`（数值为 int/float）。
  - `parse_gpud(text: str) -> dict`：`{"display_presents": int|None, "display_process_ms": float|None}`（最后一次 `ring 1 (display): N sent` 与 `BUDGET display_process ... mean=X ms`）。
  - `parse_viewer(text: str) -> dict|None`：`{"frames": int, "seconds": float, "fps": float}`。
  - `rates(evidence_dir: pathlib.Path) -> dict`：`{"probe_a": ..., "probe_b": ..., "gpud": ..., "viewer": ..., "derived": {"probe_a_rate": float|None, "probe_b_rate": float|None, "seed_changes_per_s": float|None}}`。
  - 命令行：`python3 -I tools/debug/rates.py EVIDENCE_DIR [--json]`，缺文件时字段为 `None`，退出 0。

- [x] **Step 1: Write the failing test** — `8623474`

```python
# tests/tools/test_rates.py
import pathlib, sys, tempfile, unittest
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
from tools.debug.rates import parse_probe, parse_gpud, parse_viewer, rates

PROBE_B = """capture-probe: pid=2346 user=501 exe=/usr/local/libexec/beringia/capture-probe seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=39 owner='redwindow' title='' 640x400
capture-probe: capture started, running 60 s
capture-probe: frame 1 status=complete ios=58 seed=1 640x400 bpr=2560 rows=b4d58dcc94e7f85e dirty=1 lock=0
capture-probe: t=1755000001s fps=13.4 frames=807 complete=807 idle=0 blank=0 started=0 stopped=0 other=0 seed_changes=404
capture-probe: SUMMARY frames=807 complete=807 idle=0 blank=0 started=0 stopped=0 other=0 seed_changes=404 no_surface=0 lock_failed=0 avg_fps=13.4 best_fps=18.2 last_dirty=2 stoppedWithError=0
"""

PROBE_TIMEOUT = """capture-probe: pid=485 user=501 exe=/usr/local/libexec/beringia/capture-probe seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=30 owner='redwindow' title='' 640x400
capture-probe: startCapture timed out
"""

GPUD = """[683467] ring 1 (display): 5523 sent, 5523 answers, 5523 shown, 0 unknown, 0 dropped, 0 bad
[683467] BUDGET display_process n=11 mean=1.275 ms p50<=0.750 ms p95<=6.944 ms p99<=6.944 ms max=6.820 ms
"""

VIEWER = "beringia-viewer: 6492 frames in 1009.2 s: 6.4 fps; per look 0.09 ms (0.4% of the tiles changed)\n"

class RatesTest(unittest.TestCase):
    def test_probe_summary_and_derived_rate(self):
        p = parse_probe(PROBE_B)
        self.assertEqual(p["seconds"], 60)
        self.assertEqual(p["summary"]["frames"], 807)
        self.assertEqual(p["summary"]["seed_changes"], 404)
        self.assertAlmostEqual(p["summary"]["avg_fps"], 13.4)
        self.assertEqual(p["fps_series"], [13.4])
        self.assertIsNone(p["start_error"])

    def test_probe_timeout_is_an_error_not_a_summary(self):
        p = parse_probe(PROBE_TIMEOUT)
        self.assertIsNone(p["summary"])
        self.assertEqual(p["start_error"], "startCapture timed out")

    def test_gpud_and_viewer(self):
        g = parse_gpud(GPUD)
        self.assertEqual(g["display_presents"], 5523)
        self.assertAlmostEqual(g["display_process_ms"], 1.275)
        v = parse_viewer(VIEWER)
        self.assertEqual(v["frames"], 6492)
        self.assertAlmostEqual(v["seconds"], 1009.2)
        self.assertAlmostEqual(v["fps"], 6.4)

    def test_rates_degrades_when_files_are_missing(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d)
            (p / "probe2.log").write_text(PROBE_B)
            r = rates(p)
            self.assertEqual(r["probe_b"]["summary"]["frames"], 807)
            self.assertIsNone(r["probe_a"])
            self.assertIsNone(r["gpud"]["display_presents"])
            self.assertIsNone(r["viewer"])
            self.assertAlmostEqual(r["derived"]["probe_b_rate"], 13.4, places=1)

if __name__ == "__main__":
    unittest.main()
```

- [x] **Step 2: Run test to verify it fails** — `8623474`

Run: `python3 -I tests/tools/test_rates.py`
Expected: FAIL with `ModuleNotFoundError: No module named 'tools.debug.rates'`

- [x] **Step 3: Implement `tools/debug/rates.py`** — `8623474`

Regexes exactly as the fixtures: probe header `seconds=(\d+) fps=(\d+)`, SUMMARY in that key order, per-interval `t=[\d.]+s fps=([\d.]+)`, start errors `capture-probe: (shareable content .*|startCapture .*)`; gpud `ring 1 \(display\): (\d+) sent` and `BUDGET display_process n=\d+ mean=([\d.]+) ms`; viewer `(\d+) frames in ([\d.]+) s: ([\d.]+) fps`. `rates()` reads `probe1.log`, `probe2.log`, `gpud.log`, `viewer.log` if present; missing files → `None` for that key. Derived `probe_X_rate = (frames - idle) / (frames / avg_fps)` when both exist.

- [x] **Step 4: Run test to verify it passes** — `8623474`

Run: `python3 -I tests/tools/test_rates.py`
Expected: `Ran 4 tests ... OK`

- [x] **Step 5: Commit** — `8623474`

```bash
git add tools/debug/rates.py tests/tools/test_rates.py
git commit -m "tools: parse the rates a P1 run records"
```

---

### Task 2: P1 acceptance checker

**Files:**
- Create: `tests/gpu/p1_check.py`
- Test: `tests/tools/test_p1_check.py`

**Interfaces:**
- Consumes: `parse_probe` from Task 1 (`tools.debug.rates`).
- Produces: `check_evidence(evidence_dir: pathlib.Path) -> tuple[str, list[str]]`，返回 `("PASS", [])` 或 `("PENDING", reasons)`；`main(["--evidence", DIR, "--json"])` 以 0/2 退出。

- [x] **Step 1: Write the failing test** — `962718d`

```python
# tests/tools/test_p1_check.py
import pathlib, sys, tempfile, unittest
repo = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(repo))
sys.path.insert(0, str(repo / "tests/gpu"))
from p1_check import check_evidence

PASS_A = """capture-probe: pid=1 user=501 exe=x seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=31 owner='redwindow' title='' 640x400
capture-probe: capture started, running 60 s
capture-probe: frame 1 status=complete ios=58 seed=1 640x400 bpr=2560 rows=aa dirty=1 lock=0
capture-probe: SUMMARY frames=3333 complete=3311 idle=22 blank=0 started=0 stopped=0 other=0 seed_changes=2442 no_surface=22 lock_failed=0 avg_fps=55.4 best_fps=111.9 last_dirty=1 stoppedWithError=0
"""

TIMEOUT_A = """capture-probe: pid=1 user=501 exe=x seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=30 owner='redwindow' title='' 640x400
capture-probe: startCapture failed: timed out after 2 attempts
"""

SLOW_B = """capture-probe: pid=1 user=501 exe=x seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=39 owner='redwindow' title='' 640x400
capture-probe: capture started, running 60 s
capture-probe: frame 1 status=complete ios=58 seed=1 640x400 bpr=2560 rows=bb dirty=1 lock=0
capture-probe: SUMMARY frames=807 complete=807 idle=0 blank=0 started=0 stopped=0 other=0 seed_changes=404 no_surface=0 lock_failed=0 avg_fps=13.4 best_fps=18.2 last_dirty=2 stoppedWithError=0
"""

EVENTS = "redwindow: resized to 800x500 at 45s;redwindow: shown (ordered front) at 60s;redwindow: closed at 85s;\n"

def write_evidence(root, a, b):
    root.mkdir(parents=True, exist_ok=True)
    (root / "probe1.log").write_text(a)
    (root / "probe2.log").write_text(b)
    (root / "summary.txt").write_text("redwindow_events=" + EVENTS.strip() + "\n")

class P1CheckTest(unittest.TestCase):
    def test_both_phases_pass(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, PASS_A)
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PASS", reasons)

    def test_phase_a_timeout_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, TIMEOUT_A, PASS_A)
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("phase A" in r and "timed out" in r for r in reasons))

    def test_low_rate_is_pending_with_the_measured_number(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, SLOW_B)
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("13.4" in r or "13.3" in r for r in reasons))

    def test_missing_log_is_pending_not_a_traceback(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            ev.mkdir()
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("probe1.log" in r for r in reasons))
```

- [x] **Step 2: Run test to verify it fails** — `962718d`

Run: `python3 -I tests/tools/test_p1_check.py`
Expected: FAIL with `ModuleNotFoundError: No module named 'p1_check'`

- [x] **Step 3: Implement `tests/gpu/p1_check.py`** — `962718d`

`check_evidence` rules, each a PENDING reason named with its phase:
- `probe1.log`/`probe2.log` readable and non-empty (`phase A: probe1.log missing` otherwise).
- `TCC preflight=1` in both (`phase A: TCC preflight is not 1`).
- `selected id=... owner='redwindow'` in both.
- SUMMARY present in both; no SUMMARY → `phase A: <start_error or 'no SUMMARY'>`.
- rate `(frames - idle) / (frames / avg_fps) >= 55.0` → else `phase B: rate X.X below 55` (format one decimal).
- `no_surface <= idle`, `lock_failed == 0`, `stoppedWithError == 0`, `seed_changes > 0`.
- at least one verbose `dirty=` line with `dirty>=1`.
- `redwindow_events` in `summary.txt` contains all of `resized`, `shown`, `closed` (or `redwindow.log` has the four event words), else `phase B: window events missing`.
The CLI prints `PASS`/`PENDING` and one reason per line; `--json` prints `{"verdict": ..., "reasons": [...]}`.

- [x] **Step 4: Run test to verify it passes** — `962718d`

Run: `python3 -I tests/tools/test_p1_check.py`
Expected: `Ran 4 tests ... OK`

- [x] **Step 5: Commit** — `962718d`

```bash
git add tests/gpu/p1_check.py tests/tools/test_p1_check.py
git commit -m "tests: encode the P1 acceptance rules as a checker"
```

---

### Task 3: Host-quiet gate preflight

**Files:**
- Modify: `tests/gates/preflight.py`
- Test: `tests/tools/test_preflight.py`

**Interfaces:**
- Produces:
  - `host_problems(load1: float, modules: list[str], processes: list[tuple[int, str]], strict: bool) -> tuple[list[str], list[str]]`：`(errors, warnings)`。
  - `host_info() -> dict`：`{"load1": float, "modules": list[str], "processes": list[[pid, name]]}`，读 `/proc/loadavg`、`/proc/modules`、`/proc/*/comm`。
  - `preflight(..., host: dict | None = None)`：`host=None` 时调用 `host_info()`；测试注入字典。`preflight.env` 增加 `host_load1=<%.2f>`；`preflight.json` 增加 `host` 键。

- [x] **Step 1: Write the failing test** — `cf97ef7`

```python
def test_stray_gpud_and_loaded_module_refuse(self):
    self.write_artifact("macos")
    self.write_artifact("m2v-bridge")
    self.write_artifact("gpud")
    rc, stderr = self.run_preflight(
        gate="p1", boot_args="", golden="",
        host={"load1": 0.5, "modules": ["beringia_xnu"], "processes": [[123, "beringia-gpud"]]})
    self.assertEqual(rc, 2)
    self.assertIn("host: beringia_xnu is loaded", stderr)
    self.assertIn("host: beringia-gpud is running (pid 123)", stderr)
    self.assertFalse(self.run.exists())

def test_high_load_warns_and_records_load1(self):
    self.write_artifact("macos")
    self.write_artifact("m2v-bridge")
    self.write_artifact("gpud")
    rc, stderr = self.run_preflight(
        gate="p1", boot_args="", golden="",
        host={"load1": 7.5, "modules": [], "processes": []})
    self.assertEqual(rc, 0, stderr)
    self.assertIn("host: load1 7.5 above 4.0", stderr)
    self.assertIn("host_load1=7.50", (self.run / "preflight.env").read_text())
```

Also add a `strict` case: `BERINGIA_GATE_STRICT_HOST=1` + load 7.5 → rc 2; the test sets the env with `unittest.mock.patch.dict(os.environ, ...)` or `run_preflight(host=..., strict=True)`; keep `strict` read inside `preflight` from the environment, and the test patches it.

- [x] **Step 2: Run test to verify it fails** — `cf97ef7`

Run: `python3 -I tests/tools/test_preflight.py`
Expected: FAIL with `TypeError: preflight() got an unexpected keyword argument 'host'`

- [x] **Step 3: Implement the host check** — `cf97ef7`

`MAX_LOAD1 = 4.0`. Errors: module name startswith `beringia_host`/`beringia_xnu` → `host: <name> is loaded`; process name in `{"beringia-gpud", "beringia-viewer"}` → `host: <name> is running (pid <pid>)`. Warning: `host: load1 %.1f above %.1f; the fps measurement may be invalid`; when `strict` (`BERINGIA_GATE_STRICT_HOST=1`) it is appended to errors instead. Add the warnings printing after the errors-only check (so a warning alone does not fail). Record `host` in JSON and `host_load1` in env.

- [x] **Step 4: Run test to verify it passes** — `cf97ef7`

Run: `python3 -I tests/tools/test_preflight.py`
Expected: `Ran 6 tests ... OK`（原 3 个 + 新 3 个）

- [x] **Step 5: Commit** — `cf97ef7`

```bash
git add tests/gates/preflight.py tests/tools/test_preflight.py
git commit -m "gates: refuse a boot over another instance and record host load"
```

---

### Task 4: capture-probe start retry

**Files:**
- Create: `tools/macos/capture-start.h`, `tools/macos/capture-start.c`
- Create: `tests/tools/capture_start_test.c`, `tests/tools/test_capture_start.py`
- Modify: `tools/macos/capture-probe.m`, `tools/macos/build.sh`

**Interfaces:**
- Produces:
  ```c
  /* capture-start.h */
  typedef enum { CAPTURE_START_OK = 0, CAPTURE_START_TIMEOUT = 1, CAPTURE_START_ERROR = 2 } capture_start_result;
  typedef capture_start_result (*capture_start_attempt_fn)(void *ctx);
  typedef void (*capture_start_report_fn)(void *ctx, int attempt, capture_start_result result);
  capture_start_result capture_start_with_retries(capture_start_attempt_fn attempt,
                                                  capture_start_report_fn report,
                                                  void *ctx, int attempts);
  ```
- Probe options: `--start-timeout S`（默认 45，1..300，越界用默认）、`--start-attempts N`（默认 2，1..5，越界用默认）。最终失败行必须是 `capture-probe: startCapture failed: timed out after N attempts`（匹配 run-p1.sh 现有的终态 grep）。

- [x] **Step 1: Write the failing C test and its runner** — `98254ca`

`tests/tools/capture_start_test.c`：三个用例，失败时 `return 1` 并打印期望/实际。
1. attempts=3，序列 TIMEOUT、OK → 返回 OK，调用 2 次，report 序列 `1 timeout`、`2 ok`。
2. attempts=2，序列 TIMEOUT、TIMEOUT → 返回 TIMEOUT，调用 2 次。
3. attempts=3，序列 ERROR → 返回 ERROR，调用 1 次（ERROR 不重试）。
4. attempts=0 → 调用 1 次。

`tests/tools/test_capture_start.py` 编译并运行：

```python
subprocess.run(["cc", "-std=c99", "-Wall", "-Wextra", "-Werror",
                "-I", str(repo / "tools/macos"),
                str(repo / "tools/macos/capture-start.c"),
                str(repo / "tests/tools/capture_start_test.c"),
                "-o", str(tmp / "capture_start_test")], check=True)
p = subprocess.run([str(tmp / "capture_start_test")], text=True, capture_output=True)
self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
self.assertIn("ok 1 timeout", p.stdout)
```

- [x] **Step 2: Run test to verify it fails** — `98254ca`

Run: `python3 -I tests/tools/test_capture_start.py`
Expected: FAIL because `tools/macos/capture-start.c` does not exist (cc exits nonzero)

- [x] **Step 3: Implement the helper and wire the probe** — `98254ca`

`capture-start.c`：attempts < 1 时取 1；循环调用 attempt，每次调用 report；`result != CAPTURE_START_TIMEOUT` 即返回（OK 与 ERROR 都停），超时才进入下一轮；返回最后一次结果。

`capture-probe.m`：
- `Options` 增加 `int start_timeout; int start_attempts;`，默认 45/2。
- 定义 `@interface ProbeStart : NSObject`（ARC）：`strong` 持有 `SCContentFilter`、`SCStreamConfiguration`、`ProbeOutput`、`dispatch_queue_t`、`SCStream`；`int timeout`。
- 把现有的 stream 创建 + `addStreamOutput` + `startCapture` + 10 s 等待（约 314–342 行）移入 `static capture_start_result probe_start_once(void *vctx)`：每次尝试新建 `SCStream`；超时后 `stopCaptureWithCompletionHandler:` 并丢弃该 stream，返回 TIMEOUT；`start_error` 打印现有 `startCapture failed: ...` 行并返回 ERROR；成功把 stream 存入 `ProbeStart`，返回 OK。
- `report` 回调打印 `capture-probe: start attempt %d/%d: started|timed out|failed (%ds)`。
- main 用 `capture_start_with_retries(probe_start_once, probe_start_report, start, o.start_attempts)`；TIMEOUT 结束时打印 `capture-probe: startCapture failed: timed out after %d attempts` 并返回 5；成功打印 `capture-probe: capture started (attempt %d), running %d s`。

`tools/macos/build.sh`：默认名单跳过 `capture-start`（与 `sck-window` 同处判断）；`capture-probe` 的 `extra_src` 增加 `$here/capture-start.c`。

- [x] **Step 4: Verify the helper test and the cross-build pass** — `98254ca`

Run: `python3 -I tests/tools/test_capture_start.py && . scripts/lib/env.sh && bash tools/macos/build.sh capture-probe`
Expected: unittest OK；`built .../tools/macos/capture-probe`

- [x] **Step 5: Commit** — `98254ca`

```bash
git add tools/macos/capture-start.h tools/macos/capture-start.c tools/macos/capture-probe.m \
        tools/macos/build.sh tests/tools/capture_start_test.c tests/tools/test_capture_start.py
git commit -m "macos: retry a cold startCapture on the probe"
```

---

### Task 5: Controlled P1 GPU run and attribution

**Files:**
- Create: `docs/research/2026-12-06-p1-gpu-attribution.md`
- Modify: `docs/research/2026-12-05-route-c-v1-acceptance.md`（P1 程序：重试说明 + checker 命令；仅 checker 判 PASS 时改 gate 行）
- Modify: `docs/development/testing.md`（rates/checker 命令）

**Interfaces:**
- Consumes: Task 1 `rates()`/CLI、Task 2 `check_evidence`/CLI、Task 3 preflight、Task 4 probe 的新默认值。

- [x] **Step 1: Preconditions — quiet host and fresh artifacts** — `30af103`

Run:
```bash
cd /home/solar/wt/gpu-main && . scripts/lib/env.sh
pgrep -a -f 'beringia-gpud|beringia-viewer|route-c-e2e' || true
cat /proc/loadavg
scripts/build/artifacts.sh --gate p1-gpu
python3 -I tools/build/check_artifacts.py --gate p1-gpu
```
Expected: no stray process; load1 < 1.0 (wait until builds/tests settled); checker `OK 4 artifacts`.

- [x] **Step 2: Run the gate** — `30af103`

Run: `/home/solar/beringia-work/p1/run-p1.sh`
Expected: boot succeeds, live viewer stays up, phase A log contains `start attempt 1/2` (and `2/2` only if the first timed out), phase B runs after the tccd kickstart.

- [x] **Step 3: Parse and judge the evidence** — `30af103`

Run:
```bash
ev=$(ls -dt /home/solar/beringia-work/p1/evidence-* | head -1)
python3 -I tools/debug/rates.py "$ev"
python3 -I tests/gpu/p1_check.py --evidence "$ev"
```
Expected: rates prints probe A/B rates, seed_changes/s, guest presents, viewer fps, gpud `display_process_ms`; the checker prints `PASS` (exit 0) or `PENDING` with reasons (exit 2).

- [x] **Step 4: Write the attribution record** — `30af103`

`docs/research/2026-12-06-p1-gpu-attribution.md` must contain one table with: run id, commit, host load1, probe A/B attempt counts, probe rate, seed_changes/s, guest presents, viewer fps, gpud display_process ms, checker verdict. Then one paragraph: if PENDING, which rate is the lowest and what it rules in/out (capture vs guest present vs viewer vs host); if PASS, the acceptance row changes.

- [x] **Step 5: Update the acceptance row only on PASS** — `30af103`

If the checker exits 0: change the P1 row in `docs/research/2026-12-05-route-c-v1-acceptance.md` to `PASS` with the run id and commit, and add the retry note to the P1 procedure. If exit 2: leave PENDING; the attribution doc records the reasons. Either way update `docs/development/testing.md` with the two commands and run the docs checker.

- [x] **Step 6: Run the full local checks and commit** — `30af103`

```bash
python3 -I tests/tools/test_rates.py && python3 -I tests/tools/test_p1_check.py && \
python3 -I tests/tools/test_preflight.py && python3 -I tests/tools/test_capture_start.py && \
python3 -I tests/gpu/route-c-docs-check.py
git add docs/research/2026-12-06-p1-gpu-attribution.md docs/research/2026-12-05-route-c-v1-acceptance.md docs/development/testing.md
git commit -m "docs: record the controlled P1 GPU attribution"
```

Expected: all tests OK; docs checker PASS; commit created locally (no push).

---

## Self-Review

**1. Spec coverage:** P1 acceptance rules → Task 2 (rate, TCC, window, events, surfaces); cold start → Task 4; provenance/quiet host → Task 3; run record → Task 5; artifact freshness → constraints. The deferred hygiene follow-ups (dist prebuilts, kernel/loader/viewer artifacts, 14 minors) are explicitly out of scope: they do not change P1's measurement and get their own plan.

**2. Step scan:** Every code step names its file, signature and exact strings; tests are written before implementations; verification commands have expected output. No TBD lines.

**3. Type consistency:** `parse_probe` keys match the SUMMARY order used by `p1_check`; `host_problems` returns `(errors, warnings)` used by `preflight`; `capture_start_result` is the same enum in helper, test and probe.

**4. Review Focus:** each of the five lines has a test — cold-start (Task 4 case 2 + Task 2 timeout fixture), backpressure (Task 1 fixtures + Task 2 rate reason), stray process (Task 3), missing log (Task 2 missing-log), old evidence (Task 1 missing files).

**5. Proportion:** five tasks, each with one small file or one small edit; the plan is shorter than the code it changes plus its tests.
