// SPDX-License-Identifier: GPL-2.0-only
/*
 * The C half of the x86_64 world switch: capturing Linux's CPU state, the initial and transition IDTs, the initial
 * foreign GDT/TSS, and host-call dispatch. See world.S for the switch itself.
 */
#include <linux/kernel.h>
#include <linux/module.h>
#include <linux/preempt.h>
#include <linux/irqflags.h>
#include <linux/string.h>
#include <asm/desc.h>
#include <asm/msr.h>
#include <asm/fpu/api.h>
#include <asm/special_insns.h>
#include <asm/processor.h>
#include <asm/tlbflush.h>
#include <asm/debugreg.h>
#include <asm/apic.h>
#include <asm/irq_vectors.h>
#include <linux/atomic.h>
#include <linux/bitops.h>
#include <linux/moduleparam.h>
#include "world.h"
#include "../../internal.h"

struct bh_world bh_worlds[BH_MAX_CPUS];

/*
 * The state safety net. Some CPU state of the Linux world is not switched, because the foreign kernel is not supposed
 * to change it: CR4, CR8 (the task priority), DR7 and a few machine-wide MSRs. It is captured right before every entry
 * into the foreign world and compared right after every return, so a difference is the foreign kernel's doing. It is
 * reported once per register and CPU and restored, except IA32_APIC_BASE: a local APIC that was disabled or switched
 * out of x2APIC mode has lost its configuration, the CPU no longer receives interrupts, and the run has to end.
 *
 * CR4 is special: the switch itself clears UMIP for the foreign world, so to_linux restores Linux's CR4 on every exit
 * whether or not the safety net is on, and the net compares the foreign world's CR4 with what it was entered with.
 *
 * Load-time only: turning it on in the middle of a run would compare against snapshots that were never taken.
 */
static unsigned int statecheck = 1;
module_param(statecheck, uint, 0444);
MODULE_PARM_DESC(statecheck, "compare (and restore) Linux's unswitched CPU state after every foreign-world exit");

/*
 * statecheck_every=N (writable, default 1): the snapshot and the check on every Nth round trip only. Reading these
 * registers is not free in a VM: DR7 and MSRs such as IA32_APIC_BASE, MTRR_DEF_TYPE, MISC_ENABLE, DEBUGCTL and the
 * PMU controls trap to the hypervisor, and the snapshot before an entry and the check after the exit read all of them
 * on every host call (T15: with N = 64 a host call's round trip took about 5.5 us less, 22 instead of 27.7 on average).
 * With N > 1 a change the foreign kernel makes is still found and put back, at most N - 1 exits later; in between,
 * Linux runs with it, and one made in the last unchecked round trips of a run stays (selftest_tamper needs N = 1). A
 * snapshot is taken only for an entry whose exit will be checked, so changing N during a run is safe. 0 counts as 1.
 */
static unsigned int statecheck_every = 1;
module_param(statecheck_every, uint, 0644);
MODULE_PARM_DESC(statecheck_every, "the state safety net on every Nth foreign-world exit only (default 1: every one)");

/*
 * Debug: fault injection into the host-call path itself (docs/debugging.md, "NMIs in a host call"). debug_hc_nmi=N arms
 * N software NMIs (int $2): each goes to the next host call that matches debug_hc_nmi_cpu, _nr and _a1 (-1: any), at a
 * point of debug_hc_nmi_at's mask (world.S, DEBUG_NMI): 1 on the way in, right after the call's number, arguments and
 * stack pointer are stored; 2 on the way back, right after the switch back, before they are read; 4 in the switch to
 * Linux, on Linux's CR3 with the foreign CS; 8 in the switch back, on the foreign CR3 with Linux's CS. A software NMI
 * goes through the IDT as a real one does, but does not block NMIs. Each counts as a diagnostic NMI of the host's, so
 * whoever ends up with it claims it (bh_cpu_claim_diag_nmi, bh_cpu_nmi) and it is never taken for Linux's own. Write
 * N and the filters first: debug_hc_nmi_at arms it.
 */
