// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia_gputest.ko: native/linux/host/gpu.c on its own, with a stand-in for the guest's end, so that beringia-gpud can be tested
 * through the real /dev/beringia-gpu code without macOS (tests/gpu/run.sh).
 *
 * Kbuild builds it as instance 9 (docs/adr/0009-two-instances.md): native/linux/host/gpu.c's device is /dev/beringia-gpu9 and its
 * exports are bh9_*, so it loads beside the host modules of instances 0 and 1.
 *
 * /dev/beringia-gpu9-guest (gputest.h) plays the kext's user client and the loader together:
 * - each open file may make one ring: pages from the page allocator (contiguous, as the kext's wired allocation), the
 *   header as the kext writes it (ring.h), registered with bh_gpu_open with interrupts off, as in a host call;
 * - the process maps the ring, rings the daemon (bh_gpu_kick, interrupts off) and sleeps for device events;
 * - closing the file, or the death of its process, closes the ring as the kext's clientDied does (bh_gpu_close), and
 *   the pages are freed only once the header says CLOSED.
 * The host functions gpu.c calls (bh_phys, bh_kick, bh_logf) are this file's: bh_phys knows the rings' pages, and
 * bh_kick does what XNU's interrupt path and the kext would with a device event.
 */
#include <linux/fs.h>
#include <linux/gfp.h>
#include <linux/list.h>
#include <linux/miscdevice.h>
#include <linux/mm.h>
#include <linux/module.h>
#include <linux/poll.h>
#include <linux/slab.h>
#include <linux/spinlock.h>
#include <linux/uaccess.h>
#include <linux/wait.h>
#include <linux/workqueue.h>
#include "internal.h"
#include <beringia/abi.h>
#include "beringia/ring.h"
#include "gputest.h"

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

struct gring {
	struct list_head link;
	struct page *pages;
	unsigned int order, size, id;
	u64 pa;
	bool registered;
	unsigned long closed_at;        /* jiffies when the file closed it */
	struct delayed_work free_work;
};

struct gfile {
	struct gring *ring;
	long seen;                      /* the events this file has read */
	bool poked;                     /* its own write(2) */
};

static DEFINE_SPINLOCK(g_lock);     /* the ring list: bh_phys runs with interrupts off */
static LIST_HEAD(g_rings);
static volatile bh_u64 g_events;    /* where bh_device_event writes: struct beringia_shared's word, CPU 0's pending */
static volatile unsigned int g_pending;
static atomic_long_t g_count;       /* GPU events taken */
static DECLARE_WAIT_QUEUE_HEAD(g_wq);

void *bh_phys(struct bh_instance *inst, bh_u64 pa, bh_u64 len)
{
	struct gring *r;
	unsigned long flags;
	void *va = NULL;

	spin_lock_irqsave(&g_lock, flags);
	list_for_each_entry(r, &g_rings, link) {
		u64 end = r->pa + (PAGE_SIZE << r->order);

		if (pa >= r->pa && len <= end - r->pa && pa - r->pa <= end - r->pa - len) {
			va = page_address(r->pages) + (pa - r->pa);
			break;
		}
	}
	spin_unlock_irqrestore(&g_lock, flags);
	return va;
}

/* What XNU's interrupt path does with BERINGIA_PENDING_DEVICE (take the word with an exchange, call the handler of
 * each bit) and what the kext's GPU handler does (wake the waiters, who look at their rings). */
void bh_kick(struct bh_instance *inst, int cpu)
{
	if (!(__atomic_exchange_n(&g_pending, 0, __ATOMIC_SEQ_CST) & 1))
		return;
	if (__atomic_exchange_n(&g_events, 0, __ATOMIC_SEQ_CST) & 1) {
		atomic_long_inc(&g_count);
		wake_up_interruptible_all(&g_wq);
	}
}

void bh_logf(struct bh_instance *inst, const char *fmt, ...)
{
	char buf[256];
	va_list ap;

	va_start(ap, fmt);
	vscnprintf(buf, sizeof(buf), fmt, ap);
	va_end(ap);
	pr_info("beringia9: %s\n", buf);
}

static void g_free(struct gring *r)
{
	unsigned long flags;

	spin_lock_irqsave(&g_lock, flags);
	list_del(&r->link);
	spin_unlock_irqrestore(&g_lock, flags);
	__free_pages(r->pages, r->order);
	kfree(r);
}

/* The kext frees a closed ring's pages once the header says CLOSED (the host let go of them), never before. */
static void g_free_work(struct work_struct *w)
{
	struct gring *r = container_of(to_delayed_work(w), struct gring, free_work);
	struct beringia_gpu_ring_hdr *h = page_address(r->pages);
	unsigned int state = smp_load_acquire(&h->state);

	if (state == BERINGIA_GPU_CLOSED) {
		pr_info("beringia9: ring %u CLOSED %u ms after its close: pages freed\n", r->id,
			jiffies_to_msecs(jiffies - r->closed_at));
		g_free(r);
		return;
	}
	if (time_after(jiffies, r->closed_at + 5 * HZ)) {
		pr_warn("beringia9: ring %u still in state %u 5 s after its close: its pages stay\n", r->id, state);
		return;         /* freed at unload */
	}
	schedule_delayed_work(&r->free_work, msecs_to_jiffies(10));
}

static int g_open(struct inode *inode, struct file *file)
{
	struct gfile *f = kzalloc(sizeof(*f), GFP_KERNEL);

	if (!f)
		return -ENOMEM;
	f->seen = atomic_long_read(&g_count);
	file->private_data = f;
	return 0;
}

static int g_release(struct inode *inode, struct file *file)
{
	struct gfile *f = file->private_data;
	struct gring *r = f->ring;
	unsigned long flags;
	long ret;

	if (r) {
		local_irq_save(flags);
		ret = bh_gpu_close(&test_inst, r->id);
		local_irq_restore(flags);
		if (ret)
			pr_warn("beringia9: closing ring %u: %ld\n", r->id, ret);
		r->closed_at = jiffies;
		schedule_delayed_work(&r->free_work, 0);
	}
	kfree(f);
	return 0;
}

static long g_make(struct gfile *f, struct gputest_open __user *arg)
{
	struct gputest_open o;
	struct gring *r;
	unsigned long flags;
	unsigned int id = 0;
	u64 d;
	long ret;

	if (copy_from_user(&o, arg, sizeof(o)))
		return -EFAULT;
	if (f->ring)
		return -EBUSY;
	d = o.data_size;
	if (!bgr_data_size(BGR_HDR_PAGE + 2 * d))
		return -EINVAL;
	r = kzalloc(sizeof(*r), GFP_KERNEL);
	if (!r)
		return -ENOMEM;
	r->size = BGR_HDR_PAGE + 2 * d;
	r->order = get_order(r->size);
	if (r->order > MAX_PAGE_ORDER) {        /* 4 MiB rings need more than the page allocator gives at once */
		kfree(r);
		return -E2BIG;
	}
	r->pages = alloc_pages(GFP_KERNEL | __GFP_ZERO, r->order);
	if (!r->pages) {
		kfree(r);
		return -ENOMEM;
	}
	r->pa = page_to_phys(r->pages);
	INIT_DELAYED_WORK(&r->free_work, g_free_work);
	bgr_init_header(page_address(r->pages), d);
	spin_lock_irqsave(&g_lock, flags);
	list_add(&r->link, &g_rings);
	spin_unlock_irqrestore(&g_lock, flags);
	/* the loader's BERINGIA_CALL_GPU_OPEN: in a host call, interrupts off */
	local_irq_save(flags);
	ret = bh_gpu_open(&test_inst, r->pa, r->size, o.flags, 0, &id);	/* no state word: no process maps the stand-in's rings */
	local_irq_restore(flags);
	o.ring_size = r->size;
	o.id = id;
	o.status = (int)ret;
	if (ret) {
		g_free(r);
	} else {
		r->id = id;
		r->registered = true;
		f->ring = r;
	}
	if (copy_to_user(arg, &o, sizeof(o)))
		return -EFAULT;
	return ret;
}

static long g_ioctl(struct file *file, unsigned int cmd, unsigned long arg)
{
	struct gfile *f = file->private_data;
	unsigned long flags;
	long ret;

	switch (cmd) {
	case GPUTEST_IOC_OPEN:
		return g_make(f, (struct gputest_open __user *)arg);
	case GPUTEST_IOC_KICK:
		if (!f->ring)
			return -EINVAL;
		local_irq_save(flags);
		ret = bh_gpu_kick(&test_inst, f->ring->id);
		local_irq_restore(flags);
		return ret;
	}
	return -ENOTTY;
}

static int g_mmap(struct file *file, struct vm_area_struct *vma)
{
	struct gfile *f = file->private_data;
	unsigned long len = vma->vm_end - vma->vm_start;

	if (!f->ring || vma->vm_pgoff || len > PAGE_ALIGN(f->ring->size) || !(vma->vm_flags & VM_SHARED))
		return -EINVAL;
	return remap_pfn_range(vma, vma->vm_start, page_to_pfn(f->ring->pages), len, vma->vm_page_prot);
}

static __poll_t g_poll(struct file *file, poll_table *wait)
{
	struct gfile *f = file->private_data;

	poll_wait(file, &g_wq, wait);
	return atomic_long_read(&g_count) != READ_ONCE(f->seen) || READ_ONCE(f->poked) ? EPOLLIN | EPOLLRDNORM : 0;
}

static ssize_t g_read(struct file *file, char __user *buf, size_t len, loff_t *ppos)
{
	struct gfile *f = file->private_data;
	u64 n;
	long v;

	if (len < sizeof(n))
		return -EINVAL;
	for (;;) {
		v = atomic_long_read(&g_count);
		if (v != f->seen || f->poked)
			break;
		if (file->f_flags & O_NONBLOCK)
			return -EAGAIN;
		if (wait_event_interruptible(g_wq, atomic_long_read(&g_count) != f->seen || READ_ONCE(f->poked)))
			return -ERESTARTSYS;
	}
	n = v - f->seen + f->poked;
	f->seen = v;
	WRITE_ONCE(f->poked, false);
	return copy_to_user(buf, &n, sizeof(n)) ? -EFAULT : sizeof(n);
}

static ssize_t g_write(struct file *file, const char __user *buf, size_t len, loff_t *ppos)
{
	struct gfile *f = file->private_data;

	if (len != sizeof(u64))
		return -EINVAL;
	WRITE_ONCE(f->poked, true);
	wake_up_interruptible_all(&g_wq);
	return len;
}

static const struct file_operations g_fops = {
	.owner = THIS_MODULE,
	.open = g_open,
	.release = g_release,
	.unlocked_ioctl = g_ioctl,
	.mmap = g_mmap,
	.poll = g_poll,
	.read = g_read,
	.write = g_write,
};

static struct miscdevice g_dev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "beringia-gpu9-guest",
	.fops = &g_fops,
	.mode = 0600,
};

static int __init g_init(void)
{
	int err = bh_event_init(&test_inst);

	if (err)
		return err;
	err = bh_gpu_init(&test_inst);
	if (err) {
		bh_event_free(&test_inst);
		return err;
	}
	bh_device_events_attach(&test_inst, &g_events, &g_pending, 1, 0);
	err = misc_register(&g_dev);
	if (err) {
		bh_gpu_exit(&test_inst);
		bh_gpu_free(&test_inst);
		bh_event_free(&test_inst);
		return err;
	}
	pr_info("beringia9: /dev/beringia-gpu9 and its guest stand-in /dev/beringia-gpu9-guest\n");
	return 0;
}

static void __exit g_exit(void)
{
	struct gring *r, *n;

	misc_deregister(&g_dev);        /* no file of it is open: they hold the module */
	bh_gpu_reset(&test_inst);
	list_for_each_entry_safe(r, n, &g_rings, link) {
		cancel_delayed_work_sync(&r->free_work);
		g_free(r);
	}
	bh_gpu_exit(&test_inst);
	bh_gpu_free(&test_inst);
	bh_event_free(&test_inst);
}

module_init(g_init);
module_exit(g_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("Beringia: native/linux/host/gpu.c with a stand-in for the guest's end (tests/gpu)");
