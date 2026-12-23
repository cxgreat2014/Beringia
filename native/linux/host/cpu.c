// SPDX-License-Identifier: GPL-2.0-only
/*
 * Foreign CPUs: global world-slot & exclusive Linux CPU pool, per-CPU threads, idle waits, kicks, one-shot timers,
 * wedge watch, and per-instance stop/recall (docs/architecture.md, docs/adr/0019-dynamic-multi-instance.md).
 *
 * Each active foreign CPU of any instance claims one global world slot (0..BH_MAX_CPUS-1, matching bh_worlds[wslot]
 * in .bss) and one exclusive online Linux CPU. Because bh_cpu_slots[] lives statically in module .bss, the NMI
 * handler never dereferences dynamically allocated instance memory.
 */
#include <linux/kernel.h>
#include <linux/module.h>
#include <linux/kthread.h>
#include <linux/sched.h>
#include <linux/sched/task.h>
#include <linux/hrtimer.h>
#include <linux/timer.h>
#include <linux/spinlock.h>
#include <linux/mutex.h>
#include <linux/completion.h>
#include <linux/delay.h>
#include <linux/smp.h>
#include <linux/atomic.h>
#include <linux/bitmap.h>
#include <linux/rcupdate.h>
#include <linux/jiffies.h>
#include <linux/ktime.h>
#include <linux/slab.h>
#include <asm/tsc.h>
#include <asm/apic.h>
#include <asm/nmi.h>
#include "internal.h"
#include "arch/x86_64/world.h"

struct bh_cpu {
	struct bh_instance *inst;	/* owning instance while slot is claimed, else NULL */
	int guest_cpu;			/* 0..inst->ncpus-1 */
	int wslot;			/* 0..BH_MAX_CPUS-1 */
	struct task_struct *thread;	/* bh_kick reads under rcu_read_lock; stop clears, then waits for RCU */
	struct completion done;
	struct bh_world_start st;
	bh_hostcall_fn fn;
	int linux_cpu;
	int running;
	int prepared;			/* thread created and bound, not woken: CPU_START only wakes it */
	u64 wake_ns;
	int stop;
	int kicked;
	int polling;
	int idling;
	u64 poll_cycles;
	struct hrtimer timer;
	void (*fire)(struct bh_instance *inst, int cpu);
	long result;
	call_single_data_t kick_csd;
	atomic_t kick_inflight;
	atomic_t nmi_pending;
	unsigned int nmi_seen;
	unsigned long nmi_ip, nmi_flags;
	atomic_t diag_pending;
	atomic_t diag_forwarded;
};

static struct bh_cpu bh_cpu_slots[BH_MAX_CPUS];
static DEFINE_MUTEX(bh_cpu_pool_lock);
static DECLARE_BITMAP(bh_linux_cpu_claimed, NR_CPUS);

static unsigned int recall_secs = 5;
module_param(recall_secs, uint, 0644);
MODULE_PARM_DESC(recall_secs, "seconds a stopping foreign CPU may make no host call before it is recalled with an NMI (0: never)");
#define BH_RECALL_NMIS		3
#define BH_RECALL_INTERVAL	2
static bool nmi_registered;

static unsigned int wedge_secs = 3;
module_param(wedge_secs, uint, 0644);
MODULE_PARM_DESC(wedge_secs, "seconds a running foreign CPU may stay in the foreign world without a host call before the watch reports it (0: no watch)");
static unsigned int wedge_nmis = 3;
module_param(wedge_nmis, uint, 0644);
MODULE_PARM_DESC(wedge_nmis, "diagnostic NMIs the watch sends, one a second, to a CPU it reports, to learn where the foreign kernel is (0: none)");

static u64 tsc_to_ns(u64 cycles)
{
	return mul_u64_u32_div(cycles, 1000000, tsc_khz);
}

static struct bh_cpu *bh_inst_cpu(struct bh_instance *inst, int cpu)
{
	int wslot;

	if (!inst || cpu < 0 || cpu >= BH_MAX_CPUS)
		return NULL;
	wslot = inst->wslot[cpu];
	if (wslot < 0 || wslot >= BH_MAX_CPUS)
		return NULL;
	return &bh_cpu_slots[wslot];
}

struct bh_instance *bh_cpu_wslot_inst(int wslot)
{
	if (wslot < 0 || wslot >= BH_MAX_CPUS)
		return NULL;
	return READ_ONCE(bh_cpu_slots[wslot].inst);
}

int bh_cpu_wslot_guest(int wslot)
{
	if (wslot < 0 || wslot >= BH_MAX_CPUS)
		return -1;
	return READ_ONCE(bh_cpu_slots[wslot].guest_cpu);
}

long bh_cpu_dispatch(int wslot, unsigned long nr, unsigned long a1, unsigned long a2)
{
	struct bh_cpu *c = &bh_cpu_slots[wslot];

	if (nr == BH_HC_NMI)
		return READ_ONCE(c->stop) ? BH_ABORT_VALUE : 0;
	if (c->inst && READ_ONCE(c->inst->suspended) && !READ_ONCE(c->stop)) {
		wait_event_interruptible(c->inst->suspend_wq,
					 !READ_ONCE(c->inst->suspended) || READ_ONCE(c->stop));
		if (READ_ONCE(c->stop))
			return BH_ABORT_VALUE;
	}
	return c->fn(c->inst, c->guest_cpu, nr, a1, a2);
}

int bh_cpu_suspend(struct bh_instance *inst)
{
	int i;

	if (!inst)
		return -EINVAL;
	if (READ_ONCE(inst->suspended))
		return 0;
	WRITE_ONCE(inst->suspended, true);
	smp_wmb();
	for (i = 0; i < (int)inst->ncpus; i++) {
		struct bh_cpu *c = bh_inst_cpu(inst, i);

		if (c && READ_ONCE(c->running))
			bh_kick(inst, i);
	}
	bh_logf(inst, "instance %u suspended (warm RAM-resident pause)", inst->id);
	return 0;
}

int bh_cpu_resume(struct bh_instance *inst)
{
	if (!inst)
		return -EINVAL;
	if (!READ_ONCE(inst->suspended))
		return 0;
	WRITE_ONCE(inst->suspended, false);
	smp_wmb();
	wake_up_all(&inst->suspend_wq);
	bh_logf(inst, "instance %u resumed from warm suspend", inst->id);
	return 0;
}

