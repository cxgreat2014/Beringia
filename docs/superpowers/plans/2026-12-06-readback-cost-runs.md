<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 144Hz 读回路径：测量、低成本杠杆与 Z1/B7 异步管线（下一步完整计划）
**状态：** superseded，由 [2026-12-09-display-frame-rate.md](2026-12-09-display-frame-rate.md) 接手（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用三次受控测量（基线、read-whole A/B、flush trace）确定读回的哈希与次数成本，然后按证据依次落地四个可试方向——fused/upload 默认、持久 staging 读回、daemon 读回异步化、B7 guest 事务门——并在数据支持时实现 Z1（host 写 guest 页 + PRESENT ACK），每一步都有明确的 go/no-go。

**Architecture:** 阶段 A（测量）出数字；阶段 B（低成本杠杆）分别用一个 A/B run 和一个 host bench 验证；阶段 C（结构）先做 daemon 读回异步化（所有重叠的前提），再做 B7 guest 事务门（kext/plugin 双 surface + 未 ACK 不复用），最后在 E1–E3 数据显示跨界成本值得消除时做 Z1 直写。**不试**：B4 flags（host `is_vail_supported=0`，已关闭）、只做 guest 侧异步（daemon 单线程内联读回会吃掉收益）、把 page-hash 当主杠杆（只省回传流量）、8 vCPU（历史实测更慢）。

**Tech Stack:** Objective-C++（XnuCpuMetal bundle）、C（gpud/kext）、Rust（metal2vulkan runtime 的补丁）、Python（工具/checker）、bash（run-p1.sh，仓库外）、runq 真机。

**Spec:** `docs/superpowers/plans/2026-12-06-readback-cost-runs.md` 的前身内容、`docs/research/2026-12-06-p1-present-root-cause.md`（每帧 85–135 ms）、`docs/research/2026-12-06-b4-capability-probe.md`（B4 关闭 + host 审计）、`docs/research/2026-12-06-zero-copy-protocol.md`（Z1 协议/gate）、`docs/research/2026-12-05-t2-fused-display-run.md` / `t3-upload-register-run.md`（fused/upload 的实测增益）、`gpu/remote/display.h`（PRESENT 的 pagelist 与应答语义）、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm` / `xnulinux/gpu/xnu-m2v-remote/{client,server}.c` / `metal2vulkan` 的 `texture.rs`（已读的调用链）。

## Global Constraints

- 只做本地 commit，不 push、不 merge；分支 `work-144hz`。
- 每个 macOS boot 必须有 live viewer（`beringia-viewer --view-only`），只用 runq。
- 标准产物由 `scripts/build/artifacts.sh --gate p1-gpu` 在当次 HEAD 构建并通过 `check_artifacts.py`；所有变体 bundle 放独立目录（`remote-client-perf`、`remote-client-flush`、`remote-client-fused`），不改标准产物。
- `XCM PERF`/`XCM FLUSH` 只能来自编译期定义的 bundle；WindowServer 的运行期 env 不到进程（2026-12-06 已验证）。
- 外部源码（metal2vulkan、xnulinux）只通过 `gpu/cpu-metal/patches/metal2vulkan/` 与 `gpu/dxg/patches/xnulinux/` 的补丁修改；新补丁接在现有编号之后（metal2vulkan 从 `0005` 起，xnulinux 从 `0005` 起）。
- 测量 run 前 host load1 < 1.0，无 `beringia_*` 模块，无残留 gpud/viewer；每次 run 的证据记录 `read_whole=`、`bundle_dir=`、guest bundle sha、`artifacts=`、phase A/B。
- 不修改 `.wslconfig`、Windows 图形/代理设置；不改 DSMOS/仓库边界规则。

## Review Focus

1. **观察者效应**：flush/fused 变体只用于各自的 run；基线、A/B、flush 三次 run 的 bundle sha 必须在证据里区分，不能混用。
2. **补丁漂移**：metal2vulkan/xnulinux 补丁必须能 `patch --dry-run -R` 判定“已应用”，并在 `fetch-sources.sh` 重跑后仍可重放；新补丁不得手改构建树。
3. **daemon 异步的顺序**：get_bytes 移出主循环后，同一 ring 的其它调用必须先被服务；应答仍按 `h.req` 匹配，不得打乱同一请求的答案内容。
4. **guest 事务门的正确性**：未收到 PRESENT 应答（或 deadline）前，kext 不得让 WindowServer 复用/扫描该 IOSurface；延迟注入下必须 drop，不能显示旧帧或噪声。
5. **Z1 的条件性**：Z1 只在 E1–E3 显示跨界成本值得消除时启动；否则记录数据并停在 B7；不得为了做 Z1 而跳过 gate。

---

## 阶段 A：测量（E1–E3）

### Task 1: flush trace 改为编译期 + os_log

**Files:**
- Modify: `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm`（`xcmFlushTraceOn`、`_flushIOSurfacesOnce`）
- Modify: `gpu/cpu-metal/scripts/build-bundle.sh`（新 define）
- Modify: `tools/debug/flush_trace.py`（解析 `log show` 行）
- Test: `tests/tools/test_flush_trace.py`

**Interfaces:**
- Consumes: `os_log_error`（已用于 `XCM PERF`）、`getenv` 回退。
- Produces: `XCM_FLUSH_TRACE_DEFAULT` 定义时 `xcmFlushTraceOn()` 恒真；行格式 `XCM FLUSH cb=0x<hex> sid=0x<hex> bytes=<n>`（全 `%{public}`）；`summary()` 键不变。

- [x] **Step 1: 写失败测试** — `47ae306`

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
Expected: FAIL（正则改为 `cb=(?:0x)?([0-9a-fA-F]+)` 并确认 RED 原因）

- [x] **Step 3: 实现** — `47ae306`

`xcmFlushTraceOn` 增加 `#if defined(XCM_FLUSH_TRACE_DEFAULT) static bool on = true; #else getenv(...) #endif`；`_flushIOSurfacesOnce` 的 `fprintf` 换成
`os_log_error(OS_LOG_DEFAULT, "XCM FLUSH cb=0x%{public}llx sid=0x%{public}x bytes=%{public}zu", (unsigned long long)(uintptr_t)(__bridge void *)self, [tex iosurfaceID], [tex iosurfaceAllocSize]);`
`build-bundle.sh`：`[ -z "${BERINGIA_XCM_FLUSH_TRACE_DEFAULT:-}" ] || perf_flags+=(-DXCM_FLUSH_TRACE_DEFAULT=1)`。

