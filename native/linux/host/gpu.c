// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia-gpu: the rings of the hosted kernel's remote Metal devices (ADR 0008, stage 1), for beringia-gpud
 * (crates/gpud), and the host's half of the guest's calls BERINGIA_CALL_GPU_OPEN, _KICK and _CLOSE (bh_gpu_*, from the
 * loader). The user-space interface is native/include/beringia/gpu_dev.h; the ring itself is native/include/beringia/abi.h's.
 * The device events it raises (bit 0) are native/linux/host/event.c's.
 *
 * Each instance's host module has its own copy (docs/adr/0009-two-instances.md): /dev/beringia-gpu for instance 0,
 * /dev/beringia-gpuN for instance N, the exports renamed bhN_... by host.h.
 *
 * A ring's life, by its state here:
 *   FREE -> OPEN       bh_gpu_open: the guest's ring, checked (page aligned, inside one range of the foreign kernel's
 *                      RAM, T1's sizes, its header), only while a daemon has the device open; an OPEN record.
 *   OPEN -> CLOSING    bh_gpu_close: the header says CLOSING, a CLOSE record goes to the daemon, and the ring is
 *                      revoked when the daemon confirms (BERINGIA_GPU_IOC_CLOSED) or after 1 s, whichever is first.
 *   CLOSING -> FREE    revoked and confirmed: the daemon's mappings are gone, the header and the guest's state word
 *                      say CLOSED, the guest is rung (it frees the pages once its state word says CLOSED).
 *   CLOSING -> REVOKED revoked after 1 s without the confirmation: CLOSED for the guest, but the id stays taken until
 *                      the daemon confirms or exits, so that its late confirmation cannot close a new ring.
 *   OPEN -> DEAD       the daemon's file was released: the header says DEAD, the guest is rung; its close frees it.
 * The guest's process maps the ring, header included, so the header's state is only information. The guest frees the
 * pages on the state word it named in its open request (struct beringia_gpu_open's state_pa), in its kernel-only
 * memory: gpu_done stores CLOSED there, once, only when no mapping of the daemon's can reach the pages any more.
 * Host calls run with interrupts off and must not sleep or wait for user space: they only change the state, queue a
 * record, signal an eventfd, and queue work. Revoking a mapping (unmap_mapping_range) sleeps, so it runs as a work
 * item, under gpu_map_lock, which the fault handler holds across filling a page: a page is never put into a mapping
 * after its ring was revoked. Everything else is under gpu_lock, a spinlock taken with interrupts off.
 */
#include <linux/build_bug.h>
#include <linux/eventfd.h>
#include <linux/fs.h>
#include <linux/miscdevice.h>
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
#include <beringia/abi.h>       /* the ring's header (native/include: native/linux/host/Kbuild needs -I$(src)/../../include) */
#include <beringia/gpu_dev.h>
#include "internal.h"

/* ---- rings ---- */

enum { R_FREE, R_OPEN, R_CLOSING, R_REVOKED, R_DEAD };
#define RECORDS     256     /* at most an OPEN, a CLOSE and a KICK per ring are ever queued */

struct gpu_ring {
	int state;
	u64 pa;
	unsigned int size;
	unsigned int flags;                     /* struct beringia_gpu_open's flags, as opened */
	struct beringia_gpu_ring_hdr *hdr;      /* the host's view of the ring's header */
	u32 *done;                              /* the guest's state word (struct beringia_gpu_open's state_pa), or NULL */
	unsigned long generation;               /* a mapping belongs to one registration */
	bool live;                              /* the daemon may map it (cleared under gpu_map_lock, then revoked) */
	bool confirmed;                         /* the daemon confirmed the close */
	bool kick_queued;                       /* a KICK record waits */
	struct eventfd_ctx *efd;
	struct delayed_work finish;
};

static DEFINE_SPINLOCK(gpu_lock);
static DEFINE_MUTEX(gpu_map_lock);
static DECLARE_WAIT_QUEUE_HEAD(gpu_wq);
static struct gpu_ring rings[BERINGIA_GPU_MAX_RINGS];
static struct beringia_gpu_rec queue[RECORDS];
static unsigned int q_head, q_tail;
static struct file *daemon;                     /* the one open file */
static struct address_space *daemon_mapping;
static unsigned long generation;
static unsigned long forced;                    /* rings revoked after 1 s without the daemon's confirmation */
static unsigned long kicks, rung;               /* doorbells: the guest's (BERINGIA_CALL_GPU_KICK), the daemon's */
static bool published;

/* false when the queue is full: the caller decides, because an OPEN has no second chance and a KICK has one */
static bool put_record(unsigned int type, unsigned int id, unsigned int size, unsigned int flags)   /* with gpu_lock */
{
	if (q_tail - q_head >= RECORDS)
		return false;
	queue[q_tail++ % RECORDS] = (struct beringia_gpu_rec){ type, id, size, flags };
	wake_up_interruptible(&gpu_wq);
	return true;
}

static void set_state(struct gpu_ring *r, unsigned int state)        /* the header's, for the guest */
{
	smp_store_release(&r->hdr->state, state);
}

/* With gpu_lock, once nothing of the daemon's can reach the ring's pages: the guest may have them back */
static void gpu_done(struct gpu_ring *r)
{
	if (r->done)
		smp_store_release(r->done, BERINGIA_GPU_CLOSED);
	r->done = NULL;
}

/* The ring's header page is 4096 in the ABI (ring.h BGR_HDR_PAGE; abi.h's "The ring's first page"). PAGE_SIZE is
 * 4096 on the only target (x86_64 Linux), and this makes a different one a build error rather than a ring the guest
 * and the host size differently. */
static_assert(PAGE_SIZE == 4096, "the ring header page is 4096 (ring.h BGR_HDR_PAGE)");

/* T1's sizes: 4096 + 2 * data_size, data_size a power of two from 64 KiB to 4 MiB (ring.h BGR_DATA_MIN/_MAX) */
static u64 data_size(unsigned int ring_size)
{
	u64 d = ring_size > PAGE_SIZE ? (ring_size - PAGE_SIZE) / 2 : 0;

	if (d < (64 << 10) || d > (4 << 20) || !is_power_of_2(d) || PAGE_SIZE + 2 * d != ring_size)
		return 0;
	return d;
}

long bh_gpu_open(bh_u64 ring_pa, unsigned int ring_size, unsigned int flags, bh_u64 state_pa, unsigned int *id)
{
	struct beringia_gpu_ring_hdr *hdr;
	u32 *done = NULL;
	unsigned long irq;
	unsigned int i;
	u64 d = data_size(ring_size);

	/* abi.h is the contract: only BERINGIA_GPU_OPEN_DISPLAY and _CAPTURE are known, and a host that does not know a
	 * flag answers -EINVAL (abi.h:221-224). The flag is passed to the daemon in the OPEN record's flags field. */
	if ((flags & ~(BERINGIA_GPU_OPEN_DISPLAY | BERINGIA_GPU_OPEN_CAPTURE)) || !d || !PAGE_ALIGNED(ring_pa))
		return -EINVAL;
	hdr = bh_phys(ring_pa, ring_size);      /* contiguous, inside one range of the foreign kernel's RAM */
	if (!hdr)
		return -EFAULT;
	/* the guest's state word: in its RAM too, and not in the ring, which its process can write */
	if (state_pa) {
		if (!IS_ALIGNED(state_pa, 8) || (state_pa < ring_pa + ring_size && ring_pa < state_pa + sizeof(u32)))
			return -EINVAL;
		done = bh_phys(state_pa, sizeof(u32));
		if (!done)
			return -EFAULT;
	}
	if (READ_ONCE(hdr->magic) != BERINGIA_GPU_RING_MAGIC || READ_ONCE(hdr->version) != BERINGIA_GPU_RING_VERSION ||
	    READ_ONCE(hdr->data_size) != d || READ_ONCE(hdr->state) != BERINGIA_GPU_OPEN_STATE)
		return -EINVAL;
	spin_lock_irqsave(&gpu_lock, irq);
	if (!daemon) {          /* a daemon serves only the devices opened after it started */
		spin_unlock_irqrestore(&gpu_lock, irq);
		return -ENODEV;
	}
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		struct gpu_ring *r = &rings[i];

		/* the same pages registered twice would be served twice (a revoked ring's pages are the guest's again) */
		if (r->state != R_FREE && r->state != R_REVOKED && r->pa < ring_pa + ring_size && ring_pa < r->pa + r->size) {
			spin_unlock_irqrestore(&gpu_lock, irq);
			return -EBUSY;
		}
	}
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS && rings[i].state != R_FREE; i++)
		;
	if (i == BERINGIA_GPU_MAX_RINGS) {
		spin_unlock_irqrestore(&gpu_lock, irq);
		return -ENOSPC;
	}
	/*
	 * The OPEN record before the slot is committed: a ring whose open the daemon is never told about would be mapped
	 * at the guest, never served and never closed, and the daemon would wait for the CLOSE of a ring it never saw.
	 * The record queue is the only announcement, so a full queue fails this open, while no ring is registered
	 * (docs/research/2026-12-04-single-daemon.md, section 2.2, the put_record row).
	 */
	if (!put_record(BERINGIA_GPU_REC_OPEN, i, ring_size, flags)) {
		spin_unlock_irqrestore(&gpu_lock, irq);
		return -ENOSPC;
	}
	rings[i].state = R_OPEN;
	rings[i].pa = ring_pa;
	rings[i].size = ring_size;
	rings[i].flags = flags;
	rings[i].hdr = hdr;
	rings[i].done = done;
	rings[i].generation = ++generation;
	rings[i].live = true;
	rings[i].confirmed = false;
	rings[i].kick_queued = false;
	spin_unlock_irqrestore(&gpu_lock, irq);
	*id = i;
	return 0;
}
EXPORT_SYMBOL(bh_gpu_open);

