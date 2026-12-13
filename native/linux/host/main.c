// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia_host.ko: the Linux side of Beringia. Lends a foreign kernel (a hosted x86_64 XNU) memory, CPUs, time,
 * interrupts and files. The interface is native/linux/host/include/beringia/host.h.
 *
 * Parameters:
 *   carve=BASE:SIZE[,BASE:SIZE...]   physical RAM reserved with memmap= for the foreign kernel
 *   ram=SIZE                         more RAM taken from Linux at load (the CMA area, else alloc_contig_pages), given
 *                                    back at unload (mem.c)
 *   trace=PATH                       also append log lines to this file (survives a VM crash on a drvfs path)
 *   selftest=SECONDS                 run the world-switch self-test at load (no foreign kernel needed)
 *   selftest_cpus=N                  on N CPUs at once (default 1)
 *
 * Built once per instance (docs/adr/0009-two-instances.md): instance N >= 1 is beringia_hostN.ko, whose exports,
 * devices and log prefix carry the number (internal.h, host.h).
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
#include <linux/workqueue.h>
#include <linux/spinlock.h>
#include <asm/tsc.h>
#include <asm/pgtable.h>
#include <asm/tlbflush.h>
#include "internal.h"
#include "diskio.h"
#include "arch/x86_64/world.h"

static char *carve;
module_param(carve, charp, 0444);
MODULE_PARM_DESC(carve, "BASE:SIZE[,BASE:SIZE...] of RAM reserved with memmap= for the foreign kernel");
static char *ram;
module_param(ram, charp, 0444);
MODULE_PARM_DESC(ram, "SIZE (e.g. 4G) of RAM taken from Linux at load for the foreign kernel: the CMA area, else alloc_contig_pages");
static char *trace;
module_param(trace, charp, 0444);
MODULE_PARM_DESC(trace, "append log lines to this file");
static unsigned int selftest;
module_param(selftest, uint, 0444);
MODULE_PARM_DESC(selftest, "run the world-switch self-test for this many seconds at load");
static unsigned int selftest_cpus = 1;
module_param(selftest_cpus, uint, 0444);
static unsigned int selftest_spin = 20000;
module_param(selftest_spin, uint, 0444);
MODULE_PARM_DESC(selftest_spin, "pause iterations between the self-test's host calls");

static struct file *trace_file;

/*
 * The trace file's lines go through a ring to a thread of their own, whatever the caller's context: bh_log never
 * writes the file itself. It did when the caller could sleep, and the callers that can are host calls (the loader's
 * CPU_START turns interrupts and preemption on around bh_cpu_start) and a hosted CPU's thread before it enters the
 * foreign world. The file is on the Windows side (9p), where a write is two round trips to the host: half a second in
 * the self-test, and in run 20261207-162831 for good, because another hosted CPU was waiting for the caller in XNU's
 * rendezvous with interrupts off (docs/research/2026-12-08-cpu-wedge-cross-world-deadlock.md). The thread keeps off
 * the Linux CPUs that hosted CPUs run on (trace_keep_off_hosted), writes each line as it comes, so that the last
 * lines before a crash of the VM still reach the Windows side, and says how many lines a full ring lost.
 */
#define TRACE_RING 256
static char trace_ring[TRACE_RING][240];
static unsigned int trace_head, trace_tail;
static unsigned long trace_lost;		/* lines a full ring refused since the thread last looked */
static DEFINE_SPINLOCK(trace_ring_lock);
static struct task_struct *trace_task;

static void trace_write(const char *s)
{
	loff_t pos = i_size_read(file_inode(trace_file));

	kernel_write(trace_file, s, strlen(s), &pos);
	kernel_write(trace_file, "\n", 1, &pos);
}

/* Run where no hosted CPU does: such a Linux CPU is in the foreign world, and what waits on its run queue waits. */
static void trace_keep_off_hosted(struct cpumask *mask)
{
	bh_cpu_hosted(mask);
	cpumask_andnot(mask, cpu_online_mask, mask);
	if (!cpumask_empty(mask) && !cpumask_equal(mask, current->cpus_ptr))
		set_cpus_allowed_ptr(current, mask);
}

static int trace_thread(void *unused)
{
	char line[240];
	unsigned long flags, lost;
	cpumask_var_t mask;
	bool have_mask = zalloc_cpumask_var(&mask, GFP_KERNEL), got;

	for (;;) {
		set_current_state(TASK_INTERRUPTIBLE);
		spin_lock_irqsave(&trace_ring_lock, flags);
		got = trace_tail != trace_head;
		lost = trace_lost;
		trace_lost = 0;
		if (got) {
			memcpy(line, trace_ring[trace_tail % TRACE_RING], sizeof(line));
			trace_tail++;
		}
		spin_unlock_irqrestore(&trace_ring_lock, flags);
		if (!got && !lost) {
			if (kthread_should_stop())	/* only once the ring is empty: the stop drains it */
				break;
			schedule();
			continue;
		}
		__set_current_state(TASK_RUNNING);
		if (have_mask)
			trace_keep_off_hosted(mask);
		if (got)
			trace_write(line);
		if (lost) {
			snprintf(line, sizeof(line), "trace: %lu line(s) lost here: the ring was full", lost);
			trace_write(line);
		}
	}
	__set_current_state(TASK_RUNNING);
	if (have_mask)
		free_cpumask_var(mask);
	return 0;
}

/* The end of the trace file: the thread writes what the ring still holds, then the file is closed. */
static void trace_stop(void)
{
	struct task_struct *t = trace_task;

	if (t) {
		kthread_stop(t);
		trace_task = NULL;	/* after the stop: a line logged meanwhile is still written */
	}
	if (trace_file)
		filp_close(trace_file, NULL);
	trace_file = NULL;
}

