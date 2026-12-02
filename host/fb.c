// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia-fb: a framebuffer the foreign kernel draws into (a part of a carve-out), readable by Linux user space.
 *
 * The loader publishes it (bh_fb_publish) once it has reserved the memory and described it to the foreign kernel; a
 * viewer or a screenshot tool reads the pixels with pread(2) or maps them with mmap(2) (read-only and shared), and
 * takes the geometry from the device's "geometry" attribute (/sys/class/misc/beringia-fb/geometry: "WIDTH HEIGHT
 * STRIDE FORMAT", FORMAT xrgb8888). Instance N >= 1 (docs/adr/0009-two-instances.md) publishes /dev/beringia-fbN.
 *
 * Memory types. Linux maps every carve-out write-back (memremap, mem.c), this memory included, and a user mapping is
 * write-back too: PAT gives it the type of the module's own view, and x86 refuses a second, different type for memory
 * the kernel has mapped. The foreign kernel runs with Linux's PAT (the world switch leaves IA32_PAT alone, XNU's own
 * PAT setup is patched out, and the state safety net checks it) and maps its RAM write-back; since hosted patch 0063
 * it maps the framebuffer write-back as well, wherever a mapping asks for the default or copy-back cache mode
 * (CoreDisplay's with beringia_fbcache=1), so those pages have one memory type on both sides, as x86 wants. XNU's
 * write-combining and uncached mappings of it (IOFramebuffer's own, the boot console's, CoreDisplay's without the
 * flag; all of them with boot-arg beringia_fbwb=0) are UC- under Linux's PAT: XNU's write-combining slot (PAT entry
 * 6) is UC- there. An uncached access to memory another mapping caches stays coherent on a CPU that snoops its own
 * caches (CPUID self-snoop); what Intel forbids is a write-combining alias of cacheable memory, whose stores may pass
 * the caches by, and XNU has no such mapping under Linux's PAT.
 *
 * Before copying, read() flushes the lines it is about to read, so it returns what is in memory even when XNU wrote
 * it uncached and Linux still holds an older copy of the line. With write-back on both sides the caches keep the two
 * views coherent and the flush only costs time; it stays for the uncached case. A mapped reader that wants read()'s
 * guarantee flushes the lines itself before reading them (clflush and clflushopt work in user space; tools/viewer and
 * tools/perf do, unless told not to).
 *
 * Mappings are filled a page at a time when they are first touched, not all at mmap time, so that unpublishing can
 * take them back: every open file is on a list, unpublishing removes the pages from the mappings of each, and a
 * mapping touched after that, or one made for an earlier publication, gets SIGBUS, as read() gets -ENODEV.
 * (remap_pfn_range would fill the page tables before the new mapping is linked to its file, where an unpublish that
 * runs at that moment cannot find it; vfio-pci moved to a fault handler for the same reason.)
 *
 * Two locks: fb_lock is held by read() across its copy to user memory, which can fault and take the mm's locks, so
 * mmap() and the fault handler, which run under those locks, take fb_map_lock instead. Publishing and unpublishing
 * change the state under both.
 */
#include <linux/fs.h>
#include <linux/list.h>
#include <linux/miscdevice.h>
#include <linux/mm.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/slab.h>
#include <linux/uaccess.h>
#include <asm/cacheflush.h>
#include "internal.h"

static DEFINE_MUTEX(fb_lock);
static DEFINE_MUTEX(fb_map_lock);
static struct {
	void *va;
	u64 pa, size;
	unsigned int width, height, stride;
	bool published;
	unsigned long generation;	/* counts publications; a mapping belongs to the one it was made for */
} fb;

/* An open file, so that unpublishing can take the pages back from its mappings. Under fb_map_lock. */
struct fb_reader {
	struct list_head link;
	struct address_space *mapping;
};
static LIST_HEAD(fb_readers);

static int fb_open(struct inode *inode, struct file *file)
{
	struct fb_reader *r = kmalloc(sizeof(*r), GFP_KERNEL);

	if (!r)
		return -ENOMEM;
	r->mapping = file->f_mapping;
	file->private_data = r;
	mutex_lock(&fb_map_lock);
	list_add(&r->link, &fb_readers);
	mutex_unlock(&fb_map_lock);
	return 0;
}

/* The last reference to the file is gone, so are its mappings (each held one). */
static int fb_release(struct inode *inode, struct file *file)
{
	struct fb_reader *r = file->private_data;

	mutex_lock(&fb_map_lock);
	list_del(&r->link);
	mutex_unlock(&fb_map_lock);
	kfree(r);
	return 0;
}

static ssize_t fb_read(struct file *file, char __user *buf, size_t len, loff_t *ppos)
{
	ssize_t done = 0;
	u64 pos = *ppos;

	mutex_lock(&fb_lock);
	if (!fb.published) {
		mutex_unlock(&fb_lock);
		return -ENODEV;
	}
	if (pos >= fb.size) {
		mutex_unlock(&fb_lock);
		return 0;
	}
	len = min_t(u64, len, fb.size - pos);
	while (len) {
		size_t n = min_t(size_t, len, 64 << 10);

		clflush_cache_range(fb.va + pos, n);
		if (copy_to_user(buf + done, fb.va + pos, n)) {
			if (!done)
				done = -EFAULT;
			break;
		}
		pos += n;
		done += n;
		len -= n;
	}
	mutex_unlock(&fb_lock);
	if (done > 0)
		*ppos = pos;
	return done;
}

static vm_fault_t fb_fault(struct vm_fault *vmf)
{
	struct vm_area_struct *vma = vmf->vma;
	u64 off = (u64)vmf->pgoff << PAGE_SHIFT;
	vm_fault_t ret = VM_FAULT_SIGBUS;

	mutex_lock(&fb_map_lock);
	/* vmf_insert_pfn takes the cache type from PAT's record of the memory: write-back, as fb.va is mapped */
	if (fb.published && (unsigned long)vma->vm_private_data == fb.generation && off < fb.size)
		ret = vmf_insert_pfn(vma, vmf->address, (fb.pa + off) >> PAGE_SHIFT);
	mutex_unlock(&fb_map_lock);
	return ret;
}

static const struct vm_operations_struct fb_vm_ops = {
	.fault = fb_fault,
};

static int fb_mmap(struct file *file, struct vm_area_struct *vma)
{
	u64 off = (u64)vma->vm_pgoff << PAGE_SHIFT, len = vma->vm_end - vma->vm_start;
	int err = 0;

	/* the pixels are the foreign kernel's to write; a private mapping would be a copy-on-write one */
	if (vma->vm_flags & VM_WRITE)
		return -EACCES;
	if (!(vma->vm_flags & VM_MAYSHARE))
		return -EINVAL;
	mutex_lock(&fb_map_lock);
	if (!fb.published)
		err = -ENODEV;
	else if (off >= fb.size || len > fb.size - off)
		err = -EINVAL;
	else
		vma->vm_private_data = (void *)fb.generation;
	mutex_unlock(&fb_map_lock);
	if (err)
		return err;
	/* no mprotect(PROT_WRITE) later, no growing with mremap, not in core dumps, not for get_user_pages */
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
	ssize_t n;

	mutex_lock(&fb_lock);
	n = fb.published ? sysfs_emit(buf, "%u %u %u xrgb8888\n", fb.width, fb.height, fb.stride) : -ENODEV;
	mutex_unlock(&fb_lock);
	return n;
}
static DEVICE_ATTR_RO(geometry);

static struct attribute *fb_attrs[] = {
	&dev_attr_geometry.attr,
	NULL,
};
ATTRIBUTE_GROUPS(fb);

static struct miscdevice fb_dev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = BH_DEV_NAME("beringia-fb"),
	.fops = &fb_fops,
	.groups = fb_groups,
	.mode = 0440,
};

