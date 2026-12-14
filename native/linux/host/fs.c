// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia-fs: BeringiaFS's ring (docs/adr/0010-host-filesystem.md) as a byte stream for its Linux server
 * (crates/fsd, beringia-fsd). The foreign kernel's file system (native/macos/kexts/BeringiaFS) registers a ring in its own RAM
 * (bh_fs_open, from BERINGIA_CALL_FS_OPEN): requests flow guest to host in its first area, replies host to guest in
 * its second (struct bh_ring_hdr, the counters and the sleeping flags of ADR 0008's rings). The server reads requests
 * from the device and writes replies to it; this file copies between the ring and the server's buffers, under one
 * spinlock and through bounce pages, so the server never maps the foreign kernel's memory and nothing touches the
 * ring once it is closed (bh_fs_close and the copies take the same lock).
 *
 * The server's end: one process at a time (EBUSY). read(2) returns request bytes (blocking unless O_NONBLOCK, at
 * least one byte), write(2) takes reply bytes (as many as fit), poll(2) says which. A new ring is a new stream: the
 * next read fails once with ECONNRESET (writes fail with it until that read), and the server forgets everything of
 * the old one. While no ring is registered, reads wait and writes fail with ENXIO.
 *
 * State the server's presence: the ring's state is BERINGIA_FS_SERVED while the device is held, else
 * BERINGIA_FS_NO_SERVER. When the server lets go, the ring is forgotten too (the kext then fails what was in flight
 * and opens a new one), so a new server never reads the rest of an old stream.
 *
 * Doorbells: the guest kicks (bh_fs_kick) when host_sleeping is set; this side sets it before it waits. The guest's
 * wakeup is device event bit 2, which is not there yet (ABI 5): until then the kext polls while it waits for replies.
 *
 * Instance N's device is /dev/beringia-fsN (docs/adr/0009-two-instances.md); its state is this file's statics.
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

#ifndef BH_FS_NAME
#define BH_FS_NAME      BH_DEV_NAME("beringia-fs")         /* instance N: beringia-fsN (internal.h) */
#endif
#define FS_BOUNCE       (64 * 1024)
#define FS_SERVED       1               /* abi.h's BERINGIA_FS_SERVED */
#define FS_NO_SERVER    4               /* BERINGIA_FS_NO_SERVER */
#define FS_MAGIC        0x4e524642u     /* "BFRN" */

static DEFINE_SPINLOCK(fs_lock);        /* the ring pointer and everything below; the host calls take it, irqs off */
static struct bh_ring_hdr *fs_hdr;      /* the registered ring, or NULL */
static u8 *fs_tx, *fs_rx;               /* its two areas */
static u32 fs_size;                     /* data_size */
static unsigned int fs_id, fs_gen;      /* the ring's id; a new ring bumps the generation */
static bool fs_server;                  /* the device is held */
static bool fs_hung_up;
static unsigned int fs_seen_gen;        /* the generation the server's reads have reported */
static u64 fs_requests, fs_replies;     /* bytes */
static unsigned int fs_sleepers;        /* the server's threads waiting for the guest: host_sleeping while > 0 */
static DECLARE_WAIT_QUEUE_HEAD(fs_wq);
static DEFINE_MUTEX(fs_rmutex);         /* one reader, one writer at a time: their bounce pages */
static DEFINE_MUTEX(fs_wmutex);
static u8 *fs_rbounce, *fs_wbounce;
static bool fs_published;

static void fs_set_state(unsigned int state)
{
	if (fs_hdr)
		WRITE_ONCE(fs_hdr->state, state);
}

/* ---- the foreign kernel's end: host calls (interrupts off, never sleeping) ---- */

