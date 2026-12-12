// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia-chan: the console channel, one byte stream between a Linux process and the foreign kernel (ADR 0008,
 * "Stage 1 interface"). The foreign kernel's end is a host call each way (bh_chan_write: its bytes for Linux;
 * bh_chan_read: Linux's bytes for it), made by its channel driver (native/macos/kexts/BeringiaChannel); what the bytes mean is
 * user space's business at both ends (tools/beringia).
 *
 * Two rings of CHAN_RING bytes, one each way, under one spinlock: the host calls run with interrupts off and never
 * sleep. Linux's read and write go through a bounce page outside the lock, and sleep while their ring is empty or full.
 * Nothing is dropped while both ends are there: a full ring holds its writer back (-EAGAIN to the foreign kernel, a
 * sleep or EAGAIN for Linux). With no Linux process holding the device, the foreign kernel's bytes are taken and
 * dropped, like a line nobody listens on.
 *
 * One process holds the device at a time (EBUSY), a multiplexer when there are several users (tools/beringia).
 *
 * Resets. Either end restarts on its own: a Linux process opens or closes the device; the foreign kernel's user of
 * the channel opens or closes its end, which its driver reports as bh_chan_write(NULL, 0). A restart empties both rings
 * and tells the other end, once, by failing its next read or write with ECONNRESET. Until it has been told, the other
 * end's writes are refused with that error too, so every byte after a reset belongs to the new stream: neither side
 * needs a way to find the start of a message in the middle of one.
 *
 * Hangup. bh_chan_hangup, when the run ends: Linux's reads return 0 and its writes EPIPE, so a process holding the
 * device lets go of it (and of the module) on its own.
 *
 * /sys/class/misc/beringia-chan/stats: queued bytes each way, totals, resets, the bytes dropped with nobody listening.
 * Instance N's device is /dev/beringia-chanN (docs/adr/0009-two-instances.md); its state is this file's statics.
 */
#include <linux/fs.h>
#include <linux/miscdevice.h>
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
#define BH_CHAN_NAME    BH_DEV_NAME("beringia-chan")       /* instance N: beringia-chanN (internal.h) */
#endif
#define CHAN_RING       (64 * 1024)     /* each way; a power of two: head and tail run free */
#define CHAN_CALL_MAX   4096            /* one host call moves at most a page (abi.h) */

struct chan_ring {
	u8 *buf;
	unsigned int head, tail;        /* head - tail bytes queued */
};

struct bh_chan {
	spinlock_t lock;                /* rings and state; taken in the host-call context, interrupts off */
	struct chan_ring to_guest, to_linux;
	bool open;                      /* a Linux process holds the device */
	bool linux_reset;               /* Linux's next read or write fails with ECONNRESET */
	bool guest_reset;               /* the foreign kernel's next host call fails with ECONNRESET */
	bool hung_up;                   /* the run ended */
	unsigned int gen;               /* counts resets: a read that copied out across one does not consume */
	u64 bytes_to_guest, bytes_to_linux, resets_linux, resets_guest, dropped;
	u64 guest_calls;                /* host calls of the foreign kernel's end: its driver is there (the first is its probe) */
	wait_queue_head_t wq;           /* Linux's readers and writers */
	struct mutex io;                /* one Linux read or write at a time: the bounce page */
	u8 *bounce;
	bool published;
	struct miscdevice misc;
};

static struct bh_chan chan0;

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

/* Both directions start empty: a reset of either end. Lock held. */
static void chan_clear(struct bh_chan *c)
{
	c->to_guest.head = c->to_guest.tail = 0;
	c->to_linux.head = c->to_linux.tail = 0;
	c->gen++;
}

/* ---- the foreign kernel's end: host calls, interrupts off, never sleeping ---- */

/* Bytes from the foreign kernel for Linux: how many were taken, -EAGAIN when Linux's ring is full, -ECONNRESET once
 * after Linux's end restarted (nothing is taken until then). buf NULL and len 0: the foreign kernel's end restarted. */
