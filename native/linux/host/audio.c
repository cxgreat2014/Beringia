// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia/<N>/audio: per-instance PCM audio stream (48 kHz, stereo, f32le) for beringia-audiod.
 * Sysfs stats: /sys/class/beringia/beringia<N>-audio/stats.
 */
#include <linux/fs.h>
#include <linux/ioctl.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/poll.h>
#include <linux/sched/signal.h>
#include <linux/slab.h>
#include <linux/spinlock.h>
#include <linux/string.h>
#include <linux/uaccess.h>
#include <linux/vmalloc.h>
#include <linux/wait.h>
#include "internal.h"
#include "audioring.h"

#ifndef BH_AUDIO_NAME
#define BH_AUDIO_NAME   "beringia-audio"
#endif
#define AUDIO_CALL_MAX  4096
#define BH_AUDIO_IOC_MIC_ACTIVE _IOR('B', 0x41, int)

struct bh_audio {
	struct bh_instance *inst;
	spinlock_t lock;
	struct bh_audio_ring ring;
	struct bh_audio_ring in_ring;
	bool open;
	bool hung_up;
	bool mic_active;
	bool mic_changed;
	wait_queue_head_t wq;
	struct mutex io;
	struct mutex in_io;
	u8 *bounce;
	u8 *in_bounce;
	bool published;
	struct bh_dev dev;
};

long bh_audio_write(struct bh_instance *inst, const void *buf, unsigned long len)
{
	struct bh_audio *a = inst ? inst->audio : NULL;
	unsigned long flags;
	long ret;

	if (!a || !READ_ONCE(a->published))
		return -ENODEV;
	if (len > AUDIO_CALL_MAX || len % BH_AUDIO_FRAME || (!buf) != (!len))
		return -EINVAL;
	spin_lock_irqsave(&a->lock, flags);
	if (!len) {
		bh_audio_reset(&a->ring);
		ret = 0;
	} else if (!a->open) {
		a->ring.dropped += len;
		ret = (long)len;
	} else {
		ret = bh_audio_put(&a->ring, buf, len);
	}
	spin_unlock_irqrestore(&a->lock, flags);
	if (ret > 0)
		wake_up_interruptible(&a->wq);
	return ret;
}
EXPORT_SYMBOL(bh_audio_write);

long bh_audio_read(struct bh_instance *inst, void *buf, unsigned long len)
{
	struct bh_audio *a = inst ? inst->audio : NULL;
	unsigned long flags;
	long ret;
	bool wake = false;

	if (!a || !READ_ONCE(a->published))
		return -ENODEV;
	if (!buf) {
		if (len > 1)
			return -EINVAL;
		spin_lock_irqsave(&a->lock, flags);
		if (a->mic_active != (len != 0)) {
			a->mic_active = (len != 0);
			a->mic_changed = true;
			wake = true;
		}
		bh_audio_reset(&a->in_ring);
		spin_unlock_irqrestore(&a->lock, flags);
		if (wake)
			wake_up_interruptible(&a->wq);
		return 0;
	}
	if (!len || len > AUDIO_CALL_MAX || len % BH_AUDIO_FRAME)
		return -EINVAL;
	spin_lock_irqsave(&a->lock, flags);
	ret = bh_audio_get(&a->in_ring, buf, (unsigned int)len);
	spin_unlock_irqrestore(&a->lock, flags);
	if (ret > 0)
		wake_up_interruptible(&a->wq);
	return ret;
}
EXPORT_SYMBOL(bh_audio_read);

void bh_audio_hangup(struct bh_instance *inst)
{
	struct bh_audio *a = inst ? inst->audio : NULL;
	unsigned long flags;

	if (!a || !READ_ONCE(a->published))
		return;
	spin_lock_irqsave(&a->lock, flags);
	a->hung_up = true;
	a->mic_active = false;
	a->mic_changed = true;
	bh_audio_reset(&a->ring);
	bh_audio_reset(&a->in_ring);
	spin_unlock_irqrestore(&a->lock, flags);
	wake_up_interruptible(&a->wq);
}
EXPORT_SYMBOL(bh_audio_hangup);

