<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 单 daemon 设计：一个 Vulkan 设备、每客户端对象表、显示环与共享事件

日期：2026-12-04（设计草稿）。**这是研究记录，不是现行设计。**2026-12-08 复核后收入 main。

## 复核说明（2026-12-08，main `64fe36b`）

- **来源**：gpu12 工作树里没有提交的草稿，2026-12-06 整理时救回（`rescue/gpu12-20261206/wip` 与
  `rescue/windows-gpu12-20261206/wip` 两份，逐字节相同）。原稿没有经过评审，原作者是先前的 agent。
- **读法**：凡写“今天”“当前”“已实现”的地方，指 2026-12-04 的 gpu12 树。复核把每条现状陈述对到 main 的代码：
  - 〔main：…〕：main 里仍然如此，后面是出处（file:line，行号按 `64fe36b`）；
  - 〔已被取代：…〕：main 已经不是这样，后面是 main 的出处或提交；
  - 〔未核实〕：没有找到代码或运行证据，只是原稿的说法或推断。
- **§3 到 §11 是提议，main 都没有实现**：main 没有 `gpud.h`、`sv.c`、`ds.c`、`events.c`（gpu/remote 下），
  `beringia-gpud` 仍然每个 Metal 环 fork 一个进程（`gpu/remote/gpud.c:2202`）。其中的结构、阈值、阶段和验收数字
  都是没有验证过的提议，不再逐条标注。
- **引用约定**：xnulinux 的文件不在本仓库，由 `gpu/dxg/scripts/xnulinux.sh` 按它第 8 行钉住的提交（下文写
  “xnulinux 4a9ff2d”）拉到 `$BERINGIA_WORK/gpu/dzn/xnulinux`。这些行号按该提交的原始文件，不含 Beringia 的补丁。
  gen_server.inc、gen_client.inc 是 gen.py 用 main 的 `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h` 生成的，
  行号按 2026-12-08 该检出里生成的版本。
- **复核改了什么**：
  1. 原稿的引用是函数名加 gpu12 树的行号，现在全部换成 main 的行号，或换成钉住的 xnulinux 提交。原稿说的
     “本地副本”（agent 工作区里的路径）删掉。
  2. 被 main 取代的现状陈述都加了注。主要有六处：kext 已经发送 seed；display pipe 已经有 presents；supervisor
     能挨过自己服务的环被撤销；显示注册多了 fused readback 和 upload 两条路；多了 capture ring；PRESENT 带上了
     guest 页表，main 有一个实验性的映射窗口。
  3. 原稿提议的补丁名 `0002-server-per-client-state.patch` 在 main 已被占用（`gpu/dxg/patches/xnulinux/` 里已有
     0001-0005），改称“下一个编号的补丁”。
  4. `host/gpu.c:168` 的注释引用“single-daemon.md F1”。原稿里没有 F1 这一条；注释说的 OPEN 记录与满队列，
     就是 §2.2 表里 `put_record` 那一行，注释已改为指向它。
  5. 原稿开头的“未改任何代码、未跑 runq、未 git”只是当时的情形，删掉。正文措辞基本保留。

范围（原稿）：本文件只设计 ADR 0008 stage 3 的“一个 daemon 服务一个实例的全部 Metal 环”这一层；不改变 ring
ABI、不改 `host/gpu.c` 的 ABI、不改 kext、不改 xnulinux client.c 的 macOS ring transport 字节流。

---

## 1. 结论

1. **今天的模型是“每个 Metal 环一个进程，每个进程一个 Vulkan 设备”**：`gpud.c` 的 supervisor 读
   `/dev/beringia-gpuN` 的记录，收到 OPEN 后 `fork()`，子进程 `serve_ring()` → `server.c:serve()`，
   在子进程里第一次 `OP_xm2v_device_open` 才创建 `Xm2vDevice`（Linux 上就是 dzn 的一个 `VkDevice`）。
   显示环例外，由 supervisor 自己服务（`display_open` / `display_drain` / `display_present`）。
   〔main：仍然如此。fork 在 `gpu/remote/gpud.c:2202`（on_record，`gpu/remote/gpud.c:2123-2269`），子进程的
   `gpu/remote/gpud.c:387-420`（serve_ring）进入 server.c 的 serve()（xnulinux 4a9ff2d server.c:166-182，设备在
   :178-182 打开）。显示环：`gpu/remote/gpud.c:1718`（display_open）、`gpu/remote/gpud.c:1630`（display_drain）、
   `gpu/remote/gpud.c:1587`（display_present）。main 另外让 supervisor 服务 capture ring（Route C，
   `gpu/remote/gpud.c:40-53` 的文件头说明）。〕
2. **单 daemon 的核心不是“把 fork 改成 thread”**，而是把 `server.c` 的进程级全局
   （`obj[]`、`sbufs[]`、`sargs[]`、`rbuf[]`、解析状态、`wr_mu`、计数器）变成**每客户端上下文**，
   并把“客户端自己选的 uint64 对象 id”限制在该客户端的表内。两家客户端的 id 都从 1 开始，
   今天在同一进程里必然互踩；这是必须先解决的第一件事。
   〔main 的依据：这些全局见 xnulinux 4a9ff2d server.c:36、:42、:53-59（`wr_mu` 在 :56）；客户端的 id 每进程从 1
   开始、释放后复用，见 client.c:66、:111-124。“互踩”是由此推出的，没有在运行中验证过（未核实）。〕
3. **一个 `VkDevice` 让跨进程 `MTLSharedEventHandle` 成为可能，但协议现状不够**：
   今天 `xm2v_shared_event_new_handle` 返回的是“本客户端连接里的一个 server 对象 id”
   （生成的 gen_server.inc 里 `OP_xm2v_shared_event_new_handle` → `sv_set(nid, o)`），
   另一个进程的 handle 在这个进程的 `obj[]` 里没有意义。单 daemon 需要一个 daemon 全局事件表，
   handle 携带 `{daemon nonce, event id}`；同时 `XcmSharedEventHandle` 目前没有 `NSCoding`，
   `NSKeyedArchiver` 无法把它交给另一个进程。
   〔main：`XcmSharedEventHandle` 是一个只有 `_handle` 和 `_label` 的 NSObject，没有 NSCoding
   （`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:1616-1631`）。gen_server.inc 的 case 在 :699。“另一个进程拿到的
   handle 用不了”是从每连接一张 `obj[]`（server.c:36、:86-97）推出来的，没有跨进程实测（未核实）。〕
4. **显示图像表今天已经存在，而且 Cut 1 的注册者已经接上，但仍是“读回 memfd”而不是“单图像”**：
   `gpud.c` 的 `display_image_entry` 以 `(ring, surface_id)` 为键，`display_image_find` /
   `display_image_put` / `display_lookup_image` 都已写好；`xm2v_texture_display_register`
   （`gpud.c` 里覆盖桥符号的定义，插件在每次 IOSurface sync 后调用）把 texture 用
   `xm2v_texture_get_bytes` 读回一个 memfd，经 socketpair 送到 supervisor，supervisor 映射后
   `display_lookup_image` 就能答 `SHOWN`。这条 Cut 1 路径仍然是一次 GPU→CPU 读回、每 ring 一份副本，
   不是 ADR item 5 的“一 IOSurface 一 GPU 图像、无 WindowServer read-back”。单 daemon 要做的是：
   去掉 memfd/socketpair/`get_bytes`，让客户端线程把同一个 `VkDevice` 里的 image 直接注册到全局表，
   显示线程直接从那一个 image 拷到 viewer（见 §5、§8 M4）；真正的“一 IOSurface 一 image”还需要
   texture alias（4b）。
   〔main：表与 Cut 1 仍在：`gpu/remote/gpud.c:610`（display_image_find）、`gpu/remote/gpud.c:673`（display_image_put）、
   `gpu/remote/gpud.c:1181`（display_lookup_image），注册在 `gpu/remote/gpud.c:1002-1010`，读回进 memfd 在
   `gpu/remote/gpud.c:953`。已被部分取代：fused readback（d80fe60，`gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h:402-414`）
   把 syncToIOSurface 的读回和注册合成一次；upload register（216ebb3，
   `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h:416-426`）让 CPU 写的 surface 不再读回。两者仍是 CPU 上的 memfd
   副本。另有一条默认关闭的实验路径：daemon 经 PRESENT 带的页表直接映射 guest 的 scanout 页（b23fede，
   `gpu/remote/gpud.c:1413-1459`）。“一 IOSurface 一 image”仍未实现。〕
5. **“一个故障域”是真实代价，且比 ADR 一句话更尖锐**：单进程里一个客户端线程如果卡在驱动里超过
   `host/gpu.c` 的 gpu_finish 的 1 秒强制 revoke，host 会 `unmap_mapping_range()`；同一 mm 里的
   其它线程随后访问被撤销的 ring 页会 SIGBUS/SIGSEGV，整个 daemon 连同所有客户端一起死。
   单 daemon 必须把“不可回收的客户端”当作设备级故障处理（退出并让 host 把所有环标 DEAD），
   或者继续提供 `--isolate=metal`（每客户端 fork）作为逃生路径。见 §7。
   〔main：1 秒强制撤销在 `host/gpu.c:234`，撤销在 `host/gpu.c:250-288`（unmap 在 :269）。已被部分取代：
   supervisor 自己服务的显示环和 capture ring 被撤销时，信号处理函数在原地换上匿名页，进程不死（1e78f91，
   `gpu/remote/gpud.c:2272-2309`）。Metal 环的 serving 进程仍按默认动作死于 SIGBUS（`gpu/remote/gpud.c:411`）。
   单 daemon 若对 Metal 环用同样的手法，线程会在匿名页上继续解析，需要另外设计（未核实）。〕
6. **迁移不需要改 `host/gpu.c`**：它已经只允许一个进程打开 `/dev/beringia-gpuN`（`gpu_open` 的
   `-EBUSY`），并且用 `BERINGIA_GPU_MAX_RINGS = 64` 的槽位服务一个实例的所有环；显示 flag
   `BERINGIA_GPU_OPEN_DISPLAY` 也已经透传到 OPEN 记录的 `flags`。单 daemon 是纯 Linux 用户态 +
   `server.c` 补丁 + macOS 插件/桥的改动。见 §8。
   〔main：仍然成立。一个打开者：`host/gpu.c:289-305`（-EBUSY 在 :296）；64 个槽位：`host/include/beringia/gpu_dev.h:34`；
   flags 的检查和透传：`host/gpu.c:126-128`、`host/gpu.c:170`。flags 现在还多一个 `BERINGIA_GPU_OPEN_CAPTURE`
   （`xnu/include/beringia/abi.h:225`）。〕

---

## 2. 依据与当前状态

### 2.1 ADR 0008 的约束

- ADR 0008 item 5（main `docs/adr/0008-remote-metal-device.md:133-138`）：
  “Stage 3 moves to one process with one Vulkan device and an object table per client. Each IOSurface
  then has a single GPU image keyed by its id (no WindowServer read-back), and a shared event is one
  counter, so `MTLSharedEventHandle` crosses processes. The D3D12 stack loads once (inferred). The cost
  is one fault domain.”〔main：原文相同。〕