long bh_dbg_nmi_left;
unsigned int bh_dbg_nmi_at;
int bh_dbg_nmi_cpu = -1;
long bh_dbg_nmi_nr = -1, bh_dbg_nmi_a1 = -1;
module_param_named(debug_hc_nmi, bh_dbg_nmi_left, long, 0644);
MODULE_PARM_DESC(debug_hc_nmi, "debug: software NMIs to inject into host calls (debug_hc_nmi_at arms them)");
module_param_named(debug_hc_nmi_at, bh_dbg_nmi_at, uint, 0644);
MODULE_PARM_DESC(debug_hc_nmi_at, "debug: where in a host call (a mask): 1 on the way in, 2 on the way back, 4 and 8 in the two switches; 0: off");
module_param_named(debug_hc_nmi_cpu, bh_dbg_nmi_cpu, int, 0644);
MODULE_PARM_DESC(debug_hc_nmi_cpu, "debug: debug_hc_nmi only on this foreign CPU (-1: any)");
module_param_named(debug_hc_nmi_nr, bh_dbg_nmi_nr, long, 0644);
MODULE_PARM_DESC(debug_hc_nmi_nr, "debug: debug_hc_nmi only in host calls with this number (-1: any)");
module_param_named(debug_hc_nmi_a1, bh_dbg_nmi_a1, long, 0644);
MODULE_PARM_DESC(debug_hc_nmi_a1, "debug: debug_hc_nmi only in host calls with this first argument (-1: any)");

bool bh_world_claim_dbg_nmi(int index)
{
	return index >= 0 && index < BH_MAX_CPUS && atomic64_dec_if_positive(&bh_worlds[index].dbg_pending) >= 0;
}

enum {
	HW_CR4, HW_CR8, HW_DR7, HW_PAT, HW_EFER, HW_APIC_BASE, HW_DEBUGCTL, HW_MTRR_DEF, HW_MISC_ENABLE,
	HW_PERF_GLOBAL, HW_PERF_FIXED, HW_N
};

static const struct {
	const char *name;
	u32 msr;
	bool fatal;
} hw_regs[HW_N] = {
	[HW_CR4]         = { "CR4" },
	[HW_CR8]         = { "CR8" },
	[HW_DR7]         = { "DR7" },
	[HW_PAT]         = { "IA32_PAT", MSR_IA32_CR_PAT },
	[HW_EFER]        = { "EFER", MSR_EFER },
	[HW_APIC_BASE]   = { "IA32_APIC_BASE", MSR_IA32_APICBASE, true },
	[HW_DEBUGCTL]    = { "IA32_DEBUGCTL", MSR_IA32_DEBUGCTLMSR },
	[HW_MTRR_DEF]    = { "IA32_MTRR_DEF_TYPE", MSR_MTRRdefType },
	[HW_MISC_ENABLE] = { "IA32_MISC_ENABLE", MSR_IA32_MISC_ENABLE },
	[HW_PERF_GLOBAL] = { "IA32_PERF_GLOBAL_CTRL", MSR_CORE_PERF_GLOBAL_CTRL },
	[HW_PERF_FIXED]  = { "IA32_FIXED_CTR_CTRL", MSR_CORE_PERF_FIXED_CTR_CTRL },
};

static unsigned int hw_present;		/* bit i: hw_regs[i] can be read on this machine (MSRs probed at load) */
static struct {
	u64 v[HW_N];
	unsigned int reported;
	unsigned int count;	/* round trips since the last snapshot (statecheck_every) */
	bool armed;		/* a snapshot was taken for this entry: check the exit */
} hw_snap[BH_MAX_CPUS];
static atomic_long_t hw_diffs;

static void hw_probe(void)
{
	u64 x;
	int i;

	hw_present = BIT(HW_CR4) | BIT(HW_CR8) | BIT(HW_DR7);
	for (i = 0; i < HW_N; i++)
		if (hw_regs[i].msr && !rdmsrq_safe(hw_regs[i].msr, &x))
			hw_present |= BIT(i);
}

