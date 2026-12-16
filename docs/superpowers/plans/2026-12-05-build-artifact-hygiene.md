<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 构建产物卫生与测试运行标准 Implementation Plan
**状态：** done（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让所有本地测试与真机门禁只消费带来源清单（manifest）的产物，源码变化或部分构建立即失败；建立单一构建入口、运行元数据、目录/清理标准与两份开发文档，杜绝“在旧 build 上跑新测试”。

**Architecture:** `tools/build/artifacts.py` 是产物的唯一注册表（builder、输出、源码根、依赖、gate 集）；构建经 `scripts/build/artifacts.sh` 按依赖顺序执行，只在整个 artifact 成功后写 `manifest.json`；`check_artifacts.py` 在 e2e 与 `BERINGIA_GATE` 真机 run 的 preflight 中校验 manifest、源码哈希、commit、输出哈希；`tools/worktree/clean.py` 以 dry-run + archive 清理一次性目录；`docs/development/{layout,testing}.md` 定义标准，docs checker 强制 runbook 使用 gate。

**Tech Stack:** Bash、Python 3.12（stdlib：json/hashlib/pathlib/subprocess/dataclasses/argparse）、现有 `scripts/lib/env.sh`、runq、route-c-e2e。

**Spec:** `docs/research/2026-12-05-build-artifact-hygiene.md`

## Global Constraints

- manifest schema 固定为 `1`；字段：`artifact`、`schema`、`built_at`（UTC ISO-8601）、`builder`（argv）、`git{commit,dirty,branch}`、`sources[{path,sha256,size}]`、`outputs[{path,sha256,size}]`、`deps{name: sha256}`（依赖 manifest 文件的哈希）；manifest 写在产物目录（`manifest_dir`）内。
- `sources[].path` 相对 repo；`outputs[].path` 相对 `manifest_dir`；每个 output 必须位于 `manifest_dir` 内，manifest 不记录自身。目录型 output（bundle）递归列出其中的文件。
- artifact 名固定为：`cpu-bundle`、`remote-client`、`gpud`、`macos`、`winview`、`m2v-bridge`。gate 名固定为：`p1`、`p1-gpu`、`p2`、`p3`、`soak`。
- `p1-gpu` 的启动参数必须包含且仅要求这四个 token：`beringia_pci=1`、`beringia_accel=1`、`beringia_metal=2`、`beringia_present=2`；golden 为 `$BERINGIA_ASSETS/system.cryptex.img`。`p1/p2/p3/soak` 只记录 golden 与 boot args，不强制镜像名。
- 产物必须在仓库外：`$BERINGIA_BUILD`（每 tree）与 `$BERINGIA_WORK/gpu/{remote,dist,dzn}`（共享）；任何 manifest 的输出路径落在 repo 内都是错误。
- 共享产物的 manifest 的 `git.commit` 必须等于当前 `git rev-parse HEAD`；dirty 允许但记录在 manifest 与 run 元数据里。跨 worktree 的 commit 不匹配即失败。
- **Python 启动约定：** 所有新增的 Python 工具与测试（`tools/build/*.py`、`tests/tools/test_*.py`、`tests/gates/preflight.py`）一律以 `python3 -I` 运行；`-I` 不把 cwd 或脚本目录放进 `sys.path`，所以每个文件开头自行插入 repo 根：
  `sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[N]))`（N 使 `tools.build` 可导入），随后用 `from tools.build import artifacts, manifest, check_artifacts`。
- 只本地 commit，不 push/不合并。真机一律 `bash /mnt/c/Users/solar/Desktop/ws/Beringia/r0/runq.sh`，且每次 boot 有 `beringia-viewer --view-only` 的 live viewer。
- 不修改 Windows 显示/网络/.wslconfig/代理/防火墙；不读 DSMOS key（`BERINGIA_OSK_FILE`、`secrets/` 只 stat）；不删除非本计划归档列表内的文件。
- 清理只归档到 `$BERINGIA_WORK/archive/<YYYY-MM-DD>/`，受保护路径永不移动：`secrets`、`assets`、`deps`、`toolchain`、`kdk`、`src`、`wt`、`gpu`、`build`、`runq`、`p1`、仓库目录。
- 本计划不改变 Route C 协议、产物格式、Windows 侧行为；acceptance 的 gate 状态在真实 run 记录前保持 PENDING，docs checker 的该规则不得放宽。

