<!-- SPDX-License-Identifier: GPL-2.0-only -->
# artifact-dedupe 收尾：去重后 PNG 无损存储 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 完成 `2026-12-07-artifact-dedupe.md` 的 T3–T5：存量截图按内容去重后以无损 PNG 存储，`logarchive` 的 `dsc`/`uuidtext` 改为按内容共享，文档与释放空间记录收尾。

**Architecture:** 截图迁移工具按目录读取旧 BMP/raw，逐像素核对后只为不同画面写一份 PNG，`frames.tsv` 用“更早的文件名”或 `=prev` 表示重复帧，最后才删原文件。`logarchive` 迁移把每个文件按 SHA-256 存入同盘共享存储，run 里只留 `refs.tsv`；解码时在 ext4 临时目录用符号链接拼出完整 `logarchive`。`harvest.sh` 生产端直接写共享存储，避免新 run 再产生重复。

**Tech Stack:** Python 3.12 标准库（`zlib`、`hashlib`、`struct`、`unittest`、`argparse`）、bash、现有 `tools/debug/shots.py`。

**Spec:** [2026-12-07-artifact-dedupe.md](2026-12-07-artifact-dedupe.md)（用户 2026-12-07 的决定：生产端+存量都改、PNG、日志符号一起做、全部一起做）；用户 2026-12-08 的补充：**去重后再用 PNG 无损压缩存储**。本计划第 1 节是 2026-12-08 04:00–04:30 的只读实测。

---

## 1. 背景与实测（2026-12-08）

| 项目 | 实测 |
|---|---|
| C: `boot-visual` 13 个目录 | 2,883 张 BMP、5,667.3 MiB；按内容去重 1,630 张；无损 PNG 估算 61.2 MiB；1 张无法解析 |
| WSL `beringia-work/evidence` | 592 张 BMP、1,961.0 MiB；去重 395 张；PNG 估算 28.7 MiB |
| C: run 目录旧 raw | 207 个、808.6 MiB；全部有 `.geom` 和同名 PNG；207 个 PNG 的 RGB 与 raw 一致；198 个 alpha 全 255，9 个不是 |
| E: 归档 | 733 个 raw、4.12 GiB；0 张 BMP；169 份完全相同的 `dsc`（每份 165,031,380 字节，共 25.97 GiB） |
| C: run `logarchive` | 30 份 `dsc` 共 4,721.6 MiB（一份 157.4 MiB）；非 dsc 23,550 个文件共 1,968.8 MiB（一份 556.8 MiB）；合计可省约 5,976.2 MiB |
| 解码器符号链接实验 | 893 个符号链接、0 个真实文件，`unifiedlog_iterator` 退出 0，622,456 行；把 `evidence` 的输入路径前缀归一化后，与原始解码 SHA-256 相同（`a9995b47…`） |

**根因**：每个 run 的 `harvest.sh` 都整份复制 `private/var/db/uuidtext` 和 `private/var/db/diagnostics`；`dsc` 和大部分 `uuidtext` 只描述系统二进制，和本次开机无关。截图则是旧生产端把每帧都写成 BMP/raw，重复帧也各存一份。

## 2. 与 2026-12-07 计划的差异（范围决定）

- **T1/T2 已完成**：`ff42829`、`4a707d7` 已提交，`test_shots.py`、`test_fbshot.py`、`test_boot_ui_check.py`、`test_viewer_dump.py` 全绿。本计划从 T3 开始。
- **截图去重按目录（一个序列）进行**：`frames.tsv` 的 `file` 列只能是本目录的文件名，跨目录引用需要改格式。实测每个目录去重后 PNG 总量只有约 61 MiB，跨目录再省很少；跨目录共享不在本计划。
- **语义命名的 e2e raw 不去重、不改名**：`desktop.png`、`after-typing.png` 等被 `fbcheck.py` 按路径直接读取；只做“核对已有 PNG 的 RGB，若 alpha 不同则先写 RGBA PNG，然后删 raw”。
- **gputrace raw 不在本计划**：`gpu/remote/gputrace.c` 写的 `cC-tT-WxH-fF-ROLE.raw` 是 GPU texture 快照，不是截图序列；`snap2png.py` 明确丢弃 alpha，浮点/10-bit 格式无法用普通 8-bit PNG 无损表示。没有同名 `.geom` 的 raw 一律跳过。若需要，另立计划。
- **T4 的 `refs.tsv` 同时覆盖 `dsc/` 和 `uuidtext` 树**：实测 `logarchive/dsc/<40-hex>` 是一个 165 MB 文件，`logarchive/<2-hex>/<32-hex>` 是 uuidtext。计划里 `uuidtext.refs` 这个名字改为 `refs.tsv`。
- **解码一致性测试必须归一化 `evidence` 路径**：解码器把输入的绝对路径写进每行的 `evidence` 字段；两个不同临时目录的 JSON 不可能逐字节相同。
- **`assemble` 必须显式接收 store**：`harvest.sh` 的 scratch 和离线验证目录不在 `<runs>/<id>/macos-logs` 布局下，无法从路径推导共享存储位置。
- **新增归档兼容任务**：`tools/docs/archive_runs.py` 是整树复制后删源；若不把 refs 需要的哈希复制到目标盘存储，移到 E: 的 run 将无法解码。`--dest` 必须是 runs 根目录（例如 `/mnt/e/beringia-archive/runs`）。
- **共享存储的垃圾回收不在本计划**：run 被保留策略删除后，无引用的哈希可能成为孤立文件；登记为后续。

## 3. Global Constraints

