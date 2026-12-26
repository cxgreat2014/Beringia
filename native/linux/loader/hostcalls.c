// SPDX-License-Identifier: APSL-2.0
/*
 * Host calls from hosted XNU (enum beringia_call, native/include/beringia/abi.h).
 * Per-instance via bh_inst_priv(inst) (ADR 0019).
 */
#include <linux/string.h>
#include <linux/errno.h>
#include <linux/kernel.h>
#include <linux/interrupt.h>
#include <linux/mutex.h>
#include <linux/slab.h>
#include <linux/preempt.h>
#include <linux/sched.h>
#include <linux/cpumask.h>
#include <linux/moduleparam.h>
#include <linux/delay.h>
#include <asm/tsc.h>
#include "loader.h"

#define BH_HC_TRAP     0xfff0
#define LDR_NMI_VECTOR 2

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
MODULE_PARM_DESC(debug_wedge, "debug: this hosted CPU spins in XNU with interrupts off from its next forwarded interrupt on (-1: none)");

static long ldr_after_halt(struct ldr *l, int cpu, unsigned long nr)
{
	if (nr == BH_DEBUG_SPIN_CALL_NR) {
		if (!bh_stop_requested(l->inst, cpu)) {
			l->halt_loop_calls++;
			return 0;
		}
		bh_logf(l->inst, "xnu: debug: cpu %d leaves its host-call loop at the stop, after %lu calls",
			cpu, l->halt_loop_calls);
		return BH_ABORT;
	}
	if (cpu == READ_ONCE(debug_halt_spin) && !xchg(&l->halt_spun, 1)) {
		bh_logf(l->inst, "xnu: debug: cpu %d spins in the foreign world with interrupts off (debug_halt_spin)", cpu);
		return BH_DEBUG_SPIN;
	}
	if (cpu == READ_ONCE(debug_halt_block) && !xchg(&l->halt_blocked, 1)) {
		bh_logf(l->inst, "xnu: debug: cpu %d sleeps 15 s in a host call (debug_halt_block)", cpu);
		preempt_enable();
		local_irq_enable();
		msleep(15000);
		local_irq_disable();
		preempt_disable();
		bh_logf(l->inst, "xnu: debug: cpu %d wakes from its 15 s host call", cpu);
		return BH_ABORT;
	}
	if (cpu == READ_ONCE(debug_halt_calls) && !xchg(&l->halt_looped, 1)) {
		bh_logf(l->inst, "xnu: debug: cpu %d makes host calls in a loop with interrupts off (debug_halt_calls)", cpu);
		return BH_DEBUG_SPIN_CALLS;
	}
	if (cpu == READ_ONCE(debug_halt_drop) && !READ_ONCE(l->halt_dropped))
		return BH_DEBUG_SPIN_IRQ;
	return BH_ABORT;
}

#define LDR_NMI_LINES 3
enum { LDR_NMI_DIAG = 0, LDR_NMI_LINUX = 1 };

static void ldr_nmi_flush_one(struct ldr *l, int cpu, int kind)
{
	struct ldr_nmi_log *nl = &l->nmi_log[cpu][kind];
	u64 ms = (rdtsc() - nl->last_tsc) / max_t(u64, bh_tsc_hz() / 1000, 1);

	if (!nl->hidden)
		return;
	bh_logf(l->inst, "xnu: cpu %d: %lu more %s in one second were not printed; the last, %llu ms ago, was at %s %#lx",
		cpu, nl->hidden, kind == LDR_NMI_DIAG ? "diagnostic NMIs" : "NMIs of Linux's forwarded", ms,
		(nl->last & 1) ? "user" : "kernel", nl->last & ~1UL);
	nl->hidden = 0;
}

