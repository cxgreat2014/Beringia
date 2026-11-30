<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 0007 — Only the kernel's range is reserved; the rest of XNU's RAM is taken from Linux per run

Status: proposed (implemented in `host/mem.c`; not validated by a boot yet)

## Context

ADR 0001 gives XNU real physical memory that Linux never manages: 7 GiB reserved with `memmap=` when the WSL VM boots
(3 GiB below 4 GiB, 4 GiB above). Linux loses those 7 GiB for as long as the VM runs, whether XNU runs or not, and
changing the amount needs a WSL restart. ADR 0001 kept CMA out because a multi-GiB contiguous allocation from a running
system is unreliable, and because the range below 4 GiB has to be at a fixed place.

Only the second reason applies to all of XNU's RAM. The range that holds XNU's kernel must be below 4 GiB with
`physical = virtual - KERNEL_BASE` at a fixed slide, and its early allocations must be within reach of the bootstrap
page tables. The rest of XNU's RAM can be anywhere, and in several pieces: XNU takes any number of conventional ranges
from the EFI memory map (up to `PMAP_MEMORY_REGIONS_SIZE`, 128). The arm64 project this design follows (xnulinux) takes
its foreign kernel's RAM in this order: a carve-out, a CMA reservation, the CMA area on demand, `alloc_contig_pages()`.

## Decision

- The range below 4 GiB stays a `memmap=` carve-out (`beringia_host.ko carve=`), as in ADR 0001.
- More RAM is taken from Linux when `beringia_host.ko` loads and given back when it unloads (`ram=SIZE`,
  `BERINGIA_RAM`). The pieces are physically contiguous and above 4 GiB. Each piece comes from the default CMA area
  (`cma=SIZE@BASE-END` on the Linux command line) if there is one. Otherwise it comes from `alloc_contig_pages()`, which
  migrates movable pages out of a free-enough range and can fail when memory is fragmented. A piece that cannot be had
  whole is tried in halves, down to 256 MiB.
- `cma_alloc`, `cma_release`, `alloc_contig_pages` and the default CMA area are not exported to modules. They are found
  through kallsyms (itself found through a kprobe), as xnulinux does. The function pointers have the kernel headers'
  own types, so a changed signature fails the build.
- The pieces are zeroed before XNU gets them. The loader lists all ranges in the EFI memory map in ascending order.
  The kernel's range is the first carve-out that fits, never a piece taken from Linux.

## Consequences

- With a CMA area in place of the high `memmap=` range (for example `memmap=3G$0x20000000 cma=4G@0x400000000-0x500000000`
  and `carve=0x20000000:0xc0000000 ram=4G`), XNU sees the same physical layout as before. Between runs, those 4 GiB
  serve Linux's movable allocations (the page cache, anonymous memory). A run's `cma_alloc` migrates them out. That can
  fail when pages in the area are pinned, and the module load then fails with a log line saying how much was missing.
- Without `cma=`, `ram=` still works on a kernel that has `CONFIG_CONTIG_ALLOC` (the WSL kernel has). It works best
  early after boot; on a fragmented system it fails cleanly instead of degrading.
- Linux keeps its direct-map (write-back) view of the pieces, as its view of a carve-out is write-back too. XNU must not
  map them with another memory type in ways that would matter (it maps RAM write-back; the framebuffer is in the
  carve-out).
- The host module now depends on kprobes and `CONFIG_KALLSYMS_ALL` when `ram=` is given (the WSL kernel config has both).