- [x] **Step 4: 跑测试并编译** — `47ae306`

Run: `python3 -I tests/tools/test_flush_trace.py && . scripts/lib/env.sh && BERINGIA_XCM_PERF_DEFAULT=1 BERINGIA_XCM_FLUSH_TRACE_DEFAULT=1 gpu/cpu-metal/scripts/build-bundle.sh`
Expected: OK；`==> built ...`

- [x] **Step 5: 提交** — `47ae306`

```bash
git add gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm gpu/cpu-metal/scripts/build-bundle.sh tools/debug/flush_trace.py tests/tools/test_flush_trace.py
git commit -m "feat(plugin): compile-time flush trace through os_log"
```

### Task 2: run-p1.sh 开关与证据字段

**Files:**
- Modify: `/home/solar/beringia-work/p1/run-p1.sh`（仓库外）
- Modify: `tools/debug/readback_ab.py`
- Test: `tests/tools/test_readback_ab.py`

**Interfaces:**
- Produces: `summary.txt` 新增 `read_whole=0|1`、`bundle_dir=`；`compare()` 返回 `off_read_whole`/`on_read_whole`。

- [x] **Step 1: 写失败测试**（沿用现有 `make_evidence`，写 `summary.txt` 两行） — `fbe52df`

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

- [x] **Step 2: 跑测试确认失败** — `fbe52df`

Run: `python3 -I tests/tools/test_readback_ab.py`
Expected: FAIL `KeyError: 'off_read_whole'`

- [ ] **Step 3: 实现工具与脚本**

