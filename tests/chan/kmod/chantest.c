// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia_chantest.ko: native/linux/host/chan.c on its own, with a stand-in for the foreign kernel's end, so the console channel
 * can be tested on Linux without macOS (tests/chan/run.sh).
 *
 * /dev/beringia-chan-test is native/linux/host/chan.c's device: Linux's end, as in a run. /dev/beringia-chan-guest plays
 * native/macos/kexts/BeringiaChannel: a kernel thread polls as the kext does (1 ms after traffic, 10 ms idle; here at least a jiffy)
 * and moves bytes between native/linux/host/chan.c's host calls, made with interrupts off as in the host-call context, and two
 * rings that the device's read, write and poll serve; opening and closing it reset the stream as the kext's do.
 * beringia-chand runs on it as on macOS's /dev/beringia-chan.
 */
#include <linux/fs.h>
#include <linux/kthread.h>
#include <linux/miscdevice.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/poll.h>
#include <linux/sched/signal.h>
#include <linux/slab.h>
#include <linux/uaccess.h>
#include <linux/wait.h>
#include "internal.h"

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

#define G_RING  65536
#define G_CALL  4096
#define G_FAST  1000                    /* polls at the fast rate after traffic */

struct gring {
	u8 *buf;
	unsigned int head, tail;
};

static struct {
	struct mutex lock;
	struct gring rx, tx;            /* from Linux, to Linux */
	bool open, daemon_reset, broken;
	wait_queue_head_t wq;           /* the device's readers and writers */
	wait_queue_head_t poll_wq;      /* the polling thread */
	bool kick;
	u8 *page;
	struct task_struct *thread;
	bool published;
} g;

static unsigned int used(const struct gring *r) { return r->head - r->tail; }
static unsigned int room(const struct gring *r) { return G_RING - used(r); }

static void gput(struct gring *r, const u8 *src, unsigned int n)
{
	unsigned int at = r->head % G_RING, first = min(n, G_RING - at);

	memcpy(r->buf + at, src, first);
	memcpy(r->buf, src + first, n - first);
	r->head += n;
}

static void gpeek(const struct gring *r, u8 *dst, unsigned int n)
{
	unsigned int at = r->tail % G_RING, first = min(n, G_RING - at);

	memcpy(dst, r->buf + at, first);
	memcpy(dst + first, r->buf, n - first);
}

/* host calls as the foreign kernel makes them: interrupts off */
static long hc_write(const void *buf, unsigned long len)
{
	unsigned long flags;
	long r;

	local_irq_save(flags);
	r = bh_chan_write(&test_inst, buf, len);
	local_irq_restore(flags);
	return r;
}

static long hc_read(void *buf, unsigned long size)
{
	unsigned long flags;
	long r;

	local_irq_save(flags);
	r = bh_chan_read(&test_inst, buf, size);
	local_irq_restore(flags);
	return r;
}

static void kick(void)
{
	WRITE_ONCE(g.kick, true);
	wake_up_interruptible(&g.poll_wq);
}

/* Lock held. notify: this end restarted (open, close); else the host said Linux's end did (ECONNRESET). */
static void g_reset(bool notify)
{
	g.rx.head = g.rx.tail = 0;
	g.tx.head = g.tx.tail = 0;
	g.daemon_reset = g.open && !notify;
	if (notify)
		hc_write(NULL, 0);
	wake_up_interruptible(&g.wq);
}

static bool g_pull(void)
{
	bool got = false;

	while (room(&g.rx)) {
		unsigned int want = min_t(unsigned int, room(&g.rx), G_CALL);
		long r = hc_read(g.page, want);

		if (r == -ECONNRESET) {
			g_reset(false);
			return true;
		}
		if (r < 0) {
			pr_warn("beringia_chantest: read host call: %ld\n", r);
			g.broken = true;
			break;
		}
		if (!r)
			break;
		gput(&g.rx, g.page, r);
		got = true;
		if (r < want)
			break;
	}
	if (got)
		wake_up_interruptible(&g.wq);
	return got;
}

