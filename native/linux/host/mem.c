// SPDX-License-Identifier: GPL-2.0-only
/*
 * Global RAM pool and per-instance allocator (ADR 0001, ADR 0007, ADR 0019).
 *
 * At module load, beringia_host.ko claims the entire host memory budget once into a global pool:
 * - carve=BASE:SIZE[,...]: physical RAM reserved with memmap=SIZE$BASE, claimed in /proc/iomem and mapped write-back.
 *   Ranges below 4 GiB supply each instance's kernel range (2 MiB aligned, default 256 MiB, min 128 MiB).
 * - ram=SIZE: physically contiguous pieces above 4 GiB taken from CMA or alloc_contig_pages, returned on unload.
 *
 * When an instance is created via /dev/beringia-ctl, bh_pool_alloc() carves one low (<4 GiB) chunk and zero or more
 * high (>=4 GiB) chunks from free pool extents, zeroes every byte so no prior instance's memory leaks, and records
 * them in inst->mem[]. On destroy, bh_pool_free() returns the chunks and coalesces adjacent free extents belonging
 * to the same parent backing range.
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
#include <linux/mutex.h>
#include <linux/sched.h>
#include <linux/string.h>
#include <asm/cpufeature.h>
#include "internal.h"
#include "compat.h"

#define BH_MAX_POOL_RANGES 64
#define BH_MAX_POOL_CHUNKS 256
#define BH_MIN_PIECE       SZ_256M
#define BH_DEFAULT_LOW     SZ_256M
#define BH_MIN_LOW         SZ_128M

enum bh_kind { BH_CARVE = 0, BH_CMA = 1, BH_CONTIG = 2 };

struct bh_pool_backing {
	u64 pa, size;
	void *va;
	enum bh_kind kind;
	struct page *page;	/* BH_CMA, BH_CONTIG */
};

struct bh_pool_chunk {
	u64 pa, size;
	void *va;
	enum bh_kind kind;
	int parent;		/* index in pool_backings[] */
	int owner;		/* -1 = free, else instance id */
};

static DEFINE_MUTEX(pool_lock);
static struct bh_pool_backing pool_backings[BH_MAX_POOL_RANGES];
static int nbackings;
static struct bh_pool_chunk pool_chunks[BH_MAX_POOL_CHUNKS];
static int nchunks;

static bh_alloc_contig_fn *p_alloc_contig;
static typeof(cma_alloc) *p_cma_alloc;
static typeof(cma_release) *p_cma_release;
#ifdef CONFIG_DMA_CMA
static typeof(dma_contiguous_default_area) *p_cma_area;
#else
static struct cma **p_cma_area;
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
	p_alloc_contig = (void *)lookup(BH_ALLOC_CONTIG_SYM_PRIMARY);
	if (!p_alloc_contig)
		p_alloc_contig = (void *)lookup(BH_ALLOC_CONTIG_SYM_FALLBACK);
	p_cma_alloc = (void *)lookup("cma_alloc");
	p_cma_release = (void *)lookup("cma_release");
	p_cma_area = (void *)lookup("dma_contiguous_default_area");
	return 0;
}

static struct cma *cma_area(void)
{
	return p_cma_area && p_cma_alloc && p_cma_release ? READ_ONCE(*p_cma_area) : NULL;
}

static void zero_chunk(void *va, u64 size)
{
	u64 off;

	for (off = 0; off < size; off += SZ_2M) {
		memset((u8 *)va + off, 0, min_t(u64, SZ_2M, size - off));
		cond_resched();
	}
}

static int add_chunk(u64 pa, u64 size, void *va, enum bh_kind kind, int parent)
{
	int i;

	if (nchunks >= BH_MAX_POOL_CHUNKS)
		return -ENOSPC;
	/* keep chunks sorted by physical address */
	for (i = nchunks; i > 0 && pool_chunks[i - 1].pa > pa; i--)
		pool_chunks[i] = pool_chunks[i - 1];
	pool_chunks[i] = (struct bh_pool_chunk){
		.pa = pa,
		.size = size,
		.va = va,
		.kind = kind,
		.parent = parent,
		.owner = -1,
	};
	nchunks++;
	return 0;
}

