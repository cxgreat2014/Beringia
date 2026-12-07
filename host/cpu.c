// SPDX-License-Identifier: GPL-2.0-only
/*
 * Foreign CPUs: one kernel thread per foreign CPU, bound to a Linux CPU; idle waits, kicks, one-shot timers, yields,
 * and the stop. (docs/architecture.md, sections 5 and 6)
 */
#include <linux/kernel.h>
#include <linux/module.h>
#include <linux/kthread.h>
#include <linux/sched.h>
#include <linux/sched/task.h>
#include <linux/hrtimer.h>
#include <linux/timer.h>
#include <linux/spinlock.h>
#include <linux/completion.h>
#include <linux/delay.h>
#include <linux/smp.h>
#include <linux/atomic.h>
#include <linux/rcupdate.h>
#include <linux/jiffies.h>
#include <linux/ktime.h>
#include <asm/tsc.h>
#include <asm/apic.h>
#include <asm/nmi.h>
#include "internal.h"
#include "arch/x86_64/world.h"

struct bh_cpu {
	struct task_struct *thread;	/* bh_kick reads it under rcu_read_lock; the stop clears it, then waits for RCU */
	struct completion done;
	struct bh_world_start st;
	bh_hostcall_fn fn;
	int linux_cpu;
	int running;
	int prepared;			/* thread created and bound, not woken: CPU_START only wakes it */
	u64 wake_ns;			/* ktime of the wake: the thread logs wake-to-run latency */
	int stop;
	int kicked;
	int polling;			/* in bh_idle's poll: a kick needs no interrupt (bh_kick) */
	int idling;			/* in bh_idle, polling or asleep: the watch does not count it as held in a host call */
	u64 poll_cycles;		/* bh_idle's adaptive poll window, TSC cycles (idle_poll_us) */
	struct hrtimer timer;
	void (*fire)(int cpu);
	long result;
	call_single_data_t kick_csd;	/* bh_kick's interrupt for a CPU that is running, not idle */
	atomic_t kick_inflight;		/* kick_csd is queued: it takes one sender at a time */
	atomic_t nmi_pending;		/* recall NMIs sent to it that nobody has claimed yet */
	/* how many of them (or diagnostic ones) found it in Linux (bh_cpu_nmi), and where. It only grows, for the module's
	 * life: each reader keeps the count it has reported (bh_cpu_report_nmi), so a restart never repeats an old one. */
	unsigned int nmi_seen;
	unsigned long nmi_ip, nmi_flags;
	atomic_t diag_pending;		/* the watch's diagnostic NMI sent to it, not claimed yet (0 or 1; expires a tick on) */
	atomic_t diag_forwarded;	/* diagnostic NMIs its handler claimed: each came in a host call that was only that */
};

static struct bh_cpu cpus[BH_MAX_CPUS];

/*
 * The recall. A foreign CPU that is in the foreign world and has made no host call for this long since
 * bh_cpu_stop_all asked it to stop is sent an NMI, the only interrupt that reaches a CPU running with interrupts off.
 * The NMI enters the foreign kernel's NMI handler, whose hosted path forwards it like any other vector (a host call);
 * the module's handler claims it (bh_cpu_claim_recall_nmi) and ends the run on that CPU, which returns to Linux.
 *
 * Only such a CPU: an NMI that arrives during a world switch can kill the CPU or reset the VM (world_asm.S), and a CPU
 * that still makes host calls does not need one, because every host call after the stop ends its run. Its host-call
 * count (BHW_CALLS) is taken in the foreign world before any switch, so a count that has not moved for a whole second,
 * with the CPU in the foreign world, means it is not switching. A CPU stuck in Linux gets none either: there is
 * nothing for the NMI to do, and it could arrive just as the CPU switches back. 0: never send one, and wait for the
 * thread as long as it takes (as before). The run-time watch's diagnostic NMIs (wedge_nmis, below) are sent under the
 * same guard (bh_cpu_send_nmi), after the same test, except that the watch does not count as movement a host call
 * that only forwarded one of its own NMIs; and never to a CPU still on the host's boot IDT.
 */
static unsigned int recall_secs = 5;
module_param(recall_secs, uint, 0644);
MODULE_PARM_DESC(recall_secs, "seconds a stopping foreign CPU may make no host call before it is recalled with an NMI (0: never)");
/* Then wait as before: an NMI does nothing to a foreign kernel that is in its own NMI handler, or wedged in a way
 * that its NMI handler cannot get past (bh_tidt_other, a corrupt stack). */
#define BH_RECALL_NMIS		3
#define BH_RECALL_INTERVAL	2	/* seconds without a host call between them */
static bool nmi_registered;

/*
 * The run-time watch. A CPU that wedges in the foreign world while it runs, with interrupts off, is seen by nothing
 * else: the recall only looks once a stop has begun, and the RCU stall that follows says no more than that its Linux
 * CPU took no tick. So once a second every running CPU is judged as the recall judges a stopping one: in the foreign
 * world, with a host-call count that has not moved. After wedge_secs such seconds in a row it is reported (A), with
 * what every other running CPU did in the same second (M), and again when it makes host calls again (R). A CPU that
 * stays in Linux in one host call that long, and is not idle in bh_idle, is logged once (B).
 * The timer is pinned to Linux CPU 0: the foreign CPUs run on Linux CPUs 1 and up, and a timer on one of them would
 * stop with it. A stop (bh_cpu_stop_all) stops the watch first, so that it and the recall never look at a CPU at once.
 *
 * To learn where a reported CPU is, the watch also sends it up to wedge_nmis diagnostic NMIs, one a tick while it stays
 * wedged (N), under exactly the recall's guard (bh_cpu_send_nmi), and none while it is still on the host's boot IDT,
 * where an NMI would end its run (an early-boot wedge: logged once). The foreign kernel's NMI handler forwards each as a
 * host call; the handler claims it (bh_cpu_claim_diag_nmi), notes where the kernel was, and lets it go on. That host
 * call is the NMI's, not the kernel's, so it does not end the stretch. One that nobody claimed by the next tick is
 * given up (L): a later NMI is Linux's own (a backtrace request), never taken for it.
 */