static int bh_cpu_thread(void *arg)
{
	struct bh_cpu *c = arg;
	struct bh_instance *inst = c->inst;
	int gcpu = c->guest_cpu;

	if (READ_ONCE(c->stop) || kthread_should_stop()) {
		c->running = 0;
		c->prepared = 0;
		complete_all(&c->done);
		return 0;
	}
	bh_logf(inst, "cpu %d: thread on Linux CPU %d (%llu us after the wake)", gcpu, raw_smp_processor_id(),
		c->wake_ns ? (ktime_get_ns() - c->wake_ns) / 1000 : 0);
	c->result = bh_world_run(c->wslot, c->st.cr3, c->st.rip, c->st.rsp, c->st.rdi, c->st.rsi);
	bh_logf(inst, "cpu %d: left the foreign world (%ld)", gcpu, c->result);
	WRITE_ONCE(c->running, 0);
	c->prepared = 0;
	complete_all(&c->done);
	return 0;
}

static void bh_cpu_put_tasks(struct task_struct **t, int n)
{
	if (!n)
		return;
	synchronize_rcu();
	while (n) {
		kthread_stop(t[--n]);
		put_task_struct(t[n]);
	}
}

static struct task_struct *bh_cpu_detach(struct bh_cpu *c)
{
	struct task_struct *t = c->thread;

	hrtimer_cancel(&c->timer);
	WRITE_ONCE(c->fire, NULL);
	WRITE_ONCE(c->thread, NULL);
	c->prepared = 0;
	return t;
}

static void bh_cpu_drain_kick(struct bh_cpu *c, unsigned long end)
{
	while (atomic_read(&c->kick_inflight) && time_before(jiffies, end))
		msleep(1);
	if (atomic_read(&c->kick_inflight))
		bh_logf(c->inst, "cpu %d: its kick interrupt is still queued after the stop", c->guest_cpu);
}

static bool bh_cpu_prepare(struct bh_cpu *c)
{
	struct task_struct *t;
	u64 t0;

	if (!c || !c->inst || c->linux_cpu < 0 || !cpu_online(c->linux_cpu))
		return false;
	if (c->thread)
		return false;
	t0 = ktime_get_ns();
	t = kthread_create(bh_cpu_thread, c, "%s/%d", c->inst->name, c->guest_cpu);
	if (IS_ERR(t))
		return false;
	kthread_bind(t, c->linux_cpu);
	get_task_struct(t);
	c->stop = 0;
	c->kicked = 0;
	c->running = 0;
	c->prepared = 1;
	c->wake_ns = 0;
	atomic_set(&c->nmi_pending, 0);
	init_completion(&c->done);
	WRITE_ONCE(c->thread, t);
	bh_logf(c->inst, "cpu %d: prepared on Linux CPU %d in %llu us", c->guest_cpu, c->linux_cpu,
		(ktime_get_ns() - t0) / 1000);
	return true;
}

/* ---- run-time wedge watch (shared across all instances, pinned to Linux CPU 0) ---- */

static struct timer_list bh_watch_timer;
static struct timer_list bh_early_timer;
static struct hrtimer bh_early_hrtimer;
static DEFINE_SPINLOCK(bh_watch_lock);		/* arming timers */
static DEFINE_SPINLOCK(bh_watch_tick_lock);	/* serializes bh_watch_tick vs per-instance stop/release */
static bool watch_blocked;			/* module unload only */
static atomic_t watch_reports;
static atomic_t watch_boot_idt_skips;

static struct bh_watch_view {
	u64 calls;
	unsigned int forwarded;
	unsigned int quiet, held;
	bool reported, held_reported;
	unsigned int nmis;
	bool diag_sent;
	bool boot_idt;
	unsigned int seen;
} wviews[BH_MAX_CPUS];

static struct bh_watch_snap {
	struct bh_instance *inst;
	int gcpu;
	u64 calls, delta;
	unsigned int forwarded;
	bool on, foreign;
	bool moved;
} wsnap[BH_MAX_CPUS];

static bool bh_cpu_send_nmi(int wslot, u64 calls, atomic_t *pending);
static void bh_cpu_report_nmi(int wslot, unsigned int *seen);

unsigned int bh_watch_reports(void)
{
	return atomic_read(&watch_reports);
}

unsigned int bh_watch_boot_idt_skips(void)
{
	return atomic_read(&watch_boot_idt_skips);
}

unsigned int bh_watch_nmis(void)
{
	return READ_ONCE(wedge_nmis);
}

static void bh_watch_forget(int wslot, u64 calls)
{
	memset(&wviews[wslot], 0, sizeof(wviews[wslot]));
	wviews[wslot].calls = calls;
	wviews[wslot].forwarded = atomic_read(&bh_cpu_slots[wslot].diag_forwarded);
	wviews[wslot].seen = READ_ONCE(bh_cpu_slots[wslot].nmi_seen);
}

static void bh_watch_expire(int wslot, struct bh_watch_view *v)
{
	struct bh_cpu *c = &bh_cpu_slots[wslot];

	if (!v->diag_sent)
		return;
	v->diag_sent = false;
	if (atomic_xchg(&c->diag_pending, 0) > 0)
		bh_logf(READ_ONCE(c->inst), "cpu %d: its diagnostic NMI was never claimed", c->guest_cpu);
}

static void bh_watch_send_diag(int wslot, struct bh_watch_view *v, u64 calls)
{
	struct bh_cpu *c = &bh_cpu_slots[wslot];
	unsigned int max = READ_ONCE(wedge_nmis);

	if (!nmi_registered || v->nmis >= max)
		return;
	if (bh_world_on_boot_idt(&bh_worlds[wslot])) {
		if (!v->boot_idt) {
			v->boot_idt = true;
			atomic_inc(&watch_boot_idt_skips);
			bh_logf(c->inst, "cpu %d: still on the host's boot IDT: no diagnostic NMI", c->guest_cpu);
		}
		return;
	}
	if (bh_cpu_send_nmi(wslot, calls, &c->diag_pending)) {
		v->nmis++;
		v->diag_sent = true;
		bh_logf(c->inst, "cpu %d: sent a diagnostic NMI to Linux CPU %d (%u of %u)", c->guest_cpu,
			c->linux_cpu, v->nmis, max);
	} else {
		bh_logf(c->inst, "cpu %d: moved just before its diagnostic NMI: not sent", c->guest_cpu);
	}
}