`readback_ab.py`：`re.search(r"^read_whole=([01])", text, re.M)`；CLI 打印两侧；相同则 `warning: both sides have the same read_whole state`。
`run-p1.sh`：`read_whole=${P1_READ_WHOLE:-0}`、`bundle_dir=${P1_BUNDLE_DIR:-$BERINGIA_WORK/gpu/dzn/remote-client-perf}`；patch 末尾 `[ "$read_whole" = 1 ] && touch "$m/private/var/tmp/xm2v-read-whole" || rm -f "$m/private/var/tmp/xm2v-read-whole"`；summary 加 `read_whole=`/`bundle_dir=`；`P1_FLUSH_TRACE=1` 时追加
`ssh_run 'echo beringia | sudo -S log show --last 30m --predicate "eventMessage CONTAINS \"XCM FLUSH\"" 2>/dev/null | tail -n 5000' > "$ev/xcm-flush.log"`。

- [ ] **Step 4: 跑测试并检查语法**

Run: `python3 -I tests/tools/test_readback_ab.py && bash -n /home/solar/beringia-work/p1/run-p1.sh`
Expected: OK；无输出

- [x] **Step 5: 提交** — `fbe52df`

```bash
git add tools/debug/readback_ab.py tests/tools/test_readback_ab.py
git commit -m "feat(tools): read the read-whole switch state in the A/B comparison"
```

### Task 3: 在 HEAD 构建标准产物与三个变体

**Files:** 无仓库文件；产物在 `$BERINGIA_WORK/gpu/dzn/{remote-client,remote-client-perf,remote-client-flush,remote-client-fused}`。

- [ ] **Step 1: 标准产物**

Run: `. scripts/lib/env.sh && scripts/build/artifacts.sh --gate p1-gpu && python3 -I tools/build/check_artifacts.py --gate p1-gpu`
Expected: `OK 4 artifacts`

- [ ] **Step 2: perf 变体**

Run: `BERINGIA_XCM_PERF_DEFAULT=1 gpu/cpu-metal/scripts/build-bundle.sh && BERINGIA_REMOTE_CLIENT_OUT=$BERINGIA_WORK/gpu/dzn/remote-client-perf gpu/dxg/scripts/build-remote-client.sh`

- [ ] **Step 3: perf+flush 变体**

Run: `BERINGIA_XCM_PERF_DEFAULT=1 BERINGIA_XCM_FLUSH_TRACE_DEFAULT=1 gpu/cpu-metal/scripts/build-bundle.sh && BERINGIA_REMOTE_CLIENT_OUT=$BERINGIA_WORK/gpu/dzn/remote-client-flush gpu/dxg/scripts/build-remote-client.sh`

- [ ] **Step 4: perf+fused 变体**

Run: `BERINGIA_XCM_PERF_DEFAULT=1 BERINGIA_DISPLAY_FUSED_DEFAULT=1 gpu/cpu-metal/scripts/build-bundle.sh && BERINGIA_REMOTE_CLIENT_OUT=$BERINGIA_WORK/gpu/dzn/remote-client-fused gpu/dxg/scripts/build-remote-client.sh`

- [ ] **Step 5: 记录 sha 并恢复标准 dist**

Run: `sha256sum $BERINGIA_WORK/gpu/dzn/remote-client-{perf,flush,fused}/XnuCpuMetal.bundle/Contents/MacOS/XnuCpuMetal`；然后 `scripts/build/artifacts.sh --gate p1-gpu && python3 -I tools/build/check_artifacts.py --gate p1-gpu`
Expected: 三个 sha 记录进 Task 13 的记录；`OK 4 artifacts`

### Task 4: 基线 run（E1）

- [ ] **Step 1: 安静 host**：`cat /proc/loadavg; lsmod | grep -c beringia; pgrep -af beringia-gpud` → load1<1.0、0、无输出
- [ ] **Step 2: 跑基线**（root，后台）：`cd /home/solar/beringia-work/p1 && P1_READ_WHOLE=0 P1_BUNDLE_DIR=.../remote-client-perf exec bash ./run-p1.sh`
  Expected: `P1 job done`；summary 含 `read_whole=0`、`bundle_dir=`、`tccd_restarted=1`
- [ ] **Step 3: 解析**：`python3 -I tools/debug/rates.py DIR`；`grep -m5 "BUDGET readback" DIR/gpud.log`
  Expected: probe A/B 速率；readback 行存在；记录 readback 均值

### Task 5: read-whole A/B run（E2）

