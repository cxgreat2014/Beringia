// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia_host.ko: the Linux side of Beringia (ADR 0019 dynamic multi-instance host).
 *
 * One resident host module manages the RAM pool (carve=, ram=), global CPU ownership, world switch,
 * /dev/beringia-ctl control device, and dynamic per-instance devices /dev/beringia/<N>/{fb,input,chan,gpu,fs,audio}.
 *
 * Parameters:
 *   carve=BASE:SIZE[,BASE:SIZE...]   physical RAM reserved with memmap= for the global pool
 *   ram=SIZE                         additional RAM taken from Linux at load (CMA or alloc_contig_pages)
 *   trace=PATH                       optional host-global trace log file
 *   selftest=SECONDS                 run the world-switch self-test at load (no foreign kernel needed)
 *   selftest_cpus=N                  CPUs per self-test instance (default 1)
 *   selftest_instances=M             concurrent self-test instances at load (default 1)
 *   selftest_spin=K                  pause iterations between self-test host calls (default 20000)
 */
#include <linux/module.h>
#include <linux/kthread.h>
#include <linux/cpumask.h>
#include <linux/kernel.h>
#include <linux/fs.h>
#include <linux/file.h>
#include <linux/blkdev.h>
#include <linux/falloc.h>
#include <linux/random.h>
#include <linux/timekeeping.h>
#include <linux/mutex.h>
#include <linux/slab.h>
#include <linux/vmalloc.h>
#include <linux/spinlock.h>
#include <asm/tsc.h>
#include <asm/pgtable.h>
#include <asm/tlbflush.h>
#include "internal.h"
#include "compat.h"
#include "diskio.h"
#include "arch/x86_64/world.h"

static char *carve;
module_param(carve, charp, 0444);
MODULE_PARM_DESC(carve, "BASE:SIZE[,BASE:SIZE...] of RAM reserved with memmap= for the host RAM pool");
static char *ram;
module_param(ram, charp, 0444);
MODULE_PARM_DESC(ram, "SIZE (e.g. 8G) of RAM taken from Linux at load into the host RAM pool");
static char *trace;
module_param(trace, charp, 0444);
MODULE_PARM_DESC(trace, "append host-global log lines to this file");
static unsigned int selftest;
module_param(selftest, uint, 0444);
MODULE_PARM_DESC(selftest, "run the world-switch self-test for this many seconds at load");
static unsigned int selftest_cpus = 1;
module_param(selftest_cpus, uint, 0444);
static unsigned int selftest_instances = 1;
module_param(selftest_instances, uint, 0444);
MODULE_PARM_DESC(selftest_instances, "concurrent self-test instances at load (default 1)");
static unsigned int selftest_spin = 20000;
module_param(selftest_spin, uint, 0444);
MODULE_PARM_DESC(selftest_spin, "pause iterations between the self-test's host calls");

/* ---- asynchronous trace file ring (one optional global + one optional per instance) ---- */

#define TRACE_RING 256

struct bh_trace {
	struct file *file;
	struct task_struct *task;
	spinlock_t lock;
	char ring[TRACE_RING][240];
	unsigned int head, tail;
	unsigned long lost;
};

static struct bh_trace *global_trace;

static void trace_write_line(struct file *f, const char *s)
{
	loff_t pos = i_size_read(file_inode(f));

	kernel_write(f, s, strlen(s), &pos);
	kernel_write(f, "\n", 1, &pos);
}

static void trace_keep_off_hosted(struct cpumask *mask)
{
	bh_cpu_hosted(mask);
	cpumask_andnot(mask, cpu_online_mask, mask);
	if (!cpumask_empty(mask) && !cpumask_equal(mask, current->cpus_ptr))
		set_cpus_allowed_ptr(current, mask);
}

static int trace_thread(void *arg)
{
	struct bh_trace *tr = arg;
	char line[240];
	unsigned long flags, lost;
	cpumask_var_t mask;
	bool have_mask = zalloc_cpumask_var(&mask, GFP_KERNEL), got;

	for (;;) {
		set_current_state(TASK_INTERRUPTIBLE);
		spin_lock_irqsave(&tr->lock, flags);
		got = tr->tail != tr->head;
		lost = tr->lost;
		tr->lost = 0;
		if (got) {
			memcpy(line, tr->ring[tr->tail % TRACE_RING], sizeof(line));
			tr->tail++;
		}
		spin_unlock_irqrestore(&tr->lock, flags);
		if (!got && !lost) {
			if (kthread_should_stop())
				break;
			schedule();
			continue;
		}
		__set_current_state(TASK_RUNNING);
		if (have_mask)
			trace_keep_off_hosted(mask);
		if (got)
			trace_write_line(tr->file, line);
		if (lost) {
			snprintf(line, sizeof(line), "trace: %lu line(s) lost here: the ring was full", lost);
			trace_write_line(tr->file, line);
		}
	}
	__set_current_state(TASK_RUNNING);
	if (have_mask)
		free_cpumask_var(mask);
	return 0;
}