## Review Focus

1. **源码新增文件未被 manifest 覆盖** → 检查器必须比较“当前源码集合”与 manifest 的 sources 集合，新增文件即 stale。测试：在源码根新增一个文件后 `check_manifest` 返回 `new source`。
2. **构建部分成功后退出非零** → 入口在 builder 前删除旧 manifest，只有 builder 退出 0 且输出哈希成功才写新 manifest。测试：fake builder 写一半输出后 exit 1，入口返回 2 且 manifest 不存在。
3. **跨 worktree / 旧 commit / 依赖更新** → manifest 的 commit 与当前 HEAD 不同即失败；依赖产物的 manifest 哈希变化即失败。测试：临时 repo 先 commit A 写 manifest，再 commit B 后检查失败；依赖重建后 dependent 报 `dependency changed`。
4. **清理误伤受保护路径** → `plan()` 对受保护目录（含经 symlink 指向的）绝不产生动作。测试：临时树里 `assets`、`wt`、`secrets`、以及指向 `assets` 的 symlink 与过期 `build144-x` 并存，只有后者被归档。
5. **绕过 preflight 直接跑 gate** → docs checker 要求 P1/P2/P3 runbook 含 `BERINGIA_GATE=<gate>`；`preflight.py` 对未知 gate 在 boot 前退出 2。测试：`preflight.py --gate __bogus__` 返回 2 且不写 run 目录。

---

### Task 1: 产物注册表

**Files:**
- Create: `tools/build/artifacts.py`
- Test: `tests/tools/test_artifacts.py`

**Interfaces:**
- Produces: `Artifact(name, builder: tuple[str,...], outputs: tuple[str,...], sources: tuple[str,...], manifest_dir: str, deps: tuple[str,...]=())`；`ARTIFACTS: dict[str, Artifact]`；`GATES: dict[str, tuple[str,...]]`；`resolve(template, repo, work, build) -> Path`；`paths_from_env() -> (repo, work, build)`（读 `BERINGIA_WORK`/`BERINGIA_BUILD`，repo 由 `git rev-parse --show-toplevel`；缺失 env 退出 2）；`order(names) -> list[str]`（拓扑，循环/未知抛 `ValueError`）；CLI `--list`、`--gate NAME`、`--order NAME...`、`--json`、`--registry PATH`（测试用的 JSON 覆盖）。

- [x] **Step 1: Write the failing test** — `2df8e88`

```python
# tests/tools/test_artifacts.py — top of file:
import pathlib, sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
from tools.build.artifacts import ARTIFACTS, GATES, order

def test_registry_and_order():
    assert set(ARTIFACTS) == {"cpu-bundle", "remote-client", "gpud", "macos", "winview", "m2v-bridge"}
    assert order(["remote-client"]) == ["cpu-bundle", "remote-client"]
    a = ARTIFACTS["remote-client"]
    assert a.manifest_dir == "{work}/gpu/dzn/remote-client"
    assert "gpu/dxg/scripts/build-remote-client.sh" in a.sources

def test_unknown_gate():
    with self.assertRaises(ValueError):
        order(["nope"])
```

- [x] **Step 2: Run test to verify it fails** — `2df8e88`

Run: `python3 -I tests/tools/test_artifacts.py -v`
Expected: FAIL `ModuleNotFoundError: tools.build.artifacts`

- [x] **Step 3: Implement the registry** — `2df8e88`

Entry values（`{repo}`/`{work}`/`{build}` 模板；outputs 相对 `manifest_dir`）：

