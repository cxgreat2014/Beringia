// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia-audio: the sound the foreign kernel plays, for a Linux process to play on (crates/audiod). One fixed
 * format, 48 000 Hz, two channels, 32-bit little-endian floats (native/include/beringia/abi.h).
 *
 * The foreign kernel's end is one host call, bh_audio_write, made by its sound driver (native/macos/kexts/BeringiaAudio) once for
 * each piece its sound card plug-in mixed. It runs with interrupts off and never sleeps, and it never holds the
 * foreign kernel back: with no process holding the device the bytes are taken and dropped, and a piece that does not
 * fit the ring (the reader is 0.68 s behind) is dropped whole. Both are counted. bh_audio_write(NULL, 0) says that the
 * foreign kernel's stream stopped or starts again: what is still queued is not played.
 *
 * Linux's end reads whole frames, sleeping while there are none; poll works. One process holds the device at a time
 * (EBUSY), and a new holder starts with new sound: what was queued before it came is dropped. bh_audio_hangup, when
 * the run ends: reads return 0, so the holder lets go of the device (and of the module) on its own.
 *
 * /sys/class/misc/beringia-audio/stats: queued bytes, the totals taken and dropped, resets. Instance N's device is
 * /dev/beringia-audioN (docs/adr/0009-two-instances.md); its state is this file's statics.
 */
#include <linux/fs.h>
#include <linux/miscdevice.h>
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
#define BH_AUDIO_NAME   BH_DEV_NAME("beringia-audio")      /* instance N: beringia-audioN (internal.h) */
#endif
#define AUDIO_CALL_MAX  4096            /* one host call moves at most a page (abi.h) */

struct bh_audio {
	spinlock_t lock;                /* the ring and the state; taken in the host-call context, interrupts off */
	struct bh_audio_ring ring;
	bool open;                      /* a Linux process holds the device */
	bool hung_up;                   /* the run ended */
	wait_queue_head_t wq;           /* Linux's reader */
	struct mutex io;                /* one read at a time: the bounce page */
	u8 *bounce;
	bool published;
	struct miscdevice misc;
};

static struct bh_audio audio0;

/* ---- the foreign kernel's end: a host call, interrupts off, never sleeping ---- */

/* Sound from the foreign kernel, whole frames: how many bytes were taken (0: the ring is full, they are dropped).
 * buf NULL and len 0: its stream stopped or starts again. */
long bh_audio_write(const void *buf, unsigned long len)
{
	struct bh_audio *a = &audio0;
	unsigned long flags;
	long ret;

	if (!READ_ONCE(a->published))
		return -ENODEV;
	if (len > AUDIO_CALL_MAX || len % BH_AUDIO_FRAME || (!buf) != (!len))
		return -EINVAL;
	spin_lock_irqsave(&a->lock, flags);
	if (!len) {
		bh_audio_reset(&a->ring);
		ret = 0;
	} else if (!a->open) {
		a->ring.dropped += len;
		ret = len;
	} else {
		ret = bh_audio_put(&a->ring, buf, len);
	}
	spin_unlock_irqrestore(&a->lock, flags);
	if (ret > 0)
		wake_up_interruptible(&a->wq);
	return ret;
}
EXPORT_SYMBOL(bh_audio_write);

/* The run ended: Linux's end sees end of file, and the holder of the device lets it go. Any context. */
void bh_audio_hangup(void)
{
	struct bh_audio *a = &audio0;
	unsigned long flags;

	if (!READ_ONCE(a->published))
		return;
	spin_lock_irqsave(&a->lock, flags);
	a->hung_up = true;
	bh_audio_reset(&a->ring);
	spin_unlock_irqrestore(&a->lock, flags);
	wake_up_interruptible(&a->wq);
}
EXPORT_SYMBOL(bh_audio_hangup);

/* ---- Linux's end: the device ---- */

static int audio_open(struct inode *inode, struct file *file)
{
	struct bh_audio *a = container_of(file->private_data, struct bh_audio, misc);
	unsigned long flags;
	int err = 0;

	if ((file->f_mode & FMODE_WRITE))
		return -EACCES;         /* the microphone is not there yet */
	spin_lock_irqsave(&a->lock, flags);
	if (a->open) {
		err = -EBUSY;
	} else if (a->hung_up) {
		err = -ENXIO;
	} else {
		a->open = true;
		bh_audio_reset(&a->ring);       /* what came before this holder is not played late */
	}
	spin_unlock_irqrestore(&a->lock, flags);
	if (err)
		return err;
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
	spin_unlock_irqrestore(&a->lock, flags);
	return 0;
}

/* Under the lock: a read would not sleep (a frame is queued, or the run ended). */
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
				break;                  /* a hangup reads as end of file */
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
			done = done ? done : -EFAULT;   /* those frames are lost: a broken reader's sound */
			break;
		}
		done += n;
	}
	mutex_unlock(&a->io);
	return done;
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
	.poll = audio_poll,
};

static ssize_t stats_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct bh_audio *a = &audio0;
	unsigned long flags;
	unsigned int queued;
	u64 bytes, dropped, resets;
	bool open;

	spin_lock_irqsave(&a->lock, flags);
	queued = bh_audio_used(&a->ring);
	bytes = a->ring.bytes;
	dropped = a->ring.dropped;
	resets = a->ring.resets;
	open = a->open;
	spin_unlock_irqrestore(&a->lock, flags);
	return sysfs_emit(buf, "open %d\nqueued %u\nbytes %llu\ndropped %llu\nresets %llu\n", open, queued, bytes, dropped,
	    resets);
}
static DEVICE_ATTR_RO(stats);

static struct attribute *audio_attrs[] = {
	&dev_attr_stats.attr,
	NULL,
};
ATTRIBUTE_GROUPS(audio);

int bh_audio_init(void)
{
	struct bh_audio *a = &audio0;
	int err;

	spin_lock_init(&a->lock);
	mutex_init(&a->io);
	init_waitqueue_head(&a->wq);
	a->ring.buf = vmalloc(BH_AUDIO_RING);
	a->bounce = kmalloc(PAGE_SIZE, GFP_KERNEL);
	if (!a->ring.buf || !a->bounce) {
		err = -ENOMEM;
		goto fail;
	}
	a->misc.minor = MISC_DYNAMIC_MINOR;
	a->misc.name = BH_AUDIO_NAME;
	a->misc.fops = &audio_fops;
	a->misc.groups = audio_groups;
	a->misc.mode = 0600;
	err = misc_register(&a->misc);
	if (err)
		goto fail;
	WRITE_ONCE(a->published, true);
	return 0;
fail:
	vfree(a->ring.buf);
	kfree(a->bounce);
	a->ring.buf = NULL;
	a->bounce = NULL;
	return err;
}

void bh_audio_exit(void)
{
	struct bh_audio *a = &audio0;

	if (!a->published)
		return;
	/* the foreign kernel no longer runs (its CPUs are gone before the module unloads): no host call races this */
	WRITE_ONCE(a->published, false);
	misc_deregister(&a->misc);
	vfree(a->ring.buf);
	kfree(a->bounce);
	a->ring.buf = NULL;
	a->bounce = NULL;
}