long bh_gpu_kick(unsigned int id)
{
	struct gpu_ring *r;
	unsigned long irq;
	long ret = 0;

	if (id >= BERINGIA_GPU_MAX_RINGS)
		return -EINVAL;
	r = &rings[id];
	spin_lock_irqsave(&gpu_lock, irq);
	kicks++;
	if (r->state != R_OPEN)
		ret = r->state == R_FREE ? -EINVAL : -ENODEV;
	else if (r->efd)
		eventfd_signal(r->efd);         /* wakes the serving process directly; safe with interrupts off */
	else if (!r->kick_queued) {
		/* a KICK lost to a full queue is only a lost doorbell: the guest's ring is polled and rung anyway */
		r->kick_queued = true;
		put_record(BERINGIA_GPU_REC_KICK, id, 0, 0);
	}
	spin_unlock_irqrestore(&gpu_lock, irq);
	return ret;
}
EXPORT_SYMBOL(bh_gpu_kick);

long bh_gpu_close(unsigned int id)
{
	struct gpu_ring *r;
	unsigned long irq;
	long ret = 0;

	if (id >= BERINGIA_GPU_MAX_RINGS)
		return -EINVAL;
	r = &rings[id];
	spin_lock_irqsave(&gpu_lock, irq);
	switch (r->state) {
	case R_FREE:
		ret = -EINVAL;
		break;
	case R_OPEN:
		r->state = R_CLOSING;
		set_state(r, BERINGIA_GPU_CLOSING);
		/* a CLOSE lost to a full queue is caught by gpu_finish(): the ring is revoked after 1 s regardless */
		put_record(BERINGIA_GPU_REC_CLOSE, id, 0, 0);
		mod_delayed_work(system_wq, &r->finish, HZ);    /* revoked by force after 1 s */
		break;
	case R_DEAD:            /* no daemon: nothing maps it */
		set_state(r, BERINGIA_GPU_CLOSED);
		gpu_done(r);
		r->state = R_FREE;
		break;
	default:                /* closing already */
		break;
	}
	spin_unlock_irqrestore(&gpu_lock, irq);
	return ret;
}
EXPORT_SYMBOL(bh_gpu_close);

