// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia/<N>/fb: per-instance framebuffer (XRGB8888), readable by Linux user space.
 * Sysfs geometry attribute: /sys/class/beringia/beringia<N>-fb/geometry ("WIDTH HEIGHT STRIDE xrgb8888").
 */
#include <linux/fs.h>
#include <linux/list.h>
#include <linux/mm.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/slab.h>
#include <linux/uaccess.h>
#include <asm/cacheflush.h>
#include "internal.h"

struct fb_reader {
	struct list_head link;
	struct bh_instance *inst;
	struct address_space *mapping;
};

struct bh_fb {
	struct mutex lock;
	struct mutex map_lock;
	void *va;
	u64 pa, size;
	unsigned int width, height, stride;
	bool published;
	unsigned long generation;
	struct list_head readers;
	struct bh_dev dev;
};

static int fb_open(struct inode *inode, struct file *file)
{
	struct bh_instance *inst = bh_dev_open_inst(inode, file);
	struct fb_reader *r;
	struct bh_fb *fb;

	if (!inst || !inst->fb) {
		bh_inst_put(inst);
		return -ENODEV;
	}
	fb = inst->fb;
	r = kmalloc(sizeof(*r), GFP_KERNEL);
	if (!r) {
		bh_inst_put(inst);
		return -ENOMEM;
	}
	r->inst = inst;
	r->mapping = file->f_mapping;
	file->private_data = r;
	mutex_lock(&fb->map_lock);
	list_add(&r->link, &fb->readers);
	mutex_unlock(&fb->map_lock);
	return 0;
}

static int fb_release(struct inode *inode, struct file *file)
{
	struct fb_reader *r = file->private_data;
	struct bh_instance *inst = r->inst;
	struct bh_fb *fb = inst->fb;

	mutex_lock(&fb->map_lock);
	list_del(&r->link);
	mutex_unlock(&fb->map_lock);
	kfree(r);
	bh_inst_put(inst);
	return 0;
}

static ssize_t fb_read(struct file *file, char __user *buf, size_t len, loff_t *ppos)
{
	struct fb_reader *r = file->private_data;
	struct bh_fb *fb = r->inst->fb;
	ssize_t done = 0;
	u64 pos = *ppos;

	mutex_lock(&fb->lock);
	if (!fb->published) {
		mutex_unlock(&fb->lock);
		return -ENODEV;
	}
	if (pos >= fb->size) {
		mutex_unlock(&fb->lock);
		return 0;
	}
	len = min_t(u64, len, fb->size - pos);
	while (len) {
		size_t n = min_t(size_t, len, 64 << 10);

		clflush_cache_range((u8 *)fb->va + pos, n);
		if (copy_to_user(buf + done, (u8 *)fb->va + pos, n)) {
			if (!done)
				done = -EFAULT;
			break;
		}
		pos += n;
		done += n;
		len -= n;
	}
	mutex_unlock(&fb->lock);
	if (done > 0)
		*ppos = pos;
	return done;
}

static vm_fault_t fb_fault(struct vm_fault *vmf)
{
	struct vm_area_struct *vma = vmf->vma;
	struct fb_reader *r = vma->vm_file->private_data;
	struct bh_fb *fb = r->inst->fb;
	u64 off = (u64)vmf->pgoff << PAGE_SHIFT;
	vm_fault_t ret = VM_FAULT_SIGBUS;

	mutex_lock(&fb->map_lock);
	if (fb->published && (unsigned long)vma->vm_private_data == fb->generation && off < fb->size)
		ret = vmf_insert_pfn(vma, vmf->address, (fb->pa + off) >> PAGE_SHIFT);
	mutex_unlock(&fb->map_lock);
	return ret;
}

static const struct vm_operations_struct fb_vm_ops = {
	.fault = fb_fault,
};

static int fb_mmap(struct file *file, struct vm_area_struct *vma)
{
	struct fb_reader *r = file->private_data;
	struct bh_fb *fb = r->inst->fb;
	u64 off = (u64)vma->vm_pgoff << PAGE_SHIFT, len = vma->vm_end - vma->vm_start;
	int err = 0;

	if (vma->vm_flags & VM_WRITE)
		return -EACCES;
	if (!(vma->vm_flags & VM_MAYSHARE))
		return -EINVAL;
	mutex_lock(&fb->map_lock);
	if (!fb->published)
		err = -ENODEV;
	else if (off >= fb->size || len > fb->size - off)
		err = -EINVAL;
	else
		vma->vm_private_data = (void *)fb->generation;
	mutex_unlock(&fb->map_lock);
	if (err)
		return err;
	vm_flags_mod(vma, VM_PFNMAP | VM_IO | VM_DONTEXPAND | VM_DONTDUMP, VM_MAYWRITE);
	vma->vm_ops = &fb_vm_ops;
	return 0;
}