static void bh_watch_tick(struct timer_list *unused)
{
	unsigned int limit = READ_ONCE(wedge_secs);
	unsigned long flags;
	bool any = false;
	int i, j;

	spin_lock_irqsave(&bh_watch_tick_lock, flags);
	for (i = 0; i < BH_MAX_CPUS; i++) {
		struct bh_cpu *c = &bh_cpu_slots[i];
		struct bh_watch_snap *s = &wsnap[i];

		s->inst = READ_ONCE(c->inst);
		s->gcpu = c->guest_cpu;
		s->on = limit && s->inst && !READ_ONCE(s->inst->suspended) && READ_ONCE(c->running) && !READ_ONCE(c->stop);
		s->calls = READ_ONCE(bh_worlds[i].calls);
		s->forwarded = atomic_read(&c->diag_forwarded);
		s->foreign = READ_ONCE(bh_worlds[i].in_foreign);
		s->delta = s->calls - wviews[i].calls;
		s->moved = s->delta > (u64)(s->forwarded - wviews[i].forwarded);
	}
	for (i = 0; i < BH_MAX_CPUS; i++) {
		struct bh_cpu *c = &bh_cpu_slots[i];
		struct bh_watch_snap *s = &wsnap[i];
		struct bh_watch_view *v = &wviews[i];

		bh_watch_expire(i, v);
		if (!s->on) {
			if (s->inst) {
				if (v->nmis)
					bh_cpu_report_nmi(i, &v->seen);
				if (v->reported && s->moved)
					bh_logf(s->inst, "cpu %d: host calls again after %u s in the foreign world without one",
						s->gcpu, v->quiet);
				else if (v->reported)
					bh_logf(s->inst, "cpu %d: no longer watched after %u s in the foreign world without a host call",
						s->gcpu, v->quiet);
			}
			bh_watch_forget(i, s->calls);
			continue;
		}
		bh_cpu_report_nmi(i, &v->seen);
		if (!s->moved && s->foreign) {
			v->quiet++;
			if (!v->reported && v->quiet >= limit) {
				v->reported = true;
				atomic_inc(&watch_reports);
				bh_logf(s->inst, "cpu %d: in the foreign world and no host call for %u s while running (Linux CPU %d)",
					s->gcpu, v->quiet, READ_ONCE(c->linux_cpu));
				for (j = 0; j < BH_MAX_CPUS; j++)
					if (j != i && wsnap[j].on && wsnap[j].inst == s->inst)
						bh_logf(s->inst, "cpu %d:   meanwhile %s, %llu host call(s) in the last second",
							wsnap[j].gcpu,
							wsnap[j].foreign ? "in the foreign world" : "in Linux, in a host call",
							wsnap[j].delta);
			}
			if (v->quiet >= limit)
				bh_watch_send_diag(i, v, s->calls);
		} else if (!s->moved && !READ_ONCE(c->idling)) {
			v->held++;
			if (!v->held_reported && v->held >= limit) {
				v->held_reported = true;
				bh_logf(s->inst, "cpu %d: in Linux in one host call (nr %llu) for %u s while running",
					s->gcpu, READ_ONCE(bh_worlds[i].nr), v->held);
			}
		} else {
			if (v->reported)
				bh_logf(s->inst, "cpu %d: host calls again after %u s in the foreign world without one",
					s->gcpu, v->quiet);
			v->quiet = 0;
			v->held = 0;
			v->reported = false;
			v->held_reported = false;
			v->nmis = 0;
			v->boot_idt = false;
		}
		v->calls = s->calls;
		v->forwarded = s->forwarded;
	}
	spin_unlock_irqrestore(&bh_watch_tick_lock, flags);

	spin_lock_irqsave(&bh_watch_lock, flags);
	for (i = 0; i < BH_MAX_CPUS && !any; i++)
		any = READ_ONCE(bh_cpu_slots[i].running);
	if (any && !watch_blocked)
		mod_timer(&bh_watch_timer, jiffies + HZ);
	spin_unlock_irqrestore(&bh_watch_lock, flags);
}

static void bh_watch_arm(void)
{
	unsigned long flags;

	spin_lock_irqsave(&bh_watch_lock, flags);
	if (READ_ONCE(wedge_secs) && !watch_blocked && !timer_pending(&bh_watch_timer)) {
		bh_watch_timer.expires = jiffies + HZ;
		add_timer_on(&bh_watch_timer, 0);
	}
	spin_unlock_irqrestore(&bh_watch_lock, flags);
}

static void bh_watch_block(bool block)
{
	unsigned long flags;

	spin_lock_irqsave(&bh_watch_lock, flags);
	watch_blocked = block;
	spin_unlock_irqrestore(&bh_watch_lock, flags);
	if (block) {
		timer_delete_sync(&bh_watch_timer);
		timer_delete_sync(&bh_early_timer);
		hrtimer_cancel(&bh_early_hrtimer);
	}
}

/* ---- debug_early_nmis fault injection ---- */

#define BH_EARLY_PERIOD_NS	250000
#define BH_EARLY_CLAIM		8
static unsigned int debug_early_nmis;
static bool early_ready;
static struct bh_early {
	bool armed;
	unsigned int sent;
	unsigned int waiting;
	unsigned int unclaimed;
	unsigned int summed;
} early[BH_MAX_CPUS];
#define BH_EARLY_LINES		3

static void bh_early_arm(void)
{
	unsigned long flags;

	spin_lock_irqsave(&bh_watch_lock, flags);
	if (READ_ONCE(early_ready) && READ_ONCE(debug_early_nmis) && !watch_blocked && !timer_pending(&bh_early_timer)) {
		bh_early_timer.expires = jiffies + 1;
		add_timer_on(&bh_early_timer, 0);
	}
	spin_unlock_irqrestore(&bh_watch_lock, flags);
}

static void bh_early_kick(struct timer_list *unused)
{
	if (!READ_ONCE(watch_blocked) && !hrtimer_active(&bh_early_hrtimer))
		hrtimer_start(&bh_early_hrtimer, ns_to_ktime(BH_EARLY_PERIOD_NS), HRTIMER_MODE_REL_PINNED_HARD);
}