| name | builder | manifest_dir | outputs | sources | deps |
|---|---|---|---|---|---|
| `cpu-bundle` | `bash gpu/cpu-metal/scripts/build-bundle.sh` | `{work}/gpu/dist/XnuCpuMetal.bundle` | `.`（整个 bundle） | `gpu/cpu-metal/src`, `gpu/cpu-metal/scripts` | — |
| `remote-client` | `bash gpu/dxg/scripts/build-remote-client.sh` | `{work}/gpu/dzn/remote-client` | `XnuCpuMetal.bundle`, `libxnu_m2v.dylib`, `macos/metaltest` | `gpu/dxg/scripts`, `gpu/dxg/patches/xnulinux`, `gpu/cpu-metal/src/m2v-bridge` | `cpu-bundle` |
| `m2v-bridge` | `bash gpu/dxg/scripts/build-m2v-bridge.sh` | `{work}/gpu/dzn/m2v-bridge` | `target/release/libxnu_m2v.so` | `gpu/cpu-metal/src/m2v-bridge`, `gpu/cpu-metal/patches/metal2vulkan`, 两个 Cargo.lock | — |
| `gpud` | `bash gpu/remote/scripts/build.sh` | `{work}/gpu/remote` | `beringia-gpud`, `libxnu_m2v_ring.so`, `capture-ring-test`, `capture-surface-test`, `capture-chain-test` | `gpu/remote` | `m2v-bridge` |
| `macos` | `bash tools/macos/build.sh capture-probe redwindow beringia-capture` | `{build}/tools/macos` | `capture-probe`, `redwindow`, `beringia-capture` | `tools/macos`（含 `sck-window.m`） | — |
| `winview` | `bash tools/winview/build.sh {manifest_dir}/winview.exe {manifest_dir}/feed-server {manifest_dir}/shm-server {manifest_dir}/winfeed {manifest_dir}/vail-relay2 {manifest_dir}/vail-map2.exe {manifest_dir}/beringia-presenter.exe` | `{build}/tools/winview` | 上述 7 个文件 | `tools/winview` | — |

`GATES = {"p1": ("macos","gpud"), "p1-gpu": ("macos","cpu-bundle","remote-client","gpud"), "p2": ("macos","gpud","winview"), "p3": ("macos","gpud","remote-client","winview"), "soak": ("macos","gpud","remote-client","winview")}`。`order()` 自动补依赖（`remote-client` 前有 `cpu-bundle`）。builder argv 里的 `{repo}`/`{work}`/`{build}`/`{manifest_dir}` 同样展开。

- [x] **Step 4: Run test to verify it passes** — `2df8e88`

Run: `python3 -I tests/tools/test_artifacts.py -v`
Expected: PASS

- [x] **Step 5: Commit** — `2df8e88`

```bash
git add tools/build/artifacts.py tests/tools/test_artifacts.py
git commit -m "build: add the artifact registry"
```

---

### Task 2: Manifest 写入与校验

**Files:**
- Create: `tools/build/manifest.py`
- Test: `tests/tools/test_manifest.py`

**Interfaces:**
- Produces: `write_manifest(repo, work, build, artifact) -> Path`；`check_manifest(repo, work, build, artifact) -> list[str]`；`source_set(repo, artifact) -> dict[str, str]`（repo 相对路径→sha256）；`expand_outputs(artifact, repo, work, build) -> list[Path]`；`dep_hashes(repo, work, build, artifact) -> dict[str, str]`（依赖名→其 `manifest.json` 的 sha256；缺失即 `ValueError`）；CLI `write NAME` / `check NAME`，退出码 0/2。

- [x] **Step 1: Write the failing test** — `27d268a`

```python
# tests/tools/test_manifest.py — fixture：git init 的临时 repo，src/a.txt，输出 out/x
def test_write_then_detect_source_change_and_new_file(self):
    art = Artifact("t", ("true",), (str(out/"x"),), ("src",), str(out))
    write_manifest(self.repo, self.repo, self.repo, art)
    self.assertEqual(check_manifest(self.repo, self.repo, self.repo, art), [])
    (self.repo/"src/a.txt").write_text("changed")
    self.assertTrue(any("source changed" in e for e in check_manifest(...)))
    (self.repo/"src/new.txt").write_text("new")
    self.assertTrue(any("new source" in e for e in check_manifest(...)))

def test_partial_output_fails(self):
    (self.repo/"out/x").unlink()
    self.assertTrue(any("missing output" in e for e in check_manifest(...)))

def test_commit_mismatch(self):
    write_manifest(...); self.git("commit --allow-empty -m next")
    self.assertTrue(any("commit:" in e for e in check_manifest(...)))

def test_dependency_rebuild_makes_dependent_stale(self):
    dep = Artifact("dep", ("true",), ("x",), ("src",), str(out/"dep"))
    top = Artifact("top", ("true",), ("y",), ("src2",), str(out/"top"), deps=("dep",))
    write_manifest(self.repo, self.repo, self.repo, dep)
    write_manifest(self.repo, self.repo, self.repo, top)
    self.assertEqual(check_manifest(..., top), [])
    (out/"dep/x").write_text("v2")
    write_manifest(self.repo, self.repo, self.repo, dep)   # new manifest hash
    self.assertTrue(any("dependency changed: dep" in e for e in check_manifest(..., top)))

def test_output_outside_manifest_dir(self):
    art = Artifact("t", ("true",), (str(self.repo/"elsewhere"),), ("src",), str(out))
    with self.assertRaises(ValueError):
        write_manifest(self.repo, self.repo, self.repo, art)
```