static void ldr_nmi_line(struct ldr *l, int cpu, int kind, unsigned long where)
{
	const char *mode = (where & 1) ? "user" : "kernel";
	struct ldr_nmi_log *nl;
	u64 now = rdtsc();

	if (cpu < 0 || cpu >= BERINGIA_MAX_CPUS)
		return;
	nl = &l->nmi_log[cpu][kind];
	if (!nl->since || now - nl->since >= bh_tsc_hz()) {
		ldr_nmi_flush_one(l, cpu, kind);
		nl->since = now;
		nl->shown = 0;
	}
	if (nl->shown >= LDR_NMI_LINES) {
		nl->hidden++;
		nl->last = where;
		nl->last_tsc = now;
		return;
	}
	nl->shown++;
	if (kind == LDR_NMI_DIAG)
		bh_logf(l->inst, "xnu: cpu %d: diagnostic NMI: it was at %s %#lx", cpu, mode, where & ~1UL);
	else
		bh_logf(l->inst, "xnu: cpu %d: Linux's NMI, forwarded (it was at %s %#lx)", cpu, mode, where & ~1UL);
}

void ldr_nmi_flush(struct ldr *l)
{
	int cpu, kind;

	for (cpu = 0; cpu < BERINGIA_MAX_CPUS; cpu++)
		for (kind = 0; kind < LDR_NMI_KINDS; kind++) {
			ldr_nmi_flush_one(l, cpu, kind);
			l->nmi_log[cpu][kind].since = 0;
		}
}

static long ldr_forward(struct ldr *l, int cpu, unsigned long vec, unsigned long where)
{
	int halted = READ_ONCE(l->halted);
	const char *mode = (where & 1) ? "user" : "kernel";

	if (vec == LDR_NMI_VECTOR && bh_cpu_claim_recall_nmi(l->inst, cpu)) {
		bh_logf(l->inst, "xnu: cpu %d recalled by the host's NMI (it was at %s %#lx)", cpu, mode, where & ~1UL);
		return BH_ABORT;
	}
	if (vec == LDR_NMI_VECTOR && bh_cpu_claim_diag_nmi(l->inst, cpu)) {
		ldr_nmi_line(l, cpu, LDR_NMI_DIAG, where);
		if (halted)
			return ldr_after_halt(l, cpu, BERINGIA_CALL_FORWARD_IRQ);
		return bh_stop_requested(l->inst, cpu) ? BH_ABORT : 0;
	}
	if (vec == LDR_NMI_VECTOR)
		ldr_nmi_line(l, cpu, LDR_NMI_LINUX, where);
	if (halted && cpu == READ_ONCE(debug_halt_drop) && !xchg(&l->halt_dropped, 1)) {
		bh_logf(l->inst, "xnu: debug: cpu %d drops vector %lu without forwarding it (debug_halt_drop)", cpu, vec);
		return BH_ABORT;
	}
	l->fwd_count++;
	if (l->fwd_count % 100 == 0 || l->fwd_count <= 5)
		bh_logf(l->inst, "xnu: forwarded %lu irqs (vec %lu; cpu %d was at %s %#lx)",
			l->fwd_count, vec, cpu, mode, where & ~1UL);
	preempt_enable();
	bh_reinject_irq(vec);
	preempt_disable();
	if (halted)
		return ldr_after_halt(l, cpu, BERINGIA_CALL_FORWARD_IRQ);
	if (cpu == READ_ONCE(debug_wedge) && vec != LDR_NMI_VECTOR && !bh_stop_requested(l->inst, cpu) &&
	    !xchg(&l->wedge_spun, 1)) {
		bh_logf(l->inst, "xnu: debug: cpu %d spins in the foreign world with interrupts off while running (debug_wedge)", cpu);
		return BH_DEBUG_SPIN;
	}
	if (need_resched())
		bh_yield();
	return bh_stop_requested(l->inst, cpu) ? BH_ABORT : 0;
}

static void block_io_enter(struct ldr *l)
{
	preempt_enable();
	local_irq_enable();
	mutex_lock(&l->block_io_lock);
}

static void block_io_leave(struct ldr *l)
{
	mutex_unlock(&l->block_io_lock);
	local_irq_disable();
	preempt_disable();
}

