// SPDX-License-Identifier: APSL-2.0
/*
 * Host calls from the hosted XNU (enum beringia_call, native/include/beringia/abi.h). Each runs in the Linux world on the
 * calling CPU's thread, interrupts off.
 */
#include <linux/string.h>
#include <linux/errno.h>
#include <linux/kernel.h>
#include <linux/interrupt.h>
#include <linux/mutex.h>
#include <linux/preempt.h>
#include <linux/sched.h>
#include <linux/cpumask.h>
#include <linux/moduleparam.h>
#include <linux/delay.h>
#include <asm/tsc.h>
#include "loader.h"

#define BH_HC_TRAP 0xfff0	/* the host's initial IDT: an exception before XNU's own IDT was loaded */
#define LDR_NMI_VECTOR 2

static unsigned long fwd_count, tmr_count;
static DEFINE_MUTEX(block_io_lock);

/*
 * Debug only, to reproduce a hosted CPU that does not come back after the halt (docs/current-issues.md); all off (-1)
 * by default, and read when XNU halts, so they can be set while the run goes. From the halt on, hosted CPU N:
 *   debug_halt_spin=N   spins in the foreign world with interrupts off instead of ending its run (on XNU's stack and
 *                       tables, making no host call): only beringia_host.ko's recall by NMI brings it back.
 *   debug_halt_drop=N   drops the next interrupt it forwards, as host calls did before every forwarded vector went to
 *                       Linux: the vector stays in service, and the host has to hand it to Linux when the CPU leaves.
 *   debug_halt_calls=N  keeps making host calls with interrupts off, as XNU spinning on console output would, until
 *                       the stop: it must leave at its next host call and never be sent an NMI.
 *   debug_halt_block=N  spends its next host call 15 s asleep in Linux, stop or not, as a slow block flush would: the
 *                       stop must still recall a CPU wedged in XNU meanwhile, not only the one it is waiting for.
 * With the run-time watch's diagnostic NMIs on (wedge_nmis), the first one ends debug_halt_spin's run (ldr_forward):
 * after the halt every host call ends the run, the one an NMI brings too. Without them and without the recall
 * (recall_secs=0), debug_halt_spin wedges rmmod and that Linux CPU for good.
 * One more acts while the run goes on, also read at every forwarded interrupt, once per load:
 *   debug_wedge=N       from its next forwarded interrupt on (once Linux has had it), spins in the foreign world with
 *                       interrupts off as debug_halt_spin does, before any halt: beringia_host.ko's run-time watch
 *                       reports it and sends it diagnostic NMIs (claimed in ldr_forward), and the stop recalls it.
 */
static int debug_halt_spin = -1;
module_param(debug_halt_spin, int, 0644);
MODULE_PARM_DESC(debug_halt_spin, "debug: this hosted CPU spins in XNU with interrupts off after the halt (-1: none)");
static int debug_halt_drop = -1;
module_param(debug_halt_drop, int, 0644);
MODULE_PARM_DESC(debug_halt_drop, "debug: this hosted CPU drops its next forwarded interrupt after the halt (-1: none)");
static int debug_halt_calls = -1;
module_param(debug_halt_calls, int, 0644);
MODULE_PARM_DESC(debug_halt_calls, "debug: this hosted CPU makes host calls in a loop with interrupts off after the halt (-1: none)");
static int debug_halt_block = -1;
module_param(debug_halt_block, int, 0644);
MODULE_PARM_DESC(debug_halt_block, "debug: this hosted CPU sleeps 15 s in its next host call after the halt (-1: none)");
static int debug_wedge = -1;
module_param(debug_wedge, int, 0644);
MODULE_PARM_DESC(debug_wedge, "debug: this hosted CPU spins in XNU with interrupts off from its next forwarded interrupt on, while the run goes on (-1: none)");
static int halt_spun, halt_dropped, halt_looped, halt_blocked, wedge_spun;	/* each knob acts once per load */
static unsigned long halt_loop_calls;