- [x] **Step 2: Run test to verify it fails** — `27d268a`

Run: `python3 -I tests/tools/test_manifest.py -v`
Expected: FAIL `ModuleNotFoundError`

- [x] **Step 3: Implement** — `27d268a`

`source_set` 遍历 sources（目录递归、排序；跳过 `.git`、`__pycache__`、`*.pyc`），对每个文件 sha256；source 文件不存在也记入。`expand_outputs` 把每个 output（绝对或相对模板）解析到绝对路径；文件→自身，目录→递归文件（排除 `manifest.json`）；若某 output 不在 `manifest_dir` 内，`ValueError`。`dep_hashes` 对每个 dep 读 `<dep manifest_dir>/manifest.json` 的 sha256，缺失则 `ValueError`。`write_manifest` 先确认每个输出存在、依赖 manifest 存在，再写 `<manifest_dir>/manifest.json`（`indent=1`、`sort_keys=True`），outputs 存相对路径。`check_manifest` 顺序：manifest 缺失/schema 不符 → `git.commit` 不等于 `rev-parse HEAD` → 每个 manifest source 的哈希/存在性 → 当前源码集合中的新增文件 → `deps` 与当前依赖 manifest 哈希的比较 → 每个输出的存在性与哈希。错误消息固定前缀：`source changed:`、`source missing:`、`new source:`、`missing output:`、`output changed:`、`commit:`、`dependency changed:`、`manifest:`。

- [x] **Step 4: Run test to verify it passes** — `27d268a`

Run: `python3 -I tests/tools/test_manifest.py -v`
Expected: PASS

- [x] **Step 5: Commit** — `27d268a`

```bash
git add tools/build/manifest.py tests/tools/test_manifest.py
git commit -m "build: record and check artifact manifests"
```

---

### Task 3: 检查器 CLI 与 gate 集

**Files:**
- Create: `tools/build/check_artifacts.py`
- Test: `tests/tools/test_check_artifacts.py`

**Interfaces:**
- Produces: `check(names, repo, work, build) -> list[tuple[str, str]]`（artifact, error）；CLI `--gate NAME` / `--need a,b` / `--all`，`--json`，`--registry PATH`，退出码 2；错误行 `STALE <artifact>: <error>` 与 `fix: scripts/build/artifacts.sh <artifact>`。

- [x] **Step 1: Write the failing test** — `cee937f`

```python
def test_gate_p1_gpu_requires_bundle_and_gpud(self):
    errs = check(GATES["p1-gpu"], self.repo, self.work, self.build)
    assert any(a == "remote-client" for a, _ in errs)

def test_output_inside_repo_is_an_error(self):
    art = Artifact("bad", ("true",), (str(self.repo/"out"),), ("src",), str(self.repo/"out"))
    ...  # 用 --registry 覆盖注入，assert "inside the repository" in errors
```

- [x] **Step 2: Run test to verify it fails** — `cee937f`

Run: `python3 -I tests/tools/test_check_artifacts.py -v`
Expected: FAIL

- [x] **Step 3: Implement** — `cee937f`

对每个 artifact 先展开 outputs，若任一路径（resolve 后）以 repo 为前缀，记 `output inside the repository`；否则调 `check_manifest`。按拓扑顺序汇总：若某 artifact 的依赖已有错误，给它追加 `dependency stale: <dep>`，这样第一次检查就能同时提示重建 `cpu-bundle` 与 `remote-client`。错误按 artifact 名排序；`--json` 输出 `{"ok":bool,"errors":[{"artifact","error","fix"}]}`。未知 gate/artifact 退出 2 并列出合法名字。