static void hw_read(u64 *v)
{
	int i;

	v[HW_CR4] = __read_cr4();
	asm volatile("mov %%cr8, %0" : "=r"(v[HW_CR8]));
	v[HW_DR7] = native_get_debugreg(7);
	for (i = 0; i < HW_N; i++)
		if (hw_regs[i].msr && (hw_present & BIT(i)))
			rdmsrq(hw_regs[i].msr, v[i]);
}

/* Returns 0, or the wrmsr fault if an MSR could not be put back. */
static int hw_write(int i, u64 v)
{
	switch (i) {
	case HW_CR4:
		asm volatile("mov %0, %%cr4" : : "r"(v) : "memory");
		return 0;
	case HW_CR8:
		asm volatile("mov %0, %%cr8" : : "r"(v) : "memory");
		return 0;
	case HW_DR7:
		native_set_debugreg(7, v);
		return 0;
	default:
		return wrmsrq_safe(hw_regs[i].msr, v);
	}
}

/* After a foreign-world exit, interrupts off. Returns false if the run cannot continue on this CPU. */
static bool hw_check(struct bh_world *w)
{
	u64 now[HW_N], *was = hw_snap[w->index].v;
	bool ok = true;
	int i;

	/* CR4: to_linux has already put Linux's value back; check what the foreign kernel did to its own copy */
	if (w->x_cr4 != (was[HW_CR4] & ~X86_CR4_UMIP)) {
		atomic_long_inc(&hw_diffs);
		if (!(hw_snap[w->index].reported & BIT(HW_N))) {
			hw_snap[w->index].reported |= BIT(HW_N);
			bh_logf("cpu %llu: the foreign kernel changed CR4 in its world: %#llx -> %#llx (Linux's restored)",
				w->index, was[HW_CR4] & ~X86_CR4_UMIP, w->x_cr4);
		}
	}
	hw_read(now);
	for (i = 0; i < HW_N; i++) {
		int err = 0;

		if (!(hw_present & BIT(i)) || now[i] == was[i])
			continue;
		atomic_long_inc(&hw_diffs);
		if (!hw_regs[i].fatal)
			err = hw_write(i, was[i]);
		if (!(hw_snap[w->index].reported & BIT(i))) {
			hw_snap[w->index].reported |= BIT(i);
			bh_logf("cpu %llu: the foreign kernel changed %s: %#llx -> %#llx (%s)", w->index, hw_regs[i].name,
				was[i], now[i], hw_regs[i].fatal ? "cannot be repaired, ending the run" :
				err ? "restore FAILED, ending the run" : "restored");
		}
		if (hw_regs[i].fatal || err)
			ok = false;
	}
	return ok;
}

long bh_world_state_diffs(void)
{
	return atomic_long_read(&hw_diffs);
}

/* 16-byte IDT gate */
struct bh_gate {
	u16 off0, sel;
	u8 ist, type;
	u16 off1;
	u32 off2, zero;
} __packed;

static struct bh_gate bh_boot_idt[256] __aligned(4096);
/*
 * The transition IDTs and GDT of a host call's switch (world.S): every gate's code segment is the loaded world's own
 * (bh_tidt_foreign_*: 0x08, bh_tidt_linux_*: 0x10), and both are 64-bit code in the transition GDT, which the switch
 * loads before it changes CR3. A pair for each way: _in towards Linux, _back towards the foreign world.
 */
static struct bh_gate bh_tidt_foreign_in[256] __aligned(4096);
static struct bh_gate bh_tidt_linux_in[256] __aligned(4096);
static struct bh_gate bh_tidt_linux_back[256] __aligned(4096);
static struct bh_gate bh_tidt_foreign_back[256] __aligned(4096);
static u64 bh_tgdt[3] __aligned(16);
/* lidt and lgdt operands, used by world.S */
struct desc_ptr bh_tidt_foreign_in_desc, bh_tidt_linux_in_desc, bh_tidt_linux_back_desc, bh_tidt_foreign_back_desc;
struct desc_ptr bh_tgdt_desc;