static unsigned int wedge_secs = 3;
module_param(wedge_secs, uint, 0644);
MODULE_PARM_DESC(wedge_secs, "seconds a running foreign CPU may stay in the foreign world without a host call before the watch reports it (0: no watch)");
static unsigned int wedge_nmis = 3;
module_param(wedge_nmis, uint, 0644);
MODULE_PARM_DESC(wedge_nmis, "diagnostic NMIs the watch sends, one a second, to a CPU it reports, to learn where the foreign kernel is (0: none)");

/*
 * The placement boot.sh already gives the loader (linux_cpu=, ncpus=), repeated here so every AP's thread can be
 * created and bound at module load, before the guest starts any CPU: see bh_cpu_prepare. 0 ncpus: not told, and
 * threads are created at their CPU_START as before.
 */
static unsigned int bh_first_linux_cpu = (unsigned int)-1;
static unsigned int bh_ncpus_param;
module_param_named(linux_cpu, bh_first_linux_cpu, uint, 0444);
MODULE_PARM_DESC(linux_cpu, "Linux CPU of foreign CPU 0 (boot.sh passes the loader's linux_cpu)");
module_param_named(ncpus, bh_ncpus_param, uint, 0444);
MODULE_PARM_DESC(ncpus, "foreign CPUs this instance starts (boot.sh passes the loader's ncpus): their threads are prepared at load");

static u64 tsc_to_ns(u64 cycles)
{
	return mul_u64_u32_div(cycles, 1000000, tsc_khz);
}

static int bh_cpu_thread(void *arg)
{
	struct bh_cpu *c = arg;
	int index = c - cpus;

	/* A prepared thread woken by the stop (it never ran the world) leaves at once, without entering it. */
	if (READ_ONCE(c->stop) || kthread_should_stop()) {
		c->running = 0;
		c->prepared = 0;
		complete_all(&c->done);
		return 0;
	}
	/* where the thread really runs (bound by kthread_bind): the record that two instances keep to their own CPUs.
	 * The wake-to-run time is what the guest's 10 s CPU bring-up waits on (XNU mp_wait_for_cpu_up): it must be
	 * microseconds to milliseconds, whatever the host's load. */
	bh_logf("cpu %d: thread on Linux CPU %d (%llu us after the wake)", index, raw_smp_processor_id(),
		c->wake_ns ? (ktime_get_ns() - c->wake_ns) / 1000 : 0);
	c->result = bh_world_run(index, c->st.cr3, c->st.rip, c->st.rsp, c->st.rdi, c->st.rsi, c->fn);
	bh_logf("cpu %d: left the foreign world (%ld)", index, c->result);
	c->running = 0;
	c->prepared = 0;
	/* complete_all: done for good until the next start, however many times it is waited for or tested (the stop
	 * waits, then tests every CPU again, and a wait would otherwise use the completion up) */
	complete_all(&c->done);
	return 0;
}

/*
 * The tasks are kept (get_task_struct) until here: bh_kick may still hold one under rcu_read_lock. A thread that has
 * completed its done may still be on its way out through this module's code (bh_cpu_thread's return); kthread_stop
 * waits until it has exited, so the module cannot be freed under it.
 */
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

/* Take back a CPU's thread that has ended (or is ending): its timer first, which kicks it and calls fire. */
static struct task_struct *bh_cpu_detach(struct bh_cpu *c)
{
	struct task_struct *t = c->thread;

	hrtimer_cancel(&c->timer);
	WRITE_ONCE(c->fire, NULL);
	WRITE_ONCE(c->thread, NULL);
	c->prepared = 0;
	return t;
}

/*
 * Wait (until end, in jiffies) for a kick's interrupt that is still queued to have run: its csd must not be queued
 * again while it is (a cycle in that CPU's call list), and its function must not outlive the module. If it does not
 * run, the flag stays set and kicks to that CPU go without an interrupt (it still sees them at its next tick).
 */
static void bh_cpu_drain_kick(int i, unsigned long end)
{
	while (atomic_read(&cpus[i].kick_inflight) && time_before(jiffies, end))
		msleep(1);
	if (atomic_read(&cpus[i].kick_inflight))
		bh_logf("cpu %d: its kick interrupt is still queued after the stop", i);
}

/*
 * Create a foreign CPU's thread ahead of the start that needs it, bound and not yet running. The guest's bring-up
 * polls cpu_running for 10 s (XNU mp_wait_for_cpu_up) as if it were waiting for hardware; here there is none, and
 * kthread_create can sleep behind kthreadd, so a thread created inside CPU_START may miss that window when the host
 * is busy. Prepared at load (bh_cpu_init, with linux_cpu=/ncpus= from boot.sh) or at the first start that finds no
 * thread, later starts are a wake: the only latency left is the scheduler's, microseconds to milliseconds.
 */
static bool bh_cpu_prepare(int cpu, int linux_cpu)
{
	struct bh_cpu *c = &cpus[cpu];
	struct task_struct *t;
	u64 t0;

	if (cpu < 0 || cpu >= BH_MAX_CPUS || linux_cpu < 0 || !cpu_online(linux_cpu))
		return false;
	if (c->thread)
		return false;
	t0 = ktime_get_ns();
	t = kthread_create(bh_cpu_thread, c, BH_NAME "/%d", cpu);	/* beringia1/N for instance 1 */
	if (IS_ERR(t))
		return false;
	kthread_bind(t, linux_cpu);
	/* bh_kick may still wake it after it has ended (its timer, a kick from another CPU): keep the task until the stop */
	get_task_struct(t);
	c->linux_cpu = linux_cpu;
	c->stop = 0;
	c->kicked = 0;
	c->running = 0;
	c->prepared = 1;
	c->wake_ns = 0;
	atomic_set(&c->nmi_pending, 0);
	init_completion(&c->done);
	WRITE_ONCE(c->thread, t);
	bh_logf("cpu %d: prepared on Linux CPU %d in %llu us", cpu, linux_cpu, (ktime_get_ns() - t0) / 1000);
	return true;
}