- [x] **Step 4: Run test to verify it passes** — `cee937f`

Run: `python3 -I tests/tools/test_check_artifacts.py -v`
Expected: PASS

- [x] **Step 5: Commit** — `cee937f`

```bash
git add tools/build/check_artifacts.py tests/tools/test_check_artifacts.py
git commit -m "build: add the staleness checker"
```

---

### Task 4: 单一构建入口

**Files:**
- Create: `scripts/build/artifacts.sh`、`tools/build/build_artifacts.py`
- Test: `tests/tools/test_build_artifacts.py`

**Interfaces:**
- Produces: `build_artifacts.py --gate NAME|--names a,b [--dry-run] [--registry PATH]`；Bash 入口 `scripts/build/artifacts.sh --list | --gate NAME | NAME... [--dry-run]`（先 `. scripts/lib/env.sh`，再 `exec python3 -I tools/build/build_artifacts.py "$@"`）。每个 builder 前删除该 artifact 的 `manifest.json`；builder 退出 0 后调 `write_manifest`；任一失败立即退出 2。

- [x] **Step 1: Write the failing test** — `a55a4ec`

```python
def test_failed_builder_leaves_no_manifest(self):
    reg = {"t": {"builder": ["bash", "-c", "mkdir -p out; echo half > out/x; exit 1"],
                 "outputs": ["x"], "sources": ["src"], "manifest_dir": "out", "deps": []}}
    rc = run([sys.executable, "-I", BUILD, "--names", "t", "--registry", reg_path], ...)
    assert rc == 2 and not (out/"manifest.json").exists()

def test_dry_run_prints_gate_order(self):
    out = run([... "--gate", "p1-gpu", "--dry-run"])
    assert out.index("cpu-bundle") < out.index("remote-client")
```

- [x] **Step 2: Run test to verify it fails** — `a55a4ec`

Run: `python3 -I tests/tools/test_build_artifacts.py -v`
Expected: FAIL

- [x] **Step 3: Implement** — `a55a4ec`

Python 入口读注册表、`order()`；对每个 name：打印 `==> build <name>`、删除 `manifest_dir/manifest.json`、`subprocess.run(builder, cwd=repo)`，非零则 `return 2`；成功后 `write_manifest`。`--dry-run` 只打印顺序与 argv。`--registry` 的 JSON 用与 `Artifact` 相同的字段（`builder/outputs/sources/manifest_dir/deps`）。

- [x] **Step 4: Run test to verify it passes** — `a55a4ec`

Run: `python3 -I tests/tools/test_build_artifacts.py -v`
Expected: PASS

- [x] **Step 5: Commit** — `a55a4ec`

```bash
git add scripts/build/artifacts.sh tools/build/build_artifacts.py tests/tools/test_build_artifacts.py
git commit -m "build: add the single artifact build entrypoint"
```

---

### Task 5: Gate preflight 与 experiment 元数据

**Files:**
- Create: `tests/gates/preflight.py`
- Modify: `scripts/run/experiment.sh`（`disk-copy.sh` 之前；boot 之后追加 meta）
- Test: `tests/tools/test_preflight.py`

**Interfaces:**
- Produces: `preflight.py --gate NAME --repo PATH --work PATH --build PATH --run-dir PATH [--boot-args STR] [--golden PATH]`；写 `run_dir/preflight.json` 与 `run_dir/preflight.env`，后者含 `gate=`、`commit=`、`git_dirty=`、`artifacts=<name>:<manifest-sha256>,...`、`golden=`、`golden_sha256=`、`boot_args=`。`p1-gpu` 要求四个 boot token 与 `$BERINGIA_ASSETS/system.cryptex.img`；未知 gate 退出 2 且不创建 run_dir。

- [x] **Step 1: Write the failing test** — `98000a6`

```python
def test_p1_gpu_requires_boot_tokens(self):
    rc = preflight(gate="p1-gpu", boot_args="-v debug=0x8 ... beringia_pci=1", ...)
    assert rc == 2 and "beringia_metal=2" in stderr

def test_preflight_env_records_manifest_hash(self):
    rc = preflight(gate="p1", ...); env = read(run/"preflight.env")
    assert "artifacts=macos:" in env and "golden_sha256=" in env and "commit=" in env

def test_unknown_gate_writes_nothing(self):
    rc = preflight(gate="__bogus__", ...)
    assert rc == 2 and not run.exists()
```

