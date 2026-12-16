<!-- SPDX-License-Identifier: GPL-2.0-only -->
# VAIL 能力复核：is_vail_supported 与 ShareWithHost 的原始证据 Implementation Plan
**状态：** superseded，由 [2026-12-09-display-frame-rate.md](2026-12-09-display-frame-rate.md) 接手（证据见 [INDEX.md](INDEX.md)）
> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用可以复跑的工具，加上保存下来的原始输出，重新判定本机 host 是否支持 VAIL 对象共享。判定依据有两条：一是 `is_vail_supported` 能力位，二是 `LX_DXSHAREOBJECTWITHHOST` 的实际返回。据此确定 144hz 计划里 Z0 的状态。

**Architecture:**
- **偏移**：不靠人眼读源码，而是用 pahole 从运行中内核的 BTF 里读，再和解码器里写死的常量对比。
- **探针**：b4 文档里那段 bpftrace 程序只存在于文档中，把它落成仓库里的工具。新探针输出被捕获回复的原始前 16 字节，`vail_probe.py` 由原始字节独立解码，并与打印出来的各位交叉校验。
- **抓取**：按 b4 文档记录过、能成功的 PCI/VMBus 有序重绑抓一次。
- **功能复测**：再跑一次 `vail-share`，抓 dmesg 原始行。
- **结论**：按事先写好的判读表下结论。

**Tech Stack:** bpftrace v0.20.2、pahole、Python 3 标准库和 unittest（本机没有 pytest）、`tools/winview/build-vail.sh` 构建的 `vail-share`。

**Spec:** 没有单独的 spec。依据是下面的“依据”一节，以及 `docs/research/2026-12-06-b4-capability-probe.md`（只作为待复核的说法）。

## 依据（已核实）

1. **内核与源码**。
   - 运行中的内核是 `6.18.58.1-microsoft-standard-WSL2`，`.wslconfig:2` 指向 `C:\Users\solar\wsl-x86\bzImage`。
   - 匹配的源码树是 `/home/solar/w/src/wsl-kernel`：tag `linux-msft-wsl-6.18.58.1`，已构建，带 `vmlinux` 和 `Module.symvers`。
   - 调查 agent 比对过 sha256，bzImage 与该树一致；Task 1 会重新比对一次。
   - dxgkrnl 是内建的（`CONFIG_DXGKRNL=y`），`/dev/dxg` 存在；`CONFIG_KPROBES`、`CONFIG_DEBUG_INFO_BTF` 都是 y；bpftrace 和 pahole 已装。
2. **结构布局**。
   - 见 `drivers/hv/dxgkrnl/dxgvmbus.h:313-330` 的 `dxgkvmb_command_getinternaladapterinfo_return`。
   - 开头的 `dxgk_device_types` 由 19 个 1-bit 的 u32 字段组成（`dxgkrnl.h:60-80`），只占 4 字节；后面是 `driver_store_copy_mode` 和 `driver_ddi_version`。
   - 因此 +12 处那个字的位依次是：bit0 `secure_virtual_machine`、bit1 `virtual_machine_reset`、bit2 `is_vail_supported`、bit3 `hw_sch_enabled`、bit4 `hw_sch_capable`、bit5 `va_backed_vm`、bit6 `async_msg_enabled`。
   - 以上是读源码得到的，Task 1 用 BTF 再证一次。
3. **为什么必须重建适配器**。这条回复只在适配器启动时请求一次（`dxgadapter.c:48`，到 `dxgvmbus.c:1291-1325`）。dxgkrnl 只保留其中的 luid、描述和 `async_msg_enabled`，能力位直接丢弃。所以运行中要读到它，只能在重建适配器时用 kprobe 抓。`result` 是 `dxgvmb_send_sync_msg` 的 arg3（`dxgvmbus.c:427-431`）。
4. **b4 文档的现状**。
   - `:20-58`：有序重绑步骤和 bpftrace 程序。程序没有存成文件，方法经源码核对是对的。
   - 结论只有 `:12` 一行：`vail_supported=0 va_backed=1 async_msg=1 hw_sch=1`，没有任何原始输出。
   - `:86-90` 的 `types = 0x000c03` 和适配器描述，文中引用的程序根本打印不出来，没有证据。
   - 文档记录过一次 PCI-only 解绑与 WSL VM 重启同时发生。