long bh_fs_open(void *ring, unsigned long size, unsigned int *id)
{
	struct bh_ring_hdr *h = ring;
	unsigned long flags;
	u32 ds;

	if (!fs_published)
		return -ENODEV;
	if (!ring || ((unsigned long)ring & (PAGE_SIZE - 1)))
		return -EINVAL;
	ds = READ_ONCE(h->data_size);
	if (READ_ONCE(h->magic) != FS_MAGIC || READ_ONCE(h->version) != 1 || ds < (64u << 10) || ds > (4u << 20) ||
	    (ds & (ds - 1)) || size != 4096 + 2 * (unsigned long)ds)
		return -EINVAL;
	if (READ_ONCE(h->tx_head) || READ_ONCE(h->tx_tail) || READ_ONCE(h->rx_head) || READ_ONCE(h->rx_tail))
		return -EINVAL;         /* a new ring starts empty */
	spin_lock_irqsave(&fs_lock, flags);
	fs_hdr = h;                     /* one at a time: a new one replaces the old */
	fs_tx = (u8 *)ring + 4096;
	fs_rx = fs_tx + ds;
	fs_size = ds;
	fs_id++;
	fs_gen++;
	*id = fs_id;
	WRITE_ONCE(h->host_sleeping, fs_sleepers ? 1 : 0);
	fs_set_state(fs_server ? FS_SERVED : FS_NO_SERVER);
	spin_unlock_irqrestore(&fs_lock, flags);
	wake_up_interruptible(&fs_wq);
	return 0;
}
EXPORT_SYMBOL(bh_fs_open);

long bh_fs_kick(unsigned int id)
{
	bool ok;

	ok = READ_ONCE(fs_hdr) && READ_ONCE(fs_id) == id;
	if (ok)
		wake_up_interruptible(&fs_wq);
	return ok ? 0 : -ENODEV;
}
EXPORT_SYMBOL(bh_fs_kick);

long bh_fs_close(unsigned int id)
{
	unsigned long flags;

	spin_lock_irqsave(&fs_lock, flags);
	if (fs_hdr && fs_id == id) {
		fs_hdr = NULL;          /* no copy touches the ring after this: they all hold the lock */
		fs_tx = fs_rx = NULL;
	}
	spin_unlock_irqrestore(&fs_lock, flags);
	wake_up_interruptible(&fs_wq);
	return 0;
}
EXPORT_SYMBOL(bh_fs_close);

/* The run ended: the server sees end of file and lets the device (and the module) go. Any context. */
void bh_fs_hangup(void)
{
	unsigned long flags;

	if (!fs_published)
		return;
	spin_lock_irqsave(&fs_lock, flags);
	fs_hung_up = true;
	fs_hdr = NULL;
	fs_tx = fs_rx = NULL;
	spin_unlock_irqrestore(&fs_lock, flags);
	wake_up_interruptible(&fs_wq);
}
EXPORT_SYMBOL(bh_fs_hangup);

/* ---- the server's end ---- */

/* Lock held: a ring whose counters say more than its size is broken; it is forgotten (the kext opens a new one). */
static bool fs_broken(u64 head, u64 tail)
{
	if (head - tail <= fs_size)
		return false;
	bh_logf("fs: ring %u broken (head %llu, tail %llu): forgotten", fs_id, head, tail);
	fs_set_state(FS_NO_SERVER);
	fs_hdr = NULL;
	fs_tx = fs_rx = NULL;
	return true;
}

/* 1: requests (or news) to read; 2: room for replies (or news). */
static int fs_ready(void)
{
	unsigned long flags;
	int ready = 0;

	spin_lock_irqsave(&fs_lock, flags);
	if (fs_hung_up || (fs_hdr && fs_seen_gen != fs_gen)) {
		ready = 3;
	} else if (fs_hdr) {
		u64 txh = smp_load_acquire(&fs_hdr->tx_head), rxt = smp_load_acquire(&fs_hdr->rx_tail);

		if (txh != fs_hdr->tx_tail)
			ready |= 1;
		if (fs_hdr->rx_head - rxt < fs_size)
			ready |= 2;
	}
	spin_unlock_irqrestore(&fs_lock, flags);
	return ready;
}

static void fs_unsleep_locked(void)
{
	if (fs_sleepers)
		fs_sleepers--;
	if (!fs_sleepers && fs_hdr)
		WRITE_ONCE(fs_hdr->host_sleeping, 0);
}

/* Lock held, before waiting: count this waiter, tell the guest to kick, then look once more (ADR 0008's doorbell
 * order). 1: it is there after all (not counted any more), 0: wait, then fs_awake. The reader (requests) and the
 * writers (room for replies) wait independently, so the flag stays set until the last of them is awake: one that
 * woke must not silence the guest for another still asleep. */
static int fs_sleepy(int want)
{
	bool ready;

	if (!fs_hdr)
		return 0;
	fs_sleepers++;
	WRITE_ONCE(fs_hdr->host_sleeping, 1);
	smp_mb();
	if (want == 1)
		ready = smp_load_acquire(&fs_hdr->tx_head) != fs_hdr->tx_tail;
	else
		ready = fs_hdr->rx_head - smp_load_acquire(&fs_hdr->rx_tail) < fs_size;
	if (ready)
		fs_unsleep_locked();
	return ready;
}

