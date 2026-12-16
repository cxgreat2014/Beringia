<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 144 Hz 读回成本与零拷贝实验计划
**状态：** done（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用可复核的测量把 guest 显示路径的每帧读回成本拆开（固定开销、哈希开销、每帧次数），并给出零拷贝/直写路线的可行性判定；每一步都以“跑一次、看数字、做决定”结束，不预先承诺 144。

**Architecture:** 当前每帧成本 = 每帧命令缓冲数（5–9）× 每次读回（daemon 侧 8.3–9.0 ms：staging 分配 + 提交/fence + 全表面 unpack）。三个杠杆分开测：(1) 固定开销（daemon 每调用新 staging）→ READBACK 预算；(2) 哈希开销 → `/var/tmp/xm2v-read-whole` A/B；(3) 每帧次数 → 每命令缓冲 flush 追踪与按帧聚合。零拷贝分三档：Z0 真零拷贝（GPU 对象共享，B4/VAIL，被 host 拒绝，能力位未知）、Z1 host→guest 直写 + PRESENT 应答作为 ACK（一次 host CPU 拷贝，可异步）、Z2 现状（guest 读回 + ring 传输）。计划以 E1–E3 的测量决定 Z1 是否值得做，以 E4 的能力探针决定 Z0 是否彻底关闭。

**Tech Stack:** Rust（metal2vulkan runtime / m2v bridge）、Objective-C++（XnuCpuMetal bundle）、C（gpud、kext）、Python（测量与 checker）、runq 真机 gate。

**Spec:** `docs/research/2026-12-06-p1-present-root-cause.md`（本次 run 3 的逐阶段测量；执行本计划前先完成该记录）、`docs/research/2026-12-05-t2-fused-display-run.md`、`docs/research/2026-12-05-t3-upload-register-run.md`、`docs/research/2026-12-04-high-refresh.md`（§“Rejected guest-page ACK shortcut”）、`gpu/remote/display.h`（PRESENT 的 pagelist 字段）、`drivers/hv/dxgkrnl/dxgvmbus.c`（`is_vail_supported` 被丢弃的位置）。

## Global Constraints

- 只做本地 commit，不 push、不 merge；分支 `work-144hz`。
- 每个 macOS boot 必须有 live viewer（`beringia-viewer --view-only`），只用 runq，不直连启动。
- 产物必须由 `scripts/build/artifacts.sh` 在当次 HEAD 构建，preflight `check_artifacts.py --gate NAME` 通过后才 boot；实验 run 用 `--image-patch` 的 variant bundle，标准产物保持不变，变体 sha 记录在证据里。
- `XCM PERF` 只能来自编译期 `BERINGIA_XCM_PERF_DEFAULT=1` 的 bundle（WindowServer 的 env 不会到达进程，已由 2026-12-06 的 run 验证）。
- 不把 Apple 二进制或伪代码放进仓库；不读取/打印 DSMOS key。
- 不修改 `.wslconfig`、Windows 代理/防火墙/共享；WSL 内核重建需要用户明确同意。
- 测量 run 前 host load1 < 1.0，无 `beringia_*` 模块，无残留 gpud/viewer。
- 每个实验的证据目录：`$BERINGIA_WORK/p1/evidence-<run>`；结论写进 `docs/research/`。

## Review Focus

1. **观察者效应**：E1 新增的计时不许改变被计时路径；计时只包住 `xm2v_texture_get_bytes` 调用本身，budget 记录失败时不得丢弃调用结果。
2. **开关残留**：E2 的 `/var/tmp/xm2v-read-whole` 若在上一次 run 留下，下一次 run 的“关闭”组会被污染；证据必须记录开关状态与触摸时间。
3. **日志量**：E3 的 flush 追踪默认关闭；打开时每帧 5–9 行、60–90 分钟 run 约数万行，不能冲垮串口日志或拖慢 guest；checker 必须拒绝无限增长的 trace。
4. **内核探针的可逆性**：E4 只允许不改 `.wslconfig` 的 kprobe/动态调试路径；任何内核重建/安装都停下来等用户批准，且记录回滚方式。
5. **直写的正确性**：E5 的 guest 页面直写必须在 GPU 完成之后、且 guest 在 PRESENT 应答前不复用 surface；延迟注入下必须 drop 而不是显示旧帧或噪声（上一次直写失败的判据：447 SHOWN / 1078 UNKNOWN、562 display gaps、满幅彩色噪线）。