- **无损**：PNG 解码后的每个像素（含 alpha 字节）必须和原 BMP/raw 完全一致；BMP 的行序（自下而上）和通道顺序（BGRA→RGBA）按图像语义还原；raw 的第 4 字节保留。
- **先核对再删**：每个原文件先核对 PNG/共享存储，确认一致才删；核对不通过的文件保持原样并记录。
- **E:**：USB exFAT。一次只处理一个文件；出现 I/O 错误该文件停下；连续两次 I/O 错误停掉整批并报告。迁移工具默认干跑，`--apply` 才动手。
- **不覆盖**：已存在的 PNG 只有在逐像素一致时才复用；不一致则保留原 BMP/raw 并记录失败。
- **去重键**：`(像素 SHA-256, width, height)`；同一目录内只保留第一份 PNG，后续行写该文件名；紧邻的相同帧写 `=prev`。
- **`frames.tsv` 的字节格式**：表头 `CLOCK\tfile\tsha256\twidth\theight\n`；每行 `time\tfile\tsha\tw\th\n`；**只用 LF，绝不写 CRLF**。Windows 上必须用 `open(..., "a", newline="\n")` 或二进制追加；测试断言文件不含 `\r`。
- **logarchive CAS**：共享存储放在 run 所在盘的 `runs/../shared/uuidtext/<sha256>`；run 的 `logarchive/refs.tsv` 每行 `相对路径<TAB>sha256`；路径拒绝绝对路径、`..`、反斜杠；sha256 必须是 64 位小写十六进制；解码用符号链接拼装；缺失哈希必须报错。
- **归档**：移动 run 前，把 refs 需要的哈希从源盘存储复制到目标盘存储并核对；源存储缺失则拒绝移动；目标 store 必须建好并复核已存在的哈希。
- **仓库纪律**：仓库里不放截图、日志或 Apple 二进制；提交按文件名 `git add`，以 solar 身份，**不得有任何 Claude/Anthropic 协作行**。
- **真实 run 走 `r0/runq.sh`**（Windows 检出 `/mnt/c/Users/solar/Desktop/ws/Beringia/r0/runq.sh`），实验记进 `r0/experiments.tsv`；测试命令统一 `python3 -I tests/tools/test_*.py -v`。
- **不用运行中的 P1 验证 harvest**：`scripts/run/p1/run-p1.sh` 不调用 `harvest.sh`；调用它的是 `scripts/run/experiment.sh` 或一个显式包装作业。
- **TDD**：每个代码 Task 先写失败测试，再实现，再跑测试，再提交。

## 4. Review Focus

以下输入/失败模式最容易伤人，每个都在对应 Task 的测试中钉住：

1. **BMP alpha 为 0 或非 255**：转换后 alpha 字节必须原样保留（Task 1）。
2. **raw 的 X 字节不是 255**：不能用现有 RGB/RGBA PNG 代替；RGB 相同也要按 raw 重写 RGBA（Task 2）。
3. **迁移中断后重跑**：不重复删除、不丢文件、空 `frames.tsv`/半行能恢复或停在安全状态（Task 1、5、7）。
4. **同名 PNG 已存在但像素不同**：不覆盖，原 BMP/raw 保留并记录（Task 1、2）。
5. **E: I/O 错误**：该文件停下，连续两次停止整批，原文件不变（Task 2、3 Step 5、4、7）。
6. **解码比较的 `evidence` 绝对路径**：必须归一化后再比较（Task 6、7）。
7. **归档移动后 refs 可解析**：目标盘存储必须已有哈希，且空间检查包含镜像字节（Task 8）。
8. **非相邻重复帧引用更早文件**：`boot_ui_check` 的分类和 stdout 与迁移前一致（Task 3）。
9. **Windows 写 `frames.tsv`**：只能是 LF；在 WSL 侧 `read_frames` 必须能读（Task 1、3）。
10. **`assemble` 的 store 参数**：harvest scratch 与离线验证目录不能靠路径推导（Task 5、6、7）。

---

## Task 1: `tools/archive/shots_to_png.py` — BMP 序列去重 + PNG

**Files:**
- Create: `tools/archive/shots_to_png.py`
- Create: `tests/tools/test_shots_to_png.py`
- Consumes: `tools/debug/shots.py` 的 `bmp_decode`、`png_encode`、`png_write`、`png_read`、`image_read`、`pixel_sha256`、`read_frames`、`LEGACY`

**Interfaces:**
- Produces: `@dataclass BmpSummary(files:int, bmp_bytes:int, distinct:int, png_bytes:int, png_estimate_bytes:int, deleted_bytes:int, failures:list[str])`
- Produces: `def migrate_bmp_dir(directory: pathlib.Path, apply: bool, manifest: list[str] | None = None) -> BmpSummary`
- Produces: `def migrate_bmp_tree(root: pathlib.Path, apply: bool, manifest_path: pathlib.Path | None = None) -> BmpSummary`
- Produces: `def verify_bmp_manifest(root: pathlib.Path, manifest_path: pathlib.Path) -> list[str]`
- Produces: CLI `shots_to_png.py bmp DIR... [--apply] [--manifest FILE]`、`verify-bmp-manifest ROOT MANIFEST`

- [ ] **Step 1: 写失败测试**

在 `tests/tools/test_shots_to_png.py` 写 BMP 辅助函数和测试（`unittest`、`tempfile.TemporaryDirectory`）：

```python
def write_bmp(path, rows, top_down=False):
    """rows: 顶层行在前的 [(r,g,b,a), ...]；32-bpp BI_RGB，默认自下而上。"""
    h, w = len(rows), len(rows[0])
    body = bytearray()
    for row in (rows if top_down else reversed(rows)):
        for r, g, b, a in row:
            body += bytes((b, g, r, a))
    header = struct.pack("<2sIHHI", b"BM", 54 + len(body), 0, 0, 54)
    info = struct.pack("<IiiHHIIiiII", 40, w, -h if top_down else h, 1, 32, 0,
                       len(body), 2835, 2835, 0, 0)
    path.write_bytes(header + info + bytes(body))
```