static int audio_open(struct inode *inode, struct file *file)
{
	struct bh_instance *inst = bh_dev_open_inst(inode, file);
	struct bh_audio *a;
	unsigned long flags;
	int err = 0;

	if (!inst || !inst->audio) {
		bh_inst_put(inst);
		return -ENODEV;
	}
	a = inst->audio;
	spin_lock_irqsave(&a->lock, flags);
	if (a->open) {
		err = -EBUSY;
	} else if (a->hung_up) {
		err = -ENXIO;
	} else {
		a->open = true;
		a->mic_changed = true;
		bh_audio_reset(&a->ring);
		bh_audio_reset(&a->in_ring);
	}
	spin_unlock_irqrestore(&a->lock, flags);
	if (err) {
		bh_inst_put(inst);
		return err;
	}
	file->private_data = a;
	return stream_open(inode, file);
}

static int audio_release(struct inode *inode, struct file *file)
{
	struct bh_audio *a = file->private_data;
	unsigned long flags;

	spin_lock_irqsave(&a->lock, flags);
	a->open = false;
	bh_audio_reset(&a->ring);
	bh_audio_reset(&a->in_ring);
	spin_unlock_irqrestore(&a->lock, flags);
	bh_inst_put(a->inst);
	return 0;
}

static bool audio_readable(struct bh_audio *a)
{
	unsigned long flags;
	bool ready;

	spin_lock_irqsave(&a->lock, flags);
	ready = a->hung_up || bh_audio_used(&a->ring) >= BH_AUDIO_FRAME;
	spin_unlock_irqrestore(&a->lock, flags);
	return ready;
}

static ssize_t audio_read(struct file *file, char __user *ubuf, size_t len, loff_t *ppos)
{
	struct bh_audio *a = file->private_data;
	ssize_t done = 0;

	if (len < BH_AUDIO_FRAME)
		return -EINVAL;
	if (mutex_lock_interruptible(&a->io))
		return -ERESTARTSYS;
	while ((size_t)done + BH_AUDIO_FRAME <= len) {
		unsigned long flags;
		unsigned int n;
		bool hup;

		spin_lock_irqsave(&a->lock, flags);
		hup = a->hung_up;
		n = bh_audio_get(&a->ring, a->bounce, min_t(size_t, len - done, PAGE_SIZE));
		spin_unlock_irqrestore(&a->lock, flags);
		if (!n) {
			if (done || hup)
				break;
			if (file->f_flags & O_NONBLOCK) {
				done = -EAGAIN;
				break;
			}
			mutex_unlock(&a->io);
			if (wait_event_interruptible(a->wq, audio_readable(a)))
				return -ERESTARTSYS;
			if (mutex_lock_interruptible(&a->io))
				return -ERESTARTSYS;
			continue;
		}
		if (copy_to_user(ubuf + done, a->bounce, n)) {
			done = done ? done : -EFAULT;
			break;
		}
		done += n;
	}
	mutex_unlock(&a->io);
	return done;
}

static ssize_t audio_write(struct file *file, const char __user *ubuf, size_t len, loff_t *ppos)
{
	struct bh_audio *a = file->private_data;
	ssize_t done = 0;

	if (len < BH_AUDIO_FRAME)
		return -EINVAL;
	if (mutex_lock_interruptible(&a->in_io))
		return -ERESTARTSYS;
	while ((size_t)done + BH_AUDIO_FRAME <= len) {
		unsigned long flags;
		size_t chunk = min_t(size_t, len - done, PAGE_SIZE);
		bool hup;

		chunk -= chunk % BH_AUDIO_FRAME;
		if (copy_from_user(a->in_bounce, ubuf + done, chunk)) {
			done = done ? done : -EFAULT;
			break;
		}
		spin_lock_irqsave(&a->lock, flags);
		hup = a->hung_up;
		if (!hup)
			bh_audio_put(&a->in_ring, a->in_bounce, (unsigned int)chunk);
		spin_unlock_irqrestore(&a->lock, flags);
		if (hup) {
			done = done ? done : -EPIPE;
			break;
		}
		done += chunk;
	}
	mutex_unlock(&a->in_io);
	return done;
}

static long audio_ioctl(struct file *file, unsigned int cmd, unsigned long arg)
{
	struct bh_audio *a = file->private_data;
	unsigned long flags;
	int active;

	if (cmd != BH_AUDIO_IOC_MIC_ACTIVE)
		return -ENOTTY;
	spin_lock_irqsave(&a->lock, flags);
	active = a->mic_active ? 1 : 0;
	a->mic_changed = false;
	spin_unlock_irqrestore(&a->lock, flags);
	return copy_to_user((int __user *)arg, &active, sizeof(active)) ? -EFAULT : 0;
}