static void set_gate(struct bh_gate *g, void *fn, u16 sel, u8 ist)
{
	u64 a = (u64)fn;

	g->off0 = a & 0xffff;
	g->off1 = (a >> 16) & 0xffff;
	g->off2 = a >> 32;
	g->sel = sel;
	g->ist = ist;
	g->type = 0x8e;		/* present, DPL 0, 64-bit interrupt gate */
	g->zero = 0;
}

static u64 xgetbv0(void)
{
	u32 lo, hi;

	asm volatile("xgetbv" : "=a"(lo), "=d"(hi) : "c"(0));
	return ((u64)hi << 32) | lo;
}

int bh_world_init(void)
{
	unsigned int eax, ebx, ecx, edx;
	int v;

	if (!boot_cpu_has(X86_FEATURE_XSAVE) || !boot_cpu_has(X86_FEATURE_RDPID) || !boot_cpu_has(X86_FEATURE_FSGSBASE)) {
		pr_err(BH_NAME ": this CPU lacks XSAVE, RDPID or FSGSBASE\n");
		return -ENODEV;
	}
	cpuid_count(0xd, 0, &eax, &ebx, &ecx, &edx);
	if (ecx > sizeof(bh_worlds[0].xsave)) {
		pr_err(BH_NAME ": XSAVE area of %u bytes does not fit\n", ecx);
		return -ENODEV;
	}
	for (v = 0; v < 256; v++) {
		set_gate(&bh_boot_idt[v], (u8 *)bh_boot_vectors + 16 * v, BHW_F_CS, 0);
		set_gate(&bh_tidt_foreign_in[v], v == 2 ? (void *)bh_tidt_nmi_in : (void *)bh_tidt_other, BHW_F_CS, 0);
		set_gate(&bh_tidt_linux_in[v], v == 2 ? (void *)bh_tidt_nmi_in : (void *)bh_tidt_other, BHW_L_KCS, 0);
		set_gate(&bh_tidt_linux_back[v], v == 2 ? (void *)bh_tidt_nmi_back : (void *)bh_tidt_other, BHW_L_KCS, 0);
		set_gate(&bh_tidt_foreign_back[v], v == 2 ? (void *)bh_tidt_nmi_back : (void *)bh_tidt_other, BHW_F_CS, 0);
	}
#define BH_IDT_DESC(t)	do { t##_desc.size = sizeof(t) - 1; t##_desc.address = (unsigned long)t; } while (0)
	BH_IDT_DESC(bh_tidt_foreign_in);
	BH_IDT_DESC(bh_tidt_linux_in);
	BH_IDT_DESC(bh_tidt_linux_back);
	BH_IDT_DESC(bh_tidt_foreign_back);
#undef BH_IDT_DESC
	bh_tgdt[1] = 0x00af9b000000ffffULL;	/* BHW_F_CS 0x08: 64-bit code, DPL 0, accessed */
	bh_tgdt[2] = 0x00af9b000000ffffULL;	/* BHW_L_KCS 0x10: the same */
	bh_tgdt_desc.size = sizeof(bh_tgdt) - 1;
	bh_tgdt_desc.address = (unsigned long)bh_tgdt;
	hw_probe();
	return 0;
}

static inline u16 read_sel(int which)
{
	u16 s = 0;

	switch (which) {
	case 0: asm volatile("mov %%ds, %0" : "=r"(s)); break;
	case 1: asm volatile("mov %%es, %0" : "=r"(s)); break;
	case 2: asm volatile("mov %%fs, %0" : "=r"(s)); break;
	case 3: asm volatile("mov %%gs, %0" : "=r"(s)); break;
	case 4: asm volatile("mov %%ss, %0" : "=r"(s)); break;
	}
	return s;
}