static int bh_early_set(const char *val, const struct kernel_param *kp)
{
	int r = param_set_uint(val, kp);

	if (!r)
		bh_early_arm();
	return r;
}

static const struct kernel_param_ops bh_early_ops = {
	.set = bh_early_set,
	.get = param_get_uint,
};
module_param_cb(debug_early_nmis, &bh_early_ops, &debug_early_nmis, 0644);
MODULE_PARM_DESC(debug_early_nmis, "debug: NMIs sent to each foreign CPU from its first host call off the host's boot IDT on (0: none)");
static int debug_early_nmis_cpu = -1;
module_param(debug_early_nmis_cpu, int, 0644);
MODULE_PARM_DESC(debug_early_nmis_cpu, "debug: debug_early_nmis only for this foreign CPU (-1: every one)");
static unsigned int debug_early_nmis_from;
module_param(debug_early_nmis_from, uint, 0644);
MODULE_PARM_DESC(debug_early_nmis_from, "debug: debug_early_nmis arms a CPU only once its host-call count has reached this");

static enum hrtimer_restart bh_early_fire(struct hrtimer *t)
{
	unsigned int k = READ_ONCE(debug_early_nmis);
	bool more = false;
	int i;

	for (i = 0; i < BH_MAX_CPUS && k; i++) {
		struct bh_cpu *c = &bh_cpu_slots[i];
		struct bh_early *e = &early[i];
		struct bh_world *w = &bh_worlds[i];
		u64 calls;

		if (!READ_ONCE(c->running) || READ_ONCE(c->stop))
			continue;
		if (e->sent >= k && !e->waiting) {
			if (e->sent != e->summed) {
				e->summed = e->sent;
				bh_logf(c->inst, "cpu %d: debug: %u early NMIs sent, %u never claimed (debug_early_nmis)",
					c->guest_cpu, e->sent, e->unclaimed);
			}
			continue;
		}
		if (READ_ONCE(debug_early_nmis_cpu) >= 0 && READ_ONCE(debug_early_nmis_cpu) != c->guest_cpu)
			continue;
		more = true;
		if (e->waiting) {
			if (atomic_read(&c->diag_pending) <= 0) {
				e->waiting = 0;
			} else if (++e->waiting > BH_EARLY_CLAIM) {
				e->waiting = 0;
				if (atomic_xchg(&c->diag_pending, 0) > 0 && ++e->unclaimed <= BH_EARLY_LINES)
					bh_logf(c->inst, "cpu %d: debug: early NMI %u was never claimed (debug_early_nmis)",
						c->guest_cpu, e->sent);
			}
			continue;
		}
		calls = READ_ONCE(w->calls);
		if (!e->armed) {
			if (!calls || calls < READ_ONCE(debug_early_nmis_from) || bh_world_on_boot_idt(w))
				continue;
			e->armed = true;
			bh_logf(c->inst, "cpu %d: debug: early NMIs from host call %llu, the first seen off the host's boot IDT",
				c->guest_cpu, calls);
		}
		if (!READ_ONCE(w->in_foreign) || !nmi_registered)
			continue;
		if (bh_cpu_send_nmi(i, calls, &c->diag_pending)) {
			e->sent++;
			e->waiting = 1;
			if (e->sent <= BH_EARLY_LINES || e->sent == k)
				bh_logf(c->inst, "cpu %d: debug: early NMI %u of %u sent to Linux CPU %d after host call %llu",
					c->guest_cpu, e->sent, k, c->linux_cpu, calls);
		}
	}
	if (!more || READ_ONCE(watch_blocked))
		return HRTIMER_NORESTART;
	hrtimer_forward_now(t, ns_to_ktime(BH_EARLY_PERIOD_NS));
	return HRTIMER_RESTART;
}

void bh_cpu_hosted(struct cpumask *mask)
{
	int i;

	cpumask_clear(mask);
	for (i = 0; i < BH_MAX_CPUS; i++)
		if (READ_ONCE(bh_cpu_slots[i].running)) {
			int lcpu = READ_ONCE(bh_cpu_slots[i].linux_cpu);

			if (lcpu >= 0)
				cpumask_set_cpu(lcpu, mask);
		}
}

/* ---- global CPU & world-slot pool ---- */

