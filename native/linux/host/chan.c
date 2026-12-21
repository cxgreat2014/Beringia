// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia/<N>/chan: per-instance console channel byte stream between Linux and the foreign kernel (ADR 0008, ADR 0019).
 * Sysfs stats: /sys/class/beringia/beringia<N>-chan/stats.
 */
#include <linux/fs.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/poll.h>
#include <linux/sched/signal.h>
#include <linux/slab.h>
#include <linux/spinlock.h>
#include <linux/uaccess.h>
#include <linux/wait.h>
#include "internal.h"

#ifndef BH_CHAN_NAME
#define BH_CHAN_NAME    "beringia-chan"
#endif
#define CHAN_RING       (64 * 1024)
#define CHAN_CALL_MAX   4096

struct chan_ring {
	u8 *buf;
	unsigned int head, tail;
};

struct bh_chan {
	struct bh_instance *inst;
	spinlock_t lock;
	struct chan_ring to_guest, to_linux;
	bool open;
	bool linux_reset;
	bool guest_reset;
	bool hung_up;
	unsigned int gen;
	u64 bytes_to_guest, bytes_to_linux, resets_linux, resets_guest, dropped;
	u64 guest_calls;
	wait_queue_head_t wq;
	struct mutex io;
	u8 *bounce;
	bool published;
	struct bh_dev dev;
};

static unsigned int ring_used(const struct chan_ring *r)
{
	return r->head - r->tail;
}

static unsigned int ring_free(const struct chan_ring *r)
{
	return CHAN_RING - ring_used(r);
}

static void ring_put(struct chan_ring *r, const u8 *src, unsigned int n)
{
	unsigned int at = r->head % CHAN_RING, first = min(n, CHAN_RING - at);

	memcpy(r->buf + at, src, first);
	memcpy(r->buf, src + first, n - first);
	r->head += n;
}

static void ring_peek(const struct chan_ring *r, u8 *dst, unsigned int n)
{
	unsigned int at = r->tail % CHAN_RING, first = min(n, CHAN_RING - at);

	memcpy(dst, r->buf + at, first);
	memcpy(dst + first, r->buf, n - first);
}

static void chan_clear(struct bh_chan *c)
{
	c->to_guest.head = c->to_guest.tail = 0;
	c->to_linux.head = c->to_linux.tail = 0;
	c->gen++;
}

/* ---- foreign kernel end: host calls (interrupts off, never sleeping) ---- */

long bh_chan_write(struct bh_instance *inst, const void *buf, unsigned long len)
{
	struct bh_chan *c = inst ? inst->chan : NULL;
	unsigned long flags;
	long ret;

	if (!c || !READ_ONCE(c->published))
		return -ENODEV;
	if (len > CHAN_CALL_MAX)
		return -EINVAL;
	spin_lock_irqsave(&c->lock, flags);
	c->guest_calls++;
	if (!buf && !len) {
		chan_clear(c);
		c->guest_reset = false;
		c->linux_reset = c->open;
		c->resets_guest++;
		ret = 0;
	} else if (!buf) {
		ret = -EINVAL;
	} else if (c->guest_reset) {
		c->guest_reset = false;
		ret = -ECONNRESET;
	} else if (c->hung_up) {
		ret = -EPIPE;
	} else if (!c->open) {
		c->dropped += len;
		ret = (long)len;
	} else {
		unsigned int n = min_t(unsigned long, len, ring_free(&c->to_linux));

		if (n) {
			ring_put(&c->to_linux, buf, n);
			c->bytes_to_linux += n;
			ret = n;
		} else {
			ret = -EAGAIN;
		}
	}
	spin_unlock_irqrestore(&c->lock, flags);
	if (ret > 0 || (!buf && !len))
		wake_up_interruptible(&c->wq);
	return ret;
}
BH_EXPORT_SYMBOL(bh_chan_write);

long bh_chan_read(struct bh_instance *inst, void *buf, unsigned long size)
{
	struct bh_chan *c = inst ? inst->chan : NULL;
	unsigned long flags;
	long ret;

	if (!c || !READ_ONCE(c->published))
		return -ENODEV;
	if (size > CHAN_CALL_MAX || (!buf && size))
		return -EINVAL;
	spin_lock_irqsave(&c->lock, flags);
	c->guest_calls++;
	if (c->guest_reset) {
		c->guest_reset = false;
		ret = -ECONNRESET;
	} else {
		unsigned int n = min_t(unsigned long, size, ring_used(&c->to_guest));

		ring_peek(&c->to_guest, buf, n);
		c->to_guest.tail += n;
		c->bytes_to_guest += n;
		ret = n;
	}
	spin_unlock_irqrestore(&c->lock, flags);
	if (ret > 0)
		wake_up_interruptible(&c->wq);
	return ret;
}
BH_EXPORT_SYMBOL(bh_chan_read);

