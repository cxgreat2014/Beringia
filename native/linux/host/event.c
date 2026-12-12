// SPDX-License-Identifier: GPL-2.0-only
/*
 * Device events (ABI 5, docs/adr/0008-remote-metal-device.md): the host's way to wake a hosted kext.
 *
 * bh_device_event(bit) ORs the bit into the foreign kernel's beringia_shared.device_events, sets
 * BERINGIA_PENDING_DEVICE in CPU 0's pending word and kicks that CPU; XNU's interrupt path takes the word with an
 * atomic exchange and calls the handler a kext registered for the bit (bit 0: the remote Metal rings, bit 1: the
 * console channel). The host does not know the foreign kernel's structures: the loader attaches the word and the
 * pending bit once the kernel says it has them (kernel_abi >= 5) and detaches them before the run ends. Until then, and
 * after, an event is only counted, and the kexts poll.
 *
 * Callable from any context, with interrupts off too (host calls, device file operations). native/linux/host/gpu.c raises bit 0.
 */
#include <linux/export.h>
#include <linux/spinlock.h>
#include "internal.h"

static DEFINE_SPINLOCK(event_lock);
static struct {
	volatile bh_u64 *events;
	volatile unsigned int *pending;
	unsigned int pending_bit;
	int cpu;
	unsigned long raised, dropped;
} ev;

void bh_device_events_attach(volatile bh_u64 *events, volatile unsigned int *pending, unsigned int pending_bit, int cpu)
{
	unsigned long flags;

	spin_lock_irqsave(&event_lock, flags);
	ev.events = events;
	ev.pending = pending;
	ev.pending_bit = pending_bit;
	ev.cpu = cpu;
	spin_unlock_irqrestore(&event_lock, flags);
}
EXPORT_SYMBOL(bh_device_events_attach);

void bh_device_events_detach(void)
{
	bh_device_events_attach(NULL, NULL, 0, 0);
}
EXPORT_SYMBOL(bh_device_events_detach);

void bh_device_event(unsigned int bit)
{
	unsigned long flags;
	int cpu = -1;

	if (bit >= 64)
		return;
	spin_lock_irqsave(&event_lock, flags);
	if (ev.events) {
		/* the word first, then the pending bit: XNU takes the pending bit, then exchanges the word */
		__atomic_fetch_or(ev.events, 1ull << bit, __ATOMIC_SEQ_CST);
		__atomic_fetch_or(ev.pending, ev.pending_bit, __ATOMIC_SEQ_CST);
		cpu = ev.cpu;
		ev.raised++;
	} else {
		ev.dropped++;
	}
	spin_unlock_irqrestore(&event_lock, flags);
	if (cpu >= 0)
		bh_kick(cpu);
}
EXPORT_SYMBOL(bh_device_event);

/* For native/linux/host/gpu.c's stats: the events raised, and those dropped before the loader attached the word (or after). */
void bh_device_event_counts(unsigned long *raised, unsigned long *dropped)
{
	*raised = READ_ONCE(ev.raised);
	*dropped = READ_ONCE(ev.dropped);
}
