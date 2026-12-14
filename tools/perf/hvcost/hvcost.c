// SPDX-License-Identifier: GPL-2.0-only
/*
 * hvcost: what the privileged instructions of a world switch cost on this machine, one at a time.
 *
 * A world switch (native/linux/host/arch/x86_64/world_asm.S, world.c) deals in control registers, descriptor tables, MSRs, XCR0
 * and the FPU state. On bare metal each such instruction costs tens of cycles. Under a hypervisor some of them leave
 * the guest (a VM exit) and cost a thousand times that, and which ones do is the hypervisor's choice, not documented
 * and not the same on every host. The switch is written to execute none of those on a round trip (world_asm.S, "What
 * a round trip may execute"), and this module is how that list was made and how to check it on another machine: it
 * times each instruction on the CPU it is loaded on, interrupts off, every one with the value that is already there
 * (nothing is changed, except CR0.WP, CR0.TS and CR4.UMIP, which are turned off and on again), and prints a price
 * list to the kernel log: the best of ROUNDS batches of BATCH, in nanoseconds each. cpuid always leaves the guest, so
 * its price is the price of a VM exit here; an instruction near it traps, one near the empty loop does not.
 *
 * tools/perf/hvcost.sh builds it, loads it, prints the list and removes it.
 */
#include <linux/kernel.h>
#include <linux/module.h>
#include <linux/irqflags.h>
#include <linux/math64.h>
#include <linux/sched.h>
#include <linux/smp.h>
#include <asm/msr.h>
#include <asm/desc.h>
#include <asm/tsc.h>
#include <asm/fpu/api.h>
#include <asm/processor.h>
#include <asm/processor-flags.h>
#include <asm/cpufeature.h>

#define ROUNDS	7
#define BATCH	300

static u8 xbuf[8192] __aligned(64);

static __always_inline u64 rd(u32 msr)
{
	u32 lo, hi;

	asm volatile("rdmsr" : "=a"(lo), "=d"(hi) : "c"(msr));
	return ((u64)hi << 32) | lo;
}

static __always_inline void wr(u32 msr, u64 v)
{
	asm volatile("wrmsr" : : "c"(msr), "a"((u32)v), "d"((u32)(v >> 32)) : "memory");
}

#define RDCR(n) ({ unsigned long v_; asm volatile("mov %%cr" #n ", %0" : "=r"(v_)); v_; })
#define WRCR(n, v) asm volatile("mov %0, %%cr" #n : : "r"((unsigned long)(v)) : "memory")

static void report(const char *what, u64 cycles)
{
	u64 tenths = div64_u64(cycles * 10000000ULL, (u64)tsc_khz * BATCH);

	pr_info("hvcost: %-46s %7llu.%llu ns\n", what, tenths / 10, tenths % 10);
}

/* SETUP runs once per batch with interrupts off (so a value read there is this CPU's), then OP BATCH times. */
#define COST(what, SETUP, OP) do {							\
	u64 best_ = ~0ULL;								\
	int r_, i_;									\
											\
	for (r_ = 0; r_ < ROUNDS; r_++) {						\
		unsigned long fl_;							\
		u64 t0_, t1_;								\
											\
		local_irq_save(fl_);							\
		SETUP;									\
		t0_ = rdtsc_ordered();							\
		for (i_ = 0; i_ < BATCH; i_++) {					\
			OP;								\
		}									\
		t1_ = rdtsc_ordered();							\
		local_irq_restore(fl_);							\
		best_ = min(best_, t1_ - t0_);						\
		if (preemptible())							\
			cond_resched();							\
	}										\
	report(what, best_);								\
} while (0)

static void msr_cost(const char *name, u32 msr, bool write)
{
	char what[64];
	u64 v;

	if (rdmsrq_safe(msr, &v)) {
		pr_info("hvcost: %-46s  not readable\n", name);
		return;
	}
	snprintf(what, sizeof(what), "rdmsr %s", name);
	COST(what, v = 0, v += rd(msr));
	if (!write)
		return;
	snprintf(what, sizeof(what), "wrmsr %s", name);
	COST(what, v = rd(msr), wr(msr, v));
}