/* Split chunk idx so [pa, pa + take) stays at idx and [pa + take, pa + size) becomes idx + 1. */
static int split_chunk_locked(int idx, u64 take)
{
	struct bh_pool_chunk *c = &pool_chunks[idx];
	int i;

	if (take >= c->size)
		return 0;
	if (nchunks >= BH_MAX_POOL_CHUNKS)
		return -ENOSPC;
	for (i = nchunks; i > idx + 1; i--)
		pool_chunks[i] = pool_chunks[i - 1];
	pool_chunks[idx + 1] = (struct bh_pool_chunk){
		.pa = c->pa + take,
		.size = c->size - take,
		.va = (u8 *)c->va + take,
		.kind = c->kind,
		.parent = c->parent,
		.owner = c->owner,
	};
	c->size = take;
	nchunks++;
	return 0;
}

static void coalesce_free_locked(void)
{
	int i = 0;

	while (i + 1 < nchunks) {
		struct bh_pool_chunk *a = &pool_chunks[i];
		struct bh_pool_chunk *b = &pool_chunks[i + 1];

		if (a->owner == -1 && b->owner == -1 && a->parent == b->parent && a->pa + a->size == b->pa) {
			a->size += b->size;
			memmove(&pool_chunks[i + 1], &pool_chunks[i + 2],
				(size_t)(nchunks - i - 2) * sizeof(pool_chunks[0]));
			nchunks--;
		} else {
			i++;
		}
	}
}

static int claim(u64 pa, u64 size)
{
	struct bh_pool_backing *r = &pool_backings[nbackings];
	int err;

	if (nbackings == BH_MAX_POOL_RANGES)
		return -ENOSPC;
	if (!size || ((pa | size) & (SZ_2M - 1))) {
		bh_logf(NULL, "carve-out %#llx+%#llx must be 2 MiB aligned", pa, size);
		return -EINVAL;
	}
	if (region_intersects(pa, size, IORESOURCE_SYSTEM_RAM, IORES_DESC_NONE) != REGION_DISJOINT) {
		bh_logf(NULL, "carve-out %#llx+%#llx overlaps Linux's RAM (reserve it with memmap=SIZE$BASE)", pa, size);
		return -EBUSY;
	}
	if (!request_mem_region(pa, size, BH_NAME)) {
		bh_logf(NULL, "carve-out %#llx+%#llx is in use", pa, size);
		return -EBUSY;
	}
	r->va = memremap(pa, size, MEMREMAP_WB);
	if (!r->va) {
		release_mem_region(pa, size);
		bh_logf(NULL, "carve-out %#llx+%#llx cannot be mapped", pa, size);
		return -ENOMEM;
	}
	r->pa = pa;
	r->size = size;
	r->kind = BH_CARVE;
	r->page = NULL;
	err = add_chunk(pa, size, r->va, BH_CARVE, nbackings);
	if (err) {
		memunmap(r->va);
		release_mem_region(pa, size);
		return err;
	}
	nbackings++;
	bh_logf(NULL, "pool: carve-out %#llx-%#llx (%llu MiB)", pa, pa + size, size >> 20);
	return 0;
}

static void give_back(struct bh_pool_backing *r)
{
	switch (r->kind) {
	case BH_CARVE:
		memunmap(r->va);
		release_mem_region(r->pa, r->size);
		break;
	case BH_CMA:
		if (!p_cma_release(cma_area(), r->page, r->size >> PAGE_SHIFT))
			bh_logf(NULL, "ram %#llx+%#llx: cma_release refused it", r->pa, r->size);
		break;
	case BH_CONTIG:
		free_contig_range(page_to_pfn(r->page), r->size >> PAGE_SHIFT);
		break;
	}
}

