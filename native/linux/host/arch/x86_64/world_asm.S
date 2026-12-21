/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * x86_64 world switch between Linux and a foreign kernel (docs/architecture.md, section 3; ADR 0002).
 *
 * The Linux world and the foreign world each have their own CR3, GDT/TR, IDT, CS/SS and data selectors, FS/GS bases,
 * syscall MSRs, TSC_AUX, XCR0, CR0 and XSAVE state. Switching order is chosen so that at every instruction the stack
 * and the code in use are mapped in the active page tables (the per-CPU transition stack and this code live in module
 * memory, which both worlds map).
 *
 * What a round trip may execute. Under a hypervisor some privileged instructions leave the guest, at 0.3 to 0.4 us
 * each where a plain one costs nanoseconds (tools/perf/hvcost.sh measures them on the machine at hand), and a kernel
 * that makes thousands of host calls a second on every CPU pays for each. On Hyper-V those are: reading or writing the
 * syscall MSRs and TSC_AUX, xsetbv, and a CR0 or CR4 write that changes WP or UMIP. So the switch itself executes none
 * of them. The syscall MSRs and TSC_AUX are not switched here at all: the foreign world's stay loaded until this CPU
 * next returns to user mode in Linux, the only place Linux needs its own (world.c, "The lazy MSRs"). XCR0 is written
 * only when the two worlds' differ. The TSS descriptor's busy bit is cleared in a writable copy of the descriptor, not
 * in a read-only GDT with CR0.WP off. CR4.UMIP, clear in the foreign world, goes back with the lazy MSRs. What is
 * left costs nanoseconds: CR3, the descriptor tables, the selectors, the FS and GS bases, the XSAVE state.
 *
 * NMIs (docs/debugging/stopping-and-wedges.md, "NMIs in a host call").
 * A host call (bh_round_trip) has two commit points. Before the first,
 * its lidt of a transition IDT, it has written nothing to its world but the call count and the IDT register, which any
 * host call on this CPU stores with the same value; after the second, its lidt of the foreign IDT on the way back, it
 * uses only its registers and the foreign stack. There an NMI may enter the foreign kernel's NMI handler and be
 * forwarded by a host call of its own: a whole host call, nested in nothing of this one's. Between the two commit
 * points every NMI goes through a transition IDT (world.c), whose handler (bh_tidt_nmi_in, _back) only counts it in the
 * world (BHW_NMI_HELD) and returns. Once Linux's IDT is back the host call hands what it holds to Linux, a self-NMI each
 * (bh_world_dispatch); what it holds after Linux's IDT is gone makes the trampoline go back to Linux for it right after
 * the second commit point (BH_HC_NMI). So an NMI that lands anywhere in a host call, nested or not, is delayed by a few
 * microseconds at most: Linux's own (a backtrace request, perf) reach Linux's handlers, the host's (the recall, the
 * watch's, debug_hc_nmi's) its claim (cpu.c, bh_cpu_nmi), and the host call's state is never touched.
 *
 * For the handler to be entered and to return at every instruction in between, the gate's code segment and the
 * interrupted CS and SS must be valid in the GDT that is loaded, and the IDT, the GDT, the handler and the stack must be
 * mapped. So the switch goes through a transition GDT (bh_tgdt, module memory, mapped in both worlds) in which both
 * kernel code selectors, the foreign 0x08 (BHW_F_CS) and Linux's 0x10 (BHW_L_KCS), are 64-bit code, with SS null: CR3
 * changes only while it is loaded, CS is reloaded on it, and a world's own GDT is loaded only with that world's CS and
 * with a transition IDT whose gates use that CS (bh_tidt_foreign_*: 0x08, bh_tidt_linux_*: 0x10). The transition IDTs
 * come in pairs, one for each way (_in: towards Linux, _back: towards the foreign world), so the handler knows which
 * way the host call was going.
 *
 * r15 holds the struct bh_world pointer from before the first commit point to after the second (bh_tidt_nmi_* use it).
 * In the foreign world TSC_AUX = BHW_TSC_AUX_MAGIC | index, which the host-call trampoline reads with rdpid to find its
 * world without touching memory first.
 *
 * Code that runs in the foreign world must not reach Linux's call-depth tracking or return thunks (they update
 * %gs-relative counters, and %gs is the foreign kernel's there): it uses SYM_CODE and plain ret, and this object is
 * excluded from objtool (OBJECT_FILES_NON_STANDARD), so no call site in it is rewritten into a call thunk.
 */