struct bh_trace *bh_trace_start(const char *path, const char *thread_name)
{
	struct bh_trace *tr;
	struct file *f;

	if (!path || !*path)
		return NULL;
	f = filp_open(path, O_WRONLY | O_CREAT | O_APPEND | O_LARGEFILE, 0644);
	if (IS_ERR(f))
		return NULL;
	tr = kzalloc(sizeof(*tr), GFP_KERNEL);
	if (!tr) {
		filp_close(f, NULL);
		return NULL;
	}
	spin_lock_init(&tr->lock);
	tr->file = f;
	tr->task = kthread_run(trace_thread, tr, "%s", thread_name);
	if (IS_ERR(tr->task)) {
		filp_close(f, NULL);
		kfree(tr);
		return NULL;
	}
	return tr;
}

void bh_trace_stop(struct bh_trace *tr)
{
	if (!tr)
		return;
	if (tr->task)
		kthread_stop(tr->task);
	if (tr->file)
		filp_close(tr->file, NULL);
	kfree(tr);
}

static void trace_push(struct bh_trace *tr, const char *s)
{
	unsigned long flags;

	if (!tr || !READ_ONCE(tr->task))
		return;
	spin_lock_irqsave(&tr->lock, flags);
	if (tr->head - tr->tail < TRACE_RING) {
		strscpy(tr->ring[tr->head % TRACE_RING], s, sizeof(tr->ring[0]));
		tr->head++;
	} else {
		tr->lost++;
	}
	spin_unlock_irqrestore(&tr->lock, flags);
	wake_up_process(tr->task);
}

void bh_log(struct bh_instance *inst, const char *s)
{
	const char *prefix = (inst && inst->name[0]) ? inst->name : BH_NAME;
	struct bh_trace *tr = (inst && READ_ONCE(inst->trace)) ? READ_ONCE(inst->trace) : READ_ONCE(global_trace);

	pr_info("%s: %s\n", prefix, s);
	if (tr)
		trace_push(tr, s);
}
EXPORT_SYMBOL(bh_log);

void bh_logf(struct bh_instance *inst, const char *fmt, ...)
{
	char buf[256];
	va_list ap;

	va_start(ap, fmt);
	vscnprintf(buf, sizeof(buf), fmt, ap);
	va_end(ap);
	bh_log(inst, buf);
}
EXPORT_SYMBOL(bh_logf);

void bh_console(struct bh_instance *inst, const char *s)
{
	bh_log(inst, s);
}
EXPORT_SYMBOL(bh_console);

/* ---- host facts, files, disks, random, clock ---- */

bh_u64 bh_tsc_hz(void)
{
	return (bh_u64)tsc_khz * 1000;
}
EXPORT_SYMBOL(bh_tsc_hz);

static u64 *bh_linux_pml4(void)
{
	return (u64 *)__va(__read_cr3() & CR3_ADDR_MASK);
}

void bh_linux_pdpt(bh_u64 out[512])
{
	u64 e = bh_linux_pml4()[511];

	memcpy(out, __va(e & PTE_PFN_MASK), 4096);
}
EXPORT_SYMBOL(bh_linux_pdpt);

void bh_pml4_used(unsigned char used[512])
{
	u64 *pml4 = bh_linux_pml4();
	int i;

	for (i = 0; i < 512; i++)
		used[i] = i >= 256 && (pml4[i] & _PAGE_PRESENT);
}
EXPORT_SYMBOL(bh_pml4_used);

void *bh_file_open(const char *path, int writable, bh_u64 *size)
{
	struct file *f = filp_open(path, (writable ? O_RDWR : O_RDONLY) | O_LARGEFILE, 0);

	if (IS_ERR(f))
		return NULL;
	if (size)
		*size = i_size_read(f->f_mapping->host);
	return f;
}
EXPORT_SYMBOL(bh_file_open);

long bh_file_rw(void *f, int write, void *buf, unsigned long len, bh_u64 off)
{
	loff_t pos = off;

	return write ? kernel_write(f, buf, len, &pos) : kernel_read(f, buf, len, &pos);
}
EXPORT_SYMBOL(bh_file_rw);

long bh_file_sync(void *f)
{
	return vfs_fsync(f, 0);
}
EXPORT_SYMBOL(bh_file_sync);

void bh_file_close(void *f)
{
	if (f)
		filp_close(f, NULL);
}
EXPORT_SYMBOL(bh_file_close);

#define BH_DISK_BUF	(1UL << 20)

struct bh_disk {
	struct file *f;
	u8 *buf;
	struct mutex lock;
};

void *bh_disk_open(const char *path, int writable, bh_u64 *size, int *direct)
{
	int flags = (writable ? O_RDWR : O_RDONLY) | O_LARGEFILE;
	struct bh_disk *d = kzalloc(sizeof(*d), GFP_KERNEL);
	bool dio;

	if (!d)
		return NULL;
	d->buf = vmalloc(BH_DISK_BUF);
	if (!d->buf) {
		kfree(d);
		return NULL;
	}
	mutex_init(&d->lock);
	d->f = filp_open(path, flags | O_DIRECT, 0);
	dio = !IS_ERR(d->f);
	if (!dio)
		d->f = filp_open(path, flags, 0);
	if (IS_ERR(d->f)) {
		vfree(d->buf);
		kfree(d);
		return NULL;
	}
	if (size)
		*size = i_size_read(d->f->f_mapping->host);
	if (direct)
		*direct = dio;
	return d;
}
EXPORT_SYMBOL(bh_disk_open);