/* A host call from a CPU that is still running after XNU halted: the run is over, unless a debug knob says otherwise. */
static long ldr_after_halt(int cpu, unsigned long nr)
{
	if (nr == BH_DEBUG_SPIN_CALL_NR) {	/* the loop debug_halt_calls started */
		if (!bh_stop_requested(cpu)) {
			halt_loop_calls++;
			return 0;
		}
		bh_logf("xnu: debug: cpu %d leaves its host-call loop at the stop, after %lu calls", cpu, halt_loop_calls);
		return BH_ABORT;
	}
	if (cpu == READ_ONCE(debug_halt_spin) && !xchg(&halt_spun, 1)) {
		bh_logf("xnu: debug: cpu %d spins in the foreign world with interrupts off (debug_halt_spin)", cpu);
		return BH_DEBUG_SPIN;
	}
	if (cpu == READ_ONCE(debug_halt_block) && !xchg(&halt_blocked, 1)) {
		bh_logf("xnu: debug: cpu %d sleeps 15 s in a host call (debug_halt_block)", cpu);
		preempt_enable();	/* as block I/O does (block_io_enter): ordinary kernel-thread context */
		local_irq_enable();
		msleep(15000);
		local_irq_disable();
		preempt_disable();
		bh_logf("xnu: debug: cpu %d wakes from its 15 s host call", cpu);
		return BH_ABORT;
	}
	if (cpu == READ_ONCE(debug_halt_calls) && !xchg(&halt_looped, 1)) {
		bh_logf("xnu: debug: cpu %d makes host calls in a loop with interrupts off (debug_halt_calls)", cpu);
		return BH_DEBUG_SPIN_CALLS;
	}
	if (cpu == READ_ONCE(debug_halt_drop) && !READ_ONCE(halt_dropped))
		return BH_DEBUG_SPIN_IRQ;	/* wait in XNU for the next interrupt, which ldr_forward drops */
	return BH_ABORT;
}

/*
 * The per-NMI lines (D: a diagnostic NMI claimed, with where XNU was; F: one of Linux's own forwarded) are counted per
 * CPU and kind. In each second of a CPU's NMIs of a kind the first LDR_NMI_LINES are printed and the rest counted; the
 * next one after that second, or the stop (ldr_nmi_flush), prints a summary of them: how many, and where the last was
 * and how long ago. The summary is worded apart from the lines, so that it is not read as an NMI of its own moment
 * (tests/host/wedge-check.sh checks the D lines after its marker). An NMI storm (debug_early_nmis, a backtrace request
 * repeated while a CPU is stuck) then costs a few lines a second instead of one an NMI: a line each, printed with
 * interrupts off, made a Linux CPU print the console until a soft lockup (runs 20261207-122456, -122552, and 43,521 F
 * lines in run 20261207-123157). Only the CPU's own thread touches its counts (ldr_forward), and the stop's flush runs
 * after every CPU has ended.
 */
#define LDR_NMI_LINES 3
enum { LDR_NMI_DIAG, LDR_NMI_LINUX, LDR_NMI_KINDS };
static struct ldr_nmi_log {
	u64 since;		/* TSC of the first NMI of this second (0: none yet) */
	unsigned int shown;	/* lines printed in it */
	unsigned long hidden;	/* NMIs not printed in it */
	unsigned long last;	/* where the last of them was (bit 0: user mode) */
	u64 last_tsc;		/* and when */
} ldr_nmi_log[BERINGIA_MAX_CPUS][LDR_NMI_KINDS];

/* The summary of a second's NMIs whose lines were not printed. */
static void ldr_nmi_flush_one(int cpu, int kind)
{
	struct ldr_nmi_log *l = &ldr_nmi_log[cpu][kind];
	u64 ms = (rdtsc() - l->last_tsc) / max_t(u64, bh_tsc_hz() / 1000, 1);

	if (!l->hidden)
		return;
	bh_logf("xnu: cpu %d: %lu more %s in one second were not printed; the last, %llu ms ago, was at %s %#lx", cpu,
		l->hidden, kind == LDR_NMI_DIAG ? "diagnostic NMIs" : "NMIs of Linux's forwarded", ms,
		(l->last & 1) ? "user" : "kernel", l->last & ~1UL);
	l->hidden = 0;
}

