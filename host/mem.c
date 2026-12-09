// SPDX-License-Identifier: GPL-2.0-only
/*
 * The foreign kernel's RAM (ADR 0001, ADR 0007). Two sources, in this order in bh_mem_ranges():
 *
 * - carve=BASE:SIZE[,...]: carve-outs, physical RAM that Linux was told not to use (memmap=SIZE$BASE), claimed in
 *   /proc/iomem as "beringia" ("beringiaN" for instance N) and mapped write-back for host-side access. The range below
 *   4 GiB that holds XNU's kernel at a fixed slide is always one of these.
 * - ram=SIZE: more RAM taken from Linux when the module loads and given back when it unloads, in physically contiguous
 *   pieces above 4 GiB. Each piece comes from the default CMA area if there is one (cma=SIZE[@BASE[-END]] on the
 *   kernel command line: its pages serve Linux's movable allocations until they are taken here), else from anywhere
 *   with alloc_contig_pages(), which migrates movable pages out of a free-enough range and can fail when memory is
 *   fragmented. A piece that cannot be had whole is tried in halves, down to 256 MiB. This is the fallback order of
 *   xnulinux's fki_contig_alloc (github.com/AFK-surf/xnulinux, fki-ko/fki_arm64.c, GPL-2.0-only), minus its
 *   reservation that outlives a run: this module is loaded for one run only.
 *
 * The pieces are zeroed before the foreign kernel gets them, so no Linux data reaches it. Linux keeps its direct-map
 * view of them (write-back), as the host's view of a carve-out is write-back too.
 */
#include <linux/kernel.h>
#include <linux/module.h>
#include <linux/ioport.h>
#include <linux/io.h>
#include <linux/mm.h>
#include <linux/gfp.h>
#include <linux/cma.h>
#include <linux/dma-map-ops.h>
#include <linux/kprobes.h>
#include <linux/log2.h>
#include <linux/sched.h>
#include <linux/string.h>
#include <asm/cpufeature.h>
#include "internal.h"

#define BH_MAX_RANGES 32
#define BH_MIN_PIECE SZ_256M

enum bh_kind { BH_CARVE, BH_CMA, BH_CONTIG };

struct bh_range {
	u64 pa, size;
	void *va;
	enum bh_kind kind;
	struct page *page;	/* BH_CMA, BH_CONTIG */
};
static struct bh_range ranges[BH_MAX_RANGES];
static int nranges;

/*
 * Not exported to modules: found once through kallsyms (data symbols need CONFIG_KALLSYMS_ALL), which is itself found
 * through a kprobe, as xnulinux does. The types are the kernel's own declarations, so a changed signature fails the
 * build instead of the call.
 */
static typeof(alloc_contig_pages_noprof) *p_alloc_contig;
static typeof(cma_alloc) *p_cma_alloc;
static typeof(cma_release) *p_cma_release;
#ifdef CONFIG_DMA_CMA
static typeof(dma_contiguous_default_area) *p_cma_area;
#else
static struct cma **p_cma_area;	/* a kernel built without CMA (Microsoft's WSL2 kernel) has no default area: stays NULL */
#endif

static int resolve(void)
{
	struct kprobe kp = { .symbol_name = "kallsyms_lookup_name" };
	unsigned long (*lookup)(const char *name);
	int err;

	err = register_kprobe(&kp);
	if (err)
		return err;
	lookup = (void *)kp.addr;
	unregister_kprobe(&kp);
	p_alloc_contig = (void *)lookup("alloc_contig_pages_noprof");
	p_cma_alloc = (void *)lookup("cma_alloc");
	p_cma_release = (void *)lookup("cma_release");
	p_cma_area = (void *)lookup("dma_contiguous_default_area");
	return 0;
}

static struct cma *cma_area(void)
{
	return p_cma_area && p_cma_alloc && p_cma_release ? READ_ONCE(*p_cma_area) : NULL;
}

static int claim(u64 pa, u64 size)
{
	struct bh_range *r = &ranges[nranges];

	if (nranges == BH_MAX_RANGES)
		return -ENOSPC;
	if (!size || (pa | size) & (SZ_2M - 1)) {
		bh_logf("carve-out %#llx+%#llx must be 2 MiB aligned", pa, size);
		return -EINVAL;
	}
	if (region_intersects(pa, size, IORESOURCE_SYSTEM_RAM, IORES_DESC_NONE) != REGION_DISJOINT) {
		bh_logf("carve-out %#llx+%#llx overlaps Linux's RAM (reserve it with memmap=SIZE$BASE)", pa, size);
		return -EBUSY;
	}
	if (!request_mem_region(pa, size, BH_NAME)) {
		bh_logf("carve-out %#llx+%#llx is in use", pa, size);
		return -EBUSY;
	}
	r->va = memremap(pa, size, MEMREMAP_WB);
	if (!r->va) {
		release_mem_region(pa, size);
		bh_logf("carve-out %#llx+%#llx cannot be mapped", pa, size);
		return -ENOMEM;
	}
	r->pa = pa;
	r->size = size;
	r->kind = BH_CARVE;
	nranges++;
	bh_logf("carve-out %#llx-%#llx (%llu MiB)", pa, pa + size, size >> 20);
	return 0;
}