/* The watch (wedge_secs). */
static struct timer_list bh_watch_timer;
static struct timer_list bh_early_timer;	/* debug_early_nmis (below): starts its sampling on Linux CPU 0 */
static struct hrtimer bh_early_hrtimer;		/* debug_early_nmis: the sampling, pinned to Linux CPU 0 */
static DEFINE_SPINLOCK(bh_watch_lock);	/* arming the timer: bh_cpu_start, the tick's own re-arm and the stop */
static bool watch_blocked;		/* a stop is under way, or the module is leaving: the timer is not armed */
static atomic_t watch_reports;		/* A lines since the module was loaded */
static atomic_t watch_boot_idt_skips;	/* stretches whose diagnostic NMIs were held back: on the host's boot IDT */

/* Its view of each CPU from tick to tick: only the tick uses it, and the stop while the timer is stopped. */
static struct bh_watch_view {
	u64 calls;			/* host-call count at the last tick */
	unsigned int forwarded;		/* diag_forwarded at the last tick */
	unsigned int quiet, held;	/* ticks in a row without a host call: in the foreign world; in Linux, not idle */
	bool reported, held_reported;	/* this stretch was logged: A (counted; R when it ends), B */
	unsigned int nmis;		/* diagnostic NMIs sent in this stretch (wedge_nmis) */
	bool diag_sent;			/* one was sent at the last tick: claimed by now, or given up (L) */
	bool boot_idt;			/* this stretch's were held back: it is on the host's boot IDT (logged once) */
	unsigned int seen;		/* NMIs bh_cpu_nmi reported */
} wviews[BH_MAX_CPUS];

/* One tick's look at every CPU, all taken before any is judged: the lines of one tick describe the same moment. */
static struct bh_watch_snap {
	u64 calls, delta;
	unsigned int forwarded;
	bool on, foreign;
	bool moved;			/* host calls of the foreign kernel's own: more than its forwarded diagnostic NMIs */
} wsnap[BH_MAX_CPUS];

static bool bh_cpu_send_nmi(int i, u64 calls, atomic_t *pending);
static void bh_cpu_report_nmi(int i, unsigned int *seen);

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

/* Forget what the watch saw: a CPU's next stretch is counted from its host-call count, and NMI count, now. */
static void bh_watch_forget(int i, u64 calls)
{
	memset(&wviews[i], 0, sizeof(wviews[i]));
	wviews[i].calls = calls;
	wviews[i].forwarded = atomic_read(&cpus[i].diag_forwarded);
	wviews[i].seen = READ_ONCE(cpus[i].nmi_seen);	/* never report an old one again */
}

/*
 * The diagnostic NMI sent at the last tick is claimed by now (it takes microseconds), or it never will be: give it up,
 * so that it cannot take an NMI of Linux's own for it later. Pending only ever between a send and the next tick.
 */
static void bh_watch_expire(int i, struct bh_watch_view *v)
{
	if (!v->diag_sent)
		return;
	v->diag_sent = false;
	if (atomic_xchg(&cpus[i].diag_pending, 0) > 0)
		bh_logf("cpu %d: its diagnostic NMI was never claimed", i);
}

/* A CPU wedged for wedge_secs or more: one diagnostic NMI this tick, while fewer than wedge_nmis went this stretch. */
static void bh_watch_send_diag(int i, struct bh_watch_view *v, u64 calls)
{
	unsigned int max = READ_ONCE(wedge_nmis);

	if (!nmi_registered || v->nmis >= max)
		return;
	/*
	 * Not on the host's boot IDT (an early-boot kernel): there an NMI is an exception, which ends the run
	 * (BH_HC_TRAP). The IDT is the one saved at its last host call: one it loaded since is skipped too, which is safe,
	 * and a host call that would save a newer one ends the stretch.
	 */
	if (bh_world_on_boot_idt(&bh_worlds[i])) {
		if (!v->boot_idt) {
			v->boot_idt = true;
			atomic_inc(&watch_boot_idt_skips);
			bh_logf("cpu %d: still on the host's boot IDT: no diagnostic NMI", i);
		}
		return;
	}
	if (bh_cpu_send_nmi(i, calls, &cpus[i].diag_pending)) {
		v->nmis++;
		v->diag_sent = true;
		bh_logf("cpu %d: sent a diagnostic NMI to Linux CPU %d (%u of %u)", i, cpus[i].linux_cpu, v->nmis, max);
	} else {
		bh_logf("cpu %d: moved just before its diagnostic NMI: not sent", i);
	}
}