#include <linux/linkage.h>
#include <linux/objtool.h>
#include <asm/unwind_hints.h>
#include <asm/nospec-branch.h>
#include "world.h"

#define MSR_FS_BASE         0xc0000100
#define MSR_GS_BASE         0xc0000101
#define MSR_KGS_BASE        0xc0000102
#define CR0_WP              (1 << 16)
#define CR4_UMIP            0x800
#define EFLAGS_FIXED        0x2         /* bit 1; IF, DF, AC (and TF, NT) clear */
#define BH_HC_TRAP          0xfff0      /* host call made by the boot IDT: a1 = vector, a2 = rip */

.macro RDMSR_TO msr, off
	movl	$\msr, %ecx
	rdmsr
	shlq	$32, %rdx
	orq	%rdx, %rax
	movq	%rax, \off(%r15)
.endm

.macro WRMSR_FROM msr, off
	movl	$\msr, %ecx
	movq	\off(%r15), %rax
	movq	%rax, %rdx
	shrq	$32, %rdx
	wrmsr
.endm

/* Clear the busy bit of the TSS descriptor for selector \tr in the GDT at \base (registers), with CR0.WP off. */
.macro TSS_AVAILABLE base, tr
	andq	$0xfff8, \tr
	addq	\tr, \base
	movq	%cr0, %rcx
	movq	%rcx, %rdx
	andq	$~CR0_WP, %rdx
	movq	%rdx, %cr0
	andb	$0xfd, 5(\base)
	movq	%rcx, %cr0
.endm

/*
 * debug_hc_nmi (world.c): a software NMI (int $2) at point \pt of a host call, when one is armed for it. Changes no
 * register but the flags, and uses the current stack.
 */
.macro DEBUG_NMI pt
	testl	$\pt, bh_dbg_nmi_at(%rip)
	jz	.Ldbg_nmi_\@
	pushq	%rax
	movl	$\pt, %eax
	call	bh_dbg_nmi
	popq	%rax
.Ldbg_nmi_\@:
.endm

/* Reload CS with \sel through a far return. */
.macro LOAD_CS sel
	pushq	$\sel
	leaq	1f(%rip), %rax
	pushq	%rax
	lretq
1:
.endm

	.text

/*
 * Switch from the foreign world (state already saved, the transition IDT bh_tidt_foreign_in loaded) to the Linux
 * world. In: r15 = world. Out: Linux's CR3, descriptor tables, selectors, MSRs, XCR0, CR0 and IDT; rsp on the
 * transition stack.
 */
SYM_CODE_START_LOCAL(to_linux)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	popq	%r14				/* return address: the stack is about to change */
	movq	BHW_TSTACK_TOP(%r15), %rsp
	xorl	%eax, %eax
	movw	%ax, %ss			/* null: valid with every GDT below (BHW_X_SS keeps the foreign one) */
	lgdt	bh_tgdt_desc(%rip)		/* CS and the gates' selector, 0x08, are 64-bit code there too */
	/*
	 * CR4. The foreign world runs with Linux's CR4 less UMIP (to_foreign). When that is what CR4 holds, it stays:
	 * UMIP restricts user mode alone, the write that sets it leaves a guest for its hypervisor, and Linux gets the bit
	 * back before this CPU next returns to user mode (world.c, bh_lazy_to_linux). Anything else is the foreign kernel's
	 * doing, and Linux's whole CR4 goes back now, before anything of Linux runs. Still on the foreign CR3, whose PCID
	 * field is 0 (XNU runs without PCIDs), so that write is valid even if the foreign kernel had cleared CR4.PCIDE.
	 * The foreign value is kept for the safety net (hw_check).
	 */
	movq	%cr4, %rax
	movq	%rax, BHW_X_CR4(%r15)
	movq	BHW_L_CR4(%r15), %rdx
	movq	%rdx, %rcx
	andq	$~CR4_UMIP, %rcx
	cmpq	%rcx, %rax
	je	7f
	movq	%rdx, %cr4
	movq	$0, BHW_UMIP_LAZY(%r15)