- `test_bmp_is_lossless_png_and_bmp_deleted`：2×2 BMP，alpha 含 0、128、255；`apply=True`；`summary.files == 1`、BMP 不存在、`shots.png_read` 的 RGBA 等于原像素。
- `test_dry_run_writes_nothing`：`apply=False`；目录内容、mtime 不变，`summary.distinct == 1`、`summary.png_estimate_bytes > 0`。
- `test_adjacent_duplicate_is_prev`：`cap-1000.bmp` 与 `cap-1001.bmp` 相同；`frames.tsv` 第二行 `file` 为 `=prev`；只存在一个 PNG。
- `test_non_adjacent_duplicate_names_the_first_file`：1000/1001/1002，1002 与 1000 相同；第三行 `file` 为 `cap-1000.png`；只存在两个 PNG；`shots.read_frames` 第三帧 `file == "cap-1000.png"` 且 `repeat is False`。
- `test_existing_frames_tsv_is_resumed`：先手工写一行 1000 的 `frames.tsv` 和 PNG，再放 1001 的 BMP；`apply=True` 后只追加 1001。
- `test_empty_or_half_frames_tsv_recovered`：0 字节 `frames.tsv` 视为新文件；最后一行没有换行时截断到最后一个完整行并继续；无法解析时保留 BMP 并报错。
- `test_bad_bmp_is_kept_and_reported`：一个 4 字节非 BMP 文件；`failures` 有 1 项，文件仍在。
- `test_existing_png_with_other_pixels_keeps_the_bmp`：同名 PNG 像素不同；`apply=True` 后 BMP 仍在，`failures` 有 1 项。
- `test_mixed_clocks_refused`：同目录同时有 `cap-1000.bmp` 和 `present-g2000-x.bmp`；`assertRaises(ValueError)`。
- `test_tree_walks_nested_directories`：根目录 `cap-1000.bmp`，`root/viewer/cap-2000.bmp`；`migrate_bmp_tree(root, True)` 后两处各有 PNG 和 `frames.tsv`；`summary.files == 2`。
- `test_frames_tsv_is_lf_only`：迁移后 `frames.tsv` 的字节不含 `\r`。
- `test_manifest_round_trip`：带 `--manifest` 迁移后 `verify_bmp_manifest` 返回空；改坏一张 PNG 后返回 1 项。

- [ ] **Step 2: 运行测试确认失败**

Run: `python3 -I tests/tools/test_shots_to_png.py -v`
Expected: FAIL（模块不存在或 `NameError`）。

- [ ] **Step 3: 实现**

实现 `BmpSummary`、`migrate_bmp_dir`、`migrate_bmp_tree`、`verify_bmp_manifest`：

- `shots` 用 `importlib.util.spec_from_file_location` 从 `Path(__file__).resolve().parents[2] / "tools" / "debug" / "shots.py"` 加载；如果不存在，回退到同目录 `shots.py`。测试文件同样加载。Windows 的 UNC 脚本路径同样可用。
- 写 `frames.tsv` 必须 `open(path, "a", newline="\n")`；表头固定为 `clock\tfile\tsha256\twidth\theight\n`。
- 已有 `frames.tsv`：0 字节视为新文件；最后字节不是 `\n` 时截断到最后一个 `\n`，再 `read_frames`；仍失败则 `ValueError`，保留所有 BMP。已有行的 `file` 必须存在且可 `shots.png_read`；缺失则记失败并停止该目录。
- 列出目录下 `*.bmp`；用 `shots.LEGACY` 判断时钟；两种时钟同时出现则 `ValueError`。
- 已有 `frames.tsv` 的 `by_sha = {(row.sha256,row.width,row.height): row.file for row in rows if row.sha256}`。
- BMP 按名字里的时间排序；已在 `listed` 的条目：若其 PNG 存在且像素一致，`apply=True` 时删 BMP；不一致记录失败。
- 新帧：`w,h,rgba = shots.bmp_decode(data)`；`sha = shots.pixel_sha256(rgba)`；`key=(sha,w,h)`。
  - `key in by_sha` → `file = by_sha[key]`。
  - 否则 `file = bmp.stem + ".png"`；**已存在且 `shots.png_read` 逐字节相等 → 复用；已存在但不同 → 记失败、保留 BMP、不写 PNG、不追加行；不存在 → `shots.png_write(str(path), ...)`**。然后 `by_sha[key] = file`。
- 行写 `f"{time}\t{file}\tsha\t{w}\t{h}\n"`；若当前 `key` 与前一行相同，`file` 写 `=prev`。
- `apply=True`：先写/校验 PNG，再追加 `frames.tsv`，最后用 `shots.png_read` 复核并删除 BMP；删除失败记入 `failures`，但 PNG 和行保留。
- `png_bytes` 为本目录实际 PNG 文件大小之和；`png_estimate_bytes` 为每个不同画面 `len(shots.png_encode(w,h,rgba))` 之和（干跑也有值）。
- `migrate_bmp_tree` 用 `os.walk` 找含 `*.bmp` 的目录，逐个调 `migrate_bmp_dir`，计数相加；`viewer/` 子目录必须处理。`manifest_path` 给定时写 `relpath<TAB>sha<TAB>w<TAB>h`，路径相对 root，**在删除任何 BMP 之前写**。
- `verify_bmp_manifest` 对每行找到对应 PNG（同名或 `frames.tsv` 行），`shots.image_read` 的像素 SHA-256 与尺寸必须与 manifest 一致；返回失败列表。
- `shots.png_write` 只接受字符串路径；工具内部统一 `str(path)`。

- [ ] **Step 4: 运行测试确认通过**

Run: `python3 -I tests/tools/test_shots_to_png.py -v`
Expected: OK。

- [ ] **Step 5: 提交**

```bash
git add tools/archive/shots_to_png.py tests/tools/test_shots_to_png.py
git commit -m "feat(tools): shots_to_png migrates BMP series to deduplicated lossless PNGs"
```

## Task 2: `shots_to_png.py` — 旧 raw 核对与删除

**Files:**
- Modify: `tools/archive/shots_to_png.py`
- Modify: `tests/tools/test_shots_to_png.py`
- Consumes: `tools/debug/shots.py` 的 `rgba_from_bgra`、`png_write`、`image_read`

**Interfaces:**
- Produces: `@dataclass RawSummary(files:int, raw_bytes:int, png_bytes:int, rewritten:int, deleted_bytes:int, failures:list[str])`
- Produces: `def migrate_raw_dir(directory: pathlib.Path, apply: bool, stop_after_io_errors: int | None = None) -> RawSummary`
- Produces: `def migrate_raw_tree(root: pathlib.Path, apply: bool, stop_after_io_errors: int | None = None) -> RawSummary`
- Produces: CLI `shots_to_png.py raw DIR... [--apply] [--stop-after-io-errors N]`

- [ ] **Step 1: 写失败测试**

在 `tests/tools/test_shots_to_png.py` 增加 raw 辅助函数（alpha 由每行像素给出，不再有未使用的参数）：

```python
def write_raw(path, rows):
    h, w = len(rows), len(rows[0])
    stride = w * 4
    body = bytearray()
    for row in rows:
        for r, g, b, a in row:
            body += bytes((b, g, r, a))
    path.with_suffix(".geom").write_text(f"{w} {h} {stride}\n")
    path.write_bytes(bytes(body))
```