/* Revoke a closing ring: take the daemon's mappings back, then the guest may have its pages (CLOSED). */
static void gpu_finish(struct work_struct *w)
{
	struct gpu_ring *r = container_of(to_delayed_work(w), struct gpu_ring, finish);
	unsigned int id = r - rings;
	struct address_space *mapping;
	struct eventfd_ctx *efd = NULL;
	unsigned long irq;

	mutex_lock(&gpu_map_lock);
	spin_lock_irqsave(&gpu_lock, irq);
	if (r->state != R_CLOSING) {
		spin_unlock_irqrestore(&gpu_lock, irq);
		mutex_unlock(&gpu_map_lock);
		return;
	}
	r->live = false;        /* no page goes into a mapping from now on (the fault handler holds gpu_map_lock) */
	mapping = daemon_mapping;
	spin_unlock_irqrestore(&gpu_lock, irq);
	if (mapping)
		unmap_mapping_range(mapping, (loff_t)id * BERINGIA_GPU_RING_STRIDE, BERINGIA_GPU_RING_STRIDE, 1);
	spin_lock_irqsave(&gpu_lock, irq);
	set_state(r, BERINGIA_GPU_CLOSED);
	gpu_done(r);            /* revoked: no mapping of the daemon's reaches the pages any more */
	if (!r->confirmed) {
		forced++;
		bh_logf("gpu: ring %u revoked after 1 s without the daemon's confirmation", id);
	}
	r->state = r->confirmed ? R_FREE : R_REVOKED;
	efd = r->efd;
	r->efd = NULL;
	spin_unlock_irqrestore(&gpu_lock, irq);
	mutex_unlock(&gpu_map_lock);
	if (efd)
		eventfd_ctx_put(efd);
	bh_device_event(0);     /* the kext looks at its rings and frees this one */
}