7:
	movq	BHW_L_CR3(%r15), %rax
	movq	%rax, %cr3
	DEBUG_NMI 4
	LOAD_CS	BHW_L_KCS			/* 0x10: 64-bit code in the transition GDT and in Linux's */
	lidt	bh_tidt_linux_in_desc(%rip)	/* gates with 0x10, before Linux's GDT, where 0x08 is 32-bit code */
	/* GDT and TR: through Linux's writable GDT alias (the loaded one is a read-only fixmap) */
	subq	$16, %rsp
	movw	BHW_L_GDTR(%r15), %ax
	movw	%ax, (%rsp)
	movq	BHW_L_GDT_RW(%r15), %rax
	movq	%rax, 2(%rsp)
	lgdt	(%rsp)
	addq	$16, %rsp
	movq	BHW_L_GDT_RW(%r15), %rsi
	movq	BHW_L_TR(%r15), %rdi
	andl	$0xfff8, %edi
	andb	$0xfd, 5(%rsi, %rdi)		/* the TSS descriptor available again: the alias is writable as it is */
	movq	BHW_L_TR(%r15), %rax
	ltr	%ax
	lgdt	BHW_L_GDTR(%r15)
	movq	BHW_L_SS(%r15), %rax
	movw	%ax, %ss
	movq	BHW_L_SEL(%r15), %rax
	movw	%ax, %ds
	shrq	$16, %rax
	movw	%ax, %es
	shrq	$16, %rax
	movw	%ax, %fs
	shrq	$16, %rax
	movw	%ax, %gs
	WRMSR_FROM MSR_FS_BASE, BHW_L_FS
	WRMSR_FROM MSR_GS_BASE, BHW_L_GS
	WRMSR_FROM MSR_KGS_BASE, BHW_L_KGS
	xorl	%ecx, %ecx
	xgetbv					/* XCR0 as the foreign world has it: written only if Linux's differs */
	shlq	$32, %rdx
	orq	%rdx, %rax
	movq	BHW_L_XCR0(%r15), %rdx
	cmpq	%rdx, %rax
	je	8f
	movq	%rdx, %rax
	shrq	$32, %rdx
	xsetbv
8:	movq	BHW_L_CR0(%r15), %rax
	movq	%rax, %cr0
	lidt	BHW_L_IDTR(%r15)		/* Linux's own: its NMI handler from here */
	movq	$0, BHW_IN_FOREIGN(%r15)
	ANNOTATE_RETPOLINE_SAFE
	jmp	*%r14
SYM_CODE_END(to_linux)

/*
 * One host call, from the foreign world and back: rdi = nr, rsi = a1, rdx = a2, r15 = world, on the foreign stack.
 * Returns the handler's result in rax, the foreign IDT loaded again, or leaves the foreign world for good (.Labort).
 * Changes rax, rcx, rdx, rsi, rdi, r8-r11, r14, rbp and the flags.
 */