/* One line to the kernel log, and to the trace file when there is one. Never sleeps, from any context but an NMI. */
void bh_log(const char *s)
{
	unsigned long flags;

	pr_info(BH_NAME ": %s\n", s);
	if (!trace_task)
		return;
	spin_lock_irqsave(&trace_ring_lock, flags);
	if (trace_head - trace_tail < TRACE_RING) {
		strscpy(trace_ring[trace_head % TRACE_RING], s, sizeof(trace_ring[0]));
		trace_head++;
	} else {
		trace_lost++;
	}
	spin_unlock_irqrestore(&trace_ring_lock, flags);
	wake_up_process(trace_task);
}
EXPORT_SYMBOL(bh_log);

void bh_logf(const char *fmt, ...)
{
	char buf[256];
	va_list ap;

	va_start(ap, fmt);
	vscnprintf(buf, sizeof(buf), fmt, ap);
	va_end(ap);
	bh_log(buf);
}
EXPORT_SYMBOL(bh_logf);

/* Console output from a foreign CPU's host call: to dmesg immediately, and queued for the trace file.
 * Interrupts are NOT enabled here (the world switch is mid-transition), so the file write is deferred to the work item. */
void bh_console(const char *s)
{
	bh_log(s);
}
EXPORT_SYMBOL(bh_console);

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
	/* the mapping's host: the file itself, or for a block device its bdev inode (the device node's own size is 0) */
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

/*
 * The guest's disk, past Linux's page cache (O_DIRECT). The guest keeps its own cache of what it reads, and a second
 * copy in Linux only takes the host's memory: 7 to 14 GiB of it in one boot of macOS before this (2026-12-12). The
 * guest's memory is not memory Linux can do I/O on (the reservation has no struct page), so a transfer goes through
 * one buffer of the disk's own; that copy takes the place of the one the page cache made.
 */
#define BH_DISK_BUF	(1UL << 20)	/* a multiple of any block size */

struct bh_disk {
	struct file *f;
	u8 *buf;
	struct mutex lock;	/* the buffer's: one transfer at a time */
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
	if (!dio)	/* a file system without direct I/O: through the page cache, and the caller is told */
		d->f = filp_open(path, flags, 0);
	if (IS_ERR(d->f)) {
		vfree(d->buf);
		kfree(d);
		return NULL;
	}
	/* the mapping's host: the file itself, or for a block device its bdev inode (the device node's own size is 0) */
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

/*
 * macOS's TRIM. A block device (the user's VHDX, attached bare): blkdev_issue_discard, which itself counts a device that
 * turns the discard down as done (block/blk-lib.c:85-103); one that takes no discard at all, as a dm-snapshot of the
 * golden image, is left alone (bdev_max_discard_sectors 0, include/linux/blkdev.h:1416). A file: a hole
 * (FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_SIZE); a file system without holes keeps the data.
 */
long bh_disk_discard(void *disk, bh_u64 off, bh_u64 len)
{
	struct bh_disk *d = disk;
	struct inode *inode = file_inode(d->f);
	long err;

	if (!len)
		return 0;
	if (S_ISBLK(inode->i_mode)) {
		struct block_device *bdev = file_bdev(d->f);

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

static int __init bh_init(void)
{
	int err;

	if (trace) {
		trace_file = filp_open(trace, O_WRONLY | O_CREAT | O_APPEND | O_LARGEFILE, 0644);
		if (IS_ERR(trace_file))
			trace_file = NULL;
		if (trace_file) {
			trace_task = kthread_run(trace_thread, NULL, BH_NAME "-trace");
			if (IS_ERR(trace_task)) {
				trace_task = NULL;
				filp_close(trace_file, NULL);
				trace_file = NULL;
			}
		}
	}
	bh_logf("beringia_host %d loading, instance %d (tsc %llu Hz)", BH_VERSION, BERINGIA_INSTANCE, bh_tsc_hz());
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
		err = bh_selftest(selftest, selftest_cpus, selftest_spin);
		if (err)
			goto out_mem;
	}
	err = bh_input_init();
	if (err)
		goto out_mem;
	err = bh_net_init();
	if (err)
		goto out_input;
	err = bh_chan_init();
	if (err)
		goto out_net;
	err = bh_audio_init();
	if (err)
		goto out_chan;
	err = bh_gpu_init();
	if (err)
		goto out_audio;
	err = bh_fs_init();
	if (err)
		goto out_gpu;
	return 0;
out_gpu:
	bh_gpu_exit();
out_audio:
	bh_audio_exit();
out_chan:
	bh_chan_exit();
out_net:
	bh_net_exit();
out_input:
	bh_input_exit();
out_mem:
	bh_mem_exit();
out_cpu:
	bh_cpu_exit();
out:
	trace_stop();
	return err;
}

static void __exit bh_exit(void)
{
	bh_cpu_stop_all();
	bh_cpu_exit();
	bh_fb_unpublish();	/* normally the loader's job; never leave the device pointing at unmapped memory */
	bh_fs_exit();
	bh_gpu_exit();		/* no daemon is left (its open file holds the module), nor a host call to come */
	bh_audio_exit();
	bh_chan_exit();
	bh_net_exit();
	bh_input_exit();
	bh_mem_exit();
	bh_log("beringia_host unloaded");
	trace_stop();
}

module_init(bh_init);
module_exit(bh_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("Beringia: host side of a hosted x86_64 XNU");
