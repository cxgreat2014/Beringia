// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia/<N>/input: per-instance keyboard, pointer, and scroll ring for BeringiaInput.
 * Sysfs stats: /sys/class/beringia/beringia<N>-input/stats ("queued N dropped N coalesced N").
 */
#include <linux/fs.h>
#include <linux/ktime.h>
#include <linux/module.h>
#include <linux/slab.h>
#include <linux/spinlock.h>
#include <linux/uaccess.h>
#include "internal.h"

#define INPUT_RING       256
#define INPUT_KEY        1
#define INPUT_POINTER    2
#define INPUT_SCROLL     3
#define INPUT_KEEP       0xffffffffu
#define INPUT_SCROLL_MAX (1 << 20)

struct bh_input {
	spinlock_t lock;
	struct bh_input_event ring[INPUT_RING];
	unsigned int head, tail, dropped, coalesced;
	bool published;
	struct bh_dev dev;
};

static bool is_move(const struct bh_input_event *e)
{
	return e->type == INPUT_POINTER && e->x >= 0 && e->y >= 0 && e->buttons == INPUT_KEEP;
}

static bool add_scroll(struct bh_input_event *last, const struct bh_input_event *e)
{
	int x = last->x + e->x, y = last->y + e->y;

	if (x < -INPUT_SCROLL_MAX || x > INPUT_SCROLL_MAX || y < -INPUT_SCROLL_MAX || y > INPUT_SCROLL_MAX)
		return false;
	last->x = x;
	last->y = y;
	last->timestamp = e->timestamp;
	return true;
}

static void input_push(struct bh_input *in, const struct bh_input_event *event)
{
	unsigned long flags;

	spin_lock_irqsave(&in->lock, flags);
	if (in->head != in->tail) {
		struct bh_input_event *last = &in->ring[(in->head - 1) % INPUT_RING];

		if (is_move(event) && is_move(last)) {
			*last = *event;
			in->coalesced++;
			goto out;
		}
		if (event->type == INPUT_SCROLL && last->type == INPUT_SCROLL && add_scroll(last, event)) {
			in->coalesced++;
			goto out;
		}
	}
	if (in->head - in->tail >= INPUT_RING) {
		in->tail++;
		in->dropped++;
	}
	in->ring[in->head % INPUT_RING] = *event;
	in->head++;
out:
	spin_unlock_irqrestore(&in->lock, flags);
}

static int input_open(struct inode *inode, struct file *file)
{
	struct bh_instance *inst = bh_dev_open_inst(inode, file);

	if (!inst || !inst->input) {
		bh_inst_put(inst);
		return -ENODEV;
	}
	file->private_data = inst;
	return nonseekable_open(inode, file);
}

static int input_release(struct inode *inode, struct file *file)
{
	struct bh_instance *inst = file->private_data;

	bh_inst_put(inst);
	return 0;
}

static ssize_t input_write(struct file *file, const char __user *buf, size_t len, loff_t *ppos)
{
	struct bh_instance *inst = file->private_data;
	struct bh_input *in = inst->input;
	struct bh_input_event event;
	size_t done;

	if (!READ_ONCE(in->published))
		return -ENODEV;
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
		input_push(in, &event);
	}
	return (ssize_t)len;
}

static const struct file_operations input_fops = {
	.owner = THIS_MODULE,
	.open = input_open,
	.release = input_release,
	.write = input_write,
};

static ssize_t stats_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct bh_instance *inst = bh_dev_sysfs_inst(dev);
	struct bh_input *in = inst ? inst->input : NULL;
	unsigned long flags;
	unsigned int queued, dropped, coalesced;

	if (!in)
		return -ENODEV;
	spin_lock_irqsave(&in->lock, flags);
	queued = in->head - in->tail;
	dropped = in->dropped;
	coalesced = in->coalesced;
	spin_unlock_irqrestore(&in->lock, flags);
	return sysfs_emit(buf, "queued %u dropped %u coalesced %u\n", queued, dropped, coalesced);
}
static DEVICE_ATTR_RO(stats);

static struct attribute *input_attrs[] = {
	&dev_attr_stats.attr,
	NULL,
};
ATTRIBUTE_GROUPS(input);

unsigned int bh_input_read(struct bh_instance *inst, struct bh_input_event *out, unsigned int max, unsigned int *dropped)
{
	struct bh_input *in = inst ? inst->input : NULL;
	unsigned long flags;
	unsigned int n = 0;

	if (!in) {
		if (dropped)
			*dropped = 0;
		return 0;
	}
	spin_lock_irqsave(&in->lock, flags);
	while (n < max && in->tail != in->head) {
		out[n++] = in->ring[in->tail % INPUT_RING];
		in->tail++;
	}
	if (dropped)
		*dropped = in->dropped;
	spin_unlock_irqrestore(&in->lock, flags);
	return n;
}
EXPORT_SYMBOL(bh_input_read);

int bh_input_init(struct bh_instance *inst)
{
	struct bh_input *in;
	int err;

	if (!inst)
		return -EINVAL;
	in = kzalloc(sizeof(*in), GFP_KERNEL);
	if (!in)
		return -ENOMEM;
	spin_lock_init(&in->lock);
	inst->input = in;
	err = bh_dev_register(inst, &in->dev, BH_DEV_INPUT, &input_fops, input_groups, "beringia-input", 0660);
	if (err) {
		inst->input = NULL;
		kfree(in);
		return err;
	}
	WRITE_ONCE(in->published, true);
	return 0;
}

void bh_input_exit(struct bh_instance *inst)
{
	struct bh_input *in = inst ? inst->input : NULL;

	if (!in || !in->published)
		return;
	WRITE_ONCE(in->published, false);
	bh_dev_unregister(&in->dev);
}

void bh_input_free(struct bh_instance *inst)
{
	if (!inst || !inst->input)
		return;
	kfree(inst->input);
	inst->input = NULL;
}
