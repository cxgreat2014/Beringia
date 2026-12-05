# B4 capability probe: is_vail_supported (2026-12-06)

Status: **protocol written; the bit is not yet read.** The no-reboot probe cannot observe
the call on this host, and both remaining paths need the user's approval. Until the bit is
read, B4/VAIL object sharing stays **UNKNOWN** on this machine; do not retry object flags.

## Why this bit decides B4

The host answers `GETINTERNALADAPTERINFO` with `dxgkvmb_command_getinternaladapterinfo_return`
(`drivers/hv/dxgkrnl/dxgvmbus.h:313-330`), which carries `is_vail_supported:1` (bit 2 of the
word at offset 12), `va_backed_vm` (bit 5) and `async_msg_enabled` (bit 6). The guest stores
only four other fields and **drops these bits** (`dxgvmbus.c:1289-1326`), so nothing in
userland can currently answer whether the host supports VAIL sharing. The `ShareWithHost`
request itself carries only `device_handle` + `object_handle` (`dxgvmbus.c:1188-1224`), and
the host refused both a 16 MiB heap and a shared fence with `c0000001`.

## What was tried (no reboot)

- Kernel config on this host: `CONFIG_BPF=y`, `CONFIG_KPROBES=y`, `CONFIG_KPROBE_EVENTS=y`,
  `CONFIG_DEBUG_INFO_BTF=y` — BTF and kprobes are available.
- The probe target is the 4th argument of `dxgvmb_send_sync_msg`, the `result` buffer whose
  word at offset 12 is read as `(word >> 2) & 1` for `is_vail_supported`.
- **Blocker:** `dxgvmb_send_get_internal_adapter_info` is called once, from
  `dxgadapter_set_vmbus()` during the VMBus probe (`dxgadapter.c:24-56`); `CONFIG_DXGKRNL=y`
  makes dxgkrnl built-in, so the call happened at WSL boot, before any probe could arm.
  A live kprobe cannot see it; the adapter would have to be re-probed.
- `bpftrace` is not installed on this distro (no `bpftrace`, `perf` or `trace-cmd` in PATH).

## Two paths from here (both need approval)

1. **VMBus re-probe (reversible, disruptive):** arm a bpftrace program
   (`kprobe:dxgvmb_send_get_internal_adapter_info` → mark tid; `kretprobe:dxgvmb_send_sync_msg`
   with that tid → read `arg3 + 12`, extract bit 2), then unbind and rebind the dxg VMBus
   device. This tears down the GPU device for the duration; WSLg/gpud must be idle, and the
   bind must be restored immediately. Risk: the GPU stack does not come back until WSL
   restarts.
2. **One-line kernel log (needs `.wslconfig`):** add
   `DXG_TRACE("vail_supported=%u va_backed=%u", result.is_vail_supported, result.va_backed_vm);`
   to `dxgvmb_send_get_internal_adapter_info`, rebuild the `linux-msft-wsl-6.18.y` kernel,
   install it via `.wslconfig`'s `kernel=`, reboot WSL, read dmesg. The project's standing
   rule forbids changing `.wslconfig` without explicit approval.

## Tool

`tools/debug/vail_probe.py --log FILE` reads a saved log and prints
`VAIL_SUPPORTED=0|1|unknown` from a `vail_supported=` line. Its extractor is pinned by
`tests/tools/test_vail_probe.py`.

## Decision

- Until the bit is read: B4 stays UNKNOWN; no more ShareWithHost flag experiments.
- If the bit is 0: B4 (and true zero-copy through VAIL) is closed on this host.
- If the bit is 1: one small object-type matrix (heap / texture / fence) is justified before
  closing or reviving B4.
