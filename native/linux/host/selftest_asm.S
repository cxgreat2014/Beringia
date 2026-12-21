/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * The self-test's foreign kernel: a few hundred bytes of code that run in the foreign world the way XNU will, with
 * their own CR3 (a copy of Linux's top-level table), GDT (XNU's selector layout), IDT and TSS (IST1 for interrupts).
 *
 *  - bh_st_main: interrupts on, spin, execute ud2 (handled by its own IDT: the #UD handler skips it), optionally
 *    change IA32_PAT behind the host's back (as XNU's pat_init would), make a host call, repeat. Never returns: the
 *    host ends the run from a host call. With selftest_wedge, one CPU once spins with interrupts off after a host call.
 *  - bh_st_boot (selftest_boot_idt): CPU 0's entry instead, on the host's boot IDT: that wedge first, then its own IDT.
 *  - bh_st_vectors: external interrupts, forwarded to the host with a host call (as XNU's interrupt() will); bh_st_nmi:
 *    NMIs, forwarded the same way. a2 is the interrupted rip (the run-time watch's diagnostic NMIs must find the wedge).
 *  - bh_st_tr_test (selftest_tr): a host call between a GDT load and the TR load that goes with it.
 *  - selftest_msr: IA32_CSTAR := 0xffffffff_be00_00ii (ii the world's index, from its TSC_AUX) once, as a hosted kernel
 *    writes its syscall MSRs when a CPU starts; after every host call it and TSC_AUX must read as that.
 *  - Every yield is timed with the TSC (bh_st_trips, bh_st_trip_sum, bh_st_trip_min).
 *
 * Executed in the foreign world: SYM_CODE, plain ret, excluded from objtool (see world.S).
 */
#include <linux/linkage.h>
#include <linux/objtool.h>
#include <asm/unwind_hints.h>
#include <asm/nospec-branch.h>

#define HC_FORWARD_IRQ  16
#define HC_YIELD        21
/* struct bh_st_tr (selftest.c) */
#define ST_TR_PROBE     16
#define ST_TR_BEFORE    24
#define ST_TR_AFTER     32
#define ST_TR_DONE      40
#define ST_TR_SIZE      320
#define ST_TR_VECTOR    0x80

	.text

SYM_CODE_START(bh_st_main)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	movq	%rdi, %rbx			/* spin count between host calls */
	movq	%rsi, %r12			/* flags: bit 0 = tamper with IA32_PAT (the host must notice and restore it) */
	testq	$2, %r12			/* bit 1 = selftest_tr, once at the start */
	jz	5f
	call	bh_st_tr_test
5:
	testq	$4, %r12			/* bit 2 = selftest_msr */
	jz	6f
	rdpid	%rax				/* this world's TSC_AUX: 0xbe00_00ii */
	movl	$-1, %edx
	movl	$0xc0000083, %ecx		/* IA32_CSTAR := 0xffffffff_be00_00ii */
	wrmsr
6:
	/*
	 * The tampered value is fixed (Linux's PAT with bit 0 of PA6 flipped: UC- <-> WB, WC <-> UC, always a valid
	 * type). Flipping it on every loop instead would put the original value back every other time and let a broken
	 * restore pass the end-of-run check by luck.
	 */
	movl	$0x277, %ecx
	rdmsr
	xorl	$0x10000, %edx
	movl	%eax, %r13d
	movl	%edx, %r14d
1:	sti
	movq	%rbx, %rcx
2:	pause
	decq	%rcx
	jnz	2b
	ud2
	lock incq bh_st_loops(%rip)
	testq	$1, %r12
	jz	3f
	movl	$0x277, %ecx			/* IA32_PAT := the tampered value */
	movl	%r13d, %eax
	movl	%r14d, %edx
	wrmsr
3:
	rdtsc
	shlq	$32, %rdx
	orq	%rdx, %rax
	pushq	%rax				/* twice: the stack stays aligned as it was */
	pushq	%rax
	movl	$HC_YIELD, %edi
	xorl	%esi, %esi
	xorl	%edx, %edx
	call	bh_hostcall_trampoline
	rdtsc
	shlq	$32, %rdx
	orq	%rdx, %rax
	popq	%rcx
	popq	%rcx
	subq	%rcx, %rax
	movq	%rax, %rsi			/* this round trip, in TSC cycles */
	lock addq %rsi, bh_st_trip_sum(%rip)
	lock incq bh_st_trips(%rip)
	movq	bh_st_trip_min(%rip), %rax
7:	cmpq	%rax, %rsi
	jae	8f
	lock cmpxchgq %rsi, bh_st_trip_min(%rip)
	jne	7b				/* rax: the value another CPU put there */
8:
	testq	$4, %r12			/* selftest_msr: TSC_AUX and IA32_CSTAR are still this kernel's own */
	jz	4f
	rdpid	%rax
	movl	%eax, %esi
	andl	$0xff000000, %eax
	cmpl	$0xbe000000, %eax
	jne	9f
	movl	$0xc0000083, %ecx
	rdmsr
	cmpl	%esi, %eax
	jne	9f
	cmpl	$-1, %edx
	je	4f
9:	lock incq bh_st_msr_bad(%rip)
4:
	/*
	 * selftest_wedge: one CPU, once, spins for bh_st_wedge_cycles with interrupts off and no host call, as a foreign
	 * kernel wedged with interrupts off would (the run-time watch must report it). rbx, r12-r14 are taken above: the
	 * length is kept in rbp, the start in r15 (the trampoline and bh_st_irq preserve both).
	 */
	xorl	%eax, %eax
	xchgq	%rax, bh_st_wedge_cycles(%rip)	/* claim it: one CPU, once */
	testq	%rax, %rax
	jz	1b
	movq	%rax, %rbp
	cli
	rdtsc
	shlq	$32, %rdx
	orq	%rdx, %rax
	movq	%rax, %r15
SYM_INNER_LABEL(bh_st_wedge_loop, SYM_L_GLOBAL)
	ANNOTATE_NOENDBR			/* the labels' addresses are compared with a2 (selftest.c), never jumped to */
	pause
	rdtsc
	shlq	$32, %rdx
	orq	%rdx, %rax
	subq	%r15, %rax
	cmpq	%rbp, %rax
	jb	bh_st_wedge_loop
SYM_INNER_LABEL(bh_st_wedge_end, SYM_L_GLOBAL)
	ANNOTATE_NOENDBR
	jmp	1b				/* 1: does sti */
SYM_CODE_END(bh_st_main)

/*
 * selftest_boot_idt: CPU 0 enters here, as XNU does: on the host's boot IDT, interrupts off. It spins for
 * bh_st_boot_cycles with no host call (an early-boot wedge), then loads the test kernel's IDT (bh_st_idtr) and goes on
 * as bh_st_main (rdi, rsi kept). The watch must report it and send it no diagnostic NMI: on the boot IDT an NMI is an
 * exception (BH_HC_TRAP) that ends the run.
 */
SYM_CODE_START(bh_st_boot)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	xorl	%eax, %eax
	xchgq	%rax, bh_st_boot_cycles(%rip)	/* taken: the self-test sees that it ran */
	movq	%rax, %r8
	rdtsc
	shlq	$32, %rdx
	orq	%rdx, %rax
	movq	%rax, %r9
1:	pause
	rdtsc
	shlq	$32, %rdx
	orq	%rdx, %rax
	subq	%r9, %rax
	cmpq	%r8, %rax
	jb	1b
	lidt	bh_st_idtr(%rip)
	jmp	bh_st_main
SYM_CODE_END(bh_st_boot)

/*
 * selftest_tr: a host call between a GDT load and the TR load that goes with it, as XNU's NMI path makes one when an NMI
 * comes between cpu_desc_load's lgdt and ltr (osfmk/i386/mp_desc.c:517-523). The second GDT (struct bh_st_tr) has a TSS
 * of its own at 0x40, available, whose IST1 is 4 KiB below the boot TSS's. The host call must leave that descriptor
 * available and the TR on the TSS it held, the boot TSS: else the ltr below faults (#GP on a busy TSS; on this IDT an
 * exception ends the run, BH_HC_TRAP), or the probe sees the other TSS. int $ST_TR_VECTOR (an IST1 gate) is the probe:
 * bh_st_tr_probe keeps the RSP it got. Interrupts off. r13 = this CPU's struct bh_st_tr; changes rax, rcx, rdx, rsi, rdi,
 * r8-r11, r13 (bh_st_main sets r13 after).
 */
SYM_CODE_START_LOCAL(bh_st_tr_test)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	rdpid	%rax
	shrl	$16, %eax
	andl	$0xff, %eax			/* bits 23..16: global world slot index */
	imulq	$ST_TR_SIZE, %rax
	leaq	bh_st_tr(%rip), %r13
	addq	%rax, %r13
	lgdt	(%r13)				/* the second GDT; TR still holds the boot TSS */
	movl	$HC_YIELD, %edi
	xorl	%esi, %esi
	xorl	%edx, %edx
	call	bh_hostcall_trampoline
	int	$ST_TR_VECTOR
	movq	ST_TR_PROBE(%r13), %rax
	movq	%rax, ST_TR_BEFORE(%r13)
	movl	$0x40, %eax
	ltr	%ax				/* the second GDT's TSS: #GP if the host left it busy */
	int	$ST_TR_VECTOR
	movq	ST_TR_PROBE(%r13), %rax
	movq	%rax, ST_TR_AFTER(%r13)
	movq	$1, ST_TR_DONE(%r13)
	ANNOTATE_UNRET_SAFE
	ret
SYM_CODE_END(bh_st_tr_test)

SYM_CODE_START(bh_st_tr_probe)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	movq	%rsp, ST_TR_PROBE(%r13)
	iretq
SYM_CODE_END(bh_st_tr_probe)

/* #UD: skip the 2-byte ud2 */
SYM_CODE_START(bh_st_ud)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	addq	$2, (%rsp)
	lock incq bh_st_uds(%rip)
	iretq
SYM_CODE_END(bh_st_ud)

/* vectors 32..255: bh_st_vectors + 16 * (vector - 32) */
	.align	16
SYM_CODE_START(bh_st_vectors)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	vec = 32
	.rept	224
	.align	16
	pushq	$vec
	jmp	bh_st_irq
	vec = vec + 1
	.endr
SYM_CODE_END(bh_st_vectors)

/* NMI (vector 2), on the stack it interrupted: no IST, which would overwrite bh_st_irq's frame on IST1 if it came there */
SYM_CODE_START(bh_st_nmi)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	pushq	$2
	jmp	bh_st_irq
SYM_CODE_END(bh_st_nmi)

SYM_CODE_START_LOCAL(bh_st_irq)
	UNWIND_HINT_UNDEFINED
	ANNOTATE_NOENDBR
	pushq	%rax
	pushq	%rcx
	pushq	%rdx
	pushq	%rsi
	pushq	%rdi
	pushq	%r8
	pushq	%r9
	pushq	%r10
	pushq	%r11
	movq	72(%rsp), %rsi			/* the vector */
	movl	$HC_FORWARD_IRQ, %edi
	movq	80(%rsp), %rdx			/* the interrupted rip (the iret frame) */
	call	bh_hostcall_trampoline
	popq	%r11
	popq	%r10
	popq	%r9
	popq	%r8
	popq	%rdi
	popq	%rsi
	popq	%rdx
	popq	%rcx
	popq	%rax
	addq	$8, %rsp
	iretq
SYM_CODE_END(bh_st_irq)

	.data
	.align	8
SYM_DATA(bh_st_loops, .quad 0)
SYM_DATA(bh_st_uds, .quad 0)
SYM_DATA(bh_st_msr_bad, .quad 0)
SYM_DATA(bh_st_trips, .quad 0)
SYM_DATA(bh_st_trip_sum, .quad 0)
SYM_DATA(bh_st_trip_min, .quad -1)
SYM_DATA(bh_st_wedge_cycles, .quad 0)
SYM_DATA(bh_st_boot_cycles, .quad 0)
