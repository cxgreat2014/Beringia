// SPDX-License-Identifier: GPL-2.0-only
/*
 * World-switch self-test (ROADMAP M1, ADR 0019): run the tiny foreign kernel of selftest_asm.S on 1..4 concurrent
 * ephemeral instances (each with N CPUs) and verify world-switch integrity, interrupt forwarding, MSR preservation,
 * wedge detection, NMI recall, and multi-instance isolation.
 */
#include <linux/kernel.h>
#include <linux/module.h>
#include <linux/gfp.h>
#include <linux/mm.h>
#include <linux/delay.h>
#include <linux/ktime.h>
#include <linux/math64.h>
#include <linux/atomic.h>
#include <linux/mutex.h>
#include <linux/slab.h>
#include <asm/tlbflush.h>
#include <asm/msr.h>
#include <asm/tsc.h>
#include <asm/desc_defs.h>
#include <linux/moduleparam.h>
#include "internal.h"
#include "arch/x86_64/world.h"

#define ST_MAX_TOTAL    16
#define ST_MAX_INSTS    4

void bh_st_main(void);
void bh_st_tr_probe(void);
void bh_st_ud(void);
void bh_st_vectors(void);
void bh_st_nmi(void);
void bh_st_boot(void);
extern u64 bh_st_loops, bh_st_uds;
extern u64 bh_st_msr_bad;
extern u64 bh_st_trips, bh_st_trip_sum, bh_st_trip_min;
extern u64 bh_st_wedge_cycles;
extern u64 bh_st_boot_cycles;
extern const char bh_st_wedge_loop[], bh_st_wedge_end[];
struct desc_ptr bh_st_idtr;

struct bh_gate16 {
	u16 off0, sel;
	u8 ist, type;
	u16 off1;
	u32 off2, zero;
} __packed;

static struct bh_gate16 st_idt[256] __aligned(4096);

/* selftest_tr: indexed by the world slot (w->index) from selftest_asm.S (rdpid & 0xffff). */
struct bh_st_tr {
	struct desc_ptr gdtr;
	u8 pad[6];
	u64 probe;
	u64 before, after;
	u64 done;
	u64 gdt[16];
	u8 tss[128];
} __aligned(64);
static_assert(offsetof(struct bh_st_tr, probe) == 16 && offsetof(struct bh_st_tr, done) == 40);
static_assert(sizeof(struct bh_st_tr) == 320);
struct bh_st_tr bh_st_tr[BH_MAX_CPUS];

static u8 st_stack[ST_MAX_TOTAL][16384] __aligned(4096);
static u8 st_ist[ST_MAX_TOTAL][8192] __aligned(4096);
static DEFINE_MUTEX(st_run_lock);
static atomic_long_t st_irqs, st_yields, st_sleeps, st_vec_count[256];
static atomic_long_t st_diag, st_diag_in;