static bool g_flush(void)
{
	bool sent = false;

	while (used(&g.tx)) {
		unsigned int n = min_t(unsigned int, used(&g.tx), G_CALL);
		long r;

		gpeek(&g.tx, g.page, n);
		r = hc_write(g.page, n);
		if (r == -ECONNRESET) {
			g_reset(false);
			return true;
		}
		if (r == -EAGAIN)
			break;
		if (r < 0) {
			pr_warn("beringia_chantest: write host call: %ld\n", r);
			g.broken = true;
			break;
		}
		g.tx.tail += r;
		sent = true;
		if (r < n)
			break;
	}
	if (sent)
		wake_up_interruptible(&g.wq);
	return sent;
}

static int g_thread(void *unused)
{
	unsigned int quiet = G_FAST;

	while (!kthread_should_stop()) {
		bool active = false;

		mutex_lock(&g.lock);
		if (g.open && !g.broken) {
			active |= g_pull();
			active |= g_flush();
		}
		mutex_unlock(&g.lock);
		if (active)
			quiet = 0;
		else if (quiet < G_FAST)
			quiet++;
		wait_event_interruptible_timeout(g.poll_wq, READ_ONCE(g.kick) || kthread_should_stop(),
						 msecs_to_jiffies(quiet < G_FAST ? 1 : 10));
		WRITE_ONCE(g.kick, false);
	}
	return 0;
}

static int g_open(struct inode *inode, struct file *file)
{
	int err = 0;

	mutex_lock(&g.lock);
	if (g.open) {
		err = -EBUSY;
	} else {
		g.open = true;
		g.broken = false;
		g_reset(true);
	}
	mutex_unlock(&g.lock);
	kick();
	return err ? err : stream_open(inode, file);
}

static int g_release(struct inode *inode, struct file *file)
{
	mutex_lock(&g.lock);
	g.open = false;
	g_reset(true);
	mutex_unlock(&g.lock);
	return 0;
}

static bool g_readable(void)
{
	return used(&g.rx) || READ_ONCE(g.daemon_reset) || READ_ONCE(g.broken);
}

static bool g_writable(void)
{
	return room(&g.tx) || READ_ONCE(g.daemon_reset) || READ_ONCE(g.broken);
}

static ssize_t g_read(struct file *file, char __user *ubuf, size_t len, loff_t *ppos)
{
	ssize_t ret;

	mutex_lock(&g.lock);
	for (;;) {
		if (g.daemon_reset) {
			g.daemon_reset = false;
			ret = -ECONNRESET;
			break;
		}
		if (used(&g.rx)) {
			unsigned int n = min_t(size_t, len, used(&g.rx)), at = g.rx.tail % G_RING;
			unsigned int first = min(n, G_RING - at);
			bool was_full = !room(&g.rx);

			if (copy_to_user(ubuf, g.rx.buf + at, first) ||
			    copy_to_user(ubuf + first, g.rx.buf, n - first)) {
				ret = -EFAULT;
				break;
			}
			g.rx.tail += n;
			ret = n;
			if (was_full)
				kick();
			break;
		}
		if (g.broken) {
			ret = -ENXIO;
			break;
		}
		if (file->f_flags & O_NONBLOCK) {
			ret = -EAGAIN;
			break;
		}
		mutex_unlock(&g.lock);
		if (wait_event_interruptible(g.wq, g_readable()))
			return -ERESTARTSYS;
		mutex_lock(&g.lock);
	}
	mutex_unlock(&g.lock);
	return ret;
}