- 同一节的 fallback：`beringia_metal=1` 仍是 CPU 设备；新值选远端；`switch.c` 在 boot 时读，
  进程不自行切换设备。〔main：`docs/adr/0008-remote-metal-device.md:139-140`。〕
- item 2 的 rejection notes 仍约束本设计：xnulinux 的 “hosted CPU 等 Linux 进程回答 host call” 被拒；
  TCP 被拒（沙箱、1-10 ms 轮询）；把 Linux 页映射进 XNU 被拒（XNU 映射了它不控制的生命周期）。
  单 daemon 继续用 ring（`gpu/remote/ring.h`）与 `/dev/beringia-gpu`，不引入这些。
  〔main：`docs/adr/0008-remote-metal-device.md:101-103`。〕
- stage 3 的显示环草稿已经说明：每个 PRESENT 带 `surface_id` 和“presenting task 的 device ring”；daemon 按
  `(ring, surface id)` 查图像；草稿里的 bridge call 名是 `xm2v_texture_new_iosurface(...)`，当前实现叫
  `xm2v_texture_display_register(...)`（`xnu_m2v.h`），由插件的 `newTextureWithDescriptor:iosurface:plane:` /
  `registerDisplayImage` 路径调用。
  〔已被取代：原稿引的是 gpu12 树里未提交的 ADR 草稿段落，main 的 ADR 没有这一段。main 里 stage 3 的决定在
  `docs/adr/0008-remote-metal-device.md:122-128`，协议在 `gpu/remote/display.h:65-100`（`surface_id` 与 `ring` 在
  :66-70）。注册调用的声明在 `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h:397`，插件在
  `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:806-818` 调用它。〕
- Risks 里已写明：dzn 的 device removal / 驱动崩溃由“每设备一个 daemon”隔离；一个 daemon 会一次丢掉
  所有客户端的设备。本设计不消除这一点，只把它变成明确、可测试的故障路径。
  〔main：`docs/adr/0008-remote-metal-device.md:160-161`。〕

### 2.2 今天已实现的部分（2026-12-04 的 gpu12 树；右列是 2026-12-08 的 main）

| 事项 | 2026-12-04 的状态（原稿） | main `64fe36b` |
|---|---|---|
| supervisor + 每 Metal 环 fork | 已实现 | 仍是：`gpu/remote/gpud.c:2394`（supervise）→ `gpu/remote/gpud.c:2123`（on_record）→ fork `gpu/remote/gpud.c:2202` → `gpu/remote/gpud.c:387`（serve_ring） |
| 每环一个 eventfd、`bgr_io` 自旋/睡眠 | 已实现 | 仍是：`gpu/remote/gpud.c:387-420`；`gpu/remote/ringio.c:154`（bgr_io_read）、`gpu/remote/ringio.c:177`（bgr_io_write）；`gpu/remote/ring.h` |
| 显示环在 supervisor 主循环 | 已实现 | 仍是：`gpu/remote/gpud.c:1718`、`gpu/remote/gpud.c:1630`、`gpu/remote/gpud.c:1587`、`gpu/remote/gpud.c:1357`（display_answer）；另有 capture ring（`gpu/remote/gpud.c:40-53`） |
| 显示图像表 `(ring, surface_id)` | 表已实现 | 仍是：`gpu/remote/gpud.c:610-618`、`gpu/remote/gpud.c:673`、`gpu/remote/gpud.c:1181` |
| 每环 image channel（socketpair + SCM_RIGHTS） | 已实现，Cut 1 使用 | 仍是：socketpair `gpu/remote/gpud.c:2194`；`gpu/remote/gpud.c:772`（display_image_recv）；`gpu/remote/gpud.c:824-854`（bgr_gpud_image_register） |
| 显示注册（Cut 1） | 已实现，但会把 texture 读回 CPU | 仍在（`gpu/remote/gpud.c:895-1010`；插件 `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:806-818`，在 `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:698` 与 `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:781` 调用）；另有 fused readback（d80fe60）与 upload register（216ebb3） |
| 单图像 alias / 无 readback | 未实现 | 仍未实现：表仍按 `(ring, surface_id)` 存 CPU 副本（`gpu/remote/gpud.c:610-618`） |
| viewer handoff | 已实现；无 GPU 图像时走 framebuffer | 仍是：`gpu/remote/viewer_link.h`、`gpu/remote/viewer_link.c`，`gpu/remote/gpud.c:1380`（display_publish）；capture ring 另走 viewer-link v2（`gpu/remote/gpud.c:40-53`） |
| `server.c` 编进 gpud | 已实现 | 仍是：`gpu/remote/gpud.c:222`（`#include "server.c"`）、`gpu/remote/scripts/build.sh:53`。已不是原样：main 对 xnulinux 打 5 个补丁（`gpu/dxg/patches/xnulinux/`） |
| `put_record` 满队列不再丢 OPEN | 已修复 | 仍是：`host/gpu.c:81`（返回 bool）；`host/gpu.c:155-175`：OPEN 记录进不了队列就 `-ENOSPC`，槽位不提交（`host/gpu.c:164-169` 的注释指向本行） |
| loopback 队列满不 abort | 已修复 | 仍是：`gpu/remote/gpudev.c:42-58`（put 返回 `-ENOSPC`，queue_full） |
| daemon -9 后客户端 <1 s 失败 | 已验证 | main 的记录：`gpu/remote/README.md:241-243`；ADR 的 stage 1 行（`docs/adr/0008-remote-metal-device.md:147`）记 12-89 ms；测试 `gpu/remote/scripts/test-loopback.sh:34-36` |
| 显示 pipe 的 `transaction_begin` | 未通：`presents 0`（`docs/research/2026-12-03-display-gate.md:25`） | 已被取代：WindowServer 经显示环 present，P1 run `20261206-025613` 2099 帧全部 present（`docs/plan.md:21`、`docs/current-issues.md:59`） |

### 2.3 今天的进程/对象图（2026-12-04；main 仍是这个结构，另加 capture ring）

```
guest macOS 进程 A ── ring 0 ──┐
guest macOS 进程 B ── ring 1 ──┤   /dev/beringia-gpuN
guest WindowServer ─ ring 2 ──┤   (one open file)
display pipe ───── display ring ┤
                               v
                        beringia-gpud supervisor
                         ├─ kid[0]  = fork() -> server.c serve() -> Xm2vDevice #0 (dzn VkDevice)
                         ├─ kid[1]  = fork() -> server.c serve() -> Xm2vDevice #1
                         ├─ kid[2]  = fork() -> server.c serve() -> Xm2vDevice #2
                         ├─ display ring: supervisor 自己解析 PRESENT
                         ├─ image table: supervisor，键 (ring, surface_id)
                         └─ viewer_link: supervisor 的 AF_UNIX socket + memfd 帧池
```

`server.c` 的全局（xnulinux 4a9ff2d，复核时逐行核对过）：

```c
/* gpu/xnu-m2v-remote/server.c:36 */
static void **obj; static struct sbuf **sbufs; static struct sarg *sargs; static size_t nobj;
/* server.c:42 */
static uint8_t rbuf[1 << 20]; static size_t rpos, rlen;
/* server.c:43-48 */
static void rd(void *p, size_t n) { ... if (r <= 0) _exit(0); }
/* server.c:53-59 */
static void answer2(...) { ... if (r <= 0) _exit(0); }
/* server.c:86-97 */
static void *sv_obj(uint64_t id) { return id < nobj ? obj[id] : 0; }
static void sv_set(uint64_t id, void *p) { ... obj[id] = p; }
```

`client.c` 的对象 id 是每连接、从 1 开始、释放后复用（xnulinux 4a9ff2d，复核时核对过）：

```c
/* client.c:66 */
static uint64_t xr_next_serial = 1, xr_next_id = 1, *xr_free_ids; ...
/* client.c:111-124 */
static struct xh *xr_new(...) { ... h->serial = xr_next_serial++;
    if (xr_nfree) h->id = xr_free_ids[--xr_nfree]; else h->id = xr_next_id++; ... }
static void xr_free(struct xh *h) { ... xr_free_ids[xr_nfree++] = h->id; ... }
```

所以对象 id 不是耐久键：释放后会被复用；跨客户端更不能当身份。身份只能用 **ring id**（host 的槽位，
0..63，`host/include/beringia/gpu_dev.h:32-34`）。

---

## 3. 目标进程与线程模型〔提议，未实现〕

一个实例（`-i N`）仍然只有一个 daemon、一个 `beringia-gpud` 进程：

```
beringia-gpud -i N [-d DEVICE] LOADER ICD_JSON [CACHE_DIR]
  main thread        记录流 (gpudev_next)、signalfd、控制 eventfd、槽位生命周期、watchdog
  metal thread 0     one per METAL ring: server.c 的 per-client serve loop
  metal thread 1
  ...
  display thread     one per DISPLAY ring: PRESENT 解析 + 图像查找 + viewer publish + PRESENTED
  wait pool          server.c 的 wait 线程池（共享，但每个 job 带自己的 sv_ctx）
  device session     lazily: 一个 Xm2vDevice / VkDevice，所有 metal client 共用
  viewer link        一个 AF_UNIX server socket + 一个 memfd 帧池（display thread 拥有）
```

（命令行与今天相同：`gpu/remote/gpud.c:6-7` 的用法说明。main 的 supervisor 现在还服务 capture ring；单 daemon
若实现，capture ring 也要有归属的线程，原稿没有考虑。）

与今天的关键差别：

- `kid[]` / `disp[]` 合并成 `struct gpud_slot slots[]`；环不再是进程，而是线程。
- `fork()`、`waitpid()`、`PR_SET_PDEATHSIG`、每环 `img_fd` socketpair 都消失（`--isolate=metal` 除外）。
- 主线程不再轮询显示环的 eventfd；显示线程自己 `poll()` 它的 bell + viewer link。
- 主线程通过一个 eventfd（`slot_ctl_fd`）得知某个 metal/display 线程结束，代替 `SIGCHLD`。

### 3.1 “all devices” 的范围

ADR item 5 的 “one daemon for all devices” 指**同一实例里所有 macOS 进程打开的 Metal ring**，
不是把 instance 0 和 instance 1 合并。ADR 0009 仍让每个实例有独立的 host 模块、`/dev/beringia-gpuN`
和 `-i N` 的 daemon（main：`gpu/remote/gpud.c:9-11`）。`host/gpu.c` 的 gpu_open 只许一个打开者
（`host/gpu.c:289-305`），正好就是“一个实例一个 daemon”。

---

## 4. 对象模型〔提议，未实现〕

### 4.1 结构