static unsigned int selftest_sleep;
module_param(selftest_sleep, uint, 0444);
MODULE_PARM_DESC(selftest_sleep, "self-test: every Nth host call sleeps ~1 ms in bh_idle (0: never)");
static unsigned int selftest_tamper;
module_param(selftest_tamper, uint, 0444);
MODULE_PARM_DESC(selftest_tamper, "self-test: the foreign kernel changes IA32_PAT; the host must restore it");
static unsigned int selftest_cpu = 1;
module_param(selftest_cpu, uint, 0444);
MODULE_PARM_DESC(selftest_cpu, "self-test: the first Linux CPU it runs on (default 1)");
static unsigned int selftest_wedge;
module_param(selftest_wedge, uint, 0444);
MODULE_PARM_DESC(selftest_wedge, "seconds one self-test CPU spins once with interrupts off and no host call (0: none)");
static unsigned int selftest_boot_idt;
module_param(selftest_boot_idt, uint, 0444);
MODULE_PARM_DESC(selftest_boot_idt, "self-test: CPU 0 spins selftest_wedge seconds at entry on boot IDT");
static unsigned int selftest_restart;
module_param(selftest_restart, uint, 0444);
MODULE_PARM_DESC(selftest_restart, "self-test: diagnostic NMIs go to Linux unclaimed; then restart and check no repeat");
static unsigned int selftest_nmi;
module_param(selftest_nmi, uint, 0444);
MODULE_PARM_DESC(selftest_nmi, "self-test: software NMIs injected into host calls (debug_hc_nmi)");
static unsigned int selftest_tr;
module_param(selftest_tr, uint, 0444);
MODULE_PARM_DESC(selftest_tr, "self-test: host call between GDT load and TR load preserves TSS descriptor and TR");
#define ST_RESTART_SECS 3
static unsigned int selftest_logblock;
module_param(selftest_logblock, uint, 0444);
MODULE_PARM_DESC(selftest_logblock, "self-test: every Nth yield logs from a sleepable host call (0: never)");
static unsigned int selftest_io;
module_param(selftest_io, uint, 0444);
MODULE_PARM_DESC(selftest_io, "self-test: every Nth yield writes to selftest_io_file from a sleepable host call");
static char *selftest_io_file;
module_param(selftest_io_file, charp, 0444);
MODULE_PARM_DESC(selftest_io_file, "self-test: the file selftest_io writes (>= 16 MiB)");

#define ST_TR_VECTOR	0x80
#define ST_NMI_POINTS	15
static ktime_t st_end;
static int st_failed;
static unsigned int selftest_msr;
module_param(selftest_msr, uint, 0444);
MODULE_PARM_DESC(selftest_msr, "self-test: test kernel writes IA32_CSTAR and verifies it and TSC_AUX after every host call");
static unsigned int selftest_trip_ns;
module_param(selftest_trip_ns, uint, 0444);
MODULE_PARM_DESC(selftest_trip_ns, "self-test: shortest round trip of a yield may not exceed this many ns (0: only reported)");

static const struct {
	const char *name;
	u32 msr;
} st_msrs[] = {
	{ "LSTAR", MSR_LSTAR }, { "STAR", MSR_STAR }, { "CSTAR", MSR_CSTAR }, { "SYSCALL_MASK", MSR_SYSCALL_MASK },
	{ "SYSENTER_CS", MSR_IA32_SYSENTER_CS }, { "SYSENTER_ESP", MSR_IA32_SYSENTER_ESP },
	{ "SYSENTER_EIP", MSR_IA32_SYSENTER_EIP }, { "TSC_AUX", MSR_TSC_AUX }, { "IA32_PAT", MSR_IA32_CR_PAT },
};
static u64 st_msr_before[ST_MAX_TOTAL][ARRAY_SIZE(st_msrs)];

static void st_msrs_read(const int *lcpus, int n, bool after)
{
	int i, k;
	u64 v;

	for (i = 0; i < n; i++) {
		for (k = 0; k < ARRAY_SIZE(st_msrs); k++) {
			if (rdmsrq_safe_on_cpu(lcpus[i], st_msrs[k].msr, &v))
				v = ~0ULL;
			if (!after) {
				st_msr_before[i][k] = v;
			} else if (v != st_msr_before[i][k]) {
				bh_logf(NULL, "selftest: Linux CPU %d: %s is %#llx after the run, was %#llx",
					lcpus[i], st_msrs[k].name, v, st_msr_before[i][k]);
				st_failed = 1;
			}
		}
	}
}

static struct {
	u64 in, back, handovers, trips, point[4], unclaimed;
} st_nmi;

static void st_tr_setup(int slot, int wslot)
{
	struct bh_st_tr *t = &bh_st_tr[wslot];
	u64 tss = (u64)t->tss;

	memset(t, 0, sizeof(*t));
	t->gdt[1] = 0x00af9b000000ffffULL;
	t->gdt[2] = 0x00cf93000000ffffULL;
	t->gdt[8] = 103 | ((tss & 0xffffff) << 16) | (0x89ULL << 40) | (((tss >> 24) & 0xff) << 56);
	t->gdt[9] = tss >> 32;
	*(u64 *)(t->tss + 36) = (u64)(st_ist[slot] + sizeof(st_ist[slot]) / 2);
	*(u16 *)(t->tss + 102) = 104;
	t->gdtr.size = sizeof(t->gdt) - 1;
	t->gdtr.address = (unsigned long)t->gdt;
}