SYM_CODE_START_LOCAL(bh_round_trip)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	sidt	BHW_X_IDTR(%r15)
	lidt	bh_tidt_foreign_in_desc(%rip)	/* the first commit point: NMIs are held from here */
	movq	%rdi, BHW_NR(%r15)
	movq	%rsi, BHW_A1(%r15)
	movq	%rdx, BHW_A2(%r15)
	movq	%rsp, BHW_X_RSP(%r15)
	DEBUG_NMI 1
	/* the foreign world's state */
	movq	%cr3, %rax
	movq	%rax, BHW_X_CR3(%r15)
	sgdt	BHW_X_GDTR(%r15)
	xorl	%eax, %eax
	str	%ax
	movq	%rax, BHW_X_TR(%r15)
	/*
	 * Which TSS the TR holds. Normally the loaded GDT's descriptor at the TR's selector, which the load marked busy: copy
	 * it (BHW_X_TR_HERE 2). When that descriptor is an available TSS instead, the foreign kernel has loaded another GDT
	 * and not yet the TR that goes with it (XNU's cpu_desc_load, between its lgdt and its ltr,
	 * osfmk/i386/mp_desc.c:517-523, where an NMI's forward comes here): the TR still holds the TSS copied last (0). In
	 * both cases to_foreign loads the TR from the copy, in tr_gdt, and the foreign GDT's descriptor stays as it is:
	 * busy, or available for the kernel's own ltr. A selector tr_gdt cannot hold, or one beyond the GDT's limit, is
	 * left to the foreign GDT (1).
	 */
	movq	$1, BHW_X_TR_HERE(%r15)
	andl	$0xfff8, %eax
	leal	15(%rax), %edx
	movzwl	BHW_X_GDTR(%r15), %ecx
	cmpl	%ecx, %edx			/* within the GDT's limit */
	ja	2f
	cmpl	$(BHW_TR_GDT_SIZE - 16), %eax	/* and where tr_gdt can hold it */
	ja	2f
	addq	BHW_X_GDTR+2(%r15), %rax
	movq	(%rax), %rdx
	movq	%rdx, %rcx
	shrq	$40, %rcx
	andl	$0x1f, %ecx			/* S and type */
	cmpl	$0x0b, %ecx			/* a busy 64-bit TSS: the TR's */
	je	1f
	cmpl	$0x09, %ecx			/* an available one: not the TR's */
	jne	2f
	movq	$0, BHW_X_TR_HERE(%r15)
	jmp	2f
1:	movq	%rdx, BHW_X_TSSD(%r15)
	movq	8(%rax), %rdx
	movq	%rdx, BHW_X_TSSD+8(%r15)
	movq	$2, BHW_X_TR_HERE(%r15)
2:	movl	%cs, %eax
	movq	%rax, BHW_X_CS(%r15)
	movl	%ss, %eax
	movq	%rax, BHW_X_SS(%r15)
	movl	%gs, %eax
	shlq	$16, %rax
	movw	%fs, %ax
	shlq	$16, %rax
	movw	%es, %ax
	shlq	$16, %rax
	movw	%ds, %ax
	movq	%rax, BHW_X_SEL(%r15)
	RDMSR_TO MSR_FS_BASE, BHW_X_FS
	RDMSR_TO MSR_GS_BASE, BHW_X_GS
	RDMSR_TO MSR_KGS_BASE, BHW_X_KGS
	xorl	%ecx, %ecx
	xgetbv
	shlq	$32, %rdx
	orq	%rdx, %rax
	movq	%rax, BHW_X_XCR0(%r15)
	movq	%cr0, %rax
	movq	%rax, BHW_X_CR0(%r15)
	clts
	movl	$-1, %eax
	movl	$-1, %edx
	xsave64	BHW_XSAVE(%r15)
	call	to_linux
	/* the host call, as ordinary C on the Linux thread's stack */
	movq	BHW_L_RSP(%r15), %rsp
	/*
	 * A frame chain Linux can unwind (stack traces taken in a handler, or in an interrupt forwarded from it): rbp
	 * still holds the foreign world's value; point it at bh_world_enter's frame (5 registers above its rbp).
	 */
	leaq	40(%rsp), %rbp
	movq	%r15, %rdi
	call	bh_world_dispatch
	cmpq	$BH_ABORT_VALUE, %rax
	je	.Labort
	movq	%rax, BHW_RESULT(%r15)
	call	to_foreign
	DEBUG_NMI 2
	movq	BHW_X_RSP(%r15), %rsp
	movq	BHW_RESULT(%r15), %rax
	lidt	BHW_X_IDTR(%r15)		/* the second commit point: NMIs go to the foreign kernel from here */
	ANNOTATE_UNRET_SAFE
	ret