static int __init hvcost_init(void)
{
	unsigned int eax, ebx, ecx, edx;
	volatile unsigned long sink = 0;
	struct desc_ptr gdt, idt, rw;
	unsigned long cr0, cr4, cr3;
	u32 lo, hi;
	u16 tr;

	cpuid_count(0xd, 0, &eax, &ebx, &ecx, &edx);
	if (ecx > sizeof(xbuf))
		return -ENODEV;
	pr_info("hvcost: on CPU %d, TSC %u kHz, best of %d batches of %d, interrupts off\n", raw_smp_processor_id(),
		tsc_khz, ROUNDS, BATCH);

	COST("(empty loop)", , barrier());
	COST("cpuid (always a VM exit)", , cpuid(0, &eax, &ebx, &ecx, &edx));
	COST("rdtsc", , sink += rdtsc());
	if (boot_cpu_has(X86_FEATURE_RDPID))
		COST("rdpid", , ({ unsigned long a_; asm volatile("rdpid %0" : "=r"(a_)); sink += a_; }));

	/* the eleven MSRs each switch writes and each save reads */
	msr_cost("FS_BASE", MSR_FS_BASE, true);
	msr_cost("GS_BASE", MSR_GS_BASE, true);
	msr_cost("KERNEL_GS_BASE", MSR_KERNEL_GS_BASE, true);
	msr_cost("LSTAR", MSR_LSTAR, true);
	msr_cost("STAR", MSR_STAR, true);
	msr_cost("CSTAR", MSR_CSTAR, true);
	msr_cost("SYSCALL_MASK", MSR_SYSCALL_MASK, true);
	msr_cost("SYSENTER_CS", MSR_IA32_SYSENTER_CS, true);
	msr_cost("SYSENTER_ESP", MSR_IA32_SYSENTER_ESP, true);
	msr_cost("SYSENTER_EIP", MSR_IA32_SYSENTER_EIP, true);
	msr_cost("TSC_AUX", MSR_TSC_AUX, true);
	/* the state safety net's (read only) */
	msr_cost("IA32_PAT", MSR_IA32_CR_PAT, false);
	msr_cost("EFER", MSR_EFER, false);
	msr_cost("IA32_APIC_BASE", MSR_IA32_APICBASE, false);
	msr_cost("IA32_DEBUGCTL", MSR_IA32_DEBUGCTLMSR, false);
	msr_cost("IA32_MTRR_DEF_TYPE", MSR_MTRRdefType, false);
	msr_cost("IA32_MISC_ENABLE", MSR_IA32_MISC_ENABLE, false);
	msr_cost("IA32_PERF_GLOBAL_CTRL", MSR_CORE_PERF_GLOBAL_CTRL, false);
	msr_cost("IA32_FIXED_CTR_CTRL", MSR_CORE_PERF_FIXED_CTR_CTRL, false);

	COST("mov %cr0, reg", , sink += RDCR(0));
	COST("mov reg, %cr0 (same value)", cr0 = RDCR(0), WRCR(0, cr0));
	COST("mov reg, %cr0: WP off, then on (2 writes)", cr0 = RDCR(0),
	     ({ WRCR(0, cr0 & ~X86_CR0_WP); WRCR(0, cr0); }));
	COST("clts", , asm volatile("clts"));
	COST("mov reg, %cr0: TS on, then clts (2 writes)", cr0 = RDCR(0),
	     ({ WRCR(0, cr0 | X86_CR0_TS); asm volatile("clts"); }));
	COST("mov %cr3, reg", , sink += RDCR(3));
	COST("mov reg, %cr3 (same value, flushes)", cr3 = RDCR(3), WRCR(3, cr3));
	COST("mov %cr4, reg", , sink += RDCR(4));
	COST("mov reg, %cr4 (same value)", cr4 = RDCR(4), WRCR(4, cr4));
	if (RDCR(4) & X86_CR4_UMIP)
		COST("mov reg, %cr4: UMIP off, then on (2 writes)", cr4 = RDCR(4),
		     ({ WRCR(4, cr4 & ~X86_CR4_UMIP); WRCR(4, cr4); }));
	else
		pr_info("hvcost: CR4.UMIP is clear here\n");
	COST("mov %cr8, reg", , sink += RDCR(8));
	COST("mov %dr7, reg", , ({ unsigned long d_; asm volatile("mov %%dr7, %0" : "=r"(d_)); sink += d_; }));

	COST("xgetbv", , ({ asm volatile("xgetbv" : "=a"(lo), "=d"(hi) : "c"(0)); sink += lo; }));
	COST("xsetbv (same value)", asm volatile("xgetbv" : "=a"(lo), "=d"(hi) : "c"(0)),
	     asm volatile("xsetbv" : : "a"(lo), "d"(hi), "c"(0)));

	COST("sgdt", , native_store_gdt(&gdt));
	COST("sidt", , store_idt(&idt));
	COST("str", , ({ asm volatile("str %0" : "=r"(tr)); sink += tr; }));
	COST("lgdt (same table)", native_store_gdt(&gdt), native_load_gdt(&gdt));
	COST("lidt (same table)", store_idt(&idt), native_load_idt(&idt));
	/* as to_linux does: the writable alias of the GDT, the TSS descriptor made available, ltr, the GDT back */
	COST("lgdt, ltr (same TSS), lgdt",
	     ({ native_store_gdt(&gdt); rw.size = gdt.size;
		rw.address = (unsigned long)get_cpu_gdt_rw(raw_smp_processor_id());
		asm volatile("str %0" : "=r"(tr)); }),
	     ({ native_load_gdt(&rw); ((u8 *)rw.address)[(tr & 0xfff8) + 5] &= 0xfd;
		asm volatile("ltr %0" : : "r"(tr)); native_load_gdt(&gdt); }));

	COST("kernel_fpu_begin, kernel_fpu_end", , ({ kernel_fpu_begin(); kernel_fpu_end(); }));
	kernel_fpu_begin();
	COST("xsave64 (all components)", , asm volatile("xsave64 %0" : "+m"(xbuf) : "a"(-1), "d"(-1)));
	COST("xrstor64 (all components)", asm volatile("xsave64 %0" : "+m"(xbuf) : "a"(-1), "d"(-1)),
	     asm volatile("xrstor64 %0" : : "m"(xbuf), "a"(-1), "d"(-1)));
	kernel_fpu_end();
	pr_info("hvcost: done (%lu)\n", sink & 1);
	return 0;
}

static void __exit hvcost_exit(void)
{
}

module_init(hvcost_init);
module_exit(hvcost_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("the price of a world switch's privileged instructions on this machine");