static void st_tr_check(const int *wslots, int n)
{
	int i;

	for (i = 0; i < n; i++) {
		struct bh_st_tr *t = &bh_st_tr[wslots[i]];
		u64 boot = (u64)(st_ist[i] + sizeof(st_ist[i])) - 40;
		u64 own = (u64)(st_ist[i] + sizeof(st_ist[i]) / 2) - 40;

		bh_logf(NULL, "selftest: slot %d (wslot %d): TR test %s: after host call on %s TSS's IST1, after ltr on %s's",
			i, wslots[i], t->done ? "done" : "NOT done",
			t->before == boot ? "boot" : t->before == own ? "second" : "UNKNOWN",
			t->after == boot ? "boot" : t->after == own ? "second" : "UNKNOWN");
		if (!t->done || t->before != boot || t->after != own)
			st_failed = 1;
	}
}

static void st_nmi_add(const int *wslots, int n)
{
	int i, k;

	for (i = 0; i < n; i++) {
		struct bh_world *w = &bh_worlds[wslots[i]];

		st_nmi.in += w->nmi_in;
		st_nmi.back += w->nmi_back;
		st_nmi.handovers += w->nmi_handovers;
		st_nmi.trips += w->nmi_trips;
		st_nmi.unclaimed += w->dbg_unclaimed;
		for (k = 0; k < 4; k++)
			st_nmi.point[k] += w->dbg_done[k];
	}
}

static void st_gate(int v, void *fn, u8 ist)
{
	u64 a = (u64)fn;

	st_idt[v].off0 = a & 0xffff;
	st_idt[v].off1 = (a >> 16) & 0xffff;
	st_idt[v].off2 = a >> 32;
	st_idt[v].sel = BHW_F_CS;
	st_idt[v].ist = ist;
	st_idt[v].type = 0x8e;
	st_idt[v].zero = 0;
}

#define ST_LOG_LIMIT_NS	(100 * NSEC_PER_MSEC)
static atomic_long_t st_logs, st_logs_slow;
static atomic64_t st_log_max_ns;

static void st_log_sleepable(struct bh_instance *inst, int cpu)
{
	long k = atomic_long_inc_return(&st_logs);
	u64 t0 = ktime_get_ns(), d, max;

	preempt_enable();
	local_irq_enable();
	bh_logf(inst, "selftest cpu %d: line %ld from a sleepable host call", cpu, k);
	local_irq_disable();
	preempt_disable();
	d = ktime_get_ns() - t0;
	max = atomic64_read(&st_log_max_ns);
	while (d > max && !atomic64_try_cmpxchg(&st_log_max_ns, &max, d))
		;
	if (d >= ST_LOG_LIMIT_NS) {
		atomic_long_inc(&st_logs_slow);
		bh_logf(inst, "selftest cpu %d: line %ld took %llu ms to log", cpu, k, d / NSEC_PER_MSEC);
	}
}

#define ST_IO_LIMIT_NS	NSEC_PER_SEC
#define ST_IO_BYTES	65536
#define ST_IO_SLOTS	256
static void *st_io_f;
static DEFINE_MUTEX(st_io_lock);
static u8 st_io_buf[ST_IO_BYTES];
static atomic_long_t st_ios, st_ios_slow, st_io_errors;
static atomic64_t st_io_max_ns;

