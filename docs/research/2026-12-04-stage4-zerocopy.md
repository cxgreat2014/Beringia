<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Stage 4：把 buffer 放进 daemon 可映射的 XNU 页（零拷贝设计）

日期：2026-12-04（设计草稿）。**这是研究记录，不是现行设计。**2026-12-08 复核后收入 main。

## 复核说明（2026-12-08，main `64fe36b`）

- **来源**：gpu12 工作树里没有提交的草稿，2026-12-06 整理时救回（`rescue/gpu12-20261206/wip` 与
  `rescue/windows-gpu12-20261206/wip` 两份，逐字节相同）。原稿没有经过评审，原作者是先前的 agent。
- **读法**：凡写“今天”“当前”的地方，指 2026-12-04 的 gpu12 树。复核把每条现状陈述对到 main 的代码：
  〔main：…〕表示 main 里仍然如此（行号按 `64fe36b`）；〔已被取代：…〕表示 main 已经不是这样；〔未核实〕表示
  没有找到代码、反编译或运行证据。
- **§3 到 §10 是提议，main 都没有实现**：main 没有 host call 48-51、没有 mem 记录、没有 MEM_* 方法、没有 pmap
  dirty 的 hosted 补丁。其中的 ABI、数值、阶段和验收都是没有验证过的提议，不再逐条标注。
- **引用约定**：xnulinux 的文件不在本仓库，由 `gpu/dxg/scripts/xnulinux.sh` 按它第 8 行钉住的提交（下文写
  “xnulinux 4a9ff2d”）拉取；行号按该提交的原始文件。Apple 组件的反编译按 CLAUDE.md 的约定查 WSL 镜像
  `/home/solar/beringia-work/analysis/ghidra-dump/<Component>/`（源在 `r0/scratchpad/ghidra-dump/full/all/`）；
  XNU 源码查 `/home/solar/w/xnu-recover`。这三处都不在仓库里。
- **复核改了什么**：
  1. 引用全部改成 main 的行号，或改成钉住的 xnulinux 提交、反编译镜像。原稿的“本地副本”（agent 工作区路径）
     删掉。§2.1、§2.2 引的反编译文件和地址都在镜像里逐个核对过（文件在、地址对、所说的调用在）。
  2. **main 已有一个第二 mmap 窗口**，原稿写作时还没有：`/dev/beringia-gpu` 在偏移 1 TiB
     （`BERINGIA_GPU_GUEST_MAP_BASE`，`xnu/include/beringia/abi.h:226-231`）之上，按 PRESENT 带来的页表把 guest
     页映射给 daemon（`host/gpu.c:389-418`、`host/gpu.c:458-468`，b23fede）。它目前只用于一条默认关闭的显示实验
     路径（`gpu/remote/gpud.c:1413-1459`）；没开它的原因是缺少 CPU flush 的确认，曾看到全零、旧帧和写了一半的页
     （同处注释）。这个窗口与本文 §3.2 的设计不同：它按页表 PA 寻址、不绑定 ring、没有撤销；而且 host 并不强制
     只读：gpu_mmap 对这段偏移只要求 `VM_SHARED`（`host/gpu.c:458`），不拒绝 `VM_WRITE`、也不清 `VM_MAYWRITE`，
     fault 按 vma 自己的保护位插页（`host/gpu.c:401-414`）。只读只是 daemon 自己用 `PROT_READ` 去映射
     （`gpu/remote/gpudev.c:307`）；持有设备文件的进程（只能有一个，即 daemon，`host/gpu.c:289-305`）可以把能过
     `bh_phys` 的任何页表映射成可写。它还占用了
     本文提议的同一个偏移 `1 << 40`，所以 §3.2 的基址必须另选。
  3. 被 main 占用或改变的编号：kext user client 的 selector 3 已是 `BERINGIA_GPU_METHOD_OPEN_FLAGS`
     （`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.h:41`）；hosted 补丁 0064 已被 lazy TSC 补丁占用（hosted 补丁
     已排到 0068）；host call 44-46 已被 BeringiaFS 用掉（`xnu/include/beringia/abi.h:65-67`）。文中提议的编号据此
     改为“下一个空号”。
  4. 原稿 §5.2 说 `pmap_is_modified` 的签名“要在构建用的 xnu 源里复核”。复核查了：签名按物理页号，不带 `pmap_t`；
     这两个符号也不在 XNU 的 KPI 导出表里。见 §5.2。
  5. 原稿 R6 把 ADR 的 14-17 GB/s 说成 ring 的带宽，实际是 dzn 的 host-device 拷贝（`docs/adr/0008-remote-metal-device.md:24`），
     已改正。
  6. 原稿 §0 的阶段状态已过时，按 main 改写，见 §0。

本文只做设计，不改代码。目标是 ADR 0008 的 Stage 4：

> Buffers in daemon-mapped XNU pages | Half the bytes copied per frame of stage 3, at the same frame rate.
> （`docs/adr/0008-remote-metal-device.md:150`）

先把结论说清楚：**Stage 4 不是“完全没有拷贝”**。dzn 今天没有 `VK_EXT_external_memory_host`（`gpu/dxg/README.md:48`），
也没有可 `mmap` 的 `OPAQUE_FD`，所以 daemon 仍要把 guest 页的内容复制进它自己的 `VkBuffer`，GPU 写完后也要复制
回来。Stage 4 消掉的是 **ring 上的那份 payload 拷贝**（以及插件/协议里的打包、解包、fingerprint 读遍）。每方向从
2 份（ring + dzn 侧）降到 1 份（共享页 ↔ dzn），正好满足 ADR 的“一半字节”（这是按拷贝份数的推算，没有测过，
未核实）。ADR 本身也这样写：存到注册的 XNU 页里能省 ring 拷贝，省不了 upload（`docs/adr/0008-remote-metal-device.md:111-113`）。
真正零拷贝（guest 直接写 dzn 的 `pf io` 页，或 dzn 直接 import guest 页）还卡在两个未验证的前提上，见 §6。

---

## 0. 阶段 2/3/4 的未实现范围（原稿写于 2026-12-04；右边是 main 的现状）

- **Stage 2**：原稿：WindowServer / 应用在远端设备上的 VRAM 路径尚未完成；display pipe 已创建、VBL 已注册，但
  `transaction_begin` 仍为 0、`presents` 仍为 0（`docs/research/2026-12-03-display-gate.md:25`）。
  〔已被取代：WindowServer 经显示环 present，P1 run `20261206-025613` 2099 帧全部 present（`docs/plan.md:21`、
  `docs/current-issues.md:59`）。〕
- **Stage 3**：单 daemon、显示环、图像表的设计见 `docs/research/2026-12-04-single-daemon.md`。原稿说其中未实现的有：
  `xm2v_texture_new_iosurface`（图像表没有生产者，所有 PRESENT `UNKNOWN`）、一 IOSurface 一 image 的 alias、
  `MTLSharedEventHandle` 的 `NSCoding` 跨进程传递、插件对 daemon-resident surface 跳过 `syncToIOSurface`。
  〔main：图像表有生产者了，即 Cut 1 注册（`gpu/remote/gpud.c:895-1010`），另有 fused readback（d80fe60）与
  upload register（216ebb3）；其余三项仍未实现，见 single-daemon 记录的 §12。〕
- **Stage 4（本文）**：未实现的是：guest 页注册 ABI、host 的第二种 mmap 窗口、kext 的段枚举与撤销、
  daemon 的共享页绑定、pmap dirty-bit 查询、插件对 IOSurface/MTLBuffer 的零拷贝改造。dzn 侧的
  upload/download 拷贝仍保留。〔main：其中“host 的第二种 mmap 窗口”与“kext 的段枚举”各有一个只服务显示的
  先例，见复核说明第 2 条和 §2.1 末；其余仍未实现。〕

---

## 1. 为什么不能直接把 guest 页交给 dzn