void bh_chan_hangup(struct bh_instance *inst)
{
	struct bh_chan *c = inst ? inst->chan : NULL;
	unsigned long flags;

	if (!c || !READ_ONCE(c->published))
		return;
	spin_lock_irqsave(&c->lock, flags);
	c->hung_up = true;
	chan_clear(c);
	spin_unlock_irqrestore(&c->lock, flags);
	wake_up_interruptible(&c->wq);
}
BH_EXPORT_SYMBOL(bh_chan_hangup);

/* ---- Linux end: the device ---- */

static int chan_open(struct inode *inode, struct file *file)
{
	struct bh_instance *inst = bh_dev_open_inst(inode, file);
	struct bh_chan *c;
	unsigned long flags;
	int err = 0;

	if (!inst || !inst->chan) {
		bh_inst_put(inst);
		return -ENODEV;
	}
	c = inst->chan;
	spin_lock_irqsave(&c->lock, flags);
	if (c->open) {
		err = -EBUSY;
	} else if (c->hung_up) {
		err = -ENXIO;
	} else {
		c->open = true;
		chan_clear(c);
		c->guest_reset = true;
		c->linux_reset = false;
		c->resets_linux++;
	}
	spin_unlock_irqrestore(&c->lock, flags);
	if (err) {
		bh_inst_put(inst);
		return err;
	}
	file->private_data = c;
	return stream_open(inode, file);
}

static int chan_release(struct inode *inode, struct file *file)
{
	struct bh_chan *c = file->private_data;
	unsigned long flags;

	spin_lock_irqsave(&c->lock, flags);
	c->open = false;
	chan_clear(c);
	c->guest_reset = true;
	c->linux_reset = false;
	spin_unlock_irqrestore(&c->lock, flags);
	bh_inst_put(c->inst);
	return 0;
}

static int chan_ready(struct bh_chan *c)
{
	unsigned long flags;
	int ready = 0;

	spin_lock_irqsave(&c->lock, flags);
	if (c->linux_reset || c->hung_up)
		ready = 3;
	else
		ready = (ring_used(&c->to_linux) ? 1 : 0) | (ring_free(&c->to_guest) ? 2 : 0);
	spin_unlock_irqrestore(&c->lock, flags);
	return ready;
}

static ssize_t chan_read(struct file *file, char __user *ubuf, size_t len, loff_t *ppos)
{
	struct bh_chan *c = file->private_data;
	ssize_t done = 0;

	if (!len)
		return 0;
	if (mutex_lock_interruptible(&c->io))
		return -ERESTARTSYS;
	while ((size_t)done < len) {
		unsigned long flags;
		unsigned int n, gen;
		bool reset, hup;

		spin_lock_irqsave(&c->lock, flags);
		reset = c->linux_reset;
		hup = c->hung_up;
		gen = c->gen;
		n = min_t(size_t, min_t(size_t, len - done, PAGE_SIZE), ring_used(&c->to_linux));
		if (!reset && n)
			ring_peek(&c->to_linux, c->bounce, n);
		if (reset && !done)
			c->linux_reset = false;
		spin_unlock_irqrestore(&c->lock, flags);
		if (reset) {
			if (!done)
				done = -ECONNRESET;
			break;
		}
		if (!n) {
			if (done || hup)
				break;
			if (file->f_flags & O_NONBLOCK) {
				done = -EAGAIN;
				break;
			}
			mutex_unlock(&c->io);
			if (wait_event_interruptible(c->wq, chan_ready(c) & 1))
				return -ERESTARTSYS;
			if (mutex_lock_interruptible(&c->io))
				return -ERESTARTSYS;
			continue;
		}
		if (copy_to_user(ubuf + done, c->bounce, n)) {
			if (!done)
				done = -EFAULT;
			break;
		}
		spin_lock_irqsave(&c->lock, flags);
		if (c->gen == gen)
			c->to_linux.tail += n;
		spin_unlock_irqrestore(&c->lock, flags);
		done += n;
	}
	mutex_unlock(&c->io);
	return done;
}

static ssize_t chan_write(struct file *file, const char __user *ubuf, size_t len, loff_t *ppos)
{
	struct bh_chan *c = file->private_data;
	ssize_t done = 0;

	if (!len)
		return 0;
	if (mutex_lock_interruptible(&c->io))
		return -ERESTARTSYS;
	while ((size_t)done < len) {
		unsigned long flags;
		unsigned int n = min_t(size_t, len - done, PAGE_SIZE), room;
		int err = 0;

		if (copy_from_user(c->bounce, ubuf + done, n)) {
			if (!done)
				done = -EFAULT;
			break;
		}
		spin_lock_irqsave(&c->lock, flags);
		if (c->linux_reset) {
			if (!done)
				c->linux_reset = false;
			err = -ECONNRESET;
		} else if (c->hung_up) {
			err = -EPIPE;
		} else {
			room = min(n, ring_free(&c->to_guest));
			ring_put(&c->to_guest, c->bounce, room);
			n = room;
		}
		spin_unlock_irqrestore(&c->lock, flags);
		if (err) {
			if (!done)
				done = err;
			break;
		}
		done += n;
		if (n)
			continue;
		if (file->f_flags & O_NONBLOCK) {
			if (!done)
				done = -EAGAIN;
			break;
		}
		mutex_unlock(&c->io);
		if (wait_event_interruptible(c->wq, chan_ready(c) & 2))
			return done ? done : -ERESTARTSYS;
		if (mutex_lock_interruptible(&c->io))
			return done ? done : -ERESTARTSYS;
	}
	mutex_unlock(&c->io);
	if (done == -EPIPE)
		send_sig(SIGPIPE, current, 0);
	return done;
}

