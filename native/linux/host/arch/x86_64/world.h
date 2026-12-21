/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Per-CPU world state for the x86_64 world switch (world.S), shared between C and assembly.
 *
 * Everything the switch touches lives in the module's own .bss: module memory is mapped in the foreign kernel's page
 * tables too (Linux's PML4[511] PDPT entries 510/511 are copied into them), kmalloc/vmalloc memory is not.
 *
 * Offsets are fixed by hand and checked with static assertions; world.S uses the BHW_* constants.
 */
#ifndef BERINGIA_WORLD_H
#define BERINGIA_WORLD_H

#define BHW_SELF            0
#define BHW_INDEX           8
#define BHW_L_RSP           16
#define BHW_L_CR3           24
#define BHW_L_GDTR          32      /* 16 bytes: limit, base */
#define BHW_L_IDTR          48
#define BHW_L_TR            64
#define BHW_L_GS            72
#define BHW_L_KGS           80
#define BHW_L_FS            88
/* 96..159: l_lazy, the MSRs the switch does not touch (world.c, "The lazy MSRs") */
#define BHW_L_XCR0          160
#define BHW_L_CR0           168
#define BHW_L_SEL           176     /* ds | es << 16 | fs << 32 | gs << 48 */
#define BHW_L_SS            184
#define BHW_L_GDT_RW        192     /* Linux's writable GDT alias (for the TSS busy bit) */
#define BHW_X_RSP           200
#define BHW_X_CR3           208
#define BHW_X_GDTR          216
#define BHW_X_IDTR          232
#define BHW_X_TR            248
#define BHW_X_GS            256
#define BHW_X_KGS           264
#define BHW_X_FS            272
/* 280..343: x_lazy */
#define BHW_X_XCR0          344
#define BHW_X_CR0           352
#define BHW_X_SEL           360
#define BHW_X_SS            368
#define BHW_X_CS            376
#define BHW_FN              384     /* bh_hostcall_fn */
#define BHW_ABORT_RSP       392     /* bh_world_run's frame, for leaving the foreign world for good */
#define BHW_TSTACK_TOP      400     /* transition stack (mapped in both worlds) */
#define BHW_RESULT          408
#define BHW_IN_FOREIGN      416
#define BHW_NR              424
#define BHW_A1              432
#define BHW_A2              440
#define BHW_START_RIP       448     /* first entry */
#define BHW_START_RSP       456
#define BHW_START_RDI       464
#define BHW_START_RSI       472
#define BHW_L_CR4           480     /* Linux's CR4 at the last entry, with UMIP if Linux runs with it */
#define BHW_X_CR4           488     /* the foreign world's CR4 at the last exit (for the safety net) */
#define BHW_CALLS           496     /* host calls entered, counted in the foreign world before any switch */
#define BHW_UMIP_LAZY       504     /* 1: the switch cleared CR4.UMIP and Linux has not got it back yet (world.S) */
#define BHW_BOOT_GDT        512     /* 16 descriptors: the initial foreign GDT (XNU layout) */
#define BHW_BOOT_TSS        640     /* 128 bytes: its TSS */
#define BHW_DBG_DONE        768     /* debug_hc_nmi (world.c): software NMIs injected, by point (4 counters) */
#define BHW_DBG_PENDING     800     /* debug_hc_nmi: injected and not claimed yet (bh_world_claim_dbg_nmi) */
#define BHW_NMI_HELD        808     /* NMIs the transition IDTs held (world.S), not yet handed to Linux */
#define BHW_NMI_RIP         816     /* where the last one landed */
#define BHW_NMI_IN          824     /* held on the way to Linux, since the CPU's start */
#define BHW_NMI_BACK        832     /* held on the way back */
#define BHW_X_TSSD          864     /* 16 bytes: the TSS descriptor of the foreign TR, as last seen (world.S) */
#define BHW_X_TR_HERE       880     /* the loaded foreign GDT's descriptor at BHW_X_TR: 0 not the TR's, 2 the TR's and
                                     * copied to BHW_X_TSSD, 1 the TR's and not copied (world.S, bh_round_trip) */
#define BHW_TR_GDTR         888     /* lgdt operand of tr_gdt (limit, base) */
#define BHW_TR_GDT          904     /* 16 descriptors: 0x08 64-bit code, and BHW_X_TSSD put back into TR (to_foreign) */
#define BHW_TR_GDT_SIZE     128
#define BHW_BOOT_NMI_STACK  2048    /* 2 KiB, up to BHW_XSAVE: the boot TSS's IST2 (and IST1) */
#define BHW_XSAVE           4096    /* 8 KiB, 64-byte aligned: the foreign FPU/XSAVE state */
#define BHW_TSTACK          12288   /* 4 KiB transition stack */
#define BHW_SIZE            16384

/*
 * TSC_AUX in the foreign world:
 *   bits 31..24: BHW_TSC_AUX_MAGIC (0xbe) — distinguishes hosted CPUs from Linux's (node<<12)|cpu
 *   bits 23..16: global world slot index (0..BH_MAX_CPUS-1), read by bh_hostcall_trampoline via rdpid
 *   bits 15..0:  per-instance guest CPU number (0..ncpus-1), read by XNU's beringia_cpu() via (rdpid & 0xffff)
 */
#define BHW_TSC_AUX_MAGIC   0xbe000000
#define BHW_TSC_AUX_MASK    0xff000000

/* Selectors. The foreign GDT uses XNU's layout. */
#define BHW_F_CS            0x08
#define BHW_F_SS            0x10
#define BHW_F_TSS           0x40
#define BHW_L_KCS           0x10    /* Linux __KERNEL_CS */
#define BHW_L_KDS           0x18    /* Linux __KERNEL_DS */

#define BH_ABORT_VALUE      (-4096)  /* BH_ABORT in host.h */
#define BH_SPIN_VALUE       (-4097)  /* BH_DEBUG_SPIN */
#define BH_SPIN_IRQ_VALUE   (-4098)  /* BH_DEBUG_SPIN_IRQ */
#define BH_SPIN_CALLS_VALUE (-4099)  /* BH_DEBUG_SPIN_CALLS */
#define BH_SPIN_CALL_NR     0xfff1   /* BH_DEBUG_SPIN_CALL_NR */
#define BH_HC_NMI           0xfff2   /* the trampoline's own host call, for NMIs held on the way back (never the handler's) */

#define BHW_LAZY_N          8       /* the lazy MSRs (world.c) */
#define BHW_LAZY_TSC_AUX    7       /* TSC_AUX's place among them */
#ifndef __ASSEMBLER__
#include <linux/types.h>
#include <linux/stddef.h>
#include <linux/build_bug.h>

struct bh_world {
	u64 self, index;
	u64 l_rsp, l_cr3, l_gdtr[2], l_idtr[2], l_tr, l_gs, l_kgs, l_fs;
	u64 l_lazy[BHW_LAZY_N];		/* Linux's values of the lazy MSRs (world.c), read when the CPU starts */
	u64 l_xcr0, l_cr0, l_sel, l_ss;
	u64 l_gdt_rw;
	u64 x_rsp, x_cr3, x_gdtr[2], x_idtr[2], x_tr, x_gs, x_kgs, x_fs;
	u64 x_lazy[BHW_LAZY_N];		/* the foreign world's, as read when Linux last took its own back */
	u64 x_xcr0, x_cr0, x_sel, x_ss, x_cs;
	u64 fn, abort_rsp, tstack_top, result, in_foreign, nr, a1, a2;
	u64 start_rip, start_rsp, start_rdi, start_rsi;
	u64 l_cr4, x_cr4;
	u64 calls;
	u64 umip_lazy;
	u64 boot_gdt[16];
	u8 boot_tss[128];
	u64 dbg_done[4];
	atomic64_t dbg_pending;
	u64 nmi_held, nmi_rip, nmi_in, nmi_back;
	u64 nmi_handovers;		/* self-NMIs bh_world_dispatch sent for held ones */
	u64 nmi_trips;			/* BH_HC_NMI round trips */
	u64 dbg_unclaimed;		/* debug_hc_nmi's that nobody claimed by the CPU's end */
	u64 x_tssd[2];
	u64 x_tr_here;
	u64 tr_gdtr[2];
	u64 tr_gdt[BHW_TR_GDT_SIZE / 8];
	u8 pad0[BHW_BOOT_NMI_STACK - BHW_TR_GDT - BHW_TR_GDT_SIZE];
	u8 boot_nmi_stack[BHW_XSAVE - BHW_BOOT_NMI_STACK];
	u8 xsave[8192] __aligned(64);
	u8 tstack[4096];
} __aligned(4096);

static_assert(offsetof(struct bh_world, l_rsp) == BHW_L_RSP);
static_assert(offsetof(struct bh_world, l_gdt_rw) == BHW_L_GDT_RW);
static_assert(offsetof(struct bh_world, x_rsp) == BHW_X_RSP);
static_assert(offsetof(struct bh_world, x_cs) == BHW_X_CS);
static_assert(offsetof(struct bh_world, fn) == BHW_FN);
static_assert(offsetof(struct bh_world, a2) == BHW_A2);
static_assert(offsetof(struct bh_world, start_rsi) == BHW_START_RSI);
static_assert(offsetof(struct bh_world, l_cr4) == BHW_L_CR4);
static_assert(offsetof(struct bh_world, x_cr4) == BHW_X_CR4);
static_assert(offsetof(struct bh_world, calls) == BHW_CALLS);
static_assert(offsetof(struct bh_world, umip_lazy) == BHW_UMIP_LAZY);
static_assert(offsetof(struct bh_world, l_xcr0) == BHW_L_XCR0);
static_assert(offsetof(struct bh_world, x_xcr0) == BHW_X_XCR0);
static_assert(offsetof(struct bh_world, x_tr_here) == BHW_X_TR_HERE);
static_assert(offsetof(struct bh_world, boot_gdt) == BHW_BOOT_GDT);
static_assert(offsetof(struct bh_world, boot_tss) == BHW_BOOT_TSS);
static_assert(offsetof(struct bh_world, dbg_done) == BHW_DBG_DONE);
static_assert(offsetof(struct bh_world, dbg_pending) == BHW_DBG_PENDING);
static_assert(offsetof(struct bh_world, nmi_held) == BHW_NMI_HELD);
static_assert(offsetof(struct bh_world, nmi_rip) == BHW_NMI_RIP);
static_assert(offsetof(struct bh_world, nmi_in) == BHW_NMI_IN);
static_assert(offsetof(struct bh_world, nmi_back) == BHW_NMI_BACK);
static_assert(offsetof(struct bh_world, x_tssd) == BHW_X_TSSD);
static_assert(offsetof(struct bh_world, x_tr_here) == BHW_X_TR_HERE);
static_assert(offsetof(struct bh_world, tr_gdtr) == BHW_TR_GDTR);
static_assert(offsetof(struct bh_world, tr_gdt) == BHW_TR_GDT);
static_assert(offsetof(struct bh_world, boot_nmi_stack) == BHW_BOOT_NMI_STACK);
static_assert(offsetof(struct bh_world, xsave) == BHW_XSAVE);
static_assert(offsetof(struct bh_world, tstack) == BHW_TSTACK);
static_assert(sizeof(struct bh_world) == BHW_SIZE);

extern struct bh_world bh_worlds[];

/* world.S */
long bh_world_enter(struct bh_world *w);        /* first entry; returns only when the run ends (abort) */
void bh_hostcall_trampoline(void);              /* the foreign side's host-call entry */
void bh_int_table(void);                        /* 256 x { int $n; ret } stubs, 4 bytes each */
void bh_boot_vectors(void);                     /* 256 x 16-byte stubs: the initial foreign IDT's handlers */
void bh_tidt_nmi_in(void);
void bh_tidt_nmi_back(void);
void bh_tidt_other(void);

/* world.c */
long bh_world_dispatch(struct bh_world *w);            /* a host call, in the Linux world */
int bh_world_init(void);                               /* IDTs; checks the CPU */
/* Run world slot wslot from st until the run ends; called on the CPU thread. */
long bh_world_run(int wslot, u64 cr3, u64 rip, u64 rsp, u64 rdi, u64 rsi);
/* Install a foreign IDT for the first entry (default: the boot IDT); IST1 stack top for the boot TSS (0: 64 bytes
 * below its IST2, the world's own NMI stack). */
void bh_world_set_entry_idt(struct bh_world *w, void *idt, unsigned int limit, u64 ist1);
/* Whether the CPU was still on the host's boot IDT at its last host call (or entry): no foreign IDT of its own yet. */
bool bh_world_on_boot_idt(const struct bh_world *w);
/* Number of unswitched Linux CPU state changes the safety net found (and repaired) after foreign-world exits. */
long bh_world_state_diffs(void);
/* Times a return to user mode on a hosted CPU's Linux CPU put Linux's lazy MSRs back (all CPUs, since the load). */
long bh_world_user_returns(void);
/* debug_hc_nmi: take one of the software NMIs injected into this CPU's host calls, not claimed yet (any context) */
bool bh_world_claim_dbg_nmi(int index);
/* debug_hc_nmi's parameters (world.c), read by world.S; the self-test sets them too */
extern long bh_dbg_nmi_left;
extern unsigned int bh_dbg_nmi_at;
extern int bh_dbg_nmi_cpu;
extern long bh_dbg_nmi_nr, bh_dbg_nmi_a1;
#endif

#endif /* BERINGIA_WORLD_H */