/* One NMI's line, or its count. */
static void ldr_nmi_line(int cpu, int kind, unsigned long where)
{
	const char *mode = (where & 1) ? "user" : "kernel";
	struct ldr_nmi_log *l;
	u64 now = rdtsc();

	if (cpu < 0 || cpu >= BERINGIA_MAX_CPUS)
		return;
	l = &ldr_nmi_log[cpu][kind];
	if (!l->since || now - l->since >= bh_tsc_hz()) {
		ldr_nmi_flush_one(cpu, kind);
		l->since = now;
		l->shown = 0;
	}
	if (l->shown >= LDR_NMI_LINES) {
		l->hidden++;
		l->last = where;
		l->last_tsc = now;
		return;
	}
	l->shown++;
	if (kind == LDR_NMI_DIAG)
		bh_logf("xnu: cpu %d: diagnostic NMI: it was at %s %#lx", cpu, mode, where & ~1UL);
	else
		bh_logf("xnu: cpu %d: Linux's NMI, forwarded (it was at %s %#lx)", cpu, mode, where & ~1UL);
}

/* At the stop, every CPU ended: what is still counted, and a fresh start for the next run. */
void ldr_nmi_flush(void)
{
	int cpu, kind;

	for (cpu = 0; cpu < BERINGIA_MAX_CPUS; cpu++)
		for (kind = 0; kind < LDR_NMI_KINDS; kind++) {
			ldr_nmi_flush_one(cpu, kind);
			ldr_nmi_log[cpu][kind].since = 0;
		}
}

/*
 * BERINGIA_CALL_FORWARD_IRQ. The vector is in service in this CPU's local APIC until Linux's handler sends its EOI, so
 * it goes to Linux even when the host call then ends the run (ADR 0003). Before, a CPU's first host call after XNU's
 * halt returned BH_ABORT at once: when that call forwarded an IPI vector, its Linux CPU never took another interrupt
 * (run 20261201-061639: its CPU thread fell asleep in Linux and was never woken, a TLB flush to it never completed,
 * and the RCU stall that followed reset the VM). Vector 2 is an NMI, and two kinds are beringia_host.ko's, not Linux's:
 * the one it sends to recall a CPU that did not stop (bh_cpu_claim_recall_nmi) ends the run on this CPU; a diagnostic
 * one from its run-time watch (bh_cpu_claim_diag_nmi) says where XNU was, and XNU goes on while the run does. After
 * XNU's halt it ends the run on this CPU too, as every host call then does: a CPU that spins with interrupts off after
 * the halt (waiting for a spin lock that a CPU which left at a host call still held) makes no other host call, and the
 * stop's recall comes only with rmmod, after Linux's RCU stall detector has panicked WSL (run 20261213-200519: cpu 5 in
 * _hw_lock_lock_contended from the halt on, three diagnostic NMIs in and out, the panic 21 s after the halt;
 * tests/host/halt-spin-check.sh). The recall's is claimed first (host.h). Any other NMI is Linux's (a backtrace request): logged with where XNU was (ldr_nmi_line), then
 * handed to Linux.
 */
static long ldr_forward(int cpu, unsigned long vec, unsigned long where)
{
	int halted = READ_ONCE(ldr.halted);
	const char *mode = (where & 1) ? "user" : "kernel";

	if (vec == LDR_NMI_VECTOR && bh_cpu_claim_recall_nmi(cpu)) {
		bh_logf("xnu: cpu %d recalled by the host's NMI (it was at %s %#lx)", cpu, mode, where & ~1UL);
		return BH_ABORT;
	}
	if (vec == LDR_NMI_VECTOR && bh_cpu_claim_diag_nmi(cpu)) {
		ldr_nmi_line(cpu, LDR_NMI_DIAG, where);
		if (halted)
			return ldr_after_halt(cpu, BERINGIA_CALL_FORWARD_IRQ);
		return bh_stop_requested(cpu) ? BH_ABORT : 0;
	}
	if (vec == LDR_NMI_VECTOR)
		ldr_nmi_line(cpu, LDR_NMI_LINUX, where);
	if (halted && cpu == READ_ONCE(debug_halt_drop) && !xchg(&halt_dropped, 1)) {
		bh_logf("xnu: debug: cpu %d drops vector %lu without forwarding it (debug_halt_drop)", cpu, vec);
		return BH_ABORT;
	}
	fwd_count++;
	if (fwd_count % 100 == 0 || fwd_count <= 5)
		bh_logf("xnu: forwarded %lu irqs (vec %lu; cpu %d was at %s %#lx)", fwd_count, vec, cpu, mode,
			where & ~1UL);
	/*
	 * Run Linux's handler as if it had interrupted an ordinary preemptible kernel thread (preemption is only off for
	 * the world switch): a CPU that stays busy in the foreign world then still reports RCU quiescent states from its
	 * tick (rcu_preempt: preempt count 0 at the tick), instead of stalling RCU, which panics the WSL kernel after 21 s.
	 * Interrupts stay off, so preempt_enable() cannot schedule here; scheduling waits for bh_yield below.
	 */
	preempt_enable();
	bh_reinject_irq(vec);
	preempt_disable();
	if (halted)
		return ldr_after_halt(cpu, BERINGIA_CALL_FORWARD_IRQ);	/* now that Linux has had its interrupt */
	/* after Linux's handler, so the vector is not left in service; not in XNU's NMI handler, where NMIs stay blocked
	 * and neither the watch's nor the recall's would get in; never on a CPU asked to stop, which must leave at this
	 * host call */
	if (cpu == READ_ONCE(debug_wedge) && vec != LDR_NMI_VECTOR && !bh_stop_requested(cpu) && !xchg(&wedge_spun, 1)) {
		bh_logf("xnu: debug: cpu %d spins in the foreign world with interrupts off while running (debug_wedge)", cpu);
		return BH_DEBUG_SPIN;
	}
	/* and give Linux the CPU when it wants it (other tasks bound to it), as any CPU-bound kthread would */
	if (need_resched())
		bh_yield();
	return bh_stop_requested(cpu) ? BH_ABORT : 0;
}

