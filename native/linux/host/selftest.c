// SPDX-License-Identifier: GPL-2.0-only
/*
 * World-switch self-test (ROADMAP M1): run the tiny foreign kernel of selftest.S on N CPUs for a while and check that
 * it ran, took its own exceptions, and that Linux's interrupts arriving in its world were forwarded and handled.
 *
 * selftest_sleep=N   every Nth host call sleeps ~1 ms in bh_idle (interrupts on, other Linux work on the CPU): the
 *                    path a hosted kernel's idle takes, and the one the plain yield test never exercised
 * selftest_tamper=1  the foreign kernel changes IA32_PAT behind the host's back; the state safety net (world.c) must
 *                    notice and restore it. Without tamper, any state difference is a failure.
 * selftest_cpu=N     the first Linux CPU (default 1), to keep off another instance's CPUs
 *                    (docs/adr/0009-two-instances.md)
 * selftest_wedge=N   one CPU, once, spins N seconds in the foreign world with interrupts off and no host call: the
 *                    run-time watch (cpu.c, wedge_secs) must report it, and must report nothing without it. Every
 *                    diagnostic NMI the watch sends must find that CPU in the wedge, and without a wedge none may be
 *                    sent: its checks need the diagnostic NMIs (wedge_nmis 1 or more)
 * selftest_boot_idt=1  that wedge instead on CPU 0 right at its entry, still on the host's boot IDT, as an early-boot
 *                    XNU would be: the watch must report it and send it no diagnostic NMI (one would end its run)
 * selftest_restart=1 the wedged CPU's diagnostic NMIs go to Linux unclaimed, as from a forwarder that does not know
 *                    them: bh_cpu_nmi must take them there and the watch report them. Then every CPU is stopped and
 *                    started again for a few seconds, and no such NMI line may be printed again
 * selftest_nmi=N     N software NMIs into the CPUs' host calls (beringia_host.ko debug_hc_nmi), at all four points of
 *                    a host call's switch: every one must be held there, handed to Linux and claimed, and the foreign
 *                    kernel must go on as before (world_asm.S, "NMIs")
 * selftest_tr=1      each CPU first loads a second GDT whose TSS descriptor is available, makes a host call, and only
 *                    then loads that TSS (selftest_asm.S, bh_st_tr_test): the host call must leave the descriptor
 *                    available and the TR on the TSS it held
 * selftest_logblock=N  every Nth yield logs a line as the loader's CPU_START does around bh_cpu_start: with
 *                    preemption and interrupts on, where bh_log once wrote the trace file itself. No such line may
 *                    take 100 ms: with selftest_wedge another CPU is in the foreign world with interrupts off
 *                    meanwhile, as a CPU that waits for the caller in XNU's rendezvous is, and a log line that
 *                    waits for anything of that CPU's Linux CPU is the deadlock of run 20261207-162831
 *                    (docs/research/2026-12-08-cpu-wedge-cross-world-deadlock.md). Give the module a trace file
 *                    (trace=) on the file system the runs use
 * selftest_io=N      every Nth yield writes 64 KiB to selftest_io_file as the loader's block I/O does (its
 *                    block_io_enter: preemption and interrupts on, one lock, bh_file_rw), every 8th time followed by
 *                    bh_file_sync, as XNU's flush is. None may take 1 s: with selftest_wedge another CPU is in the
 *                    foreign world with interrupts off meanwhile, and file I/O that needs that Linux CPU (its
 *                    interrupt, a work item bound to it) would wait the whole wedge. selftest_io_file is an existing
 *                    file of 16 MiB or more on the file system the runs' disks are on
 * selftest_msr=1     each CPU's test kernel writes a value of its own to IA32_CSTAR (as XNU's cpu_syscall_init writes
 *                    the syscall MSRs, osfmk/i386/mp_desc.c:536-556) and reads it and its TSC_AUX back after every
 *                    host call: both must still be its own, whatever Linux did on that CPU meanwhile
 * selftest_trip_ns=N the shortest round trip of a yield, timed by the test kernel, may not exceed N ns (0: only
 *                    reported). On a hypervisor a round trip that executes an instruction the hypervisor intercepts
 *                    costs a microsecond or more per instruction (tools/perf/hvcost.sh has the prices)
 *
 * Always: the syscall MSRs, TSC_AUX and IA32_PAT of every Linux CPU the test ran on are the same after it as before.
 * scripts/run/selftest.sh's BERINGIA_SELFTEST_USER=1 adds a user process on each of those CPUs that makes system
 * calls and reads its CPU number (the vDSO's, from TSC_AUX) all through the run: the summary's count of returns to
 * user mode that put Linux's MSRs back must then be above 0.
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
#include <asm/tlbflush.h>
#include <asm/msr.h>
#include <asm/tsc.h>
#include <asm/desc_defs.h>
#include <linux/moduleparam.h>
#include "internal.h"
#include "arch/x86_64/world.h"

#define ST_MAX 8

void bh_st_main(void);
void bh_st_tr_probe(void);
void bh_st_ud(void);
void bh_st_vectors(void);
void bh_st_nmi(void);
void bh_st_boot(void);
extern u64 bh_st_loops, bh_st_uds;
extern u64 bh_st_msr_bad;		/* selftest_msr: times the test kernel found IA32_CSTAR or TSC_AUX not its own */
extern u64 bh_st_trips, bh_st_trip_sum, bh_st_trip_min;	/* a yield's round trips, timed in the test kernel (TSC) */
extern u64 bh_st_wedge_cycles;		/* the wedge's length in TSC cycles; the CPU that runs it takes it (0) */
extern u64 bh_st_boot_cycles;		/* the same for selftest_boot_idt's wedge (bh_st_boot) */
extern const char bh_st_wedge_loop[], bh_st_wedge_end[];	/* the wedge's spin: where a diagnostic NMI must land */
struct desc_ptr bh_st_idtr;		/* st_idt, which bh_st_boot loads after its wedge on the boot IDT */