long long bh_disk_rw(void *disk, int write, const struct bh_disk_seg *seg, unsigned int nseg, bh_u64 off)
{
	struct bh_disk *d = disk;
	struct bh_disk_pos pos = { 0, 0 };
	u64 total = 0, done = 0;
	long long err = 0;
	unsigned int i;

	for (i = 0; i < nseg; i++)
		total += seg[i].len;
	mutex_lock(&d->lock);
	while (done < total) {
		unsigned long want = min_t(u64, total - done, BH_DISK_BUF);
		loff_t at = off + done;
		long n;

		if (write) {
			struct bh_disk_pos from = pos;

			bh_disk_walk(seg, nseg, &from, d->buf, want, BH_DISK_GATHER);
			n = kernel_write(d->f, d->buf, want, &at);
		} else {
			n = kernel_read(d->f, d->buf, want, &at);
		}
		if (n <= 0 || (unsigned long)n > want) {
			err = n < 0 ? n : -EIO;
			break;
		}
		bh_disk_walk(seg, nseg, &pos, d->buf, n, write ? BH_DISK_SKIP : BH_DISK_SCATTER);
		done += n;
	}
	mutex_unlock(&d->lock);
	return err ? err : (long long)done;
}
EXPORT_SYMBOL(bh_disk_rw);

long bh_disk_sync(void *disk)
{
	struct bh_disk *d = disk;

	return vfs_fsync(d->f, 0);
}
EXPORT_SYMBOL(bh_disk_sync);

long bh_disk_discard(void *disk, bh_u64 off, bh_u64 len)
{
	struct bh_disk *d = disk;
	struct inode *inode = file_inode(d->f);
	long err;

	if (!len)
		return 0;
	if (S_ISBLK(inode->i_mode)) {
		struct block_device *bdev = bh_file_bdev(d->f);

		if (!bdev_max_discard_sectors(bdev))
			return 0;
		mutex_lock(&d->lock);
		err = blkdev_issue_discard(bdev, off >> 9, len >> 9, GFP_KERNEL);
		mutex_unlock(&d->lock);
		return err;
	}
	mutex_lock(&d->lock);
	err = vfs_fallocate(d->f, FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_SIZE, off, len);
	mutex_unlock(&d->lock);
	return err == -EOPNOTSUPP ? 0 : err;
}
EXPORT_SYMBOL(bh_disk_discard);

void bh_disk_close(void *disk)
{
	struct bh_disk *d = disk;

	if (!d)
		return;
	filp_close(d->f, NULL);
	vfree(d->buf);
	kfree(d);
}
EXPORT_SYMBOL(bh_disk_close);

void bh_random(void *buf, unsigned long len)
{
	get_random_bytes(buf, len);
}
EXPORT_SYMBOL(bh_random);

void bh_wallclock(bh_u64 *sec, bh_u64 *nsec)
{
	struct timespec64 ts;

	ktime_get_real_ts64(&ts);
	*sec = ts.tv_sec;
	*nsec = ts.tv_nsec;
}
EXPORT_SYMBOL(bh_wallclock);

/* ---- module init / exit ---- */

static int __init bh_init(void)
{
	int err;

	if (trace && *trace)
		global_trace = bh_trace_start(trace, BH_NAME "-trace");
	bh_logf(NULL, "beringia_host %d loading (dynamic multi-instance, max %u, tsc %llu Hz)",
		BH_VERSION, BERINGIA_MAX_INSTANCES, bh_tsc_hz());
	err = bh_world_init();
	if (err)
		goto out;
	err = bh_cpu_init();
	if (err)
		goto out;
	err = bh_mem_init(carve, ram);
	if (err)
		goto out_cpu;
	if (selftest) {
		if (selftest_instances > 1)
			err = bh_selftest_multi(selftest_instances, selftest_cpus, selftest, selftest_spin);
		else
			err = bh_selftest(selftest, selftest_cpus, selftest_spin);
		if (err)
			goto out_mem;
	}
	err = bh_ctl_init();
	if (err)
		goto out_mem;
	return 0;
out_mem:
	bh_mem_exit();
out_cpu:
	bh_cpu_exit();
out:
	bh_trace_stop(global_trace);
	global_trace = NULL;
	return err;
}

static void __exit bh_exit(void)
{
	bh_ctl_exit();
	bh_cpu_exit();
	bh_mem_exit();
	bh_log(NULL, "beringia_host unloaded");
	bh_trace_stop(global_trace);
	global_trace = NULL;
}

module_init(bh_init);
module_exit(bh_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("Beringia: dynamic multi-instance host for hosted x86_64 XNU");