```c
/* gpud.h（gpu/remote 下的新文件，提议） */
#define GPUD_MAX_SLOTS  BERINGIA_GPU_MAX_RINGS   /* 64, gpu_dev.h */

enum gpud_slot_kind  { GPUD_METAL, GPUD_DISPLAY };
enum gpud_slot_state { SLOT_FREE, SLOT_OPEN, SLOT_CLOSING, SLOT_DEAD, SLOT_QUARANTINED };

struct gpud {
    struct gpudev   *dev;                    /* /dev/beringia-gpuN or loop:PATH */
    int              ctl_fd;                 /* eventfd: a slot thread ended / wants the main loop */
    struct gpud_slot slot[GPUD_MAX_SLOTS];
    struct gpud_client *clients;             /* list of live METAL clients */
    struct device_session *ds;               /* NULL until the first METAL device open */
    struct gpud_image *images;               /* §5; key (surface_id, plane) */
    struct gpud_event *events;               /* §6; global shared-event table */
    pthread_mutex_t  mu;                     /* slots, clients, images, events */
    bool             stopping;
    uint64_t         nonce;                  /* per-daemon, for shared-event handles */
};

struct gpud_slot {
    enum gpud_slot_kind  kind;
    enum gpud_slot_state state;
    unsigned int     id;                     /* host ring id 0..63 */
    unsigned int     ring_size, flags;       /* OPEN record */
    void            *base;                   /* mmap of the ring, ring_size bytes */
    int              bell;                   /* eventfd from gpudev_bell() */
    struct bgr_io    io;                     /* METAL: read/write with spin + sleep */
    struct bgr       disp;                   /* DISPLAY: framing only; never rung by daemon */
    struct gpud_client *client;              /* METAL only */
    pthread_t        tid;
    uint64_t         opened_ms, progress_ms; /* watchdog */
    /* DISPLAY parser + counters, today's struct display_ring */
    uint64_t         sent, answers, shown, unknown, dropped, bad;
};

struct gpud_client {                         /* one per METAL ring: the object-table owner */
    uint32_t             ring;              /* == slot->id; PRESENT.ring names this */
    struct gpud_slot    *slot;
    struct sv_ctx       *sv;                /* server.c's per-client state, §4.3 */
    struct gpud_image   *images;            /* images this client owns/co-owns */
    struct gpud_event   *events;            /* shared events this client holds */
    struct gpud_client  *next;
    int                  refs;              /* serve thread + in-flight wait jobs */
    bool                 dead;
};

/* one Vulkan device, shared by every METAL client */
struct device_session {
    Xm2vDevice      *dev;                   /* the one metal2vulkan device (VkDevice on dzn) */
    pthread_mutex_t  call_mu;               /* xm2v_* calls that are not provably thread-safe */
    pthread_mutex_t  submit_mu;             /* commit/submit if the device has one queue */
    int              refs;                  /* clients with a device handle */
    bool             lost;
    int              lost_reason;
    uint64_t         nonce;
    /* queues are owned by the runtime; probe queueCount at creation (see §4.5) */
};
```

### 4.2 id、生命周期、归属

| 对象 | 键 | 作用域 | 创建 / 销毁 | 跨客户端可见 |
|---|---|---|---|---|
| `gpud_slot` | ring id 0..63 | 一个实例 | OPEN record / CLOSE 确认后 | 否 |
| ring 映射 | ring id | 一个实例 | `gpudev_map()` / `gpudev_closed()` | 只对 host 和该槽位 |
| `gpud_client` | ring id | 一个实例 | OPEN 接受时；CLOSE/DEAD 时 | 否 |
| `sv_ctx` | 指向 `gpud_client` | 一个客户端 | serve 线程启动前；线程 + 所有 wait job 结束后 | 否 |
| 客户端对象 id | `uint64`，客户端自选 | **仅该客户端的 `obj[]`** | `sv_set(id,p)` / release 或 teardown | 否；释放后复用 |
| `device_session` | 单例 | 一个实例 | 第一个 `OP_xm2v_device_open`；daemon 退出/device lost | 所有 METAL 客户端共享 |
| `gpud_event` | `{nonce, event_id}` | 一个实例 | `xm2v_shared_event_new`；引用计数归零 | 是（handle 传递） |
| `gpud_image` | `(surface_id, plane)` | 一个实例 | 第一次注册；最后一个 owner/引用释放 | 是（同一 IOSurface） |
| display ring | ring id + `BERINGIA_GPU_OPEN_DISPLAY` | 一个实例 | OPEN / CLOSE | 否 |
| viewer link socket | 路径 + uid | 一个实例 | `bgr_link_server_create` / `destroy` | 所有 viewer |
| image channel socket | 每 METAL ring | 一个客户端 | 仅 `--isolate=metal`；`socketpair` | 否 |
| eventfd | ring id | 一个 ring | `gpudev_bell()` / `gpudev_closed()` | 否 |

（表里引用的现有函数都在 main：`gpu/remote/gpudev.c:288`（gpudev_map）、`gpu/remote/gpudev.c:311`（gpudev_bell）、
`gpu/remote/gpudev.c:343`（gpudev_closed）、`gpu/remote/viewer_link.h:207-235`（bgr_link_server_*）。）

**对象 id 的生命周期规则**（`sv_ctx` 内）：

1. `sv_set(id, p)`：如果 `p != NULL`，记录 `obj_kind[id]` 并把 id 追加到 `live[]`；如果 `p == NULL`，
   从 `live[]` 删除。
2. release op：调用对应的 `xm2v_*_release(p)`，然后 `sv_set(id, 0)`；id 立即可以被客户端复用。
3. 客户端 teardown：按 `live[]` 的**创建逆序**逐个 release（先子对象后父对象），再释放 `sbufs` / `sargs` /
   `obj` / `rbuf`；最后 `ds_release()`。
4. 任何 wait job 持有 `sv_ctx` 的一个引用；teardown 只有在 serve 线程和所有 wait job 都退出后才 free
   `sv_ctx`。卡住的 wait job 使客户端进入 `QUARANTINED`，对象故意泄漏，不释放（§7.2）。

### 4.3 每客户端对象表：`server.c` 的最小补丁

`server.c` 继续从钉住的 checkout 编译，但通过下一个编号的补丁（例如 `0006-server-per-client-state.patch`，放在
`gpu/dxg/patches/xnulinux/`；main 的 0001-0005 已被占用）把进程全局变成 `sv_ctx` 成员。`gpu/dxg/scripts/xnulinux.sh`
会把那个目录的补丁打一次（`gpu/remote/scripts/build.sh:3-4` 的说明）。补丁点（行号是 xnulinux 4a9ff2d 的
server.c，复核时核对过）：

- server.c:36 的 `obj/sbufs/sargs/nobj` → `sv->obj/sv->sbufs/sv->sargs/sv->nobj`。
- server.c:42 的 `rbuf/rpos/rlen` → `sv->rbuf/sv->rcap/sv->rpos/sv->rlen`。
- server.c:43-48 `rd()`：`recv` 仍走 `gpud_recv`（`gpu/remote/gpud.c:102`），但后者按 `sv->io` 取 ring；EOF 不再
  `_exit(0)`，返回 `-1`，由 serve loop 做客户端 teardown。
- server.c:53-59 `answer2()`：`send` 走 `sv->io`；失败返回错误，不 `_exit`。`wr_mu` 变成 `sv->wr_mu`，
  保证 wait 线程和 serve 线程不会交错半条消息。
- server.c:86-97 `sv_obj` / `sv_set`：`sv->obj`；`sv_set` 额外记录 `sv->obj_kind[id]` 与 `live[]`。
- server.c:135-146 `wait_thread` / `start_wait`：`struct wait_job` 增加 `struct sv_ctx *sv`；
  “已经完成的 command buffer 直接回答”的快捷路径保留（main 的 `gpu/remote/gpud.c:257`，gpud_spawn）。
- server.c:147 `notified()`：回调的 token 必须能找回 `sv_ctx`（token 里放 `gpud_client*` 或
  `sv_ctx*`，不要用 `getpid()`）。
- server.c:166-175 `serve()`：`msg` 从 `sv->msg` 分配；`_exit(1)` 改成返回错误并 teardown；
  `XR_MAX_MSG` 是 4 GiB + 1 MiB（xnulinux 4a9ff2d proto.h:17），单客户端可请求 4 GiB，必须加 per-client 上限
  （例如 `BERINGIA_GPUD_MSG_MAX`，默认 4 MiB + 1 MiB，超过则回答失败并计数）。
- server.c:400 `main()`：单 daemon 模式不走 TCP 的 `main()`；TCP 保留给测试（main 的 `gpu/remote/gpud.c:2715`
  tcp_spec 与 `gpu/remote/gpud.c:2724-2730`）。
- `bgr_gpud_ring_id()` 现在返回进程全局 `ring_id`（main：`gpu/remote/gpud.c:290-296`）；单进程里必须按
  `sv_ctx`/TLS 返回该客户端的 ring id。依赖它的调用点在 main 有四处：Cut 1、fused readback 与 upload 的注册
  （`gpu/remote/gpud.c:942`、`gpu/remote/gpud.c:984`、`gpu/remote/gpud.c:1052`、`gpu/remote/gpud.c:1124`），单 daemon
  的注册路径要显式传 `sv_ctx` 或 `gpud_client*`，不能再用全局。

`obj_kind` 不必手写：`gen.py` 已经知道每个 `xm2v_*` 函数返回什么类型〔未核实：复核没有读 gen.py〕；在
gen_ops.h 里生成 `op_result_kind[OP_COUNT]`（或由 gen_server.inc 的 `sv_set` 调用点传 kind），teardown 按 kind 调
`xm2v_buffer_release` / `xm2v_texture_release` / ...。这替代了今天“进程退出自动回收所有 Vulkan 对象”
的行为，是单进程最大的新增代码量。

线程上下文用 TLS：在 `serve()` 前声明 `static __thread struct sv_ctx *sv;`，`gpud_recv`/`gpud_send`、
图像注册和 wait pool 的 worker 都在进入时设置 TLS。这样 `server.c` 的生成代码和 `gpud.c` 的覆盖函数不需要把
`sv_ctx` 加到每个签名里；只把 `rd()`/`answer2()` 的 `_exit` 改成返回错误。

### 4.4 设备会话：一个 `Xm2vDevice`

- 拦截 `OP_xm2v_device_open`（xnulinux 4a9ff2d server.c:178-182 的 case）：
  - 第一次：`ds = ds_acquire(loader, icd, cache)`，`xm2v_device_open` 一次；`ds->refs = 1`。
  - 后续：`ds->refs++`，把同一个 `ds->dev` 放进该客户端的 `obj[nid]`；不再创建设备。
- `xm2v_device_release` 在 client.c:414 是 **no-op**（`void xm2v_device_release(Xm2vDevice *dev) { (void)dev; }`，
  xnulinux 4a9ff2d，复核时核对过），所以根本不会有 `OP_xm2v_device_release` 消息；`ds_release()` 只在客户端
  teardown 时减 refs，设备在 daemon 退出或 device lost 时真正释放。
- `xm2v_shared_event_*`、`xm2v_queue_new`、`xm2v_command_buffer_*` 等仍然由每个客户端自己的对象表持有，
  但它们指向同一个 `Xm2vDevice`。