/* Host calls enter with preemption and interrupts off. Positional file I/O may sleep, so run just that section as
 * ordinary Linux kernel-thread context and restore the world-switch invariant before returning. */
static void block_io_enter(void)
{
	preempt_enable();
	local_irq_enable();
	mutex_lock(&block_io_lock);
}

static void block_io_leave(void)
{
	mutex_unlock(&block_io_lock);
	local_irq_disable();
	preempt_disable();
}

static long ldr_block_info(unsigned long a1)
{
	struct beringia_block_info *info = bh_phys(a1, sizeof(*info));
	unsigned int unit;

	if (!info)
		return -EFAULT;
	unit = info->unit;
	memset(info, 0, sizeof(*info));
	info->unit = unit;
	info->block_size = BERINGIA_BLOCK_SIZE;
	if (unit == 0 && ldr.disk_file) {
		info->size = ldr.disk_size;
		info->read_only = ldr.disk_read_only;
	}
	return 0;
}

/* The request's result word, the only field the host writes back into XNU's copy. */
static long ldr_block_result(struct beringia_block_req *shared, long long result)
{
	WRITE_ONCE(shared->result, result);
	return 0;
}

/* BERINGIA_CALL_INPUT_READ: queued keyboard/pointer records into the kext's request page */
static_assert(sizeof(struct beringia_input_event) == sizeof(struct bh_input_event), "input record layout");
static_assert(offsetof(struct beringia_input_event, timestamp) == offsetof(struct bh_input_event, timestamp),
	      "input record layout");

static long ldr_input_read(unsigned long a1)
{
	struct beringia_input_req *req = bh_phys(a1, sizeof(*req));
	unsigned int max;

	if (!req)
		return -EFAULT;
	max = min_t(unsigned int, READ_ONCE(req->max), BERINGIA_INPUT_MAX_BATCH);
	req->count = bh_input_read((struct bh_input_event *)req->ev, max, &req->dropped);
	return 0;
}

/* BERINGIA_CALL_NET_SEND / _NET_RECV: one frame through beringia0, the buffer validated as one physical range */
static long ldr_net(unsigned long nr, unsigned long a1, unsigned long a2)
{
	void *buf;

	if (a2 == 0 || a2 > 4096)
		return -EINVAL;
	buf = bh_phys(a1, a2);
	if (!buf)
		return -EFAULT;
	if (nr == BERINGIA_CALL_NET_SEND)
		return a2 > BERINGIA_NET_FRAME_MAX ? -EMSGSIZE : bh_net_send(buf, a2);
	return bh_net_recv(buf, a2);
}

/* BERINGIA_CALL_AUDIO_WRITE: sound for Linux to play, whole frames, at most a page and within one; (0, 0): the stream
 * stopped or starts again (and the sound driver's probe) */