5. **`tools/debug/vail_probe.py` 只是个解析器**：取日志中第一个 `vail_supported=([01])`，打印 `VAIL_SUPPORTED=0|1|unknown`，找到时退出码 0，否则 1。仓库里没有任何代码产生这一行。`tests/tools/test_vail_probe.py` 只测了构造出来的字符串。
6. **ShareWithHost**。
   - `docs/research/2026-12-04-high-refresh.md:613-634` 记录 `vail-share` 的 heap 和 fence 都失败，dmesg 为 `Host failed to share object with host: -22 c0000001`。
   - 这句文案确实出自 `dxgvmbus.c:1219`；原始 dmesg 没有存档，所以只算文档说法。
   - 成功时句柄写入 `d3dkmt_shareobjectwithhost.object_vail_nt_handle`（`dxgvmbus.c:1223`，`d3dkmthk.h:1660-1665`）。
7. **Z0 的地位**。`docs/superpowers/plans/2026-12-06-144hz-readback-zerocopy.md:38` 标的是“未知，待 E4”，b4 文档的 Decision 却已经宣布关闭。依赖这个位的只有该计划的 Task 4（E4）；Z1 不依赖（调查 agent 的结论，`:7,38-42`）。

## Global Constraints

- **提交**：本地 commit，不 push。以 solar 用户执行 git；提交信息沿用 `type(scope): …` 风格。
- **重绑时机**：只在 runq 空闲（`/home/solar/beringia-work/runq/running/` 为空）、没有 `beringia-gpud` 进程、没有 beringia 模块加载的时候重绑 GPU。重绑可能导致 WSL VM 重启；WSL 重启不用事先请示，但事后要报告。
- **不写死设备标识**：PCI 地址和 VMBus 实例 ID 运行时从 `/sys/bus/pci/drivers/dxgkrnl/` 和 `/sys/bus/vmbus/drivers/dxgkrnl/` 读取。上次是 `fb06:00:00.0`，现在是 `1955:00:00.0`，每次启动都可能变。
- **原始输出的去处**：存到 `/home/solar/beringia-work/evidence/vail-<YYYYmmdd-HHMMSS>/`，不进 git。研究文档逐字引用其中的行。
- **禁止事项**：不改 `.wslconfig`，不重编 WSL 内核。b4 文档里没有原始证据的数值，即 `types = 0x000c03` 和适配器描述，不得再引用。

## Review Focus

1. **重绑后 GPU 没有回来**（`/dev/dxg` 消失，或 `vulkaninfo --summary` 里不再有 dzn 设备）。抓取脚本必须判为失败，并打印手工恢复的顺序，不能静默通过。由 Task 2 的事后检查覆盖。
2. **重绑过程中探针没抓到**。必须输出“未捕获”，不能当成 0。由 Task 1 的 `test_not_captured` 覆盖。
3. **打印的位和原始字节不一致**（bpftrace 的格式写错了）。必须报错，退出码 2。由 Task 1 的 `test_mismatch_flagged` 覆盖。
4. **回复太短或调用失败**。旧版 vmbus 下 `result_size` 会减去一个 winluid（`dxgvmbus.c:1307-1308`）；另外 `retval < 0` 时缓冲区无效。这两种情况都必须判为未知。由 Task 1 的 `test_failed_call` 和 `test_short_result` 覆盖。
5. **有别的进程开着 `/dev/dxg`**（WSLg 或残留的测试程序）时去重绑。必须拒绝执行。由 Task 2 的 `--dry-run` 测试覆盖：在有占用者时期望拒绝。

---

### Task 1: 可复跑的探针与交叉校验解码器

**Files:**
- Create: `tools/debug/vail-probe.bt`
- Modify: `tools/debug/vail_probe.py`
- Modify: `tests/tools/test_vail_probe.py`

**Interfaces:**
- Produces:
  - **探针输出行**，格式固定：
    - `vail_probe: armed`（BEGIN 时打印）；
    - 捕获时：`vail_probe: ret=%d size=%u w0=%08x w1=%08x w2=%08x w3=%08x vail_supported=%d va_backed=%d async_msg=%d hw_sch=%d`；
    - `vail_probe: done=%d`（END 时打印）。
  - **`vail_probe.decode(text) -> dict`**，返回的键有：
    - `status`：取值为 `captured`、`not-captured`、`failed`、`short`、`mismatch`、`no-raw` 之一；
    - `vail_supported`：0、1 或 None；
    - `w3`：int 或 None。
  - **CLI**：`python3 -I tools/debug/vail_probe.py --log FILE`。打印 `VAIL_SUPPORTED=0|1|unknown`、`VAIL_STATUS=<status>`、`VAIL_W3=0x%08x|none`。退出码：`captured` 为 0，`mismatch` 为 2，其他为 1。
  - **保留 `extract(text)`**，供旧调用方使用。