static __poll_t chan_poll(struct file *file, poll_table *wait)
{
	struct bh_chan *c = file->private_data;
	unsigned long flags;
	__poll_t mask = 0;

	poll_wait(file, &c->wq, wait);
	spin_lock_irqsave(&c->lock, flags);
	if (c->hung_up)
		mask |= EPOLLHUP | EPOLLIN | EPOLLRDNORM;
	else if (c->linux_reset)
		mask |= EPOLLIN | EPOLLRDNORM | EPOLLOUT | EPOLLWRNORM;
	else {
		if (ring_used(&c->to_linux))
			mask |= EPOLLIN | EPOLLRDNORM;
		if (ring_free(&c->to_guest))
			mask |= EPOLLOUT | EPOLLWRNORM;
	}
	spin_unlock_irqrestore(&c->lock, flags);
	return mask;
}

static const struct file_operations chan_fops = {
	.owner = THIS_MODULE,
	.open = chan_open,
	.release = chan_release,
	.read = chan_read,
	.write = chan_write,
	.poll = chan_poll,
};

static ssize_t stats_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct bh_instance *inst = bh_dev_sysfs_inst(dev);
	struct bh_chan *c = inst ? inst->chan : NULL;
	unsigned long flags;
	unsigned int qg, ql;
	u64 tg, tl, rl, rg, dr, gc;
	bool open, hup;

	if (!c)
		return -ENODEV;
	spin_lock_irqsave(&c->lock, flags);
	qg = ring_used(&c->to_guest);
	ql = ring_used(&c->to_linux);
	tg = c->bytes_to_guest;
	tl = c->bytes_to_linux;
	rl = c->resets_linux;
	rg = c->resets_guest;
	dr = c->dropped;
	gc = c->guest_calls;
	open = c->open;
	hup = c->hung_up;
	spin_unlock_irqrestore(&c->lock, flags);
	return sysfs_emit(buf, "open %d hung_up %d queued_to_guest %u queued_to_linux %u bytes_to_guest %llu "
			  "bytes_to_linux %llu resets_linux %llu resets_guest %llu dropped %llu guest_calls %llu\n",
			  open, hup, qg, ql, tg, tl, rl, rg, dr, gc);
}
static DEVICE_ATTR_RO(stats);

static struct attribute *chan_attrs[] = {
	&dev_attr_stats.attr,
	NULL,
};
ATTRIBUTE_GROUPS(chan);

int bh_chan_init(struct bh_instance *inst)
{
	struct bh_chan *c;
	int err;

	if (!inst)
		return -EINVAL;
	c = kzalloc(sizeof(*c), GFP_KERNEL);
	if (!c)
		return -ENOMEM;
	c->inst = inst;
	spin_lock_init(&c->lock);
	mutex_init(&c->io);
	init_waitqueue_head(&c->wq);
	c->to_guest.buf = kmalloc(CHAN_RING, GFP_KERNEL);
	c->to_linux.buf = kmalloc(CHAN_RING, GFP_KERNEL);
	c->bounce = kmalloc(PAGE_SIZE, GFP_KERNEL);
	if (!c->to_guest.buf || !c->to_linux.buf || !c->bounce) {
		err = -ENOMEM;
		goto fail;
	}
	inst->chan = c;
	err = bh_dev_register(inst, &c->dev, BH_DEV_CHAN, &chan_fops, chan_groups, BH_CHAN_NAME, 0600);
	if (err) {
		inst->chan = NULL;
		goto fail;
	}
	WRITE_ONCE(c->published, true);
	return 0;
fail:
	kfree(c->to_guest.buf);
	kfree(c->to_linux.buf);
	kfree(c->bounce);
	kfree(c);
	return err;
}

void bh_chan_exit(struct bh_instance *inst)
{
	struct bh_chan *c = inst ? inst->chan : NULL;

	if (!c || !c->published)
		return;
	bh_chan_hangup(inst);
	WRITE_ONCE(c->published, false);
	bh_dev_unregister(&c->dev);
}

void bh_chan_free(struct bh_instance *inst)
{
	struct bh_chan *c = inst ? inst->chan : NULL;

	if (!c)
		return;
	kfree(c->to_guest.buf);
	kfree(c->to_linux.buf);
	kfree(c->bounce);
	kfree(c);
	inst->chan = NULL;
}