/* ---- the daemon's file ---- */

static int gpu_open(struct inode *inode, struct file *file)
{
	unsigned long irq;
	int err = 0;

	spin_lock_irqsave(&gpu_lock, irq);
	if (daemon) {
		err = -EBUSY;
	} else {
		daemon = file;
		daemon_mapping = file->f_mapping;
		q_head = q_tail = 0;
	}
	spin_unlock_irqrestore(&gpu_lock, irq);
	return err ? err : nonseekable_open(inode, file);
}

/* The daemon is gone (its last mapping too: each held the file): every ring it served is DEAD, closing ones are done. */
static int gpu_release(struct inode *inode, struct file *file)
{
	struct eventfd_ctx *efd[BERINGIA_GPU_MAX_RINGS] = { NULL };
	unsigned long irq;
	unsigned int i, dead = 0;

	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		cancel_delayed_work_sync(&rings[i].finish);
	mutex_lock(&gpu_map_lock);
	spin_lock_irqsave(&gpu_lock, irq);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		struct gpu_ring *r = &rings[i];

		r->live = false;
		efd[i] = r->efd;
		r->efd = NULL;
		switch (r->state) {
		case R_OPEN:
			set_state(r, BERINGIA_GPU_DEAD);
			r->state = R_DEAD;
			dead++;
			break;
		case R_CLOSING:         /* the daemon's mappings went with its file */
			set_state(r, BERINGIA_GPU_CLOSED);
			gpu_done(r);
			fallthrough;
		case R_REVOKED:
			r->state = R_FREE;
			dead++;
			break;
		}
	}
	daemon = NULL;
	daemon_mapping = NULL;
	q_head = q_tail = 0;
	spin_unlock_irqrestore(&gpu_lock, irq);
	mutex_unlock(&gpu_map_lock);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		if (efd[i])
			eventfd_ctx_put(efd[i]);
	if (dead) {
		bh_logf("gpu: the daemon closed the device; %u rings dead or closed", dead);
		bh_device_event(0);
	}
	return 0;
}