static __poll_t audio_poll(struct file *file, poll_table *wait)
{
	struct bh_audio *a = file->private_data;
	unsigned long flags;
	__poll_t mask = 0;

	poll_wait(file, &a->wq, wait);
	spin_lock_irqsave(&a->lock, flags);
	if (bh_audio_used(&a->ring) >= BH_AUDIO_FRAME)
		mask |= EPOLLIN | EPOLLRDNORM;
	if (BH_AUDIO_RING - bh_audio_used(&a->in_ring) >= BH_AUDIO_FRAME)
		mask |= EPOLLOUT | EPOLLWRNORM;
	if (a->mic_changed)
		mask |= EPOLLPRI;
	if (a->hung_up)
		mask |= EPOLLIN | EPOLLHUP;
	spin_unlock_irqrestore(&a->lock, flags);
	return mask;
}

static const struct file_operations audio_fops = {
	.owner = THIS_MODULE,
	.open = audio_open,
	.release = audio_release,
	.read = audio_read,
	.write = audio_write,
	.poll = audio_poll,
	.unlocked_ioctl = audio_ioctl,
};

static ssize_t stats_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct bh_instance *inst = bh_dev_sysfs_inst(dev);
	struct bh_audio *a = inst ? inst->audio : NULL;
	unsigned long flags;
	unsigned int queued, in_queued;
	u64 bytes, dropped, resets, in_bytes, in_dropped;
	bool open, mic_active;

	if (!a)
		return -ENODEV;
	spin_lock_irqsave(&a->lock, flags);
	queued = bh_audio_used(&a->ring);
	bytes = a->ring.bytes;
	dropped = a->ring.dropped;
	resets = a->ring.resets;
	in_queued = bh_audio_used(&a->in_ring);
	in_bytes = a->in_ring.bytes;
	in_dropped = a->in_ring.dropped;
	open = a->open;
	mic_active = a->mic_active;
	spin_unlock_irqrestore(&a->lock, flags);
	return sysfs_emit(buf,
			  "open %d\nqueued %u\nbytes %llu\ndropped %llu\nresets %llu\n"
			  "mic_active %d\nin_queued %u\nin_bytes %llu\nin_dropped %llu\n",
			  open, queued, bytes, dropped, resets, mic_active, in_queued, in_bytes, in_dropped);
}
static DEVICE_ATTR_RO(stats);

static struct attribute *audio_attrs[] = {
	&dev_attr_stats.attr,
	NULL,
};
ATTRIBUTE_GROUPS(audio);

int bh_audio_init(struct bh_instance *inst)
{
	struct bh_audio *a;
	int err;

	if (!inst)
		return -EINVAL;
	a = kzalloc(sizeof(*a), GFP_KERNEL);
	if (!a)
		return -ENOMEM;
	a->inst = inst;
	spin_lock_init(&a->lock);
	mutex_init(&a->io);
	mutex_init(&a->in_io);
	init_waitqueue_head(&a->wq);
	a->ring.buf = vmalloc(BH_AUDIO_RING);
	a->in_ring.buf = vmalloc(BH_AUDIO_RING);
	a->bounce = kmalloc(PAGE_SIZE, GFP_KERNEL);
	a->in_bounce = kmalloc(PAGE_SIZE, GFP_KERNEL);
	if (!a->ring.buf || !a->in_ring.buf || !a->bounce || !a->in_bounce) {
		err = -ENOMEM;
		goto fail;
	}
	inst->audio = a;
	err = bh_dev_register(inst, &a->dev, BH_DEV_AUDIO, &audio_fops, audio_groups, BH_AUDIO_NAME, 0600);
	if (err) {
		inst->audio = NULL;
		goto fail;
	}
	WRITE_ONCE(a->published, true);
	return 0;
fail:
	vfree(a->ring.buf);
	vfree(a->in_ring.buf);
	kfree(a->bounce);
	kfree(a->in_bounce);
	kfree(a);
	return err;
}

void bh_audio_exit(struct bh_instance *inst)
{
	struct bh_audio *a = inst ? inst->audio : NULL;

	if (!a || !a->published)
		return;
	bh_audio_hangup(inst);
	WRITE_ONCE(a->published, false);
	bh_dev_unregister(&a->dev);
}

void bh_audio_free(struct bh_instance *inst)
{
	struct bh_audio *a = inst ? inst->audio : NULL;

	if (!a)
		return;
	vfree(a->ring.buf);
	vfree(a->in_ring.buf);
	kfree(a->bounce);
	kfree(a->in_bounce);
	kfree(a);
	inst->audio = NULL;
}
