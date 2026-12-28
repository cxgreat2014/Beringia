// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia/<N>/gpu: per-instance remote Metal device rings for beringia-gpud (ADR 0008, ADR 0019).
 * Sysfs stats: /sys/class/beringia/beringia<N>-gpu/stats.
 */
#include <linux/build_bug.h>
#include <linux/eventfd.h>
#include <linux/fs.h>
#include <linux/mm.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/poll.h>
#include <linux/sched.h>
#include <linux/slab.h>
#include <linux/spinlock.h>
#include <linux/uaccess.h>
#include <linux/wait.h>
#include <linux/workqueue.h>
#include <beringia/abi.h>
#include <beringia/gpu_dev.h>
#include "internal.h"

#ifndef BH_GPU_NAME
#define BH_GPU_NAME "beringia-gpu"
#endif

enum { R_FREE, R_OPEN, R_CLOSING, R_REVOKED, R_DEAD };
#define RECORDS 256

struct bh_gpu;

struct gpu_ring {
	struct bh_gpu *gpu;
	unsigned int id;
	int state;
	u64 pa;
	unsigned int size;
	unsigned int flags;
	struct beringia_gpu_ring_hdr *hdr;
	u32 *done;
	unsigned long generation;
	bool live;
	bool confirmed;
	bool kick_queued;
	struct eventfd_ctx *efd;
	struct delayed_work finish;
};

struct bh_gpu {
	struct bh_instance *inst;
	spinlock_t lock;
	struct mutex map_lock;
	wait_queue_head_t wq;
	struct gpu_ring rings[BERINGIA_GPU_MAX_RINGS];
	struct beringia_gpu_rec queue[RECORDS];
	unsigned int q_head, q_tail;
	struct file *daemon;
	struct address_space *daemon_mapping;
	unsigned long generation;
	unsigned long forced;
	unsigned long kicks, rung;
	bool published;
	bool destroyed;		/* set under map_lock on reset/exit so guest_fault cannot touch freed RAM */
	struct bh_dev dev;
};

static_assert(PAGE_SIZE == 4096, "the ring header page is 4096 (ring.h BGR_HDR_PAGE)");

static bool put_record(struct bh_gpu *g, unsigned int type, unsigned int id, unsigned int size, unsigned int flags)
{
	if (g->q_tail - g->q_head >= RECORDS)
		return false;
	g->queue[g->q_tail++ % RECORDS] = (struct beringia_gpu_rec){ type, id, size, flags };
	wake_up_interruptible(&g->wq);
	return true;
}

static void set_state(struct gpu_ring *r, unsigned int state)
{
	smp_store_release(&r->hdr->state, state);
}

static void gpu_done(struct gpu_ring *r)
{
	if (r->done)
		smp_store_release(r->done, BERINGIA_GPU_CLOSED);
	r->done = NULL;
}

static u64 data_size(unsigned int ring_size)
{
	u64 d = ring_size > PAGE_SIZE ? (ring_size - PAGE_SIZE) / 2 : 0;

	if (d < (64 << 10) || d > (4 << 20) || !is_power_of_2(d) || PAGE_SIZE + 2 * d != ring_size)
		return 0;
	return d;
}