- `test_raw_matching_rgba_png_deletes_raw`：raw 与同名 PNG 的 RGBA 完全一致；`apply=True`；raw 消失，PNG 不变。
- `test_raw_opaque_rewrites_png_with_wrong_alpha`：raw alpha 全 255，同名 PNG 是 alpha=7 的 RGBA；`apply=True` 后 PNG 的 alpha 为 255，raw 消失。
- `test_raw_alpha_not_255_rewrites_rgba_png`：raw alpha 为 7；同名 PNG alpha 255；`apply=True` 后 PNG 的 alpha 为 7，raw 消失。
- `test_raw_without_png_writes_png`：只有 raw + geom；生成 PNG，RGBA 与 raw 一致，raw 消失。
- `test_raw_png_rgb_mismatch_keeps_raw`：PNG RGB 不同；raw 仍在，`failures` 有 1 项。
- `test_bad_geom_keeps_raw`：有 `.geom` 但尺寸不符；raw 仍在并记失败；没有 `.geom` 的 raw 跳过且不记失败。
- `test_dry_run_writes_nothing`：`apply=False`；raw 和 PNG 都不变，`png_bytes` 为现有 PNG 之和。
- `test_stop_after_two_io_errors`：mock `os.remove` 连续失败两次，`stop_after_io_errors=2`；第 2 个失败后不再处理第 3 个文件。
- `test_tree_walks_nested_raw`：`root/runs/<id>/e2e/desktop.raw`；`migrate_raw_tree(root, True)` 处理它。
- `test_rgb_png_branch_is_exercised`：手工构造 colour type 2 的 RGB PNG（或用 `test_shots.py` 的旧 fbshot 样本），raw alpha 255，确认走“复用/删除 raw”路径。

- [ ] **Step 2: 运行测试确认失败**

Run: `python3 -I tests/tools/test_shots_to_png.py -v`
Expected: FAIL（`migrate_raw_dir` 不存在）。

- [ ] **Step 3: 实现**

- 找目录下 `*.raw`；没有同名 `.geom` 的 raw 跳过且不计失败（gputrace texture 快照不在本计划）；有 `.geom` 才读出 `w h stride`，格式/尺寸不符才记失败。
- `rgba = shots.rgba_from_bgra(raw, w, h, stride)`（framebuffer raw 是自上而下，`bytes_per_row=stride`、`offset=0`）。
- 已有同名 PNG：`shots.image_read` 的 RGBA 逐字节相等 → 直接删 raw；否则 RGB 相等 → `shots.png_write` 写 RGBA PNG（同路径，覆盖前已核对 RGB），复核后删 raw；否则失败，保留 raw。
- 无 PNG → 写 RGBA PNG，复核后删 raw。
- `png_bytes` 为同名 PNG（现有或新写）大小之和。
- `stop_after_io_errors`：删除/写入失败算一次 I/O 错误；成功一次就清零；达到上限立即停止整批，返回已处理汇总。
- `migrate_raw_tree` 用 `os.walk` 逐个目录调用 `migrate_raw_dir`，汇总；`runs/<id>/e2e` 这类嵌套目录必须处理。
- CLI 增加 `raw` 子命令和 `--stop-after-io-errors`。

- [ ] **Step 4: 运行测试确认通过**

Run: `python3 -I tests/tools/test_shots_to_png.py -v`
Expected: OK。

- [ ] **Step 5: 提交**

```bash
git add tools/archive/shots_to_png.py tests/tools/test_shots_to_png.py
git commit -m "feat(tools): shots_to_png verifies legacy raw and keeps one lossless PNG"
```

## Task 3: 迁移 C: 与 WSL 的存量截图

**Files:** 无仓库改动；结果记录到 `/home/solar/beringia-work/evidence/artifact-dedupe-20261208/`，最终由 Task 9 写进文档。

**Interfaces:**
- Consumes: Task 1、2 的 `bmp` / `raw` / `verify-bmp-manifest` 子命令。

- [ ] **Step 1: 迁移前分类与像素清单**

Run:
```bash
python3 -I tests/gpu/boot_ui_check.py /mnt/c/Users/solar/xnu-work/boot-visual/20261206-144859 > /tmp/boot-ui-before.txt 2>/tmp/boot-ui-before.err
python3 -I tests/gpu/boot_ui_check.py /mnt/c/Users/solar/xnu-work/boot-visual/20261206-144859 --json /tmp/boot-ui-before.json
python3 -I tools/archive/shots_to_png.py bmp /mnt/c/Users/solar/xnu-work/boot-visual --manifest /tmp/boot-visual-before.tsv
python3 -I tools/archive/shots_to_png.py bmp /home/solar/beringia-work/evidence --manifest /tmp/evidence-before.tsv
```
Expected: 保存 stdout（分类转换行）、JSON summary 和每个 BMP 的像素 SHA-256 manifest；失败也原样记录。

- [ ] **Step 2: 干跑并核对数量**