static const char *unusable(u64 pa, u64 size)
{
	int i;

	if (pa < SZ_4G)
		return "below 4 GiB";
	for (i = 0; i < nbackings; i++)
		if (pool_backings[i].kind == BH_CARVE &&
		    (pa == pool_backings[i].pa + pool_backings[i].size || pa + size == pool_backings[i].pa))
			return "next to a carve-out";
	return NULL;
}

#define BH_MAX_HELD 16
static struct bh_pool_backing held[BH_MAX_HELD];
static int nheld;

static void hold(struct page *page, u64 size, enum bh_kind kind)
{
	struct bh_pool_backing r = { .pa = page_to_phys(page), .size = size, .kind = kind, .page = page };

	if (nheld < BH_MAX_HELD)
		held[nheld++] = r;
	else
		give_back(&r);
}

static int take_piece(u64 size)
{
	unsigned long count = size >> PAGE_SHIFT;
	struct bh_pool_backing *r = &pool_backings[nbackings];
	struct cma *cma = cma_area();
	const char *why;
	int err;

	if (nbackings == BH_MAX_POOL_RANGES)
		return -ENOSPC;
	r->page = NULL;
	if (cma) {
		r->page = p_cma_alloc(cma, count, get_order(SZ_2M), true);
		why = r->page ? unusable(page_to_phys(r->page), size) : NULL;
		if (why) {
			bh_logf(NULL, "ram %#llx+%#llx from the CMA area is %s: not used (place the area with cma=SIZE@BASE-END)",
				(u64)page_to_phys(r->page), size, why);
			hold(r->page, size, BH_CMA);
			r->page = NULL;
		}
		r->kind = BH_CMA;
	}
	if (!r->page && p_alloc_contig && is_power_of_2(count)) {
		r->page = p_alloc_contig(count, GFP_KERNEL | __GFP_NOWARN, numa_node_id(), NULL);
		why = r->page ? unusable(page_to_phys(r->page), size) : NULL;
		if (why) {
			bh_logf(NULL, "ram %#llx+%#llx from alloc_contig_pages is %s: not used",
				(u64)page_to_phys(r->page), size, why);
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
	zero_chunk(r->va, size);
	err = add_chunk(r->pa, size, r->va, r->kind, nbackings);
	if (err) {
		give_back(r);
		return err;
	}
	nbackings++;
	bh_logf(NULL, "pool: ram %#llx-%#llx (%llu MiB) from %s", r->pa, r->pa + size, size >> 20,
		r->kind == BH_CMA ? "the CMA area" : "alloc_contig_pages");
	return 0;
}

static int take_ram(u64 total)
{
	u64 left = ALIGN(total, SZ_2M), piece = left;
	int err;

	if (cpu_feature_enabled(X86_FEATURE_IBT)) {
		bh_log(NULL, "ram=: needs ibt=off on the Linux command line");
		return -EOPNOTSUPP;
	}
	err = resolve();
	if (err) {
		bh_logf(NULL, "ram=: kallsyms_lookup_name not found (%d)", err);
		return err;
	}
	if (!cma_area() && !p_alloc_contig) {
		bh_log(NULL, "ram=: neither a CMA area nor alloc_contig_pages is available");
		return -ENOENT;
	}
	bh_logf(NULL, "pool: ram=%llu MiB, %s", left >> 20, cma_area() ? "from the CMA area first" :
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
		bh_logf(NULL, "ram=: %llu of %llu MiB not available (%s)", left >> 20, ALIGN(total, SZ_2M) >> 20,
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
			bh_logf(NULL, "ram=%s: not a size (e.g. 4G) that Linux has", ram);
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
	mutex_lock(&pool_lock);
	nchunks = 0;
	while (nbackings)
		give_back(&pool_backings[--nbackings]);
	mutex_unlock(&pool_lock);
}

static void bh_pool_free_locked(struct bh_instance *inst)
{
	int i;

	for (i = 0; i < nchunks; i++)
		if (pool_chunks[i].owner == (int)inst->id)
			pool_chunks[i].owner = -1;
	coalesce_free_locked();
	inst->nmem = 0;
	inst->low_pa = 0;
	inst->low_size = 0;
	inst->total_ram = 0;
}

/*
 * Allocate RAM for inst:
 * - low_bytes: <4 GiB kernel range (0 = BH_DEFAULT_LOW 256 MiB; min BH_MIN_LOW 128 MiB; 2 MiB aligned).
 * - ram_bytes: total RAM including low_bytes (0 = take all remaining free high RAM; if >0, must be >= low_bytes).
 */
int bh_pool_alloc(struct bh_instance *inst, u64 low_bytes, u64 ram_bytes)
{
	u64 want_low = low_bytes ? ALIGN(low_bytes, SZ_2M) : BH_DEFAULT_LOW;
	u64 want_high;
	bool take_all_high = (ram_bytes == 0);
	int i, low_idx = -1, err = 0;

	if (want_low < BH_MIN_LOW || want_low > SZ_2G)
		return -EINVAL;
	if (!take_all_high) {
		ram_bytes = ALIGN(ram_bytes, SZ_2M);
		if (ram_bytes < want_low)
			return -EINVAL;
		want_high = ram_bytes - want_low;
	} else {
		want_high = U64_MAX;
	}

	mutex_lock(&pool_lock);
	/* 1. Claim the <4 GiB low range (must come from a carve-out below 4 GiB). */
	for (i = 0; i < nchunks; i++) {
		struct bh_pool_chunk *c = &pool_chunks[i];

		if (c->owner != -1 || c->kind != BH_CARVE)
			continue;
		if (c->pa + want_low <= SZ_4G && c->size >= want_low) {
			low_idx = i;
			break;
		}
	}
	if (low_idx < 0) {
		mutex_unlock(&pool_lock);
		bh_logf(inst, "pool: no free %llu MiB <4 GiB carve-out available", want_low >> 20);
		return -ENOMEM;
	}
	err = split_chunk_locked(low_idx, want_low);
	if (err) {
		mutex_unlock(&pool_lock);
		return err;
	}
	pool_chunks[low_idx].owner = (int)inst->id;
	inst->mem[0] = (struct bh_inst_range){
		.pa = pool_chunks[low_idx].pa,
		.size = pool_chunks[low_idx].size,
		.va = pool_chunks[low_idx].va,
		.kind = pool_chunks[low_idx].kind,
	};
	inst->nmem = 1;
	inst->low_pa = pool_chunks[low_idx].pa;
	inst->low_size = pool_chunks[low_idx].size;
	inst->total_ram = pool_chunks[low_idx].size;

	/* 2. Claim high (>=4 GiB) RAM chunks first so <4 GiB carve-outs remain for other instances' kernels. */
	for (i = 0; i < nchunks && want_high > 0; i++) {
		struct bh_pool_chunk *c = &pool_chunks[i];
		u64 take;

		if (c->owner != -1 || c->pa < SZ_4G)
			continue;
		if (inst->nmem >= BH_INST_MAX_RANGES) {
			if (!take_all_high)
				err = -ENOSPC;
			break;
		}
		take = take_all_high ? c->size : min(c->size, want_high);
		err = split_chunk_locked(i, take);
		if (err)
			break;
		c = &pool_chunks[i];
		c->owner = (int)inst->id;
		inst->mem[inst->nmem++] = (struct bh_inst_range){
			.pa = c->pa,
			.size = c->size,
			.va = c->va,
			.kind = c->kind,
		};
		inst->total_ram += c->size;
		if (!take_all_high)
			want_high -= c->size;
	}

	/* 3. Claim remaining <4 GiB carve-out chunks if still needed (or for single-instance full-pool mode). */
	if (!err && want_high > 0) {
		for (i = 0; i < nchunks && want_high > 0; i++) {
			struct bh_pool_chunk *c = &pool_chunks[i];
			u64 take;

			if (c->owner != -1 || c->pa >= SZ_4G)
				continue;
			if (inst->nmem >= BH_INST_MAX_RANGES) {
				if (!take_all_high)
					err = -ENOSPC;
				break;
			}
			take = take_all_high ? c->size : min(c->size, want_high);
			err = split_chunk_locked(i, take);
			if (err)
				break;
			c = &pool_chunks[i];
			c->owner = (int)inst->id;
			inst->mem[inst->nmem++] = (struct bh_inst_range){
				.pa = c->pa,
				.size = c->size,
				.va = c->va,
				.kind = c->kind,
			};
			inst->total_ram += c->size;
			if (!take_all_high)
				want_high -= c->size;
		}
	}

	if (!err && !take_all_high && want_high > 0) {
		bh_logf(inst, "pool: insufficient free RAM (%llu MiB short of %llu MiB requested)",
			want_high >> 20, ram_bytes >> 20);
		err = -ENOMEM;
	}
	if (err) {
		bh_pool_free_locked(inst);
		mutex_unlock(&pool_lock);
		return err;
	}
	mutex_unlock(&pool_lock);

	/* Zero every allocated range outside pool_lock so no prior instance's memory can ever leak. */
	for (i = 0; i < inst->nmem; i++) {
		zero_chunk(inst->mem[i].va, inst->mem[i].size);
		bh_logf(inst, "mem[%d]: %#llx-%#llx (%llu MiB)", i, inst->mem[i].pa,
			inst->mem[i].pa + inst->mem[i].size, inst->mem[i].size >> 20);
	}
	return 0;
}

void bh_pool_free(struct bh_instance *inst)
{
	if (!inst)
		return;
	mutex_lock(&pool_lock);
	bh_pool_free_locked(inst);
	mutex_unlock(&pool_lock);
}

void bh_pool_info(u64 *total_low, u64 *free_low, u64 *total_high, u64 *free_high)
{
	u64 tl = 0, fl = 0, th = 0, fh = 0;
	int i;

	mutex_lock(&pool_lock);
	for (i = 0; i < nchunks; i++) {
		struct bh_pool_chunk *c = &pool_chunks[i];

		if (c->pa + c->size <= SZ_4G) {
			tl += c->size;
			if (c->owner == -1)
				fl += c->size;
		} else {
			th += c->size;
			if (c->owner == -1)
				fh += c->size;
		}
	}
	mutex_unlock(&pool_lock);
	if (total_low)
		*total_low = tl;
	if (free_low)
		*free_low = fl;
	if (total_high)
		*total_high = th;
	if (free_high)
		*free_high = fh;
}

int bh_mem_ranges(struct bh_instance *inst, struct bh_mem_range *r, int max)
{
	int i;

	if (!inst)
		return 0;
	for (i = 0; i < inst->nmem && i < max; i++) {
		r[i].pa = inst->mem[i].pa;
		r[i].size = inst->mem[i].size;
	}
	return inst->nmem;
}
EXPORT_SYMBOL(bh_mem_ranges);

static bool pieces_cover(const struct bh_instance *inst, u64 from, u64 to)
{
	int i;

	while (from < to) {
		for (i = 0; i < inst->nmem; i++)
			if (inst->mem[i].kind != BH_CARVE && inst->mem[i].pa == from)
				break;
		if (i == inst->nmem)
			return false;
		from += inst->mem[i].size;
	}
	return true;
}

void *bh_phys(struct bh_instance *inst, bh_u64 pa, bh_u64 len)
{
	int i;

	if (!inst || pa + len < pa)
		return NULL;
	for (i = 0; i < inst->nmem; i++)
		if (pa >= inst->mem[i].pa && pa + len <= inst->mem[i].pa + inst->mem[i].size)
			return (u8 *)inst->mem[i].va + (pa - inst->mem[i].pa);
	for (i = 0; i < inst->nmem; i++)
		if (inst->mem[i].kind != BH_CARVE && pa >= inst->mem[i].pa &&
		    pa < inst->mem[i].pa + inst->mem[i].size &&
		    pieces_cover(inst, inst->mem[i].pa + inst->mem[i].size, pa + len))
			return (u8 *)inst->mem[i].va + (pa - inst->mem[i].pa);
	return NULL;
}
EXPORT_SYMBOL(bh_phys);