| 能力 | 证据（main） | 后果 |
|---|---|---|
| `VK_EXT_external_memory_host` 缺失 | `gpu/dxg/README.md:48` 的扩展对照；device lane 里 98 个失败直接归因于它（`gpu/dxg/README.md:140`）。`VK_EXT_external_memory_host` 正是把一段 host 虚拟地址（`vkGetMemoryHostPointerPropertiesEXT`）导入 `VkBuffer` 的扩展 | 不能创建“指向 guest 页”的 `VkBuffer`；daemon 必须自己分配 Vk 内存并复制进去 |
| `OPAQUE_FD` 不可映射 | dzn 导出的 image 句柄是 `VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT`〔未核实〕；`gpud.c` 只对 regular file 做 `mmap`，并注明 dzn 的 OPAQUE_FD “not expected to be mappable”（`gpu/remote/gpud.c:740-746`）。这一点是推断，没有实测（未核实） | 不能把 GPU image 当 CPU 页直接读；显示路径仍要 readback 或 copy |
| 没有 dma-buf | `VK_EXT_external_memory_dma_buf` 不在 dzn 的扩展里（`gpu/dxg/README.md:55`）；WSLg 也没有 `linux-dmabuf`（`docs/adr/0008-remote-metal-device.md:25`） | 不能靠 dma-buf 做 GPU 与 guest 的共享 |
| dzn 的 host-visible 内存在高物理地址的 `pf io` | `docs/adr/0008-remote-metal-device.md:26-27`（“likely Hyper-V I/O space; not verified”） | 反向把 dzn 内存映射进 XNU 的可行性未验证；这是 §6 的“真正零拷贝”实验，不是本阶段的承诺 |

因此 Stage 4 的“零拷贝”准确说法是：**zero ring copy**。guest 与 daemon 共享同一批物理页，ring 只
传元数据（buffer id、脏范围、完成状态），payload 不再过 ring。

---

## 2. 源码事实（设计依据）

### 2.1 IOSurface 的存储本来就是多段池，不是一整块

（本节的反编译文件都在 `/home/solar/beringia-work/analysis/ghidra-dump/IOSurfaceKext/`，复核时逐个核对过地址与所说的调用。）

- `IOSurface::getMemoryDescriptor()` 直接返回对象 `+0x30` 的 `IOMemoryDescriptor`
  （IOSurface__getMemoryDescriptor.c，0xa4d6）；`IOSurface::internal_set_memory_descriptor` 把 descriptor 存进 `+0x30`
  并记录 `getDescriptorID`（IOSurface__internal_set_memory_descriptor.c，0xa444）。
- `IOSurface::getMemoryRegion()` 返回 `+0x28`（IOSurface__getMemoryRegion.c，0xa63c）；
  `IOSurfaceDeviceMemoryRegion::getMemoryDescriptor()` 返回 region 的 `+0x38`
  （IOSurfaceDeviceMemoryRegion__getMemoryDescriptor.c，0x13f80）。`getRegionPhysicalAddress()` 是
  `IOMemoryMap::getPhysicalAddress()` 的转发（IOSurfaceDeviceMemoryRegion__getRegionPhysicalAddress.c，0x1411e），
  说明 region 的物理地址来自一份映射，而不是一个固定 PA。
- 真正组装内存的是池：`IOSurfaceMemoryPool::newWiredMemoryDescriptorWithLength`
  （IOSurfaceMemoryPool__newWiredMemoryDescriptorWithLength.c，0x216a8）从 bucket 里取 `IOSurfaceDescriptorComponent`，
  用 `IOMultiMemoryDescriptor::withDescriptors` 拼成多段 descriptor；`IOSurfaceMemoryPoolBunch::newWiredMemoryDescriptorWithLength`
  只是按 task 找池（0x21638）。每个 component 在 `IOSurfaceDescriptorComponent::init` 里用
  `IOBufferMemoryDescriptor::inTaskWithOptions(NULL, options, size, 1)` 分配（IOSurfaceDescriptorComponent__init.c，
  0x20db0），再在 `setOptions` 里 `createMappingInTask` 到当前 task（0x20e34）。
- 这意味着：IOSurface 在 guest 里的 VA 是一份映射，背后是若干池段。原稿写“若干 4 KiB/2 MiB 的池段”，段的大小
  〔未核实〕。**任何注册 ABI 都必须支持段列表，不能假设一段连续 PA。**〔main 的佐证：一次探测看到 IOSurface 内存的
  第一段连续区只有一页 4 KiB（8294400 字节中的 4096），所以显示的 PRESENT 带的是页表而不是一个 PA
  （`gpu/remote/display.h:91-96`）。〕这也解释了为什么 ADR 0008 的 ring 用
  `IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task, kIOMemoryPhysicallyContiguous, ...)`
  是可行的特例（`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:489-492`），而 IOSurface 不能照抄。
- `IOSurfaceClient::mapInTask`（IOSurfaceClient__mapInTask.c，0x11830）正是用 `IOSurface::getMemoryDescriptor` +
  `IOMemoryDescriptor::createMappingInTask` 把 surface 映射进进程；插件拿到的 `IOSurfaceGetBaseAddress()` 就是这份
  映射的地址〔后半句是推断，未核实〕。因此 kext 以“该 task 的 VA 范围”注册，和 IOSurface 的官方映射路径是同一批页。

### 2.2 IOAccelSysMemory 已经能给出物理段；makeTask 只是 guest 自己的记账

- `IOAccelSysMemory::getPhysicalSegment` 不是空实现：对象 `+0x148` 为空时，它调用 `+0xd0` 指向的对象的 vtable
  `+0x138`，把 offset 和 cache mode（从 `+0x28` 所指对象的 `+0x9c0` 读）传进去，返回 PA 和长度；`+0x148` 非空时
  调用它的 vtable `+0x158`（`/home/solar/beringia-work/analysis/ghidra-dump/IOAcceleratorFamily2/IOAccelSysMemory__getPhysicalSegment.c`，
  0x54fe2，复核时核对过）。`+0xd0` 的具体字段类型不在 KDK 头里（我们的 `IOAccelSysMemory` 声明只有虚函数和
  opaque padding），但 dump 的调用形状（offset → (PA,len)）与 memory descriptor 的 `getPhysicalSegment` 一致〔这是
  推断，未核实〕；fallback 只是调用这个基类实现，不依赖字段布局。
- 但 `BeringiaSysMemory` 今天没有覆写它：类声明只有 `getLength/prepare/wire/setTag/getTag`
  （`kexts/BeringiaFramebuffer/BeringiaIOAF2Aux.h:373-381`），实现里的 `getLength/prepare/wire` 也只是转发
  （`kexts/BeringiaFramebuffer/BeringiaIOAF2AuxStubs.inc:148-173`）。〔main：仍然如此。〕Stage 4 若走 IOAccelSysMemory
  路线，需要补一个覆写；本文选的是更直接的 VA 注册（§3.3），把这条留作 fallback。
- `BeringiaAccelerator::newSysMemory()` 返回 `new BeringiaSysMemory`
  （`kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:1652-1656`）；`BeringiaAccelerator::makeTask()` 建了一个 1 TiB 的
  `IORangeAllocator`，保留 0 页，供 display transaction 的 GPU 地址记账（`kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:1557-1605`）。
  远端 dzn 有自己的 GPU VA，**这个 guest VA 只用于显示事务的 bookkeeping，Stage 4 不改 makeTask**；buffer 的注册
  不需要它。〔main：仍然如此，注释也写明“The address is bookkeeping for a remote GPU here”。〕
- `BeringiaDisplayPipe::presentSurface` 已经在用 `surface->getMemoryDescriptor()` 和 `descriptor->map()` 把 IOSurface
  行拷进 framebuffer（`kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:379-420`），证明“kext 能拿到 surface 的
  descriptor”这条路径是通的。〔main：仍然如此。kext 现在还为 scanout surface 建页表，交给 PRESENT
  （`gpu/remote/display.h:91-99`）。〕

### 2.3 host 的映射/撤销模型可以直接复用

- `host/gpu.c` 的 ring 已经是一个“PA 段 → 用户 mmap → 可撤销”的完整实现：bh_gpu_open 校验 ring 在一个
  `bh_phys` 范围内（`host/gpu.c:118-187`）；gpu_fault 按 `vmf->pgoff` 算 ring id 和页内偏移，`vmf_insert_pfn` 填
  write-back 页（`host/gpu.c:420-445`）；gpu_mmap 只允许同一个 ring 的起点、`VM_SHARED`，并设
  `VM_PFNMAP|VM_IO|VM_DONTEXPAND|VM_DONTDUMP`（`host/gpu.c:451-486`）。〔main：仍然如此；gpu_mmap 现在多一个分支：
  偏移在 1 TiB 以上时映射显示 PRESENT 的 guest 页表（`host/gpu.c:460-468`），见复核说明第 2 条。〕