static ssize_t gpu_read(struct file *file, char __user *buf, size_t len, loff_t *ppos)
{
	struct beringia_gpu_rec recs[16];
	unsigned long irq;
	unsigned int n = 0, max = min_t(size_t, len / sizeof(recs[0]), ARRAY_SIZE(recs));

	if (!max)
		return -EINVAL;
	for (;;) {
		spin_lock_irqsave(&gpu_lock, irq);
		while (n < max && q_head != q_tail) {
			recs[n] = queue[q_head++ % RECORDS];
			if (recs[n].type == BERINGIA_GPU_REC_KICK)
				rings[recs[n].id].kick_queued = false;
			n++;
		}
		spin_unlock_irqrestore(&gpu_lock, irq);
		if (n)
			break;
		if (file->f_flags & O_NONBLOCK)
			return -EAGAIN;
		if (wait_event_interruptible(gpu_wq, READ_ONCE(q_head) != READ_ONCE(q_tail)))
			return -ERESTARTSYS;
	}
	if (copy_to_user(buf, recs, n * sizeof(recs[0])))
		return -EFAULT;
	return n * sizeof(recs[0]);
}

static __poll_t gpu_poll(struct file *file, poll_table *wait)
{
	poll_wait(file, &gpu_wq, wait);
	return READ_ONCE(q_head) != READ_ONCE(q_tail) ? EPOLLIN | EPOLLRDNORM : 0;
}

/*
 * The display ring's PRESENT names the scanout IOSurface's physical page list (struct bgr_display_present.pagelist_pa):
 * IOSurface memory is UPL-backed and its first contiguous run is one 4 KiB page (probed 2026-12-04), so a list, not
 * one PA. The list is a physically contiguous, wired u64 array in the foreign kernel's RAM; the daemon maps the frame
 * through it here, instead of the daemon's serving process reading the same texture back a second time (ADR 0008
 * stage 3, single-readback cut). The offset namespace starts at GPU_GUEST_BASE (1 TiB): ring mappings are id * stride
 * at the bottom, so the two cannot collide, and a guest PA plus the base stays far inside off_t. bh_phys() validates
 * every page and the list itself; the guest kernel is trusted with what it names (it already names the rings' pages).
 */
#define GPU_GUEST_BASE	BERINGIA_GPU_GUEST_MAP_BASE
#define GPU_GUEST_MAX	(64ULL << 20)

static vm_fault_t gpu_guest_fault(struct vm_fault *vmf)
{
	u64 list_pa = ((u64)vmf->vma->vm_pgoff << PAGE_SHIFT) - GPU_GUEST_BASE;
	u64 in = vmf->address - vmf->vma->vm_start;
	u64 *ent = bh_phys(list_pa + (in >> PAGE_SHIFT) * sizeof(u64), sizeof(u64));
	u64 pa;

	if (!ent)
		return VM_FAULT_SIGBUS;
	pa = READ_ONCE(*ent);
	if (!pa || (pa & ~PAGE_MASK) || !bh_phys(pa, PAGE_SIZE))
		return VM_FAULT_SIGBUS;
	return vmf_insert_pfn(vmf->vma, vmf->address, pa >> PAGE_SHIFT);
}

static const struct vm_operations_struct gpu_guest_vm_ops = {
	.fault = gpu_guest_fault,
};

static vm_fault_t gpu_fault(struct vm_fault *vmf)
{
	struct vm_area_struct *vma = vmf->vma;
	/*
	 * The ring and the offset in it from the file offset of the page (ring id * stride + offset), not from the VMA's
	 * start: a partial munmap or mprotect splits the VMA, and the second part starts inside the ring.
	 */
	u64 pos = (u64)vmf->pgoff << PAGE_SHIFT;
	unsigned int id = pos / BERINGIA_GPU_RING_STRIDE;
	u64 in = pos - (u64)id * BERINGIA_GPU_RING_STRIDE;
	vm_fault_t ret = VM_FAULT_SIGBUS;
	unsigned long irq, pfn = 0;

	if (id >= BERINGIA_GPU_MAX_RINGS || (vma->vm_pgoff << PAGE_SHIFT) / BERINGIA_GPU_RING_STRIDE != id)
		return ret;
	mutex_lock(&gpu_map_lock);
	spin_lock_irqsave(&gpu_lock, irq);
	if (rings[id].live && (unsigned long)vma->vm_private_data == rings[id].generation && in < rings[id].size)
		pfn = (rings[id].pa + in) >> PAGE_SHIFT;
	spin_unlock_irqrestore(&gpu_lock, irq);
	/* write-back, the type of the module's own view of the memory (as /dev/beringia-fb) */
	if (pfn)
		ret = vmf_insert_pfn(vma, vmf->address, pfn);
	mutex_unlock(&gpu_map_lock);
	return ret;
}