/* Linux CPU 0's timer, once a second while any CPU runs. */
static void bh_watch_tick(struct timer_list *unused)
{
	unsigned int limit = READ_ONCE(wedge_secs);
	bool any = false;
	int i, j;

	for (i = 0; i < BH_MAX_CPUS; i++) {
		struct bh_watch_snap *s = &wsnap[i];

		s->on = limit && READ_ONCE(cpus[i].running) && !READ_ONCE(cpus[i].stop);
		s->calls = READ_ONCE(bh_worlds[i].calls);
		s->forwarded = atomic_read(&cpus[i].diag_forwarded);
		s->foreign = READ_ONCE(bh_worlds[i].in_foreign);
		s->delta = s->calls - wviews[i].calls;
		s->moved = s->delta > (u64)(s->forwarded - wviews[i].forwarded);
	}
	for (i = 0; i < BH_MAX_CPUS; i++) {
		struct bh_watch_snap *s = &wsnap[i];
		struct bh_watch_view *v = &wviews[i];

		bh_watch_expire(i, v);
		if (!s->on) {
			/* no longer watched (it stopped running): what its last NMI found, and every A its end */
			if (v->nmis)
				bh_cpu_report_nmi(i, &v->seen);
			if (v->reported && s->moved)
				bh_logf("cpu %d: host calls again after %u s in the foreign world without one", i, v->quiet);
			else if (v->reported)
				bh_logf("cpu %d: no longer watched after %u s in the foreign world without a host call", i,
					v->quiet);
			bh_watch_forget(i, s->calls);
			continue;
		}
		bh_cpu_report_nmi(i, &v->seen);
		if (!s->moved && s->foreign) {
			v->quiet++;
			if (!v->reported && v->quiet >= limit) {
				v->reported = true;
				atomic_inc(&watch_reports);
				bh_logf("cpu %d: in the foreign world and no host call for %u s while running (Linux CPU %d)",
					i, v->quiet, READ_ONCE(cpus[i].linux_cpu));
				for (j = 0; j < BH_MAX_CPUS; j++)
					if (j != i && wsnap[j].on)
						bh_logf("cpu %d:   meanwhile %s, %llu host call(s) in the last second", j,
							wsnap[j].foreign ? "in the foreign world" : "in Linux, in a host call",
							wsnap[j].delta);
			}
			if (v->quiet >= limit)
				bh_watch_send_diag(i, v, s->calls);
		} else if (!s->moved && !READ_ONCE(cpus[i].idling)) {
			v->held++;
			if (!v->held_reported && v->held >= limit) {
				v->held_reported = true;
				bh_logf("cpu %d: in Linux in one host call (nr %llu) for %u s while running", i,
					READ_ONCE(bh_worlds[i].nr), v->held);
			}
		} else {
			if (v->reported)
				bh_logf("cpu %d: host calls again after %u s in the foreign world without one", i, v->quiet);
			v->quiet = 0;
			v->held = 0;
			v->reported = false;
			v->held_reported = false;
			v->nmis = 0;	/* a new stretch gets its own NMIs; diag_pending is 0: expired above */
			v->boot_idt = false;
		}
		v->calls = s->calls;
		v->forwarded = s->forwarded;
	}
	/* whether to go on, decided under the lock: a bh_cpu_start that found the timer pending relies on this tick */
	spin_lock(&bh_watch_lock);
	for (i = 0; i < BH_MAX_CPUS && !any; i++)
		any = READ_ONCE(cpus[i].running);
	if (any && !watch_blocked)
		mod_timer(&bh_watch_timer, jiffies + HZ);
	spin_unlock(&bh_watch_lock);
}

/* After a start: run the watch if it is not running (it stops by itself once no CPU runs). */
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

/* Stop the watch and keep it stopped (a stop, the module's exit), or let starts run it again. */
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

/*
 * Debug: fault injection into the foreign kernel's NMI path early in a CPU's life, where a kernel that is not ready
 * for one loses the CPU or the VM (docs/debugging.md, "The run-time wedge watch"). debug_early_nmis=K sends each
 * running CPU K NMIs from its first host call seen off the host's boot IDT on: for XNU an application processor's
 * first console line in i386_init_slave, and CPU 0's first in i386_init, both long before the CPU first runs a user
 * thread. Each counts as a diagnostic NMI, so the foreign kernel's module claims it and logs where the CPU was (the
 * loader's D line); the next one waits until it is claimed, and one unclaimed 2 ms on is given up.
 *
 * The recall's guard (bh_cpu_send_nmi) is not enough here: it trusts a host-call count that has not moved for seconds,
 * and the trampoline counts a call before it saves the foreign world's state (world_asm.S), so a busy CPU passes the
 * check in the middle of a call, and the NMI then nests a host call in the one being saved. So a CPU is sampled every
 * BH_EARLY_PERIOD_NS from Linux CPU 0 and sent one only after BH_EARLY_QUIET samples in a row in the foreign world with
 * the same count (1 ms, far longer than a trampoline pass), then under the guard. Still debug only: a vCPU the
 * hypervisor deschedules inside the trampoline for longer, or a host call that starts while the NMI is on its way,
 * can be hit. Writable while the run goes (it starts at the write, or at the next CPU start); once per start of a
 * CPU; never during a stop. To aim at a later stretch of one CPU's life: debug_early_nmis_cpu=N leaves the others alone,
 * and debug_early_nmis_from=C arms a CPU only once its host-call count has reached C (for XNU's CPU 0, whose early host
 * calls are console lines in a fixed order, a count is a place in its boot). A stretch with a host call every few
 * hundred microseconds has no 1 ms gap: debug_early_nmis_quiet=Q asks for Q samples instead of BH_EARLY_QUIET, at a
 * higher risk of the above. Write these before debug_early_nmis.
 */
#define BH_EARLY_PERIOD_NS	250000
#define BH_EARLY_QUIET		4
#define BH_EARLY_CLAIM		8	/* samples (2 ms) an NMI may stay unclaimed */
static unsigned int debug_early_nmis;
static bool early_ready;			/* both set up (bh_cpu_init): a write at insmod comes before */
static struct bh_early {
	bool armed;			/* a host call off the boot IDT was seen */
	unsigned int sent;		/* NMIs sent since the CPU's start */
	unsigned int waiting;		/* samples the last one has been pending (0: none pending) */
	unsigned int quiet;		/* samples in a row in the foreign world with the count below */
	u64 calls;
} early[BH_MAX_CPUS];

/* From any CPU: start the sampling on Linux CPU 0 (bh_early_kick runs there and starts the pinned hrtimer). */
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
MODULE_PARM_DESC(debug_early_nmis, "debug: NMIs sent to each foreign CPU from its first host call off the host's boot IDT on, each after 1 ms without a host call (0: none)");
static int debug_early_nmis_cpu = -1;
module_param(debug_early_nmis_cpu, int, 0644);
MODULE_PARM_DESC(debug_early_nmis_cpu, "debug: debug_early_nmis only for this foreign CPU (-1: every one)");
static unsigned int debug_early_nmis_from;
module_param(debug_early_nmis_from, uint, 0644);
MODULE_PARM_DESC(debug_early_nmis_from, "debug: debug_early_nmis arms a CPU only once its host-call count has reached this (0: at its first host call off the host's boot IDT)");
static unsigned int debug_early_nmis_quiet = BH_EARLY_QUIET;
module_param(debug_early_nmis_quiet, uint, 0644);
MODULE_PARM_DESC(debug_early_nmis_quiet, "debug: 250 us samples in a row without a host call before each early NMI (default 4: 1 ms; 0 counts as 1)");

