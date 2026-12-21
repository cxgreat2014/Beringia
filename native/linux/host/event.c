// SPDX-License-Identifier: GPL-2.0-only
/*
 * Per-instance device events (ABI 5, docs/adr/0008-remote-metal-device.md, ADR 0019):
 * the host's way to wake a hosted kext on a specific instance.
 */
#include <linux/export.h>
#include <linux/slab.h>
#include <linux/spinlock.h>
#include "internal.h"

struct bh_event {
	spinlock_t lock;
	volatile bh_u64 *events;
	volatile unsigned int *pending;
	unsigned int pending_bit;
	int cpu;
	unsigned long raised, dropped;
};

int bh_event_init(struct bh_instance *inst)
{
	struct bh_event *e;

	if (!inst)
		return -EINVAL;
	e = kzalloc(sizeof(*e), GFP_KERNEL);
	if (!e)
		return -ENOMEM;
	spin_lock_init(&e->lock);
	inst->event = e;
	return 0;
}

void bh_event_free(struct bh_instance *inst)
{
	if (!inst || !inst->event)
		return;
	kfree(inst->event);
	inst->event = NULL;
}

void bh_device_events_attach(struct bh_instance *inst, volatile bh_u64 *events, volatile unsigned int *pending,
			     unsigned int pending_bit, int cpu)
{
	struct bh_event *e = inst ? inst->event : NULL;
	unsigned long flags;

	if (!e)
		return;
	spin_lock_irqsave(&e->lock, flags);
	e->events = events;
	e->pending = pending;
	e->pending_bit = pending_bit;
	e->cpu = cpu;
	spin_unlock_irqrestore(&e->lock, flags);
}
BH_EXPORT_SYMBOL(bh_device_events_attach);

void bh_device_events_detach(struct bh_instance *inst)
{
	bh_device_events_attach(inst, NULL, NULL, 0, 0);
}
BH_EXPORT_SYMBOL(bh_device_events_detach);

void bh_device_event(struct bh_instance *inst, unsigned int bit)
{
	struct bh_event *e = inst ? inst->event : NULL;
	unsigned long flags;
	int cpu = -1;

	if (!e || bit >= 64)
		return;
	spin_lock_irqsave(&e->lock, flags);
	if (e->events) {
		__atomic_fetch_or(e->events, 1ull << bit, __ATOMIC_SEQ_CST);
		__atomic_fetch_or(e->pending, e->pending_bit, __ATOMIC_SEQ_CST);
		cpu = e->cpu;
		e->raised++;
	} else {
		e->dropped++;
	}
	spin_unlock_irqrestore(&e->lock, flags);
	if (cpu >= 0)
		bh_kick(inst, cpu);
}
BH_EXPORT_SYMBOL(bh_device_event);

void bh_device_event_counts(struct bh_instance *inst, unsigned long *raised, unsigned long *dropped)
{
	struct bh_event *e = inst ? inst->event : NULL;

	*raised = e ? READ_ONCE(e->raised) : 0;
	*dropped = e ? READ_ONCE(e->dropped) : 0;
}