static void give_back(struct bh_range *r)
{
	switch (r->kind) {
	case BH_CARVE:
		memunmap(r->va);
		release_mem_region(r->pa, r->size);
		break;
	case BH_CMA:
		if (!p_cma_release(cma_area(), r->page, r->size >> PAGE_SHIFT))
			bh_logf("ram %#llx+%#llx: cma_release refused it", r->pa, r->size);
		break;
	case BH_CONTIG:
		free_contig_range(page_to_pfn(r->page), r->size >> PAGE_SHIFT);
		break;
	}
}

/* Why [pa, pa + size) cannot be a piece, or NULL. */
static const char *unusable(u64 pa, u64 size)
{
	int i;

	/* below 4 GiB stays Linux's (DMA32), and the loader's low range is always a carve-out (it takes the first fit) */
	if (pa < SZ_4G)
		return "below 4 GiB";
	/*
	 * XNU coalesces neighbouring EFI ranges, so one of its buffers can span both. bh_phys() follows such a buffer from
	 * piece to piece (they share Linux's direct map), but not between a carve-out (memremap) and a piece.
	 */
	for (i = 0; i < nranges; i++)
		if (ranges[i].kind == BH_CARVE && (pa == ranges[i].pa + ranges[i].size || pa + size == ranges[i].pa))
			return "next to a carve-out";
	return NULL;
}

/*
 * Pieces found unusable are held until take_ram() is done, not given back at once: both allocators return the lowest
 * fit, so a piece given back would be offered again at every smaller size.
 */
#define BH_MAX_HELD 16
static struct bh_range held[BH_MAX_HELD];
static int nheld;

static void hold(struct page *page, u64 size, enum bh_kind kind)
{
	struct bh_range r = { .pa = page_to_phys(page), .size = size, .kind = kind, .page = page };

	if (nheld < BH_MAX_HELD)
		held[nheld++] = r;
	else
		give_back(&r);
}

/* One physically contiguous piece of exactly size bytes (a multiple of 2 MiB) above 4 GiB. */
static int take_piece(u64 size)
{
	unsigned long count = size >> PAGE_SHIFT;
	struct bh_range *r = &ranges[nranges];
	struct cma *cma = cma_area();
	const char *why;
	u64 off;

	if (nranges == BH_MAX_RANGES)
		return -ENOSPC;
	r->page = NULL;
	if (cma) {
		r->page = p_cma_alloc(cma, count, get_order(SZ_2M), true);
		why = r->page ? unusable(page_to_phys(r->page), size) : NULL;
		if (why) {
			bh_logf("ram %#llx+%#llx from the CMA area is %s: not used (place the area with cma=SIZE@BASE-END)",
				(u64)page_to_phys(r->page), size, why);
			hold(r->page, size, BH_CMA);
			r->page = NULL;
		}
		r->kind = BH_CMA;
	}
	/* alloc_contig_pages() aligns a candidate range to its own size, which must therefore be a power of two */
	if (!r->page && p_alloc_contig && is_power_of_2(count)) {
		r->page = p_alloc_contig(count, GFP_KERNEL | __GFP_NOWARN, numa_node_id(), NULL);
		why = r->page ? unusable(page_to_phys(r->page), size) : NULL;
		if (why) {
			bh_logf("ram %#llx+%#llx from alloc_contig_pages is %s: not used", (u64)page_to_phys(r->page), size,
				why);
			hold(r->page, size, BH_CONTIG);
			r->page = NULL;
		}
		r->kind = BH_CONTIG;
	}
	if (!r->page)
		return -ENOMEM;
	r->pa = page_to_phys(r->page);
	r->size = size;
	r->va = page_address(r->page);
	/* init_on_alloc (on in the WSL kernel) has zeroed them already; not every kernel has it on */
	for (off = 0; off < size; off += SZ_2M) {
		memset(r->va + off, 0, SZ_2M);
		cond_resched();
	}
	nranges++;
	bh_logf("ram %#llx-%#llx (%llu MiB) from %s", r->pa, r->pa + size, size >> 20,
		r->kind == BH_CMA ? "the CMA area" : "alloc_contig_pages");
	return 0;
}

