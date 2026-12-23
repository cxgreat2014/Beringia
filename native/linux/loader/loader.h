/* SPDX-License-Identifier: APSL-2.0 */
/* beringia_xnu.ko internals: all state is per-instance inside struct ldr (ADR 0019). */
#ifndef BERINGIA_LOADER_H
#define BERINGIA_LOADER_H

#include <linux/atomic.h>
#include <linux/mutex.h>
#include <linux/types.h>
#include <beringia/host.h>
#include <beringia/abi.h>

#define LDR_MAX_RANGES  32
#define LDR_NMI_KINDS   2
#define LDR_ST_KINDS    7
#define LDR_ST_TIME_CPUS 16
#define LDR_ST_BUCKETS  100
#define LDR_ST_VECTORS  33
#define LDR_TK_KINDS    9

struct ldr_nmi_log {
	u64 since;
	unsigned int shown;
	unsigned long hidden;
	unsigned long last;
	u64 last_tsc;
};

struct ldr_cpu_stats {
	u64 calls[LDR_ST_KINDS];
	u64 idle_tsc;
};

struct ldr {
	struct bh_instance *inst;
	struct bh_mem_range ranges[LDR_MAX_RANGES];
	int nranges;
	struct bh_mem_range low;
	u64 slide;
	u64 kaddr, kend;
	u64 boot_args_pa, memmap_pa, dt_pa, dt_len, pml4_pa, physfree;
	const char *ramdisk_path;
	u64 ramdisk_pa, ramdisk_size;
	const char *trust_cache_path;
	u64 trust_cache_pa, trust_cache_size;
	void *nvram_file;
	struct mutex nvram_io_lock;
	u8 root_hash[32];
	int have_root_hash;
	u32 csr_config;
	int have_csr;
	int ota_ramdisk;
	void *disk_file;
	u64 disk_size;
	int disk_read_only;
	struct mutex block_io_lock;
	u8 osk[64];
	int have_osk;
	char boot_uuid[37];
	u32 fb_width, fb_height;
	u32 fb_stride;
	u64 fb_pa, fb_size;
	u64 sym_vstart, sym_stack, sym_hook, sym_shared, sym_call_away;
	struct beringia_shared *shared;
	unsigned int ncpus;
	int linux_cpu;
	int halted;
	unsigned int halt_reason;
	int events_attached;

	/* Per-instance hostcall counters & debug one-shots. */
	unsigned long hc_count, fwd_count, tmr_count, fire_count, idle_count;
	int halt_spun, halt_dropped, halt_looped, halt_blocked, wedge_spun;
	unsigned long halt_loop_calls;

	/* Per-instance NMI rate-limit log. */
	struct ldr_nmi_log nmi_log[BERINGIA_MAX_CPUS][LDR_NMI_KINDS];

	/* Per-instance console line buffers (one per hosted CPU). */
	char console_buf[BERINGIA_MAX_CPUS][sizeof(((struct beringia_cpu_shared *)0)->console) + 1];
	char console_full[BERINGIA_MAX_CPUS][sizeof(((struct beringia_cpu_shared *)0)->console) + 17];

	/* Per-instance CPU stats (cpustats.c). */
	struct ldr_cpu_stats stats[BERINGIA_MAX_CPUS];
	struct ldr_cpu_stats seen[BERINGIA_MAX_CPUS];
	u32 tk_hist[LDR_ST_TIME_CPUS][LDR_TK_KINDS][LDR_ST_BUCKETS];
	u64 tk_sum[LDR_ST_TIME_CPUS][LDR_TK_KINDS];
	u32 vec_count[LDR_ST_TIME_CPUS][LDR_ST_VECTORS];
	atomic64_t stats_next;
	u64 stats_last;
};

int ldr_macho_load(struct ldr *l, const u8 *f, u64 n);
int ldr_boot_build(struct ldr *l, const char *cmdline);
long ldr_hostcall(struct bh_instance *inst, int cpu, unsigned long nr, unsigned long a1, unsigned long a2);
void ldr_nmi_flush(struct ldr *l);
void ldr_stats_call(struct ldr *l, int cpu, unsigned long nr, unsigned long a1);
void ldr_stats_idle(struct ldr *l, int cpu, u64 tsc_cycles);
bool ldr_stats_timing(void);
void ldr_stats_time(struct ldr *l, int cpu, unsigned long nr, u64 tsc_cycles);

static inline void *ldr_kva(struct ldr *l, u64 va, u64 len)
{
	return bh_phys(l->inst, va - 0xffffff8000000000ULL, len);
}

#endif /* BERINGIA_LOADER_H */
