<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 显示流畅度：P1 帧率低的三个根因与修复（2026-12-09）

状态：三个根因都已定位、修复并合入 main（提交见各节）；P1 的窗口捕获帧率从 13.4 / 14.8 升到 26.8 / 36.8 帧/秒（下一次 run 是 34.3 / 37.8），主机 viewer 从 14.8 升到 31.4–34.7 帧/秒。离 Route C 的验收线（55 帧/秒，`tests/gpu/route-c-e2e.py:409`）还有距离，剩下的开销在第 6 节，逐项带证据；计划 [../superpowers/plans/2026-12-09-display-frame-rate.md](../superpowers/plans/2026-12-09-display-frame-rate.md) 接手。

本记录取代下列文档里关于“每帧读回成本”的判读（它们的测量保留作历史）：`docs/research/2026-12-06-p1-present-root-cause.md`、`docs/research/2026-12-06-p1-gpu-attribution.md`。那两份把慢归到“每帧 5–9 次同步完成、每次读回 8.3–9.0 ms”，没有解释读回为什么这么慢、为什么这么多；下面三节是原因。

## 1. 测量方法

- 入口：`scripts/run/p1/run-p1.sh`，预热过的 golden 镜像，4 个托管 CPU，`beringia_metal=2`（远端 Metal 设备，主机侧 Mesa dzn 走 D3D12，RTX 3060 Ti），`beringia_present=2`，1280×800（一个 BGRA 表面 4,096,000 字节）。每个 run 两段各 60 s 的窗口捕获（capture-probe，阶段 A、B），`summary.txt` 里的 `avg_fps` 是捕获帧率。
- guest 侧：插件的 `XCM PERF` 直方图（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:233` 起的各类；每 15 s 一行，P1 收进 `xcm-perf.log`），以及对 WindowServer 的 `sample`（`windowserver-sample.txt`，1 ms 一个样本）。
- 主机侧：`beringia-gpud` 服务进程按操作统计的循环时间（“host loop time”，xnulinux 补丁 0007）、`FRAME` 行（每个 PRESENT 是否配到了画面）、`FUSED`/`UPLOAD` 的应答计数；需要时对服务进程做 `strace -c` 和 gdb 采样。
- 每一步都是“改一处、跑一次 P1”。run 的原始输出在 `/home/solar/beringia-work/p1/evidence-<run id>/`。

## 2. 结果

| P1 run | main | 这一步改了什么 | 捕获 A / B（帧/秒） | viewer（帧/秒） | guest PRESENT 数 | 主机循环占用 |
|---|---|---|---|---|---|---|
| `20261209-101249` | `9f96d1d` | 基线 | 13.4 / 14.8 | 14.8 | 3,926 | 166.2 s |
| `20261209-104235` | `6c4708f` | 修复 1：dzn 保留上传缓冲 | 19.8 / 23.0 | 21.8 | 5,958 | 123.1 s |
| `20261209-112111` | `b4f09f9` | 修复 2：显示读回移出服务循环 | 16.8 / 23.8 | 22.0 | 5,975 | 54.5 s |
| `20261209-113240` | `ded2e1d` | 修复 3a：同一远端纹理上的读者不等写者 | 25.0 / 32.1 | 31.4 | 8,913 | 66.1 s |
| `20261209-115515` | `c540029` | 修复 3b：一个 IOSurface 一个远端纹理 | 26.8 / 36.8 | 31.4 | 8,688 | 66.9 s |
| `20261209-120701` | `5ff25be` | 只加了缓冲区计数（第 6 节第 3 项） | 34.3 / 37.8 | 34.7 | 10,000 | 73.4 s |

- 每个 run 的最后一条 `FRAME` 行都是 `unknown=0 dropped=0`：guest 提交的每一帧都配到了画面并显示。例：run `20261209-115515` 的 `gpud.log` 末行 `sent=8682 answers=8682 shown=8682 unknown=0 dropped=0`。
- “主机循环占用”是服务循环在约 285 s 的 run 里忙着的总时间。修复 2 之后它只占 19%–23%，帧率却没有跟着升：瓶颈从主机换到了 guest（第 5 节）。
- 最后两行的代码路径相同，阶段 A 却差了 28%（26.8 对 34.3）：单次 run 的帧率有这么大的起伏，小于它的差别要多跑几次才能下结论。
- `docs/current-issues.md` 原来记的 6.8 / 12.6 帧/秒是 2026-12-06 的 run `20261206-025613`；它和这里的基线之间还隔着别的改动（预热镜像等），不能全算在这三个修复上。

## 3. 根因 1：dzn 每个命令缓冲新建、销毁一个 4 MiB 的 D3D12 上传缓冲

- 现象（run `20261209-101249`，按操作统计）：`render_encoder_new` 每次 357.4 µs（85,007 次，30.4 s），`render_encoder_draw_indexed_primitives` 每次 268.5 µs（154,684 次，41.5 s），`render_encoder_end` 每次 274.2 µs。画一个三角形列表不该要四分之一毫秒。
- 原因：Mesa dzn 的 `dzn_cmd_buffer_alloc_internal_buf`（`src/microsoft/vulkan/dzn_cmd_buffer.c`，Mesa 26.3.1）给每个命令缓冲新建一个 4 MiB 的上传缓冲，命令缓冲 reset 或销毁时释放，源码里留着一句 `TODO: Return resources to the pool`。metal2vulkan 给每个渲染 pass 用一个 Vulkan 命令缓冲，所以这是每秒约 330 次的 D3D12 资源创建和销毁；每次创建在 WSL 里是 dxgkrnl 的约 9 次 ioctl 往返（`LX_DXCREATEALLOCATION` 等，`include/uapi/misc/d3dkmthk.h:1751`，WSL 内核源码）。
- 修复（`6c4708f`）：`gpu/dxg/patches/mesa/0001-dzn-keep-upload-buffers-across-command-buffers.patch`。设备上留一个空闲链表（最多 32 个默认大小的上传缓冲），命令缓冲 reset/销毁时把缓冲还回去，分配时先取链表里的。
- 验证：
  - `gpu/remote/scripts/test-alloc-churn.sh`：在 strace 下数基准程序稳态阶段的 `LX_DXCREATEALLOCATION`，补丁前整个基准 1,454 次，补丁后稳态 6 次（上限 60）。
  - P1 run `20261209-104235`：`render_encoder_new` 35.9 µs，`draw_indexed` 41.9 µs，`render_encoder_end` 111.6 µs；捕获帧率 19.8 / 23.0。
  - 修复之后对服务进程再做一次 `strace`（作业 `display-prof2`，约 16 s，证据目录 `/home/solar/beringia-work/evidence/display-20261209-114028-run-prof2/`）：10,945 次 ioctl，共 0.46 s；分配的创建/销毁 52 轮。

## 4. 根因 2：显示用的画面在服务循环里同步读回

- 现象（run `20261209-104235`）：主机循环 123.1 s 里有 78.2 s 是 `texture_display_register`（36,738 次，每次 2.13 ms）：把纹理整幅读回、放进一个 memfd、登记成可显示的画面。它在服务循环里做，期间这个连接上的所有其它请求都排在后面。
- 同一件事的另一条路（“fused” 读回，一次请求同时登记画面并把变化的字节送回 guest）当时只在实验变体里，也是在循环里做：run `20261209-105252`，`texture_display_readback` 39,545 次，每次 2.50 ms，共 99.1 s，循环占用反而升到 146.3 s。
- 修复（`9d4f21e`、`b4f09f9`）：
  - `gpu/dxg/patches/xnulinux/0008-xnu-m2v-remote-display-readback-on-a-thread.patch`：读回在自己的线程上做，服务循环只负责交接；`gpu/remote/gpud.c:969` 的 `bgr_gpud_image_register_sync` 让并发的登记排队。
  - 插件对可显示的 IOSurface 一律用 fused 的读回和上传（`XnuCpuMetalPlugin.mm:735`、`:792`），不再有编译开关；旧的 `get_bytes` 加登记只在 fused 操作失败时作退路。
- 验证：
  - `gpu/remote/test/display_readback.c` 的 offload 用例（`gpu/remote/scripts/test-loopback.sh` 里的 `display-readback-offload`）：一个 4096×4096 的读回进行期间，每 0.5 ms 发一个轻请求，最慢的不得超过 5 ms。修复前 3 次都失败（36.1–45.7 ms），修复后 3 次都通过。
  - P1 run `20261209-112111`：循环占用 54.5 s，`loop_busy` 平均 0.73 ms；`FUSED ack_ok=28441 ack_fail=0`。

## 5. 根因 3：同一个 IOSurface 在进程里有好几个远端纹理，靠表面的内存互相同步

修复 2 之后主机循环有八成时间在等 guest（作业 `display-gdb2`，证据目录 `/home/solar/beringia-work/evidence/display-20261209-114707-run-gdb2/`：服务线程 30 个 gdb 样本里 20 个在 `poll`）。对 WindowServer 主线程采样（run `20261209-105252`，2,063 个样本）：约 1,300 个落在 `-[XcmTexture syncFromIOSurfaceIfNeeded]`，而真正做合成的 `render_update` 只有 166 个。

- 插件的模型（来自上游 xnulinux 的 CPU Metal 插件）：每次 `newTextureWithDescriptor:iosurface:plane:` 都建一个自己的远端纹理；同一表面上的几个纹理之间只靠表面的内存联系。于是：
  - 命令缓冲渲染进表面上的纹理 A，完成后把结果整幅读回到表面的内存；
  - 之后任何纹理 B 被采样、被当作 Load 附件或被拷贝之前，先等 A 的命令缓冲完成并读回（一次往返加一次整幅读回），再比较表面的 seed，不同就把整个表面上传进 B。
- WindowServer 一帧里这样做好几次：CoreDisplay 的显示管线把合成器刚渲染的表面作为 Load 附件和采样源；窗口捕获每次为源和目的各建一个新纹理。这些都在主线程上。
- Metal 的语义是“表面就是存储”：同一表面上的纹理是同一块像素的几个名字。所以修复是让远端一侧也如此。
  - 修复 3a（`ded2e1d`）：`xcmSettleIOSurfaceWriter`（`XnuCpuMetalPlugin.mm:640`）。读者用的远端纹理就是写者渲染进去的那个时，不等也不上传：daemon 按提交顺序执行命令，和 GPU 一样。纹理和它的视图共用一份同步状态 `XcmSurfaceSync`（`:533`）；原来视图各存一份 seed，纹理每渲染一帧视图就发现“过期”，把刚由这个远端纹理产生的内容再整幅上传一遍。写者已经读回时也不再发一次等待请求。
  - 修复 3b（`c540029`）：`gSurfaceRoots`（`:3135`）按（表面 id，plane）记住持有远端纹理的那个纹理；之后的 `newTextureWithDescriptor:iosurface:plane:` 在形状、用途、像素格式都能由它服务时，返回它的一个视图（`xcmNewSharedSurfaceTexture`，`:3143`）。
- 验证：
  - run `20261209-113240`（3a）：`writer_wait` 从 21,630 次（平均 6.71 ms）降到 3,033 次；`wait_explicit` 从 27,342 次降到 11,501 次；捕获 25.0 / 32.1，viewer 31.4。
  - run `20261209-115515`（3b）：`writer_wait` 0 次，`writer_same` 33,748 次；`surface_shared` 3,834、`surface_new` 7,748；捕获 26.8 / 36.8；`gpud.log` 里没有错误行，`FUSED`/`UPLOAD` 的 `ack_fail` 都是 0。
- 没有做的：guest 里没有覆盖这段逻辑的单元测试（`tools/macos/metaltest.m` 没有 IOSurface 用例），目前只有 P1 是它的测试。计划里有补这个用例的任务。

## 6. 还剩什么

修复 3b 之后 WindowServer 主线程的 1,909 个样本（run `20261209-115515` 的 `windowserver-sample.txt`）：

| 去处 | 样本 | 说明 |
|---|---|---|
| CoreDisplay `RunFullDisplayPipe` 里的两处 `waitUntilCompleted` | 742 | 一处 312 个是等主机把这一帧执行完；另一处 339 个是把 scanout 表面读回（203 个等主机读回，89 个等异步线程正在做的同一次读回） |
| `capture_stream_update`（P1 探针的窗口捕获） | 464 | 约 300 个是新建纹理时的整幅上传（`surface_new` 7,748，约每个捕获帧 2 个）。没有捕获时这一项不存在 |
| `render_update`（合成） | 273 | 其中 188 个在 `xr_xm2v_command_buffer_commit` 自身：提交时对命令缓冲引用的每个缓冲区逐页算哈希找变化（xnulinux 的 xnu-m2v-remote `client.c:775` 调的 `xr_sync_buffer`，`didModifyRange` 在 `client.c:369` 是空操作） |
| 空闲 | 约 300 | |

逐项：

1. **CoreDisplay 的显式等待。** 每帧一次“等主机执行完”加一次“scanout 读回”，都在主线程。主机的读回每次 2.96 ms（`fused_readback`，run `20261209-115515`）。目的内存有影响：run `20261209-104235` 里同样大小的表面，读进 malloc 的内存平均 1.054 ms（`host readback`，28,803 次），读进每次新建的 memfd 平均 1.997 ms（`host register_readback`，35,409 次）；差的约 0.9 ms 推断是新 memfd 的缺页清零，未核实。
2. **每帧 4–5 次整幅读回，只有一次是显示需要的。** `display_fused` 41,436 次对 8,688 帧。合成的中间表面也被读回到 guest 内存，而它们的读者在同一进程里用的就是同一个远端纹理。要不要读回取决于有没有人从表面的内存读（另一个进程，或 CPU 路径），插件目前无从得知。主机每 10 s 读回 6,170 MB，其中 1,058 MB 是变化的字节，经 2 MB 的环送回 guest（主机一侧等环腾出空间的睡眠 22,094 次；这期间排在后面的应答也在等）。
3. **提交时的缓冲区哈希。** 设备报告 `hasUnifiedMemory` 为 YES（`XnuCpuMetalPlugin.mm:2846`），客户端因而用 Shared 存储、不调 `didModifyRange`，传输层只能靠哈希找变化。run `20261209-120701` 里 WindowServer 的最后一条 `XCM PERF buffers`（`xcm-perf.log`）：累计建了 11 个 Shared 缓冲区共 31 MB、112 个 Managed 共 4 MB；传输层累计哈希 210,895 MB，真正变了、送出去的只有 342 MB；`didModifyRange:` 被调 18,775 次，共 331 MB。主机收到 48,234 次提交，平均每次提交哈希约 4.4 MB，比所有 Managed 缓冲区加起来还多，所以主要是几个大的 Shared 缓冲区在每次提交时被整个重算（这是推断：还没有按存储模式分开计数）。Shared 存储按 Metal 的约定不需要通知，只认 `didModifyRange:` 免不掉这笔哈希；根治是让主机直接读 guest 的缓冲区页，不经 guest 比较和发送（`docs/research/2026-12-06-zero-copy-protocol.md` 的方向）。
4. **主机每帧约 7.5 ms 的串行工作**（66.9 s / 8,688 帧）：`render_encoder_end` 113.8 µs × 21.7 次，`draw_indexed` 44.6 µs × 39.5 次，`render_encoder_new` 34.3 µs × 21.7 次。`render_encoder_end` 里具体做了什么未核实。
5. **窗口捕获的目的纹理**每次新建并上传旧内容；原因（表面上没有存活的纹理，还是形状/用途不符）还没有按原因分开计数。
6. **VAIL / 主机与 guest 共享 GPU 对象**：2026-12-09 复测，主机仍以 `0xc0000001` 拒绝 `ShareWithHost`；能力位没能抓到。见 [2026-12-06-vail-recheck.md](2026-12-06-vail-recheck.md)。

## 7. 复现

```bash
# 主机侧的两个回归测试（不需要 guest）
BERINGIA_GPUD_OUT=/home/solar/beringia-work/wt/gpu-main/gpud-out bash gpu/remote/scripts/build.sh
BENCH_N=2000 BENCH_IDLE=11 bash gpu/remote/scripts/test-loopback.sh     # 含 display-readback-offload
bash gpu/remote/scripts/test-alloc-churn.sh                              # 稳态的 D3D12 分配次数
# 端到端：P1（走 run 队列），然后读 summary.txt、xcm-perf.log、gpud.log、windowserver-sample.txt
```

## 8. 2026-12-21 收口：Route C ≥ 55 fps 达标（连续 3 次 PASS）

在 2026-12-09 三项根因修复（~35 fps 基线）基础上，本轮按计划逐项消除了第 6 节列出的主要剩余瓶颈：

1. **预分配 memfd 表面池 + 线程池化（主机侧 `crates/gpud`）**：`SurfacePool` 复用已缺页清零的 memfd（`REG_POOL_SLOT`），消除每帧 memfd 缺页清零；`bgr_server_is_pooled` 将 `display_thread` 与 `readback_thread` 一并纳入常驻线程池，消除 ~275 次/秒 `pthread_create` 开销；同时修正 `crates/gpud/src/display/link2.rs` 中过期的 `/dev/beringia-input` 路径为按实例路径 `/dev/beringia/<N>/input`。
2. **纹理暂存缓冲池化（`patches/metal2vulkan/0005-pool-texture-staging-buffers.patch`）**：在 `DeviceShared` 上复用 host-visible `Staging` 缓冲，避免每次读回/上传反复创建销毁 D3D12 资源。
3. **缓冲区脏追踪与 SSE4.2 哈希（`patches/xnulinux/0013`–`0015`）**：Managed 缓冲区按 `didModifyRange:` 脏页追踪（`managed_hashed` 降至 `0 MB`），Shared 缓冲区改为 4 路 SSE4.2 CRC32 校验与按引用同步，同时去重并发 `wait_until_completed`，总哈希量由 230+ GB 降至 ~24 MB。
4. **IOSurface 复用、无用读回跳过与融合等待登记（`crates/metal-plugin` + `patches/xnulinux/0016`–`0017`）**：
   - 新增有界 `SURFACE_RECYCLE` 远端纹理句柄回收缓存（按 `IOSurfaceGetSeed` + SSE4.2 哈希校验），窗口捕获新建纹理与同步上传降至近零；移除新建纹理时的急切同步，对全零新表面将 `Load` 转为 `Clear`。
   - 跳过已被同进程后续渲染消费（`writer_same`）的 Display 1 合成器中间缓冲及未被外部占用的私有暂存表面的异步读回，将 `display_fused` 从 6.4 次/帧降至 < 2 次/帧。
   - 对 `beringia_present=2` 下 Display 1 `CoreDisplay` scanout 表面新增 mode 3 仅登记模式（`0016`）与 mode 4 融合 `wait_until_completed + display_register`（`0017`），通过 1 ms 延迟兜底 waiter 将 `RunFullDisplayPipe` 的两次串行往返折叠为单次往返。
5. **IOSurface 正确性测试（`crates/guest-probes/src/bin/metaltest.rs` `--iosurface` + `tests/gpu/joint.sh`）**：覆盖共享渲染采样、CPU 写入失效、GPU 渲染 CPU 读回、sRGB/只读视图与句柄释放重建 5 个用例，在 RTX 3060 Ti 真机 5/5 通过。

### 连续 3 次 `tests/acceptance/display-acceptance.sh` 验收结果（RTX 3060 Ti，1280×800）

| Run 目录 | Phase A (`avg` / `complete` / `best`) | Phase B (`avg` / `complete` / `best`) | Phase B2 无捕获 | `metaltest --iosurface` | `ring 1 (display)` | 结果 |
|---|---|---|---|---|---|---|
| `display-20261221-173303` | 65.4 / 62.4 / 74.0 fps | 71.0 / 68.4 / 77.0 fps | 60.9 fps (viewer 60.2) | `ok=5 fail=0` | `24492 sent, unknown=0, dropped=0` | **PASS** |
| `display-20261221-173956` | 67.6 / 63.9 / 75.9 fps | 65.9 / 63.0 / 77.5 fps | 55.7 fps (viewer 56.1) | — | `23689 sent, unknown=0, dropped=0` | **PASS** |
| `display-20261221-174645` | 61.4 / 59.4 / 71.0 fps | 65.3 / 62.5 / 76.0 fps | 58.2 fps (viewer 57.7) | — | `22380 sent, unknown=0, dropped=0` | **PASS** |

注：三次运行均为 `tccd_restarted=1`、`input_inputs=6`、`input_queued=0`、`input_kext_first_record=1`、`sound_player_connected=1`、`FUSED`/`UPLOAD` `ack_fail=0`。另外需注意在 Windows 11 混合大小核（i5-13600KF）+ 平衡电源方案下，若后台 `vmmemWSL` 被调度至 E-core 且 GPU 停留在 P8，单核 Vulkan 录制会慢约 1.8–2.5×；处于正常 P-core / GPU 升频状态时捕获帧率稳定在 61–71 fps（无捕获开窗启动初期可达 110–130 fps）。