- 撤销在 work item 里做，因为 `unmap_mapping_range` 会睡：gpu_finish 先置 `live=false`，再
  `unmap_mapping_range(daemon_mapping, id*STRIDE, STRIDE, 1)`，最后写 state word（`host/gpu.c:250-288`）。gpu_release
  （daemon 文件关闭）把每个 ring 标 DEAD/CLOSED 并写 guest 的 state word（`host/gpu.c:307-352`）。〔main：仍然如此。
  guest 页表窗口的映射没有对应的撤销，它不属于任何 ring。〕
- `host/fb.c` 是同一个模型的只读版本：fault 填 PFN（`host/fb.c:126-143`），unpublish 时对每个 reader 的 mapping 做
  `unmap_mapping_range`（`host/fb.c:241` 起的 bh_fb_unpublish）。Stage 4 的新窗口沿用这套锁顺序和 generation 检查。
- `bh_phys(pa,len)` 只接受落在本模块 range 内的范围，或跨相邻 piece（Linux direct map 相邻）的范围
  （`host/mem.c:340-359`、`host/mem.c:325-338`）。所以 host 对每个段调用它即可验证；跨越 carve-out 与 `ram=`
  piece 边界的段会失败，需要在 host 侧拆分（§3.3）。〔main：仍然如此。〕
- 注释已经明确 host call 的约束：“Host calls run with interrupts off and must not sleep or wait for user
  space”（`host/gpu.c:24-27`）。所以注册不能在 host call 里 `kmalloc(GFP_KERNEL)`，必须用静态池（§3.1）。

### 2.4 Stage 3 的字节路径与 xnulinux 的 buffer 语义

- 插件对 IOSurface-backed texture 的同步是 `syncFromIOSurfaceIfNeeded` / `syncToIOSurface`
  （`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:640-781`）：前者把 surface 行 `xm2v_texture_replace_region` 进 ring，
  后者用 `xm2v_texture_get_bytes` 把 GPU 结果读回 surface。二者都经过 xnu_m2v.h 的 bridge 调用。〔main：后者现在
  先试 fused readback（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:725`），前者可走 upload register（216ebb3）。〕
- 远端 client 的 buffer 语义（xnulinux 4a9ff2d 的 gpu/xnu-m2v-remote/client.c，复核时逐处核对过）：
  - `xr_buffer_new` 在 client 进程里 `mmap`（16 KiB 及以上）或 `calloc` 一份内存，并给每 4 KiB 页存 fingerprint
    （client.c:298-320）；
  - `xm2v_buffer_new_no_copy` / `_dealloc` 直接返回 0（client.c:323-327）；
  - `xr_sync_buffer` 在 commit 时重新 hash 每页，只把变化的页 `OP_BUFFER_WRITE` 发出去（client.c:255-272）；
  - `xm2v_buffer_contents` 返回 client 自己的 `mem`（client.c:335）；
  - GPU 写的 buffer 在 wait 时用 `xr_take_ranges` 收回（client.c:285-296、:511-540）。
- daemon 侧 server.c 的 `OP_xm2v_buffer_new` 在 dzn 上分配 `VkBuffer`，`s->mem = xm2v_buffer_contents(b)`，
  `OP_BUFFER_WRITE` 把 ring payload `memcpy` 进 `s->mem`（xnulinux 4a9ff2d server.c:194-222）。`OP_GET_BYTES_CHANGED`
  再用 server 侧 fingerprint 只回变化的页（server.c:241-260）。
- 这些 fingerprint 的唯一作用就是“不知道 guest 的哪一页变了”〔这是原稿的判断〕。Stage 4 让 guest 页共享后，
  **变化信息可以由 kext 的 pmap dirty bit 直接回答**（§5），或者由 IOSurface seed 回答。
- xnulinux 的 ring 接入点已经在 Beringia 的补丁里：client.c 的 `xr_write`/`xr_read`/`xr_init` 在
  `XM2V_REMOTE=ring` 时改走 `xr_ring_*`（`gpu/dxg/patches/xnulinux/0001-xnu-m2v-remote-the-beringia-ring-transport.patch`
  的 client.c hunks〔未逐个核对〕）。Stage 4 的 client 改造应作为同一目录的下一个编号的补丁（main 已有 0001-0005）。
- `gpu/dxg/src/xr_ring.c` 持有 `io_connect_t rg_conn`（`gpu/dxg/src/xr_ring.c:39`），负责 OPEN/KICK/WAIT 和 ring 的 mmap
  （`gpu/dxg/src/xr_ring.c:56-92`、`gpu/dxg/src/xr_ring.c:107-164`）。新的 REGISTER/UNREGISTER/DIRTY 方法也应放在这里，
  因为它是进程里唯一持有 AGXDeviceUserClient 连接的地方〔未核实是否唯一〕。

### 2.5 host call 的“段列表”先例

`BERINGIA_CALL_BLOCK_RW` 已经是同一种数据形状：`struct beringia_block_req` 带 `nseg` 和
`seg[BERINGIA_BLOCK_MAX_SEGS]`，loader 先整份 `memcpy` 出请求再逐段 `bh_phys` 校验，避免 TOCTOU
（`loader/hostcalls.c:366-439`；结构在 `xnu/include/beringia/abi.h:149-167`）。〔main：仍然如此；
BERINGIA_BLOCK_MAX_SEGS 是 16，`xnu/include/beringia/abi.h:149`。〕Stage 4 的注册请求照这个模式做，不要从 ring 里接收 PA
（ADR 0008 的安全约束：ring 内容不可信，“processes never name physical addresses, only the kext makes host calls”，
`docs/adr/0008-remote-metal-device.md:98-100`）。

---

## 3. 设计：注册、映射、绑定〔提议，未实现〕

### 3.1 选型

**新增 4 个 kext-only host call（48-51），并复用 `/dev/beringia-gpu` 的又一个 mmap offset 窗口。**

- 不用新字符设备：一个打开文件只有一个 `address_space`，`unmap_mapping_range` 一次就能撤销所有 reader 的映射，
  这正是 gpu_finish / bh_fb_unpublish 依赖的性质（`host/gpu.c:250-288`、`host/fb.c:241`）。新设备要维护多份 open
  的 mapping 列表，撤销更易漏。
- 不从 ring 消息里收 PA：ring 由 guest 进程写，不可信；PA 只能由 kext 放进内核页，再由 host call 读
  （同 `beringia_gpu_open` 的 `gOpenMem`，`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:289-297`、
  `kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:522-523`）。
- 原稿说 host call 编号 44-47 预留给 host-call 文件系统（`docs/adr/0008-remote-metal-device.md:186`），所以用 48 起。
  〔main：44-46 现在由 BeringiaFS 使用（`xnu/include/beringia/abi.h:65-67`），47 空着；48 起的选择仍然可用。〕
  旧 loader 返回 `-ENOSYS`，kext 据此回退到 Stage 3 的 ring 拷贝。

**ABI 草案**（加到 `xnu/include/beringia/abi.h`）：

```c
#define BERINGIA_GPU_MEM_MAX_SEGS     128     /* 每次请求的段数；大 buffer 分多次 ADD */
#define BERINGIA_GPU_MEM_MAX_BYTES    (256ull << 20)
#define BERINGIA_CALL_GPU_MEM_MAP     48      /* a1 = PA of struct beringia_gpu_mem */
#define BERINGIA_CALL_GPU_MEM_ADD     49      /* a1 = PA of struct beringia_gpu_mem_add */
#define BERINGIA_CALL_GPU_MEM_COMMIT  50      /* a1 = mem id */
#define BERINGIA_CALL_GPU_MEM_UNMAP   51      /* a1 = mem id */

struct beringia_gpu_mem_seg {
    unsigned long long pa;
    unsigned long long len;
};

struct beringia_gpu_mem {
    unsigned int ring;                     /* 拥有它的 ring id：必须已 OPEN */
    unsigned int flags;                    /* 0；CONTIG 只作断言 */
    unsigned long long length;             /* 本 buffer 的总字节数，页对齐且页倍数 */
    unsigned int nseg;                     /* 本请求带的段数，0 表示先建后 ADD */
    unsigned int id;                       /* out */
    int status;                            /* out: 0 或 -errno */
    unsigned int pad;
    unsigned long long state_pa;           /* 内核专用状态字：host 写 BERINGIA_GPU_CLOSED */
    struct beringia_gpu_mem_seg seg[BERINGIA_GPU_MEM_MAX_SEGS];
};