static ssize_t g_write(struct file *file, const char __user *ubuf, size_t len, loff_t *ppos)
{
	ssize_t done = 0;

	mutex_lock(&g.lock);
	if (g.daemon_reset) {
		g.daemon_reset = false;
		mutex_unlock(&g.lock);
		return -ECONNRESET;
	}
	while ((size_t)done < len) {
		unsigned int n = min_t(size_t, len - done, room(&g.tx));
		unsigned int at = g.tx.head % G_RING, first = min(n, G_RING - at);

		if (!n) {
			if (done)
				break;
			if (file->f_flags & O_NONBLOCK) {
				done = -EAGAIN;
				break;
			}
			mutex_unlock(&g.lock);
			if (wait_event_interruptible(g.wq, g_writable()))
				return -ERESTARTSYS;
			mutex_lock(&g.lock);
			if (g.daemon_reset) {
				g.daemon_reset = false;
				done = -ECONNRESET;
				break;
			}
			continue;
		}
		if (copy_from_user(g.tx.buf + at, ubuf + done, first) ||
		    copy_from_user(g.tx.buf, ubuf + done + first, n - first)) {
			if (!done)
				done = -EFAULT;
			break;
		}
		g.tx.head += n;
		done += n;
		g_flush();              /* at once, as the kext does: no wait for the next poll */
		if (g.daemon_reset)
			break;          /* the bytes went with the old stream; the next call reports it */
	}
	mutex_unlock(&g.lock);
	return done;
}

static __poll_t g_poll(struct file *file, poll_table *wait)
{
	__poll_t mask = 0;

	poll_wait(file, &g.wq, wait);
	mutex_lock(&g.lock);
	if (g.daemon_reset || g.broken)
		mask = EPOLLIN | EPOLLRDNORM | EPOLLOUT | EPOLLWRNORM;
	else {
		if (used(&g.rx))
			mask |= EPOLLIN | EPOLLRDNORM;
		if (room(&g.tx))
			mask |= EPOLLOUT | EPOLLWRNORM;
	}
	mutex_unlock(&g.lock);
	return mask;
}

static const struct file_operations g_fops = {
	.owner = THIS_MODULE,
	.open = g_open,
	.release = g_release,
	.read = g_read,
	.write = g_write,
	.poll = g_poll,
};

static struct miscdevice g_dev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "beringia-chan-guest",
	.fops = &g_fops,
	.mode = 0600,
};

static int __init chantest_init(void)
{
	int err;

	mutex_init(&g.lock);
	init_waitqueue_head(&g.wq);
	init_waitqueue_head(&g.poll_wq);
	g.rx.buf = kmalloc(G_RING, GFP_KERNEL);
	g.tx.buf = kmalloc(G_RING, GFP_KERNEL);
	g.page = kmalloc(G_CALL, GFP_KERNEL);
	err = -ENOMEM;
	if (!g.rx.buf || !g.tx.buf || !g.page)
		goto fail;
	err = bh_chan_init(&test_inst);
	if (err)
		goto fail;
	err = misc_register(&g_dev);
	if (err)
		goto fail_chan;
	g.thread = kthread_run(g_thread, NULL, "beringia-chantest");
	if (IS_ERR(g.thread)) {
		err = PTR_ERR(g.thread);
		goto fail_dev;
	}
	pr_info("beringia_chantest: /dev/%s (Linux's end) and /dev/beringia-chan-guest (the stand-in kext's)\n",
		BH_CHAN_NAME);
	return 0;
fail_dev:
	misc_deregister(&g_dev);
fail_chan:
	bh_chan_exit(&test_inst);
	bh_chan_free(&test_inst);
fail:
	kfree(g.rx.buf);
	kfree(g.tx.buf);
	kfree(g.page);
	return err;
}

static void __exit chantest_exit(void)
{
	kthread_stop(g.thread);
	misc_deregister(&g_dev);
	bh_chan_exit(&test_inst);
	bh_chan_free(&test_inst);
	kfree(g.rx.buf);
	kfree(g.tx.buf);
	kfree(g.page);
}

module_init(chantest_init);
module_exit(chantest_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("native/linux/host/chan.c with a stand-in for the foreign kernel's end, for tests/chan");