/* Linux's state on this CPU, as it is now: loaded again when the foreign world next hands the CPU back. */
void bh_world_capture_linux(struct bh_world *w)
{
	struct desc_ptr gdt, idt;
	u16 tr;

	w->l_cr3 = __read_cr3();
	native_store_gdt(&gdt);
	store_idt(&idt);
	asm volatile("str %0" : "=r"(tr));
	w->l_gdtr[0] = 0;
	w->l_gdtr[1] = 0;
	memcpy(w->l_gdtr, &gdt, sizeof(gdt));
	w->l_idtr[0] = 0;
	w->l_idtr[1] = 0;
	memcpy(w->l_idtr, &idt, sizeof(idt));
	w->l_tr = tr;
	w->l_gdt_rw = (u64)get_cpu_gdt_rw(smp_processor_id());
	rdmsrq(MSR_GS_BASE, w->l_gs);
	rdmsrq(MSR_KERNEL_GS_BASE, w->l_kgs);
	rdmsrq(MSR_FS_BASE, w->l_fs);
	rdmsrq(MSR_LSTAR, w->l_lstar);
	rdmsrq(MSR_STAR, w->l_star);
	rdmsrq(MSR_CSTAR, w->l_cstar);
	rdmsrq(MSR_SYSCALL_MASK, w->l_sfmask);
	rdmsrq(MSR_TSC_AUX, w->l_tsc_aux);
	rdmsrq(MSR_IA32_SYSENTER_CS, w->l_se_cs);
	rdmsrq(MSR_IA32_SYSENTER_ESP, w->l_se_esp);
	rdmsrq(MSR_IA32_SYSENTER_EIP, w->l_se_eip);
	w->l_xcr0 = xgetbv0();
	w->l_cr0 = read_cr0();
	w->l_sel = read_sel(0) | ((u64)read_sel(1) << 16) | ((u64)read_sel(2) << 32) | ((u64)read_sel(3) << 48);
	w->l_ss = read_sel(4);
	if (statecheck) {
		unsigned int every = max(READ_ONCE(statecheck_every), 1U);

		if (++hw_snap[w->index].count >= every) {
			hw_snap[w->index].count = 0;
			hw_read(hw_snap[w->index].v);
			hw_snap[w->index].armed = true;
		}
	}
}

/*
 * The initial foreign GDT (XNU's selector layout) and TSS of world w. The TSS's IST2, and its IST1 unless the caller
 * gives one, is a stack of the world's own: the foreign kernel loads its GDT and IDT before its TSS (XNU's
 * cpu_desc_load, osfmk/i386/mp_desc.c:517-523), and an NMI or a fault that comes in between switches to the IST of this
 * TSS. A host call made there (XNU's hosted NMI path forwards that NMI) puts this TSS back into TR on its way back and
 * leaves the descriptor of the GDT just loaded available, so the kernel's own ltr that follows works (world.S,
 * bh_round_trip and to_foreign). Also the TR the world starts with (bh_world_run).
 */
static void bh_world_boot_tables(struct bh_world *w, u64 ist1)
{
	u64 tss = (u64)w->boot_tss, ist2 = (u64)w->boot_nmi_stack + sizeof(w->boot_nmi_stack);
	u32 limit = 103;
	struct desc_ptr gdtr;

	memset(w->boot_gdt, 0, sizeof(w->boot_gdt));
	memset(w->boot_tss, 0, sizeof(w->boot_tss));
	w->boot_gdt[1] = 0x00af9b000000ffffULL;		/* 0x08: 64-bit code, DPL 0 */
	w->boot_gdt[2] = 0x00cf93000000ffffULL;		/* 0x10: data */
	/* 0x40: 64-bit TSS (available), 16 bytes */
	w->boot_gdt[8] = (limit & 0xffff) | ((tss & 0xffffff) << 16) | (0x89ULL << 40) | (((u64)(limit >> 16) & 0xf) << 48) |
			 (((tss >> 24) & 0xff) << 56);
	w->boot_gdt[9] = tss >> 32;
	*(u64 *)(w->boot_tss + 36) = ist1 ?: ist2 - 64;	/* IST1; XNU's own is 64 bytes below IST2 (mp_desc.c:422) */
	*(u64 *)(w->boot_tss + 44) = ist2;		/* IST2: the NMI's */
	*(u16 *)(w->boot_tss + 102) = 104;		/* no I/O bitmap */
	gdtr.size = sizeof(w->boot_gdt) - 1;
	gdtr.address = (unsigned long)w->boot_gdt;
	w->x_gdtr[0] = 0;
	w->x_gdtr[1] = 0;
	memcpy(w->x_gdtr, &gdtr, sizeof(gdtr));
}