struct beringia_gpu_mem_add {
    unsigned int id;
    unsigned int nseg;
    struct beringia_gpu_mem_seg seg[BERINGIA_GPU_MEM_MAX_SEGS];
};
```

- `ring` 字段把 buffer 的生命周期绑到 ring：ring 关闭/进程死亡时，host 自动撤销它的全部 mem。
- `state_pa` 和 ring 的 `state_pa` 一样，位于 kext 的 kernel-only 页，进程不可写
  （`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:188-199`、`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:522-523`）；
  host 写完 `CLOSED` 后 kext 才可以释放 `IOMemoryDescriptor` 和 guest 的页。
- 每个段的 `pa/len` 都必须页对齐、`len` 为页倍数；host 对每段调 `bh_phys(pa,len)`。失败则把该段
  二分再试（直到页），这样跨越 carve-out 与 `ram=` piece 边界的段也能被拆开（`host/mem.c:340-359`
  只能验证单 range 或相邻 piece）。
- 总段数用静态池，不在 host call 里分配：例如 `BH_GPU_MEM_SEGS_TOTAL 65536` 个 `struct beringia_gpu_mem_seg`
  （1 MiB module BSS），按 `BERINGIA_GPU_MAX_MEMS 256` 个 mem 切分；超过预算的注册返回 `-ENOSPC`，client 回退 ring。
  host call 只做拷贝和校验，不睡眠（`host/gpu.c:24-27`）。

### 3.2 `/dev/beringia-gpu` 的 mem 窗口

在 `host/include/beringia/gpu_dev.h` 增加：

```c
#define BERINGIA_GPU_MEM_BASE        (1ull << 41)   /* 原稿是 1 << 40，main 的 guest 页表窗口已占用（abi.h） */
#define BERINGIA_GPU_MEM_STRIDE      (1ull << 32)   /* 4 GiB；稀疏 offset，不占内存 */
#define BERINGIA_GPU_MAX_MEMS        256