.Labort:
	/* leave the foreign world for good: return from bh_world_enter with the abort result (Linux's IDT is loaded) */
	movq	BHW_ABORT_RSP(%r15), %rsp
	popq	%r15
	popq	%r14
	popq	%r13
	popq	%r12
	popq	%rbx
	popq	%rbp
	ANNOTATE_UNRET_SAFE
	ret
SYM_CODE_END(bh_round_trip)

/*
 * Switch from the Linux world to the foreign world. In: r15 = world, with the x_* fields to load. Out: the foreign
 * world's state loaded (FPU included) but its IDT, which the caller loads (the second commit point); until then the
 * transition IDT bh_tidt_foreign_back holds NMIs. rsp on the transition stack.
 */
SYM_CODE_START_LOCAL(to_foreign)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	popq	%r14
	movq	BHW_TSTACK_TOP(%r15), %rsp
	lidt	bh_tidt_linux_back_desc(%rip)	/* NMIs are held from here */
	xorl	%eax, %eax
	movw	%ax, %ss			/* null: valid with every GDT below */
	lgdt	bh_tgdt_desc(%rip)		/* CS and the gates' selector, 0x10, are 64-bit code there too */
	/*
	 * CR4.UMIP must be clear in the foreign world on every entry: macOS reads the IDT in user mode
	 * (libsystem's __os_cpu_number, via sidt/sgdt), which #GPs when Linux left UMIP set. It is cleared here when it is
	 * set: at the CPU's first entry, and after Linux took it back (a return to user mode, or a CR4 write of Linux's
	 * own, which writes its whole shadow). Otherwise CR4 is left alone (to_linux). BHW_L_CR4 is Linux's CR4 as Linux
	 * wants it, UMIP included while BHW_UMIP_LAZY says the bit is owed.
	 */
	movq	%cr4, %rax
	testq	$CR4_UMIP, %rax
	jz	4f
	movq	%rax, BHW_L_CR4(%r15)
	andq	$~CR4_UMIP, %rax
	movq	%rax, %cr4
	movq	$1, BHW_UMIP_LAZY(%r15)
	jmp	6f
4:	cmpq	$0, BHW_UMIP_LAZY(%r15)
	je	5f
	orq	$CR4_UMIP, %rax
5:	movq	%rax, BHW_L_CR4(%r15)
6:
	movq	BHW_X_CR3(%r15), %rax
	movq	%rax, %cr3
	DEBUG_NMI 8
	/* CS: the selector the foreign world ran with (BHW_F_CS, 0x08), still on the transition GDT */
	pushq	BHW_X_CS(%r15)
	leaq	1f(%rip), %rax
	pushq	%rax
	lretq
1:	lidt	bh_tidt_foreign_back_desc(%rip)	/* gates with 0x08, before the foreign GDT, where 0x10 is data */
	/* TR as it was at the host call (bh_round_trip): from the copy of its descriptor, in tr_gdt */
	cmpq	$1, BHW_X_TR_HERE(%r15)
	je	2f
	movq	BHW_X_TR(%r15), %rdi
	andl	$0xfff8, %edi
	movq	BHW_X_TSSD(%r15), %rax
	btrq	$41, %rax			/* available, for ltr */
	movq	%rax, BHW_TR_GDT(%r15, %rdi)
	movq	BHW_X_TSSD+8(%r15), %rax
	movq	%rax, BHW_TR_GDT+8(%r15, %rdi)
	lgdt	BHW_TR_GDTR(%r15)		/* 0x08 is 64-bit code there too */
	movq	BHW_X_TR(%r15), %rax
	ltr	%ax
	lgdt	BHW_X_GDTR(%r15)		/* its own descriptor stays as it was: busy, or available */
	jmp	3f