- [x] **Step 1: 用 BTF 核对偏移** — `912e6b8`
  - 运行（root）：`pahole -F btf -C dxgkvmb_command_getinternaladapterinfo_return /sys/kernel/btf/vmlinux`。
  - 如果 BTF 里没有这个类型，就改用 `pahole -C dxgkvmb_command_getinternaladapterinfo_return /home/solar/w/src/wsl-kernel/vmlinux`，并先确认 `sha256sum /mnt/c/Users/solar/wsl-x86/bzImage /home/solar/w/src/wsl-kernel/arch/x86/boot/bzImage` 两个值相同。
  - 预期：`is_vail_supported` 所在行的偏移注释是字节 12、位 2，即 `/* 12: 2 4 */` 这种形式；`va_backed_vm` 是 12:5，`async_msg_enabled` 是 12:6，`hw_sch_enabled` 是 12:3。
  - 把输出存成证据目录下的 `pahole.txt`。只要和这里不一致，就停下来报告，不要继续。

- [x] **Step 2: 先写测试**。在 `tests/tools/test_vail_probe.py` 中新增下面这些测试，现有的 `test_extract` 保留： — `912e6b8`

```python
CAP = "vail_probe: ret=0 size=%d w0=00000c03 w1=00000000 w2=00000000 w3=%s vail_supported=%d va_backed=%d async_msg=%d hw_sch=%d\n"

def test_decode_from_raw_word(self):       # w3=0x64: bits 2,5,6
    d = decode("vail_probe: armed\n" + CAP % (1028, "00000064", 1, 1, 1, 0) + "vail_probe: done=1\n")
    self.assertEqual((d["status"], d["vail_supported"], d["w3"]), ("captured", 1, 0x64))
def test_zero_bit(self):                    # w3=0x68: bits 3,5,6
    d = decode(CAP % (1028, "00000068", 0, 1, 1, 1))
    self.assertEqual((d["status"], d["vail_supported"]), ("captured", 0))
def test_mismatch_flagged(self):            # printed bit disagrees with w3
    self.assertEqual(decode(CAP % (1028, "00000060", 1, 1, 1, 0))["status"], "mismatch")
def test_failed_call(self):
    d = decode(CAP.replace("ret=0", "ret=-22") % (1028, "00000064", 1, 1, 1, 0))
    self.assertEqual((d["status"], d["vail_supported"]), ("failed", None))
def test_short_result(self):
    self.assertEqual(decode(CAP % (12, "00000064", 1, 1, 1, 0))["status"], "short")
def test_not_captured(self):
    d = decode("vail_probe: armed\nvail_probe: done=0\n")
    self.assertEqual((d["status"], d["vail_supported"]), ("not-captured", None))
def test_legacy_line_is_not_evidence(self): # the b4 doc's line, no raw words
    d = decode("vail_probe: vail_supported=0 va_backed=1 async_msg=1 hw_sch=1\n")
    self.assertEqual((d["status"], d["vail_supported"]), ("no-raw", None))
def test_cli_exit_codes(self):              # via main(["--log", tmpfile]): 0 / 2 / 1
    ...  # one temp file each for the captured, mismatch and not-captured texts; assert 0, 2, 1
```

  - 上面 `w0=00000c03` 只是测试夹具里的任意值，不是证据。

- [x] **Step 3: 运行，确认失败** — `912e6b8`
  - 命令：`cd /home/solar/wt/gpu-main && python3 tests/tools/test_vail_probe.py -v`
  - 预期：报 `ImportError`，因为还没有 `decode`。

- [x] **Step 4: 在 `tools/debug/vail_probe.py` 实现 `decode(text) -> dict`，并更新 `main`** — `912e6b8`
  - 判定顺序：
    1. 找最后一条捕获行；
    2. `ret < 0` → `failed`；
    3. `size < 16` → `short`；
    4. 从 `w3` 取出 bit 2、5、6、3，和打印出来的四个值逐一比对，任何一个不一致 → `mismatch`；
    5. 没有捕获行、但有旧式的 `vail_supported=` 行 → `no-raw`；
    6. 什么都没有 → `not-captured`。
  - 只用标准库。

