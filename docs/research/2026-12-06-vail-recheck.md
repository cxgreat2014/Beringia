# VAIL 能力复核：ShareWithHost 仍被拒绝，能力位没能抓到（2026-12-09）

状态：计划 [../superpowers/plans/2026-12-06-vail-recheck.md](../superpowers/plans/2026-12-06-vail-recheck.md) 的 Task 3、4。结论落在它的判读表第 4 行：**能力位仍然未知；主机今天仍拒绝 `ShareWithHost`**。原始输出在 `/home/solar/beringia-work/evidence/vail-20261209-121522/`（不进 git）。

## 1. 偏移（Task 1，已有）

运行中内核的 BTF，`/home/solar/beringia-work/evidence/vail-20261207-012913/pahole.txt:9`：

```
	u32                        is_vail_supported:1;  /*    12: 2  4 */
```

和解码器 `tools/debug/vail_probe.py` 里的常量一致（偏移 12 的那个字，bit 2）。

## 2. 能力位：没有抓到

`tools/debug/vail-capture.sh` 的前置检查不通过（`capture-refused.txt`）：

```
vail-capture: refused: /dev/dxg is open in the WSLg system distro: /proc/727/fd/6(Xwayland)
```

- 这一位只在 dxgkrnl 启动适配器时由主机答一次：`dxgadapter_start` 调 `dxgvmb_send_get_internal_adapter_info`（WSL 内核源码 `drivers/hv/dxgkrnl/dxgadapter.c:48`），答复读进一个栈上的结构，内核只留下其中的 `async_msg_enabled`（`dxgvmbus.c:1291-1325`，`:1319`）。`is_vail_supported` 不保存，事后读不出来。
- 所以只有两个时机能抓：WSL 启动时（探针来不及挂上），或者把驱动解绑再绑定（脚本做的事）。后者要求没有别的进程开着 `/dev/dxg`，而 WSLg 的 Xwayland 一直开着它。
- 要抓到这一位，需要先关掉 WSLg（`.wslconfig` 的 `guiApplications=false`）或者在内核命令行上挂启动期的跟踪。两样都要改 `.wslconfig`，这不在本项目自己能决定的范围内，没有做。

`docs/research/2026-12-06-b4-capability-probe.md` 写的 `vail_supported=0` 没有留下原始答复，仍然不能当作证据。

## 3. ShareWithHost：仍被拒绝

`tools/winview/build-vail.sh` 构建的 `vail-share`，2026-12-09 12:15 运行（`share.txt`）：

```
vail-share: ShareWithHost: HRESULT 0xffffffff80070057
vail-share: resource heap type 1, heap flags 0x21, resource flags 0x10
```

同一时刻的内核日志（`share-dmesg.txt`）：

```
[76465.917515] misc dxg: dxgk: dxgvmb_send_share_object_with_host: Host failed to share object with host: -22 c0000001
```

## 4. 判读

| BTF 偏移 | 捕获的 bit 2 | ShareWithHost | 判读 |
|---|---|---|---|
| 12:2 | 未捕获 | 失败，`0xc0000001` | 能力位仍然未知；只按 ShareWithHost 的结果陈述 |

- 可以说的：这台机器上，主机今天拒绝把一个 D3D12 堆共享出去（`0xc0000001`），和 2026-12-04 的记录一致，这次留下了原始行。
- 不能说的：拒绝是因为主机不支持 VAIL（能力位为 0），还是因为对象类型或参数不对。分不开这两种情况，就不能说“本机永久关闭”。
- 对显示路径的含义：guest 渲染的 GPU 纹理直接交给主机显示端（Z0）在这台机器上目前走不通，原因未定。显示路径的计划（[../superpowers/plans/2026-12-09-display-frame-rate.md](../superpowers/plans/2026-12-09-display-frame-rate.md)）不依赖它。
- 下一步（需要用户决定，因为要改 `.wslconfig`）：关掉 WSLg 后跑一次 `tools/debug/vail-capture.sh`。
