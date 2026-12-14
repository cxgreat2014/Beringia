/* SPDX-License-Identifier: APSL-2.0 */
/* beringia_xnu.ko internals. */
#ifndef BERINGIA_LOADER_H
#define BERINGIA_LOADER_H

#include <linux/types.h>
#include <beringia/host.h>
#include <beringia/abi.h>

#define LDR_MAX_RANGES 32	/* beringia_host.ko's own limit: carve-outs plus the pieces of ram= */

struct ldr {
	struct bh_mem_range ranges[LDR_MAX_RANGES];
	int nranges;
	struct bh_mem_range low;        /* the range below 4 GiB that holds the kernel and the boot data */
	u64 slide;                      /* VA and PA slide of the kernel (= low.pa) */
	u64 kaddr, kend;                /* physical extent of the kernel image */
	u64 boot_args_pa, memmap_pa, dt_pa, dt_len, pml4_pa, physfree;
	const char *ramdisk_path;       /* a memory-disk image to boot from (memdev pmd0), or NULL */
	u64 ramdisk_pa, ramdisk_size;   /* where ldr_boot_build placed it (reserved in the memory map) */
	void *disk_file;                /* disk=PATH, host block unit 0; held open until all hosted CPUs stop */
	u64 disk_size;                  /* bytes, a nonzero multiple of BERINGIA_BLOCK_SIZE */
	int disk_read_only;             /* disk= was opened read-only */
	u8 osk[64];                     /* the DSMOS key the user supplied (osk=FILE), for BeringiaSMC; never built in */
	int have_osk;
	char boot_uuid[37];             /* boot_uuid=: the system disk's APFS volume group, upper case; "" for none */
	u32 fb_width, fb_height;        /* the boot framebuffer (fb=WxH), XRGB8888; 0: none */
	u32 fb_stride;                  /* bytes per row */
	u64 fb_pa, fb_size;             /* taken from the top of the low carve-out, outside XNU's RAM */
	u64 sym_vstart, sym_stack, sym_hook, sym_shared, sym_call_away;     /* slid virtual addresses */
	struct beringia_shared *shared; /* host address of XNU's beringia_shared */
	unsigned int ncpus;
	int linux_cpu;                  /* Linux CPU that runs hosted CPU 0; CPU i runs on linux_cpu + i */
	int halted;                     /* XNU ended the run itself (BERINGIA_CALL_HALT): every host call aborts */
	int events_attached;            /* device_events handed to the host (kernel_abi >= 5, ldr_hostcall) */
};

extern struct ldr ldr;

/* macho.c: load the kernel Mach-O (file image f, n bytes) at its slid addresses; resolve the symbols we need. */
int ldr_macho_load(const u8 *f, u64 n);
/* boot.c */
int ldr_boot_build(const char *cmdline);
/* hostcalls.c */
long ldr_hostcall(int cpu, unsigned long nr, unsigned long a1, unsigned long a2);
/* at the stop: the NMI lines still counted (ldr_nmi_line), and a fresh count for the next run */
void ldr_nmi_flush(void);
/* cpustats.c: host calls by kind and idle time per hosted CPU, logged every stats_secs seconds */
void ldr_stats_call(int cpu, unsigned long nr, unsigned long a1);
void ldr_stats_idle(int cpu, u64 tsc_cycles);
bool ldr_stats_timing(void);
void ldr_stats_time(int cpu, unsigned long nr, u64 tsc_cycles);

/* host address of a kernel-image VA (slid) or physical address; NULL when outside XNU's RAM */
static inline void *ldr_kva(u64 va, u64 len)
{
	return bh_phys(va - 0xffffff8000000000ULL, len);
}

#endif