struct bh_gate16 {
	u16 off0, sel;
	u8 ist, type;
	u16 off1;
	u32 off2, zero;
} __packed;

static struct bh_gate16 st_idt[256] __aligned(4096);

/* selftest_tr: one per CPU, indexed by the world's index (selftest_asm.S, bh_st_tr_test) */
struct bh_st_tr {
	struct desc_ptr gdtr;		/* 0: the second GDT */
	u8 pad[6];
	u64 probe;			/* 16: the RSP bh_st_tr_probe got */
	u64 before, after;		/* 24, 32: the probe after the host call, and after the test's own ltr */
	u64 done;			/* 40 */
	u64 gdt[16];			/* 48: 0x08 64-bit code, 0x10 data, 0x40 the TSS below, available */
	u8 tss[128];			/* 176 */
} __aligned(64);
static_assert(offsetof(struct bh_st_tr, probe) == 16 && offsetof(struct bh_st_tr, done) == 40);
static_assert(sizeof(struct bh_st_tr) == 320);
struct bh_st_tr bh_st_tr[ST_MAX];
static u8 st_stack[ST_MAX][16384] __aligned(4096);
static u8 st_ist[ST_MAX][8192] __aligned(4096);
static atomic_long_t st_irqs, st_yields, st_sleeps, st_vec_count[256];
static atomic_long_t st_diag, st_diag_in;	/* diagnostic NMIs taken; of them, in the wedge loop */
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
MODULE_PARM_DESC(selftest_wedge, "seconds one self-test CPU spins once with interrupts off and no host call (0: none); must exceed beringia_host wedge_secs + 1");
static unsigned int selftest_boot_idt;
module_param(selftest_boot_idt, uint, 0444);
MODULE_PARM_DESC(selftest_boot_idt, "self-test: CPU 0 spins the selftest_wedge seconds at its entry, still on the host's boot IDT: no diagnostic NMI may reach it");
static unsigned int selftest_restart;
module_param(selftest_restart, uint, 0444);
MODULE_PARM_DESC(selftest_restart, "self-test: diagnostic NMIs go to Linux unclaimed; then every CPU starts again and no NMI line may repeat");
static unsigned int selftest_nmi;
module_param(selftest_nmi, uint, 0444);
MODULE_PARM_DESC(selftest_nmi, "self-test: software NMIs injected into the host calls at every point of their switch (debug_hc_nmi); each must be held and claimed");
static unsigned int selftest_tr;
module_param(selftest_tr, uint, 0444);
MODULE_PARM_DESC(selftest_tr, "self-test: a host call between a GDT load and its TR load must leave the TSS descriptor available and the TR as it was");
#define ST_RESTART_SECS 3
static unsigned int selftest_logblock;
module_param(selftest_logblock, uint, 0444);
MODULE_PARM_DESC(selftest_logblock, "self-test: every Nth yield logs a line from a sleepable host call, as CPU_START does; none may take 100 ms (0: never)");
static unsigned int selftest_io;
module_param(selftest_io, uint, 0444);
MODULE_PARM_DESC(selftest_io, "self-test: every Nth yield writes to selftest_io_file from a sleepable host call, as the loader's block I/O does, every 8th with a sync; none may take 1 s (0: never)");
static char *selftest_io_file;
module_param(selftest_io_file, charp, 0444);
MODULE_PARM_DESC(selftest_io_file, "self-test: the file selftest_io writes: an existing one of 16 MiB or more, on the file system the runs' disks are on");