static const struct vm_operations_struct gpu_vm_ops = {
	.fault = gpu_fault,
};

static int gpu_mmap(struct file *file, struct vm_area_struct *vma)
{
	u64 off = (u64)vma->vm_pgoff << PAGE_SHIFT, len = vma->vm_end - vma->vm_start;
	unsigned int id = off / BERINGIA_GPU_RING_STRIDE;
	unsigned long irq;
	int err = 0;

	if (!(vma->vm_flags & VM_SHARED))
		return -EINVAL;
	if (off >= GPU_GUEST_BASE) {            /* the page list a display PRESENT named */
		u64 list_pa = off - GPU_GUEST_BASE;

		if (!len || len > GPU_GUEST_MAX || (len & ~PAGE_MASK) ||
		    !bh_phys(list_pa, (len >> PAGE_SHIFT) * sizeof(u64)))
			return -EINVAL;
		vm_flags_set(vma, VM_PFNMAP | VM_IO | VM_DONTEXPAND | VM_DONTDUMP);
		vma->vm_ops = &gpu_guest_vm_ops;
		return 0;
	}
	if (off % BERINGIA_GPU_RING_STRIDE || id >= BERINGIA_GPU_MAX_RINGS)     /* from a ring's start only */
		return -EINVAL;
	spin_lock_irqsave(&gpu_lock, irq);
	if (!rings[id].live || rings[id].state != R_OPEN)
		err = -ENODEV;
	else if (len > PAGE_ALIGN(rings[id].size))
		err = -EINVAL;
	else
		vma->vm_private_data = (void *)rings[id].generation;
	spin_unlock_irqrestore(&gpu_lock, irq);
	if (err)
		return err;
	/* not growing with mremap, not in core dumps, not for get_user_pages */
	vm_flags_set(vma, VM_PFNMAP | VM_IO | VM_DONTEXPAND | VM_DONTDUMP);
	vma->vm_ops = &gpu_vm_ops;
	return 0;
}

static long gpu_ioctl(struct file *file, unsigned int cmd, unsigned long arg)
{
	struct beringia_gpu_eventfd e;
	struct eventfd_ctx *efd = NULL, *old = NULL;
	struct gpu_ring *r;
	unsigned long irq;
	long ret = 0;

	switch (cmd) {
	case BERINGIA_GPU_IOC_KICK:
		if (arg >= BERINGIA_GPU_MAX_RINGS)
			return -EINVAL;
		spin_lock_irqsave(&gpu_lock, irq);
		if (rings[arg].state != R_OPEN && rings[arg].state != R_CLOSING)
			ret = -ENODEV;
		else
			rung++;
		spin_unlock_irqrestore(&gpu_lock, irq);
		if (!ret)
			bh_device_event(0);
		return ret;
	case BERINGIA_GPU_IOC_CLOSED:
		if (arg >= BERINGIA_GPU_MAX_RINGS)
			return -EINVAL;
		r = &rings[arg];
		spin_lock_irqsave(&gpu_lock, irq);
		if (r->state == R_CLOSING) {
			r->confirmed = true;
			mod_delayed_work(system_wq, &r->finish, 0);
		} else if (r->state == R_REVOKED) {
			r->state = R_FREE;      /* the late confirmation: the id may be used again */
		} else {
			ret = -EINVAL;
		}
		spin_unlock_irqrestore(&gpu_lock, irq);
		if (!ret)
			flush_delayed_work(&r->finish);     /* revoked when the call returns */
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
		r = &rings[e.id];
		spin_lock_irqsave(&gpu_lock, irq);
		if (r->state != R_OPEN) {
			ret = -ENODEV;
			old = efd;
		} else {
			old = r->efd;
			r->efd = efd;
		}
		spin_unlock_irqrestore(&gpu_lock, irq);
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
	unsigned long irq;
	unsigned int i, open = 0, other = 0;
	unsigned long raised, dropped;
	bool has_daemon;

	spin_lock_irqsave(&gpu_lock, irq);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		if (rings[i].state == R_OPEN)
			open++;
		else if (rings[i].state != R_FREE)
			other++;
	}
	has_daemon = daemon;
	spin_unlock_irqrestore(&gpu_lock, irq);
	bh_device_event_counts(&raised, &dropped);      /* every bit's, from native/linux/host/event.c */
	return sysfs_emit(buf, "daemon %d open %u closing-or-dead %u events %lu dropped %lu forced %lu kicks %lu rung %lu\n",
			  has_daemon, open, other, raised, dropped, READ_ONCE(forced),
			  READ_ONCE(kicks), READ_ONCE(rung));
}
static DEVICE_ATTR_RO(stats);