static long ldr_audio(unsigned long a1, unsigned long a2)
{
	void *buf;

	if (a1 == 0 && a2 == 0)
		return bh_audio_write(NULL, 0);
	if (!a2 || a2 > 4096 || (a1 & 4095) + a2 > 4096 || a2 % BERINGIA_AUDIO_FRAME_BYTES)
		return -EINVAL;
	buf = bh_phys(a1, a2);
	if (!buf)
		return -EFAULT;
	return bh_audio_write(buf, a2);
}

/* BERINGIA_CALL_CHAN_WRITE / _CHAN_READ: the console channel, at most a page and within one; WRITE(0, 0) is a reset */
static long ldr_chan(unsigned long nr, unsigned long a1, unsigned long a2)
{
	void *buf;

	if (nr == BERINGIA_CALL_CHAN_WRITE && a1 == 0 && a2 == 0)
		return bh_chan_write(NULL, 0);
	if (a2 > 4096 || (a1 & 4095) + a2 > 4096)
		return -EINVAL;
	buf = bh_phys(a1, a2 ? a2 : 1);         /* a READ of 0 bytes is BeringiaChannel's probe */
	if (!buf)
		return -EFAULT;
	if (nr == BERINGIA_CALL_CHAN_WRITE)
		return a2 ? bh_chan_write(buf, a2) : 0;
	return bh_chan_read(buf, a2);
}

/* BERINGIA_CALL_GPU_OPEN: a remote Metal device's ring (ADR 0008, stage 1), which native/linux/host/gpu.c checks and registers; the
 * id and the status go back into the kext's request */
static long ldr_gpu_open(unsigned long a1)
{
	struct beringia_gpu_open *req = bh_phys(a1, sizeof(*req));
	unsigned int id = 0;
	long ret;

	if (!req)
		return -EFAULT;
	ret = bh_gpu_open(READ_ONCE(req->ring_pa), READ_ONCE(req->ring_size), READ_ONCE(req->flags),
			  READ_ONCE(req->state_pa), &id);
	WRITE_ONCE(req->id, ret ? 0 : id);
	WRITE_ONCE(req->status, (int)ret);
	return ret;
}

/* BERINGIA_CALL_FS_OPEN / _KICK / _CLOSE: BeringiaFS's ring (ADR 0010), which must lie in one of XNU's RAM ranges */
static_assert(sizeof(struct beringia_gpu_ring_hdr) == sizeof(struct bh_ring_hdr), "ring header layout");
static_assert(offsetof(struct beringia_gpu_ring_hdr, rx_tail) == offsetof(struct bh_ring_hdr, rx_tail),
	      "ring header layout");
static_assert(offsetof(struct beringia_gpu_ring_hdr, host_sleeping) == offsetof(struct bh_ring_hdr, host_sleeping),
	      "ring header layout");

static long ldr_fs(unsigned long nr, unsigned long a1)
{
	struct beringia_fs_open *o;
	unsigned int id = 0;
	void *ring;
	long r;

	if (nr == BERINGIA_CALL_FS_KICK)
		return bh_fs_kick(a1);
	if (nr == BERINGIA_CALL_FS_CLOSE)
		return bh_fs_close(a1);
	o = bh_phys(a1, sizeof(*o));
	if (!o)
		return -EFAULT;
	if ((o->ring_pa & 4095) || o->ring_size < 4096 + 2 * (64u << 10) || o->ring_size > 4096 + 2 * (4u << 20))
		r = -EINVAL;
	else if (!(ring = bh_phys(o->ring_pa, o->ring_size)))
		r = -EFAULT;
	else
		r = bh_fs_open(ring, o->ring_size, &id);
	o->id = id;
	o->status = (int)r;
	return r;
}