long bh_gpu_open(struct bh_instance *inst, bh_u64 ring_pa, unsigned int ring_size, unsigned int flags,
		 bh_u64 state_pa, unsigned int *id)
{
	struct bh_gpu *g = inst ? inst->gpu : NULL;
	struct beringia_gpu_ring_hdr *hdr;
	u32 *done = NULL;
	unsigned long irq;
	unsigned int i;
	u64 d = data_size(ring_size);

	if (!g)
		return -ENODEV;
	if ((flags & ~(BERINGIA_GPU_OPEN_DISPLAY | BERINGIA_GPU_OPEN_CAPTURE | BERINGIA_GPU_OPEN_VDEC)) ||
	    !d || !PAGE_ALIGNED(ring_pa))
		return -EINVAL;
	hdr = bh_phys(inst, ring_pa, ring_size);
	if (!hdr)
		return -EFAULT;
	if (state_pa) {
		if (!IS_ALIGNED(state_pa, 8) || (state_pa < ring_pa + ring_size && ring_pa < state_pa + sizeof(u32)))
			return -EINVAL;
		done = bh_phys(inst, state_pa, sizeof(u32));
		if (!done)
			return -EFAULT;
	}
	if (READ_ONCE(hdr->magic) != BERINGIA_GPU_RING_MAGIC || READ_ONCE(hdr->version) != BERINGIA_GPU_RING_VERSION ||
	    READ_ONCE(hdr->data_size) != d || READ_ONCE(hdr->state) != BERINGIA_GPU_OPEN_STATE)
		return -EINVAL;
	spin_lock_irqsave(&g->lock, irq);
	if (!g->daemon || g->destroyed) {
		spin_unlock_irqrestore(&g->lock, irq);
		return -ENODEV;
	}
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		struct gpu_ring *r = &g->rings[i];

		if (r->state != R_FREE && r->state != R_REVOKED && r->pa < ring_pa + ring_size && ring_pa < r->pa + r->size) {
			spin_unlock_irqrestore(&g->lock, irq);
			return -EBUSY;
		}
	}
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS && g->rings[i].state != R_FREE; i++)
		;
	if (i == BERINGIA_GPU_MAX_RINGS) {
		spin_unlock_irqrestore(&g->lock, irq);
		return -ENOSPC;
	}
	if (!put_record(g, BERINGIA_GPU_REC_OPEN, i, ring_size, flags)) {
		spin_unlock_irqrestore(&g->lock, irq);
		return -ENOSPC;
	}
	g->rings[i].state = R_OPEN;
	g->rings[i].pa = ring_pa;
	g->rings[i].size = ring_size;
	g->rings[i].flags = flags;
	g->rings[i].hdr = hdr;
	g->rings[i].done = done;
	g->rings[i].generation = ++g->generation;
	g->rings[i].live = true;
	g->rings[i].confirmed = false;
	g->rings[i].kick_queued = false;
	spin_unlock_irqrestore(&g->lock, irq);
	*id = i;
	return 0;
}
BH_EXPORT_SYMBOL(bh_gpu_open);

long bh_gpu_kick(struct bh_instance *inst, unsigned int id)
{
	struct bh_gpu *g = inst ? inst->gpu : NULL;
	struct gpu_ring *r;
	unsigned long irq;
	long ret = 0;

	if (!g)
		return -ENODEV;
	if (id >= BERINGIA_GPU_MAX_RINGS)
		return -EINVAL;
	r = &g->rings[id];
	spin_lock_irqsave(&g->lock, irq);
	g->kicks++;
	if (r->state != R_OPEN)
		ret = r->state == R_FREE ? -EINVAL : -ENODEV;
	else if (r->efd)
		eventfd_signal(r->efd);
	else if (!r->kick_queued) {
		r->kick_queued = true;
		put_record(g, BERINGIA_GPU_REC_KICK, id, 0, 0);
	}
	spin_unlock_irqrestore(&g->lock, irq);
	return ret;
}
BH_EXPORT_SYMBOL(bh_gpu_kick);

long bh_gpu_close(struct bh_instance *inst, unsigned int id)
{
	struct bh_gpu *g = inst ? inst->gpu : NULL;
	struct gpu_ring *r;
	unsigned long irq;
	long ret = 0;

	if (!g)
		return -ENODEV;
	if (id >= BERINGIA_GPU_MAX_RINGS)
		return -EINVAL;
	r = &g->rings[id];
	spin_lock_irqsave(&g->lock, irq);
	switch (r->state) {
	case R_FREE:
		ret = -EINVAL;
		break;
	case R_OPEN:
		r->state = R_CLOSING;
		set_state(r, BERINGIA_GPU_CLOSING);
		put_record(g, BERINGIA_GPU_REC_CLOSE, id, 0, 0);
		mod_delayed_work(system_wq, &r->finish, HZ);
		break;
	case R_DEAD:
		set_state(r, BERINGIA_GPU_CLOSED);
		gpu_done(r);
		r->state = R_FREE;
		break;
	default:
		break;
	}
	spin_unlock_irqrestore(&g->lock, irq);
	return ret;
}
BH_EXPORT_SYMBOL(bh_gpu_close);