- [x] **Step 5: 写 `tools/debug/vail-probe.bt`** — `912e6b8`
  - 以 b4 文档 `:44-58` 的程序为底，改动三处：
    - BEGIN 打印 `vail_probe: armed`；
    - kprobe 在 `dxgvmb_send_sync_msg` 上（armed 时）同时保存 arg3 和 arg4，arg4 是 `result_size`；
    - kretprobe 打印 `retval`、size，以及 `*(uint32*)($p+0)`、`+4`、`+8`、`+12` 四个字，格式按 Interfaces 里的定义。
  - END 打印 `vail_probe: done=%d`（`@done`）。
  - 静态检查：`bpftrace -d /dev/null tools/debug/vail-probe.bt >/dev/null` 不报语法错误。如果这个版本不支持 `-d`，就改用 `bpftrace --dry-run`。

- [x] **Step 6: 运行，确认通过**：`python3 tests/tools/test_vail_probe.py -v`，预期全部 OK。 — `912e6b8`

- [x] **Step 7: Commit** — `912e6b8`

```bash
git add tools/debug/vail-probe.bt tools/debug/vail_probe.py tests/tools/test_vail_probe.py
git commit -m "feat(debug): a saved, re-runnable VAIL capability probe whose decoder cross-checks the raw reply"
```

### Task 2: 有序重绑抓取脚本

**Files:**
- Create: `tools/debug/vail-capture.sh`

**Interfaces:**
- Consumes：Task 1 的 `tools/debug/vail-probe.bt`、`tools/debug/vail_probe.py`。
- Produces：`tools/debug/vail-capture.sh [--dry-run] [--out DIR]`，以 root 运行。
  - 实际执行时，默认输出目录是 `/home/solar/beringia-work/evidence/vail-<ts>/`，里面有 `probe.log`、`dmesg.txt`、`steps.txt`、`post.txt`。
  - 退出码沿用 `vail_probe.py`；前置检查不通过时退出 3。

- [x] **Step 1: 写 `--dry-run`** — `42c1ddf`
  - **前置检查**：
    - runq 的 `running/` 为空；
    - `pgrep -x beringia-gpud` 为空；
    - `lsmod | grep -c '^beringia'` 为 0；
    - 除本脚本以外，没有进程打开 `/dev/dxg`（`fuser /dev/dxg` 或查 `/proc/*/fd`）。
    - 任何一项不满足：打印 `vail-capture: refused: <原因>`，退出 3。
  - **发现设备**：
    - PCI 地址取 `/sys/bus/pci/drivers/dxgkrnl/` 下匹配 `^[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-9]$` 的项；
    - VMBus 实例取 `/sys/bus/vmbus/drivers/dxgkrnl/` 下的 UUID 项；
    - 两者都必须恰好一个，否则拒绝执行。
  - **dry-run 输出**：按 b4 文档的顺序打印四行 `would write <id> > <path>`：unbind PCI、unbind VMBus、bind PCI、bind VMBus。打印完退出 0。

- [x] **Step 2: 验证 dry-run** — `42c1ddf`
  - 运行 `tools/debug/vail-capture.sh --dry-run`。
  - 预期：恰好四行 `would write`，顺序是 PCI unbind → VMBus unbind → PCI bind → VMBus bind，PCI 地址与 `ls /sys/bus/pci/drivers/dxgkrnl/` 一致。
  - 再开一个持有 `/dev/dxg` 的进程，比如 `exec 9</dev/dxg; sleep 60 &`，重跑一次，预期输出 `refused` 并退出 3。

- [x] **Step 3: 实现实际执行** — `42c1ddf`
  1. 往 `/dev/kmsg` 写一个标记；
  2. 后台启动 `bpftrace tools/debug/vail-probe.bt > probe.log`，等它打出 `vail_probe: armed`，最多等 30 s；
  3. 按顺序写那四个 sysfs 文件，每步之间 `sleep 2`，每步写入 `steps.txt`，带时间戳；
  4. 最多等 10 s，看 `probe.log` 里有没有捕获行；
  5. 用 SIGINT 结束 bpftrace，让它打出 `done=`；
  6. 把标记之后的 dmesg 存进 `dmesg.txt`；
  7. 事后检查写进 `post.txt`：`ls -l /dev/dxg`、`vulkaninfo --summary 2>&1 | head -40`，并且必须能看到 dzn 设备；
  8. 最后跑 `python3 -I tools/debug/vail_probe.py --log probe.log`，以它的退出码退出。
  - 事后检查失败时，打印 `vail-capture: the GPU did not come back`，同时打印按什么顺序手工恢复，并以 4 退出。