int bh_fb_publish(bh_u64 pa, bh_u64 size, unsigned int width, unsigned int height, unsigned int stride)
{
	void *va = bh_phys(pa, size);
	int err;

	if (!va || !PAGE_ALIGNED(pa) || !width || !height || stride < width * 4 || (u64)stride * height > size)
		return -EINVAL;
	mutex_lock(&fb_lock);
	if (fb.published) {
		mutex_unlock(&fb_lock);
		return -EBUSY;
	}
	mutex_lock(&fb_map_lock);
	fb.va = va;
	fb.pa = pa;
	fb.size = size;
	fb.width = width;
	fb.height = height;
	fb.stride = stride;
	fb.generation++;
	fb.published = true;
	mutex_unlock(&fb_map_lock);
	mutex_unlock(&fb_lock);
	err = misc_register(&fb_dev);
	if (err) {
		mutex_lock(&fb_lock);
		mutex_lock(&fb_map_lock);
		fb.published = false;
		mutex_unlock(&fb_map_lock);
		mutex_unlock(&fb_lock);
		return err;
	}
	bh_logf("framebuffer %ux%u (stride %u) at PA %#llx: /dev/%s", width, height, stride, pa, fb_dev.name);
	return 0;
}
EXPORT_SYMBOL(bh_fb_publish);

void bh_fb_unpublish(void)
{
	struct fb_reader *r;
	bool was;

	mutex_lock(&fb_lock);
	mutex_lock(&fb_map_lock);
	was = fb.published;
	fb.published = false;	/* readers that already hold the device now get -ENODEV, mappings SIGBUS */
	list_for_each_entry(r, &fb_readers, link)
		unmap_mapping_range(r->mapping, 0, 0, 1);
	mutex_unlock(&fb_map_lock);
	mutex_unlock(&fb_lock);
	if (was)
		misc_deregister(&fb_dev);
}
EXPORT_SYMBOL(bh_fb_unpublish);