int bh_cpu_pool_claim(struct bh_instance *inst, unsigned int ncpus, unsigned int first_linux_cpu, bool prepare_aps)
{
	int picked_lcpu[BH_MAX_CPUS];
	int picked_wslot[BH_MAX_CPUS];
	unsigned int i, n;
	int err = 0;

	if (!inst || ncpus < 1 || ncpus > BH_MAX_CPUS)
		return -EINVAL;

	mutex_lock(&bh_cpu_pool_lock);
	/* 1. Pick ncpus free online Linux CPUs. */
	if (first_linux_cpu != BERINGIA_CPU_AUTO) {
		if (first_linux_cpu + ncpus > nr_cpu_ids) {
			err = -EINVAL;
			goto out;
		}
		for (i = 0; i < ncpus; i++) {
			unsigned int lcpu = first_linux_cpu + i;

			if (!cpu_online(lcpu)) {
				err = -EINVAL;
				goto out;
			}
			if (test_bit(lcpu, bh_linux_cpu_claimed)) {
				err = -EBUSY;
				goto out;
			}
			picked_lcpu[i] = (int)lcpu;
		}
	} else {
		/* Prefer a contiguous run starting from Linux CPU 1 (keeps CPU 0 free for Linux/watch/trace). */
		bool found = false;
		unsigned int start;

		for (start = 1; start + ncpus <= nr_cpu_ids; start++) {
			bool ok = true;

			for (i = 0; i < ncpus; i++) {
				if (!cpu_online(start + i) || test_bit(start + i, bh_linux_cpu_claimed)) {
					ok = false;
					break;
				}
			}
			if (ok) {
				for (i = 0; i < ncpus; i++)
					picked_lcpu[i] = (int)(start + i);
				found = true;
				break;
			}
		}
		if (!found) {
			/* Fallback: any ncpus free online Linux CPUs >= 1. */
			unsigned int lcpu;

			n = 0;
			for_each_online_cpu(lcpu) {
				if (lcpu == 0)
					continue;
				if (!test_bit(lcpu, bh_linux_cpu_claimed)) {
					picked_lcpu[n++] = (int)lcpu;
					if (n == ncpus)
						break;
				}
			}
			if (n < ncpus) {
				err = -EBUSY;
				goto out;
			}
		}
	}

	/* 2. Pick ncpus free global world slots. */
	n = 0;
	for (i = 0; i < BH_MAX_CPUS && n < ncpus; i++) {
		if (!bh_cpu_slots[i].inst)
			picked_wslot[n++] = (int)i;
	}
	if (n < ncpus) {
		err = -ENOSPC;
		goto out;
	}

	/* 3. Commit claims. */
	inst->ncpus = ncpus;
	inst->first_linux_cpu = (unsigned int)picked_lcpu[0];
	inst->cpu_mask = 0;
	for (i = 0; i < BH_MAX_CPUS; i++) {
		inst->wslot[i] = -1;
		inst->linux_cpu[i] = -1;
	}
	for (i = 0; i < ncpus; i++) {
		struct bh_cpu *c = &bh_cpu_slots[picked_wslot[i]];

		set_bit(picked_lcpu[i], bh_linux_cpu_claimed);
		inst->wslot[i] = picked_wslot[i];
		inst->linux_cpu[i] = picked_lcpu[i];
		if (picked_lcpu[i] < 64)
			inst->cpu_mask |= 1ULL << picked_lcpu[i];
		c->guest_cpu = (int)i;
		c->linux_cpu = picked_lcpu[i];
		c->stop = 0;
		c->running = 0;
		c->prepared = 0;
		c->kicked = 0;
		c->polling = 0;
		c->idling = 0;
		c->poll_cycles = 0;
		atomic_set(&c->nmi_pending, 0);
		atomic_set(&c->diag_pending, 0);
		atomic_set(&c->diag_forwarded, 0);
		bh_watch_forget(picked_wslot[i], READ_ONCE(bh_worlds[picked_wslot[i]].calls));
		smp_wmb();
		WRITE_ONCE(c->inst, inst);
	}
	mutex_unlock(&bh_cpu_pool_lock);

	/* Prepare AP threads ahead of CPU_START so bring-up is a microsecond wake. */
	if (prepare_aps && ncpus > 1) {
		int prep = 0;

		for (i = 1; i < ncpus; i++)
			if (bh_cpu_prepare(&bh_cpu_slots[inst->wslot[i]]))
				prep++;
		if (prep)
			bh_logf(inst, "cpu: %d AP thread(s) prepared (ncpus %u, first Linux CPU %u)", prep, ncpus,
				inst->first_linux_cpu);
	}
	return 0;
out:
	mutex_unlock(&bh_cpu_pool_lock);
	return err;
}

void bh_cpu_pool_release(struct bh_instance *inst)
{
	unsigned long flags;
	unsigned int i;

	if (!inst)
		return;
	bh_cpu_stop_all(inst);
	mutex_lock(&bh_cpu_pool_lock);
	spin_lock_irqsave(&bh_watch_tick_lock, flags);
	for (i = 0; i < BH_MAX_CPUS; i++) {
		int wslot = inst->wslot[i];

		if (wslot >= 0 && wslot < BH_MAX_CPUS) {
			struct bh_cpu *c = &bh_cpu_slots[wslot];

			WRITE_ONCE(c->inst, NULL);
			WRITE_ONCE(c->linux_cpu, -1);
			bh_watch_forget(wslot, READ_ONCE(bh_worlds[wslot].calls));
		}
		if (inst->linux_cpu[i] >= 0)
			clear_bit(inst->linux_cpu[i], bh_linux_cpu_claimed);
		inst->wslot[i] = -1;
		inst->linux_cpu[i] = -1;
	}
	spin_unlock_irqrestore(&bh_watch_tick_lock, flags);
	inst->ncpus = 0;
	inst->cpu_mask = 0;
	mutex_unlock(&bh_cpu_pool_lock);
}

void bh_cpu_pool_info(unsigned int *online, unsigned int *free_cpus)
{
	unsigned int lcpu, on = 0, fr = 0;

	mutex_lock(&bh_cpu_pool_lock);
	for_each_online_cpu(lcpu) {
		on++;
		if (lcpu != 0 && !test_bit(lcpu, bh_linux_cpu_claimed))
			fr++;
	}
	mutex_unlock(&bh_cpu_pool_lock);
	if (online)
		*online = on;
	if (free_cpus)
		*free_cpus = fr;
}

int bh_inst_linux_cpu(const struct bh_instance *inst, int cpu)
{
	if (!inst || cpu < 0 || cpu >= BH_MAX_CPUS)
		return -1;
	return inst->linux_cpu[cpu];
}
EXPORT_SYMBOL(bh_inst_linux_cpu);

/* ---- per-instance CPU control ---- */

int bh_cpu_start(struct bh_instance *inst, int cpu, int linux_cpu, const struct bh_world_start *st, bh_hostcall_fn fn)
{
	struct bh_cpu *c = bh_inst_cpu(inst, cpu);
	struct task_struct *t;
	bool prepared;

	if (!c || !st || !fn)
		return -EINVAL;
	if (linux_cpu < 0)
		linux_cpu = c->linux_cpu;
	else if (linux_cpu != c->linux_cpu)
		return -EINVAL;
	if (!cpu_online(linux_cpu))
		return -EINVAL;
	if (READ_ONCE(c->running))
		return -EBUSY;
	if (c->thread && !c->prepared) {
		wait_for_completion(&c->done);
		t = bh_cpu_detach(c);
		bh_cpu_put_tasks(&t, 1);
		bh_cpu_drain_kick(c, jiffies + HZ);
	}
	prepared = c->thread != NULL;
	if (!prepared && !bh_cpu_prepare(c))
		return -ENOMEM;
	c->st = *st;
	c->fn = fn;
	c->stop = 0;
	c->kicked = 0;
	atomic_set(&c->nmi_pending, 0);
	c->wake_ns = ktime_get_ns();
	c->prepared = 0;
	memset(&early[c->wslot], 0, sizeof(early[c->wslot]));
	smp_wmb();
	WRITE_ONCE(c->running, 1);
	wake_up_process(c->thread);
	bh_logf(inst, "cpu %d: start on Linux CPU %d (thread was %s)", cpu, linux_cpu,
		prepared ? "prepared" : "just created");
	bh_watch_arm();
	bh_early_arm();
	return 0;
}
EXPORT_SYMBOL(bh_cpu_start);