- `call_mu`：包住会改 runtime 全局状态的调用（创建/销毁对象、提交、pipeline 创建）。**不包 wait**：
  `xm2v_command_buffer_wait_until_completed` 和 `xm2v_shared_event_wait_until` 在 wait 线程里跑
  （server.c:137-138），它们必须能和其它客户端的提交并行，否则一个长 dispatch 会阻塞所有客户端。
- **队列**：`ds_acquire` 时探测 `VkQueueFamilyProperties.queueCount`。
  - `> 1`：给每个 METAL client 一个队列（上限 8），显示 copy 用单独队列；`submit_mu` 只保护同队列。
  - `== 1`：所有 commit 串行（`submit_mu`），这是最坏情况；验收里必须记录它对空 commit+wait 的影响。
  - 〔未核实：dzn 的 queueCount 是多少，复核没有查。〕
- **线程安全是最大未知**：metal2vulkan/runtime 的 descriptor pool、shader cache、`vkResetCommandPool`
  没有文档说可重入〔未核实〕；ADR 记录过整个 replay 放在一个进程里会在 NVIDIA 的 D3D12 驱动里崩（来自
  `vkResetCommandPool`，`docs/adr/0008-remote-metal-device.md:36-37`）。先用 `call_mu` + 每队列 `submit_mu`，用
  t2/t3/bench 在 2/4/8 并发客户端下测量；如果吞吐低于各客户端耗时之和的 ~1.3 倍，退回 `--mode=l1`（一个进程、
  每客户端一个 `Xm2vDevice`，见 §8 M2）。

### 4.5 环与 socket 的具体归属

| 资源 | 今天（main 仍是） | 单 daemon |
|---|---|---|
| `ring` 的 `mmap` | 每个 serving 子进程各自 `gpudev_map`（`gpu/remote/gpud.c:387-420`） | 每个 slot 一次 `gpudev_map`，线程共享 |
| `eventfd` | 在 fork 前做好、子进程继承（`gpu/remote/gpud.c:2186-2190`） | 每个 slot 一次，主线程 poll 后分发给对应线程 |
| image channel | 每 METAL ring 一个 `socketpair`（`gpu/remote/gpud.c:2194`） | **删除**；客户端线程直接调图像注册 |
| viewer link | supervisor 的 AF_UNIX socket | display thread 拥有；主线程不 poll |
| 设备 fd | supervisor 一个 | 不变 |
| `signalfd` | supervisor | 不变；另加 `ctl_fd` eventfd 给线程退出 |
| TCP | 测试用 `xm2v_server_main` | 不变，保留 |

---

## 5. 显示图像表：`(ring, surface_id, seed)`

### 5.1 今天的行为（Cut 1）

`gpu/remote/display.h` 的 `PRESENT`（`gpu/remote/display.h:65-100`）带：

- `surface_id`：plane 0 的 IOSurface id（guest 全局）；
- `ring`：presenting task 的第一个 device ring（`beringiaGPURingOfTask`，main
  `kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:734`），daemon 只能在这个 ring 的注册里查；
- `seed`：IOSurface seed；当前 kext 仍发 0，daemon 跳过比较；返回的 kext 补丁会改为
  `surface->getLockSeed()`（`IOSurfaceKext 0x108b6`），与用户态 `IOSurfaceGetSeed` 同字。
  〔已被取代：kext 现在发 `p.seed = surface->getLockSeed()`（`kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:744`，
  249c19d）；`IOSurface::getLockSeed` 在 IOSurfaceKext 的 0x108b6（ghidra-dump 的 IOSurfaceKext/index.txt，复核时
  查过）。〕
- `width/height/pixel_format/bytes_per_row/damage/vbl/guest_ns/flags`。〔main 另加 `pagelist_pa`、`pagelist_pages`
  （`gpu/remote/display.h:91-99`，b23fede）。〕

`display_image_find()` 今天用 `(ring, surface_id)`（main：`gpu/remote/gpud.c:610-618`）；`display_lookup_image()`
还要求 `shm` 可映射（CPU view），否则 `UNKNOWN`（main：`gpu/remote/gpud.c:1181-1230`；只映射 regular file，
`gpu/remote/gpud.c:740-746`）。Cut 1 的注册者已经存在：

```
插件 XcmTexture.syncFromIOSurfaceIfNeeded / syncToIOSurface
  -> registerDisplayImage()                         (XnuCpuMetalPlugin.mm)
  -> xm2v_texture_display_register(tex, sid, seed, w, h, pf, bpr)
       (gpud.c 覆盖桥符号；server.c 的 op switch 调用它)
  -> xm2v_texture_get_bytes(tex, map, bpr, ...)     GPU -> CPU 读回
  -> memfd + bgr_gpud_image_register(reg, fd)       socketpair + SCM_RIGHTS
  -> supervisor: display_image_put(reg, fd) -> mmap(memfd) = shm
```

〔main：这条链仍在。插件 `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:698`、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:781`
→ `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:806-818` → `gpu/remote/gpud.c:1002-1010` → `gpu/remote/gpud.c:895-1000`
（memfd 在 :953）→ `gpu/remote/gpud.c:824-854` → `gpu/remote/gpud.c:772` → `gpu/remote/gpud.c:673`。syncToIOSurface 现在先试
fused readback（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:725`），成功就不再单独注册（:781 的 `!fused`）。〕

`display_present()` 的顺序是：

```
display_lookup_image(p) -> SHOWN (if publish succeeds)
else display_fb_image(p) -> publish framebuffer, but answer UNKNOWN
else UNKNOWN
```

〔已被取代：main 的 `gpu/remote/gpud.c:1587-1627` 调 display_present_one，其中还有 B7 的 pending/hold
（`gpu/remote/gpud.c:1465` 的 display_image_relation）和默认关闭的 guest 页路径（`gpu/remote/gpud.c:1413-1459`），
顺序细节复核没有逐条核对（未核实）。〕

Cut 1 的代价：每个 sync 都把 texture 读回一次；memfd 是 CPU 副本，不是 dzn image；每 ring 一份，
同一 IOSurface 被两个客户端包住时有两份。这正是单 daemon 要替换的部分。〔main：fused readback 与 upload register
减少了读回次数（见 §1 第 4 条），CPU 副本与“每 ring 一份”仍在。〕

### 5.2 单 daemon 的键与 seed 语义〔提议，未实现〕

**内部主键**用 `(surface_id, plane)`，一个 IOSurface 只有一份 `VkImage`；`(ring, surface_id)` 变成
**访问检查**，不是存储键：

```c
struct gpud_image {
    uint32_t surface_id;        /* IOSurfaceGetID(), global in the guest */
    uint32_t plane;             /* 0 today; display.h names plane 0 */
    uint32_t width, height, pixel_format, bytes_per_row;
    uint64_t seed;              /* content generation, not part of the key */
    uint32_t owners;            /* bitmask of ring ids that registered this surface */
    void    *image;             /* VkImage, owned by the one device */
    void    *memory;            /* VkDeviceMemory, owned by the one device */
    int      fd;                /* only --isolate=metal: OPAQUE_FD import */
    uint64_t last_write_seq;    /* last completed command buffer that wrote it */
    uint32_t refs;
    struct gpud_image *next;
};
```

（原稿的 `owners` 是 32 位掩码，而 ring id 有 64 个（`host/include/beringia/gpu_dev.h:34`），需要 64 位。复核
发现，未改结构。）

- **seed 不是键**。它是内容版本：
  - 注册 `seed == 现有 seed`：同一份内容，增加/保持 owner，保留 image。
  - 注册 `seed` 更新（更大或不同）：说明 surface 被重新写过；替换内容，更新 `seed`，保留 owners。
  - PRESENT 的 `seed != 0 && seed != image->seed`：surface 在注册后被 CPU 或别的写者改过；回答
    `UNKNOWN`，让 viewer 显示 framebuffer，绝不显示旧图。〔main 不同：Cut 1 只拒绝比注册图像旧的 PRESENT
    （`p->seed && e->seed > p->seed`，`gpu/remote/gpud.c:1199-1208`）；PRESENT 的 seed 更大时照样显示，只计一次
    `seed_lt`（`gpu/remote/gpud.c:1216-1224`）。理由见同处注释（`gpu/remote/gpud.c:1205-1206`）：更大的 seed 是插件
    自己 unlock 之后显示管线的加锁，内容相同。所以单 daemon 若照本条“不等就 UNKNOWN”，会把 main 现在能显示的帧
    答成 UNKNOWN；这条规则要按 main 的理由重新定。〕
  - PRESENT 的 `seed == 0`：daemon 不做比较（保留兼容行为）。〔kext 已发非零 seed，见 §5.1。〕
- **owner 检查**：`PRESENT.ring` 必须在 `owners` 里；否则 `UNKNOWN`。原稿说这就是 display.h 的
  “a process cannot get another's surface shown”〔未核实：main 的 display.h 里没有这句话；按 ring 查表的规则在
  `gpu/remote/display.h:67-70`〕。`BGR_DISPLAY_RING_NONE`（0xffffffff，`gpu/remote/display.h:39-41`）不查表
  （main：`gpu/remote/gpud.c:1187-1193`）。
- **plane**：今天协议只有 plane 0；结构体留 `plane` 字段，YCbCr 的 plane 1 以后再扩。
- **同 surface 两个客户端**：WindowServer 和 app 都包同一个 IOSurface〔未核实〕。单 daemon 可以让两次
  `xm2v_texture_display_register` 的调用落到**同一底层 image 的两个 texture 包装**（引用计数），
  owners 记两个 ring；PRESENT 用任一 owner 的 ring 都通过。这是 ADR “each IOSurface a single GPU
  image”的实现方式。当前 Cut 1 是每 ring 一个 memfd；如果 runtime 暂不支持 texture alias，先按
  `(ring, surface_id)` 各存一份，功能正确但不是“一图像”；这一点在 M4 里分两步做，见 §8。

### 5.3 生命周期〔提议，未实现〕

| 事件 | 动作 |
|---|---|
| `xm2v_texture_display_register` | 查 `(surface_id, plane)`；无则创建 image；有则 refs++ / 校验 descriptor；owners \|= ring；seed 更新 |
| `xm2v_texture_release` | 清 owner 位；refs--；refs==0 且无 pending command 时销毁 image/memory |
| 客户端 teardown | 清该 ring 在所有 image 的 owner 位；refs 归零的条目销毁 |
| PRESENT | 只读；不改变 seed/owners |
| 设备丢失 | 所有 image 随 `VkDevice` 一起丢；清空表 |
| `--isolate=metal` | 子进程仍通过 socketpair 发送 `(ring, surface_id, desc, seed, fd)`；supervisor 用 `SCM_RIGHTS` 收到 dzn `OPAQUE_FD` 后 import，表项与单进程相同 |

### 5.4 显示线程与 viewer〔提议，未实现〕

- display thread 拥有 `viewer_link`（`bgr_link_server_create` / `pollfds` / `polled` / `publish`，
  `gpu/remote/viewer_link.h:207-235`），主线程不再碰它。这样一次慢 copy 不会阻塞记录流或 Metal 客户端。