static long ldr_block_info(struct ldr *l, unsigned long a1)
{
	struct beringia_block_info *info = bh_phys(l->inst, a1, sizeof(*info));
	unsigned int unit;

	if (!info)
		return -EFAULT;
	unit = info->unit;
	memset(info, 0, sizeof(*info));
	info->unit = unit;
	info->block_size = BERINGIA_BLOCK_SIZE;
	if (unit == 0 && l->disk_file) {
		info->size = l->disk_size;
		info->read_only = l->disk_read_only;
	}
	return 0;
}

static long ldr_block_result(struct beringia_block_req *shared, long long result)
{
	WRITE_ONCE(shared->result, result);
	return 0;
}

static_assert(sizeof(struct beringia_input_event) == sizeof(struct bh_input_event), "input record layout");
static_assert(offsetof(struct beringia_input_event, timestamp) == offsetof(struct bh_input_event, timestamp),
	      "input record layout");

static long ldr_input_read(struct ldr *l, unsigned long a1)
{
	struct beringia_input_req *req = bh_phys(l->inst, a1, sizeof(*req));
	unsigned int max;

	if (!req)
		return -EFAULT;
	max = min_t(unsigned int, READ_ONCE(req->max), BERINGIA_INPUT_MAX_BATCH);
	req->count = bh_input_read(l->inst, (struct bh_input_event *)req->ev, max, &req->dropped);
	return 0;
}

static long ldr_net(struct ldr *l, unsigned long nr, unsigned long a1, unsigned long a2)
{
	void *buf;

	if (a2 == 0 || a2 > 4096)
		return -EINVAL;
	buf = bh_phys(l->inst, a1, a2);
	if (!buf)
		return -EFAULT;
	if (nr == BERINGIA_CALL_NET_SEND)
		return a2 > BERINGIA_NET_FRAME_MAX ? -EMSGSIZE : bh_net_send(l->inst, buf, a2);
	return bh_net_recv(l->inst, buf, a2);
}

static long ldr_audio(struct ldr *l, unsigned long a1, unsigned long a2)
{
	void *buf;

	if (a1 == 0 && a2 == 0)
		return bh_audio_write(l->inst, NULL, 0);
	if (!a2 || a2 > 4096 || (a1 & 4095) + a2 > 4096 || a2 % BERINGIA_AUDIO_FRAME_BYTES)
		return -EINVAL;
	buf = bh_phys(l->inst, a1, a2);
	if (!buf)
		return -EFAULT;
	return bh_audio_write(l->inst, buf, a2);
}

static long ldr_audio_read(struct ldr *l, unsigned long a1, unsigned long a2)
{
	void *buf;

	if (a1 == 0 && a2 <= 1)
		return bh_audio_read(l->inst, NULL, a2);
	if (!a2 || a2 > 4096 || (a1 & 4095) + a2 > 4096 || a2 % BERINGIA_AUDIO_FRAME_BYTES)
		return -EINVAL;
	buf = bh_phys(l->inst, a1, a2);
	if (!buf)
		return -EFAULT;
	return bh_audio_read(l->inst, buf, a2);
}

static long ldr_chan(struct ldr *l, unsigned long nr, unsigned long a1, unsigned long a2)
{
	void *buf;

	if (nr == BERINGIA_CALL_CHAN_WRITE && a1 == 0 && a2 == 0)
		return bh_chan_write(l->inst, NULL, 0);
	if (a2 > 4096 || (a1 & 4095) + a2 > 4096)
		return -EINVAL;
	buf = bh_phys(l->inst, a1, a2 ? a2 : 1);
	if (!buf)
		return -EFAULT;
	if (nr == BERINGIA_CALL_CHAN_WRITE)
		return a2 ? bh_chan_write(l->inst, buf, a2) : 0;
	return bh_chan_read(l->inst, buf, a2);
}