static void fs_awake(void)
{
	unsigned long flags;

	spin_lock_irqsave(&fs_lock, flags);
	fs_unsleep_locked();
	spin_unlock_irqrestore(&fs_lock, flags);
}

static int fs_open(struct inode *inode, struct file *file)
{
	unsigned long flags;
	int err = 0;

	spin_lock_irqsave(&fs_lock, flags);
	if (fs_server)
		err = -EBUSY;
	else if (fs_hung_up)
		err = -ENXIO;
	else {
		fs_server = true;
		fs_seen_gen = fs_gen;   /* a ring registered before the server came is fresh: no news to report */
		fs_set_state(FS_SERVED);
	}
	spin_unlock_irqrestore(&fs_lock, flags);
	return err ? err : stream_open(inode, file);
}

static int fs_release(struct inode *inode, struct file *file)
{
	unsigned long flags;

	spin_lock_irqsave(&fs_lock, flags);
	fs_server = false;
	fs_set_state(FS_NO_SERVER);
	fs_hdr = NULL;                  /* the rest of this stream is no new server's */
	fs_tx = fs_rx = NULL;
	spin_unlock_irqrestore(&fs_lock, flags);
	return 0;
}

static ssize_t fs_read(struct file *file, char __user *ubuf, size_t len, loff_t *ppos)
{
	ssize_t ret;

	if (!len)
		return 0;
	if (mutex_lock_interruptible(&fs_rmutex))
		return -ERESTARTSYS;
	for (;;) {
		unsigned long flags;
		u64 head, tail;
		u32 n = 0, at, first;
		bool wait = false, counted = false;
		int intr;

		spin_lock_irqsave(&fs_lock, flags);
		if (fs_hung_up) {
			ret = 0;
		} else if (fs_hdr && fs_seen_gen != fs_gen) {
			fs_seen_gen = fs_gen;
			ret = -ECONNRESET;
		} else if (!fs_hdr) {
			ret = -EAGAIN;
			wait = true;
		} else {
			head = smp_load_acquire(&fs_hdr->tx_head);
			tail = fs_hdr->tx_tail;
			if (fs_broken(head, tail)) {
				ret = -EAGAIN;
				wait = true;
			} else if (head == tail) {
				ret = -EAGAIN;
				wait = counted = !fs_sleepy(1);
				if (!wait) {
					spin_unlock_irqrestore(&fs_lock, flags);
					continue;
				}
			} else {
				n = (u32)min_t(u64, head - tail, min_t(size_t, len, FS_BOUNCE));
				at = (u32)(tail & (fs_size - 1));
				first = min(n, fs_size - at);
				memcpy(fs_rbounce, fs_tx + at, first);
				memcpy(fs_rbounce + first, fs_tx, n - first);
				smp_store_release(&fs_hdr->tx_tail, tail + n);
				fs_requests += n;
				ret = n;
				/* the guest's producer waits for room only by polling now; device event bit 2 comes later */
			}
		}
		spin_unlock_irqrestore(&fs_lock, flags);
		if (!wait)
			break;
		if (file->f_flags & O_NONBLOCK) {
			if (counted)
				fs_awake();
			break;
		}
		mutex_unlock(&fs_rmutex);
		intr = wait_event_interruptible(fs_wq, fs_ready() & 1);
		if (counted)
			fs_awake();
		if (intr)
			return -ERESTARTSYS;
		if (mutex_lock_interruptible(&fs_rmutex))
			return -ERESTARTSYS;
	}
	if (ret > 0 && copy_to_user(ubuf, fs_rbounce, ret))
		ret = -EFAULT;          /* the bytes are gone from the ring: the server's own bug, and its stream is lost */
	mutex_unlock(&fs_rmutex);
	return ret;
}