- 一个 PRESENT 的处理顺序：
  1. 解析（`display_drain` 的 `DISP_HDR/PAY/PAD` 状态机不变）。
  2. 查 `(p->ring, p->surface_id, 0)`；缺图、seed 不符、geometry/format/bpr 不符 → `UNKNOWN`。
  3. 有图：在同一个 `VkDevice` 上 `vkCmdCopyImageToBuffer` 到 host-visible staging（或直接映射，
     如果 memory 可映射），等待一个有界 fence（默认 20 ms，约两个 VBL）；超时 → `UNKNOWN`。
  4. `bgr_link_server_publish()` 把像素复制进 viewer 的 memfd 槽；只有成功才 `SHOWN`，`host_ns` 非 0。
  5. 永远按 PRESENT 顺序回答；answer ring 满就丢答案并计数，绝不阻塞 guest（今天也是这样：
     `gpu/remote/gpud.c:28-38` 的说明）。
- **不需要 `OPAQUE_FD` 导出/导入**（单设备）：image 已经在 daemon 的 `VkDevice` 里。`OPAQUE_FD` 只在
  `--isolate=metal` 使用。原稿说 ADR 里有“dzn exports/imports images between devices, 0.5 ms an import”的证据
  〔未核实：main 的 ADR 0008 没有这句；它把“dzn 能否导出内存和信号量”列为开放问题，
  `docs/adr/0008-remote-metal-device.md:469`〕。
- **viewer 仍是 shm**（`gpu/remote/viewer_link.h` 的 memfd 帧池），所以显示路径至少有一次 GPU→CPU readback。
  这与 ADR “no WindowServer read-back”不矛盾：不再回读到 IOSurface/guest，而是回读到 viewer 的池。原稿估
  1080p 约 0.5-1 ms；ADR 记的这一次拷贝是 0.5-0.6 ms（`docs/adr/0008-remote-metal-device.md:122-125`，标为最小值）。
  真正的零拷贝要等 dma-buf，而 dzn 没有 `VK_EXT_external_memory_dma_buf`（`gpu/dxg/README.md:55`）。
- **插件侧不再对已注册的显示 surface 做 `syncToIOSurface`**：今天 `XcmCommandBuffer._flushIOSurfacesOnce`
  会在 commit 完成时把 dirty 的 IOSurface texture 读回 CPU/IOSurface（main：`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:2457-2475`）；
  `XcmTexture.registerDisplayImage` 又会在每次 sync 后触发一次读回。单 daemon 替换 Cut 1 后，这两条读回都应被去掉
  （或只保留给真正的 CPU 消费者）。M4 需要给 `XcmTexture` 加一个 “daemon-resident” 标记，对已注册且仅用于显示的
  surface 跳过 `syncToIOSurface`；如果还有 CPU 消费者，则保留 sync。这是 §11 的一个未决问题。〔main 后来的
  zero-copy 协议草案也提议跳过显示 surface 的 syncToIOSurface，并说明还没有产品代码：
  `docs/research/2026-12-06-zero-copy-protocol.md:3-7`。〕

---

## 6. `MTLSharedEvent` / fence 如何跨进程

### 6.1 现状：handle 只在同一连接里有意义

Metal 侧（main 仍是）：

- `xcmDev_newSharedEvent` → `xm2v_shared_event_new(gXm2vDevice)`（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:3673-3678`）。
- `XcmSharedEvent.newSharedEventHandle` → `xm2v_shared_event_new_handle(_handle)`
  （`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:1672-1676`）。
- `XcmSharedEventHandle` 只包一个 `Xm2vSharedEventHandle*` 和一个 label
  （`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:1616-1631`），**没有 `NSCoding`**。
- `xcmDev_newSharedEventWithHandle` 要求 handle 是 `XcmSharedEventHandle`，把内部的 `_handle` 交给
  `xm2v_shared_event_new_with_handle`（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:3683-3690`）。

wire 侧（生成的文件，行号见文首约定）：

- client 侧的 `xm2v_shared_event_new_handle` 分配一个新的本地 `struct xh`，发 `nid, ev id`；server 在
  gen_server.inc:699-707 用 `xm2v_shared_event_new_handle(a0)` 创建 server 端对象并 `sv_set(nid, o)`；client
  拿到的是自己连接的 `xh`。
- `xm2v_shared_event_new_with_handle` 发的是 `nid, dev id, handle id`（gen_client.inc:995-1010）；server 在
  自己的 `obj[]` 里查 `handle id`（gen_server.inc:674-686）。
- 另一个 macOS 进程有自己的连接和 `obj[]`；它收到的 handle id 在本进程的 `obj[]` 里没有，
  所以 `newSharedEventWithHandle:` 失败。**今天 `MTLSharedEventHandle` 不能真正跨进程。**
  〔这是从上面两点推出的结论，没有跨进程实测（未核实）。〕

### 6.2 单 daemon 的事件表〔提议，未实现〕

```c
struct gpud_event {
    uint64_t id;              /* random 64-bit, never reused while daemon lives */
    uint64_t value;           /* the shared counter */
    uint64_t seq;             /* notification generation */
    uint32_t owner_ring;
    uint32_t refs;            /* handles + live Xm2vSharedEvent objects */
    pthread_mutex_t mu;
    pthread_cond_t  cv;       /* CPU wait_until */
    struct gpud_event *next;
};
```

- `xm2v_shared_event_new(dev)`：创建 `gpud_event`，`value = 0`，在 `ds->dev` 上创建唯一的
  `Xm2vSharedEvent*`；客户端 `obj[]` 存这个指针；事件表存它。
- `xm2v_shared_event_new_handle(ev)`：返回 `{nonce, event_id}` 的 **handle blob**，不再返回
  “本连接的对象 id”。blob 可以放进 `Xm2vSharedEventHandle` 的内部字段（客户端库补丁）。
- `xm2v_shared_event_new_with_handle(dev, handle)`：解析 blob，校验 `nonce == daemon->nonce`；
  在全局事件表里查 `id`；refs++，把同一个 `Xm2vSharedEvent*` 放进该客户端的 `obj[]`。
  同一个事件在不同客户端里可能对应不同的 `Xm2vSharedEvent*` 包装，但底层都指向 daemon 的同一对象。
- `signaled_value` / `set_signaled_value` / `wait_until` / `notify`：操作 `gpud_event.value` 和
  同一个 `Xm2vSharedEvent`；`wait_until` 在 wait 线程里用 `cv` 等待，`notify` 把回调分发给该
  handle 的客户端的 `sv_ctx`（不能用一个全局 `notified()` 的 token 直接 `sv_answer`，必须带客户端上下文；
  今天的 `notified()` 见 xnulinux 4a9ff2d server.c:147）。
- GPU 侧：`encode_signal_shared_event` / `encode_wait_shared_event`（main 的桥声明在
  `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h:287-289`）拿到的是同一个 `Xm2vSharedEvent*`，而所有客户端共享
  一个 `VkDevice`，所以不需要外部 semaphore export/import。dzn 有 `timelineSemaphore` 与
  `VK_KHR_external_semaphore_fd`（`gpu/dxg/README.md:42-43`）；runtime 的 SharedEvent 是不是 timeline semaphore
  〔未核实〕。
- **句柄释放**：`xm2v_shared_event_handle_release` 减 refs；`xm2v_shared_event_release` 减 refs；
  两者归零且没有在途 command/wait 时销毁事件。客户端 teardown 释放它持有的所有事件引用。
- **旧 daemon 的 handle**：nonce 不匹配视为无效，`new_with_handle` 返回 nil，不 crash、不误连到新事件。
- **安全**：handle 是能力（capability）。id 用随机 64 位而不是递增，nonce 防重启重放；不提供
  “按 id 列举事件”的 op。

### 6.3 插件侧需要补的序列化〔提议，未实现〕

`XcmSharedEventHandle` 必须实现 `NSSecureCoding`：

```objc
- (void)encodeWithCoder:(NSCoder *)c {
    [c encodeUInt64:self->_nonce forKey:@"nonce"];
    [c encodeUInt64:self->_eventID forKey:@"event"];
    [c encodeObject:self->_label forKey:@"label"];
}
- (instancetype)initWithCoder:(NSCoder *)c { ... }
```

`newSharedEventHandle` 把 server 返回的 `{nonce, event_id}` 存进 `XcmSharedEventHandle`；
`xcmDev_newSharedEventWithHandle` 新增一个 bridge call（例如
`xm2v_shared_event_new_with_handle_id(dev, nonce, event_id)`），不再把 server 对象 id 传回去。
改动点是插件的三处（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:1616-1631`、
`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:1672-1676`、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:3683-3690`）；
API 面是 `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h:369-382` 的 “Events & Fences” 段，桥实现是
`gpu/cpu-metal/src/m2v-bridge/src/lib.rs:2568-2657` 的 `xm2v_shared_event_*`。

### 6.4 fence〔提议，未实现〕

- `MTLFence` 是**设备内、命令缓冲区之间的排序**原语，Metal 不提供跨设备/跨进程的 fence handle〔未核实：
  复核没有查 Metal 的文档或反编译〕。因此 `Xm2vFence` 不需要全局表：每个客户端的 `xm2v_fence_new` / `release`
  留在自己的 `obj[]`，由 `ds->call_mu`（或队列锁）保护即可。
- 如果插件错误地把一个 fence 交给另一个客户端，单 daemon 应拒绝（对象 id 只在创建它的 `sv_ctx` 里有效），
  而不是让它指向别人的 fence。
- 跨进程的排序只用 `MTLSharedEvent`；fence 不参与 handle 传递。

---

## 7. 故障域：今天 vs 单 daemon

### 7.1 对照表（“今天”一列按 main 核对；“单 daemon”与“缓解”两列是提议）

| 故障 | 今天（每设备 fork） | 单 daemon | 缓解 |
|---|---|---|---|
| 客户端进程 `-9` | host 发 CLOSE；supervisor SIGTERM 子进程，确认后 revoke（`gpu/remote/gpud.c:18-23` 的说明） | CLOSE record；停止该客户端线程、释放对象、确认 | 其它客户端不受影响（测试 §9） |
| 客户端 ring 计数越界/畸形消息 | `bgr_io` 标 DEAD；只死该 ring〔未核实：复核没有读 ringio.c 的这段〕 | 同一套 `bgr_io`；只拆该客户端 | `sv_bad` 计数 + N 次后 teardown；fuzz |
| 客户端解码 SIGSEGV | 只死该 serving 进程 | **整个 daemon 死** | fuzz 门禁；`--isolate=metal` |
| 客户端卡在驱动调用 | 只卡该子进程；其它环继续 | 卡住共享设备/队列；watchdog 只能隔离线程 | 有界 wait + watchdog；最坏 device lost |
| 客户端卡过 host 的 1 s revoke | host 撤销子进程映射，只伤该进程（`host/gpu.c:234`、`host/gpu.c:250-288`） | **host unmap 整个 daemon 的映射；线程访问 ring 页 SIGBUS，全 daemon 死** | 在 1 s 前主动 `_exit(1)`（全死但可控）或 `--isolate=metal`；main 对 supervisor 自己的环已用另一手法挨过撤销（§1 第 5 条） |
| dzn device lost / device removal | 只丢该 serving 进程的设备 | **所有客户端一次丢设备** | 明确 `ds->lost` 路径、退出、launcher 重启；`--isolate=metal` |
| 显示环解析 bug | supervisor 死 → 所有环死 | display thread 死 → 进程死 | 显示解析 fuzz；保持小状态机 |
| daemon `-9` | supervisor 死，子进程 PDEATHSIG（`gpu/remote/gpud.c:394`）；host 全部 DEAD（`host/gpu.c:307-352`） | 同一进程死；host 全部 DEAD | 现有测试（客户端 <1 s 失败，`gpu/remote/README.md:241-243`） |
| viewer 卡/满 | publish 失败，答案 UNKNOWN | 同 | 非阻塞 publish；丢 doorbell 不丢帧 |
| record 队列满 | host `bh_gpu_open` 返回 `-ENOSPC`（`host/gpu.c:164-172`） | 同 | 已修复 |
| 内存 | 每进程独立 RSS，OOM 杀一个 | 一个进程扛所有客户端 | per-client 上限、rlimit、quarantine 计数 |