2:	lgdt	BHW_X_GDTR(%r15)		/* no copy: the busy bit off in the foreign GDT itself, read-only or not */
	movq	BHW_X_GDTR+2(%r15), %rsi
	movq	BHW_X_TR(%r15), %rdi
	TSS_AVAILABLE %rsi, %rdi
	movq	BHW_X_TR(%r15), %rax
	ltr	%ax
3:	movq	BHW_X_SS(%r15), %rax
	movw	%ax, %ss
	movq	BHW_X_SEL(%r15), %rax
	movw	%ax, %ds
	shrq	$16, %rax
	movw	%ax, %es
	shrq	$16, %rax
	movw	%ax, %fs
	shrq	$16, %rax
	movw	%ax, %gs
	WRMSR_FROM MSR_FS_BASE, BHW_X_FS
	WRMSR_FROM MSR_GS_BASE, BHW_X_GS
	WRMSR_FROM MSR_KGS_BASE, BHW_X_KGS
	xorl	%ecx, %ecx
	xgetbv					/* XCR0 as Linux has it: written only if the foreign world's differs */
	shlq	$32, %rdx
	orq	%rdx, %rax
	movq	BHW_X_XCR0(%r15), %rdx
	cmpq	%rdx, %rax
	je	7f
	movq	%rdx, %rax
	shrq	$32, %rdx
	xsetbv
7:	clts					/* xrstor must not fault on TS; CR0 is set right after */
	movl	$-1, %eax
	movl	$-1, %edx
	xrstor64 BHW_XSAVE(%r15)
	movq	BHW_X_CR0(%r15), %rax
	movq	%rax, %cr0
	movq	$1, BHW_IN_FOREIGN(%r15)
	ANNOTATE_RETPOLINE_SAFE
	jmp	*%r14
SYM_CODE_END(to_foreign)

/*
 * long bh_world_enter(struct bh_world *w): first entry into the foreign world, at w->start_rip with start_rsp, rdi,
 * rsi, interrupts off. Called with interrupts off, preemption off and the FPU claimed (kernel_fpu_begin). Returns the
 * handler's BH_ABORT result when the run on this CPU ends.
 */
SYM_FUNC_START(bh_world_enter)
	pushq	%rbp
	movq	%rsp, %rbp
	pushq	%rbx
	pushq	%r12
	pushq	%r13
	pushq	%r14
	pushq	%r15
	movq	%rdi, %r15
	movq	%rsp, BHW_ABORT_RSP(%r15)
	movq	%rsp, BHW_L_RSP(%r15)
	call	to_foreign
	movq	BHW_START_RSP(%r15), %rsp
	lidt	BHW_X_IDTR(%r15)		/* the foreign kernel's first IDT: NMIs go to it from here */
	/* NMIs held during the switch: back to Linux for them first, from the foreign kernel's first stack */
1:	cmpq	$0, BHW_NMI_HELD(%r15)
	je	2f
	movl	$BH_HC_NMI, %edi
	xorl	%esi, %esi
	xorl	%edx, %edx
	call	bh_round_trip
	jmp	1b
2:	movq	BHW_START_RDI(%r15), %rdi
	movq	BHW_START_RSI(%r15), %rsi
	movq	BHW_START_RIP(%r15), %rax
	xorl	%ebp, %ebp
	pushq	$0				/* no return address: the entry point never returns */
	cld
	ANNOTATE_RETPOLINE_SAFE
	jmp	*%rax
SYM_FUNC_END(bh_world_enter)
STACK_FRAME_NON_STANDARD bh_world_enter