#define ST_TR_VECTOR	0x80	/* selftest_asm.S: an IST1 gate no device vector of Linux's uses (IA32_SYSCALL_VECTOR) */
#define ST_NMI_POINTS	15	/* debug_hc_nmi_at: all four */
static ktime_t st_end;
static int st_failed;
static unsigned int selftest_msr;
module_param(selftest_msr, uint, 0444);
MODULE_PARM_DESC(selftest_msr, "self-test: the test kernel writes IA32_CSTAR and checks it and TSC_AUX after every host call");
static unsigned int selftest_trip_ns;
module_param(selftest_trip_ns, uint, 0444);
MODULE_PARM_DESC(selftest_trip_ns, "self-test: the shortest round trip of a yield may not exceed this many ns (0: only reported)");

/* The MSRs a hosted CPU's Linux CPU must have as before once the run is over. */
static const struct {
	const char *name;
	u32 msr;
} st_msrs[] = {
	{ "LSTAR", MSR_LSTAR }, { "STAR", MSR_STAR }, { "CSTAR", MSR_CSTAR }, { "SYSCALL_MASK", MSR_SYSCALL_MASK },
	{ "SYSENTER_CS", MSR_IA32_SYSENTER_CS }, { "SYSENTER_ESP", MSR_IA32_SYSENTER_ESP },
	{ "SYSENTER_EIP", MSR_IA32_SYSENTER_EIP }, { "TSC_AUX", MSR_TSC_AUX }, { "IA32_PAT", MSR_IA32_CR_PAT },
};
static u64 st_msr_before[ST_MAX][ARRAY_SIZE(st_msrs)];

/* after: compare with what st_msrs_read(n, false) kept, and report */
static void st_msrs_read(int n, bool after)
{
	int i, k;
	u64 v;

	for (i = 0; i < n; i++) {
		for (k = 0; k < ARRAY_SIZE(st_msrs); k++) {
			if (rdmsrq_safe_on_cpu(selftest_cpu + i, st_msrs[k].msr, &v))
				v = ~0ULL;
			if (!after) {
				st_msr_before[i][k] = v;
			} else if (v != st_msr_before[i][k]) {
				bh_logf("selftest: Linux CPU %u: %s is %#llx after the run, was %#llx", selftest_cpu + i,
					st_msrs[k].name, v, st_msr_before[i][k]);
				st_failed = 1;
			}
		}
	}
}

/* What the host calls of the CPUs that ran held and were injected, added up (world.h): read after each stop. */
static struct {
	u64 in, back, handovers, trips, point[4], unclaimed;
} st_nmi;