### 7.2 那个“1 秒 revoke”问题，必须写进设计

`host/gpu.c` 的 gpu_finish 在 `R_CLOSING` 后 1 秒强制（`host/gpu.c:234` 排 1 秒的 work，`host/gpu.c:250-288` 执行）：
`unmap_mapping_range(daemon_mapping, id * STRIDE, STRIDE, 1)`（`host/gpu.c:269`），把整个 daemon 的映射里该 ring
的页撤销。在今天，受害者是只服务该 ring 的子进程；在单 daemon，受害者是整个进程。〔main 补充：supervisor
自己服务的环被撤销时，`gpu/remote/gpud.c:2272-2309` 的处理函数换上匿名页，进程不死（1e78f91）。这说明“撤销
即 SIGBUS 即死”可以绕开；但 Metal 环的线程撤销后若继续解析匿名页里的数据，结果未定义，下面的规则仍是提议。〕

因此单 daemon 的 teardown 规则必须是〔提议，未实现〕：

1. 收到 CLOSE：设置 slot `CLOSING`；调用 `bgr_io_stop()`（新增，见 §8 M1）让读/写睡眠退出；
2. `pthread_timedjoin_np(tid, ..., 500 ms)`；
3. 如果 join 成功：按 §4.2 释放对象、`gpudev_closed()` 确认；正常路径。
4. 如果 join 失败（线程在驱动里）：**不要**继续等 host 的 1 s revoke；记录 `QUARANTINED`，
   立即 `_exit(1)`（或至少停止服务并让 launcher 重启）。理由：host revoke 后该线程访问 ring 页会
   SIGBUS，而 SIGBUS 的时机和位置不可控；主动退出至少保证 host 把所有环标 DEAD、客户端在 1 s 内失败，
   不会留下半死的共享设备。
5. `--isolate=metal` 保留今天的行为：卡住只死一个子进程，supervisor 和其它环继续。

`--isolate=metal` 不是迁移残留，而是单 daemon 的安全阀。验收要求它在单 daemon 默认开启后仍然可用，
并且 launcher 能一键切回。

---

## 8. 迁移步骤（每一步都可单独回退）〔提议，未实现〕

默认值策略：M0-M3 默认 `--mode=fork`（今天的行为）；M4 起默认 `--mode=single` 只在验收通过后切；
`--mode=l1` 是“一个进程、每客户端一个 `Xm2vDevice`”的中间模式，用于定位共享设备问题。
环境变量/参数名建议 `--mode=fork|l1|single`，`--isolate=metal` 等价于把 `fork` 作为 single 的兜底。

### M0 — 只重构状态，不改行为

文件/函数：

- `gpu/remote/gpud.c`：引入 `struct gpud`、`gpud_slot`、`gpud_client`；把 `kid[]`（on_record、reap、shutdown_rings：
  `gpu/remote/gpud.c:2123`、`gpu/remote/gpud.c:2087`、`gpu/remote/gpud.c:2313`）和 `disp[]`（display_open、display_unmap、
  display_drain、display_present、display_answer：`gpu/remote/gpud.c:1718`、`gpu/remote/gpud.c:1336`、
  `gpu/remote/gpud.c:1630`、`gpu/remote/gpud.c:1587`、`gpu/remote/gpud.c:1357`）合并到 `slots[]`；main 还有 `cap[]`
  （capture ring）要一并考虑；serve_ring 的 fork 路径保留。
- `gpu/remote/gpudev.c`：gpudev_open/next/map/bell/kick/closed/child 不变（`gpu/remote/gpudev.c:60`、
  `gpu/remote/gpudev.c:262`、`gpu/remote/gpudev.c:288`、`gpu/remote/gpudev.c:311`、`gpu/remote/gpudev.c:330`、
  `gpu/remote/gpudev.c:343`、`gpu/remote/gpudev.c:374`）。
- 日志行保持字节级一致：`ring %u (%u bytes): process %d`（`gpu/remote/gpud.c:2233`）、`display ring served here`
  （`gpu/remote/gpud.c:1749`）、`ring %u closed`（`gpu/remote/gpud.c:2110`）。原稿说 `gpu/dxg/scripts/ws-metal-trial.sh`
  会 grep 这些行〔已被取代：main 的 ws-metal-trial.sh 里没有这几行的 grep，复核查过；保持一致仍可方便读日志的人〕。
- 测试：`gpu/remote/scripts/test-loopback.sh dzn lvp`、`sudo tests/gpu/run.sh` 全 PASS。
- 出口：进程模型、日志、ABI 全不变；所有既有测试通过。

### M1 — 每客户端上下文 + 单进程（每客户端一个设备）

新文件（gpu/remote 下，提议）：

- `sv.h`、`sv.c`：`struct sv_ctx`、`sv_client_new/free`、`sv_serve_one`、`sv_note_progress`。
- §4.3 的 xnulinux 补丁（下一个编号）。
- `gpu/remote/scripts/build.sh`：照现有方式由 `gpu/dxg/scripts/xnulinux.sh` 打补丁，再 gen.py、gcc。
- `gpu/remote/ringio.h`、`gpu/remote/ringio.c`：新增 `bgr_io_stop()`（`io->stop = 1; wake_own(io);`），
  usable()/ready()/spin() 在 stop 时返回不可用；不写 `DEAD`。（现有函数：`gpu/remote/ringio.c:46`、
  `gpu/remote/ringio.c:68`、`gpu/remote/ringio.c:93`、`gpu/remote/ringio.c:99`。）
- `gpu/remote/gpud.c`：gpud_io、gpud_recv、gpud_send、gpud_spawn 变成 `sv_ctx` 感知；serve_ring →
  `gpud_metal_thread()`；`pthread_create` 每环一个；reap 改为 `pthread_join` 或 `ctl_fd` 通知。
- `server.c` 的 `serve()` 里 `OP_xm2v_device_open` 仍调用 `xm2v_device_open`（每客户端一个设备），
  只把 `obj[]`/`rbuf`/解析状态变成 per-client；这是 L1 模式。
- 对象回收：`sv_set` 记录 kind/live；`sv_client_free` 逆序 release；wait job 持 `sv_ctx` 引用。

测试：

- 3 个客户端并发 t2；两个客户端故意都使用 id 1..16，各自 `get_bytes` 必须返回自己的数据。
- `kill -9` 客户端 2，客户端 1/3 再跑 100 次 commit+wait，0 失败；daemon 只记一条该 ring 的 dead。
- 断环：一个客户端写越界 head；只有该 ring DEAD（`gpu/remote/ring.h` 的 `bgr_avail`）。
- 100 次 open/close：`/proc/PID/fd`、`/proc/PID/task` 回到基线；无泄漏槽位。

出口：上述全过；空 commit+wait 中位数不超过 fork 模式的 1.5 倍。

### M2 — 一个共享 `Xm2vDevice`

新文件（gpu/remote 下，提议）：

- `ds.h`、`ds.c`：`struct device_session`、`ds_acquire/ds_release`、`ds_lost`、`ds_broadcast_loss`。
- `server.c` / `sv.c` 拦截 `OP_xm2v_device_open`（见 §4.4）；`xm2v_device_release` 是 client.c:414 的
  no-op，所以没有 release op 要拦，`ds_release` 在客户端 teardown 时调用。
- `gpud_metal_thread` 在第一次 device open 时 `ds_acquire`；客户端 teardown `ds_release`。
- 设备丢失检测：桥返回 false 时读 `xm2v_last_error()`，匹配 `DEVICE_LOST`/`device removed`；
  更稳妥的是在 `xnu_m2v.h`/`lib.rs` 加 `bool xm2v_device_lost(const Xm2vDevice *)`。
- 退出策略：`ds->lost` 后所有 METAL ring 标 DEAD、唤醒 wait；按 §7.2，先 mark_dead / 让 host 走 gpu_release，
  然后 `_exit(1)`。显示环也 DEAD；viewer link 发 BYE。

测试：

- t2/t3/bench 在 1、2、4、8 个并发客户端下；记录每个客户端的 commit+wait 中位数。
- 注入 device lost（编译开关 `GPUD_TEST_HOOKS` + 环境 `BERINGIA_GPUD_FAULT=device_lost`）：
  所有客户端下一次 wait 失败，daemon 退出，host 全部 DEAD，无 panic。
- 如果共享设备吞吐 < 各客户端之和的 1.3 倍：停在 M1/L1，不改默认。

### M3 — 共享事件与 fence

文件/函数：

- `events.c`（gpu/remote 下，提议；或并入 `ds.c`）：`gpud_event` 表；`gpud_event_new/from_handle/release`。
- `server.c` 的 `OP_xm2v_shared_event_new`、`OP_xm2v_shared_event_new_with_handle`、
  `OP_xm2v_shared_event_new_handle`、`release`、`signaled_value`、`set_signaled_value`、
  `wait_until`、`notify`（生成的 gen_server.inc 在 :668 起的一段）改为走全局表。
- client 侧（生成的 gen_client.inc，:995 起的 shared-event 段）：handle 不再是 server 对象 id，而是
  `{nonce, event_id}`；本地 `struct xh` 存 blob。
- `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h` 的 “Events & Fences” 段：新增
  `xm2v_shared_event_new_with_handle_id`（或让 `Xm2vSharedEventHandle` 变成 16 字节 blob）；
  `lib.rs` 的 `xm2v_shared_event_*` 实现。
- 插件的 `XcmSharedEventHandle`：实现 `NSSecureCoding`；`XcmSharedEvent.newSharedEventHandle` 保存
  `{nonce, event_id}`；`xcmDev_newSharedEventWithHandle` 用新 bridge call。
- fence：不改跨进程语义；`xm2v_fence_new/release` 留在 per-client 表。

测试：

- 客户端 A 创建 shared event；导出 handle（测试里直接传 blob，真实路径用 `NSKeyedArchiver`）；
  客户端 B `newSharedEventWithHandle`；A 设置 value，B wait 成功；反向同理。
