// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia/<N>/fs: per-instance BeringiaFS ring server end (ADR 0010, ADR 0019).
 * Sysfs stats: /sys/class/beringia/beringia<N>-fs/stats.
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

#ifndef BH_FS_NAME
#define BH_FS_NAME      "beringia-fs"
#endif
#define FS_BOUNCE       (64 * 1024)
#define FS_SERVED       1
#define FS_NO_SERVER    4
#define FS_MAGIC        0x4e524642u

struct bh_fs {
	struct bh_instance *inst;
	spinlock_t lock;
	struct bh_ring_hdr *hdr;
	u8 *tx, *rx;
	u32 size;
	unsigned int id, gen;
	bool server;
	bool hung_up;
	unsigned int seen_gen;
	u64 requests, replies;
	unsigned int sleepers;
	wait_queue_head_t wq;
	struct mutex rmutex;
	struct mutex wmutex;
	u8 *rbounce, *wbounce;
	bool published;
	struct bh_dev dev;
};

static void fs_set_state(struct bh_fs *f, unsigned int state)
{
	if (f->hdr)
		WRITE_ONCE(f->hdr->state, state);
}

/* ---- foreign kernel end: host calls (interrupts off, never sleeping) ---- */

long bh_fs_open(struct bh_instance *inst, void *ring, unsigned long size, unsigned int *id)
{
	struct bh_fs *f = inst ? inst->fs : NULL;
	struct bh_ring_hdr *h = ring;
	unsigned long flags;
	u32 ds;

	if (!f || !READ_ONCE(f->published))
		return -ENODEV;
	if (!ring || ((unsigned long)ring & (PAGE_SIZE - 1)))
		return -EINVAL;
	ds = READ_ONCE(h->data_size);
	if (READ_ONCE(h->magic) != FS_MAGIC || READ_ONCE(h->version) != 1 || ds < (64u << 10) || ds > (4u << 20) ||
	    (ds & (ds - 1)) || size != 4096 + 2 * (unsigned long)ds)
		return -EINVAL;
	if (READ_ONCE(h->tx_head) || READ_ONCE(h->tx_tail) || READ_ONCE(h->rx_head) || READ_ONCE(h->rx_tail))
		return -EINVAL;
	spin_lock_irqsave(&f->lock, flags);
	f->hdr = h;
	f->tx = (u8 *)ring + 4096;
	f->rx = f->tx + ds;
	f->size = ds;
	f->id++;
	f->gen++;
	*id = f->id;
	WRITE_ONCE(h->host_sleeping, f->sleepers ? 1 : 0);
	fs_set_state(f, f->server ? FS_SERVED : FS_NO_SERVER);
	spin_unlock_irqrestore(&f->lock, flags);
	wake_up_interruptible(&f->wq);
	return 0;
}
BH_EXPORT_SYMBOL(bh_fs_open);

long bh_fs_kick(struct bh_instance *inst, unsigned int id)
{
	struct bh_fs *f = inst ? inst->fs : NULL;
	bool ok;

	if (!f)
		return -ENODEV;
	ok = READ_ONCE(f->hdr) && READ_ONCE(f->id) == id;
	if (ok)
		wake_up_interruptible(&f->wq);
	return ok ? 0 : -ENODEV;
}
BH_EXPORT_SYMBOL(bh_fs_kick);

long bh_fs_close(struct bh_instance *inst, unsigned int id)
{
	struct bh_fs *f = inst ? inst->fs : NULL;
	unsigned long flags;

	if (!f)
		return 0;
	spin_lock_irqsave(&f->lock, flags);
	if (f->hdr && f->id == id) {
		f->hdr = NULL;
		f->tx = f->rx = NULL;
	}
	spin_unlock_irqrestore(&f->lock, flags);
	wake_up_interruptible(&f->wq);
	return 0;
}
BH_EXPORT_SYMBOL(bh_fs_close);