/* selftest_tr: CPU i's second GDT and its TSS, whose IST1 is the lower half of st_ist[i] (the boot TSS has the top) */
static void st_tr_setup(int i)
{
	struct bh_st_tr *t = &bh_st_tr[i];
	u64 tss = (u64)t->tss;

	memset(t, 0, sizeof(*t));
	t->gdt[1] = 0x00af9b000000ffffULL;		/* 0x08: 64-bit code */
	t->gdt[2] = 0x00cf93000000ffffULL;		/* 0x10: data */
	t->gdt[8] = 103 | ((tss & 0xffffff) << 16) | (0x89ULL << 40) | (((tss >> 24) & 0xff) << 56);	/* 0x40 */
	t->gdt[9] = tss >> 32;
	*(u64 *)(t->tss + 36) = (u64)(st_ist[i] + sizeof(st_ist[i]) / 2);	/* IST1 */
	*(u16 *)(t->tss + 102) = 104;
	t->gdtr.size = sizeof(t->gdt) - 1;
	t->gdtr.address = (unsigned long)t->gdt;
}

/* The probe's RSP is 40 bytes below the IST1 top of the TSS in TR (the frame of an interrupt gate). */
static void st_tr_check(int n)
{
	int i;

	for (i = 0; i < n; i++) {
		struct bh_st_tr *t = &bh_st_tr[i];
		u64 boot = (u64)(st_ist[i] + sizeof(st_ist[i])) - 40, own = (u64)(st_ist[i] + sizeof(st_ist[i]) / 2) - 40;

		bh_logf("selftest: cpu %d: TR test %s: after the host call the probe was on the %s TSS's IST1, after the ltr on the %s's",
			i, t->done ? "done" : "NOT done", t->before == boot ? "boot" : t->before == own ? "second" : "UNKNOWN",
			t->after == boot ? "boot" : t->after == own ? "second" : "UNKNOWN");
		if (!t->done || t->before != boot || t->after != own)
			st_failed = 1;
	}
}