- [ ] **Step 1: 跑 on 侧**：`P1_READ_WHOLE=1 P1_BUNDLE_DIR=.../remote-client-perf exec bash ./run-p1.sh` → summary 含 `read_whole=1`
- [ ] **Step 2: 比较**：`python3 -I tools/debug/readback_ab.py --off DIR_BASE --on DIR_ON`
  Expected: 两侧 rate/get_bytes/readback；无 same-state 警告
- [ ] **Step 3: 判定**：get_bytes 或 readback 均值降 ≥2 ms → 显示路径切整张读；否则保留 changed-page。写入 Task 13。

### Task 6: flush trace run（E3）

- [ ] **Step 1: 跑 flush 变体**：`P1_READ_WHOLE=0 P1_BUNDLE_DIR=.../remote-client-flush P1_FLUSH_TRACE=1 exec bash ./run-p1.sh`
  Expected: `xcm-flush.log` 行数 >1000
- [ ] **Step 2: 汇总**：`python3 -I tools/debug/flush_trace.py DIR/xcm-flush.log`
  Expected: `flushes>0`；`by_sid` 中显示 surface 占绝大多数；`per_cb` 显示多个命令缓冲读同一 sid
- [ ] **Step 3: 每帧次数**：用相位窗口统计 flushes 与 present_trace 的 presents，算 flushes/present；写入 Task 13。

---

## 阶段 B：低成本杠杆（各自独立 A/B）

### Task 7: fused/upload 默认候选 A/B

**Files:** 无仓库文件；证据目录。

**Interfaces:**
- Consumes: Task 3 的 `remote-client-fused`（T2/T3 的 `XCM_DISPLAY_FUSED_DEFAULT` 同时启用 fused readback 与 upload+register）。
- Produces: 决定 fused/upload 是否作为后续基线（不直接改标准产物）。

- [ ] **Step 1: 跑 fused 变体**：`P1_READ_WHOLE=0 P1_BUNDLE_DIR=.../remote-client-fused exec bash ./run-p1.sh`
  Expected: summary 的 `bundle_dir` 指向 fused；XCM 含 `display_fused`/`display_upload` 行
- [ ] **Step 2: 与基线比较**：`rates.py` 两侧 + XCM 的 `get_bytes`/`display_fused` 的 n 与均值，算 readbacks/present
  Expected: readbacks/present 低于基线（T2 3.79、T3 2.24 的参考），fps ≥ 基线
- [ ] **Step 3: 判定**：若 readbacks/present ≤3.79 且 fps ≥ 基线 → 记录“后续实验基线改用 fused 变体”；否则保持标准路径。写入 Task 13。

### Task 8: 持久 staging 读回（metal2vulkan 补丁 0005）

**Files:**
- Create: `gpu/cpu-metal/patches/metal2vulkan/0005-cache-readback-staging.patch`
- Test: metal2vulkan 自带测试 + host bench

**Interfaces:**
- Consumes: `fetch-sources.sh` 的补丁链（新补丁接在 0004 后）；`texture.rs` 的 `read_region`/`Staging`（`:5515-5575, :7943-8010`）。
- Produces: 读回复用已完成提交的 staging buffer（按 size 键、上限 4 个）；`Staging::Drop` 归还缓存而不是释放。

- [ ] **Step 1: 写补丁**（行为契约：buffer 只有在使用它的 submission fence 已 signal 后才能复用；缓存为空时仍新建；设备销毁时释放全部）
- [ ] **Step 2: 应用并跑 crate 测试**

Run: `. scripts/lib/env.sh && gpu/cpu-metal/scripts/fetch-sources.sh && (cd $BERINGIA_WORK/gpu/src/metal2vulkan && cargo test -p metal2vulkan-runtime 2>&1 | tail -5)`
Expected: 补丁已应用；测试 PASS

- [ ] **Step 3: host bench A/B**

Run: `gpu/remote/scripts/build.sh && $BERINGIA_WORK/gpu/remote/test/bench`（BENCH_WIDTH=1280 BENCH_HEIGHT=800，100 rounds；前后各一次，记录 readback median/p95）
Expected: 补丁后 readback 均值下降；无 FAILED

- [ ] **Step 4: 提交**

```bash
git add gpu/cpu-metal/patches/metal2vulkan/0005-cache-readback-staging.patch
git commit -m "perf(metal2vulkan): reuse completed readback staging buffers"
```

---

## 阶段 C：结构（异步重叠与 Z1）