/* Hard interrupt context on Linux CPU 0: takes no lock (the watch's tick holds bh_watch_lock without disabling them). */
static enum hrtimer_restart bh_early_fire(struct hrtimer *t)
{
	unsigned int k = READ_ONCE(debug_early_nmis);
	bool more = false;
	int i;

	for (i = 0; i < BH_MAX_CPUS && k; i++) {
		struct bh_early *e = &early[i];
		struct bh_world *w = &bh_worlds[i];
		u64 calls;

		if (!READ_ONCE(cpus[i].running) || READ_ONCE(cpus[i].stop) || (e->sent >= k && !e->waiting))
			continue;
		if (READ_ONCE(debug_early_nmis_cpu) >= 0 && READ_ONCE(debug_early_nmis_cpu) != i)
			continue;
		more = true;
		if (e->waiting) {
			if (atomic_read(&cpus[i].diag_pending) <= 0) {
				e->waiting = 0;
			} else if (++e->waiting > BH_EARLY_CLAIM) {
				e->waiting = 0;
				if (atomic_xchg(&cpus[i].diag_pending, 0) > 0)
					bh_logf("cpu %d: debug: early NMI %u was never claimed (debug_early_nmis)", i, e->sent);
			}
			continue;
		}
		calls = READ_ONCE(w->calls);
		if (!e->armed) {
			if (!calls || calls < READ_ONCE(debug_early_nmis_from) || bh_world_on_boot_idt(w))
				continue;
			e->armed = true;
			bh_logf("cpu %d: debug: early NMIs from host call %llu, the first seen off the host's boot IDT (debug_early_nmis)",
				i, calls);
		}
		if (!READ_ONCE(w->in_foreign) || calls != e->calls) {
			e->calls = calls;
			e->quiet = 0;
			continue;
		}
		if (++e->quiet < max(READ_ONCE(debug_early_nmis_quiet), 1U) || !nmi_registered)
			continue;
		e->quiet = 0;
		if (bh_cpu_send_nmi(i, calls, &cpus[i].diag_pending)) {
			e->sent++;
			e->waiting = 1;
			/*
			 * Hard interrupt context: a line for every NMI made this CPU the console's printer for everyone's
			 * lines, interrupts off, with thousands of NMIs (2026-12-07, Linux CPU 0 in hvc_console_print from
			 * here until the soft-lockup panic). The first three and the last are enough; the loader's D line
			 * says where each one landed.
			 */
			if (e->sent <= 3 || e->sent == k)
				bh_logf("cpu %d: debug: early NMI %u of %u sent to Linux CPU %d after host call %llu (debug_early_nmis)",
					i, e->sent, k, cpus[i].linux_cpu, calls);
		}
	}
	if (!more || READ_ONCE(watch_blocked))
		return HRTIMER_NORESTART;
	hrtimer_forward_now(t, ns_to_ktime(BH_EARLY_PERIOD_NS));
	return HRTIMER_RESTART;
}

int bh_cpu_start(int cpu, int linux_cpu, const struct bh_world_start *st, bh_hostcall_fn fn)
{
	struct bh_cpu *c;
	struct task_struct *t;
	bool prepared;

	if (cpu < 0 || cpu >= BH_MAX_CPUS || !cpu_online(linux_cpu))
		return -EINVAL;
	c = &cpus[cpu];
	if (READ_ONCE(c->running))
		return -EBUSY;
	if (c->thread && !c->prepared) {	/* a thread of this CPU that ended without a bh_cpu_stop_all */
		wait_for_completion(&c->done);
		t = bh_cpu_detach(c);
		bh_cpu_put_tasks(&t, 1);
		bh_cpu_drain_kick(cpu, jiffies + HZ);
	}
	prepared = c->thread != NULL;
	if (!prepared && !bh_cpu_prepare(cpu, linux_cpu))
		return -ENOMEM;
	c->st = *st;
	c->fn = fn;
	c->linux_cpu = linux_cpu;
	c->stop = 0;
	c->kicked = 0;
	atomic_set(&c->nmi_pending, 0);
	c->wake_ns = ktime_get_ns();
	c->prepared = 0;
	memset(&early[cpu], 0, sizeof(early[cpu]));	/* debug_early_nmis: this start's */
	smp_wmb();					/* before the tick can see it running */
	WRITE_ONCE(c->running, 1);
	wake_up_process(c->thread);
	bh_logf("cpu %d: start on Linux CPU %d (thread was %s)", cpu, linux_cpu, prepared ? "prepared" : "just created");
	bh_watch_arm();
	bh_early_arm();
	return 0;
}
EXPORT_SYMBOL(bh_cpu_start);

int bh_stop_requested(int cpu)
{
	return READ_ONCE(cpus[cpu].stop);
}
EXPORT_SYMBOL(bh_stop_requested);

int bh_cpu_claim_recall_nmi(int cpu)
{
	return cpu >= 0 && cpu < BH_MAX_CPUS && atomic_dec_if_positive(&cpus[cpu].nmi_pending) >= 0;
}
EXPORT_SYMBOL(bh_cpu_claim_recall_nmi);

/*
 * From the CPU's own host-call handler: the host call that brought the NMI is the NMI's, which the watch discounts. A
 * software NMI that debug_hc_nmi (world.c) injected into a host call is claimed here too.
 */
int bh_cpu_claim_diag_nmi(int cpu)
{
	if (cpu < 0 || cpu >= BH_MAX_CPUS ||
	    (atomic_dec_if_positive(&cpus[cpu].diag_pending) < 0 && !bh_world_claim_dbg_nmi(cpu)))
		return 0;
	atomic_inc(&cpus[cpu].diag_forwarded);
	return 1;
}
EXPORT_SYMBOL(bh_cpu_claim_diag_nmi);