int bh_stop_requested(struct bh_instance *inst, int cpu)
{
	struct bh_cpu *c = bh_inst_cpu(inst, cpu);

	return c ? READ_ONCE(c->stop) : 1;
}
EXPORT_SYMBOL(bh_stop_requested);

int bh_cpu_claim_recall_nmi(struct bh_instance *inst, int cpu)
{
	struct bh_cpu *c = bh_inst_cpu(inst, cpu);

	return c && atomic_dec_if_positive(&c->nmi_pending) >= 0;
}
EXPORT_SYMBOL(bh_cpu_claim_recall_nmi);

int bh_cpu_claim_diag_nmi(struct bh_instance *inst, int cpu)
{
	struct bh_cpu *c = bh_inst_cpu(inst, cpu);

	if (!c || (atomic_dec_if_positive(&c->diag_pending) < 0 && !bh_world_claim_dbg_nmi(c->wslot)))
		return 0;
	atomic_inc(&c->diag_forwarded);
	return 1;
}
EXPORT_SYMBOL(bh_cpu_claim_diag_nmi);

/* NMI context, on any CPU: never dereferences c->inst or takes any lock. */
static int bh_cpu_nmi(unsigned int type, struct pt_regs *regs)
{
	int me = smp_processor_id(), i;

	for (i = 0; i < BH_MAX_CPUS; i++) {
		struct bh_cpu *c = &bh_cpu_slots[i];

		if (READ_ONCE(c->linux_cpu) != me)
			continue;
		if (atomic_dec_if_positive(&c->nmi_pending) < 0 && atomic_dec_if_positive(&c->diag_pending) < 0 &&
		    !bh_world_claim_dbg_nmi(i))
			continue;
		c->nmi_ip = regs->ip;
		c->nmi_flags = regs->flags;
		smp_wmb();
		WRITE_ONCE(c->nmi_seen, c->nmi_seen + 1);
		return NMI_HANDLED;
	}
	return NMI_DONE;
}

static bool bh_cpu_send_nmi(int wslot, u64 calls, atomic_t *pending)
{
	struct bh_cpu *c = &bh_cpu_slots[wslot];
	struct bh_world *w = &bh_worlds[wslot];
	unsigned long flags;
	bool sent = false;

	atomic_inc(pending);
	smp_mb__after_atomic();
	local_irq_save(flags);
	if (READ_ONCE(w->calls) == calls && READ_ONCE(w->in_foreign)) {
		apic->send_IPI(c->linux_cpu, NMI_VECTOR);
		sent = true;
	}
	local_irq_restore(flags);
	if (!sent)
		atomic_dec_if_positive(pending);
	return sent;
}

static bool bh_cpu_recall(int wslot, u64 calls)
{
	return bh_cpu_send_nmi(wslot, calls, &bh_cpu_slots[wslot].nmi_pending);
}

static atomic_t nmi_reports;

unsigned int bh_cpu_nmi_reports(void)
{
	return atomic_read(&nmi_reports);
}

static void bh_cpu_report_nmi(int wslot, unsigned int *seen)
{
	struct bh_cpu *c = &bh_cpu_slots[wslot];
	unsigned int n = READ_ONCE(c->nmi_seen);

	if (n == *seen)
		return;
	*seen = n;
	smp_rmb();
	atomic_inc(&nmi_reports);
	bh_logf(READ_ONCE(c->inst), "cpu %d: an NMI found Linux CPU %d in Linux, at %pS with interrupts %s",
		c->guest_cpu, c->linux_cpu, (void *)c->nmi_ip, (c->nmi_flags & X86_EFLAGS_IF) ? "on" : "off");
}

struct bh_stop_view {
	u64 calls;
	unsigned int quiet;
	unsigned int nmis, seen;
	bool back;
};

static void bh_cpu_ask_stop_inst(struct bh_instance *inst)
{
	int i;

	for (i = 0; i < (int)inst->ncpus; i++) {
		struct bh_cpu *c = bh_inst_cpu(inst, i);

		if (!c || !READ_ONCE(c->running) || completion_done(&c->done))
			continue;
		WRITE_ONCE(c->stop, 1);
		bh_kick(inst, i);
	}
}

static void bh_cpu_sample(struct bh_cpu *c, struct bh_stop_view *v, unsigned long t0, unsigned int waits)
{
	struct bh_world *w = &bh_worlds[c->wslot];
	unsigned int limit = READ_ONCE(recall_secs);
	u64 now = READ_ONCE(w->calls);
	bool foreign = READ_ONCE(w->in_foreign), moved = now != v->calls;

	bh_cpu_report_nmi(c->wslot, &v->seen);
	if (moved || !foreign)
		v->quiet = 0;
	else
		v->quiet++;
	v->calls = now;
	if (nmi_registered && limit && v->nmis < BH_RECALL_NMIS && v->quiet >= (v->nmis ? BH_RECALL_INTERVAL : limit)) {
		unsigned int quiet = v->quiet;

		v->quiet = 0;
		if (bh_cpu_recall(c->wslot, now)) {
			v->nmis++;
			bh_logf(c->inst, "cpu %d: in the foreign world and no host call for %u s, %u ms after the stop: sent an NMI to Linux CPU %d",
				c->guest_cpu, quiet, jiffies_to_msecs(jiffies - t0), c->linux_cpu);
		} else {
			bh_logf(c->inst, "cpu %d: moved just before its recall NMI: not sent", c->guest_cpu);
		}
	} else if (waits % 10 == 0) {
		bh_logf(c->inst, "cpu %d: still not back %u s after the stop (%s), waiting", c->guest_cpu,
			jiffies_to_msecs(jiffies - t0) / 1000,
			!foreign ? "in Linux, in a host call" : moved ? "in the foreign world, making host calls" :
			"in the foreign world, making no host calls");
	}
}