- GPU signal/wait：A 的 command buffer signal，B 的 command buffer wait，同一个设备完成。
- 旧 nonce handle：`new_with_handle` 返回 nil，不 crash。
- 事件 refs：A/B 都 release 后事件销毁；只有一个 release 时仍可用。

### M4 — 去掉 Cut 1 的 memfd readback，显示线程直接用 VkImage

先做 4a（表与单进程注册），再做 4b（真正的单图像 alias）：

**4a：替换 Cut 1 的 CPU 副本**

- 当前 `xm2v_texture_display_register` 做三件事：`memfd_create` → `xm2v_texture_get_bytes` 读回 →
  `bgr_gpud_image_register` 送 fd（main：`gpu/remote/gpud.c:895-1010`；main 还有 fused 与 upload 两条，
  memfd 在 `gpu/remote/gpud.c:1029`、`gpu/remote/gpud.c:1103`，4a 要一起替换）。单 daemon 改成：
  - 客户端线程直接 `gpud_image_register(gpud, ring, surface_id, seed, desc, tex)`；
  - 表项存 `Xm2vTexture*` / dzn `resource_id` / VkImage / memory，不存 memfd、不存 `shm`；
  - 不再调用 `xm2v_texture_get_bytes`，不再 `socketpair`/`SCM_RIGHTS`。
  - `bgr_gpud_ring_id()` 必须按 `sv_ctx`/TLS 取 ring，不能用进程全局 `ring_id`。
- 删除 on_record 里的 `socketpair`、`kid[].img_fd`、display_image_recv、shutdown_rings 里的 channel 关闭；
  `bgr_gpud_image_register` 在 single 模式下变成上述直接调用；`--isolate=metal` 仍保留 Cut 1 的 socket 版本
  （或在隔离模式里用 OPAQUE_FD import）。
- display_image_find/put/drop_ring/lookup 改为 §5.2 的全局 `(surface_id, plane)` 表 + owners
  （现有函数：`gpu/remote/gpud.c:610`、`gpu/remote/gpud.c:673`、`gpu/remote/gpud.c:755`、`gpu/remote/gpud.c:1181`）。
- display_present 查到的 image 直接在同一个 `VkDevice` 上 copy 到 viewer。
- 显示环从 supervise() 主循环移到 `gpud_display_thread()`；viewer_link 的 pollfds/polled/publish
  全部在 display thread；主线程只 poll `dev_fd`、`sfd`、`ctl_fd`。
- 测试：PRESENT 带已注册图像 → `SHOWN`；seed 不符 → `UNKNOWN`；客户端死亡 → 图像被 drop；
  两个 ring 注册同一 surface → owners 两位、任一 ring 的 PRESENT 都通过；`/proc` 里不再有
  `beringia-display` memfd。

**4b：一 IOSurface 一 image**

- `xm2v_texture_display_register` API 已经存在（`gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h:397`），不需要再发明
  `xm2v_texture_new_iosurface`；4b 改的是 daemon/runtime 内部：同一个 `(surface_id, plane)` 的第二次注册返回
  **同一底层 image 的 texture 包装**（refcount），而不是第二份 image。
- `lib.rs`：为 IOSurface texture 记录 `surface_id/plane/seed`；单设备下查 `(surface_id, plane)`，
  已存在则返回共享 image 的 texture 包装（refcount），不存在才创建。
- gen.py 生成的 gen_ops.h / gen_client.inc / gen_server.inc 已经有 `xm2v_texture_display_register` 的 op；把 handler
  指向 `gpud_image_register`。
- 插件的 `XcmTexture.registerDisplayImage` 已经由 `syncFromIOSurfaceIfNeeded` / `syncToIOSurface` 调用；4a 去掉它
  内部的读回，4b 让同一 surface 的第二个 texture 共享 image。
- 显示：`XcmCommandBuffer._flushIOSurfacesOnce` 对 daemon-resident 的显示 surface 跳过
  `syncToIOSurface`，除非有 CPU 消费者。
- 测试：WindowServer 和一个 app 包同一 IOSurface，daemon 表只有一条 image；两个 ring 都是 owner；
  PRESENT 显示的是同一张图；seed 更新后旧 PRESENT 变 `UNKNOWN`。

出口：`gpu/remote/display.h` 的三种状态计数合理（`shown/unknown/dropped`），answer 按 seq 顺序，guest 从不等待；
`viewer_link` 的 BYE/重连/SIGKILL 探测保持（`gpu/remote/viewer_link.h:74` 起的 “Lifecycle and the cases it must
survive”）。

### M5 — 默认切换与 launcher

- `gpu/remote/gpud.c` 的 main()（`gpu/remote/gpud.c:2724`）增加 `--mode=fork|l1|single`；默认先 `fork`，验收后 `single`。
- 启动和结束 gpud 的地方仍适用（一个进程持有设备）。〔已被取代：原稿说 `scripts/run/boot.sh:292`，main 的
  boot.sh 不启动 gpud；main 由 `scripts/run/p1/run-p1.sh:92-95` 与 `gpu/dxg/scripts/ws-metal-trial.sh:230-232` 启动，
  `scripts/run/stop.sh:93` 用 `fuser -k -TERM` 结束。〕
- `--isolate=metal` 走 M1 的 fork 路径，但不创建共享设备；image channel 保留。
- 出口：完整 boot 矩阵 + 30 分钟 soak + 失败注入全过，才把默认从 `fork` 改成 `single`。

---

## 9. 失败模式与测试〔提议，未实现；“检测”一项按 main 核对〕

### 9.1 客户端 `-9`

- 检测：host 在进程死亡时把 ring 置 `CLOSING`/发 CLOSE（`host/gpu.c:215`，bh_gpu_close；kext 侧
  `kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:20` 的说明）。
- 单 daemon：slot 进入 `CLOSING`；`bgr_io_stop`；join；`sv_client_free` 逆序 release；`IOC_CLOSED`；
  image/event owner 清除。
- 测试：
  - 现有 `gpu/remote/scripts/test-loopback.sh` 的 `kill -9` 客户端/服务进程/daemon 三项必须继续 PASS
    （`gpu/remote/scripts/test-loopback.sh:34-36`）。
  - 新增 3 客户端测试：kill 2 号，1/3 继续 100 次 commit+wait 0 失败；daemon 日志恰好一条该 ring dead。
  - `tests/gpu/run.sh` 的 stand-in 客户端加入多 ring 版本。

### 9.2 daemon `-9`

- 检测：`/dev/beringia-gpu` 文件释放，gpu_release（`host/gpu.c:307-352`）把所有 `R_OPEN` 标 DEAD、`R_CLOSING`
  标 CLOSED，并叫醒 guest。
- 单 daemon：没有子进程；所有 ring 一起 DEAD；viewer link 随进程消失（socket 由下一个 daemon
  `bind()` 探测并 unlink，`gpu/remote/viewer_link.h:84` 的 “Socket cleanup”）。
- 测试：现有 `test-loopback.sh` 的 daemon kill；验收客户端 <1 s 失败，无 panic，重启只服务新 open。

### 9.3 设备丢失（dzn device removed / `VK_ERROR_DEVICE_LOST`）

- 检测：`ds->dev` 上任何 `xm2v_*` 返回 false 且 `xm2v_last_error()` 为设备丢失；或新增
  `xm2v_device_lost()`；或 `vkDeviceWaitIdle` 返回 `VK_ERROR_DEVICE_LOST`。
- 动作：`ds->lost = 1`；所有 METAL slot `mark_dead`（header DEAD + kick）；唤醒所有 wait job
  （`answer_status` 返回失败）；drop 所有 image/event；关闭设备；`_exit(1)`（或停止接受新 open）。
  显示环也 DEAD；viewer BYE。
- 测试：
  - `BERINGIA_GPUD_FAULT=device_lost`（仅 `GPUD_TEST_HOOKS` 编译）让第一次 submit 返回 lost。
  - 期望：所有客户端下一次 wait 失败；daemon 退出码 1；host stats 的 open 归零；无 panic；
    重启后新 open 正常。
  - 对照：`--isolate=metal` 下只有一个客户端 lost，其它继续。

### 9.4 卡住的客户端线程（SIGBUS 门禁）

- 检测：watchdog 看 `progress_ms`；CLOSE 后 `pthread_timedjoin_np` 500 ms 失败。
- 动作：按 §7.2，在 host 1 s revoke 前主动退出，避免任意 SIGBUS；日志写
  `ring N quarantined: exiting before the host revokes the mapping`。
- 测试：`GPUD_TEST_HOOKS` 注入一个在 bridge 调用里 `sleep(5)` 的客户端；期望 daemon 在 ~500 ms
  退出、host 全部 DEAD、无 SIGBUS；`--isolate=metal` 下只死该子进程。

### 9.5 显示路径

- 缺图像 / seed 不符 / geometry 不符 → `UNKNOWN`，viewer 用 framebuffer；不阻塞 guest。
- viewer socket 满/未连接 → `publish` 失败，答案 `UNKNOWN` 或丢 answer 计数；下一帧继续。
- 图像表满 → 最旧淘汰；被淘汰的 surface 答 `UNKNOWN`。（原稿写 128 条；main 的表大小是 DISPLAY_IMAGES，
  `gpu/remote/gpud.c:597`，具体值复核没有记。）
- 测试：假 PRESENT（loopback 或 `tests/gpu`）覆盖 `SHOWN/UNKNOWN/DROPPED` 计数与 seq 顺序；
  display_drain 的分段/跨环边界（`gpu/remote/ring.h` 的 padding）用 ringtest 式的随机切分（`gpu/remote/test/ringtest.c`）。

### 9.6 fuzz 与 soak

- fuzz：把 ring 字节随机变异（长度、op、对象 id、`len` 越界、负 padding），跑 30 分钟；
  0 daemon exit、0 `abort`、`sv_bad`/`sv_fail` 有界。
- soak：30 分钟，`beringia_present=1`，一个客户端每秒 churn 2 个 ring，display ring 空闲；
  fd 数、线程数、RSS 在首分钟后平坦；无 `QUARANTINED`；host 的 stats（`host/gpu.c:563-587`）
  的 open 在 churn 间回到 0。

---

## 10. 验收标准〔提议，未验证〕

单 daemon 可以成为默认，必须同时满足：

**功能**

1. `gpu/remote/scripts/test-loopback.sh dzn` 的 ringtest、t2、t3、bench、三个 `kill -9` 全 PASS。
2. `sudo tests/gpu/run.sh` 全 PASS；host 模块的 open/close/revoke 行为不变。
3. 3 个以上客户端并发 t2；对象 id 冲突测试通过；一个客户端死亡不影响其它客户端的下一次
   commit+wait。
4. `display ring` 的 PRESENT 按 seq 顺序回答；有注册图像且 viewer 接帧时 `SHOWN`，
   缺图/seed 不符时 `UNKNOWN`；guest 从不等待答案。
5. 两个客户端通过 `MTLSharedEventHandle`（真实 `NSKeyedArchiver` 路径）共享一个计数器；
   GPU signal/wait 跨客户端生效；旧 nonce 的 handle 干净失败。
