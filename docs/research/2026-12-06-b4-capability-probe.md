<!-- SPDX-License-Identifier: GPL-2.0-only -->
# B4 capability probe: is_vail_supported = 0 (2026-12-06)

> **Re-check, 2026-12-09.** No raw reply was kept with the value below, and it could not be read again: the capture
> script refuses while WSLg holds `/dev/dxg`. What is checked is that the host refuses `ShareWithHost` with
> `0xc0000001`; whether the capability bit is the reason is not known. Read "closed on this machine" and the adapter
> values below as unverified. The record: [2026-12-06-vail-recheck.md](2026-12-06-vail-recheck.md).

Status: **READ. The host reports `is_vail_supported = 0`.** VAIL object sharing
(`ShareWithHost`) is not supported by this host, so B4 / true zero-copy (Z0) is **closed
on this machine**; the `0xc0000001` refusals of a 16 MiB heap and a shared fence were a host
capability limit, not a flag or object-type mistake. `va_backed_vm = 1`,
`async_msg_enabled = 1`, `hw_sch_enabled = 1` were read in the same answer.

## Result

```
vail_probe: vail_supported=0 va_backed=1 async_msg=1 hw_sch=1
```

The word at offset 12 of `dxgkvmb_command_getinternaladapterinfo_return` was read in the
`kretprobe` of `dxgvmb_send_sync_msg` (its 4th argument is the reply buffer); bit 2 is
`is_vail_supported`, bit 5 `va_backed_vm`, bit 6 `async_msg_enabled`, bit 3
`hw_sch_enabled` (`drivers/hv/dxgkrnl/dxgvmbus.h:313-330`). dxgkrnl itself drops these bits
(`dxgvmbus.c:1289-1326`), which is why nothing in userland could see them.

## How it was read (no kernel rebuild)

The call happens once per adapter setup, at the VMBus probe, before userspace; a live kprobe
cannot catch it. The adapter was therefore recreated at runtime in the order the driver
expects, with bpftrace armed:

1. arm the bpftrace program (below);
2. unbind the dxg **PCI** device (`/sys/bus/pci/drivers/dxgkrnl/unbind`, e.g. `fb06:00:00.0`);
3. unbind the **VMBus** VGPU device (`/sys/bus/vmbus/drivers/dxgkrnl/unbind`,
   `711dad3a-73ce-468b-90a9-ede6906841b2`);
4. bind the PCI device (a new adapter is created in `WAITING_VMBUS`);
5. bind the VMBus device (`dxg_probe_vmbus` adds the vGPU channel and
   `dxgglobal_start_adapters` starts the waiting adapter → `dxgadapter_set_vmbus` →
   `dxgvmb_send_open_adapter` + `dxgvmb_send_get_internal_adapter_info`).

The first two attempts failed and are recorded: a VMBus-only rebind does not restart an
adapter whose state is `STOPPED` (`dxgglobal_start_adapters` starts only `WAITING_VMBUS`),
and a PCI unbind without the ordered rebind removed the device and coincided with a WSL VM
restart. The ordered sequence above completed in one try, and the GPU came back
(`vulkaninfo` enumerates the RTX 3060 Ti through dzn afterwards).

bpftrace program (v0.20.2):

```
kprobe:dxg_pci_probe_device { printf("EV pci_probe\n"); }
kprobe:dxgglobal_create_adapter { printf("EV create_adapter\n"); }
kprobe:dxgadapter_start { printf("EV adapter_start\n"); }
kprobe:dxgadapter_set_vmbus { printf("EV set_vmbus\n"); }
kprobe:dxgvmb_send_get_internal_adapter_info { printf("EV getinfo\n"); @armed[tid] = 1; }
kprobe:dxgvmb_send_sync_msg /@armed[tid] == 1/ { @buf[tid] = arg3; }
kretprobe:dxgvmb_send_sync_msg /@armed[tid] == 1/ {
    $p = @buf[tid];
    $w = $p ? *(uint32*)($p + 12) : 0;
    printf("vail_probe: vail_supported=%d va_backed=%d async_msg=%d hw_sch=%d\n",
           ($w >> 2) & 1, ($w >> 5) & 1, ($w >> 6) & 1, ($w >> 3) & 1);
    @armed[tid] = 0; @buf[tid] = 0; @done = 1;
}
```