void bh_fs_hangup(struct bh_instance *inst)
{
	struct bh_fs *f = inst ? inst->fs : NULL;
	unsigned long flags;

	if (!f || !READ_ONCE(f->published))
		return;
	spin_lock_irqsave(&f->lock, flags);
	f->hung_up = true;
	f->hdr = NULL;
	f->tx = f->rx = NULL;
	spin_unlock_irqrestore(&f->lock, flags);
	wake_up_interruptible(&f->wq);
}
BH_EXPORT_SYMBOL(bh_fs_hangup);

/* ---- server end ---- */

static bool fs_broken(struct bh_fs *f, u64 head, u64 tail)
{
	if (head - tail <= f->size)
		return false;
	bh_logf(f->inst, "fs: ring %u broken (head %llu, tail %llu): forgotten", f->id, head, tail);
	fs_set_state(f, FS_NO_SERVER);
	f->hdr = NULL;
	f->tx = f->rx = NULL;
	return true;
}

static int fs_ready(struct bh_fs *f)
{
	unsigned long flags;
	int ready = 0;

	spin_lock_irqsave(&f->lock, flags);
	if (f->hung_up || (f->hdr && f->seen_gen != f->gen)) {
		ready = 3;
	} else if (f->hdr) {
		u64 txh = smp_load_acquire(&f->hdr->tx_head), rxt = smp_load_acquire(&f->hdr->rx_tail);

		if (txh != f->hdr->tx_tail)
			ready |= 1;
		if (f->hdr->rx_head - rxt < f->size)
			ready |= 2;
	}
	spin_unlock_irqrestore(&f->lock, flags);
	return ready;
}

static void fs_unsleep_locked(struct bh_fs *f)
{
	if (f->sleepers)
		f->sleepers--;
	if (!f->sleepers && f->hdr)
		WRITE_ONCE(f->hdr->host_sleeping, 0);
}

static int fs_sleepy(struct bh_fs *f, int want)
{
	bool ready;

	if (!f->hdr)
		return 0;
	f->sleepers++;
	WRITE_ONCE(f->hdr->host_sleeping, 1);
	smp_mb();
	if (want == 1)
		ready = smp_load_acquire(&f->hdr->tx_head) != f->hdr->tx_tail;
	else
		ready = f->hdr->rx_head - smp_load_acquire(&f->hdr->rx_tail) < f->size;
	if (ready)
		fs_unsleep_locked(f);
	return ready;
}

static void fs_awake(struct bh_fs *f)
{
	unsigned long flags;

	spin_lock_irqsave(&f->lock, flags);
	fs_unsleep_locked(f);
	spin_unlock_irqrestore(&f->lock, flags);
}

static int fs_open(struct inode *inode, struct file *file)
{
	struct bh_instance *inst = bh_dev_open_inst(inode, file);
	struct bh_fs *f;
	unsigned long flags;
	int err = 0;

	if (!inst || !inst->fs) {
		bh_inst_put(inst);
		return -ENODEV;
	}
	f = inst->fs;
	spin_lock_irqsave(&f->lock, flags);
	if (f->server) {
		err = -EBUSY;
	} else if (f->hung_up) {
		err = -ENXIO;
	} else {
		f->server = true;
		f->seen_gen = f->gen;
		fs_set_state(f, FS_SERVED);
	}
	spin_unlock_irqrestore(&f->lock, flags);
	if (err) {
		bh_inst_put(inst);
		return err;
	}
	file->private_data = f;
	return stream_open(inode, file);
}

static int fs_release(struct inode *inode, struct file *file)
{
	struct bh_fs *f = file->private_data;
	unsigned long flags;

	spin_lock_irqsave(&f->lock, flags);
	f->server = false;
	fs_set_state(f, FS_NO_SERVER);
	f->hdr = NULL;
	f->tx = f->rx = NULL;
	spin_unlock_irqrestore(&f->lock, flags);
	bh_inst_put(f->inst);
	return 0;
}

