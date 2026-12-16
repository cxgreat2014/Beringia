// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia-input: keyboard and pointer records from Linux user space for the foreign kernel's input device.
 *
 * write(2) takes whole 32-byte struct bh_input_event records (`beringia input`, crates/cli/src/input.rs; a viewer); the foreign kernel's
 * input kext takes them in order with a host call (bh_input_read, through the loader). Ring of 256 records under one
 * spinlock. A pointer move that follows another queued move replaces it (moves are absolute: only the newest matters,
 * and the order of everything else is kept); a scroll that follows another queued scroll is added to it (deltas: the
 * sum is what matters, and a spun wheel does not push keys out of the ring); when the ring is full otherwise, the
 * oldest record is dropped and counted. Key and button transitions are never merged.
 * /sys/class/misc/beringia-input/stats: "queued N dropped N coalesced N". Instance N >= 1
 * (docs/adr/0009-two-instances.md) has /dev/beringia-inputN.
 *
 * Adapted from the P2 input design (2026-11-28); the kext side is native/macos/kexts/BeringiaInput.
 */
#include <linux/fs.h>
#include <linux/miscdevice.h>
#include <linux/module.h>
#include <linux/spinlock.h>
#include <linux/uaccess.h>
#include "internal.h"

#define INPUT_RING      256     /* power of two: head and tail run free and index modulo the size */
#define INPUT_KEY       1
#define INPUT_POINTER   2
#define INPUT_SCROLL    3
#define INPUT_KEEP      0xffffffffu
#define INPUT_SCROLL_MAX (1 << 20)     /* per record and per merged record: about 8700 notches, far from overflow */

static DEFINE_SPINLOCK(input_lock);
static struct bh_input_event input_ring[INPUT_RING];
static unsigned int input_head, input_tail, input_dropped, input_coalesced;
static bool input_published;

static bool is_move(const struct bh_input_event *e)
{
	return e->type == INPUT_POINTER && e->x >= 0 && e->y >= 0 && e->buttons == INPUT_KEEP;
}

static bool add_scroll(struct bh_input_event *last, const struct bh_input_event *e)
{
	int x = last->x + e->x, y = last->y + e->y;	/* both within +-2 * INPUT_SCROLL_MAX: no overflow */

	if (x < -INPUT_SCROLL_MAX || x > INPUT_SCROLL_MAX || y < -INPUT_SCROLL_MAX || y > INPUT_SCROLL_MAX)
		return false;
	last->x = x;
	last->y = y;
	last->timestamp = e->timestamp;
	return true;
}

static void input_push(const struct bh_input_event *event)
{
	unsigned long flags;

	spin_lock_irqsave(&input_lock, flags);
	if (input_head != input_tail) {
		struct bh_input_event *last = &input_ring[(input_head - 1) % INPUT_RING];

		if (is_move(event) && is_move(last)) {
			*last = *event;
			input_coalesced++;
			goto out;
		}
		if (event->type == INPUT_SCROLL && last->type == INPUT_SCROLL && add_scroll(last, event)) {
			input_coalesced++;
			goto out;
		}
	}
	if (input_head - input_tail >= INPUT_RING) {
		input_tail++;
		input_dropped++;
	}
	input_ring[input_head % INPUT_RING] = *event;
	input_head++;
out:
	spin_unlock_irqrestore(&input_lock, flags);
}

static ssize_t input_write(struct file *file, const char __user *buf, size_t len, loff_t *ppos)
{
	struct bh_input_event event;
	size_t done;

	if (len == 0 || len % sizeof(event))
		return -EINVAL;
	for (done = 0; done < len; done += sizeof(event)) {
		if (copy_from_user(&event, buf + done, sizeof(event)))
			return done ? (ssize_t)done : -EFAULT;
		if ((event.type != INPUT_KEY && event.type != INPUT_POINTER && event.type != INPUT_SCROLL) ||
		    (event.type == INPUT_KEY && (event.code > 0xe7 || (event.code > 0x65 && event.code < 0xe0))) ||
		    (event.type == INPUT_SCROLL && (event.code || event.buttons || event.down ||
						    event.x < -INPUT_SCROLL_MAX || event.x > INPUT_SCROLL_MAX ||
						    event.y < -INPUT_SCROLL_MAX || event.y > INPUT_SCROLL_MAX)))
			return done ? (ssize_t)done : -EINVAL;
		if (!event.timestamp)
			event.timestamp = ktime_get_ns();
		input_push(&event);
	}
	return len;
}

static const struct file_operations input_fops = {
	.owner = THIS_MODULE,
	.write = input_write,
};

static ssize_t stats_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	unsigned long flags;
	unsigned int queued, dropped, coalesced;

	spin_lock_irqsave(&input_lock, flags);
	queued = input_head - input_tail;
	dropped = input_dropped;
	coalesced = input_coalesced;
	spin_unlock_irqrestore(&input_lock, flags);
	return sysfs_emit(buf, "queued %u dropped %u coalesced %u\n", queued, dropped, coalesced);
}
static DEVICE_ATTR_RO(stats);

static struct attribute *input_attrs[] = {
	&dev_attr_stats.attr,
	NULL,
};
ATTRIBUTE_GROUPS(input);

static struct miscdevice input_dev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = BH_DEV_NAME("beringia-input"),
	.fops = &input_fops,
	.groups = input_groups,
	.mode = 0660,
};

unsigned int bh_input_read(struct bh_input_event *out, unsigned int max, unsigned int *dropped)
{
	unsigned long flags;
	unsigned int n = 0;

	spin_lock_irqsave(&input_lock, flags);
	while (n < max && input_tail != input_head) {
		out[n++] = input_ring[input_tail % INPUT_RING];
		input_tail++;
	}
	if (dropped)
		*dropped = input_dropped;
	spin_unlock_irqrestore(&input_lock, flags);
	return n;
}
EXPORT_SYMBOL(bh_input_read);

int bh_input_init(void)
{
	int err = misc_register(&input_dev);

	if (err)
		return err;
	input_published = true;
	return 0;
}

void bh_input_exit(void)
{
	if (input_published) {
		input_published = false;
		misc_deregister(&input_dev);
	}
}