static int take_ram(u64 total)
{
	u64 left = ALIGN(total, SZ_2M), piece = left;
	int err;

	/* kallsyms hands out functions whose ENDBR is sealed (nobody takes their address): IBT would trap on the call */
	if (cpu_feature_enabled(X86_FEATURE_IBT)) {
		bh_log("ram=: needs ibt=off on the Linux command line");
		return -EOPNOTSUPP;
	}
	err = resolve();
	if (err) {
		bh_logf("ram=: kallsyms_lookup_name not found (%d)", err);
		return err;
	}
	if (!cma_area() && !p_alloc_contig) {
		bh_log("ram=: neither a CMA area nor alloc_contig_pages is available");
		return -ENOENT;
	}
	bh_logf("ram=: %llu MiB, %s", left >> 20, cma_area() ? "from the CMA area first" :
		!IS_ENABLED(CONFIG_DMA_CMA) ? "alloc_contig_pages only (this kernel is built without CMA)" :
		!p_cma_area ? "alloc_contig_pages only (dma_contiguous_default_area is not in kallsyms: CONFIG_KALLSYMS_ALL?)" :
		"alloc_contig_pages only (no CMA area: cma= on the command line)");
	while (left) {
		piece = min(piece, left);
		err = take_piece(piece);
		if (!err) {
			left -= piece;
			continue;
		}
		if (err == -ENOSPC)
			break;
		if (!is_power_of_2(piece >> PAGE_SHIFT))
			piece = 1ULL << ilog2(piece);
		else if (piece > BH_MIN_PIECE)
			piece >>= 1;
		else
			break;
	}
	while (nheld)
		give_back(&held[--nheld]);
	if (left) {
		bh_logf("ram=: %llu of %llu MiB not available (%s)", left >> 20, ALIGN(total, SZ_2M) >> 20,
			err == -ENOSPC ? "too many pieces" : "memory too fragmented; reserve a CMA area with cma=");
		return err ?: -ENOMEM;
	}
	return 0;
}

int bh_mem_init(const char *carve, const char *ram)
{
	char *s, *p, *tok;
	int err = 0;

	if (carve && *carve) {
		s = kstrdup(carve, GFP_KERNEL);
		if (!s)
			return -ENOMEM;
		p = s;
		while ((tok = strsep(&p, ",")) && !err) {
			char *colon = strchr(tok, ':');
			u64 pa, size;

			if (!colon) {
				err = -EINVAL;
				break;
			}
			*colon = 0;
			err = kstrtoull(tok, 0, &pa) ?: kstrtoull(colon + 1, 0, &size);
			if (!err)
				err = claim(pa, size);
		}
		kfree(s);
	}
	if (!err && ram && *ram) {
		char *end;
		u64 size = memparse(ram, &end);

		if (*end || !size || size > (u64)totalram_pages() << PAGE_SHIFT) {
			bh_logf("ram=%s: not a size (e.g. 4G) that Linux has", ram);
			err = -EINVAL;
		} else {
			err = take_ram(size);
		}
	}
	if (err)
		bh_mem_exit();
	return err;
}

void bh_mem_exit(void)
{
	while (nranges)
		give_back(&ranges[--nranges]);
}

int bh_mem_ranges(struct bh_mem_range *r, int max)
{
	int i;

	for (i = 0; i < nranges && i < max; i++) {
		r[i].pa = ranges[i].pa;
		r[i].size = ranges[i].size;
	}
	return nranges;
}
EXPORT_SYMBOL(bh_mem_ranges);

/* Whether pieces (not carve-outs) cover [from, to) without a gap. */
static bool pieces_cover(u64 from, u64 to)
{
	int i;

	while (from < to) {
		for (i = 0; i < nranges; i++)
			if (ranges[i].kind != BH_CARVE && ranges[i].pa == from)
				break;
		if (i == nranges)
			return false;
		from += ranges[i].size;
	}
	return true;
}

void *bh_phys(bh_u64 pa, bh_u64 len)
{
	int i;

	if (pa + len < pa)
		return NULL;
	for (i = 0; i < nranges; i++)
		if (pa >= ranges[i].pa && pa + len <= ranges[i].pa + ranges[i].size)
			return (u8 *)ranges[i].va + (pa - ranges[i].pa);
	/*
	 * A span that goes on from one piece into the next (XNU coalesces neighbouring ranges): the pieces are in Linux's
	 * direct map, where neighbouring physical memory has neighbouring addresses.
	 */
	for (i = 0; i < nranges; i++)
		if (ranges[i].kind != BH_CARVE && pa >= ranges[i].pa && pa < ranges[i].pa + ranges[i].size &&
		    pieces_cover(ranges[i].pa + ranges[i].size, pa + len))
			return (u8 *)ranges[i].va + (pa - ranges[i].pa);
	return NULL;
}
EXPORT_SYMBOL(bh_phys);