static void gpu_finish(struct work_struct *w)
{
	struct gpu_ring *r = container_of(to_delayed_work(w), struct gpu_ring, finish);
	struct bh_gpu *g = r->gpu;
	unsigned int id = r->id;
	struct address_space *mapping;
	struct eventfd_ctx *efd = NULL;
	unsigned long irq;

	mutex_lock(&g->map_lock);
	spin_lock_irqsave(&g->lock, irq);
	if (r->state != R_CLOSING) {
		spin_unlock_irqrestore(&g->lock, irq);
		mutex_unlock(&g->map_lock);
		return;
	}
	r->live = false;
	mapping = g->daemon_mapping;
	spin_unlock_irqrestore(&g->lock, irq);
	if (mapping)
		unmap_mapping_range(mapping, (loff_t)id * BERINGIA_GPU_RING_STRIDE, BERINGIA_GPU_RING_STRIDE, 1);
	spin_lock_irqsave(&g->lock, irq);
	set_state(r, BERINGIA_GPU_CLOSED);
	gpu_done(r);
	if (!r->confirmed) {
		g->forced++;
		bh_logf(g->inst, "gpu: ring %u revoked after 1 s without the daemon's confirmation", id);
	}
	r->state = r->confirmed ? R_FREE : R_REVOKED;
	efd = r->efd;
	r->efd = NULL;
	spin_unlock_irqrestore(&g->lock, irq);
	mutex_unlock(&g->map_lock);
	if (efd)
		eventfd_ctx_put(efd);
	bh_device_event(g->inst, 0);
}

/* ---- daemon file ---- */

static int gpu_open(struct inode *inode, struct file *file)
{
	struct bh_instance *inst = bh_dev_open_inst(inode, file);
	struct bh_gpu *g;
	unsigned long irq;
	int err = 0;

	if (!inst || !inst->gpu) {
		bh_inst_put(inst);
		return -ENODEV;
	}
	g = inst->gpu;
	spin_lock_irqsave(&g->lock, irq);
	if (g->daemon) {
		err = -EBUSY;
	} else if (g->destroyed) {
		err = -ENODEV;
	} else {
		g->daemon = file;
		g->daemon_mapping = file->f_mapping;
		g->q_head = g->q_tail = 0;
	}
	spin_unlock_irqrestore(&g->lock, irq);
	if (err) {
		bh_inst_put(inst);
		return err;
	}
	file->private_data = g;
	return nonseekable_open(inode, file);
}

static int gpu_release(struct inode *inode, struct file *file)
{
	struct bh_gpu *g = file->private_data;
	struct eventfd_ctx *efd[BERINGIA_GPU_MAX_RINGS] = { NULL };
	unsigned long irq;
	unsigned int i, dead = 0;

	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		cancel_delayed_work_sync(&g->rings[i].finish);
	mutex_lock(&g->map_lock);
	spin_lock_irqsave(&g->lock, irq);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		struct gpu_ring *r = &g->rings[i];

		r->live = false;
		efd[i] = r->efd;
		r->efd = NULL;
		switch (r->state) {
		case R_OPEN:
			if (!g->destroyed)
				set_state(r, BERINGIA_GPU_DEAD);
			r->state = R_DEAD;
			dead++;
			break;
		case R_CLOSING:
			if (!g->destroyed) {
				set_state(r, BERINGIA_GPU_CLOSED);
				gpu_done(r);
			}
			fallthrough;
		case R_REVOKED:
			r->state = R_FREE;
			dead++;
			break;
		}
	}
	g->daemon = NULL;
	g->daemon_mapping = NULL;
	g->q_head = g->q_tail = 0;
	spin_unlock_irqrestore(&g->lock, irq);
	mutex_unlock(&g->map_lock);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		if (efd[i])
			eventfd_ctx_put(efd[i]);
	if (dead && !READ_ONCE(g->destroyed)) {
		bh_logf(g->inst, "gpu: the daemon closed the device; %u rings dead or closed", dead);
		bh_device_event(g->inst, 0);
	}
	bh_inst_put(g->inst);
	return 0;
}