/*
 * NMI context, on any CPU, for every NMI Linux takes: claim one that bh_cpu_recall or the watch sent to a CPU that
 * turned out to be in Linux after all (it left the foreign world just then), and keep where it was for the log. Only
 * as many as were sent, so Linux's own NMIs (a backtrace request) still reach their handlers. Nothing here may take a
 * lock or log: the NMI may have interrupted either.
 */
static int bh_cpu_nmi(unsigned int type, struct pt_regs *regs)
{
	int me = smp_processor_id(), i;

	for (i = 0; i < BH_MAX_CPUS; i++) {
		struct bh_cpu *c = &cpus[i];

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

/*
 * Send an NMI (the recall's, or the watch's diagnostic one: pending is the count its claim takes), if the CPU is still
 * where the samples saw it: in the foreign world with the same host-call count. Checked again right before the NMI,
 * with nothing of this CPU's in between (interrupts off): logging or anything else in between can take long enough
 * for the CPU to start a host call, and an NMI that lands in its world switch can kill it (world_asm.S). Returns
 * whether it was sent.
 */
static bool bh_cpu_send_nmi(int i, u64 calls, atomic_t *pending)
{
	struct bh_cpu *c = &cpus[i];
	struct bh_world *w = &bh_worlds[i];
	unsigned long flags;
	bool sent = false;

	atomic_inc(pending);
	smp_mb__after_atomic();		/* the count before the NMI (its handler on that CPU reads it) and the check */
	local_irq_save(flags);
	if (READ_ONCE(w->calls) == calls && READ_ONCE(w->in_foreign)) {
		apic->send_IPI(c->linux_cpu, NMI_VECTOR);
		sent = true;
	}
	local_irq_restore(flags);
	if (!sent)
		atomic_dec_if_positive(pending);	/* never below 0: a Linux NMI may have been claimed meanwhile */
	return sent;
}

static bool bh_cpu_recall(int i, u64 calls)
{
	return bh_cpu_send_nmi(i, calls, &cpus[i].nmi_pending);
}

static atomic_t nmi_reports;	/* lines bh_cpu_report_nmi printed (bh_cpu_nmi_reports, for the self-test) */

unsigned int bh_cpu_nmi_reports(void)
{
	return atomic_read(&nmi_reports);
}

/* What bh_cpu_nmi saw since the last call (*seen: how many NMIs were reported already). */
static void bh_cpu_report_nmi(int i, unsigned int *seen)
{
	struct bh_cpu *c = &cpus[i];
	unsigned int n = READ_ONCE(c->nmi_seen);

	if (n == *seen)
		return;
	*seen = n;
	smp_rmb();
	atomic_inc(&nmi_reports);
	bh_logf("cpu %d: an NMI found Linux CPU %d in Linux, at %pS with interrupts %s", i, c->linux_cpu,
		(void *)c->nmi_ip, (c->nmi_flags & X86_EFLAGS_IF) ? "on" : "off");
}

/* Ask every running CPU that has not been asked yet: also one that another CPU started after the stop began. */
static void bh_cpu_ask_stop(void)
{
	int i;

	for (i = 0; i < BH_MAX_CPUS; i++) {
		if (!READ_ONCE(cpus[i].running) || READ_ONCE(cpus[i].stop))
			continue;
		WRITE_ONCE(cpus[i].stop, 1);
		bh_kick(i);
	}
}

/* bh_cpu_stop_all's view of each CPU while it waits (one stop at a time: the modules' exit, the self-test) */
static struct bh_stop_view {
	u64 calls;			/* host-call count at the last sample */
	unsigned int quiet;		/* samples in a row (a second or more apart) in the foreign world without a host call */
	unsigned int nmis, seen;	/* recall NMIs sent; NMIs bh_cpu_nmi reported */
	bool back;
} views[BH_MAX_CPUS];

/* One sample of CPU i, which has not ended yet: recall it if it has been wedged in the foreign world long enough. */
static void bh_cpu_sample(int i, unsigned long t0, unsigned int waits)
{
	struct bh_stop_view *v = &views[i];
	struct bh_world *w = &bh_worlds[i];
	unsigned int limit = READ_ONCE(recall_secs);
	u64 now = READ_ONCE(w->calls);
	bool foreign = READ_ONCE(w->in_foreign), moved = now != v->calls;

	bh_cpu_report_nmi(i, &v->seen);
	if (moved || !foreign)
		v->quiet = 0;	/* making host calls (the next one ends its run), or in one in Linux: no NMI */
	else
		v->quiet++;
	v->calls = now;
	if (nmi_registered && limit && v->nmis < BH_RECALL_NMIS && v->quiet >= (v->nmis ? BH_RECALL_INTERVAL : limit)) {
		unsigned int quiet = v->quiet;

		v->quiet = 0;
		if (bh_cpu_recall(i, now)) {
			v->nmis++;
			bh_logf("cpu %d: in the foreign world and no host call for %u s, %u ms after the stop: sent an NMI to Linux CPU %d",
				i, quiet, jiffies_to_msecs(jiffies - t0), cpus[i].linux_cpu);
		} else {
			bh_logf("cpu %d: moved just before its recall NMI: not sent", i);
		}
	} else if (waits % 10 == 0) {
		bh_logf("cpu %d: still not back %u s after the stop (%s), waiting", i, jiffies_to_msecs(jiffies - t0) / 1000,
			!foreign ? "in Linux, in a host call" : moved ? "in the foreign world, making host calls" :
			"in the foreign world, making no host calls");
	}
}

/* CPU i's thread has ended: once. */
static void bh_cpu_back(int i, unsigned long t0)
{
	struct bh_stop_view *v = &views[i];

	if (v->back)
		return;
	v->back = true;
	bh_cpu_report_nmi(i, &v->seen);	/* a recall NMI, or the watch's last one, that found it in Linux */
	if (v->nmis)
		bh_logf("cpu %d: back after %u NMI(s), %u ms after the stop", i, v->nmis, jiffies_to_msecs(jiffies - t0));
	atomic_set(&cpus[i].nmi_pending, 0);	/* an NMI still on its way is unknown to Linux, which only logs it */
	atomic_set(&cpus[i].diag_pending, 0);	/* the same for the watch's last one; its view is forgotten at the end */
}

void bh_cpu_stop_all(void)
{
	struct task_struct *gone[BH_MAX_CPUS];
	unsigned long t0 = jiffies, end;
	unsigned int waits = 0;
	int i, n = 0;

	/* the watch first: it and the recall never act on a CPU at the same time */
	bh_watch_block(true);
	memset(views, 0, sizeof(views));
	/*
	 * The NMI count from where the watch's reports end (its timer is stopped, so that count no longer moves, and it is
	 * never above nmi_seen): a diagnostic NMI sent at its last tick, which only its next tick would have reported, is
	 * reported by the stop if it found the CPU in Linux.
	 */
	for (i = 0; i < BH_MAX_CPUS; i++) {
		views[i].calls = READ_ONCE(bh_worlds[i].calls);
		views[i].seen = wviews[i].seen;
	}
	/* A thread prepared but never started is parked in kthread_create (not running): wake it with stop set, so it
	 * leaves at its entry and its done completes; bh_cpu_ask_stop below only sees running CPUs. */
	for (i = 0; i < BH_MAX_CPUS; i++) {
		if (READ_ONCE(cpus[i].thread) && READ_ONCE(cpus[i].prepared)) {
			WRITE_ONCE(cpus[i].stop, 1);
			cpus[i].prepared = 0;
			cpus[i].wake_ns = ktime_get_ns();
			wake_up_process(cpus[i].thread);
		}
	}
	/*
	 * Until no CPU is left (one that is still running may start another, BERINGIA_CALL_CPU_START). Every CPU that
	 * has not ended is sampled each second, not only the one being waited for: one CPU may be stuck in a host call
	 * in Linux, which no NMI helps, while another is wedged in the foreign world and needs its recall now.
	 */
	for (;;) {
		int first = -1;

		bh_cpu_ask_stop();
		for (i = 0; i < BH_MAX_CPUS; i++) {
			if (!READ_ONCE(cpus[i].thread))
				continue;
			if (completion_done(&cpus[i].done))
				bh_cpu_back(i, t0);
			else if (first < 0)
				first = i;
		}
		if (first < 0)
			break;
		if (wait_for_completion_timeout(&cpus[first].done, HZ))
			continue;	/* that one ended: look at all of them again, a sample comes a full second later */
		waits++;
		for (i = 0; i < BH_MAX_CPUS; i++)
			if (READ_ONCE(cpus[i].thread) && !completion_done(&cpus[i].done))
				bh_cpu_sample(i, t0, waits);
	}
	/*
	 * Every CPU is back, so none can start, kick or arm anything now. A timer could still fire (it kicks, and its
	 * fire function is the foreign-kernel module's, which is unloading), a kick from elsewhere (the loader's dump
	 * and shutdown parameters) could still hold a thread, and a kick's interrupt could still be queued.
	 */
	for (i = 0; i < BH_MAX_CPUS; i++)
		if (cpus[i].thread)
			gone[n++] = bh_cpu_detach(&cpus[i]);
	bh_cpu_put_tasks(gone, n);
	end = jiffies + HZ;
	for (i = 0; i < BH_MAX_CPUS; i++)
		bh_cpu_drain_kick(i, end);
	/* a later run is watched afresh: nothing it saw before the stop (a reported CPU) carries over */
	for (i = 0; i < BH_MAX_CPUS; i++)
		bh_watch_forget(i, READ_ONCE(bh_worlds[i].calls));
	bh_watch_block(false);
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

/*
 * The interrupt itself makes the foreign kernel look at its pending word (it exits to Linux for it); here only the csd
 * is released for the next sender (the kernel has already unlocked it before calling this).
 */
static void bh_kick_ipi(void *info)
{
	struct bh_cpu *c = info;

	atomic_set(&c->kick_inflight, 0);
}

void bh_kick(int cpu)
{
	struct bh_cpu *c = &cpus[cpu];
	struct task_struct *t;

	WRITE_ONCE(c->kicked, 1);
	smp_mb();			/* the kick before the look at polling; bh_idle_poll sets polling, then looks */
	rcu_read_lock();		/* the stop clears the thread, then waits for RCU before it lets the task go */
	t = READ_ONCE(c->thread);
	/*
	 * No CPU, or it slept in bh_idle: woken, it returns and looks. Otherwise it is running: in the foreign world it
	 * would only see its pending word at its next interrupt (the host tick, up to 1/HZ away). Interrupt its Linux CPU
	 * now. Several CPUs may kick the same one at once, and smp_call_function_single_async() lets only one caller use
	 * a csd (two would queue it twice and make its CPU's call list a cycle): the first sender claims it, and the
	 * others rely on that interrupt, which is still to come (the flag is cleared on the target, before it returns to
	 * the foreign kernel and reads its pending word).
	 */
	if (t && !wake_up_process(t) && !READ_ONCE(c->polling) && READ_ONCE(c->running) &&
	    c->linux_cpu != raw_smp_processor_id() &&
	    !atomic_xchg(&c->kick_inflight, 1) && smp_call_function_single_async(c->linux_cpu, &c->kick_csd))
		atomic_set(&c->kick_inflight, 0);
	rcu_read_unlock();
}
EXPORT_SYMBOL(bh_kick);

/*
 * Polling before sleeping in bh_idle, as KVM's halt polling does. A hosted CPU that sleeps in Linux takes a scheduler
 * wakeup to come back, and in a VM also the hypervisor's wakeup of its halted virtual CPU: tens to hundreds of
 * microseconds. XNU hands work from CPU to CPU all the time (a thread made runnable on another CPU, a TLB shootdown),
 * and with 6 and 8 hosted CPUs, more of them idle at any moment, Chrome scrolled at half the rate of 4 and answered
 * Page Down in 95-134 ms instead of 50 (docs/current-issues.md, Performance). So an idle CPU first spins, for up to its
 * window, watching for what would end its sleep, and for Linux wanting the CPU. The window grows (doubling, up to
 * idle_poll_us) after a sleep that a wakeup ended within idle_poll_us, and halves after a longer one, so a CPU that
 * stays idle soon polls hardly at all; its cost shows in Linux as busy time. 0: never poll, the default: with a 200 us
 * window the 8-CPU scroll came back to 31 a second, but 4 CPUs, the default count, answered Page Down in 80 ms instead
 * of 50 (one run each, T17).
 */
static unsigned int idle_poll_us;
module_param(idle_poll_us, uint, 0644);
MODULE_PARM_DESC(idle_poll_us, "longest poll for a wakeup before an idle foreign CPU sleeps, in microseconds (0: none)");
#define BH_POLL_START_US	10	/* the window after a short sleep, from no window */

static bool bh_idle_ready(struct bh_cpu *c, u64 now, bh_u64 tsc_deadline, const volatile unsigned int *wake)
{
	return READ_ONCE(c->kicked) || READ_ONCE(c->stop) || (wake && *wake) || (tsc_deadline && now >= tsc_deadline);
}

/* Interrupts and preemption on. Whether something ended the poll that should end the idle wait. */
static bool bh_idle_poll(struct bh_cpu *c, bh_u64 tsc_deadline, const volatile unsigned int *wake)
{
	u64 end = rdtsc() + c->poll_cycles;
	bool ready = false;

	WRITE_ONCE(c->polling, 1);
	smp_mb();			/* polling before the look at kicked; bh_kick sets kicked, then looks at polling */
	for (;;) {
		u64 now = rdtsc();

		ready = bh_idle_ready(c, now, tsc_deadline, wake);
		if (ready || now >= end || need_resched())
			break;
		cpu_relax();
	}
	WRITE_ONCE(c->polling, 0);
	return ready;
}

void bh_idle(int cpu, bh_u64 tsc_deadline, const volatile unsigned int *wake)
{
	struct bh_cpu *c = &cpus[cpu];
	u64 max = (u64)READ_ONCE(idle_poll_us) * tsc_khz / 1000, slept;

	WRITE_ONCE(c->idling, 1);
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
		/*
		 * Bounded wait: never park this CPU indefinitely. The foreign kernel idles through us and, especially
		 * before its timer is wired up, nothing would kick it — it would stall here with interrupts off.
		 * Wake within ~4 ms so it can make progress and check for pending work.
		 */
		if (tsc_deadline && now < tsc_deadline) {
			t = ns_to_ktime(tsc_to_ns(tsc_deadline - now));
			schedule_hrtimeout_range(&t, 20000, HRTIMER_MODE_REL);
		} else if (!tsc_deadline) {
			t = ns_to_ktime(tsc_to_ns(tsc_khz * 4ULL));	/* tsc_khz cycles = 1 ms */
			schedule_hrtimeout_range(&t, 20000, HRTIMER_MODE_REL);
			break;	/* bounded wait elapsed: return to the foreign kernel */
		} else {
			break;	/* deadline passed */
		}
	}
	if (max) {
		/* a wakeup soon after it slept: a poll that long would have caught it; a long sleep: poll less */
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
	int cpu = c - cpus;
	void (*fire)(int) = READ_ONCE(c->fire);

	if (fire)
		fire(cpu);
	bh_kick(cpu);
	return HRTIMER_NORESTART;
}

void bh_timer_set(int cpu, bh_u64 tsc_deadline, void (*fire)(int cpu))
{
	struct bh_cpu *c = &cpus[cpu];
	u64 now = rdtsc();

	hrtimer_try_to_cancel(&c->timer);
	if (!tsc_deadline)
		return;
	WRITE_ONCE(c->fire, fire);
	hrtimer_start(&c->timer, ns_to_ktime(tsc_deadline > now ? tsc_to_ns(tsc_deadline - now) : 0),
		      HRTIMER_MODE_REL_PINNED_HARD);
}
EXPORT_SYMBOL(bh_timer_set);

int bh_cpu_init(void)
{
	int i;

	for (i = 0; i < BH_MAX_CPUS; i++) {
		hrtimer_setup(&cpus[i].timer, bh_timer_fn, CLOCK_MONOTONIC, HRTIMER_MODE_REL_PINNED_HARD);
		INIT_CSD(&cpus[i].kick_csd, bh_kick_ipi, &cpus[i]);
		cpus[i].linux_cpu = -1;		/* bh_cpu_nmi: no CPU of Linux's until bh_cpu_start */
	}
	timer_setup(&bh_watch_timer, bh_watch_tick, TIMER_PINNED);
	timer_setup(&bh_early_timer, bh_early_kick, TIMER_PINNED);
	hrtimer_setup(&bh_early_hrtimer, bh_early_fire, CLOCK_MONOTONIC, HRTIMER_MODE_REL_PINNED_HARD);
	WRITE_ONCE(early_ready, true);
	/* Without it an NMI that finds the CPU in Linux is unknown to Linux, which may panic on one: no recall then. */
	/* named per instance: unregistering removes the first handler of that name, which must be this module's own */
	nmi_registered = !register_nmi_handler(NMI_LOCAL, bh_cpu_nmi, 0, BH_NAME);
	if (!nmi_registered)
		bh_log("could not register an NMI handler: a foreign CPU that does not stop cannot be recalled");
	/* Every AP's thread now, so no CPU_START creates one (boot.sh passes the loader's placement). */
	if (bh_ncpus_param > 1 && bh_first_linux_cpu != (unsigned int)-1) {
		unsigned int i;
		int n = 0;

		for (i = 1; i < BH_MAX_CPUS && i < bh_ncpus_param; i++)
			if (bh_cpu_prepare((int)i, (int)bh_first_linux_cpu + (int)i))
				n++;
		if (n)
			bh_logf("cpu: %d AP thread(s) prepared at load (ncpus %u, first Linux CPU %u)", n, bh_ncpus_param,
				bh_first_linux_cpu);
	}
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
		hrtimer_cancel(&cpus[i].timer);
}