Run（C: 用 Windows 原生 Python；UNC 脚本路径不能导入 `shots.py` 时，把 `tools/archive/shots_to_png.py` 与 `tools/debug/shots.py` **按原目录层级**复制到 `%TEMP%\artifact-dedupe\tools\archive\` 和 `%TEMP%\artifact-dedupe\tools\debug\`，运行副本；脚本的加载器找不到 `parents[2]` 时会回退到同目录 `shots.py`）：
```powershell
python -I "\\wsl.localhost\Ubuntu-24.04\home\solar\wt\gpu-main\tools\archive\shots_to_png.py" bmp "C:\Users\solar\xnu-work\boot-visual" --manifest "%TEMP%\boot-visual-before.tsv"
python -I "\\wsl.localhost\Ubuntu-24.04\home\solar\wt\gpu-main\tools\archive\shots_to_png.py" raw "C:\Users\solar\xnu-work\runs"
```
Run:
```bash
python3 -I tools/archive/shots_to_png.py bmp /home/solar/beringia-work/evidence
python3 -I tools/archive/shots_to_png.py raw /home/solar/beringia-work/evidence
```
Expected: boot-visual 汇总 2,883 个 BMP、约 5,667 MiB、1,630 个不同画面、PNG 估算约 61 MiB、1 个失败；C: run raw 207 个、约 808.6 MiB、9 个需要重写 RGBA；WSL 592 个 BMP、约 1,961 MiB、395 个不同画面、PNG 估算约 28.7 MiB、0 个 raw。

- [ ] **Step 3: 应用并复核**

对上面每条命令加 `--apply`，把每个汇总保存到证据目录。然后：

```bash
python3 -I tools/archive/shots_to_png.py verify-bmp-manifest /mnt/c/Users/solar/xnu-work/boot-visual /tmp/boot-visual-before.tsv
python3 -I tools/archive/shots_to_png.py verify-bmp-manifest /home/solar/beringia-work/evidence /tmp/evidence-before.tsv
python3 -I tests/gpu/boot_ui_check.py /mnt/c/Users/solar/xnu-work/boot-visual/20261206-144859 > /tmp/boot-ui-after.txt 2>/tmp/boot-ui-after.err
grep -rlU $'\r' /mnt/c/Users/solar/xnu-work/boot-visual /home/solar/beringia-work/evidence --include=frames.tsv
```

`verify-bmp-manifest` 必须返回空；`boot_ui_check` 的 stdout 分类行和 JSON summary 字段（`frames`、`first_boot_ms`、`first_desktop_ms`、`longest_blank_s`、`verdict`）与迁移前一致；`grep` 无输出（无 CRLF）。raw 的逐张核对由工具在 `--apply` 内完成；抽查改在 apply 前做（apply 后原 raw 已删）。

- [ ] **Step 4: 记录**

把每个根目录的“迁移前 BMP/raw 数、字节、不同画面数、PNG 实际字节、PNG 估算、删除字节、失败清单”写进 `/home/solar/beringia-work/evidence/artifact-dedupe-20261208/summary.txt`。Task 9 提交。

- [ ] **Step 5: 把 13 个 `boot-visual` 目录搬到 E:**

Run:
```bash
mkdir -p /mnt/e/beringia-archive/boot-visual
rsync -rlt --checksum /mnt/c/Users/solar/xnu-work/boot-visual/ /mnt/e/beringia-archive/boot-visual/
diff -r --no-dereference /mnt/c/Users/solar/xnu-work/boot-visual /mnt/e/beringia-archive/boot-visual
```
Expected: `rsync` 与 `diff` 都退出 0（13 个目录、约 5.6 GiB，PNG/日志/txt 全部一致）。只有在此之后才 `rm -rf /mnt/c/Users/solar/xnu-work/boot-visual`；任一命令非零就保留源目录并报告，不重试删除。E: 规则：`rsync` 单线程逐文件；任何 I/O 错误都保留源并报告。把搬移的字节数写进 summary。

## Task 4: 迁移 E: 归档的 raw

**Files:** 无仓库改动；结果记录到同一证据目录。

- [ ] **Step 1: 干跑（BMP 与 raw）**

Run:
```bash
python3 -I tools/archive/shots_to_png.py bmp /mnt/e/beringia-archive
python3 -I tools/archive/shots_to_png.py raw /mnt/e/beringia-archive --stop-after-io-errors 2
```
Expected: BMP 0 个（实测 E: 没有 BMP）；raw 733 个、约 4.12 GiB；dry-run 不改变任何文件。

- [ ] **Step 2: 应用**

Run:
```bash
python3 -I tools/archive/shots_to_png.py raw /mnt/e/beringia-archive --apply --stop-after-io-errors 2
```
Expected: 逐个文件处理；I/O 错误停该文件，连续两次停止整批并报告。记录实际删除字节和失败清单。

- [ ] **Step 3: 记录**

写进证据目录 `summary.txt`。E: 上的写入规则（一次一个文件、两次 I/O 错误停止）必须在输出里写明。

## Task 5: `tools/archive/logarchive_cas.py` — 按内容存储与拼装

**Files:**
- Create: `tools/archive/logarchive_cas.py`
- Create: `tests/tools/test_logarchive_cas.py`
- Consumes: 无（只用标准库）；`harvest.sh`、`archive_runs.py` 会调用

**Interfaces:**
- Produces: `REFS = "refs.tsv"`
- Produces: `def store_for_runs_root(runs_root: pathlib.Path) -> pathlib.Path`（`runs_root.parent / "shared" / "uuidtext"`）
- Produces: `def sha256_file(path: pathlib.Path) -> str`
- Produces: `@dataclass CasSummary(files:int, total_bytes:int, stored_new_bytes:int, deleted_bytes:int, failures:list[str])`
- Produces: `def store_logarchive(logarchive: pathlib.Path, store: pathlib.Path, apply: bool, stop_after_io_errors: int | None = None) -> CasSummary`
- Produces: `def read_refs(logarchive: pathlib.Path) -> dict[str,str]`
- Produces: `def assemble(logarchive: pathlib.Path, out: pathlib.Path, store: pathlib.Path) -> int`
- Produces: `def migrate_runs(runs_root: pathlib.Path, apply: bool, stop_after_io_errors: int | None = None) -> CasSummary`
- Produces: `def mirror_refs(run_dir: pathlib.Path, src_store: pathlib.Path, dst_store: pathlib.Path) -> int`（返回复制字节数）
- Produces: `def refs_missing_bytes(run_dir: pathlib.Path, src_store: pathlib.Path, dst_store: pathlib.Path) -> int`（不复制，只算目标 store 缺少的字节）
- Produces: CLI `logarchive_cas.py store LOGARCHIVE --store DIR [--apply] [--stop-after-io-errors N]`、`assemble LOGARCHIVE OUT --store DIR`、`migrate RUNS_ROOT [--apply] [--stop-after-io-errors N]`、`mirror RUN_DIR --src-store DIR --dst-store DIR`

- [ ] **Step 1: 写失败测试**

在 `tests/tools/test_logarchive_cas.py` 写：

- `test_store_for_runs_root_c_and_e`：`/mnt/c/Users/solar/xnu-work/runs` → `/mnt/c/Users/solar/xnu-work/shared/uuidtext`；`/mnt/e/beringia-archive/runs` → `/mnt/e/beringia-archive/shared/uuidtext`。
- `test_store_writes_one_copy_for_identical_files`：`logarchive/dsc/a` 与 `logarchive/00/b` 字节相同；`apply=True`；store 只有 1 个文件，两个 refs 行都指向同一 SHA-256，原文件已删。
- `test_dry_run_writes_nothing`：`apply=False`；store 不存在/为空，原文件都在。
- `test_store_merges_existing_refs`：已有 refs 指向 A，磁盘上还有 B；再跑一次后 refs 同时有 A、B，A 的 store 文件仍在。
- `test_assemble_uses_given_store`：手工造 `refs.tsv` + 指定 store 文件 + 一个未迁移的真实文件；`assemble(logarchive, out, store)` 后两者都存在，内容相等，且 ref 是符号链接；换一个错误 store 会抛 `FileNotFoundError`。
- `test_assemble_missing_hash_raises`：删掉 store 文件；`assemble` 抛 `FileNotFoundError`。
- `test_refs_path_traversal_rejected`：`../x`、`/abs`、`a\\b` 行必须 `ValueError`。
- `test_refs_sha_format_rejected`：sha 为 `../../x`、`/abs`、空、非 64 位十六进制必须 `ValueError`。
- `test_migrate_two_runs_shares_identical_files`：两个 run 的 `macos-logs/logarchive` 有相同 dsc 和相同 uuidtext；`migrate_runs` 后 store 只有一份，两个 run 都有 refs。
- `test_migrate_resumes`：已有 refs 的 run 再跑一次，不重复、不丢。
- `test_store_stops_within_run_after_two_io_errors`：同一 run 内 mock `os.remove` 连续失败两次，`stop_after_io_errors=2` 后不再处理第三个文件。
- `test_migrate_stops_after_two_io_errors`：连续两个 run 失败后，第三个 run 不再处理。
- `test_mirror_refs_copies_missing_hashes`：源 store 有、目标 store 没有；`mirror_refs` 建目标目录、复制并核对；源缺失抛错。
- `test_mirror_refs_verifies_existing_destination`：目标 store 已有同名但内容损坏；`mirror_refs` 报错，不静默跳过。

- [ ] **Step 2: 运行测试确认失败**

Run: `python3 -I tests/tools/test_logarchive_cas.py -v`
Expected: FAIL（模块不存在）。

- [ ] **Step 3: 实现**

- `store_logarchive`：开始前读已有 `refs.tsv`（若有），逐个核对 store 哈希，缺失则失败；遍历 `logarchive` 下所有普通文件（跳过 `refs.tsv`）并更新 refs，最终写并集，不丢已有行；相对路径必须是 POSIX 风格且通过 `_safe_rel` 校验；`sha = sha256_file`；store 文件为 `<store>/<sha>`。
  - store 已有：重新哈希核对，不一致则记失败并保留原文件。
  - store 缺失且 `apply`：写 `<sha>.tmp`，复核 SHA-256，`os.replace` 到 `<sha>`。
  - 汇总 refs；`apply` 时用临时文件 + `os.replace` 写 `refs.tsv`（表头 `path\tsha256`）；然后逐个删除已核对的原文件，失败记入 `failures`。
  - `apply=False`：只计算，不写 store/refs，不删。
  - `stop_after_io_errors`：每处理一个文件检查连续失败数；达到上限停止该 run 并返回已有汇总。
- `read_refs`：读表头与行，拒绝重复 path、非法 path、非法 sha（`^[0-9a-f]{64}$`）。
- `assemble(logarchive, out, store)`：创建 `out`，对每个 ref 建父目录并 `os.symlink(store/<sha>, out/<rel>)`；缺失哈希抛 `FileNotFoundError`；再遍历 `logarchive` 下非 `refs.tsv` 的真实文件，`os.symlink(abs_src, out/<rel>)`；同一路径既是 ref 又是真实文件则 `ValueError`。
- `migrate_runs`：`store = store_for_runs_root(runs_root)`；遍历 `runs_root/*/macos-logs/logarchive`；每个 run 调 `store_logarchive(..., stop_after_io_errors=...)`；I/O 失败计数，连续达到 `stop_after_io_errors` 停止；汇总。
- `mirror_refs`：读 `run_dir/macos-logs/logarchive/refs.tsv`；`dst_store.mkdir(parents=True, exist_ok=True)`；对每个 sha，若目标 store 缺失，从源 store 复制并核对；目标已有则重新哈希核对，不一致报错；源缺失抛 `FileNotFoundError`；返回复制字节数。
- `refs_missing_bytes`：同一 refs 扫描，但不复制，返回目标 store 缺少的字节总和（目标已有则复核哈希）。

- [ ] **Step 4: 运行测试确认通过**

Run: `python3 -I tests/tools/test_logarchive_cas.py -v`
Expected: OK。

- [ ] **Step 5: 提交**

```bash
git add tools/archive/logarchive_cas.py tests/tools/test_logarchive_cas.py
git commit -m "feat(tools): logarchive_cas stores a log archive by content and assembles it from refs"
```

## Task 6: `harvest.sh` 生产端接入 CAS

**Files:**
- Modify: `tools/debug/harvest.sh`
- Modify: `tests/tools/test_logarchive_cas.py`（如已有重复测试则只保留一个）
- Consumes: Task 5 的 `store_logarchive`、`assemble`

- [ ] **Step 1: 写失败测试（能自动化的部分）**

- `test_store_for_runs_root` 已在 Task 5；保留一个即可。
- `harvest.sh` 的集成用 Step 4 的带 harvest 的真实 run 验证；不写假 image 测试。

- [ ] **Step 2: 修改 `harvest.sh`**

在 `copy private/var/db/uuidtext` 和 `copy private/var/db/diagnostics` 之后：

1. `chown -R "$owner:" "$scratch"`（把现有的 chown 提前到这里）。
2. `runs=$(dirname "$(dirname "$out")")`；`store=$(dirname "$runs")/shared/uuidtext`（`$out` 是 `<runs>/<id>/macos-logs`；不是这个布局就报错退出）。
3. `runuser -u "$owner" -- python3 -I "$BERINGIA_ROOT/tools/archive/logarchive_cas.py" store "$scratch/logarchive" --store "$store" --apply`；失败时**先把 `$scratch/.` 复制到 `$out/`**（保留原始 logarchive），再 `log` 并 `exit 1`；成功时把汇总写到 `$out/harvest-cas.txt`。
4. 建 `decoded=$(mktemp -d "$BERINGIA_WORK/tmp/harvest-decoded.XXXXXX")`，立即 `chown "$owner:" "$decoded"`，trap 清理；`runuser -u "$owner" -- python3 -I ... assemble "$scratch/logarchive" "$decoded" --store "$store"`。没有 `$BERINGIA_UNIFIEDLOG` 时跳过 assemble/decode，但 store 仍执行。
5. 解码器的 `-i` 改为 `"$decoded"`；输出仍写 `$scratch/unifiedlog.jsonl`。
6. 解码后删 `$decoded`，再 `cp -r --preserve=timestamps "$scratch/." "$out/"`；`logarchive` 里只留 `refs.tsv`。

- [ ] **Step 3: 跑一个现有 run 的离线集成验证**

用 run `20261208-000931` 的 `logarchive` 副本（不要动原 run）：

```bash
rm -rf /tmp/cas-test && mkdir -p /tmp/cas-test
cp -a /mnt/c/Users/solar/xnu-work/runs/20261208-000931/macos-logs/logarchive /tmp/cas-test/logarchive
python3 -I tools/archive/logarchive_cas.py store /tmp/cas-test/logarchive --store /tmp/cas-test/store --apply
python3 -I tools/archive/logarchive_cas.py assemble /tmp/cas-test/logarchive /tmp/cas-test/decoded --store /tmp/cas-test/store
. scripts/lib/env.sh
"$BERINGIA_UNIFIEDLOG" -m log-archive -i /tmp/cas-test/decoded -o /tmp/cas-test/out.jsonl
zcat /mnt/c/Users/solar/xnu-work/runs/20261208-000931/macos-logs/unifiedlog.jsonl.gz > /tmp/cas-test/orig.jsonl
sed 's|/tmp/cas-test/decoded|LOGR|g' /tmp/cas-test/out.jsonl | sha256sum
sed 's|/home/solar/beringia-work/tmp/harvest[^/]*/logarchive|LOGR|g' /tmp/cas-test/orig.jsonl | sha256sum
```

Expected: 两者 SHA-256 相同；行数 622,456。说明：原始文件的 `evidence` 路径来自当时的 harvest 临时目录，正则只替换它。

- [ ] **Step 4: 真实 run 验证**

用 runq 提交一次**会调用 harvest 的**短实验：`scripts/run/experiment.sh`（它在 `:181` 调用 `tools/debug/harvest.sh`），或参照 `r0/scratchpad/sdd/…/t9/p1-job.sh` 的包装在 P1 后显式调用 `harvest.sh`。不要只跑 `scripts/run/p1/run-p1.sh`，它不调用 harvest。Expected: run 正常到桌面并有序关机；`macos-logs/logarchive/refs.tsv` 存在；`shared/uuidtext` 有 dsc；`unifiedlog.jsonl.gz` 能解码；`macos-logs/harvest-cas.txt` 有 CAS 汇总。

- [ ] **Step 5: 提交**

```bash
git add tools/debug/harvest.sh
git commit -m "feat(harvest): the unified log archive is stored by content and assembled from refs"
```

## Task 7: 迁移已有 `logarchive`

**Files:** 无仓库改动；记录到证据目录。

- [ ] **Step 1: C: 干跑**

Run:
```bash
python3 -I tools/archive/logarchive_cas.py migrate /mnt/c/Users/solar/xnu-work/runs
```
Expected: 30 个 run、30 份 dsc、23,550 个非 dsc 文件、总约 6,690 MiB；store 唯一内容约 714 MiB；可删约 5,976 MiB；不改变文件。

- [ ] **Step 2: C: 应用并验证一个 run**

Run:
```bash
python3 -I tools/archive/logarchive_cas.py migrate /mnt/c/Users/solar/xnu-work/runs --apply
python3 -I tools/archive/logarchive_cas.py assemble /mnt/c/Users/solar/xnu-work/runs/20261208-000931/macos-logs/logarchive /tmp/cas-verify --store /mnt/c/Users/solar/xnu-work/shared/uuidtext
. scripts/lib/env.sh
"$BERINGIA_UNIFIEDLOG" -m log-archive -i /tmp/cas-verify -o /tmp/cas-verify.jsonl
```
`refs.tsv` 应有 893 条数据行（加表头 894 行）；解码行数和归一化 SHA-256 与迁移前一致。

- [ ] **Step 3: E: 干跑与应用**

Run:
```bash
python3 -I tools/archive/logarchive_cas.py migrate /mnt/e/beringia-archive/runs --stop-after-io-errors 2
python3 -I tools/archive/logarchive_cas.py migrate /mnt/e/beringia-archive/runs --apply --stop-after-io-errors 2
```
Expected: 169 份 dsc、约 25.97 GiB；store 在 `/mnt/e/beringia-archive/shared/uuidtext`；按 E: 规则逐个文件，I/O 错误停该文件，连续两次停止整批并报告。

- [ ] **Step 4: 记录**

把 C:/E: 的 run 数、文件数、总字节、store 唯一内容字节、本次新写入字节、删除字节、失败清单写进证据目录 `summary.txt`。

## Task 8: 归档移动与 refs

**Files:**
- Modify: `tools/archive/logarchive_cas.py`（`mirror_refs` 已在 Task 5）
- Modify: `tools/docs/archive_runs.py`
- Modify: `tests/tools/test_archive_runs.py`
- Modify: `tests/tools/test_logarchive_cas.py`

**Interfaces:**
- Consumes: `mirror_refs(run_dir, src_store, dst_store) -> int`（返回复制字节数）、`refs_missing_bytes(run_dir, src_store, dst_store) -> int`
- Produces: `move_run` 在复制前计算镜像字节并计入空间检查，再调用镜像；源存储缺失时抛 `MoveError`，不移动。

- [ ] **Step 1: 写失败测试**

在 `tests/tools/test_archive_runs.py` 增加：

- `test_move_run_mirrors_refs_to_dest_store`：临时 run 树含 `macos-logs/logarchive/refs.tsv`，源 store 有哈希；调用 `move_run`；目标 store 有同一哈希；run 已移动。
- `test_move_run_refuses_when_ref_missing`：refs 的哈希在源 store 不存在；`MoveError`；源 run 仍在。
- `test_move_run_without_refs_is_unchanged`：没有 `refs.tsv` 的 run 照原样移动。
- `test_move_run_counts_mirrored_bytes`：`refs_missing_bytes` 计入 `free < size + missing + RESERVE` 检查；空间不足时移动前失败，且目标 store 不新增文件。

- [ ] **Step 2: 运行测试确认失败**

Run: `python3 -I tests/tools/test_archive_runs.py -v`
Expected: FAIL（`move_run` 未镜像）。

- [ ] **Step 3: 实现**

`archive_runs.py` 的 `move_run(runs_dir, dest, run_id)` 在 `_copy_tree` 之前：

```python
src_store = logarchive_cas.store_for_runs_root(Path(runs_dir))
dst_store = logarchive_cas.store_for_runs_root(Path(dest))
mirror_bytes = logarchive_cas.refs_missing_bytes(Path(runs_dir) / run_id, src_store, dst_store)
# free = _free_bytes(dest)
# if free < size + mirror_bytes + RESERVE: raise MoveError
logarchive_cas.mirror_refs(Path(runs_dir) / run_id, src_store, dst_store)
```

`archive_runs.py` 顶部另加 `from pathlib import Path`，并用 `importlib.util.spec_from_file_location("logarchive_cas", Path(__file__).resolve().parents[1] / "archive" / "logarchive_cas.py")` 加载模块（仓库没有包结构，不依赖 `sys.path`）。空间检查改为 `free < size + mirror_bytes + RESERVE`；`mirror_refs` 抛 `FileNotFoundError` 时转换为 `MoveError`，不复制、不删源。`--dest` 必须是 runs 根目录（例如 `/mnt/e/beringia-archive/runs`）；不是时在 `move_run` 前报错。

- [ ] **Step 4: 运行测试确认通过**

Run: `python3 -I tests/tools/test_archive_runs.py -v`
Expected: OK。

- [ ] **Step 5: 真实移动验证**

选一个不受保护、已有 refs 的旧 run（先看 `archive_runs.py --dry-run` 的计划），执行 `--apply` 把它从 C: 移到 `/mnt/e/beringia-archive/runs`；移动后：

```bash
python3 -I tools/archive/logarchive_cas.py assemble /mnt/e/beringia-archive/runs/<id>/macos-logs/logarchive /tmp/moved-verify --store /mnt/e/beringia-archive/shared/uuidtext
```
Expected: assemble 成功，解码行数和归一化 SHA-256 与移动前一致；`refs.tsv` 未改。

- [ ] **Step 6: 提交**

```bash
git add tools/archive/logarchive_cas.py tools/docs/archive_runs.py tests/tools/test_archive_runs.py tests/tools/test_logarchive_cas.py
git commit -m "fix(archive): a moved run's refs are mirrored to the target store"
```

## Task 9: 文档、记录与台账

**Files:**
- Modify: `docs/usage.md`
- Modify: `docs/debugging.md`
- Modify: `tools/README.md`
- Modify: `docs/research/2026-12-07-cleanup-record.md`
- Modify: `docs/superpowers/plans/INDEX.md`

- [ ] **Step 1: 更新文档与截图引用**

- `docs/usage.md`：截图是 8-bit RGBA 无损 PNG，`frames.tsv` 的列和 `=prev`/更早文件名的含义；`shots_to_png.py bmp|raw|verify-bmp-manifest` 的用法；`logarchive/refs.tsv` 和 `logarchive_cas.py store|assemble --store`。
- `docs/debugging.md`：迁移过的 run 如何解码（先 `assemble --store` 到临时目录，再把 `unifiedlog_iterator -i` 指向它）；缺失哈希的报错；`evidence` 字段是装配目录的绝对路径。
- `tools/README.md`：列出 `tools/archive/shots_to_png.py`、`tools/archive/logarchive_cas.py`。
- `docs/research/2026-12-07-cleanup-record.md`：新增一节，写 C:/WSL/E: 每处的迁移前字节、删除字节、PNG 字节、失败清单；记录 §2 的两个范围决定（按目录去重、gputrace raw 排除）及理由；引用证据目录。
- `docs/superpowers/plans/INDEX.md`：`2026-12-07-artifact-dedupe.md` 改为 done，附本计划各 Task 的提交 sha 和证据位置；把本计划 `2026-12-08-artifact-dedupe-completion.md` 也登记进台账。
- 处理具体截图文件名引用：
```bash
git grep -n -E '\.bmp|\.raw' -- README.md ROADMAP.md docs tools/*/README.md tests/README.md
```
非 `docs/research/` 的引用改成 `.png` 或 `frames.tsv` 的引用；`docs/research/` 的历史记录保留原文件名并注明“已迁移为 PNG / 目录已移到 E:”。13 个 `boot-visual` 目录的新位置是 `/mnt/e/beringia-archive/boot-visual/`。

- [ ] **Step 2: 检查引用**

Run:
```bash
python3 -I tools/docs/check_evidence.py --repo /home/solar/wt/gpu-main \
  --runs /mnt/c/Users/solar/xnu-work/runs \
  $(git ls-files '*.md' '*.html')
```
Expected: 本计划新增引用为 0；若历史基线不是 0，先保存迁移前输出，再 diff 两份输出，不要求历史遗留为 0。

- [ ] **Step 3: 提交**

```bash
git add docs/usage.md docs/debugging.md tools/README.md docs/research/2026-12-07-cleanup-record.md docs/superpowers/plans/INDEX.md README.md ROADMAP.md
git commit -m "docs: artifact dedupe is complete; formats, refs and bytes freed"
```

---

## 5. 完成后验收

- `python3 -I tests/tools/test_shots_to_png.py -v`、`test_logarchive_cas.py`、`test_archive_runs.py` 全绿。
- C: `boot-visual` 的 2,883 张 BMP 中 2,882 张转为 PNG 并删除，1 张无法解析保留并记录失败；PNG 总量约 61 MiB；`frames.tsv` 可读且只有 LF，`boot_ui_check` 的 stdout 分类和 JSON summary 与迁移前一致。
- C: run 旧 raw 从 207 降到 0（9 个 alpha 非 255 已写成 RGBA PNG）；E: raw 从 733 降到 0 或按 I/O 规则停在可解释的位置。
- 13 个 `boot-visual` 目录已在 `/mnt/e/beringia-archive/boot-visual/`，C: 源目录已删且 `diff` 曾为 0。
- C: 30 个 run 的 `logarchive` 只有 `refs.tsv`；store 唯一内容约 714 MiB；E: 169 份 dsc 只剩一份。
- 一个带 harvest 的新 run 产出 refs，store 有 dsc，`unifiedlog.jsonl.gz` 可解码。
- 归档移动 C:→E: 后 `assemble --store` 能找到所有哈希，解码一致。
- `check_evidence.py` 无本计划新增的 DANGLING。
