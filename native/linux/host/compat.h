/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Multi-kernel KABI compatibility layer for Linux 6.6 .. 6.19+ WSL2 kernels (v0.5.0).
 *
 * Keeps beringia_host.ko and beringia_xnu.ko compiling cleanly across Microsoft's stable WSL2 LTS
 * kernels (6.6.x) as well as newer preview/insider kernels (6.12+, 6.18+, 6.19+).
 */
#ifndef BERINGIA_HOST_COMPAT_H
#define BERINGIA_HOST_COMPAT_H

#include <linux/version.h>
#include <linux/blkdev.h>
#include <linux/fs.h>
#include <linux/mm.h>
#include <linux/timer.h>

/* file_bdev() was introduced in Linux 6.9; older kernels use I_BDEV(f->f_mapping->host). */
#if LINUX_VERSION_CODE >= KERNEL_VERSION(6, 9, 0)
static inline struct block_device *bh_file_bdev(struct file *f)
{
	return file_bdev(f);
}
#else
static inline struct block_device *bh_file_bdev(struct file *f)
{
	return I_BDEV(f->f_mapping->host);
}
#endif

/* alloc_contig_pages_noprof() replaced alloc_contig_pages() in Linux 6.10 (mem allocation profiling). */
#if LINUX_VERSION_CODE >= KERNEL_VERSION(6, 10, 0)
typedef typeof(alloc_contig_pages_noprof) bh_alloc_contig_fn;
#define BH_ALLOC_CONTIG_SYM_PRIMARY  "alloc_contig_pages_noprof"
#define BH_ALLOC_CONTIG_SYM_FALLBACK "alloc_contig_pages"
#else
typedef typeof(alloc_contig_pages) bh_alloc_contig_fn;
#define BH_ALLOC_CONTIG_SYM_PRIMARY  "alloc_contig_pages"
#define BH_ALLOC_CONTIG_SYM_FALLBACK "alloc_contig_pages_noprof"
#endif

/* timer_delete_sync() arrived in 6.2; del_timer_sync() was removed in 6.15. */
#if LINUX_VERSION_CODE >= KERNEL_VERSION(6, 2, 0)
#define bh_timer_delete_sync(t) timer_delete_sync(t)
#else
#define bh_timer_delete_sync(t) del_timer_sync(t)
#endif

#endif /* BERINGIA_HOST_COMPAT_H */