---

## 零拷贝实验分析（写进计划上下文，不单独成任务）

| 档 | 含义 | 已验证的事实 | 当前判定 |
|---|---|---|---|
| **Z0 真零拷贝** | guest 渲染的 GPU 纹理直接给 host 显示端（B4 / VAIL `ShareWithHost`） | host 对 heap 和 fence 都回 `0xc0000001`；guest 收到 `is_vail_supported` 能力位但 dxgkrnl 丢弃（`dxgvmbus.c:1289-1326`） | **未知**：2026-12-09 复测，`ShareWithHost` 仍回 `0xc0000001`，能力位没能抓到（[研究记录](../../research/2026-12-06-vail-recheck.md)） |
| **Z1 host→guest 直写 + PRESENT ACK** | daemon 把帧写进 guest IOSurface 页表（PRESENT 已带 `pagelist_pa/pages`），PRESENT 应答即“页已写好”的 ACK；guest 双 surface 交替 | 页表映射与 `BERINGIA_GPU_GUEST_MAP_BASE` 已有原型；上次直写失败是因为没有完成 ACK（`high-refresh.md:906-924`） | **可行，需 B7 guest 事务门配套**；E5 先做协议与 gate，不先写产品代码 |
| **Z2 现状** | guest `syncToIOSurface` 读回 + ring 回传 | 每帧 5–9 次、每次 daemon 8.3–9.0 ms；单次已超 6.944 ms 预算 | 这一行的数字已过时：2026-12-09 找到并修掉了三个原因，见 [研究记录](../../research/2026-12-09-display-frame-rate.md) |

关键算术：144 Hz = 6.944 ms/帧；一次同步读回 ≥8 ms。**即使每帧只剩 1 次读回也不够**；144 只能来自“重叠”（Z1/Z2 + 异步）或“消除 guest 侧读回”（Z1）。Z0 若可用则是唯一真正无拷贝的路线，但它被 host 的能力位卡住，先花最小成本探明。

## 文件结构

- `gpu/remote/gputrace.c` — daemon 侧 `xm2v_texture_get_bytes` 包装，新增 `readback` budget。
- `tools/debug/rates.py` + `tests/tools/test_rates.py` — 解析 `BUDGET readback`。
- `tools/debug/readback_ab.py` + `tests/tools/test_readback_ab.py` — 两组证据的 A/B 汇总。
- `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm` — `_flushIOSurfacesOnce` 的可选 flush trace（env 开）。
- `tools/debug/flush_trace.py` + `tests/tools/test_flush_trace.py` — 按帧聚合 flush。
- `tools/debug/vail_probe.py` + `tests/tools/test_vail_probe.py` + `docs/research/2026-12-06-b4-capability-probe.md` — B4 能力探针。
- `tests/gpu/display_write_check.py` + `tests/tools/test_display_write_check.py` + `docs/research/2026-12-06-zero-copy-protocol.md` — Z1 协议与 gate。

---

### Task 1: daemon 读回预算（plain get_bytes）

**Files:**
- Modify: `gpu/remote/gputrace.c`（`gpud_texture_get_bytes`，约 563 行）
- Modify: `tools/debug/rates.py`（`parse_gpud`）
- Test: `tests/tools/test_rates.py`

**Interfaces:**
- Consumes: `budget_record(&budget, ns, &lock)` 与 `budget_report(&budget, "name", ...)`（`gpu/remote/gputrace.c` 内已有模式）。
- Produces: gpud 日志新增一行 `BUDGET readback n=<n> mean=<ms> ...`；`parse_gpud(text)["readback_ms"]` 返回最后一次的 mean（float 或 None）。

- [x] **Step 1: 写失败测试** — `712fc86`

