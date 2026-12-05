# B4 capability probe: is_vail_supported = 0 (2026-12-06)

Status: **READ. The host reports `is_vail_supported = 0`.** VAIL object sharing
(`ShareWithHost`) is not supported by this host, so B4 / true zero-copy (Z0) is **closed
on this machine**; the `c0000001` refusals of a 16 MiB heap and a shared fence were a host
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

## Tool

`tools/debug/vail_probe.py --log FILE` reads a saved log and prints
`VAIL_SUPPORTED=0|1|unknown`; its extractor is pinned by
`tests/tools/test_vail_probe.py`.