long bh_chan_write(const void *buf, unsigned long len)
{
	struct bh_chan *c = &chan0;
	unsigned long flags;
	long ret;

	if (!c->published)
		return -ENODEV;
	if (len > CHAN_CALL_MAX)
		return -EINVAL;
	spin_lock_irqsave(&c->lock, flags);
	c->guest_calls++;
	if (!buf && !len) {
		chan_clear(c);
		c->guest_reset = false;         /* a pending reset from Linux is part of this one */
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
		ret = len;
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
EXPORT_SYMBOL(bh_chan_write);

/* Linux's bytes for the foreign kernel, at most size into buf: how many (0: none waits), -ECONNRESET once after
 * Linux's end restarted. */
long bh_chan_read(void *buf, unsigned long size)
{
	struct bh_chan *c = &chan0;
	unsigned long flags;
	long ret;

	if (!c->published)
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
		wake_up_interruptible(&c->wq);  /* room for Linux's writer */
	return ret;
}
EXPORT_SYMBOL(bh_chan_read);

/* The run ended: Linux's end sees end of file, and the holder of the device lets it go. Any context. */
void bh_chan_hangup(void)
{
	struct bh_chan *c = &chan0;
	unsigned long flags;

	if (!c->published)
		return;
	spin_lock_irqsave(&c->lock, flags);
	c->hung_up = true;
	chan_clear(c);
	spin_unlock_irqrestore(&c->lock, flags);
	wake_up_interruptible(&c->wq);
}
EXPORT_SYMBOL(bh_chan_hangup);

/* ---- Linux's end: the device ---- */

static int chan_open(struct inode *inode, struct file *file)
{
	struct bh_chan *c = container_of(file->private_data, struct bh_chan, misc);
	unsigned long flags;
	int err = 0;

	spin_lock_irqsave(&c->lock, flags);
	if (c->open) {
		err = -EBUSY;
	} else if (c->hung_up) {
		err = -ENXIO;
	} else {
		c->open = true;
		chan_clear(c);                  /* what an earlier holder left behind is not this stream's */
		c->guest_reset = true;
		c->linux_reset = false;
		c->resets_linux++;
	}
	spin_unlock_irqrestore(&c->lock, flags);
	if (err)
		return err;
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
	c->guest_reset = true;                  /* the foreign kernel's end drops what this holder had open */
	c->linux_reset = false;
	spin_unlock_irqrestore(&c->lock, flags);
	return 0;
}

/* What Linux may do now, under the lock: 1 read, 2 write; with reset or hangup both (the call reports it). */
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
			c->linux_reset = false;         /* reported now; with bytes already read, by the next call */
		spin_unlock_irqrestore(&c->lock, flags);
		if (reset) {
			if (!done)
				done = -ECONNRESET;
			break;
		}
		if (!n) {
			if (done || hup)
				break;                  /* a hangup reads as end of file */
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
		if (c->gen == gen)              /* else a reset emptied the ring meanwhile: nothing to consume */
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
		/* the ring is full: the foreign kernel takes bytes when it polls (every 1 to 10 ms) */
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
	struct bh_chan *c = &chan0;
	unsigned long flags;
	unsigned int qg, ql;
	u64 tg, tl, rl, rg, dr, gc;
	bool open, hup;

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

int bh_chan_init(void)
{
	struct bh_chan *c = &chan0;
	int err;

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
	c->misc.minor = MISC_DYNAMIC_MINOR;
	c->misc.name = BH_CHAN_NAME;
	c->misc.fops = &chan_fops;
	c->misc.groups = chan_groups;
	c->misc.mode = 0600;
	err = misc_register(&c->misc);
	if (err)
		goto fail;
	WRITE_ONCE(c->published, true);
	return 0;
fail:
	kfree(c->to_guest.buf);
	kfree(c->to_linux.buf);
	kfree(c->bounce);
	c->to_guest.buf = c->to_linux.buf = c->bounce = NULL;
	return err;
}

void bh_chan_exit(void)
{
	struct bh_chan *c = &chan0;

	if (!c->published)
		return;
	/* the foreign kernel no longer runs (its CPUs are gone before the module unloads): no host call races this */
	WRITE_ONCE(c->published, false);
	misc_deregister(&c->misc);
	kfree(c->to_guest.buf);
	kfree(c->to_linux.buf);
	kfree(c->bounce);
	c->to_guest.buf = c->to_linux.buf = c->bounce = NULL;
}