static ssize_t gpu_read(struct file *file, char __user *buf, size_t len, loff_t *ppos)
{
	struct bh_gpu *g = file->private_data;
	struct beringia_gpu_rec recs[16];
	unsigned long irq;
	unsigned int n = 0, max = min_t(size_t, len / sizeof(recs[0]), ARRAY_SIZE(recs));

	if (!max)
		return -EINVAL;
	for (;;) {
		bool gone;

		spin_lock_irqsave(&g->lock, irq);
		while (n < max && g->q_head != g->q_tail) {
			recs[n] = g->queue[g->q_head++ % RECORDS];
			if (recs[n].type == BERINGIA_GPU_REC_KICK)
				g->rings[recs[n].id].kick_queued = false;
			n++;
		}
		gone = g->destroyed;
		spin_unlock_irqrestore(&g->lock, irq);
		if (n)
			break;
		if (gone)
			return 0;
		if (file->f_flags & O_NONBLOCK)
			return -EAGAIN;
		if (wait_event_interruptible(g->wq, READ_ONCE(g->q_head) != READ_ONCE(g->q_tail) ||
						    READ_ONCE(g->destroyed)))
			return -ERESTARTSYS;
	}
	if (copy_to_user(buf, recs, n * sizeof(recs[0])))
		return -EFAULT;
	return (ssize_t)(n * sizeof(recs[0]));
}

static __poll_t gpu_poll(struct file *file, poll_table *wait)
{
	struct bh_gpu *g = file->private_data;
	__poll_t mask = 0;

	poll_wait(file, &g->wq, wait);
	if (READ_ONCE(g->q_head) != READ_ONCE(g->q_tail))
		mask |= EPOLLIN | EPOLLRDNORM;
	if (READ_ONCE(g->destroyed))
		mask |= EPOLLHUP | EPOLLIN | EPOLLRDNORM;
	return mask;
}

#define GPU_GUEST_BASE  BERINGIA_GPU_GUEST_MAP_BASE
#define GPU_GUEST_MAX   (64ULL << 20)

static vm_fault_t gpu_guest_fault(struct vm_fault *vmf)
{
	struct bh_gpu *g = vmf->vma->vm_file->private_data;
	u64 list_pa = ((u64)vmf->vma->vm_pgoff << PAGE_SHIFT) - GPU_GUEST_BASE;
	u64 in = vmf->address - vmf->vma->vm_start;
	vm_fault_t ret = VM_FAULT_SIGBUS;
	u64 *ent, pa;

	mutex_lock(&g->map_lock);
	if (!g->destroyed) {
		ent = bh_phys(g->inst, list_pa + (in >> PAGE_SHIFT) * sizeof(u64), sizeof(u64));
		if (ent) {
			pa = READ_ONCE(*ent);
			if (pa && !(pa & ~PAGE_MASK) && bh_phys(g->inst, pa, PAGE_SIZE))
				ret = vmf_insert_pfn(vmf->vma, vmf->address, pa >> PAGE_SHIFT);
		}
	}
	mutex_unlock(&g->map_lock);
	return ret;
}

static const struct vm_operations_struct gpu_guest_vm_ops = {
	.fault = gpu_guest_fault,
};

static vm_fault_t gpu_fault(struct vm_fault *vmf)
{
	struct vm_area_struct *vma = vmf->vma;
	struct bh_gpu *g = vma->vm_file->private_data;
	u64 pos = (u64)vmf->pgoff << PAGE_SHIFT;
	unsigned int id = pos / BERINGIA_GPU_RING_STRIDE;
	u64 in = pos - (u64)id * BERINGIA_GPU_RING_STRIDE;
	vm_fault_t ret = VM_FAULT_SIGBUS;
	unsigned long irq, pfn = 0;

	if (id >= BERINGIA_GPU_MAX_RINGS || (vma->vm_pgoff << PAGE_SHIFT) / BERINGIA_GPU_RING_STRIDE != id)
		return ret;
	mutex_lock(&g->map_lock);
	spin_lock_irqsave(&g->lock, irq);
	if (!g->destroyed && g->rings[id].live && (unsigned long)vma->vm_private_data == g->rings[id].generation &&
	    in < g->rings[id].size)
		pfn = (g->rings[id].pa + in) >> PAGE_SHIFT;
	spin_unlock_irqrestore(&g->lock, irq);
	if (pfn)
		ret = vmf_insert_pfn(vma, vmf->address, pfn);
	mutex_unlock(&g->map_lock);
	return ret;
}

static const struct vm_operations_struct gpu_vm_ops = {
	.fault = gpu_fault,
};