### Task 9: daemon 读回异步化（xnulinux 补丁 0005）

**Files:**
- Create: `gpu/dxg/patches/xnulinux/0005-xnu-m2v-remote-offload-getbytes.patch`
- Test: `gpu/remote/test/` 新测试（TCP 模式，pipelined 请求）

**Interfaces:**
- Consumes: `server.c` 的 `serve()` 单线程循环、`start_wait`/`wait_thread` 模式（`:135-145, :355`）、`OP_GET_BYTES_CHANGED`/`OP_xm2v_texture_get_bytes`（`:245-263`）。
- Produces: 两个 get_bytes 处理器在独立线程执行并按 `h.req` 应答；主循环在读回期间继续服务其它 op。

- [x] **Step 1: 写测试**：`gpu/remote/test/readback_offload.c`——同一连接先发 get_bytes（大 surface），立刻发一个轻量 op（如 `texture_gpu_resource_id`），断言轻量 op 的答案先于 get_bytes 的答案到达；无补丁时测试 FAIL — `a71a5ed`
- [x] **Step 2: 跑测试确认失败** — `a71a5ed`

Run: `gpu/remote/scripts/build.sh && $BERINGIA_WORK/gpu/remote/test/readback_offload`
Expected: FAIL（轻量 op 被读回阻塞）

- [x] **Step 3: 写补丁并应用**（把两个 case 的处理器改为 `start_readback` 线程；答案顺序不做假设，客户端按 req 匹配） — `a71a5ed`
- [x] **Step 4: 跑测试确认通过 + 现有 ring 测试** — `a71a5ed`

Run: `gpu/remote/scripts/build.sh && $BERINGIA_WORK/gpu/remote/test/readback_offload && bash gpu/dxg/test/ring/run.sh`
Expected: PASS

- [x] **Step 5: 提交** — `a71a5ed`

```bash
git add gpu/dxg/patches/xnulinux/0005-xnu-m2v-remote-offload-getbytes.patch gpu/remote/test/readback_offload.c
git commit -m "perf(m2v): offload texture readbacks from the ring server loop"
```

### Task 10: B7 guest 事务门——设计