- [x] **Step 2: Run test to verify it fails** — `98000a6`

Run: `python3 -I tests/tools/test_preflight.py -v`
Expected: FAIL

- [x] **Step 3: Implement** — `98000a6`

`GATE_CONFIG`（artifacts 来自 `order(GATES[gate])`，含依赖；`p1-gpu` 的 `boot_tokens` 与 `golden_name`）。先校验 gate 名，再 `mkdir -p run_dir`，跑 `check_artifacts.check`，再校验 boot tokens/golden，任一失败列出全部错误并退出 2；成功写两个文件（`artifacts=` 记录每个 manifest 文件的 sha256）。`experiment.sh`：解析后若 `BERINGIA_GATE` 非空，在 `disk-copy.sh` 前 `mkdir -p "$run_dir"` 并调用 preflight（`--boot-args "${BERINGIA_BOOT_ARGS:-}" --golden "${BERINGIA_GOLDEN:-}"`），失败 `die`；boot 成功后 `cat "$run_dir/preflight.env" >> "$run_dir/meta.txt"`。

- [x] **Step 4: Run test to verify it passes** — `98000a6`

Run: `python3 -I tests/tools/test_preflight.py -v`
Expected: PASS

- [x] **Step 5: Commit** — `98000a6`

```bash
git add tests/gates/preflight.py tests/tools/test_preflight.py scripts/run/experiment.sh
git commit -m "runs: gate preflight and provenance in meta.txt"
```

---

### Task 6: e2e 的 provenance 与 --skip-build 检查

**Files:**
- Create: `tools/build/e2e_provenance.py`
- Modify: `tests/gpu/route-c-e2e.py`
- Test: `tests/gpu/route-c-e2e.py --self-test`（新增 stale 用例）

**Interfaces:**
- Produces: `e2e_provenance.py write OUT` / `check OUT`，用固定的 `Artifact("winview-e2e", builder=(...), outputs=7 个 winview 文件, sources=("tools/winview",), manifest_dir=OUT/winview)` 调 `write_manifest`/`check_manifest`。e2e summary 增加 `commit=<sha>`、`git_dirty=<0|1>`、`artifact=<path>:<sha256>` 行；`--skip-build` 先对 `gpud` 与 `OUT/winview` 跑检查，失败退出 2；`--skip-build` 不再隐式跳过 provenance。

- [x] **Step 1: Write the failing test** — `7855a76`

在 `run_self_test()` 增加：创建临时 out，写一个没有 manifest 的假 winview，调用 `e2e_provenance.py check`，断言退出 2 且 stderr 含 `STALE`。

- [x] **Step 2: Run test to verify it fails** — `7855a76`

Run: `python3 -I tests/gpu/route-c-e2e.py --self-test`
Expected: FAIL（新用例未实现）

- [x] **Step 3: Implement** — `7855a76`

`build_steps` 中 `build/gpu-remote` 成功后通过 WSL 跑 `python3 -I tools/build/manifest.py write gpud`；`build/winview` 成功后跑 `python3 -I tools/build/e2e_provenance.py write OUT_WSL`（`OUT_WSL` 是该 stage 已转换好的 WSL 路径）。`--skip-build` 在 `run_local` 开头跑 `check_artifacts --need gpud` 与 `e2e_provenance.py check OUT_WSL`，失败打印 `STALE` 与修复命令并退出 2。summary 对 `gpud` 与 7 个 winview 二进制计算 sha256；commit/dirty 用 `git -C REPO rev-parse HEAD` 与 `status --porcelain`。

- [x] **Step 4: Run test to verify it passes** — `7855a76`

Run: `python3 -I tests/gpu/route-c-e2e.py --self-test && python3 -I tests/gpu/route-c-e2e.py --out /tmp/route-c-e2e-hygiene`
Expected: self-test PASS；本地 6/6 PASS（真实产物未构建时先跑 Task 4 的入口）

- [x] **Step 5: Commit** — `7855a76`