static int gpu_mmap(struct file *file, struct vm_area_struct *vma)
{
	struct bh_gpu *g = file->private_data;
	u64 off = (u64)vma->vm_pgoff << PAGE_SHIFT, len = vma->vm_end - vma->vm_start;
	unsigned int id = off / BERINGIA_GPU_RING_STRIDE;
	unsigned long irq;
	int err = 0;

	if (!(vma->vm_flags & VM_SHARED))
		return -EINVAL;
	if (off >= GPU_GUEST_BASE) {
		u64 list_pa = off - GPU_GUEST_BASE;

		mutex_lock(&g->map_lock);
		if (g->destroyed)
			err = -ENODEV;
		else if (!len || len > GPU_GUEST_MAX || (len & ~PAGE_MASK) ||
			 !bh_phys(g->inst, list_pa, (len >> PAGE_SHIFT) * sizeof(u64)))
			err = -EINVAL;
		mutex_unlock(&g->map_lock);
		if (err)
			return err;
		vm_flags_set(vma, VM_PFNMAP | VM_IO | VM_DONTEXPAND | VM_DONTDUMP);
		vma->vm_ops = &gpu_guest_vm_ops;
		return 0;
	}
	if (off % BERINGIA_GPU_RING_STRIDE || id >= BERINGIA_GPU_MAX_RINGS)
		return -EINVAL;
	spin_lock_irqsave(&g->lock, irq);
	if (g->destroyed || !g->rings[id].live || g->rings[id].state != R_OPEN)
		err = -ENODEV;
	else if (len > PAGE_ALIGN(g->rings[id].size))
		err = -EINVAL;
	else
		vma->vm_private_data = (void *)g->rings[id].generation;
	spin_unlock_irqrestore(&g->lock, irq);
	if (err)
		return err;
	vm_flags_set(vma, VM_PFNMAP | VM_IO | VM_DONTEXPAND | VM_DONTDUMP);
	vma->vm_ops = &gpu_vm_ops;
	return 0;
}

static long gpu_ioctl(struct file *file, unsigned int cmd, unsigned long arg)
{
	struct bh_gpu *g = file->private_data;
	struct beringia_gpu_eventfd e;
	struct eventfd_ctx *efd = NULL, *old = NULL;
	struct gpu_ring *r;
	unsigned long irq;
	long ret = 0;

	switch (cmd) {
	case BERINGIA_GPU_IOC_KICK:
		if (arg >= BERINGIA_GPU_MAX_RINGS)
			return -EINVAL;
		spin_lock_irqsave(&g->lock, irq);
		if (g->destroyed || (g->rings[arg].state != R_OPEN && g->rings[arg].state != R_CLOSING))
			ret = -ENODEV;
		else
			g->rung++;
		spin_unlock_irqrestore(&g->lock, irq);
		if (!ret)
			bh_device_event(g->inst, 0);
		return ret;
	case BERINGIA_GPU_IOC_CLOSED:
		if (arg >= BERINGIA_GPU_MAX_RINGS)
			return -EINVAL;
		r = &g->rings[arg];
		spin_lock_irqsave(&g->lock, irq);
		if (r->state == R_CLOSING) {
			r->confirmed = true;
			mod_delayed_work(system_wq, &r->finish, 0);
		} else if (r->state == R_REVOKED) {
			r->state = R_FREE;
		} else {
			ret = -EINVAL;
		}
		spin_unlock_irqrestore(&g->lock, irq);
		if (!ret)
			flush_delayed_work(&r->finish);
		return ret;
	case BERINGIA_GPU_IOC_EVENTFD:
		if (copy_from_user(&e, (void __user *)arg, sizeof(e)))
			return -EFAULT;
		if (e.id >= BERINGIA_GPU_MAX_RINGS)
			return -EINVAL;
		if (e.fd >= 0) {
			efd = eventfd_ctx_fdget(e.fd);
			if (IS_ERR(efd))
				return PTR_ERR(efd);
		}
		r = &g->rings[e.id];
		spin_lock_irqsave(&g->lock, irq);
		if (g->destroyed || r->state != R_OPEN) {
			ret = -ENODEV;
			old = efd;
		} else {
			old = r->efd;
			r->efd = efd;
		}
		spin_unlock_irqrestore(&g->lock, irq);
		if (old)
			eventfd_ctx_put(old);
		return ret;
	}
	return -ENOTTY;
}

static const struct file_operations gpu_fops = {
	.owner = THIS_MODULE,
	.open = gpu_open,
	.release = gpu_release,
	.read = gpu_read,
	.poll = gpu_poll,
	.mmap = gpu_mmap,
	.unlocked_ioctl = gpu_ioctl,
};