```python
GPUD_READBACK = ("[1] BUDGET display_process n=7 mean=0.935 ms p50<=0.750 ms\n"
                 "[1] BUDGET readback n=120 mean=8.734 ms p50<=6.944 ms p95<=33.333 ms max=42.1 ms bins=0,0,0,0,0,0,1,2,3,4,5,6,7,8,9,10\n")

def test_gpud_parses_readback_budget(self):
    g = parse_gpud(GPUD_READBACK)
    self.assertAlmostEqual(g["readback_ms"], 8.734)
```

- [x] **Step 2: 跑测试确认失败** — `712fc86`

Run: `python3 -I tests/tools/test_rates.py`
Expected: FAIL `KeyError: 'readback_ms'`

- [x] **Step 3: 实现** — `712fc86`

在 `gputrace.c` 的 `gpud_texture_get_bytes` 里：进入前 `uint64_t t0 = now_ns();`，调用后 `budget_record(&readback_budget, now_ns() - t0, &readback_lock);`，并在现有的周期上报处加 `budget_report(&readback_budget, "readback", ...)`。在 `parse_gpud` 里用正则 `BUDGET readback n=\d+ mean=([\d.]+) ms` 取最后一次。

- [x] **Step 4: 跑测试确认通过** — `712fc86`

Run: `python3 -I tests/tools/test_rates.py`
Expected: `OK`

- [x] **Step 5: 提交** — `712fc86`

```bash
git add gpu/remote/gputrace.c tools/debug/rates.py tests/tools/test_rates.py
git commit -m "feat(gpud): budget the plain texture readback path"
```

---

### Task 2: read-whole A/B 汇总工具

**Files:**
- Create: `tools/debug/readback_ab.py`
- Test: `tests/tools/test_readback_ab.py`

**Interfaces:**
- Consumes: 两组证据目录（`--off DIR --on DIR`），各含 `probe1.log`/`probe2.log`、`xcm-perf.log`、`gpud.log`、`summary.txt`。
- Produces: `compare(off_dir, on_dir) -> dict`，键为 `off_rate`、`on_rate`、`off_get_bytes_ms`、`on_get_bytes_ms`、`off_readback_ms`、`on_readback_ms`；CLI 打印一行对比。派生规则：probe 速率取 `phaseB` 的 SUMMARY；get_bytes 取 `xcm-perf.log` 中 WindowServer 的 `BUDGET`/`XCM PERF` 行均值（若为 XCM 行则按 n 加权）。

- [x] **Step 1: 写失败测试**（合成两份最小证据，off 的 get_bytes 10.0 ms、on 的 8.0 ms、速率 9.0 与 10.5） — `a76b038`

```python
def test_compare_reports_both_sides(self):
    with tempfile.TemporaryDirectory() as d:
        off = make_evidence(pathlib.Path(d) / "off", rate=9.0, get_bytes=10.0)
        on = make_evidence(pathlib.Path(d) / "on", rate=10.5, get_bytes=8.0)
        r = compare(off, on)
        self.assertAlmostEqual(r["off_rate"], 9.0)
        self.assertAlmostEqual(r["on_rate"], 10.5)
        self.assertAlmostEqual(r["off_get_bytes_ms"], 10.0)
        self.assertAlmostEqual(r["on_get_bytes_ms"], 8.0)
```

- [x] **Step 2: 跑测试确认失败** — `a76b038`

Run: `python3 -I tests/tools/test_readback_ab.py`
Expected: FAIL `ModuleNotFoundError: No module named 'readback_ab'`

- [x] **Step 3: 实现**（复用 `tools/debug/rates.py` 的 `parse_probe`/`parse_gpud`；XCM 行解析用 `XCM PERF get_bytes n=(\d+) mean=([\d.]+)`） — `a76b038`

- [x] **Step 4: 跑测试确认通过** — `a76b038`

Run: `python3 -I tests/tools/test_readback_ab.py`
Expected: `OK`

- [x] **Step 5: 提交** — `a76b038`

```bash
git add tools/debug/readback_ab.py tests/tools/test_readback_ab.py
git commit -m "feat(tools): compare read-whole A/B evidence"
```

---

### Task 3: 每命令缓冲 flush 追踪与按帧聚合