static const struct file_operations fb_fops = {
	.owner = THIS_MODULE,
	.open = fb_open,
	.release = fb_release,
	.read = fb_read,
	.mmap = fb_mmap,
	.llseek = default_llseek,
};

static ssize_t geometry_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct bh_instance *inst = bh_dev_sysfs_inst(dev);
	struct bh_fb *fb = inst ? inst->fb : NULL;
	ssize_t n;

	if (!fb)
		return -ENODEV;
	mutex_lock(&fb->lock);
	n = fb->published ? sysfs_emit(buf, "%u %u %u xrgb8888\n", fb->width, fb->height, fb->stride) : -ENODEV;
	mutex_unlock(&fb->lock);
	return n;
}
static DEVICE_ATTR_RO(geometry);

static struct attribute *fb_attrs[] = {
	&dev_attr_geometry.attr,
	NULL,
};
ATTRIBUTE_GROUPS(fb);

int bh_fb_init(struct bh_instance *inst)
{
	struct bh_fb *fb;

	if (!inst)
		return -EINVAL;
	fb = kzalloc(sizeof(*fb), GFP_KERNEL);
	if (!fb)
		return -ENOMEM;
	mutex_init(&fb->lock);
	mutex_init(&fb->map_lock);
	INIT_LIST_HEAD(&fb->readers);
	inst->fb = fb;
	return 0;
}

void bh_fb_exit(struct bh_instance *inst)
{
	bh_fb_unpublish(inst);
}

void bh_fb_free(struct bh_instance *inst)
{
	if (!inst || !inst->fb)
		return;
	kfree(inst->fb);
	inst->fb = NULL;
}

int bh_fb_publish(struct bh_instance *inst, bh_u64 pa, bh_u64 size, unsigned int width, unsigned int height,
		  unsigned int stride)
{
	struct bh_fb *fb = inst ? inst->fb : NULL;
	void *va;
	int err;

	if (!fb)
		return -ENODEV;
	va = bh_phys(inst, pa, size);
	if (!va || !PAGE_ALIGNED(pa) || !width || !height || stride < width * 4 || (u64)stride * height > size)
		return -EINVAL;
	mutex_lock(&fb->lock);
	if (fb->published) {
		mutex_unlock(&fb->lock);
		return -EBUSY;
	}
	mutex_lock(&fb->map_lock);
	fb->va = va;
	fb->pa = pa;
	fb->size = size;
	fb->width = width;
	fb->height = height;
	fb->stride = stride;
	fb->generation++;
	fb->published = true;
	mutex_unlock(&fb->map_lock);
	mutex_unlock(&fb->lock);

	err = bh_dev_register(inst, &fb->dev, BH_DEV_FB, &fb_fops, fb_groups, "beringia-fb", 0440);
	if (err) {
		mutex_lock(&fb->lock);
		mutex_lock(&fb->map_lock);
		fb->published = false;
		mutex_unlock(&fb->map_lock);
		mutex_unlock(&fb->lock);
		return err;
	}
	bh_logf(inst, "framebuffer %ux%u (stride %u) at PA %#llx: /dev/beringia/%u/fb",
		width, height, stride, pa, inst->id);
	return 0;
}
EXPORT_SYMBOL(bh_fb_publish);

void bh_fb_unpublish(struct bh_instance *inst)
{
	struct bh_fb *fb = inst ? inst->fb : NULL;
	struct fb_reader *r;
	bool was;

	if (!fb)
		return;
	mutex_lock(&fb->lock);
	mutex_lock(&fb->map_lock);
	was = fb->published;
	fb->published = false;
	list_for_each_entry(r, &fb->readers, link)
		unmap_mapping_range(r->mapping, 0, 0, 1);
	mutex_unlock(&fb->map_lock);
	mutex_unlock(&fb->lock);
	if (was)
		bh_dev_unregister(&fb->dev);
}
EXPORT_SYMBOL(bh_fb_unpublish);