static ssize_t fs_read(struct file *file, char __user *ubuf, size_t len, loff_t *ppos)
{
	struct bh_fs *f = file->private_data;
	ssize_t ret;

	if (!len)
		return 0;
	if (mutex_lock_interruptible(&f->rmutex))
		return -ERESTARTSYS;
	for (;;) {
		unsigned long flags;
		u64 head, tail;
		u32 n = 0, at, first;
		bool wait = false, counted = false;
		int intr;

		spin_lock_irqsave(&f->lock, flags);
		if (f->hung_up) {
			ret = 0;
		} else if (f->hdr && f->seen_gen != f->gen) {
			f->seen_gen = f->gen;
			ret = -ECONNRESET;
		} else if (!f->hdr) {
			ret = -EAGAIN;
			wait = true;
		} else {
			head = smp_load_acquire(&f->hdr->tx_head);
			tail = f->hdr->tx_tail;
			if (fs_broken(f, head, tail)) {
				ret = -EAGAIN;
				wait = true;
			} else if (head == tail) {
				ret = -EAGAIN;
				wait = counted = !fs_sleepy(f, 1);
				if (!wait) {
					spin_unlock_irqrestore(&f->lock, flags);
					continue;
				}
			} else {
				n = (u32)min_t(u64, head - tail, min_t(size_t, len, FS_BOUNCE));
				at = (u32)(tail & (f->size - 1));
				first = min(n, f->size - at);
				memcpy(f->rbounce, f->tx + at, first);
				memcpy(f->rbounce + first, f->tx, n - first);
				smp_store_release(&f->hdr->tx_tail, tail + n);
				f->requests += n;
				ret = n;
			}
		}
		spin_unlock_irqrestore(&f->lock, flags);
		if (!wait)
			break;
		if (file->f_flags & O_NONBLOCK) {
			if (counted)
				fs_awake(f);
			break;
		}
		mutex_unlock(&f->rmutex);
		intr = wait_event_interruptible(f->wq, fs_ready(f) & 1);
		if (counted)
			fs_awake(f);
		if (intr)
			return -ERESTARTSYS;
		if (mutex_lock_interruptible(&f->rmutex))
			return -ERESTARTSYS;
	}
	if (ret > 0 && copy_to_user(ubuf, f->rbounce, ret))
		ret = -EFAULT;
	mutex_unlock(&f->rmutex);
	return ret;
}

static ssize_t fs_write(struct file *file, const char __user *ubuf, size_t len, loff_t *ppos)
{
	struct bh_fs *f = file->private_data;
	ssize_t done = 0;

	if (!len)
		return 0;
	if (mutex_lock_interruptible(&f->wmutex))
		return -ERESTARTSYS;
	while ((size_t)done < len) {
		unsigned long flags;
		u32 n = (u32)min_t(size_t, len - done, FS_BOUNCE), room = 0, at, first;
		ssize_t err = 0;
		bool wait = false;
		int intr;

		if (copy_from_user(f->wbounce, ubuf + done, n)) {
			err = -EFAULT;
			goto stop;
		}
		spin_lock_irqsave(&f->lock, flags);
		if (f->hung_up) {
			err = -EPIPE;
		} else if (!f->hdr) {
			err = -ENXIO;
		} else if (f->seen_gen != f->gen) {
			err = -ECONNRESET;
		} else {
			u64 head = f->hdr->rx_head, tail = smp_load_acquire(&f->hdr->rx_tail);

			if (fs_broken(f, head, tail)) {
				err = -ENXIO;
			} else {
				room = min(n, f->size - (u32)(head - tail));
				if (room) {
					at = (u32)(head & (f->size - 1));
					first = min(room, f->size - at);
					memcpy(f->rx + at, f->wbounce, first);
					memcpy(f->rx, f->wbounce + first, room - first);
					smp_store_release(&f->hdr->rx_head, head + room);
					f->replies += room;
				} else {
					wait = !fs_sleepy(f, 2);
				}
			}
		}
		spin_unlock_irqrestore(&f->lock, flags);
stop:
		if (err) {
			if (!done)
				done = err;
			break;
		}
		done += room;
		if (room || !wait)
			continue;
		if (file->f_flags & O_NONBLOCK) {
			fs_awake(f);
			if (!done)
				done = -EAGAIN;
			break;
		}
		mutex_unlock(&f->wmutex);
		intr = wait_event_interruptible(f->wq, fs_ready(f) & 2);
		fs_awake(f);
		if (intr)
			return done ? done : -ERESTARTSYS;
		if (mutex_lock_interruptible(&f->wmutex))
			return done ? done : -ERESTARTSYS;
	}
	mutex_unlock(&f->wmutex);
	if (done == -EPIPE)
		send_sig(SIGPIPE, current, 0);
	return done;
}