- [x] **Step 4: Commit** — `42c1ddf`

```bash
git add tools/debug/vail-capture.sh
git commit -m "feat(debug): capture the internal-adapter-info reply by an ordered dxgkrnl rebind, with pre- and post-checks"
```

### Task 3: 抓取与 ShareWithHost 复测（产出证据，不改代码）

**Files:**
- 证据：`/home/solar/beringia-work/evidence/vail-<ts>/`（不进 git）

**Interfaces:**
- Consumes：Task 2 的脚本；`tools/winview/build-vail.sh` 构建出的 `vail-share`（输出目录以脚本里的 `$out` 为准）。

- [ ] **Step 1: 抓能力位**
  - 2026-12-09 没做成：脚本的前置检查不通过（WSLg 的 Xwayland 开着 `/dev/dxg`）。由 [2026-12-09-display-frame-rate.md](2026-12-09-display-frame-rate.md) 的 Task 12 接手。
  - 确认 runq 空闲后，以 root 运行 `tools/debug/vail-capture.sh`。
  - 预期：退出码 0，输出 `VAIL_STATUS=captured`，并给出 `VAIL_SUPPORTED` 和 `VAIL_W3`。
  - 如果 WSL VM 在过程中重启，在 `steps.txt` 的最后一步旁注明，并在报告里写出来。之后最多重试一次，因为 b4 文档说有序重绑一次就成功了。

- [x] **Step 2: ShareWithHost 复测** — `4000672`
  - 构建：`tools/winview/build-vail.sh`。
  - 往 `/dev/kmsg` 写一个标记，然后运行 `vail-share`，把它的 stdout 和 stderr 存成证据目录下的 `share.txt`。
  - 取标记之后的 dmesg 中含 `share object with host` 的行，存成 `share-dmesg.txt`。
  - 预期两种结果之一：
    - 一行 `Host failed to share object with host: <ret> <status>`，原样记录；
    - 或者 `vail-share` 打印出一个非零的 64 位句柄，记为成功。

### Task 4: 判定并修正文档

**Files:**
- Create: `docs/research/2026-12-06-vail-recheck.md`
- Modify: `docs/research/2026-12-06-b4-capability-probe.md`：在文件开头加一段复核说明，并删掉或标注 `:86-90` 的无证据数值
- Modify: `docs/superpowers/plans/2026-12-06-144hz-readback-zerocopy.md:38`：更新 Z0 那一行的状态，并引用新文档

- [x] **Step 1: 按判读表下结论**。判读表是事先写好的；表里没有的组合一律记为“未判定”。 — `4000672`（第 4 行：未捕获）

| BTF 偏移 | 捕获的 w3 bit 2 | ShareWithHost | 判读 | Z0 |
|---|---|---|---|---|
| 12:2 | 0 | 失败 `0xc0000001` | host 不提供 VAIL 对象共享（已核实） | 本机关闭 |
| 12:2 | 1 | 失败 | 能力位在，但请求被拒：对象类型或参数有问题 | 重开，另写计划，先查 `vail_share.cpp` 里对象的创建参数 |
| 12:2 | 1 | 成功（句柄非零） | 可用 | 重开，另写实现计划 |
| 12:2 | 未捕获 | 任意 | 能力位仍然未知 | 只按 ShareWithHost 的结果陈述，Z0 记“未知” |
| 不是 12:2 | — | — | 解码常量错了 | 回到 Task 1 |

- [x] **Step 2: 写 `docs/research/2026-12-06-vail-recheck.md`** — `4000672`
  - 内容：`pahole.txt`、`probe.log`、`share-dmesg.txt` 中原样引用的行，证据目录路径，命中判读表的哪一行，以及下一步。
  - 没有原始行支撑的内容一律不写。

- [x] **Step 3: 修正 b4 文档和 144hz 计划第 38 行** — `4000672`
  - 只改状态，并引用新文档，不重写别的内容。

- [x] **Step 4: Commit** — `4000672`

```bash
git add docs/research/2026-12-06-vail-recheck.md docs/research/2026-12-06-b4-capability-probe.md docs/superpowers/plans/2026-12-06-144hz-readback-zerocopy.md
git commit -m "docs: the VAIL capability re-check with saved raw evidence; Z0's status follows it"
```