static void st_io_sleepable(struct bh_instance *inst, int cpu)
{
	long k = atomic_long_inc_return(&st_ios), n;
	u64 t0 = ktime_get_ns(), d, max;

	preempt_enable();
	local_irq_enable();
	mutex_lock(&st_io_lock);
	n = bh_file_rw(st_io_f, 1, st_io_buf, ST_IO_BYTES, (u64)(k % ST_IO_SLOTS) * ST_IO_BYTES);
	if (n == ST_IO_BYTES && k % 8 == 0 && bh_file_sync(st_io_f))
		n = -EIO;
	mutex_unlock(&st_io_lock);
	local_irq_disable();
	preempt_disable();
	d = ktime_get_ns() - t0;
	max = atomic64_read(&st_io_max_ns);
	while (d > max && !atomic64_try_cmpxchg(&st_io_max_ns, &max, d))
		;
	if (n != ST_IO_BYTES) {
		atomic_long_inc(&st_io_errors);
		bh_logf(inst, "selftest cpu %d: file I/O %ld failed (%ld)", cpu, k, n);
	}
	if (d >= ST_IO_LIMIT_NS) {
		atomic_long_inc(&st_ios_slow);
		bh_logf(inst, "selftest cpu %d: file I/O %ld took %llu ms", cpu, k, d / NSEC_PER_MSEC);
	}
}

static long st_hostcall(struct bh_instance *inst, int cpu, unsigned long nr, unsigned long a1, unsigned long a2)
{
	switch (nr) {
	case 16:
		if (a1 == 2 && bh_cpu_claim_recall_nmi(inst, cpu))
			return BH_ABORT;
		if (a1 == 2 && !selftest_restart && bh_cpu_claim_diag_nmi(inst, cpu)) {
			atomic_long_inc(&st_diag);
			if (a2 >= (unsigned long)bh_st_wedge_loop && a2 < (unsigned long)bh_st_wedge_end)
				atomic_long_inc(&st_diag_in);
			else
				bh_logf(inst, "selftest cpu %d: diagnostic NMI outside the wedge loop at %#lx", cpu, a2);
			return 0;
		}
		atomic_long_inc(&st_irqs);
		atomic_long_inc(&st_vec_count[a1 & 0xff]);
		bh_reinject_irq(a1);
		return 0;
	case 21: {
		long n = atomic_long_inc_return(&st_yields);

		if (bh_stop_requested(inst, cpu) || ktime_after(ktime_get(), st_end))
			return BH_ABORT;
		if (selftest_logblock && n % selftest_logblock == 0)
			st_log_sleepable(inst, cpu);
		if (st_io_f && n % selftest_io == 0)
			st_io_sleepable(inst, cpu);
		if (selftest_sleep && n % selftest_sleep == 0) {
			atomic_long_inc(&st_sleeps);
			bh_idle(inst, cpu, rdtsc() + tsc_khz, NULL);
		} else {
			bh_yield();
		}
		return 0;
	}
	case 0xfff0:
		bh_logf(inst, "selftest cpu %d: unexpected vector %lu at %#lx", cpu, a1, a2);
		st_failed = 1;
		return BH_ABORT;
	default:
		bh_logf(inst, "selftest cpu %d: unknown host call %lu", cpu, nr);
		st_failed = 1;
		return BH_ABORT;
	}
}