static long ldr_gpu_open(struct ldr *l, unsigned long a1)
{
	struct beringia_gpu_open *req = bh_phys(l->inst, a1, sizeof(*req));
	unsigned int id = 0;
	long ret;

	if (!req)
		return -EFAULT;
	ret = bh_gpu_open(l->inst, READ_ONCE(req->ring_pa), READ_ONCE(req->ring_size), READ_ONCE(req->flags),
			  READ_ONCE(req->state_pa), &id);
	WRITE_ONCE(req->id, ret ? 0 : id);
	WRITE_ONCE(req->status, (int)ret);
	return ret;
}

static_assert(sizeof(struct beringia_gpu_ring_hdr) == sizeof(struct bh_ring_hdr), "ring header layout");
static_assert(offsetof(struct beringia_gpu_ring_hdr, rx_tail) == offsetof(struct bh_ring_hdr, rx_tail),
	      "ring header layout");
static_assert(offsetof(struct beringia_gpu_ring_hdr, host_sleeping) == offsetof(struct bh_ring_hdr, host_sleeping),
	      "ring header layout");

static long ldr_fs(struct ldr *l, unsigned long nr, unsigned long a1)
{
	struct beringia_fs_open *o;
	unsigned int id = 0;
	void *ring;
	long r;

	if (nr == BERINGIA_CALL_FS_KICK)
		return bh_fs_kick(l->inst, a1);
	if (nr == BERINGIA_CALL_FS_CLOSE)
		return bh_fs_close(l->inst, a1);
	o = bh_phys(l->inst, a1, sizeof(*o));
	if (!o)
		return -EFAULT;
	if ((o->ring_pa & 4095) || o->ring_size < 4096 + 2 * (64u << 10) || o->ring_size > 4096 + 2 * (4u << 20))
		r = -EINVAL;
	else if (!(ring = bh_phys(l->inst, o->ring_pa, o->ring_size)))
		r = -EFAULT;
	else
		r = bh_fs_open(l->inst, ring, o->ring_size, &id);
	o->id = id;
	o->status = (int)r;
	return r;
}

static long ldr_block_rw(struct ldr *l, unsigned long a1)
{
	struct beringia_block_req *shared = bh_phys(l->inst, a1, sizeof(*shared));
	struct beringia_block_req req;
	struct bh_disk_seg segment[BERINGIA_BLOCK_MAX_SEGS];
	u64 total = 0;
	long long done;
	unsigned int i;
	long error = 0;

	if (!shared)
		return -EFAULT;
	memcpy(&req, shared, sizeof(req));
	barrier();
	if (req.unit != 0 || !l->disk_file)
		return ldr_block_result(shared, -ENODEV);
	if (req.write == BERINGIA_BLOCK_FLUSH) {
		if (req.nseg != 0)
			return ldr_block_result(shared, -EINVAL);
		block_io_enter(l);
		error = bh_disk_sync(l->disk_file);
		block_io_leave(l);
		return ldr_block_result(shared, error);
	}
	if (req.write == BERINGIA_BLOCK_UNMAP) {
		if (req.nseg > BERINGIA_BLOCK_MAX_SEGS)
			return ldr_block_result(shared, -EINVAL);
		if (l->disk_read_only)
			return ldr_block_result(shared, -EROFS);
		for (i = 0; i < req.nseg; i++) {
			u64 at = req.seg[i].pa, len = req.seg[i].len;

			if (at > l->disk_size || len > l->disk_size - at ||
			    (at | len) % BERINGIA_BLOCK_SIZE)
				return ldr_block_result(shared, -EINVAL);
		}
		block_io_enter(l);
		for (i = 0; i < req.nseg && !error; i++)
			error = bh_disk_discard(l->disk_file, req.seg[i].pa, req.seg[i].len);
		block_io_leave(l);
		return ldr_block_result(shared, error);
	}
	if (req.write != BERINGIA_BLOCK_READ && req.write != BERINGIA_BLOCK_WRITE)
		return ldr_block_result(shared, -EINVAL);
	if (req.nseg > BERINGIA_BLOCK_MAX_SEGS)
		return ldr_block_result(shared, -EINVAL);
	if (req.write == BERINGIA_BLOCK_WRITE && l->disk_read_only)
		return ldr_block_result(shared, -EROFS);
	if (req.offset > l->disk_size)
		return ldr_block_result(shared, -EINVAL);

	for (i = 0; i < req.nseg; i++) {
		u64 len = req.seg[i].len;

		segment[i].buf = NULL;
		segment[i].len = 0;
		if (!len)
			continue;
		if (total > l->disk_size - req.offset ||
		    len > l->disk_size - req.offset - total ||
		    req.seg[i].pa + len < req.seg[i].pa)
			return ldr_block_result(shared, -EINVAL);
		segment[i].buf = bh_phys(l->inst, req.seg[i].pa, len);
		if (!segment[i].buf)
			return ldr_block_result(shared, -EFAULT);
		segment[i].len = len;
		total += len;
	}

	block_io_enter(l);
	done = bh_disk_rw(l->disk_file, req.write == BERINGIA_BLOCK_WRITE, segment, req.nseg, req.offset);
	block_io_leave(l);
	return ldr_block_result(shared, done);
}