/* The foreign IDT for a CPU's first entry (until the foreign kernel loads its own) and the boot TSS's IST1. */
static struct {
	void *idt;
	unsigned int limit;
	u64 ist1;
} bh_entry[BH_MAX_CPUS];

void bh_world_set_entry_idt(struct bh_world *w, void *idt, unsigned int limit, u64 ist1)
{
	int i = w - bh_worlds;

	bh_entry[i].idt = idt;
	bh_entry[i].limit = limit;
	bh_entry[i].ist1 = ist1;
}

/*
 * Whether the foreign IDT the CPU had at its last host call (its sidt), or at its entry, is the host's boot IDT: the
 * foreign kernel has not loaded its own, as far as the host has seen. Any context; x_idtr holds sidt's 10 bytes (the
 * limit, then the base), written at the CPU's entry (bh_world_run) and at every host call, nowhere else.
 */
bool bh_world_on_boot_idt(const struct bh_world *w)
{
	u64 base = (READ_ONCE(w->x_idtr[0]) >> 16) | (READ_ONCE(w->x_idtr[1]) << 48);

	return base == (u64)bh_boot_idt;
}

/*
 * After the run ended on this CPU, interrupts still off. An interrupt the foreign kernel took stays in service in the
 * local APIC until Linux's handler, run by its forwarding host call, sends the EOI (ADR 0003). If the run ended before
 * that, two things are lost: the EOI, so the CPU takes no interrupt of that priority class or below again (for an IPI
 * vector, none at all: TLB flushes to it never complete and a task asleep on it never wakes, run 20261201-061639), and
 * the handler's work (for the timer vector, the next timer interrupt is never programmed, so that CPU's timers and RCU
 * callbacks stop, run 20261201-111713). So each vector still in service is handed to Linux now, highest first, as the
 * forwarding host call would have: its handler runs and sends the EOI. No handler of Linux's runs here, so every
 * vector in service was taken in the foreign world and not forwarded: expected when a recall NMI ended the run inside
 * the foreign kernel's interrupt path, a bug in a host-call handler otherwise. One that is still in service afterwards
 * (a handler that sent no EOI) gets a plain EOI.
 *
 * Lazy EOI: with Hyper-V's enlightened APIC (HV_X64_APIC_ACCESS_RECOMMENDED), apic->eoi is hv_apic_eoi_write, which
 * leaves an EOI to the hypervisor when the VP assist page allows it; a vector Linux had already handled might then
 * read as in service here and see its handler run twice. That is not the case on the WSL hosts measured (hints
 * 0x9a4e24: that bit is clear, and the kernel never logs "Using enlightened APIC"), where apic->eoi is the plain x2APIC
 * EOI. Where it would be, the error is on the safe side: Linux's handlers take a spurious call in their stride (an
 * empty IPI queue, a timer that reads the clock again, a device with nothing to report), while a vector that is not
 * handed over leaves the CPU deaf or its timer dead.
 */
static void bh_world_redeliver(int index)
{
	char list[96];
	int i, n = 0, left = 0, len = 0;

	for (i = APIC_ISR_NR - 1; i >= 0; i--) {
		u32 isr = apic->read(APIC_ISR + i * 0x10);

		while (isr) {
			int bit = fls(isr) - 1;
			unsigned int vector = i * 32 + bit;

			isr &= ~BIT(bit);
			n++;
			if (len < (int)sizeof(list) - 8)
				len += scnprintf(list + len, sizeof(list) - len, " %#x", vector);
			if (vector >= FIRST_EXTERNAL_VECTOR)
				bh_reinject_irq(vector);
		}
	}
	if (!n)
		return;
	for (i = 0; i < APIC_ISR_NR; i++)
		left += hweight32(apic->read(APIC_ISR + i * 0x10));
	for (i = 0; i < left; i++)
		apic->eoi();
	bh_logf("cpu %d: vector(s)%s in service when it left the foreign world: handed to Linux's handler%s", index,
		list, left ? ", and an EOI sent for what its handler left" : "");
}