static void st_nmi_add(int n)
{
	int i, k;

	for (i = 0; i < n; i++) {
		struct bh_world *w = &bh_worlds[i];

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

/* selftest_logblock: the log lines made from a sleepable host call, the longest, and those of ST_LOG_LIMIT_NS or more.
 * Logging a line costs microseconds; a file write on the caller's path cost 0.5 s and more (the trace file is on 9p). */
#define ST_LOG_LIMIT_NS	(100 * NSEC_PER_MSEC)
static atomic_long_t st_logs, st_logs_slow;
static atomic64_t st_log_max_ns;

static void st_log_sleepable(int cpu)
{
	long k = atomic_long_inc_return(&st_logs);
	u64 t0 = ktime_get_ns(), d, max;

	/* as the loader does around bh_cpu_start (native/linux/loader/hostcalls.c, BERINGIA_CALL_CPU_START): ordinary kernel-thread
	 * context for the call, the world switch's invariant (interrupts and preemption off) back before it returns */
	preempt_enable();
	local_irq_enable();
	bh_logf("selftest cpu %d: line %ld from a sleepable host call", cpu, k);
	local_irq_disable();
	preempt_disable();
	d = ktime_get_ns() - t0;
	max = atomic64_read(&st_log_max_ns);
	while (d > max && !atomic64_try_cmpxchg(&st_log_max_ns, &max, d))
		;
	if (d >= ST_LOG_LIMIT_NS) {
		atomic_long_inc(&st_logs_slow);
		bh_logf("selftest cpu %d: line %ld took %llu ms to log", cpu, k, d / NSEC_PER_MSEC);
	}
}

/* selftest_io: the file I/O made from a sleepable host call, the longest, and those of ST_IO_LIMIT_NS or more. A write
 * to the page cache costs microseconds and a sync a few milliseconds; one that waits for a wedged CPU waits seconds. */
#define ST_IO_LIMIT_NS	NSEC_PER_SEC
#define ST_IO_BYTES	65536
#define ST_IO_SLOTS	256	/* the file's first 16 MiB, over and over */
static void *st_io_f;
static DEFINE_MUTEX(st_io_lock);
static u8 st_io_buf[ST_IO_BYTES];
static atomic_long_t st_ios, st_ios_slow, st_io_errors;
static atomic64_t st_io_max_ns;

static void st_io_sleepable(int cpu)
{
	long k = atomic_long_inc_return(&st_ios), n;
	u64 t0 = ktime_get_ns(), d, max;

	/* as the loader's block_io_enter and block_io_leave around bh_file_rw and bh_file_sync (native/linux/loader/hostcalls.c) */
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
		bh_logf("selftest cpu %d: file I/O %ld failed (%ld)", cpu, k, n);
	}
	if (d >= ST_IO_LIMIT_NS) {
		atomic_long_inc(&st_ios_slow);
		bh_logf("selftest cpu %d: file I/O %ld took %llu ms", cpu, k, d / NSEC_PER_MSEC);
	}
}

static long st_hostcall(int cpu, unsigned long nr, unsigned long a1, unsigned long a2)
{
	switch (nr) {
	case 16:	/* forwarded interrupt; a2: the rip it interrupted */
		/* the stop's recall NMI first (host.h): it ends the run */
		if (a1 == 2 && bh_cpu_claim_recall_nmi(cpu))
			return BH_ABORT;
		/* the run-time watch's diagnostic NMI (cpu.c, wedge_nmis): the host's, not Linux's; it must find the wedge.
		 * selftest_restart hands it to Linux instead, where bh_cpu_nmi must take it. */
		if (a1 == 2 && !selftest_restart && bh_cpu_claim_diag_nmi(cpu)) {
			atomic_long_inc(&st_diag);
			if (a2 >= (unsigned long)bh_st_wedge_loop && a2 < (unsigned long)bh_st_wedge_end)
				atomic_long_inc(&st_diag_in);
			else
				bh_logf("selftest cpu %d: diagnostic NMI outside the wedge loop at %#lx", cpu, a2);
			return 0;
		}
		atomic_long_inc(&st_irqs);
		atomic_long_inc(&st_vec_count[a1 & 0xff]);
		bh_reinject_irq(a1);
		return 0;
	case 21: {	/* yield; every selftest_sleep-th time a real sleep, as a hosted kernel's idle does */
		long n = atomic_long_inc_return(&st_yields);

		if (bh_stop_requested(cpu) || ktime_after(ktime_get(), st_end))
			return BH_ABORT;
		if (selftest_logblock && n % selftest_logblock == 0)
			st_log_sleepable(cpu);
		if (st_io_f && n % selftest_io == 0)
			st_io_sleepable(cpu);
		if (selftest_sleep && n % selftest_sleep == 0) {
			atomic_long_inc(&st_sleeps);
			bh_idle(cpu, rdtsc() + tsc_khz, NULL);
		} else {
			bh_yield();
		}
		return 0;
	}
	case 0xfff0:	/* an exception the test kernel did not expect */
		bh_logf("selftest cpu %d: unexpected vector %lu at %#lx", cpu, a1, a2);
		st_failed = 1;
		return BH_ABORT;
	default:
		bh_logf("selftest cpu %d: unknown host call %lu", cpu, nr);
		st_failed = 1;
		return BH_ABORT;
	}
}

int bh_selftest(unsigned int seconds, unsigned int ncpus, unsigned int spin)
{
	unsigned long pml4[ST_MAX] = { 0 };
	int i, v, phase, started = 0, err = 0;
	bool restarted = false;		/* selftest_restart's second phase began: its checks have something to check */
	long irqs, yields, sleeps, diffs0, diffs, diag, inside, urets0;
	unsigned int reports0, reports, held0, held, lines0, lines1 = 0, lines;
	u64 trips, trip_min, trip_mean;

	if (ncpus < 1 || ncpus > ST_MAX || ncpus >= num_online_cpus())
		return -EINVAL;
	if (selftest_wedge && !bh_watch_nmis()) {
		bh_logf("selftest: selftest_wedge checks the diagnostic NMIs: wedge_nmis must be 1 or more");
		return -EINVAL;
	}
	for (v = 0; v < 32; v++)
		st_gate(v, (u8 *)bh_boot_vectors + 16 * v, 0);
	st_gate(6, bh_st_ud, 0);
	st_gate(2, bh_st_nmi, 0);
	for (v = 32; v < 256; v++)
		st_gate(v, (u8 *)bh_st_vectors + 16 * (v - 32), 1);
	st_gate(ST_TR_VECTOR, bh_st_tr_probe, 1);
	bh_st_loops = 0;
	bh_st_uds = 0;
	atomic_long_set(&st_irqs, 0);
	atomic_long_set(&st_yields, 0);
	atomic_long_set(&st_sleeps, 0);
	atomic_long_set(&st_diag, 0);
	atomic_long_set(&st_diag_in, 0);
	diffs0 = bh_world_state_diffs();
	urets0 = bh_world_user_returns();
	bh_st_msr_bad = 0;
	bh_st_trips = 0;
	bh_st_trip_sum = 0;
	bh_st_trip_min = ~0ULL;
	for (v = 0; v < 256; v++)
		atomic_long_set(&st_vec_count[v], 0);
	st_failed = 0;
	st_msrs_read(ncpus, false);
	bh_logf("selftest: %u CPU(s), %u s, %u spins per host call", ncpus, seconds, spin);
	if (selftest_io) {
		bh_u64 size = 0;

		st_io_f = selftest_io_file ? bh_file_open(selftest_io_file, 1, &size) : NULL;
		if (st_io_f && size < (bh_u64)ST_IO_SLOTS * ST_IO_BYTES) {
			bh_file_close(st_io_f);
			st_io_f = NULL;
		}
		if (!st_io_f) {
			bh_logf("selftest: selftest_io needs selftest_io_file, an existing file of %u MiB or more",
				ST_IO_SLOTS * ST_IO_BYTES >> 20);
			bh_logf("selftest: FAILED (err %d)", -ENOENT);
			return -ENOENT;
		}
		memset(st_io_buf, 0x5a, sizeof(st_io_buf));
	}
	/* the first CPU back from a yield takes it (bh_st_main), or CPU 0 at its entry (bh_st_boot); tsc_khz cycles = 1 ms */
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

	/* selftest_restart: a second phase, every CPU started again (the wedge was taken in the first) */
	for (phase = 0; phase < (selftest_restart ? 2 : 1) && !err; phase++) {
		unsigned int secs = phase ? ST_RESTART_SECS : seconds;

		if (phase) {
			restarted = true;
			lines1 = bh_cpu_nmi_reports();
			bh_logf("selftest: every CPU starts again for %u s", secs);
		}
		st_end = ktime_add_ms(ktime_get(), secs * 1000ULL);
		for (i = 0; i < ncpus; i++) {
			struct bh_world_start st;
			bool boot = selftest_boot_idt && i == 0;	/* enters on the host's boot IDT (NULL), as XNU does */

			/* a CR3 of its own: a copy of Linux's top-level table (so the module stays mapped) */
			if (!pml4[i])
				pml4[i] = get_zeroed_page(GFP_KERNEL);
			if (!pml4[i]) {
				err = -ENOMEM;
				break;
			}
			memcpy((void *)pml4[i], __va(__read_cr3() & CR3_ADDR_MASK), PAGE_SIZE);
			if (selftest_tr)
				st_tr_setup(i);
			bh_world_set_entry_idt(&bh_worlds[i], boot ? NULL : st_idt, sizeof(st_idt) - 1,
					       (u64)(st_ist[i] + sizeof(st_ist[i])));
			st.cr3 = __pa(pml4[i]);
			st.rip = (u64)(boot ? bh_st_boot : bh_st_main);
			st.rsp = (u64)(st_stack[i] + sizeof(st_stack[i]));
			st.rdi = spin ?: 1;
			st.rsi = (selftest_tamper ? 1 : 0) | (selftest_tr ? 2 : 0) | (selftest_msr ? 4 : 0);
			/* Linux CPUs selftest_cpu.. (1..n by default): CPU 0 keeps running the rest of the system */
			err = bh_cpu_start(i, selftest_cpu + i, &st, st_hostcall);
			if (err)
				break;
			if (!phase)
				started++;
		}
		if (!err)
			msleep(secs * 1000 + 200);
		bh_cpu_stop_all();
		st_nmi_add(phase ? ncpus : started);
		if (selftest_tr)
			st_tr_check(phase ? ncpus : started);
	}
	WRITE_ONCE(bh_dbg_nmi_at, 0);
	WRITE_ONCE(bh_dbg_nmi_left, 0);
	for (i = 0; i < ncpus; i++)
		if (pml4[i])
			free_page(pml4[i]);

	reports = bh_watch_reports() - reports0;
	bh_logf("selftest: wedge %u s, watch reports %u", selftest_wedge, reports);
	if (selftest_wedge && (READ_ONCE(bh_st_wedge_cycles) || READ_ONCE(bh_st_boot_cycles))) {
		bh_logf("selftest: the wedge never ran");
		st_failed = 1;
	}
	if (selftest_wedge && !reports) { bh_logf("selftest: the watch did not report the wedge"); st_failed = 1; }
	if (!selftest_wedge && reports) { bh_logf("selftest: the watch reported a CPU that never wedged"); st_failed = 1; }
	diag = atomic_long_read(&st_diag);
	inside = atomic_long_read(&st_diag_in);
	bh_logf("selftest: diagnostic NMIs %ld, inside the wedge loop %ld", diag, inside);
	if (selftest_wedge && !selftest_boot_idt && !selftest_restart && !diag) { bh_logf("selftest: no diagnostic NMI reached the wedged CPU"); st_failed = 1; }
	if (diag != inside) { bh_logf("selftest: a diagnostic NMI landed outside the wedge loop"); st_failed = 1; }
	if (!selftest_wedge && diag) { bh_logf("selftest: a diagnostic NMI was sent to a CPU that never wedged"); st_failed = 1; }
	held = bh_watch_boot_idt_skips() - held0;
	bh_logf("selftest: boot IDT %s, diagnostic NMIs held back %u", selftest_boot_idt ? "on" : "off", held);
	if (selftest_boot_idt && selftest_wedge && !held) {
		bh_logf("selftest: the watch did not hold back its diagnostic NMI on the boot IDT");
		st_failed = 1;
	}
	if (!selftest_boot_idt && held) { bh_logf("selftest: a diagnostic NMI was held back off the boot IDT"); st_failed = 1; }
	lines = bh_cpu_nmi_reports();
	if (restarted) {	/* not when the first phase failed (err): it never restarted, and lines1 means nothing */
		bh_logf("selftest: NMIs that found Linux: reported %u before the restart, %u after", lines1 - lines0,
			lines - lines1);
		if (selftest_wedge && lines1 == lines0) {
			bh_logf("selftest: no diagnostic NMI was reported in Linux");
			st_failed = 1;
		}
		if (lines != lines1) { bh_logf("selftest: an NMI line was printed again after the restart"); st_failed = 1; }
	}
	for (i = 0; i < started; i++)
		if (bh_cpu_claim_diag_nmi(i)) { bh_logf("selftest: cpu %d: a diagnostic NMI was left pending", i); st_failed = 1; }

	if (selftest_nmi || st_nmi.in + st_nmi.back) {
		u64 done = st_nmi.point[0] + st_nmi.point[1] + st_nmi.point[2] + st_nmi.point[3];
		int k;

		bh_logf("selftest: NMIs held in host calls %llu (on the way in %llu, back %llu), self-NMIs %llu, round trips %llu",
			st_nmi.in + st_nmi.back, st_nmi.in, st_nmi.back, st_nmi.handovers, st_nmi.trips);
		bh_logf("selftest: debug_hc_nmi injected %llu of %u (at 1: %llu, 2: %llu, 4: %llu, 8: %llu), not claimed %llu",
			done, selftest_nmi, st_nmi.point[0], st_nmi.point[1], st_nmi.point[2], st_nmi.point[3],
			st_nmi.unclaimed);
		if (done != selftest_nmi) { bh_logf("selftest: not every software NMI went in"); st_failed = 1; }
		for (k = 0; k < 4 && selftest_nmi >= 4; k++)
			if (!st_nmi.point[k]) { bh_logf("selftest: no software NMI at point %d", 1 << k); st_failed = 1; }
		if (st_nmi.in + st_nmi.back < done) { bh_logf("selftest: a software NMI was not held"); st_failed = 1; }
		if (st_nmi.handovers < st_nmi.in + st_nmi.back) { bh_logf("selftest: a held NMI was not handed to Linux"); st_failed = 1; }
		if (st_nmi.unclaimed) { bh_logf("selftest: a software NMI was not claimed"); st_failed = 1; }
	}
	if (selftest_logblock) {
		bh_logf("selftest: %ld lines logged from sleepable host calls, the longest %llu ms, %ld of 100 ms or more",
			atomic_long_read(&st_logs), (u64)atomic64_read(&st_log_max_ns) / NSEC_PER_MSEC,
			atomic_long_read(&st_logs_slow));
		if (!atomic_long_read(&st_logs)) { bh_logf("selftest: no line was logged from a sleepable host call"); st_failed = 1; }
		if (atomic_long_read(&st_logs_slow)) {
			bh_logf("selftest: a log line waited in a host call");
			st_failed = 1;
		}
	}
	if (selftest_io) {
		bh_file_close(st_io_f);
		st_io_f = NULL;
		bh_logf("selftest: %ld file I/Os from sleepable host calls, the longest %llu ms, %ld of 1 s or more, %ld failed",
			atomic_long_read(&st_ios), (u64)atomic64_read(&st_io_max_ns) / NSEC_PER_MSEC,
			atomic_long_read(&st_ios_slow), atomic_long_read(&st_io_errors));
		if (!atomic_long_read(&st_ios)) { bh_logf("selftest: no file I/O was made from a sleepable host call"); st_failed = 1; }
		if (atomic_long_read(&st_io_errors)) { bh_logf("selftest: file I/O failed"); st_failed = 1; }
		if (atomic_long_read(&st_ios_slow)) {
			bh_logf("selftest: file I/O waited in a host call");
			st_failed = 1;
		}
	}
	irqs = atomic_long_read(&st_irqs);
	yields = atomic_long_read(&st_yields);
	sleeps = atomic_long_read(&st_sleeps);
	diffs = bh_world_state_diffs() - diffs0;
	bh_logf("selftest: loops %llu, #UD handled %llu, host calls (yield) %ld, of which slept %ld, forwarded interrupts %ld",
		bh_st_loops, bh_st_uds, yields, sleeps, irqs);
	bh_logf("selftest: Linux state changes caught by the safety net: %ld (tamper %s)", diffs,
		selftest_tamper ? "on" : "off");
	st_msrs_read(started, true);
	trips = READ_ONCE(bh_st_trips);
	trip_min = trips ? div64_u64(READ_ONCE(bh_st_trip_min) * 1000000ULL, tsc_khz) : 0;
	trip_mean = trips ? div64_u64(div64_u64(READ_ONCE(bh_st_trip_sum), trips) * 1000000ULL, tsc_khz) : 0;
	bh_logf("selftest: a yield's round trip, timed in the test kernel: %llu of them, the shortest %llu ns, %llu ns on average (sleeps and interrupts included)",
		trips, trip_min, trip_mean);
	if (selftest_trip_ns && (!trips || trip_min > selftest_trip_ns)) {
		bh_logf("selftest: the shortest round trip is over %u ns", selftest_trip_ns);
		st_failed = 1;
	}
	bh_logf("selftest: returns to user mode on the CPUs that put Linux's MSRs back: %ld", bh_world_user_returns() - urets0);
	if (selftest_msr) {
		bh_logf("selftest: the test kernel found IA32_CSTAR or TSC_AUX not its own %llu time(s)", READ_ONCE(bh_st_msr_bad));
		if (READ_ONCE(bh_st_msr_bad))
			st_failed = 1;
	}
	if (selftest_tamper ? diffs == 0 : diffs != 0) {
		bh_logf("selftest: the safety net %s", selftest_tamper ? "missed the tampering" : "found unexpected changes");
		st_failed = 1;
	}
	if (selftest_sleep && !sleeps) {
		bh_logf("selftest: no host call slept");
		st_failed = 1;
	}
	for (v = 0; v < 256; v++)
		if (atomic_long_read(&st_vec_count[v]))
			bh_logf("selftest:   vector %#x: %ld", v, atomic_long_read(&st_vec_count[v]));
	if (err || st_failed || !bh_st_loops || bh_st_uds < bh_st_loops || !yields) {
		bh_logf("selftest: FAILED (err %d)", err);
		return err ?: -EIO;
	}
	bh_logf("selftest: PASSED");
	return 0;
}