## Decision

- **B4 / Z0 is closed on this host.** No further ShareWithHost flag or object-type
  experiments; do not revive it without a different host that reports the bit set.
- The zero-copy work therefore continues with **Z1**: the daemon writes the frame into the
  guest IOSurface pages and the PRESENT answer is the reuse ACK
  (`docs/research/2026-12-06-zero-copy-protocol.md`), plus B7 overlap. Both still require
  the per-command-buffer readback cost to fall (E1–E3).

## Host prerequisite audit (2026-12-06)

A commonly cited prerequisite list for VAIL/`ShareWithHost` (Windows 11 22H2+, WDDM 2.7+
GPU-PV, a WSL-capable vendor driver, `/dev/dxg`, Mesa d3d12) was checked against this host.
Every item that can be checked is already satisfied, yet the host still reports
`is_vail_supported = 0`:

| requirement | this host | verdict |
|---|---|---|
| Windows 11 22H2+ | 10.0.26300 (well above 22621) | met |
| WDDM 2.7+ GPU-PV | dxdiag: Driver Model **WDDM 3.2** | met |
| WSL-capable vendor driver | NVIDIA RTX 3060 Ti, driver 32.0.16.1088 (2026-07); `/dev/dxg` present; dzn enumerates the GPU | met |
| guest `/dev/dxg` | present (`crw-rw-rw- 10,258`) | met |
| Mesa d3d12 / dzn stack | WSLg works, Dozen enumerates the adapter | met (irrelevant to the bit) |
| `GpuVirtualizationFlags` | absent under `HKLM\SYSTEM\CurrentControlSet\Control\GraphicsDrivers` (no `WDDMVersion` value either) | a dev override, not a normal switch; absent |
| IOMMU isolation | this is WSL's Mirror assignment, not a GPU-P partition | not applicable |

*(2026-12-09: the values in this paragraph come from the same probe output, of which no raw copy was kept:
unverified.)* The full adapter info read in the same probe explains the gap: `types = 0x000c03` is
`post_device | post_device_certain | child_id_support_dwm_clone(2)` with **no
`virtual_render_device` bit**, the description is the physical **NVIDIA GeForce RTX 3060 Ti**,
and `va_backed_vm = 1, async_msg_enabled = 1, hw_sch_enabled = 1` — the host knows the GPU
and the stack is complete, but it does not offer VAIL sharing for the mirrored physical
adapter. Two clarifications about the cited list:

- dxgkrnl's `vail_nt_handle` / `is_vail_supported` is the **D3D12/GPU-PV object-sharing**
  capability (`ID3D12VirtualizationGuestDevice::ShareWithHost`, Windows 11 22H2+), not the
  WSLg/FreeRDP shared-section Present path that this project also calls VAIL. The probe
  called `ShareWithHost` through `/usr/lib/wsl/lib/libd3d12core` + DXCore, so the value read
  is the GPU-PV bit.
- The Mesa/dzn/GALLIUM_DRIVER items belong to the WSLg client GL/Vulkan stack; they cannot
  influence `is_vail_supported`, which the host returns in `GETINTERNALADAPTERINFO` before
  any Mesa code runs.

There is therefore no guest-side or documented WSL switch: WSL's GPU assignment enum has
only `Mirror` (`IVirtualMachineBackend.h:587-594`, `hcs.cpp:482-495`), `.wslconfig`'s
`wsl2.gpuSupport` only enables the mirror (`WslCoreConfig.h:273,358`), and the decisive
condition is the host's vGPU mode/policy. Enabling it would require a host that exposes a
GPU-PV/virtual-render adapter (e.g. a Hyper-V GPU-partition VM) or a Windows/WSL vGPU build
that advertises VAIL for mirror adapters; neither is available on this machine.

## Tool

`tools/debug/vail_probe.py --log FILE` reads a saved log and prints
`VAIL_SUPPORTED=0|1|unknown`; its extractor is pinned by
`tests/tools/test_vail_probe.py`.