static struct attribute *gpu_attrs[] = {
	&dev_attr_stats.attr,
	NULL,
};
ATTRIBUTE_GROUPS(gpu);

/* 0600: the run's scripts give it to the run's owner, who runs beringia-gpud unprivileged */
static struct miscdevice gpu_dev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = BH_DEV_NAME("beringia-gpu"),        /* instance N: beringia-gpuN (internal.h) */
	.fops = &gpu_fops,
	.groups = gpu_groups,
	.mode = 0600,
};

int bh_gpu_init(void)
{
	int i, err;

	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		INIT_DELAYED_WORK(&rings[i].finish, gpu_finish);
	err = misc_register(&gpu_dev);
	if (err)
		return err;
	published = true;
	return 0;
}

void bh_gpu_reset(void)
{
	struct eventfd_ctx *efd[BERINGIA_GPU_MAX_RINGS] = { NULL };
	struct address_space *mapping;
	unsigned long irq;
	unsigned int i;

	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		cancel_delayed_work_sync(&rings[i].finish);
	mutex_lock(&gpu_map_lock);
	spin_lock_irqsave(&gpu_lock, irq);
	mapping = daemon_mapping;
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		struct gpu_ring *r = &rings[i];

		if (r->state == R_OPEN)
			put_record(BERINGIA_GPU_REC_CLOSE, i, 0, 0);
		/* the id stays taken until the daemon confirms, as after a forced revocation */
		if (r->state == R_OPEN || r->state == R_CLOSING)
			r->state = daemon ? R_REVOKED : R_FREE;
		else if (r->state == R_DEAD)
			r->state = R_FREE;
		r->live = false;
		efd[i] = r->efd;
		r->efd = NULL;
	}
	spin_unlock_irqrestore(&gpu_lock, irq);
	if (mapping)
		unmap_mapping_range(mapping, 0, 0, 1);
	/* revoked, every one of them: the guest may have the pages back */
	spin_lock_irqsave(&gpu_lock, irq);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		gpu_done(&rings[i]);
	spin_unlock_irqrestore(&gpu_lock, irq);
	mutex_unlock(&gpu_map_lock);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		if (efd[i])
			eventfd_ctx_put(efd[i]);
	bh_device_events_detach();
}
EXPORT_SYMBOL(bh_gpu_reset);

/* After every foreign CPU stopped (no host call can come) and with no daemon left (the file holds the module). */
void bh_gpu_exit(void)
{
	int i;

	if (!published)
		return;
	published = false;
	misc_deregister(&gpu_dev);
	for (i = 0; i < BERINGIA_GPU_MAX_RINGS; i++)
		cancel_delayed_work_sync(&rings[i].finish);
	bh_device_events_detach();
}