/*
 * The host-call entry, called from foreign code: rdi = nr, rsi = a1, rdx = a2; returns the handler's result in rax.
 * Preserves rbx, rbp, r12-r15 and the flags. The call runs with interrupts off and DF and AC clear, whatever the
 * caller had (a foreign NMI handler may come from code with AC set): Linux's code must not run with them.
 */
SYM_CODE_START(bh_hostcall_trampoline)
	UNWIND_HINT_UNDEFINED
	ENDBR
	pushfq
	pushq	$EFLAGS_FIXED
	popfq
	pushq	%rbp
	pushq	%rbx
	pushq	%r12
	pushq	%r13
	pushq	%r14
	pushq	%r15
	rdpid	%rax
	shrl	$16, %eax
	andl	$0xff, %eax			/* bits 23..16: global world slot index (bits 15..0 hold guest_cpu) */
	shlq	$14, %rax			/* sizeof(struct bh_world) == 16 KiB */
	leaq	bh_worlds(%rip), %r15
	addq	%rax, %r15
	incq	BHW_CALLS(%r15)			/* before any switch: bh_cpu_stop_all's sign that this CPU is not wedged */
	call	bh_round_trip
.Lreturn:
	cmpq	$0, BHW_NMI_HELD(%r15)
	jne	.Lheld
	cmpq	$BH_SPIN_VALUE, %rax
	je	.Lspin
	cmpq	$BH_SPIN_IRQ_VALUE, %rax
	je	.Lspin_irq
	cmpq	$BH_SPIN_CALLS_VALUE, %rax
	je	.Lspin_calls
	popq	%r15
	popq	%r14
	popq	%r13
	popq	%r12
	popq	%rbx
	popq	%rbp
	popfq
	ANNOTATE_UNRET_SAFE
	ret
.Lheld:
	/* NMIs held on the way back: to Linux once more for them, in a host call of the host's own (BH_HC_NMI) */
	pushq	%rax				/* the call's result; twice, so that the stack stays 16-byte aligned */
	pushq	%rax
	movl	$BH_HC_NMI, %edi
	xorl	%esi, %esi
	xorl	%edx, %edx
	call	bh_round_trip
	popq	%rax
	popq	%rax
	jmp	.Lreturn
	/*
	 * Debug (BH_DEBUG_SPIN, _IRQ, _CALLS): stay in the foreign world, on the caller's stack and with all of its state,
	 * but never return to it. With interrupts off this is a CPU wedged in the foreign kernel: only an NMI gets in,
	 * through the foreign kernel's NMI handler, whose host call is how bh_cpu_stop_all recalls it. With interrupts on,
	 * the next interrupt enters the foreign kernel's handler. _CALLS keeps calling the host (BH_SPIN_CALL_NR) with
	 * interrupts off, as a foreign kernel spinning on console output would: such a CPU is never recalled with an NMI
	 * (it leaves at its first host call after the stop). Each way the CPU leaves through .Labort of a host call.
	 */
.Lspin_irq:
	sti
1:	pause
	jmp	1b
.Lspin:
	cli
2:	pause
	jmp	2b
.Lspin_calls:
	cli
3:	movl	$BH_SPIN_CALL_NR, %edi
	xorl	%esi, %esi
	xorl	%edx, %edx
	call	bh_hostcall_trampoline
	jmp	3b
SYM_CODE_END(bh_hostcall_trampoline)

/*
 * debug_hc_nmi's injection, from DEBUG_NMI: %eax = the point (a bit of bh_dbg_nmi_at, which is set). r15 = world.
 * Changes no register but the flags.
 */
SYM_CODE_START_LOCAL(bh_dbg_nmi)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	pushq	%rcx
	movl	bh_dbg_nmi_cpu(%rip), %ecx
	testl	%ecx, %ecx
	js	1f
	cmpq	BHW_INDEX(%r15), %rcx
	jne	9f
