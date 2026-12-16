<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 显示流畅度：从显示路径验收测试的帧率到 Route C 验收线 Implementation Plan

**状态：** active（证据见 [INDEX.md](INDEX.md)）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让托管 macOS 的桌面在 1280×800 下稳定达到 Route C 的验收线（55 帧/秒持续 60 s，`tests/gpu/route-c-e2e.py:409`），每一步都修在原因上，并且每一步都有测试或显示路径验收测试的数字。

**Architecture:** 显示路径是三段：guest 里的 Metal 插件（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm`）把 Metal 调用经环送给主机；主机的 `beringia-gpud`（`gpu/remote/gpud.c` 加 xnulinux 的 `server.c`）经 metal2vulkan 和 Mesa dzn 在 D3D12 上执行；显示用的画面由主机读回成 memfd 交给 viewer。Task 1–4 修掉了三个根因（见 Spec）；剩下的开销都在“guest 等主机”和“把像素、缓冲区在两边之间拷来拷去”上，Task 7–9 各针对其中一种拷贝。

**Tech Stack:** Objective-C++（插件）、C（gpud、xnulinux 补丁 `gpu/dxg/patches/xnulinux/`）、Mesa dzn 补丁（`gpu/dxg/patches/mesa/`）、bash/Python（测试与显示路径验收测试汇总）。

**Spec:** 研究记录 [../../research/2026-12-09-display-frame-rate.md](../../research/2026-12-09-display-frame-rate.md)（三个根因、每一步的显示路径验收测试数字、第 6 节“还剩什么”）。用户 2026-12-08 的要求：把问题根治，不打补丁；根治完更新文档，移除过时信息。

本计划取代 [2026-12-06-readback-cost-runs.md](2026-12-06-readback-cost-runs.md)（它的 T3–T8、T10–T13 没有做；其中“daemon 读回异步化”由这里的 Task 2 完成，“B7 事务门”和“Z1 直写”并入 Task 7、8 的设计）和 [2026-12-06-vail-recheck.md](2026-12-06-vail-recheck.md)（它的 T3、T4 由这里的 Task 12 记录结果）。

## Global Constraints

- **先测量、后修改、再测量**：每个 Task 先有一个会失败的测试或一个指名的计数，改完用同一个测试或同一次显示路径验收测试的同一个计数验证。数字连同 run id 写进研究记录。
- 修在原因上。不加开关去绕过，不调超时，不为了数字关掉功能。
- 每一帧都必须显示：任何一步之后，显示路径验收测试的 `gpud.log` 最后一条 `FRAME` 行必须是 `unknown=0 dropped=0`，`FUSED`/`UPLOAD` 的 `ack_fail` 必须是 0。
- 单次显示路径验收测试的帧率起伏约 ±15%（run `20261209-115515` 对 `20261209-120701`，同样的代码路径，阶段 A 是 26.8 对 34.3）。小于它的差别跑 3 次再下结论。
- 涉及 Metal 语义时写明依据（Apple 的文档约定或逆向的 file:line）；涉及 dxgkrnl 的读 `/home/solar/w/src/wsl-kernel`；涉及 metal2vulkan、xnulinux 的读 `$BERINGIA_WORK/gpu/dzn/xnulinux`。不猜。
- xnulinux 和 Mesa 的改动一律是 `gpu/dxg/patches/` 下的补丁文件，仓库里不放第三方源码。
- run 走 `r0/runq.sh`；实验记进 `r0/experiments.tsv`。提交按文件名，**不得有任何 Claude/Anthropic 协作行**。

## Review Focus

1. **另一个进程或 CPU 路径改了表面**：共用远端纹理之后，seed 变了仍然必须上传一次。Task 5 的用例 (b)。
2. **视图的像素格式与用途**：`gSurfaceRoots` 只在形状、用途、格式都能服务时才共用；不符时必须退回各自的远端纹理而不是出错。Task 5 的用例 (d)。
3. **表面 id 被新表面重用**：纹理持有它的表面，所以表项存活期间 id 不会被重用；表项失效后不得再被命中。Task 5 的用例 (e)。
4. **读回线程与纹理释放的先后**：显示读回在自己的线程上，纹理句柄没有引用计数（补丁 0008 的说明）。Task 7 动这段代码时要先补上这个用例。
5. **没有捕获时的帧率**：显示路径验收测试的两段测量都带着窗口捕获，它占 WindowServer 主线程约四分之一。Task 13 要有一段不带捕获的测量。

---

### Task 1: dzn 跨命令缓冲保留上传缓冲 — done

- [x] 失败的测试：`gpu/remote/scripts/test-alloc-churn.sh`（稳态的 `LX_DXCREATEALLOCATION` 次数，上限 60）— `6c4708f`
- [x] `gpu/dxg/patches/mesa/0001-dzn-keep-upload-buffers-across-command-buffers.patch` — `6c4708f`
- [x] 显示路径验收测试：run `20261209-104235`，19.8 / 23.0 帧/秒（基线 run `20261209-101249` 是 13.4 / 14.8）

### Task 2: 显示读回移出服务循环；可显示的 IOSurface 一律走 fused 操作 — done

- [x] 失败的测试：`gpu/remote/test/display_readback.c` 的 offload 用例，`test-loopback.sh` 的 `display-readback-offload` — `9d4f21e`
- [x] `gpu/dxg/patches/xnulinux/0008-xnu-m2v-remote-display-readback-on-a-thread.patch`，`gpu/remote/gpud.c` 的登记排队 — `9d4f21e`
- [x] 插件去掉 `XCM_DISPLAY_FUSED_DEFAULT` 开关 — `b4f09f9`
- [x] 显示路径验收测试：run `20261209-112111`，主机循环占用 123.1 s → 54.5 s

### Task 3: 读者用的就是写者渲染进去的远端纹理时，不等也不上传 — done

- [x] `xcmSettleIOSurfaceWriter`、`XcmSurfaceSync`、计数 `writer_same` — `ded2e1d`、`a8e51cb`
- [x] 显示路径验收测试：run `20261209-113240`，25.0 / 32.1 帧/秒，`writer_wait` 21,630 → 3,033 次
- 没有先写失败的单元测试：guest 里没有能跑这段逻辑的测试（Task 5 补）。当时的“红”是 run `20261209-112111` 的 `writer_wait` 计数和 WindowServer 的采样。

### Task 4: 一个进程里每个（IOSurface，plane）只有一个远端纹理 — done

- [x] `gSurfaceRoots`、`xcmNewSharedSurfaceTexture`、计数 `surface_shared` / `surface_new` — `c540029`
- [x] `XCM PERF buffers`（缓冲区的存储模式、`didModifyRange:`、哈希与发送的字节数）— `5ff25be`
- [x] 显示路径验收测试：run `20261209-115515`，26.8 / 36.8 帧/秒，`writer_wait` 0 次；run `20261209-120701`，34.3 / 37.8

### Task 5: guest 里的 IOSurface 纹理测试

Task 3、4 的逻辑现在只有显示路径验收测试能测到。

**Files:**
- Modify: `tools/macos/metaltest.m`（新增 `--iosurface`）
- Modify: `tests/gpu/joint.sh`（在已有的 metaltest 调用里加上它，并检查它的结果行）

**Interfaces:**
- Produces：`metaltest --iosurface` 打印 `metaltest: iosurface <用例> -> ok|FAIL`，每个用例一行，任何一个 FAIL 时退出码 3（沿用 `metaltest.m:9` 的约定）。

- [ ] **Step 1: 写用例**（64×64 的 BGRA8 IOSurface，`IOSurfaceCreate`）
  - (a) 纹理 A 渲染一个纯色进表面；不等完成，用同一表面上新建的纹理 B 采样并渲染进一个普通纹理，读回：是那个颜色。
  - (b) 用 `IOSurfaceLock`/`Unlock` 以 CPU 把表面写成另一种颜色；再用 B 采样：是新颜色。
  - (c) A 再渲染一次并 `waitUntilCompleted`；之后表面的内存（`IOSurfaceLock` 只读）是渲染的颜色。
  - (d) 表面上再建一个 `BGRA8Unorm_sRGB` 的纹理和一个只有 `ShaderRead` 用途的纹理：都能用，采样结果与 (c) 一致。
  - (e) 释放这个表面上的所有纹理和表面本身，新建一个表面（内容不同）并在其上建纹理采样：是新表面的内容。
- [ ] **Step 2: 在修复前的插件上运行，确认 (a) 慢或者不等价的地方被测到**：用 `b4f09f9` 的 bundle 跑，记录 (a) 的耗时和 `XCM PERF writer_wait` 的次数；在 main 上 `writer_wait` 为 0。
- [ ] **Step 3: 接进 `tests/gpu/joint.sh`**，运行，五行都是 ok。
- [ ] **Step 4: Commit**（`test(tools/macos): metaltest --iosurface …`）

### Task 6: 去掉显示画面的旧登记路径

fused 的读回和上传成为唯一路径之后，旧路径只剩“fused 失败时的退路”和两个实验开关。

**Files:**
- Modify: `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm`（`registerDisplayImage:`，以及两处 fused 失败后的退路）
- Modify: `gpu/remote/gpud.c`（`display_register_impl`、`BERINGIA_DISPLAY_REG` 分支、`BERINGIA_DISPLAY_GUEST` 的 `display_guest_image`）
- Modify: `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h`（`xm2v_texture_display_register` 的声明与说明）
- Modify: `gpu/remote/README.md`、`gpu/dxg/README.md` 里提到它们的段落

- [ ] **Step 1: 数一数退路走了多少次。** 在 fused 失败的两处各加一个 `XCM PERF` 计数，跑一次显示路径验收测试。预期 0 次（run `20261209-115515` 的 `ack_fail=0`、`get_bytes` 120 次是别的调用者）。
- [ ] **Step 2: 决定。** 0 次：删掉退路、`xm2v_texture_display_register` 和两个环境变量，fused 失败时记一条错误日志并让这一帧按“没有画面”处理（`FRAME` 行的 `unknown` 会计数）。不是 0 次：先查失败原因，本 Task 停在这里。
- [ ] **Step 3: `test-loopback.sh` 全部通过**（去掉只测旧路径的用例），显示路径验收测试一次，`unknown=0`。
- [ ] **Step 4: 文档里删掉对应段落。Commit。**

### Task 7: scanout 的读回不占 WindowServer 主线程那么久

依据：研究记录第 6 节第 1 项（742 / 1,909 个样本）。

- [ ] **Step 1: 复用显示画面的 memfd。** 先核实“新 memfd 的缺页清零”这个推断：`perf record` 服务进程的读回线程（或在 `gpud_display_acquire` 两侧计时），写进研究记录。成立再做：`gpud.c` 里每个环留一个按大小分的空闲 memfd 池，画面被新的取代、且 viewer 已经放下它之后回池。要先读 `gpud.c` 的 `display_image_put` 和 viewer 一侧映射的生命周期，把“viewer 放下”这件事的信号找出来写明 file:line；找不到可靠信号就不做池，改为预先 `fallocate` 加 `MAP_POPULATE` 并测一次。
- [ ] **Step 2: 主机在命令缓冲完成时就开始读回。** 现在是 guest 等到完成、再发读回请求、再等。改成提交时由 guest 说明“完成后读回这些纹理”，主机完成即读，应答合并。协议改动写成 xnulinux 补丁 0009，先写 `test/display_readback.c` 的用例（一个提交加读回只有一次往返）。
- [ ] **Step 3: 显示路径验收测试 三次**，比较 `wait_explicit` 和 `flush_iosurfaces` 的均值与 WindowServer 采样里 `RunFullDisplayPipe` 的样本数。

### Task 8: 只在表面的内存真有读者时才读回（设计先行）

依据：研究记录第 6 节第 2 项。每帧 4–5 次整幅读回，显示只需要其中一次。

- [ ] **Step 1: 弄清每个被读回的表面是什么、谁读它的内存。** 用插件的 flush trace（`XNU_CPU_METAL_FLUSH_TRACE`，`XnuCpuMetalPlugin.mm:281`，每个被读回的表面一行，带 sid），对照 WindowServer 采样，列出一帧里被读回的每个表面（run `20261209-105252` 时是 sid 1、3、4、5，各 4,096,000 字节）：它是合成目的、scanout 还是捕获表面；同进程里有没有 CPU 读者（`IOSurfaceLock` 的调用者）；有没有交给别的进程（mach port）。读 SkyLight / CoreDisplay 的反编译确认，写明 file:line。
- [ ] **Step 2: 写设计**（研究记录新的一节）：读回从“每次完成都做”改成“有人要读内存时才做”需要什么信号、信号从哪里来、拿不到信号时怎么保证正确。没有可靠信号就写明不可行并关闭本 Task；不做“猜它没人读”的版本。
- [ ] **Step 3: 按设计另立实现步骤。**

### Task 9: 缓冲区不再靠提交时的哈希同步（设计先行）

依据：研究记录第 6 节第 3 项（每次提交约 4.4 MB 的哈希，在提交线程上；188 / 1,909 个样本）。

- [ ] **Step 1: 按存储模式分开计数。** xnulinux 补丁：`client.c` 的 `xr_sync_buffer` 把哈希的字节数按 Shared / Managed 分开累计，插件的 `XCM PERF buffers` 行带上。跑一次显示路径验收测试。
- [ ] **Step 2a（Managed 占多数时）：** `xm2v_buffer_did_modify_range` 记下脏页，Managed 缓冲区在提交时只发这些页、不做全量哈希（Metal 对 Managed 存储的约定：CPU 改了之后必须调 `didModifyRange:`）。先写 `gpu/remote/test/` 下的用例：Managed 缓冲区改了并通知的页到达主机，没改的页不产生哈希字节。
- [ ] **Step 2b（Shared 占多数时，目前的推断）：** 设计主机直接读 guest 缓冲区页的方案（接 `docs/research/2026-12-06-zero-copy-protocol.md`）：页怎么登记给主机、主机在执行前怎么取到最新内容、guest 释放缓冲区时怎么收回。写成研究记录的一节，再立实现步骤。
- [ ] **Step 3: 显示路径验收测试 三次**，比较 `XCM PERF buffers` 的 `hashed` 和采样里 `xr_xm2v_command_buffer_commit` 的样本数。

### Task 10: 窗口捕获的目的纹理

依据：研究记录第 6 节第 5 项（`surface_new` 约每个捕获帧 2 个，各带一次整幅上传）。只影响有捕获的场景（显示路径验收测试的测量、录屏、屏幕共享）。

- [ ] **Step 1: 分原因计数。** `xcmNewSharedSurfaceTexture` 返回 nil 的每个原因各一个计数（没有存活的持有者、形状、用途、格式、建视图失败），跑一次显示路径验收测试。
- [ ] **Step 2: 按原因修。** 没有存活的持有者：让表面的远端纹理活得和表面一样久需要知道表面何时销毁，先读 IOSurface 的逆向找可用的通知，写明 file:line；找不到就不做。用途或格式不符：看 WindowServer 实际请求的组合，决定持有者按哪个并集创建，并在 Task 5 的 (d) 里加上那个组合。
- [ ] **Step 3: 显示路径验收测试 三次**，比较 `display_upload` 的次数。

### Task 11: 主机每个 pass 的开销

依据：研究记录第 6 节第 4 项（`render_encoder_end` 每次约 110 µs，每帧约 22 次；`draw_indexed` 每次约 44 µs）。主机循环现在不是瓶颈（约 25% 忙），排在 Task 7–9 之后。

- [ ] **Step 1: `perf record -g` 服务线程 20 s**（显示路径验收测试进行到 150 s、窗口动画在跑的时候），按符号列出 `render_encoder_end` 和 `draw_indexed` 的时间去向，写进研究记录。
- [ ] **Step 2: 按去向立修复步骤**（在 metal2vulkan 还是 dzn，各自写成补丁）。

### Task 12: VAIL 能力位 — 已抓到：0

- [x] ShareWithHost 复测并留下原始行：`docs/research/2026-12-06-vail-recheck.md`（证据目录 `/home/solar/beringia-work/evidence/vail-20261209-121522/`） — `4000672`
- [x] 修正 `docs/research/2026-12-06-b4-capability-probe.md` 和 `2026-12-06-144hz-readback-zerocopy.md` 里没有原始证据的陈述 — `4000672`
- [x] 抓能力位：用户 2026-12-12 同意临时关掉 WSLg；以 root 运行 `tools/debug/vail-capture.sh`，主机答复 `vail_supported=0`（证据目录 `/home/solar/beringia-work/evidence/vail-20261212-032715/`），结果已补进上面的研究记录；`.wslconfig` 已还原 — `f589b35`

### Task 13: 验收

- [ ] **Step 1: 不带捕获的一段测量。** `tests/acceptance/display-acceptance.sh` 加一段 60 s：红窗口动画照常，不启动 capture-probe，帧率取 viewer 的帧数和 `FRAME` 行的 `sent` 之差。写进 `summary.txt` 的新字段 `nocapture_fps=`。
- [ ] **Step 2: `tests/gpu/route-c-e2e.py`** 的帧率项（`:409`）通过，连续 3 次。
- [ ] **Step 3: 更新 `docs/current-issues.md` 的这一行**（达到则删除该行，并在 ROADMAP 里记里程碑）。