static void ldr_timer_fire(struct bh_instance *inst, int cpu)
{
	struct ldr *l = bh_inst_priv(inst);

	if (!l || !l->shared)
		return;
	WRITE_ONCE(l->shared->cpu[cpu].timer_deadline, 0);
	__atomic_fetch_or(&l->shared->cpu[cpu].pending, BERINGIA_PENDING_TIMER, __ATOMIC_SEQ_CST);
	if (++l->fire_count <= 10)
		bh_logf(inst, "xnu: host timer fire %lu cpu %d", l->fire_count, cpu);
}

static void console_line(struct ldr *l, int cpu, unsigned long len, const char *prefix)
{
	unsigned int n = (unsigned int)min_t(unsigned long, len, sizeof(l->shared->cpu[cpu].console));

	snprintf(l->console_full[cpu], sizeof(l->console_full[0]), "%s%d: %.*s", prefix, cpu, n,
		 l->shared->cpu[cpu].console);
	bh_console(l->inst, l->console_full[cpu]);
}

static long ldr_hostcall_body(struct ldr *l, int cpu, unsigned long nr, unsigned long a1, unsigned long a2);

static long ldr_nvram_write(struct ldr *l, unsigned long a1, unsigned long a2)
{
	void *src, *buf;
	long r;

	if (!l->nvram_file)
		return -ENOSYS;
	if (!a2 || a2 > 16384)
		return -EINVAL;
	src = bh_phys(l->inst, a1, a2);
	if (!src)
		return -EFAULT;
	buf = kmalloc(a2, GFP_ATOMIC);
	if (!buf)
		return -ENOMEM;
	memcpy(buf, src, a2);
	preempt_enable();
	local_irq_enable();
	mutex_lock(&l->nvram_io_lock);
	r = bh_file_rw(l->nvram_file, 1, buf, a2, 0);
	if (r == (long)a2)
		r = bh_file_sync(l->nvram_file);
	else if (r >= 0)
		r = -EIO;
	mutex_unlock(&l->nvram_io_lock);
	local_irq_disable();
	preempt_disable();
	kfree(buf);
	return r;
}

long ldr_hostcall(struct bh_instance *inst, int cpu, unsigned long nr, unsigned long a1, unsigned long a2)
{
	struct ldr *l = bh_inst_priv(inst);
	u64 t0;
	long r;

	if (!l)
		return BH_ABORT;
	if (!ldr_stats_timing())
		return ldr_hostcall_body(l, cpu, nr, a1, a2);
	t0 = rdtsc();
	r = ldr_hostcall_body(l, cpu, nr, a1, a2);
	ldr_stats_time(l, cpu, nr, rdtsc() - t0);
	return r;
}

