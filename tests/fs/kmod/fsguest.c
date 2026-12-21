// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia_fstest.ko: native/linux/host/fs.c on its own, with a stand-in for the foreign kernel's end of BeringiaFS's ring, so the
 * server and its device can be tested on Linux without macOS (tests/fs/run.sh).
 *
 * /dev/beringia-fs-test is native/linux/host/fs.c's device (the server's end, as in a run). /dev/beringia-fs-guest plays the kext's
 * side of the ring: opening it makes a ring (ADR 0008's layout, 1 MiB each way) and registers it with bh_fs_open, as
 * BERINGIA_CALL_FS_OPEN would; write(2) puts request bytes into the guest-to-host area and kicks the host when it
 * sleeps; read(2) takes reply bytes from the host-to-guest area, polling every jiffy while there are none (the kext
 * will poll the same way until device event bit 2 exists). The host calls are made with interrupts off, as from the
 * host-call context. Closing it closes the ring (bh_fs_close), after which the host never touches it.
 */
#include <linux/delay.h>
#include <linux/fs.h>
#include <linux/miscdevice.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/poll.h>
#include <linux/sched/signal.h>
#include <linux/uaccess.h>
#include <linux/vmalloc.h>
#include "internal.h"

#define G_DATA          (1u << 20)
#define G_RING          (4096 + 2 * G_DATA)

static DEFINE_MUTEX(g_open_lock);
static DEFINE_MUTEX(g_wlock);
static DEFINE_MUTEX(g_rlock);
static struct bh_ring_hdr *g_hdr;
static u8 *g_tx, *g_rx;
static unsigned int g_id;
static bool g_open;

static struct bh_instance test_inst;

int bh_dev_register(struct bh_instance *inst, struct bh_dev *d, unsigned int slot,
		    const struct file_operations *fops, const struct attribute_group **groups,
		    const char *test_name, umode_t test_mode)
{
	int err;

	d->inst = inst;
	d->slot = slot;
	d->misc.minor = MISC_DYNAMIC_MINOR;
	d->misc.name = test_name;
	d->misc.fops = fops;
	d->misc.groups = groups;
	d->misc.mode = test_mode;
	err = misc_register(&d->misc);
	if (!err)
		d->registered = true;
	return err;
}

void bh_dev_unregister(struct bh_dev *d)
{
	if (!d || !d->registered)
		return;
	d->registered = false;
	misc_deregister(&d->misc);
}

struct bh_instance *bh_dev_open_inst(struct inode *inode, struct file *file)
{
	struct bh_dev *d = container_of(file->private_data, struct bh_dev, misc);

	return d->inst;
}

struct bh_instance *bh_dev_sysfs_inst(struct device *dev)
{
	struct miscdevice *m = dev_get_drvdata(dev);
	struct bh_dev *d = m ? container_of(m, struct bh_dev, misc) : NULL;

	return d ? d->inst : NULL;
}

void bh_inst_put(struct bh_instance *inst) {}

/* native/linux/host/fs.c logs through the host module's bh_logf; here, the kernel log */
void bh_logf(struct bh_instance *inst, const char *fmt, ...)
{
	va_list ap;

	va_start(ap, fmt);
	vprintk(fmt, ap);
	va_end(ap);
	printk("\n");
}

static void g_kick_if_sleeping(void)
{
	unsigned long flags;

	smp_mb();
	if (READ_ONCE(g_hdr->host_sleeping)) {
		local_irq_save(flags);
		bh_fs_kick(&test_inst, g_id);
		local_irq_restore(flags);
	}
}

static int g_open_fn(struct inode *inode, struct file *file)
{
	unsigned long flags;
	long r;

	mutex_lock(&g_open_lock);
	if (g_open) {
		mutex_unlock(&g_open_lock);
		return -EBUSY;
	}
	g_hdr = vzalloc(G_RING);        /* page aligned */
	if (!g_hdr) {
		mutex_unlock(&g_open_lock);
		return -ENOMEM;
	}
	g_hdr->magic = 0x4e524642u;
	g_hdr->version = 1;
	g_hdr->data_size = G_DATA;
	g_tx = (u8 *)g_hdr + 4096;
	g_rx = g_tx + G_DATA;
	local_irq_save(flags);
	r = bh_fs_open(&test_inst, g_hdr, G_RING, &g_id);
	local_irq_restore(flags);
	if (r) {
		vfree(g_hdr);
		g_hdr = NULL;
		mutex_unlock(&g_open_lock);
		return (int)r;
	}
	g_open = true;
	mutex_unlock(&g_open_lock);
	return stream_open(inode, file);
}

static int g_release(struct inode *inode, struct file *file)
{
	unsigned long flags;

	mutex_lock(&g_open_lock);
	local_irq_save(flags);
	bh_fs_close(&test_inst, g_id);
	local_irq_restore(flags);
	vfree(g_hdr);                   /* the host does not touch it after bh_fs_close */
	g_hdr = NULL;
	g_open = false;
	mutex_unlock(&g_open_lock);
	return 0;
}

/* requests: guest to host */
static ssize_t g_write(struct file *file, const char __user *ubuf, size_t len, loff_t *ppos)
{
	size_t done = 0;

	mutex_lock(&g_wlock);
	while (done < len) {
		u64 head = g_hdr->tx_head, tail = smp_load_acquire(&g_hdr->tx_tail);
		u32 room = G_DATA - (u32)(head - tail), n, at, first;

		if (READ_ONCE(g_hdr->state) != 1) {
			mutex_unlock(&g_wlock);
			return done ? (ssize_t)done : -EPIPE;   /* no server */
		}
		if (!room) {
			WRITE_ONCE(g_hdr->guest_sleeping, 1);
			smp_mb();
			if (smp_load_acquire(&g_hdr->tx_tail) == tail) {
				if (schedule_timeout_interruptible(1) && signal_pending(current)) {
					WRITE_ONCE(g_hdr->guest_sleeping, 0);
					mutex_unlock(&g_wlock);
					return done ? (ssize_t)done : -ERESTARTSYS;
				}
			}
			WRITE_ONCE(g_hdr->guest_sleeping, 0);
			continue;
		}
		n = min_t(size_t, room, len - done);
		at = (u32)(head & (G_DATA - 1));
		first = min(n, G_DATA - at);
		if (copy_from_user(g_tx + at, ubuf + done, first) ||
		    copy_from_user(g_tx, ubuf + done + first, n - first)) {
			mutex_unlock(&g_wlock);
			return done ? (ssize_t)done : -EFAULT;
		}
		smp_store_release(&g_hdr->tx_head, head + n);
		g_kick_if_sleeping();
		done += n;
	}
	mutex_unlock(&g_wlock);
	return done;
}

/* replies: host to guest */
static ssize_t g_read(struct file *file, char __user *ubuf, size_t len, loff_t *ppos)
{
	ssize_t ret;

	mutex_lock(&g_rlock);
	for (;;) {
		u64 tail = g_hdr->rx_tail, head = smp_load_acquire(&g_hdr->rx_head);
		u32 n, at, first;

		if (head != tail) {
			n = (u32)min_t(u64, head - tail, len);
			at = (u32)(tail & (G_DATA - 1));
			first = min(n, G_DATA - at);
			if (copy_to_user(ubuf, g_rx + at, first) || copy_to_user(ubuf + first, g_rx, n - first)) {
				ret = -EFAULT;
				break;
			}
			smp_store_release(&g_hdr->rx_tail, tail + n);
			g_kick_if_sleeping();
			ret = n;
			break;
		}
		if (READ_ONCE(g_hdr->state) != 1) {
			ret = -EPIPE;   /* the server went: what is in flight is lost */
			break;
		}
		WRITE_ONCE(g_hdr->guest_sleeping, 1);
		smp_mb();
		if (smp_load_acquire(&g_hdr->rx_head) == tail && schedule_timeout_interruptible(1) &&
		    signal_pending(current)) {
			ret = -ERESTARTSYS;
			break;
		}
		WRITE_ONCE(g_hdr->guest_sleeping, 0);
	}
	WRITE_ONCE(g_hdr->guest_sleeping, 0);
	mutex_unlock(&g_rlock);
	return ret;
}

static const struct file_operations g_fops = {
	.owner = THIS_MODULE,
	.open = g_open_fn,
	.release = g_release,
	.read = g_read,
	.write = g_write,
};

static struct miscdevice g_dev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "beringia-fs-guest",
	.fops = &g_fops,
	.mode = 0600,
};

static int __init fstest_init(void)
{
	int err = bh_fs_init(&test_inst);

	if (err)
		return err;
	err = misc_register(&g_dev);
	if (err) {
		bh_fs_exit(&test_inst);
		bh_fs_free(&test_inst);
		return err;
	}
	pr_info("beringia_fstest: /dev/%s (the server's end) and /dev/beringia-fs-guest (the stand-in kext's)\n",
		BH_FS_NAME);
	return 0;
}

static void __exit fstest_exit(void)
{
	misc_deregister(&g_dev);
	bh_fs_exit(&test_inst);
	bh_fs_free(&test_inst);
}

module_init(fstest_init);
module_exit(fstest_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("native/linux/host/fs.c with a stand-in for the foreign kernel's end of BeringiaFS's ring, for tests/fs");