```bash
git add tools/build/e2e_provenance.py tests/gpu/route-c-e2e.py
git commit -m "tests: record e2e provenance and check --skip-build artifacts"
```

---

### Task 7: 清理工具与一次性目录归档

**Files:**
- Create: `tools/worktree/clean.py`
- Test: `tests/tools/test_clean.py`

**Interfaces:**
- Produces: `plan(work, runs, keep, days, now) -> list[Action]`；`Action(kind, path, dest)`；`apply(actions, archive_root, delete_runs=False)`；CLI `--work ROOT --runs DIR [--keep 3] [--older-than 7] [--apply] [--delete-runs] [--json]`。默认 `--apply` 只归档实验目录；运行目录只报告保留/候选，`--delete-runs` 才删除候选。

- [x] **Step 1: Write the failing test** — `3739ab0`

```python
def test_plan_moves_only_old_experiment_dirs(self):
    make(tmp/"build144-old", age=30); make(tmp/"assets", age=30); make(tmp/"wt", age=30)
    (tmp/"secrets").mkdir(); (tmp/"build144-link").symlink_to(tmp/"assets")
    acts = plan(tmp, tmp/"runs", keep=3, days=7, now=NOW)
    assert {a.path.name for a in acts} == {"build144-old"}
    apply(acts, tmp/"archive"/"2026-12-05")
    assert (tmp/"archive/2026-12-05/build144-old").exists() and (tmp/"assets").exists()

def test_runs_keep_newest(self):
    for d in ["20261201-000000","20261202-000000","20261203-000000","20261204-000000"]: make(runs/d)
    assert {a.path.name for a in plan(...)} == {"20261201-000000"}
```

- [x] **Step 2: Run test to verify it fails** — `3739ab0`

Run: `python3 -I tests/tools/test_clean.py -v`
Expected: FAIL

- [x] **Step 3: Implement** — `3739ab0`

`EXPERIMENT_PREFIXES = ("build144-", "build-main-", "c0-", "c1-", "c2-", "cleanup-", "e2e-")`；受保护名单按 Global Constraints；受保护判定用 `Path.resolve()` 后比较（防 symlink 绕过）；`days` 只作用于实验目录，`keep` 只作用于 runs；`--apply` 前打印每条动作，实验目录移到 `archive/<date>/`；run 候选只在 `--delete-runs` 时删除；不以任何方式触碰 `--runs` 之外的 C: 路径。

- [x] **Step 4: Run test to verify it passes** — `3739ab0`

Run: `python3 -I tests/tools/test_clean.py -v`
Expected: PASS

- [x] **Step 5: Commit** — `3739ab0`

```bash
git add tools/worktree/clean.py tests/tools/test_clean.py
git commit -m "tools: add the dry-run cleanup and archive tool"
```

---

### Task 8: 开发文档与 docs checker

**Files:**
- Create: `docs/development/layout.md`、`docs/development/testing.md`
- Modify: `docs/usage.md`、`docs/current-issues.md`、`tests/gpu/route-c-docs-check.py`、`docs/research/2026-12-05-route-c-v1-acceptance.md`、`docs/research/2026-12-05-route-c-update.md`
- Test: `python3 -I tests/gpu/route-c-docs-check.py`

**Interfaces:**
- `layout.md` 固定小节：源码/构建/运行/归档四层；每 tree 的 `BERINGIA_BUILD`；共享产物的 manifest 规则；受保护路径；清理与 archive。
- `testing.md` 固定小节：L0 local / L1 guest smoke / L2 P2/P3 / L3 soak；gate 表（artifact 集、boot 变体、golden）；`BERINGIA_GATE` 与 preflight；run 元数据字段；PASS/PENDING 规则；stale 故障排查（先跑 `check_artifacts --gate`）。

- [x] **Step 1: Write the failing test** — `f5ea4f2`

在 docs checker 增加：两份文档必须存在；acceptance 的 P1/P2/P3 命令块必须含 `BERINGIA_GATE=p1`/`p2`/`p3`；`layout.md` 必须含 `$BERINGIA_BUILD` 与 `manifest.json`。

- [x] **Step 2: Run test to verify it fails** — `f5ea4f2`