static long ldr_hostcall_body(struct ldr *l, int cpu, unsigned long nr, unsigned long a1, unsigned long a2)
{
	if (unlikely(READ_ONCE(l->hc_count) < 40)) {
		unsigned long c = ++l->hc_count;
		if (c <= 40)
			bh_logf(l->inst, "xnu: hc %lu nr=%#lx", c, nr);
	}
	ldr_stats_call(l, cpu, nr, a1);
	if (nr == BERINGIA_CALL_FORWARD_IRQ)
		return ldr_forward(l, cpu, a1, a2);
	if (READ_ONCE(l->halted))
		return ldr_after_halt(l, cpu, nr);
	if (bh_stop_requested(l->inst, cpu) && nr != BERINGIA_CALL_PANIC)
		return BH_ABORT;
	if (unlikely(!READ_ONCE(l->events_attached)) && l->shared && l->shared->kernel_abi >= 5) {
		WRITE_ONCE(l->events_attached, 1);
		bh_device_events_attach(l->inst, &l->shared->device_events, &l->shared->cpu[0].pending,
					BERINGIA_PENDING_DEVICE, 0);
		if (l->shared->kernel_abi >= 6)
			bh_set_polling_mask(l->inst, &l->shared->polling_mask);
		bh_logf(l->inst, "xnu: kernel ABI %u: device events on CPU 0%s", l->shared->kernel_abi,
			l->shared->kernel_abi >= 6 ? ", polling mask" : "");
	}
	switch (nr) {
	case BERINGIA_CALL_CONSOLE:
		if (a1 < BERINGIA_MAX_CPUS)
			console_line(l, (int)a1, a2, "xnu");
		return 0;
	case BERINGIA_CALL_PANIC:
		if (a1 < BERINGIA_MAX_CPUS)
			console_line(l, (int)a1, a2, "XNU PANIC on cpu ");
		WRITE_ONCE(l->halt_reason, 2);
		WRITE_ONCE(l->halted, 1);
		return BH_ABORT;
	case BERINGIA_CALL_HALT:
		WRITE_ONCE(l->halt_reason, (unsigned int)a1);
		WRITE_ONCE(l->halted, 1);
		bh_logf(l->inst, "xnu: halt (%lu): the run ended itself", a1);
		return ldr_after_halt(l, cpu, nr);
	case BERINGIA_CALL_MARK:
		bh_logf(l->inst, "xnu: mark %lu %#lx", a1, a2);
		return 0;
	case BERINGIA_CALL_SET_TIMER:
		if (unlikely(READ_ONCE(l->tmr_count) < 5)) {
			unsigned long c = ++l->tmr_count;
			if (c <= 5)
				bh_logf(l->inst, "xnu: set_timer %lu (deadline %#lx)", c, a1);
		}
		l->shared->cpu[cpu].timer_deadline = a1;
		bh_timer_set(l->inst, cpu, a1, ldr_timer_fire);
		return 0;
	case BERINGIA_CALL_IDLE: {
		u64 t0;
		bool log_ret = false;

		if (unlikely(READ_ONCE(l->idle_count) < 10)) {
			unsigned long c = ++l->idle_count;
			if (c <= 10) {
				bh_logf(l->inst, "xnu: idle %lu (deadline %#lx, pending %#x)",
					c, a1, l->shared->cpu[cpu].pending);
				log_ret = true;
			}
		}
		t0 = rdtsc();
		bh_idle(l->inst, cpu, a1, &l->shared->cpu[cpu].pending);
		ldr_stats_idle(l, cpu, rdtsc() - t0);
		if (unlikely(log_ret))
			bh_logf(l->inst, "xnu: idle return (pending %#x)",
				l->shared->cpu[cpu].pending);
		return bh_stop_requested(l->inst, cpu) ? BH_ABORT : 0;
	}
	case BERINGIA_CALL_IPI:
		if (a1 == ~0UL) {
			unsigned long mask = a2;

			while (mask) {
				int t = __builtin_ctzl(mask);

				mask &= mask - 1;
				if (t < BERINGIA_MAX_CPUS)
					bh_kick(l->inst, t);
			}
		} else if (a1 < BERINGIA_MAX_CPUS) {
			bh_kick(l->inst, (int)a1);
		}
		return 0;
	case BERINGIA_CALL_CPU_START: {
		struct beringia_cpu_start *s = bh_phys(l->inst, a2, sizeof(*s));
		struct bh_world_start st;
		int lcpu;
		long ret;

		if (!s)
			return -EFAULT;
		if (a1 == 0 || a1 >= (unsigned long)l->ncpus)
			return -EINVAL;
		lcpu = bh_inst_linux_cpu(l->inst, (int)a1);
		if (lcpu < 0 || !cpu_online(lcpu))
			return -EINVAL;
		st.cr3 = s->cr3;
		st.rip = s->entry;
		st.rsp = s->stack & ~15ULL;
		st.rdi = s->arg;
		st.rsi = 0;
		bh_logf(l->inst, "xnu: start cpu %lu on linux cpu %d (entry %#llx, cr3 %#llx)",
			a1, lcpu, st.rip, st.cr3);
		preempt_enable();
		local_irq_enable();
		ret = bh_cpu_start(l->inst, (int)a1, lcpu, &st, ldr_hostcall);
		local_irq_disable();
		preempt_disable();
		return ret;
	}
	case BERINGIA_CALL_YIELD:
		bh_yield();
		return bh_stop_requested(l->inst, cpu) ? BH_ABORT : 0;
	case BERINGIA_CALL_WALLCLOCK: {
		bh_u64 *t = bh_phys(l->inst, a1, 16);

		if (!t)
			return -EFAULT;
		bh_wallclock(&t[0], &t[1]);
		return 0;
	}
	case BERINGIA_CALL_RANDOM: {
		void *p = bh_phys(l->inst, a1, a2);

		if (!p || a2 > 4096)
			return -EFAULT;
		bh_random(p, a2);
		return 0;
	}
	case BERINGIA_CALL_BLOCK_INFO:
		return ldr_block_info(l, a1);
	case BERINGIA_CALL_BLOCK_RW:
		return ldr_block_rw(l, a1);
	case BERINGIA_CALL_INPUT_READ:
		return ldr_input_read(l, a1);
	case BERINGIA_CALL_NET_SEND:
	case BERINGIA_CALL_NET_RECV:
		return ldr_net(l, nr, a1, a2);
	case BERINGIA_CALL_GPU_OPEN:
		return ldr_gpu_open(l, a1);
	case BERINGIA_CALL_GPU_KICK:
		return a1 > UINT_MAX ? -EINVAL : bh_gpu_kick(l->inst, (unsigned int)a1);
	case BERINGIA_CALL_GPU_CLOSE:
		return a1 > UINT_MAX ? -EINVAL : bh_gpu_close(l->inst, (unsigned int)a1);
	case BERINGIA_CALL_CHAN_WRITE:
	case BERINGIA_CALL_CHAN_READ:
		return ldr_chan(l, nr, a1, a2);
	case BERINGIA_CALL_AUDIO_WRITE:
		return ldr_audio(l, a1, a2);
	case BERINGIA_CALL_AUDIO_READ:
		return ldr_audio_read(l, a1, a2);
	case BERINGIA_CALL_NVRAM_WRITE:
		return ldr_nvram_write(l, a1, a2);
	case BERINGIA_CALL_FS_OPEN:
	case BERINGIA_CALL_FS_KICK:
	case BERINGIA_CALL_FS_CLOSE:
		return ldr_fs(l, nr, a1);
	case BH_HC_TRAP:
		bh_logf(l->inst, "xnu: exception %lu at %#lx before XNU had its own IDT", a1, a2);
		return BH_ABORT;
	default:
		bh_logf(l->inst, "xnu: unknown host call %lu (%#lx, %#lx)", nr, a1, a2);
		return -ENOSYS;
	}
}