static long ldr_block_rw(unsigned long a1)
{
	struct beringia_block_req *shared = bh_phys(a1, sizeof(*shared));
	struct beringia_block_req req;
	struct bh_disk_seg segment[BERINGIA_BLOCK_MAX_SEGS];
	u64 total = 0;
	long long done;
	unsigned int i;
	long error = 0;

	if (!shared)
		return -EFAULT;
	/*
	 * One copy, then only the copy: the request lives in XNU's memory, and with more than one hosted CPU another one
	 * could change it between the checks below and the I/O (a larger nseg or len, a NULL segment made non-empty).
	 */
	memcpy(&req, shared, sizeof(req));
	barrier();
	if (req.unit != 0 || !ldr.disk_file)
		return ldr_block_result(shared, -ENODEV);
	if (req.write == BERINGIA_BLOCK_FLUSH) {
		if (req.nseg != 0)
			return ldr_block_result(shared, -EINVAL);
		/* After every write that completed before it (the lock orders it after a concurrent one), to stable
		 * storage: the disk reports a write cache, so APFS relies on this for its checkpoints. */
		block_io_enter();
		error = bh_disk_sync(ldr.disk_file);
		block_io_leave();
		return ldr_block_result(shared, error);
	}
	if (req.write == BERINGIA_BLOCK_UNMAP) {
		if (req.nseg > BERINGIA_BLOCK_MAX_SEGS)
			return ldr_block_result(shared, -EINVAL);
		if (ldr.disk_read_only)
			return ldr_block_result(shared, -EROFS);
		/* every extent inside the disk and whole blocks before any is given back */
		for (i = 0; i < req.nseg; i++) {
			u64 at = req.seg[i].pa, len = req.seg[i].len;

			if (at > ldr.disk_size || len > ldr.disk_size - at ||
			    (at | len) % BERINGIA_BLOCK_SIZE)
				return ldr_block_result(shared, -EINVAL);
		}
		block_io_enter();
		for (i = 0; i < req.nseg && !error; i++)
			error = bh_disk_discard(ldr.disk_file, req.seg[i].pa, req.seg[i].len);
		block_io_leave();
		return ldr_block_result(shared, error);
	}
	if (req.write != BERINGIA_BLOCK_READ && req.write != BERINGIA_BLOCK_WRITE)
		return ldr_block_result(shared, -EINVAL);
	if (req.nseg > BERINGIA_BLOCK_MAX_SEGS)
		return ldr_block_result(shared, -EINVAL);
	if (req.write == BERINGIA_BLOCK_WRITE && ldr.disk_read_only)
		return ldr_block_result(shared, -EROFS);
	if (req.offset > ldr.disk_size)
		return ldr_block_result(shared, -EINVAL);

	/* Validate the entire request before a write can have a partial side effect. */
	for (i = 0; i < req.nseg; i++) {
		u64 len = req.seg[i].len;

		segment[i].buf = NULL;
		segment[i].len = 0;
		if (!len)
			continue;
		if (total > ldr.disk_size - req.offset ||
		    len > ldr.disk_size - req.offset - total ||
		    req.seg[i].pa + len < req.seg[i].pa)
			return ldr_block_result(shared, -EINVAL);
		segment[i].buf = bh_phys(req.seg[i].pa, len);
		if (!segment[i].buf)
			return ldr_block_result(shared, -EFAULT);
		segment[i].len = len;
		total += len;
	}

	/* The whole request in one call: the host moves it past Linux's page cache, through its own buffer. */
	block_io_enter();
	done = bh_disk_rw(ldr.disk_file, req.write == BERINGIA_BLOCK_WRITE, segment, req.nseg, req.offset);
	block_io_leave();
	return ldr_block_result(shared, done);
}

static void ldr_timer_fire(int cpu)
{
	static unsigned long fire_count;

	/*
	 * Nothing is armed any more: the TSC-deadline MSR also reads 0 once its timer fired, and XNU's lazy timer (hosted
	 * patch 0064, beringia_lazytimer) sends a deadline only when it is earlier than the armed one or none is armed.
	 * Cleared before the pending bit, so an XNU that sees the bit sees nothing armed.
	 */
	WRITE_ONCE(ldr.shared->cpu[cpu].timer_deadline, 0);
	/* atomic: XNU takes the word with __atomic_fetch_and, other CPUs set IPI bits concurrently */
	__atomic_fetch_or(&ldr.shared->cpu[cpu].pending, BERINGIA_PENDING_TIMER, __ATOMIC_SEQ_CST);
	if (++fire_count <= 10)
		bh_logf("xnu: host timer fire %lu cpu %d", fire_count, cpu);
}

/* per hosted CPU: only that CPU's thread runs its host calls (static, not on the stack: 2 KiB each) */
static char console_buf[BERINGIA_MAX_CPUS][sizeof(((struct beringia_cpu_shared *)0)->console) + 1];
static char console_full[BERINGIA_MAX_CPUS][sizeof(console_buf[0]) + 16];