static __poll_t fs_poll(struct file *file, poll_table *wait)
{
	struct bh_fs *f = file->private_data;
	unsigned long flags;
	__poll_t mask = 0;
	int ready;

	poll_wait(file, &f->wq, wait);
	ready = fs_ready(f);
	if (ready & 1)
		mask |= EPOLLIN | EPOLLRDNORM;
	if (ready & 2)
		mask |= EPOLLOUT | EPOLLWRNORM;
	spin_lock_irqsave(&f->lock, flags);
	if (f->hung_up)
		mask |= EPOLLHUP;
	else if (!(ready & 1) && f->hdr)
		WRITE_ONCE(f->hdr->host_sleeping, 1);
	spin_unlock_irqrestore(&f->lock, flags);
	return mask;
}

static const struct file_operations fs_fops = {
	.owner = THIS_MODULE,
	.open = fs_open,
	.release = fs_release,
	.read = fs_read,
	.write = fs_write,
	.poll = fs_poll,
};

static ssize_t stats_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct bh_instance *inst = bh_dev_sysfs_inst(dev);
	struct bh_fs *f = inst ? inst->fs : NULL;
	unsigned long flags;
	unsigned int id, state = 0;
	u64 rq, rp;
	bool server, ring;

	if (!f)
		return -ENODEV;
	spin_lock_irqsave(&f->lock, flags);
	id = f->id;
	ring = f->hdr != NULL;
	if (f->hdr)
		state = READ_ONCE(f->hdr->state);
	server = f->server;
	rq = f->requests;
	rp = f->replies;
	spin_unlock_irqrestore(&f->lock, flags);
	return sysfs_emit(buf, "server %d ring %d id %u state %u request_bytes %llu reply_bytes %llu\n",
			  server, ring, id, state, rq, rp);
}
static DEVICE_ATTR_RO(stats);

static struct attribute *fs_attrs[] = {
	&dev_attr_stats.attr,
	NULL,
};
ATTRIBUTE_GROUPS(fs);

int bh_fs_init(struct bh_instance *inst)
{
	struct bh_fs *f;
	int err;

	if (!inst)
		return -EINVAL;
	f = kzalloc(sizeof(*f), GFP_KERNEL);
	if (!f)
		return -ENOMEM;
	f->inst = inst;
	spin_lock_init(&f->lock);
	mutex_init(&f->rmutex);
	mutex_init(&f->wmutex);
	init_waitqueue_head(&f->wq);
	f->rbounce = kmalloc(FS_BOUNCE, GFP_KERNEL);
	f->wbounce = kmalloc(FS_BOUNCE, GFP_KERNEL);
	if (!f->rbounce || !f->wbounce) {
		err = -ENOMEM;
		goto fail;
	}
	inst->fs = f;
	err = bh_dev_register(inst, &f->dev, BH_DEV_FS, &fs_fops, fs_groups, BH_FS_NAME, 0600);
	if (err) {
		inst->fs = NULL;
		goto fail;
	}
	WRITE_ONCE(f->published, true);
	return 0;
fail:
	kfree(f->rbounce);
	kfree(f->wbounce);
	kfree(f);
	return err;
}

void bh_fs_exit(struct bh_instance *inst)
{
	struct bh_fs *f = inst ? inst->fs : NULL;

	if (!f || !f->published)
		return;
	bh_fs_hangup(inst);
	WRITE_ONCE(f->published, false);
	bh_dev_unregister(&f->dev);
}

void bh_fs_free(struct bh_instance *inst)
{
	struct bh_fs *f = inst ? inst->fs : NULL;

	if (!f)
		return;
	kfree(f->rbounce);
	kfree(f->wbounce);
	kfree(f);
	inst->fs = NULL;
}