**Files:**
- Modify: `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm`（`_flushIOSurfacesOnce`，约 2439 行）
- Create: `tools/debug/flush_trace.py`
- Test: `tests/tools/test_flush_trace.py`

**Interfaces:**
- Consumes: 环境变量 `XNU_CPU_METAL_FLUSH_TRACE=1`（未设时零开销：一个 `getenv` 结果缓存）。
- Produces: 每行 `XCM FLUSH cb=<hex> sid=0x<sid> bytes=<n>`；`flush_trace.summary(path) -> {"flushes": int, "bytes": int, "by_sid": {sid: count}, "per_cb": {cb: count}}`。

- [x] **Step 1: 写失败测试**（合成 3 行：同一 sid 两个 cb、另一个 sid 一个 cb） — `067ad79`

```python
def test_summary_groups_by_sid_and_cb(self):
    with tempfile.TemporaryDirectory() as d:
        p = pathlib.Path(d) / "c.log"
        p.write_text("XCM FLUSH cb=0x1 sid=0x2a bytes=4096000\n"
                     "XCM FLUSH cb=0x2 sid=0x2a bytes=4096000\n"
                     "XCM FLUSH cb=0x3 sid=0x2b bytes=4096000\n")
        s = summary(p)
        self.assertEqual(s["flushes"], 3)
        self.assertEqual(s["by_sid"][0x2a], 2)
        self.assertEqual(s["per_cb"][0x2], 1)
```

- [x] **Step 2: 跑测试确认失败** — `067ad79`

Run: `python3 -I tests/tools/test_flush_trace.py`
Expected: FAIL `ModuleNotFoundError`

- [x] **Step 3: 实现**（流式读取，`XCM_FLUSH_RE`；在插件里仅在 trace 开启时 `fprintf(stderr, ...)`，带 `fflush` 每行） — `067ad79`

- [x] **Step 4: 跑测试确认通过** — `067ad79`

Run: `python3 -I tests/tools/test_flush_trace.py`
Expected: `OK`

- [x] **Step 5: 提交** — `067ad79`

```bash
git add gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm tools/debug/flush_trace.py tests/tools/test_flush_trace.py
git commit -m "feat(plugin): optional per-command-buffer IOSurface flush trace"
```

---

### Task 4: B4 能力探针（is_vail_supported）

**Files:**
- Create: `tools/debug/vail_probe.py`
- Create: `docs/research/2026-12-06-b4-capability-probe.md`
- Test: `tests/tools/test_vail_probe.py`

**Interfaces:**
- Consumes: 保存下来的 dmesg/console 文本（`--log FILE`）。
- Produces: `extract(text) -> int | None`，识别 `vail_supported=([01])`；CLI 打印 `VAIL_SUPPORTED=0|1|unknown`。

- [x] **Step 1: 写失败测试** — `3e2f5f4`

```python
def test_extract(self):
    self.assertEqual(extract("dxgkrnl: vail_supported=0 va_backed=1\n"), 0)
    self.assertEqual(extract("whatever\n"), None)
```

- [x] **Step 2: 跑测试确认失败** — `3e2f5f4`

Run: `python3 -I tests/tools/test_vail_probe.py`
Expected: FAIL `ModuleNotFoundError`

- [x] **Step 3: 实现**（一行正则） — `3e2f5f4`

- [x] **Step 4: 跑测试确认通过** — `3e2f5f4`

Run: `python3 -I tests/tools/test_vail_probe.py`
Expected: `OK`

- [ ] **Step 5: 探针实验（不重建内核优先）** — 未勾：由 [2026-12-06-vail-recheck.md](2026-12-06-vail-recheck.md) 接手

1. 先查可用的动态路径：`python3 -c` 读 `/proc/config.gz`（或 `/boot/config-$(uname -r)`）确认 `CONFIG_BPF`/`CONFIG_DEBUG_INFO_BTF`；`command -v bpftrace`。
2. 若可用：kprobe `dxgvmb_send_get_internal_adapter_info` 的返回路径，读 `result` 内存；把输出存进 `docs/research/2026-12-06-b4-capability-probe.md`。
3. 若不可用：**停止**，在文档记录“需要一次 WSL 内核重建（改 `drivers/hv/dxgkrnl/dxgvmbus.c` 打印 `result.is_vail_supported`），但需修改 `.wslconfig` 的 `kernel=`，按约定等用户批准”，不要自行改 `.wslconfig`。