static ssize_t stats_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct bh_instance *inst = bh_dev_sysfs_inst(dev);
	struct bh_gpu *g = inst ? inst->gpu : NULL;
	unsigned long irq;
	unsigned int i, open = 0, other = 0;
	unsigned long raised, dropped;
	bool has_daemon;

	if (!g)
		return -ENODEV;
	spin_lock_irqsave(&g->lock, irq);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		if (g->rings[i].state == R_OPEN)
			open++;
		else if (g->rings[i].state != R_FREE)
			other++;
	}
	has_daemon = g->daemon != NULL;
	spin_unlock_irqrestore(&g->lock, irq);
	bh_device_event_counts(inst, &raised, &dropped);
	return sysfs_emit(buf, "daemon %d open %u closing-or-dead %u events %lu dropped %lu forced %lu kicks %lu rung %lu\n",
			  has_daemon, open, other, raised, dropped, READ_ONCE(g->forced),
			  READ_ONCE(g->kicks), READ_ONCE(g->rung));
}
static DEVICE_ATTR_RO(stats);

static struct attribute *gpu_attrs[] = {
	&dev_attr_stats.attr,
	NULL,
};
ATTRIBUTE_GROUPS(gpu);

int bh_gpu_init(struct bh_instance *inst)
{
	struct bh_gpu *g;
	int i, err;

	if (!inst)
		return -EINVAL;
	g = kzalloc(sizeof(*g), GFP_KERNEL);
	if (!g)
		return -ENOMEM;
	g->inst = inst;
	spin_lock_init(&g->lock);
	mutex_init(&g->map_lock);
	init_waitqueue_head(&g->wq);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		g->rings[i].gpu = g;
		g->rings[i].id = (unsigned int)i;
		INIT_DELAYED_WORK(&g->rings[i].finish, gpu_finish);
	}
	inst->gpu = g;
	err = bh_dev_register(inst, &g->dev, BH_DEV_GPU, &gpu_fops, gpu_groups, BH_GPU_NAME, 0600);
	if (err) {
		inst->gpu = NULL;
		kfree(g);
		return err;
	}
	WRITE_ONCE(g->published, true);
	return 0;
}

static void gpu_revoke_all(struct bh_gpu *g, bool mark_destroyed)
{
	struct eventfd_ctx *efd[BERINGIA_GPU_MAX_RINGS] = { NULL };
	struct address_space *mapping;
	unsigned long irq;
	unsigned int i;

	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		cancel_delayed_work_sync(&g->rings[i].finish);
	mutex_lock(&g->map_lock);
	spin_lock_irqsave(&g->lock, irq);
	if (mark_destroyed)
		WRITE_ONCE(g->destroyed, true);
	mapping = g->daemon_mapping;
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		struct gpu_ring *r = &g->rings[i];

		if (r->state == R_OPEN)
			put_record(g, BERINGIA_GPU_REC_CLOSE, i, 0, 0);
		if (r->state == R_OPEN || r->state == R_CLOSING)
			r->state = g->daemon ? R_REVOKED : R_FREE;
		else if (r->state == R_DEAD)
			r->state = R_FREE;
		r->live = false;
		efd[i] = r->efd;
		r->efd = NULL;
	}
	spin_unlock_irqrestore(&g->lock, irq);
	if (mapping)
		unmap_mapping_range(mapping, 0, 0, 1);
	spin_lock_irqsave(&g->lock, irq);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		gpu_done(&g->rings[i]);
	spin_unlock_irqrestore(&g->lock, irq);
	mutex_unlock(&g->map_lock);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		if (efd[i])
			eventfd_ctx_put(efd[i]);
	wake_up_interruptible(&g->wq);
	bh_device_events_detach(g->inst);
}

void bh_gpu_reset(struct bh_instance *inst)
{
	struct bh_gpu *g = inst ? inst->gpu : NULL;

	if (!g)
		return;
	gpu_revoke_all(g, false);
}
BH_EXPORT_SYMBOL(bh_gpu_reset);

void bh_gpu_exit(struct bh_instance *inst)
{
	struct bh_gpu *g = inst ? inst->gpu : NULL;

	if (!g || !g->published)
		return;
	gpu_revoke_all(g, true);
	WRITE_ONCE(g->published, false);
	bh_dev_unregister(&g->dev);
}

void bh_gpu_free(struct bh_instance *inst)
{
	struct bh_gpu *g = inst ? inst->gpu : NULL;

	if (!g)
		return;
	kfree(g);
	inst->gpu = NULL;
}