6. 同一 IOSurface 在两个客户端注册时，daemon 表只有一条 image（或明确记录 4b 未完成时的
   两 image 退化），owners 正确；PRESENT 的 ring 检查有效。

**故障**

7. `kill -9` 一个客户端：其它客户端继续；该 ring DEAD；无 serving 线程/对象表残留。
8. `kill -9` daemon：所有客户端 <1 s 失败；无 panic；重启只服务新 open。
9. 设备丢失注入：所有 METAL 客户端下一次 wait 失败；daemon 退出；host 全部 DEAD；
   `--isolate=metal` 下只丢一个客户端。
10. 卡住客户端线程：daemon 在 host 1 s revoke 前退出，不出现 SIGBUS；日志可定位。

**性能**

11. 空 commit+wait（10,000 次）中位数 ≤ 100 µs（ADR stage 1 的目标，`docs/adr/0008-remote-metal-device.md:147`），且 ≤ 同会话
    fork 模式的 1.5 倍；4 客户端并发时 ≤ 单客户端的 2.5 倍。
12. 4 MB texture `get_bytes` ≤ fork 模式的 1.5 倍；idle 10 s 无 doorbell，daemon CPU 时间
    与 fork 模式同量级；19 个 idle ring 的 RSS 小于 19 个 fork 进程 RSS 之和。

**Boot / 迁移**

13. 一次完整 trial（`gpu/dxg/scripts/ws-metal-trial.sh`）：19 个 ring 打开（2026-12-03 run `20261203-233403` 的数字，
    `docs/research/2026-12-03-display-gate.md:16-17`），WindowServer 存活，0 crash report，`trial/gpud.log` 无
    `abort`/`died of signal`/`record queue full`；显示环 `display ring served here` 出现一次。原稿还要求
    “`transaction_begin` 是否仍为 0 与 T13 结论一致”〔已被取代：presents 已经流动，见 §2.2 最后一行〕。
14. `--mode=fork` 与 `--isolate=metal` 在 single 默认后仍可用，且行为与今天一致；
    `host/gpu.c` ABI、ring ABI、`host/include/beringia/gpu_dev.h` ioctl 编号未变。

---

## 11. 风险与未决问题

1. **共享 `VkDevice` 的线程安全**（最高风险）：runtime 的 descriptor pool、shader cache、
   `vkResetCommandPool` 没有可重入承诺〔未核实〕。用 `call_mu` + 每队列 `submit_mu` 起步；若 2/4/8 客户端
   测量不达标，停在 L1（每客户端一个设备、一个进程）。
2. **一个故障域**：客户端解码 SIGSEGV、dzn device lost、驱动死锁都会带走所有客户端。
   缓解只有 fuzz、watchdog、`--isolate=metal`；不能假装消除。
3. **1 秒 revoke 的 SIGBUS**：见 §7.2。必须在迁移里实现“join 失败就主动退出”，否则单 daemon
   会在 host revoke 时随机崩溃。〔main 已有的绕开手法见 §7.2 的补充。〕
4. **`MTLSharedEventHandle` 的实际传递路径**：`XcmSharedEventHandle` 目前不是 `NSCoding`
   （`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:1616-1631`）；需要确认 WindowServer/Chrome 用的是
   `NSKeyedArchiver` 还是别的 XPC 编码〔未核实〕；桥的 `SharedEvent` 是否真是 timeline semaphore 也要在
   lib.rs/runtime 里核对〔未核实〕。
5. **“一 IOSurface 一 image”需要 texture alias**：如果 runtime 不能返回共享 image 的 texture 包装，
   4b 只能退化为 4a（每 ring 一份 image），功能正确但不是 ADR 的目标；需要在 metal2vulkan 层加
   refcount 包装。
6. **显示 readback 仍是 shm**：单设备省掉 OPAQUE_FD，但 viewer 仍是 memfd，1080p 至少一次
   GPU→CPU 拷贝；dzn 没有 dma-buf（`gpu/dxg/README.md:55`），零拷贝要等 stage 4/驱动变化。
7. **插件跳过 `syncToIOSurface` 的安全性**：如果还有 CPU 消费者（截图、其它进程读 IOSurface），
   跳过 readback 会让它们看到旧内容；需要按 surface 的消费者计数或显式标记。（ADR 也把“stage 3 里有哪些
   CPU 读者”列为开放问题：`docs/adr/0008-remote-metal-device.md:470`。）
8. **内存归属**：xnulinux 4a9ff2d proto.h:17 的 `XR_MAX_MSG` 是 4 GiB + 1 MiB；单进程里一个客户端可以请求巨大
   分配。需要 per-client 上限、daemon 总预算、rlimit；否则一个客户端 OOM 杀全 daemon。
9. **`BERINGIA_GPU_MAX_RINGS = 64`**（`host/include/beringia/gpu_dev.h:34`）：一个进程 64 个线程 + wait 线程池；
   线程栈和 fd 预算要测。（xnulinux 的 wait 线程栈是 256 KiB，server.c:143。）
10. **T13 与单 daemon 解耦**：原稿写“单 daemon 不会让 `transaction_begin` 出现”〔已被取代：presents 已经流动，
    P1 run `20261206-025613`，`docs/plan.md:21`〕；单 daemon 与显示 gate 仍是两件独立的事。

---

## 12. 与 stage 2/3/4 的关系（本设计没有做的事）

- **stage 2（WindowServer/apps 在远端设备、VRAM 路径）**：WindowServer 的 Metal 设备打开和 19 个 ring
  已经在 trial 里出现（`docs/research/2026-12-03-display-gate.md:16-17`）。原稿写“present 仍走 framebuffer”
  〔已被取代：WindowServer 经显示环 present，P1 run `20261206-025613`，`docs/plan.md:21`〕。本设计不改变 stage 2 的
  设备创建方式，只把 stage 3 的 daemon 合并。
- **stage 3（单 daemon、显示 pipe、VBL）**：本设计覆盖单 daemon 的对象模型、图像表、共享事件、故障域与迁移。
  原稿列的“未实现”项，到 main `64fe36b` 的状态：
  - 去掉 Cut 1 的 `xm2v_texture_get_bytes` 读回和 memfd/socketpair，直接注册 `VkImage`：仍未做（fused readback
    与 upload register 减少了读回，见 §1 第 4 条）；
  - 真正的“一 IOSurface 一 image” alias：仍未做；
  - 显示 pipe 的 `transaction_begin`（T13 gate）：已通（presents 流动，见上）；
  - 插件对 daemon-resident surface 跳过 `syncToIOSurface`：仍未做（Z1 协议草案提议了它，
    `docs/research/2026-12-06-zero-copy-protocol.md:3-7`）；
  - kext 读取并发送非零 `PRESENT.seed`：已做（`kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:744`，249c19d）；
  - `MTLSharedEventHandle` 的 `NSCoding` 与跨进程传递：仍未做（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:1616-1631`）。
- **stage 4（XNU 页里的 buffer，零拷贝）**：本设计不实现；`gpu/dxg/README.md:48` 记录 dzn 缺
  `VK_EXT_external_memory_host`；原稿说 `VK_KHR_external_memory_fd` 在 WSL 上接的是 NT handle 而不是任意 Linux fd
  〔未核实：README 只列出该扩展存在（`gpu/dxg/README.md:43`）〕；把 Linux 页映射进 XNU 仍被 ADR 0008 item 2 的
  rejection note 挡住（`docs/adr/0008-remote-metal-device.md:101-103`）。stage 4 的设计见
  `docs/research/2026-12-04-stage4-zerocopy.md`。

---

## 13. 关键文件索引（main `64fe36b`）

| 主题 | 文件:行（函数） |
|---|---|
| 当前 supervisor / fork | `gpu/remote/gpud.c:2394`（supervise）、`gpu/remote/gpud.c:2123`（on_record）、`gpu/remote/gpud.c:387`（serve_ring）、`gpu/remote/gpud.c:2087`（reap）、`gpu/remote/gpud.c:2313`（shutdown_rings） |
| 显示环 | `gpu/remote/gpud.c:1718`（display_open）、`gpu/remote/gpud.c:1630`（display_drain）、`gpu/remote/gpud.c:1587`（display_present）、`gpu/remote/gpud.c:1357`（display_answer）、`gpu/remote/gpud.c:1336`（display_unmap） |
| 图像表 | `gpu/remote/gpud.c:610`、`gpu/remote/gpud.c:673`、`gpu/remote/gpud.c:755`、`gpu/remote/gpud.c:772`、`gpu/remote/gpud.c:824`、`gpu/remote/gpud.c:1181`、`gpu/remote/gpud.c:1002`（依次 find、put、drop_ring、recv、register、lookup、display_register） |
| 撤销的处理 | `gpu/remote/gpud.c:2272-2309`（on_ring_sigbus） |
| ring I/O | `gpu/remote/ringio.c:154`（bgr_io_read）、`gpu/remote/ringio.c:177`（bgr_io_write）、`gpu/remote/ringio.c:120`（sleep_for）；`gpu/remote/ring.h` |
| 设备/记录 | `gpu/remote/gpudev.c:60`、`gpu/remote/gpudev.c:262`、`gpu/remote/gpudev.c:288`、`gpu/remote/gpudev.c:311`、`gpu/remote/gpudev.c:330`、`gpu/remote/gpudev.c:343`、`gpu/remote/gpudev.c:374`；`host/gpu.c:118`（bh_gpu_open）、`host/gpu.c:190`（bh_gpu_kick）、`host/gpu.c:215`（bh_gpu_close）、`host/gpu.c:250`（gpu_finish）、`host/gpu.c:307`（gpu_release）、`host/gpu.c:488`（gpu_ioctl） |
| xnulinux server | xnulinux 4a9ff2d server.c:36-48、:53-59、:86-97、:135-147、:166-182；gen_server.inc 的 event/fence 段（:668 起） |
| xnulinux client | xnulinux 4a9ff2d client.c:66、:111-124、:183、:414；gen_client.inc 的 shared-event 段（:995 起） |
| 桥 API | `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h:369-382`（Events & Fences）、`gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h:397`（display_register）；`gpu/cpu-metal/src/m2v-bridge/src/lib.rs:2568-2670` |
| 插件 | `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:1616-1631`、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:1672-1676`、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:3683-3690`、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:3028-3129`（newTextureIOSurface）、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:640-781`（两个 sync）、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:2457-2475`（_flushIOSurfacesOnce） |
| viewer | `gpu/remote/viewer_link.h`、`gpu/remote/viewer_link.c`；`gpu/remote/gpud.c:1380`（display_publish） |
| 构建 | `gpu/remote/scripts/build.sh`；`gpu/dxg/patches/xnulinux/`；`gpu/dxg/scripts/xnulinux.sh` |
| 测试 | `gpu/remote/scripts/test-loopback.sh`；`gpu/remote/test/ringtest.c`、`gpu/remote/test/bench.c`；`tests/gpu/run.sh` |
| ADR | `docs/adr/0008-remote-metal-device.md`（item 2：:101-103；item 5：:133-140；stage 3：:122-128；Risks：:155-161；开放问题：:463-475）；`docs/adr/0009-two-instances.md` |