long bh_world_run(int index, u64 cr3, u64 rip, u64 rsp, u64 rdi, u64 rsi,
		  long (*fn)(int, unsigned long, unsigned long, unsigned long))
{
	struct bh_world *w = &bh_worlds[index];
	struct desc_ptr idtr, trg;
	long r;

	memset(w, 0, offsetof(struct bh_world, boot_gdt));
	memset(w->xsave, 0, sizeof(w->xsave));
	*(u16 *)(w->xsave + 0) = 0x37f;		/* FCW: x87 exceptions masked */
	*(u32 *)(w->xsave + 24) = 0x1f80;	/* MXCSR: SSE exceptions masked (loaded even for the init state) */
	w->self = (u64)w;
	w->index = index;
	w->tstack_top = ((u64)w->tstack + sizeof(w->tstack)) & ~15ULL;
	w->fn = (u64)fn;
	w->start_rip = rip;
	w->start_rsp = rsp;
	w->start_rdi = rdi;
	w->start_rsi = rsi;
	bh_world_boot_tables(w, bh_entry[index].ist1);
	idtr.size = bh_entry[index].idt ? bh_entry[index].limit : sizeof(bh_boot_idt) - 1;
	idtr.address = (unsigned long)(bh_entry[index].idt ? bh_entry[index].idt : bh_boot_idt);
	memcpy(w->x_idtr, &idtr, sizeof(idtr));
	w->x_cr3 = cr3;
	w->x_tr = BHW_F_TSS;
	w->x_cs = BHW_F_CS;
	w->x_ss = BHW_F_SS;
	w->x_sel = 0;
	w->x_tsc_aux = BHW_TSC_AUX_MAGIC | index;
	hw_snap[index].reported = 0;
	hw_snap[index].count = 0;
	hw_snap[index].armed = false;
	memset(w->dbg_done, 0, sizeof(w->dbg_done));
	atomic64_set(&w->dbg_pending, 0);
	/* the TSS the TR holds, as world.S keeps it: the boot TSS, which the first entry loads */
	memcpy(w->x_tssd, &w->boot_gdt[BHW_F_TSS >> 3], sizeof(w->x_tssd));
	w->x_tr_here = 1;
	memset(w->tr_gdt, 0, sizeof(w->tr_gdt));
	w->tr_gdt[BHW_F_CS >> 3] = 0x00af9b000000ffffULL;	/* 0x08: 64-bit code, the CS to_foreign has there */
	trg.size = sizeof(w->tr_gdt) - 1;
	trg.address = (unsigned long)w->tr_gdt;
	memset(w->tr_gdtr, 0, sizeof(w->tr_gdtr));
	memcpy(w->tr_gdtr, &trg, sizeof(trg));
	w->nmi_held = 0;
	w->nmi_in = 0;
	w->nmi_back = 0;
	w->nmi_handovers = 0;
	w->nmi_trips = 0;
	w->dbg_unclaimed = 0;

	local_irq_disable();
	preempt_disable();
	kernel_fpu_begin();
	bh_world_capture_linux(w);
	/* what the foreign kernel has not set up yet: Linux's values, except where they would lead into Linux */
	w->x_star = w->l_star;
	w->x_sfmask = w->l_sfmask;
	w->x_xcr0 = w->l_xcr0;
	/*
	 * CR0: the foreign kernel uses SSE in kernel mode, so TS and EM must be clear or its first SSE instruction
	 * raises #NM (Linux runs with TS set for lazy FPU switching; XNU's own #NM path expects a user task).
	 */
	w->x_cr0 = w->l_cr0 & ~(u64)(X86_CR0_TS | X86_CR0_EM);
	r = bh_world_enter(w);
	/* back for good: bh_world_dispatch has already given the FPU back */
	bh_world_redeliver(index);
	/* an injected NMI nobody claimed must not take a later one of Linux's */
	w->dbg_unclaimed = max_t(s64, atomic64_xchg(&w->dbg_pending, 0), 0);
	if (w->nmi_in || w->nmi_back)
		bh_logf("cpu %d: %llu NMI(s) held in its host calls' switches (%llu on the way in, %llu on the way back; the last at %pS), handed to Linux with %llu self-NMI(s), %llu round trip(s) for them",
			index, w->nmi_in + w->nmi_back, w->nmi_in, w->nmi_back, (void *)w->nmi_rip, w->nmi_handovers,
			w->nmi_trips);
	if (w->dbg_done[0] || w->dbg_done[1] || w->dbg_done[2] || w->dbg_done[3] || w->dbg_unclaimed)
		bh_logf("cpu %d: debug_hc_nmi: %llu software NMI(s) at 1, %llu at 2, %llu at 4, %llu at 8; %llu not claimed",
			index, w->dbg_done[0], w->dbg_done[1], w->dbg_done[2], w->dbg_done[3], w->dbg_unclaimed);
	preempt_enable();
	local_irq_enable();
	bh_entry[index].idt = NULL;	/* the next run on this world starts from the boot IDT again */
	bh_entry[index].ist1 = 0;
	return r;
}