**Files:**
- Read: `kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp`（display pipe 的 `submitTransaction`、present 路径、VBL/完成判定）、`gpu/remote/display.h`（PRESENT/PRESENTED 与 pending 语义）、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm`（`syncToIOSurface` 的 display surface 标记）
- Create: `docs/research/2026-12-06-b7-guest-gate-design.md`

**Interfaces:**
- Consumes: T5/T6 已验证的 daemon pending 路径（held → answer/deadline）。
- Produces: 设计文档，必须含：①事务状态机（提交→待答→可复用/超时）；②kext 读应答的位置与频率（与 `beringia_present` 的应答读取同一处）；③双 surface 的分配/轮换规则；④deadline 值（建议 100 ms，可配置）；⑤失败路径（ring 关闭/超时→drop + 回退 CPU copy）；⑥要改的精确函数与行号。

- [ ] **Step 1: 读源码**（上面三个文件的相关函数，记录行号）
- [ ] **Step 2: 写设计文档**（按 Produces 的六节；每节引用具体行号）
- [ ] **Step 3: 提交**

```bash
git add docs/research/2026-12-06-b7-guest-gate-design.md
git commit -m "docs: guest transaction gate design for B7"
```

### Task 11: B7 guest 事务门——实现与故障注入

**Files:**
- Modify: 按设计文档的清单（kext/plugin）
- Test: `tests/gpu/display_write_check.py`（已交付）+ runq 故障注入 run

**Interfaces:**
- Consumes: Task 10 的设计、Task 9 的 daemon 异步、Task 8 的持久 staging。
- Produces: kext 在应答/deadline 前不复用 surface；注入下 drop。

- [ ] **Step 1: 实现**（按设计文档逐项）
- [ ] **Step 2: 构建并跑正常 run**

Run: run-p1.sh（fused 或无，按 Task 7 的结论）；`display_write_check.py --evidence DIR`
Expected: PASS（unknown=0、dropped=0、gaps=0、pending_shown>0、viewer ≥ 基线）

- [ ] **Step 3: 故障注入**（daemon 延迟应答 50/500 ms；在 gpud 加一个仅测试用的 `BERINGIA_DISPLAY_DELAY_MS`）
  Expected: 不显示旧帧/噪声；`display_write_check` 在注入 run 上仍 PASS（drop 被正确计数）

- [ ] **Step 4: 提交**

```bash
git add <design 清单里的文件>
git commit -m "feat(display): hold IOSurface reuse until the display answer or deadline"
```

### Task 12: Z1 直写（条件任务）

**启动条件：** Task 5 或 Task 6 显示跨界成本值得消除（E2 的 get_bytes/readback 降幅 <2 ms 且 E3 的 flushes/present 无法合并到 ≤1，或两者都表明 ring 回传本身是显著项）；否则跳过并在 Task 13 记录 `Z1 skipped: <reason>`。

**Files:**
- Modify: `gpu/remote/gpud.c`（映射 `pagelist_pa/pages`，写 guest 页，写完后应答 PRESENTED；测试用 `BERINGIA_DISPLAY_WRITE_GUEST=1`）
- Modify: `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm`（在 Z1 模式下跳过 display surface 的 `syncToIOSurface`，编译期/变体开关）
- Test: `tests/gpu/display_write_check.py` + runq

**Interfaces:**
- Consumes: `display.h` 的 `pagelist_pa/pages`、`BERINGIA_GPU_GUEST_MAP_BASE` 映射、Task 11 的 ACK 门。
- Produces: 无 guest 读回的显示路径；PRESENTED 仅在页写完后发出。

- [ ] **Step 1: 条件检查**（读 Task 13 草稿的数据；不满足则停止并记录）
- [ ] **Step 2: 实现并跑集成 run**（Z1 变体 bundle + `BERINGIA_DISPLAY_WRITE_GUEST=1`）
- [ ] **Step 3: gate**：`display_write_check.py` PASS 且 fps ≥ 当前基线 ×1.5；否则记录失败模式，不写产品代码
- [ ] **Step 4: 提交**

```bash
git add gpu/remote/gpud.c gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm
git commit -m "feat(display): write frames into guest pages behind the PRESENT ack"
```

---

## 阶段 D：记录

### Task 13: 决策记录与收尾

**Files:**
- Create: `docs/research/2026-12-06-readback-cost-runs.md`

- [ ] **Step 1: 写记录**：三次测量 run 的 id/commit/bundle sha/read_whole；E1 的 readback 均值；E2 的 A/B 表；E3 的 flushes/present 与 by_sid；Task 7 的 fused 判定；Task 8 的 bench 前后；Task 9 的 offload 测试；Task 10/11 的 gate；Task 12 的 go/no-go（或 skipped + reason）。
- [ ] **Step 2: 更新 `docs/current-issues.md` 的 P1 性能行**（仅当有实测变化时；验收行不改，除非 checker 真 PASS）。
- [ ] **Step 3: 提交**

```bash
git add docs/research/2026-12-06-readback-cost-runs.md docs/current-issues.md
git commit -m "docs: readback cost runs and the Z1/B7 decisions"
```

## 自评

- **Spec 覆盖**：E1/E2/E3（Tasks 1–6）、fused/upload（7）、持久 staging（8）、daemon 异步（9）、B7 guest 门（10–11）、Z1（12，带启动条件）、记录（13）。“不试”的路径写在 Architecture，避免执行者重走。
- **步骤扫描**：每个任务给出精确文件、开关名、正则、命令与判据；Tasks 8–9 的补丁契约写在步骤里；Task 10 的产出被固定为六节设计文档，不含“TBD”。
- **类型一致**：`read_whole`、`bundle_dir`、`XCM_FLUSH_TRACE_DEFAULT`、`XCM_DISPLAY_FUSED_DEFAULT`、`BERINGIA_DISPLAY_WRITE_GUEST` 在任务、脚本、证据之间一致。
- **Review Focus**：观察者效应（Task 3 的 sha 区分）、补丁漂移（Tasks 8/9 的补丁链）、daemon 顺序（Task 9 的 pipelined 测试）、guest 门（Tasks 10/11 的注入）、Z1 条件（Task 12 的启动条件）均有对应步骤。
- **比例**：计划定义接口、补丁契约、判据与 gate，不抄实现体；Z1 的代码留给通过设计与 gate 的执行者。