static ssize_t fs_write(struct file *file, const char __user *ubuf, size_t len, loff_t *ppos)
{
	ssize_t done = 0;

	if (!len)
		return 0;
	if (mutex_lock_interruptible(&fs_wmutex))
		return -ERESTARTSYS;
	while ((size_t)done < len) {
		unsigned long flags;
		u32 n = (u32)min_t(size_t, len - done, FS_BOUNCE), room = 0, at, first;
		ssize_t err = 0;
		bool wait = false;
		int intr;

		if (copy_from_user(fs_wbounce, ubuf + done, n)) {
			err = -EFAULT;
			goto stop;
		}
		spin_lock_irqsave(&fs_lock, flags);
		if (fs_hung_up) {
			err = -EPIPE;
		} else if (!fs_hdr) {
			err = -ENXIO;           /* the ring went: these replies are nobody's */
		} else if (fs_seen_gen != fs_gen) {
			err = -ECONNRESET;      /* the reader reports it; until then nothing goes into the new ring */
		} else {
			u64 head = fs_hdr->rx_head, tail = smp_load_acquire(&fs_hdr->rx_tail);

			if (fs_broken(head, tail)) {
				err = -ENXIO;
			} else {
				room = min(n, fs_size - (u32)(head - tail));
				if (room) {
					at = (u32)(head & (fs_size - 1));
					first = min(room, fs_size - at);
					memcpy(fs_rx + at, fs_wbounce, first);
					memcpy(fs_rx, fs_wbounce + first, room - first);
					smp_store_release(&fs_hdr->rx_head, head + room);
					fs_replies += room;
				} else {
					wait = !fs_sleepy(2);  /* counted when it waits */
				}
			}
		}
		spin_unlock_irqrestore(&fs_lock, flags);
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
			fs_awake();
			if (!done)
				done = -EAGAIN;
			break;
		}
		mutex_unlock(&fs_wmutex);
		intr = wait_event_interruptible(fs_wq, fs_ready() & 2);
		fs_awake();
		if (intr)
			return done ? done : -ERESTARTSYS;
		if (mutex_lock_interruptible(&fs_wmutex))
			return done ? done : -ERESTARTSYS;
	}
	mutex_unlock(&fs_wmutex);
	if (done == -EPIPE)
		send_sig(SIGPIPE, current, 0);
	return done;
}

static __poll_t fs_poll(struct file *file, poll_table *wait)
{
	unsigned long flags;
	__poll_t mask = 0;
	int ready;

	poll_wait(file, &fs_wq, wait);
	ready = fs_ready();
	if (ready & 1)
		mask |= EPOLLIN | EPOLLRDNORM;
	if (ready & 2)
		mask |= EPOLLOUT | EPOLLWRNORM;
	spin_lock_irqsave(&fs_lock, flags);
	if (fs_hung_up)
		mask |= EPOLLHUP;
	else if (!(ready & 1) && fs_hdr)
		WRITE_ONCE(fs_hdr->host_sleeping, 1);  /* a poller waits for requests: the guest kicks (not counted) */
	spin_unlock_irqrestore(&fs_lock, flags);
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
	unsigned long flags;
	unsigned int id, state = 0;
	u64 rq, rp;
	bool server, ring;

	spin_lock_irqsave(&fs_lock, flags);
	id = fs_id;
	ring = fs_hdr != NULL;
	if (fs_hdr)
		state = READ_ONCE(fs_hdr->state);
	server = fs_server;
	rq = fs_requests;
	rp = fs_replies;
	spin_unlock_irqrestore(&fs_lock, flags);
	return sysfs_emit(buf, "server %d ring %d id %u state %u request_bytes %llu reply_bytes %llu\n", server, ring,
			  id, state, rq, rp);
}
static DEVICE_ATTR_RO(stats);

static struct attribute *fs_attrs[] = {
	&dev_attr_stats.attr,
	NULL,
};
ATTRIBUTE_GROUPS(fs);

static struct miscdevice fs_dev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = BH_FS_NAME,
	.fops = &fs_fops,
	.groups = fs_groups,
	.mode = 0600,
};

int bh_fs_init(void)
{
	int err;

	fs_rbounce = kmalloc(FS_BOUNCE, GFP_KERNEL);
	fs_wbounce = kmalloc(FS_BOUNCE, GFP_KERNEL);
	if (!fs_rbounce || !fs_wbounce) {
		err = -ENOMEM;
		goto fail;
	}
	err = misc_register(&fs_dev);
	if (err)
		goto fail;
	WRITE_ONCE(fs_published, true);
	return 0;
fail:
	kfree(fs_rbounce);
	kfree(fs_wbounce);
	fs_rbounce = fs_wbounce = NULL;
	return err;
}

void bh_fs_exit(void)
{
	if (!fs_published)
		return;
	WRITE_ONCE(fs_published, false);
	misc_deregister(&fs_dev);
	kfree(fs_rbounce);
	kfree(fs_wbounce);
	fs_rbounce = fs_wbounce = NULL;
}