static void console_line(int cpu, unsigned long len, const char *prefix)
{
	char *buf = console_buf[cpu];

	len = min_t(unsigned long, len, sizeof(console_buf[0]) - 1);
	memcpy(buf, ldr.shared->cpu[cpu].console, len);
	buf[len] = 0;
	snprintf(console_full[cpu], sizeof(console_full[0]), "%s%d: %s", prefix, cpu, buf);
	bh_console(console_full[cpu]);
}

static long ldr_hostcall_body(int cpu, unsigned long nr, unsigned long a1, unsigned long a2);

/* With stats_timing (cpustats.c) the time each host call spends here, in Linux, by kind. */
long ldr_hostcall(int cpu, unsigned long nr, unsigned long a1, unsigned long a2)
{
	u64 t0;
	long r;

	if (!ldr_stats_timing())
		return ldr_hostcall_body(cpu, nr, a1, a2);
	t0 = rdtsc();
	r = ldr_hostcall_body(cpu, nr, a1, a2);
	ldr_stats_time(cpu, nr, rdtsc() - t0);
	return r;
}

static long ldr_hostcall_body(int cpu, unsigned long nr, unsigned long a1, unsigned long a2)
{
	static unsigned long hc_count;

	if (++hc_count <= 40)
		bh_logf("xnu: hc %lu nr=%#lx", hc_count, nr);
	ldr_stats_call(cpu, nr, a1);
	if (nr == BERINGIA_CALL_FORWARD_IRQ)
		return ldr_forward(cpu, a1, a2);	/* also after the halt: Linux must have its interrupt */
	if (READ_ONCE(ldr.halted))
		return ldr_after_halt(cpu, nr);	/* the run ended: unwind every CPU that still calls in */
	/*
	 * The host is ending the run (rmmod): every host call ends it on this CPU, so that a CPU that still makes host
	 * calls is never left running (the host recalls only a CPU that makes none), and none starts another CPU. A
	 * panic's message still reaches the log.
	 */
	if (bh_stop_requested(cpu) && nr != BERINGIA_CALL_PANIC)
		return BH_ABORT;
	/*
	 * ABI 5: the kernel wrote its header version before its first host call. One that has device_events gets the
	 * host's device events (native/linux/host/event.c) on CPU 0; an older one ends before that word, and its kexts poll.
	 */
	if (unlikely(!READ_ONCE(ldr.events_attached)) && ldr.shared && ldr.shared->kernel_abi >= 5) {
		WRITE_ONCE(ldr.events_attached, 1);
		bh_device_events_attach(&ldr.shared->device_events, &ldr.shared->cpu[0].pending, BERINGIA_PENDING_DEVICE, 0);
		bh_logf("xnu: kernel ABI %u: device events on CPU 0", ldr.shared->kernel_abi);
	}
	switch (nr) {
	case BERINGIA_CALL_CONSOLE:
		if (a1 < BERINGIA_MAX_CPUS)
			console_line(a1, a2, "xnu");
		return 0;
	case BERINGIA_CALL_PANIC:
		if (a1 < BERINGIA_MAX_CPUS)
			console_line(a1, a2, "XNU PANIC on cpu ");
		WRITE_ONCE(ldr.halted, 1);      /* the run is over: stop.sh must not wait for an orderly shutdown */
		return BH_ABORT;
	case BERINGIA_CALL_HALT:
		WRITE_ONCE(ldr.halted, 1);
		bh_logf("xnu: halt (%lu): the run ended itself", a1);
		return ldr_after_halt(cpu, nr);
	case BERINGIA_CALL_MARK:
		bh_logf("xnu: mark %lu %#lx", a1, a2);
		return 0;
	case BERINGIA_CALL_SET_TIMER:
		tmr_count++;
		if (tmr_count <= 5 || tmr_count % 100 == 0)
			bh_logf("xnu: set_timer %lu (deadline %#lx)", tmr_count, a1);
		ldr.shared->cpu[cpu].timer_deadline = a1;
		bh_timer_set(cpu, a1, ldr_timer_fire);
		return 0;
	case BERINGIA_CALL_IDLE: {
		static unsigned long idle_count;
		u64 t0;

		if (++idle_count <= 10 || idle_count % 1000 == 0)
			bh_logf("xnu: idle %lu (deadline %#lx, pending %#x)", idle_count, a1, ldr.shared->cpu[cpu].pending);
		t0 = rdtsc();
		bh_idle(cpu, a1, &ldr.shared->cpu[cpu].pending);
		ldr_stats_idle(cpu, rdtsc() - t0);
		if (idle_count <= 10)
			bh_logf("xnu: idle return %lu (pending %#x)", idle_count, ldr.shared->cpu[cpu].pending);
		return bh_stop_requested(cpu) ? BH_ABORT : 0;
	}
	case BERINGIA_CALL_IPI:
		if (a1 < BERINGIA_MAX_CPUS)
			bh_kick(a1);
		return 0;
	case BERINGIA_CALL_CPU_START: {
		struct beringia_cpu_start *s = bh_phys(a2, sizeof(*s));
		struct bh_world_start st;
		int lcpu;
		long ret;

		if (!s)
			return -EFAULT;
		if (a1 == 0 || a1 >= (unsigned long)ldr.ncpus)
			return -EINVAL;         /* CPU 0 already runs; the rest must be < ncpus */
		lcpu = ldr.linux_cpu + (int)a1;
		if (!cpu_online(lcpu))
			return -EINVAL;
		st.cr3 = s->cr3;
		st.rip = s->entry;
		st.rsp = s->stack & ~15ULL;
		st.rdi = s->arg;
		st.rsi = 0;
		bh_logf("xnu: start cpu %lu on linux cpu %d (entry %#llx, cr3 %#llx)", a1, lcpu, st.rip, st.cr3);
		/*
		 * Creating the CPU's thread sleeps (kthread_create waits for kthreadd), so do it as ordinary kernel-thread
		 * context, as block I/O does, and restore the world-switch invariant (interrupts and preemption off) before
		 * returning: sleeping with them off is a scheduler bug, and the scheduler would come back with interrupts on.
		 */
		preempt_enable();
		local_irq_enable();
		ret = bh_cpu_start((int)a1, lcpu, &st, ldr_hostcall);
		local_irq_disable();
		preempt_disable();
		return ret;
	}
	case BERINGIA_CALL_YIELD:
		bh_yield();
		return bh_stop_requested(cpu) ? BH_ABORT : 0;
	case BERINGIA_CALL_WALLCLOCK: {
		bh_u64 *t = bh_phys(a1, 16);

		if (!t)
			return -EFAULT;
		bh_wallclock(&t[0], &t[1]);
		return 0;
	}
	case BERINGIA_CALL_RANDOM: {
		void *p = bh_phys(a1, a2);

		if (!p || a2 > 4096)
			return -EFAULT;
		bh_random(p, a2);
		return 0;
	}
	case BERINGIA_CALL_BLOCK_INFO:
		return ldr_block_info(a1);
	case BERINGIA_CALL_BLOCK_RW:
		return ldr_block_rw(a1);
	case BERINGIA_CALL_INPUT_READ:
		return ldr_input_read(a1);
	case BERINGIA_CALL_NET_SEND:
	case BERINGIA_CALL_NET_RECV:
		return ldr_net(nr, a1, a2);
	case BERINGIA_CALL_GPU_OPEN:
		return ldr_gpu_open(a1);
	case BERINGIA_CALL_GPU_KICK:
		return a1 > UINT_MAX ? -EINVAL : bh_gpu_kick(a1);
	case BERINGIA_CALL_GPU_CLOSE:
		return a1 > UINT_MAX ? -EINVAL : bh_gpu_close(a1);
	case BERINGIA_CALL_CHAN_WRITE:
	case BERINGIA_CALL_CHAN_READ:
		return ldr_chan(nr, a1, a2);
	case BERINGIA_CALL_AUDIO_WRITE:
		return ldr_audio(a1, a2);
	case BERINGIA_CALL_FS_OPEN:
	case BERINGIA_CALL_FS_KICK:
	case BERINGIA_CALL_FS_CLOSE:
		return ldr_fs(nr, a1);
	case BH_HC_TRAP:
		bh_logf("xnu: exception %lu at %#lx before XNU had its own IDT", a1, a2);
		return BH_ABORT;
	default:
		bh_logf("xnu: unknown host call %lu (%#lx, %#lx)", nr, a1, a2);
		return -ENOSYS;
	}
}