- [x] **Step 6: 提交** — `3e2f5f4`

```bash
git add tools/debug/vail_probe.py tests/tools/test_vail_probe.py docs/research/2026-12-06-b4-capability-probe.md
git commit -m "docs: B4 VAIL capability probe protocol and extractor"
```

---

### Task 5: Z1 直写 + PRESENT ACK 的协议与 gate（设计先行）

**Files:**
- Create: `docs/research/2026-12-06-zero-copy-protocol.md`
- Create: `tests/gpu/display_write_check.py`
- Test: `tests/tools/test_display_write_check.py`

**Interfaces:**
- Consumes: 一个 run 的证据目录（`probes`、`gpud.log`、`viewer.log`、`fbshot`/`link-fps` 输出、`console.log`）。
- Produces: `check(evidence_dir) -> (verdict, reasons)`；规则：`unknown==0`、`dropped==0`、`seq_gaps==0`、`pending_shown>0`（证明 ACK 路径被走到）、viewer fps ≥ 基线、无 `noise`/`stale` 标记。CLI 退出 0/2。

- [x] **Step 1: 写失败测试**（用合成证据：一条全 0 的 ring 行 + 一行 `pending_shown=5` → PASS；把 `unknown` 改成 1 → PENDING） — `9e993bd`

- [x] **Step 2: 跑测试确认失败** — `9e993bd`

Run: `python3 -I tests/tools/test_display_write_check.py`
Expected: FAIL `ModuleNotFoundError`

- [x] **Step 3: 实现检查器** — `9e993bd`

- [x] **Step 4: 跑测试确认通过** — `9e993bd`

Run: `python3 -I tests/tools/test_display_write_check.py`
Expected: `OK`

- [x] **Step 5: 写协议文档**（必须包含） — `9e993bd`

1. 触发条件：E1–E3 显示固定开销或哈希开销 ≥2 ms，且每帧 flush 可合并。
2. 数据流：guest 渲染 → kext PRESENT（带 `pagelist_pa/pages`，`display.h`）→ daemon 异步 `get_bytes` + 写 guest 页 → PRESENTED（ACK）→ guest 双 surface 交替，未 ACK 的 surface 不复用。
3. 失败注入：延后 daemon 写 50/500 ms，guest 必须 drop 而不是显示旧帧；checker 规则见上。
4. 明确不做：不把 `BERINGIA_DISPLAY_GUEST` 的旧“读 guest 页”路径重新打开（正确性已失败，`high-refresh.md:906-924`）。
5. 判定：checker PASS 且 fps ≥ 当前基线 ×1.5，才进入产品路径；否则记录并回到 E1–E3。

- [x] **Step 6: 提交** — `9e993bd`

```bash
git add docs/research/2026-12-06-zero-copy-protocol.md tests/gpu/display_write_check.py tests/tools/test_display_write_check.py
git commit -m "docs: zero-copy direct-write protocol and acceptance gate"
```

## 自评

- **Spec 覆盖**：E1 覆盖 daemon 固定开销、E2 覆盖哈希开销、E3 覆盖每帧次数、E4 覆盖 Z0 能力、E5 覆盖 Z1 正确性 gate；没有任务承诺 144，只产出数据和判定。
- **步骤扫描**：每个代码步骤给出签名/正则/断言与运行命令；E4 的内核重建被明确标为“等批准”，不假装可执行。
- **类型一致**：`parse_gpud()["readback_ms"]`、`compare()` 的键、`summary()` 的键、`extract()` 的返回在所有任务与测试中一致。
- **Review Focus**：观察者效应（T1 计时范围）、开关残留（E2 证据字段）、日志量（E3 默认关闭）、内核可逆性（E4 stop 条件）、直写正确性（E5 checker 规则）均有对应步骤。
- **比例**：计划只定义接口、判据与 gate，不抄实现；Z1 的产品代码刻意不在本计划内。
