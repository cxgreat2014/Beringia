<!-- SPDX-License-Identifier: GPL-2.0-only -->
# VAIL 能力复核：主机回报能力位为 0，ShareWithHost 被拒绝（2026-12-09、2026-12-12）

状态：计划 [../superpowers/plans/2026-12-06-vail-recheck.md](../superpowers/plans/2026-12-06-vail-recheck.md) 的 Task 3、4。结论：**这台机器的主机回报 `is_vail_supported` 为 0，并拒绝 `ShareWithHost`**。原始输出在 `/home/solar/beringia-work/evidence/vail-20261209-121522/`（ShareWithHost）和 `/home/solar/beringia-work/evidence/vail-20261212-032715/`（能力位），不进 git。

## 1. 偏移（Task 1，已有）

运行中内核的 BTF，`/home/solar/beringia-work/evidence/vail-20261207-012913/pahole.txt:9`：

```
	u32                        is_vail_supported:1;  /*    12: 2  4 */
```

和解码器 `tools/debug/vail_probe.py` 里的常量一致（偏移 12 的那个字，bit 2）。

## 2. 能力位：0（2026-12-12 抓到）

2026-12-09，`tools/debug/vail-capture.sh` 的前置检查不通过（`capture-refused.txt`）：

```
vail-capture: refused: /dev/dxg is open in the WSLg system distro: /proc/727/fd/6(Xwayland)
```

- 这一位只在 dxgkrnl 启动适配器时由主机答一次：`dxgadapter_start` 调 `dxgvmb_send_get_internal_adapter_info`（WSL 内核源码 `drivers/hv/dxgkrnl/dxgadapter.c:48`），答复读进一个栈上的结构，内核只留下其中的 `async_msg_enabled`（`dxgvmbus.c:1291-1325`，`:1319`）。`is_vail_supported` 不保存，事后读不出来。
- 所以只有两个时机能抓：WSL 启动时（探针来不及挂上），或者把驱动解绑再绑定（脚本做的事）。后者要求没有别的进程开着 `/dev/dxg`，而 WSLg 的 Xwayland 一直开着它。

2026-12-12，用户同意临时在 `.wslconfig` 里加 `guiApplications=false`。WSL 重启后脚本做了有序的解绑与绑定（`steps.txt`：四步都写入；
事后检查通过：`/dev/dxg` 在、两个设备重新绑定、dzn 能枚举出设备），探针抓到主机的答复（`probe.log`）：

```
vail_probe: ret=0 size=712 w0=00000c03 w1=00000001 w2=00011007 w3=00000b78 vail_supported=0 va_backed=1 async_msg=1 hw_sch=1
```

解码器（`tools/debug/vail_probe.py --log probe.log`）给出 `VAIL_SUPPORTED=0`、`VAIL_STATUS=captured`、`VAIL_W3=0x00000b78`。`w3` 就是偏移 12 的那个字，bit 2 为 0。

- 脚本改了一处才跑得起来：WSLg 关闭时 `/mnt/wslg` 仍是一个普通目录，系统发行版却不存在（`wsl.exe --system` 报 `WSL_E_GUI_APPLICATIONS_DISABLED`）。
  原来按“目录存在”判断 WSLg 在运行，于是因为“看不进系统发行版”而拒绝；现在按 `/mnt/wslg` 是不是挂载点判断（WSLg 开着时它是挂载点，已核对）。
- 抓完后 `.wslconfig` 按备份还原，WSLg 重新启用。
- `docs/research/2026-12-06-b4-capability-probe.md` 写的 `vail_supported=0` 当时没有留下原始答复；这次的答复与它一致。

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
| 12:2 | 0（2026-12-12） | 失败，`0xc0000001`（2026-12-09） | 主机不支持 VAIL：两样证据一致 |

- 可以说的：这台机器上，主机回报不支持 VAIL，也拒绝把一个 D3D12 堆共享出去。
- 不能说的：是什么决定了这一位（Windows 版本、显卡驱动、主机上的某项设置），别的机器是不是 1。“永久”也不能说：主机更新之后可以重抓一次（要临时关 WSLg）。
- 对显示路径的含义：guest 渲染的 GPU 纹理直接交给主机显示端（Z0）在这台机器上走不通。显示路径的计划（[../superpowers/plans/2026-12-09-display-frame-rate.md](../superpowers/plans/2026-12-09-display-frame-rate.md)）不依赖它。