static void bh_cpu_back(struct bh_cpu *c, struct bh_stop_view *v, unsigned long t0)
{
	if (v->back)
		return;
	v->back = true;
	bh_cpu_report_nmi(c->wslot, &v->seen);
	if (v->nmis)
		bh_logf(c->inst, "cpu %d: back after %u NMI(s), %u ms after the stop", c->guest_cpu, v->nmis,
			jiffies_to_msecs(jiffies - t0));
	atomic_set(&c->nmi_pending, 0);
	atomic_set(&c->diag_pending, 0);
}

void bh_cpu_stop_all(struct bh_instance *inst)
{
	struct bh_stop_view *views;
	struct task_struct *gone[BH_MAX_CPUS];
	unsigned long t0 = jiffies, end, flags;
	unsigned int waits = 0;
	int i, n = 0, ncpus;

	if (!inst || !inst->ncpus)
		return;
	if (READ_ONCE(inst->suspended)) {
		WRITE_ONCE(inst->suspended, false);
		smp_wmb();
		wake_up_all(&inst->suspend_wq);
	}
	ncpus = (int)inst->ncpus;
	views = kcalloc(ncpus, sizeof(*views), GFP_KERNEL);
	if (!views) {
		/* Emergency fallback without NMI recall tracking: still stop every thread. */
		for (i = 0; i < ncpus; i++) {
			struct bh_cpu *c = bh_inst_cpu(inst, i);

			if (!c)
				continue;
			WRITE_ONCE(c->stop, 1);
			if (READ_ONCE(c->thread)) {
				wake_up_process(c->thread);
				bh_kick(inst, i);
				wait_for_completion(&c->done);
				gone[n++] = bh_cpu_detach(c);
			}
		}
		bh_cpu_put_tasks(gone, n);
		return;
	}

	/* Synchronize with bh_watch_tick so the watch stops acting on inst's CPUs without pausing other instances. */
	spin_lock_irqsave(&bh_watch_tick_lock, flags);
	for (i = 0; i < ncpus; i++) {
		struct bh_cpu *c = bh_inst_cpu(inst, i);

		if (!c)
			continue;
		WRITE_ONCE(c->stop, 1);
		views[i].calls = READ_ONCE(bh_worlds[c->wslot].calls);
		views[i].seen = wviews[c->wslot].seen;
	}
	spin_unlock_irqrestore(&bh_watch_tick_lock, flags);

	/* Wake prepared-but-never-started AP threads so they exit cleanly. */
	for (i = 0; i < ncpus; i++) {
		struct bh_cpu *c = bh_inst_cpu(inst, i);

		if (c && READ_ONCE(c->thread) && READ_ONCE(c->prepared)) {
			c->prepared = 0;
			c->wake_ns = ktime_get_ns();
			wake_up_process(c->thread);
		}
	}

	for (;;) {
		int first = -1;

		bh_cpu_ask_stop_inst(inst);
		for (i = 0; i < ncpus; i++) {
			struct bh_cpu *c = bh_inst_cpu(inst, i);

			if (!c || !READ_ONCE(c->thread))
				continue;
			if (completion_done(&c->done))
				bh_cpu_back(c, &views[i], t0);
			else if (first < 0)
				first = i;
		}
		if (first < 0)
			break;
		if (wait_for_completion_timeout(&bh_inst_cpu(inst, first)->done, HZ))
			continue;
		waits++;
		for (i = 0; i < ncpus; i++) {
			struct bh_cpu *c = bh_inst_cpu(inst, i);

			if (c && READ_ONCE(c->thread) && !completion_done(&c->done))
				bh_cpu_sample(c, &views[i], t0, waits);
		}
	}

	for (i = 0; i < ncpus; i++) {
		struct bh_cpu *c = bh_inst_cpu(inst, i);

		if (c && c->thread)
			gone[n++] = bh_cpu_detach(c);
	}
	bh_cpu_put_tasks(gone, n);
	end = jiffies + HZ;
	for (i = 0; i < ncpus; i++) {
		struct bh_cpu *c = bh_inst_cpu(inst, i);

		if (c)
			bh_cpu_drain_kick(c, end);
	}
	spin_lock_irqsave(&bh_watch_tick_lock, flags);
	for (i = 0; i < ncpus; i++) {
		struct bh_cpu *c = bh_inst_cpu(inst, i);

		if (c)
			bh_watch_forget(c->wslot, READ_ONCE(bh_worlds[c->wslot].calls));
	}
	spin_unlock_irqrestore(&bh_watch_tick_lock, flags);
	kfree(views);
}
EXPORT_SYMBOL(bh_cpu_stop_all);

void bh_yield(void)
{
	preempt_enable();
	local_irq_enable();
	cond_resched();
	local_irq_disable();
	preempt_disable();
}
EXPORT_SYMBOL(bh_yield);

static void bh_kick_ipi(void *info)
{
	struct bh_cpu *c = info;

	atomic_set(&c->kick_inflight, 0);
}

void bh_kick(struct bh_instance *inst, int cpu)
{
	struct bh_cpu *c = bh_inst_cpu(inst, cpu);
	struct task_struct *t;

	if (!c)
		return;
	WRITE_ONCE(c->kicked, 1);
	smp_mb();
	if (READ_ONCE(c->polling))
		return;
	rcu_read_lock();
	t = READ_ONCE(c->thread);
	if (t) {
		if (READ_ONCE(c->idling) && wake_up_process(t)) {
			rcu_read_unlock();
			return;
		}
		if (READ_ONCE(c->running) &&
		    c->linux_cpu != raw_smp_processor_id() &&
		    !atomic_xchg(&c->kick_inflight, 1) &&
		    smp_call_function_single_async(c->linux_cpu, &c->kick_csd))
			atomic_set(&c->kick_inflight, 0);
	}
	rcu_read_unlock();
}
EXPORT_SYMBOL(bh_kick);

void bh_set_polling_mask(struct bh_instance *inst, volatile bh_u64 *mask)
{
	if (inst)
		WRITE_ONCE(inst->polling_mask, mask);
}
EXPORT_SYMBOL(bh_set_polling_mask);

static unsigned int idle_poll_us = 100;
module_param(idle_poll_us, uint, 0644);
MODULE_PARM_DESC(idle_poll_us, "longest poll for a wakeup before an idle foreign CPU sleeps, in microseconds (0: none, default: 100)");
#define BH_POLL_START_US	10