/*
 * NMIs the transition IDTs held in this CPU's host-call switches (world.S), now that Linux's IDT and state are back:
 * one self-NMI each, to Linux's handlers. Each is Linux's own (a backtrace request, perf) or the host's (the recall, a
 * diagnostic NMI, debug_hc_nmi's), which bh_cpu_nmi claims. Sent one at a time: with NMIs unblocked (the handler that
 * held them returned with iretq) each is taken before the next is sent; in a host call that forwards a foreign NMI
 * they stay blocked, and the CPU merges what it cannot take yet, as it does with NMIs that come while one is pending.
 */
#define BH_HAND_OVER_MAX	16	/* more could only be an NMI storm; the CPU would have merged them too */

static void bh_world_hand_over(struct bh_world *w)
{
	u64 n = READ_ONCE(w->nmi_held);	/* no transition IDT is loaded: nothing adds to it now */

	if (!n)
		return;
	WRITE_ONCE(w->nmi_held, 0);
	for (n = min_t(u64, n, BH_HAND_OVER_MAX); n; n--) {
		w->nmi_handovers++;
		apic->send_IPI(smp_processor_id(), NMI_VECTOR);
	}
}

/* A host call, in the Linux world on the CPU thread's stack, interrupts off. */
long bh_world_dispatch(struct bh_world *w)
{
	long (*fn)(int, unsigned long, unsigned long, unsigned long) = (void *)w->fn;
	bool ok = true;
	long r;

	kernel_fpu_end();
	/* before anything in Linux can run on a state the foreign kernel changed (interrupts are still off) */
	if (statecheck && hw_snap[w->index].armed) {
		hw_snap[w->index].armed = false;
		ok = hw_check(w);
	}
	bh_world_hand_over(w);
	if (!ok)
		return BH_ABORT_VALUE;
	if (w->nr == BH_HC_NMI) {	/* the trampoline's own: the NMIs it held on the way back went above */
		w->nmi_trips++;
		r = bh_stop_requested((int)w->index) ? BH_ABORT_VALUE : 0;
	} else {
		r = fn((int)w->index, w->nr, w->a1, w->a2);
	}
	local_irq_disable();
	if (r == BH_ABORT_VALUE)
		return r;
	kernel_fpu_begin();
	bh_world_capture_linux(w);
	return r;
}

/* From a handler: Linux's own handler for a hardware vector that arrived in the foreign world. */
void bh_reinject_irq(unsigned int vector)
{
	void (*stub)(void) = (void *)((u8 *)bh_int_table + 8 * (vector & 0xff));

	stub();
}
EXPORT_SYMBOL(bh_reinject_irq);

unsigned long bh_hostcall_entry(void)
{
	return (unsigned long)bh_hostcall_trampoline;
}
EXPORT_SYMBOL(bh_hostcall_entry);