Run: `python3 -I tests/gpu/route-c-docs-check.py`
Expected: FAIL（文档缺失 / runbook 缺 gate）

- [x] **Step 3: Write the two docs and update runbooks/usage/current-issues** — `f5ea4f2`

每个 runbook 的命令块改为：

```bash
. scripts/lib/env.sh
export BERINGIA_GATE=p1-gpu
scripts/build/artifacts.sh --gate p1-gpu
python3 -I tools/build/check_artifacts.py --gate p1-gpu
# 然后照旧执行 experiment.sh（它读 BERINGIA_GATE 做 preflight）
```

- [x] **Step 4: Run test to verify it passes** — `f5ea4f2`

Run: `python3 -I tests/gpu/route-c-docs-check.py`
Expected: PASS（0 failures，gate 仍 PENDING）

- [x] **Step 5: Commit** — `f5ea4f2`

```bash
git add docs/development docs/usage.md docs/current-issues.md tests/gpu/route-c-docs-check.py docs/research/2026-12-05-route-c-v1-acceptance.md docs/research/2026-12-05-route-c-update.md
git commit -m "docs: define the artifact layout and test-run standard"
```

---

### Task 9: 迁移与端到端验证

**Files:**
- Modify: `docs/research/2026-12-05-build-artifact-hygiene.md`（记录执行结果）
- External: `/home/solar/beringia-work/p1/run-p1.sh`（只加 `export BERINGIA_GATE=p1-gpu`；gpud 路径已是 `$BERINGIA_WORK/gpu/remote`；不属于仓库）

**Interfaces:** 无新代码；验证 Task 1–8 的组合。

- [x] **Step 1: 全量构建与检查** — `e2781fa`

Run:
```bash
. scripts/lib/env.sh
scripts/build/artifacts.sh --gate p1-gpu
python3 -I tools/build/check_artifacts.py --all
```
Expected: 每条 `==> build` 成功；checker 0 errors；五个 manifest 存在。

- [x] **Step 2: 陈旧检测负例** — `e2781fa`

```bash
. scripts/lib/env.sh
cp gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm /tmp/xmm.bak
printf '\n/* stale test */\n' >> gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm
python3 -I tools/build/check_artifacts.py --gate p1-gpu; echo rc=$?
git checkout -- gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm
```
Expected: rc=2，`STALE cpu-bundle: source changed` 与 `STALE remote-client: dependency stale: cpu-bundle`，两者都给出 `fix: scripts/build/artifacts.sh ...`。

- [x] **Step 3: 本地 e2e** — `e2781fa`

Run: `python3 -I tests/gpu/route-c-e2e.py --out /tmp/route-c-e2e-hygiene-final`
Expected: 6/6 PASS；summary 含 commit 与 artifact 哈希。

- [x] **Step 4: 真机 P1 GPU gate** — `e2781fa`

```bash
export BERINGIA_GATE=p1-gpu
bash /mnt/c/Users/solar/Desktop/ws/Beringia/r0/runq.sh submit --name p1-gpu-hygiene --cwd /home/solar/wt/gpu-main --slot whole --class run --timeout 5400 -- bash /home/solar/beringia-work/p1/run-p1.sh
```
Expected: `meta.txt` 含 `preflight.env` 的 commit/manifest/golden 行；boot 前无 stale；探针结果按 acceptance 记录。若失败，记录为 gate 结果，不回退标准。

- [x] **Step 5: 清理 dry-run 与执行、记录、提交** — `e2781fa`

```bash
python3 -I tools/worktree/clean.py --work /home/solar/beringia-work \
  --runs "${BERINGIA_RUNS_DIR:-/mnt/c/Users/solar/xnu-work/runs}" --dry-run \
  > /home/solar/beringia-work/p1/clean-dry-run.txt
# 审阅后（归档实验目录；run 候选只报告，不删除）：
python3 -I tools/worktree/clean.py --work /home/solar/beringia-work \
  --runs "${BERINGIA_RUNS_DIR:-/mnt/c/Users/solar/xnu-work/runs}" --apply
```
把 dry-run 摘要、释放空间、run 元数据路径写进 hygiene spec，提交：

```bash
git add docs/research/2026-12-05-build-artifact-hygiene.md
git commit -m "docs: record the artifact-hygiene rollout"
```