static bool bh_idle_ready(struct bh_cpu *c, u64 now, bh_u64 tsc_deadline, const volatile unsigned int *wake)
{
	return READ_ONCE(c->kicked) || READ_ONCE(c->stop) || (wake && *wake) || (tsc_deadline && now >= tsc_deadline);
}

static bool bh_idle_poll(struct bh_cpu *c, bh_u64 tsc_deadline, const volatile unsigned int *wake)
{
	struct bh_instance *inst = c->inst;
	volatile bh_u64 *pm = inst ? READ_ONCE(inst->polling_mask) : NULL;
	u64 bit = (pm && c->guest_cpu >= 0 && c->guest_cpu < 64) ? (1ULL << c->guest_cpu) : 0;
	u64 end = rdtsc() + c->poll_cycles;
	bool ready = false;

	WRITE_ONCE(c->polling, 1);
	if (bit)
		__atomic_fetch_or(pm, bit, __ATOMIC_RELAXED);
	smp_mb();
	for (;;) {
		u64 now = rdtsc();

		ready = bh_idle_ready(c, now, tsc_deadline, wake);
		if (ready || now >= end || need_resched())
			break;
		cpu_relax();
	}
	if (bit)
		__atomic_fetch_and(pm, ~bit, __ATOMIC_RELAXED);
	WRITE_ONCE(c->polling, 0);
	smp_mb();
	return ready;
}

void bh_idle(struct bh_instance *inst, int cpu, bh_u64 tsc_deadline, const volatile unsigned int *wake)
{
	struct bh_cpu *c = bh_inst_cpu(inst, cpu);
	u64 max = (u64)READ_ONCE(idle_poll_us) * tsc_khz / 1000, slept;

	if (!c)
		return;
	WRITE_ONCE(c->idling, 1);
	smp_mb();
	preempt_enable();
	local_irq_enable();
	c->poll_cycles = min(c->poll_cycles, max);
	if (c->poll_cycles && bh_idle_poll(c, tsc_deadline, wake))
		goto out;
	slept = rdtsc();
	for (;;) {
		u64 now = rdtsc();
		ktime_t t;

		set_current_state(TASK_INTERRUPTIBLE);
		if (READ_ONCE(c->kicked) || READ_ONCE(c->stop) || (wake && *wake) || (tsc_deadline && now >= tsc_deadline))
			break;
		if (tsc_deadline && now < tsc_deadline) {
			t = ns_to_ktime(tsc_to_ns(tsc_deadline - now));
			schedule_hrtimeout_range(&t, 20000, HRTIMER_MODE_REL);
		} else if (!tsc_deadline) {
			t = ns_to_ktime(tsc_to_ns(tsc_khz * 4ULL));
			schedule_hrtimeout_range(&t, 20000, HRTIMER_MODE_REL);
			break;
		} else {
			break;
		}
	}
	if (max) {
		slept = rdtsc() - slept;
		if (slept <= max)
			c->poll_cycles = c->poll_cycles ? min(c->poll_cycles * 2, max) :
				min(max, (u64)BH_POLL_START_US * tsc_khz / 1000);
		else
			c->poll_cycles /= 2;
	}
out:
	__set_current_state(TASK_RUNNING);
	WRITE_ONCE(c->kicked, 0);
	local_irq_disable();
	preempt_disable();
	WRITE_ONCE(c->idling, 0);
}
EXPORT_SYMBOL(bh_idle);

static enum hrtimer_restart bh_timer_fn(struct hrtimer *t)
{
	struct bh_cpu *c = container_of(t, struct bh_cpu, timer);
	void (*fire)(struct bh_instance *, int) = READ_ONCE(c->fire);
	struct bh_instance *inst = READ_ONCE(c->inst);

	if (fire && inst)
		fire(inst, c->guest_cpu);
	if (inst)
		bh_kick(inst, c->guest_cpu);
	return HRTIMER_NORESTART;
}

void bh_timer_set(struct bh_instance *inst, int cpu, bh_u64 tsc_deadline, void (*fire)(struct bh_instance *inst, int cpu))
{
	struct bh_cpu *c = bh_inst_cpu(inst, cpu);
	u64 now = rdtsc();

	if (!c)
		return;
	if (!tsc_deadline) {
		hrtimer_try_to_cancel(&c->timer);
		return;
	}
	WRITE_ONCE(c->fire, fire);
	hrtimer_start(&c->timer, ns_to_ktime(tsc_deadline > now ? tsc_to_ns(tsc_deadline - now) : 0),
		      HRTIMER_MODE_REL_PINNED_HARD);
}
EXPORT_SYMBOL(bh_timer_set);

int bh_cpu_init(void)
{
	int i;

	bitmap_zero(bh_linux_cpu_claimed, NR_CPUS);
	for (i = 0; i < BH_MAX_CPUS; i++) {
		bh_cpu_slots[i].wslot = i;
		bh_cpu_slots[i].guest_cpu = -1;
		bh_cpu_slots[i].linux_cpu = -1;
		bh_cpu_slots[i].inst = NULL;
		hrtimer_setup(&bh_cpu_slots[i].timer, bh_timer_fn, CLOCK_MONOTONIC, HRTIMER_MODE_REL_PINNED_HARD);
		INIT_CSD(&bh_cpu_slots[i].kick_csd, bh_kick_ipi, &bh_cpu_slots[i]);
	}
	timer_setup(&bh_watch_timer, bh_watch_tick, TIMER_PINNED);
	timer_setup(&bh_early_timer, bh_early_kick, TIMER_PINNED);
	hrtimer_setup(&bh_early_hrtimer, bh_early_fire, CLOCK_MONOTONIC, HRTIMER_MODE_REL_PINNED_HARD);
	WRITE_ONCE(early_ready, true);
	nmi_registered = !register_nmi_handler(NMI_LOCAL, bh_cpu_nmi, 0, BH_NAME);
	if (!nmi_registered)
		bh_log(NULL, "could not register an NMI handler: a foreign CPU that does not stop cannot be recalled");
	return 0;
}

void bh_cpu_exit(void)
{
	int i;

	bh_watch_block(true);
	if (nmi_registered)
		unregister_nmi_handler(NMI_LOCAL, BH_NAME);
	nmi_registered = false;
	for (i = 0; i < BH_MAX_CPUS; i++)
		hrtimer_cancel(&bh_cpu_slots[i].timer);
}