1:	movq	bh_dbg_nmi_nr(%rip), %rcx
	cmpq	$-1, %rcx
	je	2f
	cmpq	BHW_NR(%r15), %rcx
	jne	9f
2:	movq	bh_dbg_nmi_a1(%rip), %rcx
	cmpq	$-1, %rcx
	je	3f
	cmpq	BHW_A1(%r15), %rcx
	jne	9f
3:	movq	$-1, %rcx
	lock xaddq %rcx, bh_dbg_nmi_left(%rip)
	testq	%rcx, %rcx
	jg	4f
	lock incq bh_dbg_nmi_left(%rip)		/* none was left: put it back */
	jmp	9f
4:	bsfl	%eax, %ecx
	incq	BHW_DBG_DONE(%r15, %rcx, 8)
	lock incq BHW_DBG_PENDING(%r15)		/* before the NMI: its claim takes it */
	int	$2
9:	popq	%rcx
	ANNOTATE_UNRET_SAFE
	ret
SYM_CODE_END(bh_dbg_nmi)

/*
 * Re-delivery of hardware interrupts to Linux: bh_int_table + 8 * vector is { endbr64; int $vector; ret; nop }.
 */
	.align	16
SYM_CODE_START(bh_int_table)
	vec = 0
	.rept	256
	.byte	0xf3, 0x0f, 0x1e, 0xfa		/* endbr64 */
	.byte	0xcd, vec			/* int $vector */
	ANNOTATE_UNRET_SAFE
	.byte	0xc3, 0x90			/* ret; nop */
	vec = vec + 1
	.endr
SYM_CODE_END(bh_int_table)

/*
 * Transition IDT handlers (see the top of this file). An NMI is held: counted in the world, by the way the host call
 * was going, with where it landed, for bh_world_dispatch to hand to Linux. No register but the flags is used across
 * the iretq, which restores them. Anything else is a bug and spins with interrupts off (the soft-lockup detector
 * reports it).
 */
SYM_CODE_START(bh_tidt_nmi_in)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	incq	BHW_NMI_IN(%r15)
	jmp	bh_tidt_nmi
SYM_CODE_END(bh_tidt_nmi_in)

SYM_CODE_START(bh_tidt_nmi_back)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	incq	BHW_NMI_BACK(%r15)
	jmp	bh_tidt_nmi
SYM_CODE_END(bh_tidt_nmi_back)

SYM_CODE_START_LOCAL(bh_tidt_nmi)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	pushq	%rax
	movq	8(%rsp), %rax			/* the rip it interrupted */
	movq	%rax, BHW_NMI_RIP(%r15)
	popq	%rax
	incq	BHW_NMI_HELD(%r15)
	iretq
SYM_CODE_END(bh_tidt_nmi)

SYM_CODE_START(bh_tidt_other)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
1:	pause
	jmp	1b
SYM_CODE_END(bh_tidt_other)

/*
 * The initial foreign IDT: every vector reports itself through a host call (BH_HC_TRAP, a1 = vector, a2 = rip) and,
 * if the handler returns, spins. bh_boot_vectors + 16 * vector.
 */
	.align	16
SYM_CODE_START(bh_boot_vectors)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	vec = 0
	.rept	256
	.align	16
	.if (vec == 8) || (vec == 10) || (vec == 11) || (vec == 12) || (vec == 13) || (vec == 14) || (vec == 17) || (vec == 21) || (vec == 29) || (vec == 30)
	pushq	$vec
	.else
	pushq	$0
	pushq	$vec
	.endif
	jmp	bh_boot_trap
	vec = vec + 1
	.endr
SYM_CODE_END(bh_boot_vectors)

SYM_CODE_START_LOCAL(bh_boot_trap)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	movq	(%rsp), %rsi
	movq	16(%rsp), %rdx
	movl	$BH_HC_TRAP, %edi
	andq	$-16, %rsp
	call	bh_hostcall_trampoline
1:	pause
	jmp	1b
SYM_CODE_END(bh_boot_trap)