enum beringia_gpu_rec_type {
    BERINGIA_GPU_REC_OPEN     = 1,
    BERINGIA_GPU_REC_CLOSE    = 2,
    BERINGIA_GPU_REC_KICK     = 3,
    BERINGIA_GPU_REC_MEM_OPEN = 4,   /* id, arg0 = length, arg1 = ring id */
    BERINGIA_GPU_REC_MEM_UNMAP= 5,   /* id */
};
#define BERINGIA_GPU_IOC_MEM_CLOSED  _IO(BERINGIA_GPU_IOC_MAGIC, 4)
```

（main 的记录类型 1-3 与 ioctl 1-3 见 `host/include/beringia/gpu_dev.h:37-39`、`host/include/beringia/gpu_dev.h:59-62`，
4 都还空着。main 的 guest 页表窗口从 1 TiB 起、每次最多 64 MiB（`host/gpu.c:398-399`），所以 mem 窗口放在 2 TiB
之上不会相交；两个窗口并存时该怎么分工，原稿没有考虑，未定。）

- 保持 `struct beringia_gpu_rec` 16 字节不变，只把 `ring_size/flags` 的语义按 type 复用为 `arg0/arg1`，daemon 的
  `read()` 循环不用改大小（`gpu/remote/gpudev.c:262` 的 gpudev_next）。旧 daemon 若读到 MEM_OPEN 会把它当未知 type
  忽略〔未核实：复核没有读 on_record 对未知 type 的处理〕；host 不会给旧 daemon 发它不认识的注册（daemon 启动时
  通过一个 ioctl 声明能力，或者简单地在同树构建，二者一起升级）。
- gpu_fault 先判断 offset 落在哪个窗口：ring 仍按 `id*16 MiB`（`host/include/beringia/gpu_dev.h:31`）；mem 按
  `(off - BASE)/STRIDE` 算 id，再在 `mems[id].seg[]` 里二分找到页，`vmf_insert_pfn`（write-back，和 ring/fb 一样，
  `host/gpu.c:442`）。`vm_private_data` 仍存该 mem 的 generation，gpu_finish 的 `unmap_mapping_range` 用 mem 的
  offset/长度。
- gpu_mmap 只允许从 mem 起点映射、`VM_SHARED`、长度 ≤ `mems[id].length`，其余同 ring（`host/gpu.c:451-486`）。
- 记录的 `ring` 字段让 supervisor 知道把 mem 的映射 fd/offset 发给哪个 serving process。

### 3.3 kext 侧：从 task VA 到段列表

新增 user client 方法（`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.h`）：

```c
BERINGIA_GPU_METHOD_MEM_REGISTER   = 4,  /* in: address, length; out: mem id   (原稿是 3，main 的 OPEN_FLAGS 已占用) */
BERINGIA_GPU_METHOD_MEM_UNREGISTER = 5,  /* in: mem id */
BERINGIA_GPU_METHOD_MEM_DIRTY      = 6,  /* in: mem id, offset, pages; out: dirty bitmap */
```

（main 的方法：`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.h:29-42`，0-3 已用。）

`MEM_REGISTER(address, length)` 的流程（`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp` 新函数，仿 ringOpen
`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:430-551` 的写法）：

1. 检查 `address`、`length` 页对齐且非零，`length <= BERINGIA_GPU_MEM_MAX_BYTES`，范围在 `fTask` 里。
2. `IOMemoryDescriptor::withAddressRange(address, length, kIODirectionOutIn, fTask)`（不同 KDK 头可能叫
   `withAddressRangeInTask`，编译时确认）；失败返回 `kIOReturnBadArgument/NoMemory`。
3. `descriptor->prepare()`（创建时已带 `kIODirectionOutIn`；或用 `wire()`）；这一步把页钉住，使进程之后即使
   `munmap`，host 仍能安全读到同一批物理页，直到 state word 变 `CLOSED`〔对 prepare 语义的这一说法未核实〕。
4. 从 offset 0 开始循环 `descriptor->getPhysicalSegment(off, &len, kIOMemoryMapperNone)`，把 `(pa,len)` 填进一个
   kernel-only 的请求页；每 128 段发一次 `GPU_MEM_MAP`（第一批）或 `GPU_MEM_ADD`，最后 `GPU_MEM_COMMIT`。
   （kext 已用同一个调用取 gOpenMem 的 PA：`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:293`。）
5. 把 `mem id`、descriptor、state word 指针存进 `struct BeringiaGPUMem`（静态表，容量同 `BERINGIA_GPU_MAX_MEMS`）；
   state word 从一块新的 kernel-only 页取，做法同 stateWord/statePA（`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:188-199`）。
6. 返回 id 给 client。任何 host call 失败：`GPU_MEM_UNMAP(id)`（若已建立）并释放 descriptor。

为什么注册 task VA 而不是 IOSurface id：

- ADR 的开放问题正是“kext 如何担保 task 拥有某个全局 IOSurface id”（`docs/adr/0008-remote-metal-device.md:471`）。VA
  注册不需要 id：`withAddressRange` 在调用者的 `fTask` 上解析，进程无法注册自己没有映射的地址，天然满足“只注册
  自己的页”。〔main 的显示页表走的是另一条路：页表由 kext 为 scanout surface 建立（`gpu/remote/display.h:91-96`），
  不经过进程。〕
- 对 IOSurface，插件传 `IOSurfaceGetBaseAddress()` 和 `IOSurfaceGetAllocSize()`；这两个值来自
  `IOSurfaceClient::mapInTask` 的官方映射（0x11830），物理页与 `IOSurface::getMemoryDescriptor`（0xa4d6）是同一批
  〔推断，未核实〕。
- 对 MTLBuffer，xnulinux 的 client 自己 `mmap` 或 `calloc`（client.c:303-304）；Stage 4 改成始终页对齐 `mmap`
  （连小 buffer 也不用 `calloc`），然后把同一地址注册。

fallback（仅当 VA 注册失败）：在 `BeringiaSysMemory` 覆写 `getPhysicalSegment`，调用
`IOAccelSysMemory::getPhysicalSegment`（0x54fe2）从 IOAF2 给的 system memory descriptor 取段，由 `BeringiaResource`/
IOSurface device cache 关联到 surface。它需要额外的 surface 所有权校验，所以是第二选择。

makeTask 不改：guest 的 GPU VA 只服务显示事务的记账（`kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:1557-1605`），
daemon 侧 buffer 地址来自 dzn，二者不需要对齐。`BeringiaVidMemory::getPhysicalSegment` 也不改
（`kexts/BeringiaFramebuffer/BeringiaIOAF2AuxStubs.inc:206-209` 返回 false）：VRAM 不是 guest RAM，不能注册给 host。

### 3.4 daemon 侧：supervisor 映射，serving process 使用

- supervisor（gpud.c 的 supervise/on_record：`gpu/remote/gpud.c:2394`、`gpu/remote/gpud.c:2123`）读到 `MEM_OPEN` 后：
  1. `mmap(dev, length, PROT_READ|PROT_WRITE, MAP_SHARED, offset = BASE + id*STRIDE)`；
  2. 把 `/dev/beringia-gpu` 的 fd、`{mem id, offset, length}` 通过新的 supervisor→child socketpair 用 `SCM_RIGHTS`
     发给该 ring 的 serving process（现有 image 通道是 child→supervisor，bgr_gpud_image_register，
     `gpu/remote/gpud.c:824-854`；新通道方向相反）；
  3. supervisor 自己不复制像素，只持有映射和生命周期。
- serving process 在 server.c 里收到 `BIND_SHARED` op 时，把 client 的 buffer/texture 对象与 mem id 关联：
  - `OP_xm2v_buffer_new` 多一个 `mem_id` 字段；`s->shared = child 映射的地址`；
  - 新 op `OP_xm2v_buffer_bind_shared` / `OP_xm2v_texture_bind_shared`（由 pinned gen.py 生成）；
  - commit 前：把 client 标记的脏范围从 `s->shared` `memcpy` 到 dzn 的 `VkBuffer`（`s->mem`）；
  - wait 完成后：把 GPU 可能写过的 buffer 从 `s->mem` `memcpy` 回 `s->shared`，再回答 wait；
  - `OP_BUFFER_WRITE` 不再带 payload，只带 `(off,len)` 元数据；server.c:214-222 的 `memcpy` 改成从
    `s->shared+off` 复制。
- 如果 mem 属于 display ring 的 IOSurface，display_lookup_image（`gpu/remote/gpud.c:1181`）可以直接从共享页复制到
  viewer 的 `wl_shm`，不需要 dzn image 的 `OPAQUE_FD` 路径；这是 Stage 4 对显示路径的附带收益，但不是本阶段验收项。
  〔main 已经试过一个类似的、默认关闭的路径（`gpu/remote/gpud.c:1413-1459`）：直接用 guest 的 scanout 页，在
  没有 CPU flush 确认时看到全零、旧帧和写了一半的页。共享页要用于显示，必须先有“写完”的确认；main 的
  zero-copy 协议草案（`docs/research/2026-12-06-zero-copy-protocol.md:3-7`）提的就是这种确认。〕

### 3.5 client / bridge / 插件改造

- `gpu/dxg/src/xr_ring.c`：新增 `xr_ring_mem_register(address,length)`、`xr_ring_mem_unregister(id)`、
  `xr_ring_mem_dirty(id,off,pages,bits)`，用 `IOConnectCallScalarMethod` / `IOConnectCallMethod` 调新 selector；和
  xr_ring_open 共用 `rg_conn`（`gpu/dxg/src/xr_ring.c:56-92`）。
- 钉住的 client.c（下一个编号的补丁，放在 `gpu/dxg/patches/xnulinux/`）：
  - `xr_buffer_new`：远端时始终页对齐 `mmap`，并调用 `xr_ring_mem_register`；`b->mem` 仍是 client 的地址，
    `b->mem_id` 记录注册 id；`b->hash` 在 dirty-bit 可用时不再分配。
  - `xm2v_buffer_new_no_copy_dealloc`：不再返回 0；把调用者的 `ptr/len` 注册成共享 buffer，`b->mem = ptr`
    （不复制），deallocator 语义不变（今天的实现：client.c:325-327）。
  - `xr_sync_buffer`：优先 `xr_ring_mem_dirty` 得到脏页，发 `OP_BUFFER_DIRTY(off,len)`；没有 dirty 支持时保留现有
    hash 路径（client.c:255-272）。
  - `xr_take_ranges`：共享 buffer 的 GPU 写入直接落在同一批页上，更新 hash 的分支可跳过（client.c:285-296）。
  - 新 `xm2v_texture_new_iosurface(dev, desc, surface_id, plane, seed, base, length)`：注册 `base/length`，把
    `(surface_id, seed, mem_id, plane, layout)` 发给 server；之后 `xm2v_texture_replace_region`/`xm2v_texture_get_bytes`
    对该 texture 变成元数据通知，不再传像素。〔main 的 xnu_m2v.h 没有这个调用；IOSurface 的注册今天是
    `xm2v_texture_display_register`（`gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h:397`）与 fused/upload 两个变体。〕
- `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h` 与 `gpu/cpu-metal/src/m2v-bridge/src/lib.rs`：本地 bridge 仍走现有
  `HostMemory`/copy 路径（`gpu/cpu-metal/src/m2v-bridge/src/lib.rs:493-526`、`gpu/cpu-metal/src/m2v-bridge/src/lib.rs:626`）；
  远端 client 由 switch/gen.py 实现同名导出。不要改变本地 bridge 的语义。
- `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm`：
  - newTextureIOSurface（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:3028-3129`）改为把 `IOSurfaceGetBaseAddress()` /
    `IOSurfaceGetAllocSize()` 传给新的 `xm2v_texture_new_iosurface`，并对远端设备跳过两个 sync；
  - newBufferNoCopy（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:2878-2975`）不需要改调用点，
    `xm2v_buffer_new_no_copy_dealloc` 在远端 client 里变成“注册 + 返回原指针”；
  - `_flushIOSurfacesOnce`（`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:2457`）对共享 texture 跳过 `syncToIOSurface`；
  - 只有 storage mode 不是 Private 的 buffer 才注册（client.c:254 的 `xr_cpu_visible` 判断保留）。

---

## 4. 生命周期、撤销与 DMA〔提议，未实现；“今天”的部分按 main 核对〕

| 事件 | guest 侧 | host（`host/gpu.c`） | daemon |
|---|---|---|---|
| 正常释放 buffer | client `MEM_UNREGISTER(id)`，之后才能 `munmap`/复用 | mem → `CLOSING`，发 `MEM_UNMAP` 记录；等 `IOC_MEM_CLOSED` 或 1 s；`live=false`，`unmap_mapping_range`，写 state word `CLOSED` | serving process 停止对该 mem 的复制，确认 `IOC_MEM_CLOSED` |
| 进程 `kill -9` | clientDied → IOServiceClose → closeRing（今天的路径：`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:20`、`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:806`） | `GPU_CLOSE` 级联撤销该 ring 的所有 mem（先 mem、后 ring），每项同上；ring 的 state word 最后写 | serving process 被 `CLOSE` 终止；它的映射随进程消失，supervisor 确认 |
| daemon `kill -9` | 下一次 WAIT/UNREGISTER 失败 | gpu_release：所有 mem `live=false`、`unmap_mapping_range`、写 `CLOSED`；所有 ring `DEAD` | 无 |
| 设备/模块卸载 | 下一次 host call `-ENODEV` | bh_gpu_reset / bh_gpu_exit 撤销全部（`host/gpu.c:614-668`） | 退出 |
| 强制撤销 | 1 s 后 state word 仍变 `CLOSED`，页可释放 | gpu_finish 的 work item 里强制 unmap；`REVOKED` 保留 id 直到 daemon 确认（今天 ring 的做法：`host/gpu.c:273-277`） | 若仍触摸该页会 SIGBUS；这是“卡住的 daemon”的预期结果（main 的 supervisor 对自己的环已能挨过撤销：`gpu/remote/gpud.c:2272-2309`） |
| GPU DMA | — | **Stage 4 的 fallback 没有 GPU DMA 到 guest 页**：dzn 的 GPU 只读写自己的 VkBuffer，共享页只被 daemon 的 CPU 线程访问 | 复制线程 |

关键安全论证：**在 Stage 4 的 fallback 里，guest 页从不进入 GPU 的地址空间**，所以撤销不需要等 GPU idle，只需要等
daemon 的 CPU 复制停止。把 dzn 的 `pf io` 页映射进 XNU（反向）才会引入 GPU DMA，那时撤销必须等队列完成；那是 §6 的
实验，不在本阶段。

kext 侧的释放顺序（仿 reap，`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:209` 起）：

1. closeRing 先对每个 mem 发 `MEM_UNREGISTER`，把 `BeringiaGPUMem` 挂到 closing 列表；
2. reaper 只在对应的 state word == `BERINGIA_GPU_CLOSED` 且没有方法引用时，`descriptor->complete()`/`unwire()`，
   `OSSafeReleaseNULL`；
3. 所有 mem 结束后才 free ring 的 `ring->mem`。进程先死也一样：descriptor 的 `prepare` 持有页的引用，所以 host 仍能
   读到，直到 `CLOSED`。

安全约束：

- 只有 live ring 可以注册；`ring` 字段不匹配或 ring 不是 `OPEN` 返回 `-ENODEV`。
- host 只映射注册过的 `(pa,len)`；每段都过 `bh_phys`；段之间、mem 之间允许重叠（两个进程可能合法共享一个
  IOSurface），但每个 serving process 只能拿到自己 ring 的 mem id。〔main 的 guest 页表窗口不满足这一条：daemon
  可以映射任何能过 `bh_phys` 的页表（`host/gpu.c:389-418`），它信任 guest 内核给出的页表（同处注释）。〕
- host call 不睡眠：注册只做静态池拷贝和校验；撤销在 work item 里做（gpu_finish 的模式）。
- state word 在 kext 的 kernel-only 页，进程伪造 header 不能提前释放（ring 的同一教训，
  `kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp:219-226`）。

---

## 5. pmap dirty bit 替代 page fingerprint

### 5.1 今天成本

`xr_sync_buffer` 每次 commit 对 buffer 的每一页重新 hash（xnulinux 4a9ff2d client.c:255-272），server 也维护一份
fingerprint（server.c:202-207、:217-220）。原稿估：1080p RGBA 8.3 MB、60 fps 就是约 500 MB/s 的读+hash
〔推算，未测〕。这是 Stage 4 应该省掉的 CPU 成本。

### 5.2 设计〔提议，未实现〕

- 注册时 kext 已经持有 `IOMemoryDescriptor` 和每段的 PA；`MEM_DIRTY(id, offset, pages)` 在 kext 里逐页把 PA 转成
  `ppnum_t`，调用 XNU 的 `pmap_is_modified(pn)` / `pmap_clear_modify(pn)`。x86 pmap 的 dirty 位是 PTE 的 `PTE_D`，
  物理页级；查询/清除都不需要改 guest 的页表内容，下一次写由硬件重新置位〔对 x86 pmap 内部的这一描述未核实〕。
- **API 的签名（复核已查）**：XNU 源里两者都按物理页号，不带 `pmap_t`：`extern void pmap_clear_modify(ppnum_t pn);`、
  `extern boolean_t pmap_is_modified(ppnum_t pn);`（`/home/solar/w/xnu-recover/osfmk/vm/pmap.h:612`、`:614`）。在同一棵
  源树的 `config/*.exports` 里找不到这两个符号，所以 kext 不能直接链接它们。
- **API 可达性**：照 `beringia_device_event_register` 的先例，加一个 hosted patch（下一个编号；main 的 hosted 补丁已
  排到 0068），在 XNU 里导出 `beringia_pmap_dirty(uint64_t pa, uint64_t len, uint8_t *bits, int clear)`，由
  `BeringiaPlatform::callPlatformFunction("beringia_pmap_dirty", ...)` 转发（形状照
  `xnu/patches/hosted/0060-device-events-for-hosted-kexts-abi-5.patch:84`）。原稿的参数里还有 `task_t task`，签名查明后
  用不到。
- 清除时机：client 在 commit 里取走脏页后由 kext 清除。若 guest 在 daemon 复制期间又写同一页，硬件会再次置
  `PTE_D`，下一次 commit 会重复发送；重复复制是正确性允许的代价。
- 适用范围（重要）：
  - **只对单属主 MTLBuffer 使用 pmap dirty。** pmap 的 dirty 是物理页级，不是“每个注册者”级；两个进程共享同一
    surface 时，A 的 `clear` 会把 B 的脏信息也清掉。IOSurface 已有 `IOSurfaceGetSeed()` 作为变化信号（插件现在就用
    `_iosurfaceSeed`：`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:493`、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:645-646`），
    继续用它。
  - 对 `storageModePrivate` 的 buffer 不注册、不追踪；GPU 写的数据由 daemon 在 wait 时回写。
- 旧 host / 没有 patch 的构建：`MEM_DIRTY` 返回 `kIOReturnUnsupported`，client 回退到现有 fingerprint
  （`xr_sync_buffer` 不动）。所以 pmap 是优化，不是 Stage 4 的前置条件。

### 5.3 和 fingerprint 的取舍

| | fingerprint（今天） | pmap dirty（新，提议） |
|---|---|---|
| 成本 | 每页读一遍 + hash，O(bytes) | 每页一次 PTE 查询，O(pages)，不读数据 |
| 精度 | 值不变的空写不报 | 空写也报（多复制，不影响正确性） |
| 多属主 IOSurface | 每个 client 各算各的 | 物理页级，不能区分属主；**不用** |
| 依赖 | 无 | hosted pmap patch；旧 host 回退 |

---

## 6. dzn 不能做什么，以及“仍然减半”的 fallback

### 6.1 今天不能做

1. **`VK_EXT_external_memory_host` 缺失**：不能把 guest PA 导入 `VkBuffer`。`new_buffer_with_bytes_no_copy` 在 dzn 上
   返回 `Unsupported { feature: HostMemory, needs: ExtExternalMemoryHost }`（`gpu/dxg/README.md:63`）。
2. **`OPAQUE_FD` 不可 mmap**：daemon 只对 regular file（memfd）做 CPU 映射（`gpu/remote/gpud.c:740-746`）。dzn 的
   image fd 只用于同设备 import，不给 CPU 读〔未核实，见 §1〕。
3. **没有 dma-buf**：`VK_EXT_external_memory_dma_buf` 缺失（`gpu/dxg/README.md:55`）。
4. **`VK_KHR_external_memory_fd` 的句柄不是任意 Linux fd**：原稿说在 WSL 上是 NT handle 的模拟
   〔未核实：main 只记录该扩展存在，`gpu/dxg/README.md:43`；ADR 把“dzn 能否导出内存”列为开放问题，
   `docs/adr/0008-remote-metal-device.md:469`〕。

### 6.2 fallback（本阶段交付）〔提议，未实现〕

- guest buffer/IOSurface 的页注册给 host，daemon 用 mem 窗口原地读；
- daemon 把脏范围复制进自己的 `VkBuffer`（upload），GPU 写完后再复制回共享页（download）；
- ring 上只剩元数据：buffer id、脏范围、完成状态，payload 为 0；
- 每方向从 “ring copy + dzn copy” 变成 “dzn copy”，**复制字节数减半**，满足 ADR 的 Stage 4 验收（推算，未核实）；
- 显示路径如果共享页可用，还可以把 “dzn readback + ring + IOSurface copy + wl_shm copy” 减成 “dzn copy + wl_shm copy”
  （前提是 §3.4 末说的“写完”确认）。

### 6.3 真正的零拷贝（只作为实验，不承诺）

- 方向反过来：把 dzn 映射的 `pf io` 页（`docs/adr/0008-remote-metal-device.md:26-27`）映射进 XNU，让 guest 直接写 dzn
  的 `VkBuffer` 内存。需要：稳定的 `struct page`/PFN、匹配的内存类型（guest 侧 WB）、`VM_PFNMAP` 的反向翻译、以及
  比 XNU 映射更长的生命周期（可能靠持有 daemon 的 `/dev/dxg` 文件）。ADR 把它列为开放问题
  （`docs/adr/0008-remote-metal-device.md:467-468`），且 `pf io` 的高物理偏移未验证。
- 或者 dzn 将来实现 `VK_EXT_external_memory_host`/可映射的 export：那才可能连 daemon 的 copy 也去掉。观测见 §9 的
  R7。

---

## 7. 实现步骤（file:function）〔提议，未实现〕

### 7.1 阶段 A：基线与探针（不改 ABI）

| # | 文件:函数 | 内容 | 通过条件 |
|---|---|---|---|
| A1 | `gpu/remote/gpud.c` 的显示统计；xnulinux server.c 的 `st_changed/st_whole`（server.c:259）；client.c 的 `xm2v_remote_buffer_bytes`/`xm2v_remote_hashed`（client.c:259、:269） | 记录 Stage 3 每帧的 ring payload、hash 字节、copy 字节 | 同一 drag 能算出 bytes/frame 基线 |
| A2 | `tests/gpu/kmod/gputest.c` | 用现有 stand-in 的模式，验证 `bh_phys` 能覆盖一个 task 分配的 4 MB buffer 的每个段 | 所有段返回非 NULL；否则走 kext 分配/IOAccelSysMemory fallback |
| A3 | 运行脚本（`gpu/dxg/scripts/ws-metal-trial.sh`） | 基线 run，记录 fps、bytes、p99 | 有 stage 3 对照数字 |

### 7.2 阶段 B-F

| # | 文件:函数 | 内容 |
|---|---|---|
| B1 | `xnu/include/beringia/abi.h` | calls 48-51、`beringia_gpu_mem`、`beringia_gpu_mem_add`、`BERINGIA_GPU_CLOSED` 复用 |
| B2 | `loader/hostcalls.c` 新增 ldr_gpu_mem_* | 仿 ldr_block_rw（`loader/hostcalls.c:366-439`）整份拷贝请求，逐段 `bh_phys`，调 `bh_gpu_mem_*` |
| B3 | `host/gpu.c` 新增 bh_gpu_mem_map/add/commit/unmap、gpu_mem_finish、gpu_mem_fault，扩展 gpu_mmap | 静态段池、mem 状态机、mmap 窗口、撤销、gpu_release/bh_gpu_reset 级联 |
| B4 | `host/include/beringia/gpu_dev.h` | `MEM_OPEN/UNMAP` 记录、`IOC_MEM_CLOSED`、BASE/STRIDE、`MAX_MEMS` |
| B5 | `host/include/beringia/host.h` | 新导出与 `BH_RENAME` 列表 |
| C1 | `kexts/BeringiaFramebuffer/BeringiaGPUUserClient.h` | 新 selector 4-6 |
| C2 | `kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp` 新增 memRegister/memUnregister/memDirty，改 closeRing、reap | `withAddressRange` + `prepare`；段枚举；kernel-only 请求页与 state word；级联撤销 |
| C3 | `kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp` 的 makeTask/newSysMemory | 不改；在注释里记录“buffer 注册不走 guest GPU VA” |
| C4 | （fallback）`kexts/BeringiaFramebuffer/BeringiaIOAF2AuxStubs.inc` 覆写 `BeringiaSysMemory::getPhysicalSegment` | 用 `IOAccelSysMemory::getPhysicalSegment`（0x54fe2）取 IOAF2 system memory 的段 |
| D1 | `gpu/dxg/src/xr_ring.c`、`gpu/dxg/src/xr_ring.h` | `xr_ring_mem_register/unregister/dirty` |
| D2 | `gpu/dxg/patches/xnulinux/` 下一个编号的补丁（钉住的 client.c） | `xr_buffer_new` 注册；`xm2v_buffer_new_no_copy_dealloc` 返回注册 buffer；`xr_sync_buffer` 用 dirty；新 `xm2v_texture_new_iosurface` |
| D3 | `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h`、`gpu/cpu-metal/src/m2v-bridge/src/lib.rs` | 新函数声明；本地 bridge 仍用 HostMemory/copy |
| D4 | `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm` 的 newTextureIOSurface/_flushIOSurfacesOnce | 传 base/length；远端跳过像素 syncs |
| E1 | `gpu/remote/gpud.c` 的 on_record/supervise；`gpu/remote/gpudev.c`、`gpu/remote/gpudev.h` | MEM_OPEN 映射；SCM_RIGHTS 把设备 fd 与 offset 发给 child；MEM_UNMAP 等 ack；`IOC_MEM_CLOSED` |
| E2 | 钉住的 server.c：`OP_xm2v_buffer_new`、新 `BIND_SHARED`、`OP_BUFFER_DIRTY`、wait 完成路径 | `s->shared` 绑定；commit 前 upload；wait 后 download；payload 为 0 |
| E3 | `gpu/remote/gpud.c` 的 display_lookup_image | 优先从共享页复制到 `wl_shm`，保留 image 表 fallback |
| F1 | `tests/gpu/kmod/gputest.c` | 注册/读写/撤销/`kill -9` 场景 |
| F2 | `gpu/remote/test/bench.c` | 共享 buffer 的 upload/download 吞吐 |
| F3 | `gpu/dxg/scripts/ws-metal-trial.sh` | Stage 3 与 Stage 4 的 10 s drag 对照 |
| F4 | `gpu/remote/scripts/test-loopback.sh` dzn | t2/t3/bench/`kill -9` 全 PASS |
| F5 | `docs/adr/0008-remote-metal-device.md` | 把 Stage 4 的实测 run 写回；记录 ABI 48-51 |

---

## 8. 验收标准（来自 ADR，具体化）〔提议，未验证〕

ADR Stage 4 的退出条件只有一句：“Half the bytes copied per frame of stage 3, at the same frame rate”
（`docs/adr/0008-remote-metal-device.md:150`）。具体化为：

1. **同一测试、同一机器**：`ws-metal-trial.sh` 的 1920x1080 10 s window drag，Stage 3 与 Stage 4 各跑三次；比较中位数。
2. **帧率**：Stage 4 的 fps 中位数不低于 Stage 3 中位数的 100%（允许 1 fps 噪声）；若 Stage 3 已满足 ADR 的
   ≥55 fps（`docs/adr/0008-remote-metal-device.md:149`），则 Stage 4 也必须 ≥55 fps。原稿说若 Stage 3 的 display gate 仍使
   `transaction_begin` 为 0，则先用 `gpu/remote/test/bench.c` 的 4 MB buffer + 一个 1080p blit 循环做合成验收
   〔已被取代：presents 已流动，见 §0〕。
3. **字节数**：定义每帧字节 = 该帧内所有 `memcpy`/消息 payload 字节（ring payload + shared↔VkBuffer copy + 显示
   copy）。Stage 4 ≤ Stage 3 的 0.5 倍；其中 **ring payload 必须 ≤ 1%**（只剩元数据）。按资源分别记录：MTLBuffer、
   IOSurface、显示。
4. **正确性**：Stage 4 的 frame checksum/像素与 Stage 3 参考一致；30 分钟 drag 无撕裂帧。
5. **生命周期**：`kill -9` client、`kill -9` daemon、`tests/gpu/run.sh` 的撤销场景：0 panic、0 use-after-free；host 的
   stats（`host/gpu.c:563-587`）在 client 退出后 mem 数为 0；页在 `CLOSED` 前不被复用。
6. **延迟**：commit-to-completion 中位数 ≤ Stage 3 + 10%，p99 ≤ +25%；idle 10 s 0 doorbell。
7. **兼容**：旧 host（无 48-51）返回 `-ENOSYS`，client 回退 Stage 3 且 t2/t3 不回归；旧 daemon 不被发送 MEM_OPEN。

---

## 9. 只在运行时能回答的问题（每项带观测）〔都未做〕

| # | 未知 | 观测 | 决策 |
|---|---|---|---|
| R1 | `bh_phys` 是否覆盖 task 分配的 MTLBuffer/IOSurface 页 | A2 注册 4 MB 并逐段查询/读内容 | 失败则改用 kext 分配的 `IOBufferMemoryDescriptor` 或 IOAccelSysMemory fallback |
| R2 | `withAddressRange` + `prepare` 能否钉住 IOSurface 的 VA（包括只读映射） | 注册成功且第一段内容等于 `IOSurfaceGetBaseAddress` | 失败则走 IOSurface id + `getMemoryDescriptor`（需所有权校验） |
| R3 | pmap dirty bit 是否可见 guest 的用户映射写 | 写页 → DIRTY 置位；clear → 再写 → 再置位 | 不可见/不可用则保留 fingerprint，pmap 仅作优化 |
| R4 | pmap 是物理页级，能否用于多属主 IOSurface | 两个进程映射同一 surface，A clear 后 B 写，A 的 DIRTY 是否丢失 | 丢失则 pmap 只用于单属主 MTLBuffer；IOSurface 用 seed |
| R5 | guest WB 写与 daemon WB 读是否一致（无 clflush） | 写已知 pattern，daemon 逐字节比较；必要时 `clflush_cache_range`（`host/fb.c:110` 的先例） | 一致则不加 flush；不一致则加 flush 或改内存类型。（main 的 guest 页显示实验在没有 flush 确认时看到全零与旧帧，`gpu/remote/gpud.c:1413-1418`；那里缺的是 guest 写完的确认，未必是缓存一致性，原因未核实。） |
| R6 | daemon 从 PFNMAP 共享页 `memcpy` 的吞吐 | `bench.c` 的 GB/s，与 ADR 记的 dzn host-device 拷贝 14-17 GB/s（`docs/adr/0008-remote-metal-device.md:24`）对照 | 显著低则检查 PAT/大页，或把 copy 移到 supervisor |
| R7 | dzn 是否有 `VK_EXT_external_memory_host` 或可映射 export | `vulkaninfo` + `vkGetMemoryHostPointerPropertiesEXT`；`fstat`/`mmap` OPAQUE_FD | 有则加一条无 upload 的快路径（flag 控制）；没有则 fallback |
| R8 | 撤销与 daemon 复制竞争 | 60 Hz 复制中 `kill -9` client/daemon；看 SIGBUS 是否只在确认/强制之后 | 提前 SIGBUS 则收紧为“先停线程再确认” |
| R9 | 1 s 强制撤销大 mem 的延迟 | `MEM_UNMAP`/close 的 p50/p99 | p99 高则把 unmap 分块或延长确认窗口 |
| R10 | 注册开销（段枚举 + host calls） | buffer 创建/纹理创建的耗时、host calls/s | 高则对大 buffer 用连续 arena（一个段），或缓存 |
| R11 | IOSurface seed 是否反映 GPU 写 | 另一进程在 GPU 帧后读 surface | 不反映且消费者依赖 seed，则保留 `syncToIOSurface` 或显式通知 |
| R12 | pmap 符号是否可经 platform expert 调用 | 编译 patch + 运行时 DIRTY 返回预期 bitmap | 否，则 pmap 路径取消，fingerprint 保留 |
| R13 | Stage 3 的 display gate 是否已关闭 | `transaction_begin`/`presents` 计数 | 〔已回答：presents 已流动，见 §0〕 |

---

## 10. 风险

1. **连续内存/段数爆炸**：IOSurface 池的段可能很多（main 的探测里第一段只有一页，`gpu/remote/display.h:91-96`）；
   用 `BERINGIA_GPU_MEM_MAX_SEGS` 链式 ADD，并把总页数/段数设上限。超过上限时 client 回退 ring（正确性不变，字节数
   回到 Stage 3）。
2. **wired memory 限制**：`prepare` 大范围可能失败；失败必须是可回退的错误，不能 panic。
3. **host call 上下文**：注册不能在 host call 里 `kmalloc(GFP_KERNEL)`；用静态池。撤销会睡，必须在 work item 里
   （gpu_finish 的模式，`host/gpu.c:250-288`）。
4. **撤销的 SIGBUS**：确认前撤销会让 daemon 读已 unmap 的页；协议要求 serving process 先停复制再确认，强制撤销只用于
   卡死的 daemon。
5. **pmap API 的可达性**：签名已查明（§5.2），符号不在 KPI 导出表里；要走 platform expert 的 hosted patch，再不可用就
   放弃 pmap 路径。
6. **多属主 surface 的 dirty 丢失**：pmap 只用于单属主 buffer；IOSurface 用 seed/显式范围。
7. **dzn copy 带宽**：Stage 4 只是把 ring copy 去掉；如果 daemon 从 PFNMAP 页 memcpy 比从 ring memcpy 慢很多，收益会被
   吃掉；R6 先测。
8. **与 main 现有窗口的关系**：main 的 guest 页表窗口（复核说明第 2 条）是信任 guest 内核的显示专用设计，daemon 按
   只读映射，但 host 不强制只读（`host/gpu.c:458`、`gpu/remote/gpudev.c:307`）；本文的 mem 窗口是可写、绑定 ring、
   可撤销的。两者并存要定清楚分工，否则 daemon 有两条读 guest 页的路，安全约束不一。
9. **安全**：VA 注册把“进程自己的页”交给该 ring 的 daemon；不能接受 ring 里的 PA、不能跨 ring 泄漏 mem id；host 只
   映射注册过的段，且每个 mem 绑定一个 ring。

---

## 11. 引用索引（main `64fe36b`）

### Apple 反编译（WSL 镜像 `/home/solar/beringia-work/analysis/ghidra-dump/`，2026-12-08 核对）

| 地址 | 文件 | 用途 |
|---|---|---|
| 0xa4d6 | IOSurfaceKext/IOSurface__getMemoryDescriptor.c | IOSurface 的 memory descriptor 在 +0x30 |
| 0xa444 | IOSurfaceKext/IOSurface__internal_set_memory_descriptor.c | descriptor 存入 +0x30 |
| 0xa63c | IOSurfaceKext/IOSurface__getMemoryRegion.c | region 在 +0x28 |
| 0x13f80 | IOSurfaceKext/IOSurfaceDeviceMemoryRegion__getMemoryDescriptor.c | region 的 descriptor 在 +0x38 |
| 0x1411e | IOSurfaceKext/IOSurfaceDeviceMemoryRegion__getRegionPhysicalAddress.c | 物理地址来自 IOMemoryMap |
| 0x216a8 | IOSurfaceKext/IOSurfaceMemoryPool__newWiredMemoryDescriptorWithLength.c | 多段 IOMultiMemoryDescriptor |
| 0x21638 | IOSurfaceKext/IOSurfaceMemoryPoolBunch__newWiredMemoryDescriptorWithLength.c | 按 task 找池 |
| 0x20db0 | IOSurfaceKext/IOSurfaceDescriptorComponent__init.c | 每个 component 是 IOBufferMemoryDescriptor |
| 0x20e34 | IOSurfaceKext/IOSurfaceDescriptorComponent__setOptions.c | component 映射进 task |
| 0x11830 | IOSurfaceKext/IOSurfaceClient__mapInTask.c | IOSurface 的官方 VA 映射 |
| 0x54fe2 | IOAcceleratorFamily2/IOAccelSysMemory__getPhysicalSegment.c | system memory 的段查询 |

（原稿的索引里还有 `...__allocateSurfaceBuffer.c` / `...__reserveSurfaceBuffer.c`（0x13e86 / 0x13f3c），正文没有用到，
复核没有核对，未核实。）

### XNU 源码（`/home/solar/w/xnu-recover`）

- `osfmk/vm/pmap.h:612`、`:614`：`pmap_clear_modify`、`pmap_is_modified` 的声明（按 `ppnum_t`）。

### 本仓库

- ADR：`docs/adr/0008-remote-metal-device.md`（Stage 4：:150；内存：:105-115；安全：:98-100；host call 表：:180-186；
  开放问题：:463-475）。
- 内存模型：`docs/architecture.md:96-130`（XNU RAM 是 Linux 不用的物理内存；host 只按 PA 访问）。
- host：`host/gpu.c`（ring 生命周期、fault、mmap、撤销；guest 页表窗口 :389-418、:460-468）、`host/mem.c:325-359`
  （bh_phys）、`host/fb.c:126-143`、`host/fb.c:241`（可撤销 mmap 窗口的模板）。
- ABI：`xnu/include/beringia/abi.h:59-67`（GPU、CHAN、FS 的 call 号）、`xnu/include/beringia/abi.h:149-167`（block 请求）、
  `xnu/include/beringia/abi.h:218-247`（gpu_open、OPEN 标志、guest 页表窗口基址）。
- loader：`loader/hostcalls.c:317-332`（GPU_OPEN）、`loader/hostcalls.c:366-439`（段式 block RW）。
- kext：`kexts/BeringiaFramebuffer/BeringiaGPUUserClient.cpp`（ring 分配/状态字/reaper）、
  `kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:379-420`、`kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:1557-1605`、
  `kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:1652-1656`、`kexts/BeringiaFramebuffer/BeringiaIOAF2Aux.h:373-381`、
  `kexts/BeringiaFramebuffer/BeringiaIOAF2AuxStubs.inc:148-173`。
- daemon：`gpu/remote/gpud.c:740-746`、`gpu/remote/gpud.c:824-854`、`gpu/remote/gpud.c:1181`、`gpu/remote/gpud.c:1413-1459`；
  `gpu/remote/gpudev.c`；钉住的 xnulinux server.c:194-260（xnulinux 4a9ff2d，由 `gpu/dxg/scripts/xnulinux.sh` 拉取，不提交）。
- client/bridge：`gpu/dxg/src/xr_ring.c:56-92`、`gpu/dxg/src/xr_ring.c:107-164`；钉住的 client.c:254-337、:511-540；
  `gpu/dxg/patches/xnulinux/0001-xnu-m2v-remote-the-beringia-ring-transport.patch`；
  `gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h`、`gpu/cpu-metal/src/m2v-bridge/src/lib.rs:493-526`；
  `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:640-781`、`gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:2878-2975`、
  `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm:3028-3129`。
- dzn 限制：`gpu/dxg/README.md:42-64`、`gpu/dxg/README.md:140`；`docs/research/2026-12-04-single-daemon.md` 的 §12。
- 阶段状态：`docs/plan.md:21`、`docs/current-issues.md:59`；`docs/research/2026-12-03-display-gate.md`；
  `docs/research/2026-12-06-zero-copy-protocol.md`。