int bh_selftest_multi(unsigned int instances, unsigned int ncpus, unsigned int seconds, unsigned int spin)
{
	struct bh_instance *insts[ST_MAX_INSTS] = { NULL };
	unsigned long pml4[ST_MAX_TOTAL] = { 0 };
	int lcpus[ST_MAX_TOTAL] = { 0 };
	int wslots[ST_MAX_TOTAL] = { 0 };
	unsigned int total_cpus = instances * ncpus;
	unsigned int k, i;
	int v, phase, started = 0, err = 0;
	bool restarted = false;
	long irqs, yields, sleeps, diffs0, diffs, diag, inside, urets0;
	unsigned int reports0, reports, held0, held, lines0, lines1 = 0, lines;
	u64 trips, trip_min, trip_mean;

	if (instances < 1 || instances > ST_MAX_INSTS || ncpus < 1 || total_cpus > ST_MAX_TOTAL ||
	    total_cpus >= num_online_cpus())
		return -EINVAL;
	if (selftest_wedge && !bh_watch_nmis()) {
		bh_log(NULL, "selftest: selftest_wedge checks the diagnostic NMIs: wedge_nmis must be 1 or more");
		return -EINVAL;
	}

	mutex_lock(&st_run_lock);
	for (v = 0; v < 32; v++)
		st_gate(v, (u8 *)bh_boot_vectors + 16 * v, 0);
	st_gate(6, bh_st_ud, 0);
	st_gate(2, bh_st_nmi, 0);
	for (v = 32; v < 256; v++)
		st_gate(v, (u8 *)bh_st_vectors + 16 * (v - 32), 1);
	st_gate(ST_TR_VECTOR, bh_st_tr_probe, 1);

	/* Allocate ephemeral test instances and claim exclusive Linux CPUs & world slots. */
	for (k = 0; k < instances; k++) {
		char name[24];
		unsigned int req_lcpu = (instances == 1) ? selftest_cpu : BERINGIA_CPU_AUTO;

		snprintf(name, sizeof(name), "beringia-st%u", k);
		insts[k] = bh_inst_alloc_ephemeral(100 + k, name);
		if (!insts[k]) {
			err = -ENOMEM;
			goto out_free;
		}
		err = bh_cpu_pool_claim(insts[k], ncpus, req_lcpu, false);
		if (err)
			goto out_free;
		for (i = 0; i < ncpus; i++) {
			unsigned int idx = k * ncpus + i;

			lcpus[idx] = insts[k]->linux_cpu[i];
			wslots[idx] = insts[k]->wslot[i];
		}
	}

	bh_st_loops = 0;
	bh_st_uds = 0;
	atomic_long_set(&st_irqs, 0);
	atomic_long_set(&st_yields, 0);
	atomic_long_set(&st_sleeps, 0);
	atomic_long_set(&st_diag, 0);
	atomic_long_set(&st_diag_in, 0);
	atomic_long_set(&st_logs, 0);
	atomic_long_set(&st_logs_slow, 0);
	atomic64_set(&st_log_max_ns, 0);
	atomic_long_set(&st_ios, 0);
	atomic_long_set(&st_ios_slow, 0);
	atomic_long_set(&st_io_errors, 0);
	atomic64_set(&st_io_max_ns, 0);
	diffs0 = bh_world_state_diffs();
	urets0 = bh_world_user_returns();
	bh_st_msr_bad = 0;
	bh_st_trips = 0;
	bh_st_trip_sum = 0;
	bh_st_trip_min = ~0ULL;
	for (v = 0; v < 256; v++)
		atomic_long_set(&st_vec_count[v], 0);
	st_failed = 0;
	st_msrs_read(lcpus, (int)total_cpus, false);
	bh_logf(NULL, "selftest: %u instance(s) x %u CPU(s) (%u total), %u s, %u spins per host call",
		instances, ncpus, total_cpus, seconds, spin);

	if (selftest_io) {
		bh_u64 size = 0;

		st_io_f = selftest_io_file ? bh_file_open(selftest_io_file, 1, &size) : NULL;
		if (st_io_f && size < (bh_u64)ST_IO_SLOTS * ST_IO_BYTES) {
			bh_file_close(st_io_f);
			st_io_f = NULL;
		}
		if (!st_io_f) {
			bh_logf(NULL, "selftest: selftest_io needs selftest_io_file, an existing file of %u MiB or more",
				ST_IO_SLOTS * ST_IO_BYTES >> 20);
			bh_logf(NULL, "selftest: FAILED (err %d)", -ENOENT);
			err = -ENOENT;
			goto out_free;
		}
		memset(st_io_buf, 0x5a, sizeof(st_io_buf));
	}

	bh_st_wedge_cycles = selftest_boot_idt ? 0 : selftest_wedge * 1000ULL * tsc_khz;
	bh_st_boot_cycles = selftest_boot_idt ? selftest_wedge * 1000ULL * tsc_khz : 0;
	bh_st_idtr.size = sizeof(st_idt) - 1;
	bh_st_idtr.address = (unsigned long)st_idt;
	reports0 = bh_watch_reports();
	held0 = bh_watch_boot_idt_skips();
	lines0 = bh_cpu_nmi_reports();
	memset(&st_nmi, 0, sizeof(st_nmi));
	if (selftest_nmi) {
		bh_dbg_nmi_cpu = -1;
		bh_dbg_nmi_nr = -1;
		bh_dbg_nmi_a1 = -1;
		WRITE_ONCE(bh_dbg_nmi_left, selftest_nmi);
		WRITE_ONCE(bh_dbg_nmi_at, ST_NMI_POINTS);
	}

	for (phase = 0; phase < (selftest_restart ? 2 : 1) && !err; phase++) {
		unsigned int secs = phase ? ST_RESTART_SECS : seconds;

		if (phase) {
			restarted = true;
			lines1 = bh_cpu_nmi_reports();
			bh_logf(NULL, "selftest: every CPU starts again for %u s", secs);
		}
		st_end = ktime_add_ms(ktime_get(), secs * 1000ULL);
		for (k = 0; k < instances && !err; k++) {
			for (i = 0; i < ncpus; i++) {
				unsigned int idx = k * ncpus + i;
				int wslot = wslots[idx];
				struct bh_world_start st;
				bool boot = selftest_boot_idt && idx == 0;

				if (!pml4[idx])
					pml4[idx] = get_zeroed_page(GFP_KERNEL);
				if (!pml4[idx]) {
					err = -ENOMEM;
					break;
				}
				memcpy((void *)pml4[idx], __va(__read_cr3() & CR3_ADDR_MASK), PAGE_SIZE);
				if (selftest_tr)
					st_tr_setup((int)idx, wslot);
				bh_world_set_entry_idt(&bh_worlds[wslot], boot ? NULL : st_idt, sizeof(st_idt) - 1,
						       (u64)(st_ist[idx] + sizeof(st_ist[idx])));
				st.cr3 = __pa(pml4[idx]);
				st.rip = (u64)(boot ? bh_st_boot : bh_st_main);
				st.rsp = (u64)(st_stack[idx] + sizeof(st_stack[idx]));
				st.rdi = spin ?: 1;
				st.rsi = (selftest_tamper ? 1 : 0) | (selftest_tr ? 2 : 0) | (selftest_msr ? 4 : 0);
				err = bh_cpu_start(insts[k], (int)i, lcpus[idx], &st, st_hostcall);
				if (err)
					break;
				if (!phase)
					started++;
			}
		}
		if (!err)
			msleep(secs * 1000 + 200);
		for (k = 0; k < instances; k++)
			bh_cpu_stop_all(insts[k]);
		st_nmi_add(wslots, phase ? (int)total_cpus : started);
		if (selftest_tr)
			st_tr_check(wslots, phase ? (int)total_cpus : started);
	}

	WRITE_ONCE(bh_dbg_nmi_at, 0);
	WRITE_ONCE(bh_dbg_nmi_left, 0);
	for (i = 0; i < total_cpus; i++)
		if (pml4[i])
			free_page(pml4[i]);

	reports = bh_watch_reports() - reports0;
	bh_logf(NULL, "selftest: wedge %u s, watch reports %u", selftest_wedge, reports);
	if (selftest_wedge && (READ_ONCE(bh_st_wedge_cycles) || READ_ONCE(bh_st_boot_cycles))) {
		bh_log(NULL, "selftest: the wedge never ran");
		st_failed = 1;
	}
	if (selftest_wedge && !reports) { bh_log(NULL, "selftest: the watch did not report the wedge"); st_failed = 1; }
	if (!selftest_wedge && reports) { bh_log(NULL, "selftest: the watch reported a CPU that never wedged"); st_failed = 1; }
	diag = atomic_long_read(&st_diag);
	inside = atomic_long_read(&st_diag_in);
	bh_logf(NULL, "selftest: diagnostic NMIs %ld, inside the wedge loop %ld", diag, inside);
	if (selftest_wedge && !selftest_boot_idt && !selftest_restart && !diag) { bh_log(NULL, "selftest: no diagnostic NMI reached the wedged CPU"); st_failed = 1; }
	if (diag != inside) { bh_log(NULL, "selftest: a diagnostic NMI landed outside the wedge loop"); st_failed = 1; }
	if (!selftest_wedge && diag) { bh_log(NULL, "selftest: a diagnostic NMI was sent to a CPU that never wedged"); st_failed = 1; }
	held = bh_watch_boot_idt_skips() - held0;
	bh_logf(NULL, "selftest: boot IDT %s, diagnostic NMIs held back %u", selftest_boot_idt ? "on" : "off", held);
	if (selftest_boot_idt && selftest_wedge && !held) {
		bh_log(NULL, "selftest: the watch did not hold back its diagnostic NMI on the boot IDT");
		st_failed = 1;
	}
	if (!selftest_boot_idt && held) { bh_log(NULL, "selftest: a diagnostic NMI was held back off the boot IDT"); st_failed = 1; }
	lines = bh_cpu_nmi_reports();
	if (restarted) {
		bh_logf(NULL, "selftest: NMIs that found Linux: reported %u before the restart, %u after",
			lines1 - lines0, lines - lines1);
		if (selftest_wedge && lines1 == lines0) {
			bh_log(NULL, "selftest: no diagnostic NMI was reported in Linux");
			st_failed = 1;
		}
		if (lines != lines1) { bh_log(NULL, "selftest: an NMI line was printed again after the restart"); st_failed = 1; }
	}
	for (k = 0; k < instances; k++)
		for (i = 0; i < ncpus; i++)
			if ((int)(k * ncpus + i) < started && bh_cpu_claim_diag_nmi(insts[k], (int)i)) {
				bh_logf(insts[k], "selftest: cpu %u: a diagnostic NMI was left pending", i);
				st_failed = 1;
			}

	if (selftest_nmi || st_nmi.in + st_nmi.back) {
		u64 done = st_nmi.point[0] + st_nmi.point[1] + st_nmi.point[2] + st_nmi.point[3];
		int p;

		bh_logf(NULL, "selftest: NMIs held in host calls %llu (on the way in %llu, back %llu), self-NMIs %llu, round trips %llu",
			st_nmi.in + st_nmi.back, st_nmi.in, st_nmi.back, st_nmi.handovers, st_nmi.trips);
		bh_logf(NULL, "selftest: debug_hc_nmi injected %llu of %u (at 1: %llu, 2: %llu, 4: %llu, 8: %llu), not claimed %llu",
			done, selftest_nmi, st_nmi.point[0], st_nmi.point[1], st_nmi.point[2], st_nmi.point[3],
			st_nmi.unclaimed);
		if (done != selftest_nmi) { bh_log(NULL, "selftest: not every software NMI went in"); st_failed = 1; }
		for (p = 0; p < 4 && selftest_nmi >= 4; p++)
			if (!st_nmi.point[p]) { bh_logf(NULL, "selftest: no software NMI at point %d", 1 << p); st_failed = 1; }
		if (st_nmi.in + st_nmi.back < done) { bh_log(NULL, "selftest: a software NMI was not held"); st_failed = 1; }
		if (st_nmi.handovers < st_nmi.in + st_nmi.back) { bh_log(NULL, "selftest: a held NMI was not handed to Linux"); st_failed = 1; }
		if (st_nmi.unclaimed) { bh_log(NULL, "selftest: a software NMI was not claimed"); st_failed = 1; }
	}
	if (selftest_logblock) {
		bh_logf(NULL, "selftest: %ld lines logged from sleepable host calls, the longest %llu ms, %ld of 100 ms or more",
			atomic_long_read(&st_logs), (u64)atomic64_read(&st_log_max_ns) / NSEC_PER_MSEC,
			atomic_long_read(&st_logs_slow));
		if (!atomic_long_read(&st_logs)) { bh_log(NULL, "selftest: no line was logged from a sleepable host call"); st_failed = 1; }
		if (atomic_long_read(&st_logs_slow)) { bh_log(NULL, "selftest: a log line waited in a host call"); st_failed = 1; }
	}
	if (selftest_io) {
		bh_file_close(st_io_f);
		st_io_f = NULL;
		bh_logf(NULL, "selftest: %ld file I/Os from sleepable host calls, the longest %llu ms, %ld of 1 s or more, %ld failed",
			atomic_long_read(&st_ios), (u64)atomic64_read(&st_io_max_ns) / NSEC_PER_MSEC,
			atomic_long_read(&st_ios_slow), atomic_long_read(&st_io_errors));
		if (!atomic_long_read(&st_ios)) { bh_log(NULL, "selftest: no file I/O was made from a sleepable host call"); st_failed = 1; }
		if (atomic_long_read(&st_io_errors)) { bh_log(NULL, "selftest: file I/O failed"); st_failed = 1; }
		if (atomic_long_read(&st_ios_slow)) { bh_log(NULL, "selftest: file I/O waited in a host call"); st_failed = 1; }
	}
	irqs = atomic_long_read(&st_irqs);
	yields = atomic_long_read(&st_yields);
	sleeps = atomic_long_read(&st_sleeps);
	diffs = bh_world_state_diffs() - diffs0;
	bh_logf(NULL, "selftest: loops %llu, #UD handled %llu, host calls (yield) %ld, of which slept %ld, forwarded interrupts %ld",
		bh_st_loops, bh_st_uds, yields, sleeps, irqs);
	bh_logf(NULL, "selftest: Linux state changes caught by the safety net: %ld (tamper %s)", diffs,
		selftest_tamper ? "on" : "off");
	st_msrs_read(lcpus, started, true);
	trips = READ_ONCE(bh_st_trips);
	trip_min = trips ? div64_u64(READ_ONCE(bh_st_trip_min) * 1000000ULL, tsc_khz) : 0;
	trip_mean = trips ? div64_u64(div64_u64(READ_ONCE(bh_st_trip_sum), trips) * 1000000ULL, tsc_khz) : 0;
	bh_logf(NULL, "selftest: a yield's round trip, timed in the test kernel: %llu of them, the shortest %llu ns, %llu ns on average",
		trips, trip_min, trip_mean);
	if (selftest_trip_ns && (!trips || trip_min > selftest_trip_ns)) {
		bh_logf(NULL, "selftest: the shortest round trip is over %u ns", selftest_trip_ns);
		st_failed = 1;
	}
	bh_logf(NULL, "selftest: returns to user mode on the CPUs that put Linux's MSRs back: %ld",
		bh_world_user_returns() - urets0);
	if (selftest_msr) {
		bh_logf(NULL, "selftest: the test kernel found IA32_CSTAR or TSC_AUX not its own %llu time(s)",
			READ_ONCE(bh_st_msr_bad));
		if (READ_ONCE(bh_st_msr_bad))
			st_failed = 1;
	}
	if (selftest_tamper ? diffs == 0 : diffs != 0) {
		bh_logf(NULL, "selftest: the safety net %s",
			selftest_tamper ? "missed the tampering" : "found unexpected changes");
		st_failed = 1;
	}
	if (selftest_sleep && !sleeps) {
		bh_log(NULL, "selftest: no host call slept");
		st_failed = 1;
	}
	for (v = 0; v < 256; v++)
		if (atomic_long_read(&st_vec_count[v]))
			bh_logf(NULL, "selftest:   vector %#x: %ld", v, atomic_long_read(&st_vec_count[v]));

out_free:
	for (k = 0; k < instances; k++)
		if (insts[k])
			bh_inst_free_ephemeral(insts[k]);
	mutex_unlock(&st_run_lock);
	if (err || st_failed || !bh_st_loops || bh_st_uds < bh_st_loops || !yields) {
		bh_logf(NULL, "selftest: FAILED (err %d)", err);
		return err ?: -EIO;
	}
	bh_log(NULL, "selftest: PASSED");
	return 0;
}

int bh_selftest(unsigned int seconds, unsigned int ncpus, unsigned int spin)
{
	return bh_selftest_multi(1, ncpus, seconds, spin);
}
