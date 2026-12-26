// SPDX-License-Identifier: APSL-2.0
/*
 * The boot environment a booter gives x86_64 XNU: boot_args, EFI memory map, flattened device tree, shared Beringia
 * block, and bootstrap page tables for vstart (per-instance struct ldr, ADR 0019).
 */
#include <linux/string.h>
#include <linux/errno.h>
#include <linux/kernel.h>
#include <linux/crc32.h>
#include <linux/slab.h>
#include "loader.h"
#include "xnu_boot.h"

#define PTE_P   (1ULL << 0)
#define PTE_W   (1ULL << 1)
#define PTE_PS  (1ULL << 7)
#define GiB     (1ULL << 30)
#define RAMDISK_HEADROOM (32U << 20)
/*
 * Stock XNU's bootstrap page tables (Idle_PTs_init) map up to NKPT * 2 MiB = 500 * 2 MiB = 1000 MiB.
 * Hosted patch 0065 expands NKPT to 2048 (4096 MiB) so multiple dynamic instances can place their <4 GiB
 * kernel ranges anywhere below 4 GiB (ADR 0019).
 */
#define KPT_REACH_STOCK    (500ULL * (2ULL << 20))
#define KPT_REACH_EXPANDED (2048ULL * (2ULL << 20))
#define BOOT_TABLES        (16ULL << 20)

/* ---- device tree ---- */

struct dt_builder {
	u8 *base, *p, *end;
};

static void *dt_put(struct dt_builder *b, u32 len)
{
	void *r = b->p;

	if (b->p + len > b->end)
		return NULL;
	memset(b->p, 0, len);
	b->p += len;
	return r;
}

static struct xnu_dt_node *dt_node(struct dt_builder *b, u32 nprops, u32 nchildren)
{
	struct xnu_dt_node *n = dt_put(b, sizeof(*n));

	if (n) {
		n->nProperties = nprops;
		n->nChildren = nchildren;
	}
	return n;
}

static void dt_prop(struct dt_builder *b, const char *name, const void *val, u32 len)
{
	struct xnu_dt_prop *p = dt_put(b, sizeof(*p));
	void *v;

	if (!p)
		return;
	strscpy(p->name, name, sizeof(p->name));
	p->length = len;
	v = dt_put(b, (len + 3) & ~3U);
	if (v && len)
		memcpy(v, val, len);
}

static void dt_str(struct dt_builder *b, const char *name, const char *s)
{
	dt_prop(b, name, s, strlen(s) + 1);
}

static void dt_u64(struct dt_builder *b, const char *name, u64 v)
{
	dt_prop(b, name, &v, sizeof(v));
}

static void dt_u32(struct dt_builder *b, const char *name, u32 v)
{
	dt_prop(b, name, &v, sizeof(v));
}

static u8 *dt_debug_walk(struct ldr *l, u8 *p, int depth)
{
	u32 np = *(u32 *)p, nc = *(u32 *)(p + 4), i, len;
	u8 *q = p + 8;
	char name[33] = { 0 };

	for (i = 0; i < np; i++) {
		len = *(u32 *)(q + 32);
		if (i == 0)
			memcpy(name, q + 36, len < 32 ? len : 32);
		q += 36 + ((len + 3) & ~3U);
	}
	bh_logf(l->inst, "xnu: DT %*s '%s' (%u children)", depth * 2, "", name, nc);
	for (i = 0; i < nc; i++)
		q = dt_debug_walk(l, q, depth + 1);
	return q;
}

/* ---- NVRAM bank ---- */

#define DT_ROOM    32768
#define NVRAM_BANK 16384

struct nv3_store {
	u32 name, size, generation;
	u8 state, flags, version, reserved1;
	u32 system_size, common_size;
};

struct nv3_var {
	u16 start_id;
	u8 state, reserved;
	u32 attributes, name_size, data_size;
	u8 guid[16];
	u32 crc;
};

static const u8 secure_boot[16] = {	/* 94B73556-2197-4702-82A8-3E1337DAFBFB */
	0x94, 0xb7, 0x35, 0x56, 0x21, 0x97, 0x47, 0x02, 0x82, 0xa8, 0x3e, 0x13, 0x37, 0xda, 0xfb, 0xfb,
};
static const u8 apple_common[16] = {	/* 7C436110-AB2A-4BBB-A880-FE41995C9F82: what `nvram NAME` reads and writes */
	0x7c, 0x43, 0x61, 0x10, 0xab, 0x2a, 0x4b, 0xbb, 0xa8, 0x80, 0xfe, 0x41, 0x99, 0x5c, 0x9f, 0x82,
};

static u32 nvram_var(u8 *bank, u32 off, const u8 *guid, const char *name, const void *val, u32 len)
{
	struct nv3_var *v = (struct nv3_var *)(bank + off);
	u32 nlen = strlen(name) + 1;

	if (off + sizeof(*v) + nlen + len > NVRAM_BANK)
		return off;
	v->start_id = 0x55aa;
	v->state = 0x7f;
	v->name_size = nlen;
	v->data_size = len;
	memcpy(v->guid, guid, sizeof(v->guid));
	v->crc = crc32_le(~0U, val, len) ^ ~0U;
	memcpy(v + 1, name, nlen);
	memcpy((u8 *)(v + 1) + nlen, val, len);
	return off + sizeof(*v) + nlen + len;
}

static void build_nvram(u8 *bank, const u8 *machine)
{
	struct nv3_store *h = (struct nv3_store *)bank;
	u32 off = sizeof(*h), chip = 0x8012, board = 0xf0, domain = 1, epoch = 1;
	u8 yes = 1;
	u64 ecid;

	BUILD_BUG_ON(sizeof(struct nv3_store) != 24 || sizeof(struct nv3_var) != 36);
	memset(bank, 0, NVRAM_BANK);
	h->name = 0x4e565633;
	h->size = NVRAM_BANK;
	h->generation = 1;
	h->version = 1;
	h->common_size = NVRAM_BANK;
	memcpy(&ecid, machine, sizeof(ecid));
	off = nvram_var(bank, off, secure_boot, "ApChipID", &chip, sizeof(chip));
	off = nvram_var(bank, off, secure_boot, "ApBoardID", &board, sizeof(board));
	off = nvram_var(bank, off, secure_boot, "ApSecurityDomain", &domain, sizeof(domain));
	off = nvram_var(bank, off, secure_boot, "ApECID", &ecid, sizeof(ecid));
	off = nvram_var(bank, off, secure_boot, "CertificateEpoch", &epoch, sizeof(epoch));
	off = nvram_var(bank, off, secure_boot, "ApProductionStatus", &yes, sizeof(yes));
	off = nvram_var(bank, off, secure_boot, "ApSecurityMode", &yes, sizeof(yes));
	off = nvram_var(bank, off, secure_boot, "EffectiveProductionStatus", &yes, sizeof(yes));
	off = nvram_var(bank, off, secure_boot, "EffectiveSecurityMode", &yes, sizeof(yes));
	off = nvram_var(bank, off, apple_common, "lca_has_keyboard", "1", 1);
	nvram_var(bank, off, apple_common, "lca_has_mouse", "1", 1);
}

static const u8 base_system_id[16] = {
	0xb5, 0xc4, 0x7f, 0x0e, 0x2d, 0x51, 0x4b, 0x5e,
	0x9e, 0x7c, 0x5a, 0x7d, 0x3f, 0x90, 0xc8, 0x26,
};

static u64 build_dt(struct ldr *l, u8 *base, u64 room, const char *cmdline)
{
	struct dt_builder b = { base, base, base + room };
	u8 *nvram_bank;
	u8 sys_id[16];

	nvram_bank = kmalloc(NVRAM_BANK, GFP_KERNEL);
	if (!nvram_bank)
		return 0;
	memcpy(sys_id, base_system_id, sizeof(sys_id));
	/* Instance 0 keeps base_system_id unchanged; instances 1..63 get distinct platform UUIDs. */
	sys_id[15] ^= (u8)bh_inst_id(l->inst);

	dt_node(&b, 6, l->fb_size ? 5 : 4);
	dt_str(&b, "name", "device-tree");
	dt_str(&b, "compatible", "Beringia1,1");
	/* Advertise Apple's Intel VMM identity ("x86_64" + kern.hv_vmm_present=1 -> "VMM-x86_64") so macOS's
	 * SUCoreDevice / softwareupdated natively discovers and personalizes Apple macOS Tahoe 26.x updates
	 * using x86legacyap (no T2/BridgeOS required), while compatible="Beringia1,1" keeps BeringiaPlatform matched. */
	dt_str(&b, "model", "x86_64");
	dt_str(&b, "board-id", "VMM-x86_64");
	dt_u32(&b, "#address-cells", 2);
	dt_u32(&b, "#size-cells", 1);
	{
		u8 seed[64];
		u32 chosen_props = 7;
		bool loaded_nvram = false;
		char rd_uuid[64];
		const char *rd_arg;

		rd_uuid[0] = '\0';
		if (l->ota_ramdisk && cmdline) {
			rd_arg = strstr(cmdline, "beringia_rd_uuid=");
			if (rd_arg) {
				size_t j = 0;

				rd_arg += strlen("beringia_rd_uuid=");
				while (j < sizeof(rd_uuid) - 1 && rd_arg[j] && rd_arg[j] != ' ') {
					char c = rd_arg[j];
					rd_uuid[j++] = (c >= 'a' && c <= 'z') ? (char)(c - 'a' + 'A') : c;
				}
				rd_uuid[j] = '\0';
			}
		}

		bh_random(seed, sizeof(seed));
		if (l->nvram_file) {
			long r = bh_file_rw(l->nvram_file, 0, nvram_bank, NVRAM_BANK, 0);
			struct nv3_store *h = (struct nv3_store *)nvram_bank;

			if (r == NVRAM_BANK && h->name == 0x4e565633 && h->size == NVRAM_BANK) {
				loaded_nvram = true;
				bh_logf(l->inst, "xnu: loaded persistent NVRAM bank (gen %u)", h->generation);
			}
		}
		if (!loaded_nvram) {
			build_nvram(nvram_bank, sys_id);
			if (l->nvram_file) {
				bh_file_rw(l->nvram_file, 1, nvram_bank, NVRAM_BANK, 0);
				bh_file_sync(l->nvram_file);
			}
		}
		if (l->boot_uuid[0])
			chosen_props += l->ota_ramdisk ? 1 : 2;
		if (rd_uuid[0])
			chosen_props += 1;
		if (l->have_root_hash)
			chosen_props += 2;
		if (l->ota_ramdisk)
			chosen_props += l->ramdisk_size ? 2 : 1;
		dt_node(&b, chosen_props, 1);
		dt_str(&b, "name", "chosen");
		dt_prop(&b, "random-seed", seed, sizeof(seed));
		dt_u32(&b, "nvram-bank-size", NVRAM_BANK);
		dt_u32(&b, "nvram-bank-count", 2);
		dt_u32(&b, "nvram-current-bank", 0);
		dt_u32(&b, "nvram-raw", 0);
		dt_prop(&b, "nvram-proxy-data", nvram_bank, NVRAM_BANK);
		if (rd_uuid[0]) {
			char rm[256];

			/*
			 * Mount BeringiaRamDisk's APFS volume as / via /chosen/root-matching so /chosen/boot-uuid
			 * remains free to carry the target macOS disk's Root UUID for Apple's patchd/ramrod.
			 */
			snprintf(rm, sizeof(rm),
				"<dict><key>IOProviderClass</key><string>IOMedia</string>"
				"<key>IOPropertyMatch</key><dict><key>UUID</key><string>%s</string></dict></dict>",
				rd_uuid);
			dt_str(&b, "root-matching", rm);
		}
		if (l->boot_uuid[0]) {
			dt_str(&b, "boot-uuid", l->boot_uuid);
			if (!l->ota_ramdisk)
				dt_str(&b, "apfs-preboot-uuid", l->boot_uuid);
		}
		if (l->have_root_hash) {
			static const char hex[] = "0123456789ABCDEF";
			char snap_name[20 + 64 + 1];
			int i;

			memcpy(snap_name, "com.apple.os.update-", 20);
			for (i = 0; i < 32; i++) {
				snap_name[20 + i * 2] = hex[(l->root_hash[i] >> 4) & 0xf];
				snap_name[20 + i * 2 + 1] = hex[l->root_hash[i] & 0xf];
			}
			snap_name[84] = '\0';
			dt_prop(&b, "ar-root-hash", l->root_hash, sizeof(l->root_hash));
			dt_str(&b, "root-snapshot-name", snap_name);
		}
		if (l->ota_ramdisk) {
			dt_u32(&b, "beringia-ota-ramdisk", 1);
			if (l->ramdisk_size) {
				u64 rdrange[2] = { l->ramdisk_pa, l->ramdisk_size };

				dt_prop(&b, "beringia-ramdisk", rdrange, sizeof(rdrange));
			}
		}
		{
			/*
			 * Store DeviceTree as 64-bit {pa, len} (16 bytes): Apple's IODeviceTreeAlloc() on x86_64
			 * checks `propSize == 2 * sizeof(uint32_t)` (8 bytes) and then dereferences 16 bytes via
			 * `vm_offset_t *dtMap`, reading the adjacent "TrustCache" property name as a 1.93 GiB
			 * length (0x73757254) and panicking in ml_static_mfree(). Passing 16 bytes avoids that
			 * OOB free and keeps SecureDT intact until load_static_trust_cache() runs.
			 */
			u64 dtmap[2];

			dt_node(&b, l->trust_cache_size ? 3 : 2, 0);
			dt_str(&b, "name", "memory-map");
			dtmap[0] = l->dt_pa;
			dtmap[1] = DT_ROOM;
			dt_prop(&b, "DeviceTree", dtmap, sizeof(dtmap));
			if (l->trust_cache_size) {
				u64 tcrange[2] = { l->trust_cache_pa, l->trust_cache_size };

				dt_prop(&b, "TrustCache", tcrange, sizeof(tcrange));
			}
		}
	}
	{
		dt_node(&b, 1, 1);
		dt_str(&b, "name", "efi");
		{
			dt_node(&b, l->have_osk ? 5 : 4, 0);
			dt_str(&b, "name", "platform");
			dt_u64(&b, "FSBFrequency", bh_tsc_hz());
			dt_u64(&b, "ARTFrequency", 0);
			dt_prop(&b, "system-id", sys_id, sizeof(sys_id));
			if (l->have_osk)
				dt_prop(&b, "beringia-osk", l->osk, sizeof(l->osk));
		}
	}
	{
		dt_node(&b, 2, 0);
		dt_str(&b, "name", "options");
		dt_str(&b, "boot-args", "");
	}
	{
		/* Minimal /rom@0 node so macOS distribution scripts querying IODeviceTree:/rom@0.version succeed. */
		u32 rom_reg[3] = { 0, 0, 0 };

		dt_node(&b, 4, 0);
		dt_str(&b, "name", "rom");
		dt_prop(&b, "reg", rom_reg, sizeof(rom_reg));
		dt_str(&b, "version", "2020.0.0.0.0");
		dt_str(&b, "release-date", "01/01/2026");
	}
	if (l->fb_size) {
		u32 reg[3] = { (u32)(l->fb_pa >> 32), (u32)l->fb_pa, (u32)l->fb_size };

		dt_node(&b, 5, 0);
		dt_str(&b, "name", "display");
		dt_str(&b, "compatible", "beringia,framebuffer");
		dt_str(&b, "device_type", "display");
		dt_prop(&b, "reg", reg, sizeof(reg));
		dt_prop(&b, "AAPL,boot-display", NULL, 0);
	}
	kfree(nvram_bank);
	return (u64)(b.p - b.base);
}

static int reserve_fb(struct ldr *l)
{
	u64 size, boot_size, min_dynamic = 34ULL << 20, top = l->low.pa + l->low.size, j;
	u32 *px;
	int i;

	if (!l->fb_width)
		return 0;
	l->fb_stride = l->fb_width * 4;
	boot_size = ((u64)l->fb_stride * l->fb_height + (2ULL << 20) - 1) & ~((2ULL << 20) - 1);
	/* Reserve at least 34 MiB (covers up to 3840x2160x4) when low carve-out has ample room so
	 * BeringiaFramebuffer.kext can switch display modes dynamically without reallocating VRAM. */
	size = (boot_size < min_dynamic && min_dynamic <= l->low.size / 4) ? min_dynamic : boot_size;
	if (size > l->low.size / 4 || top - size < l->physfree) {
		size = boot_size;
	}
	if (size > l->low.size / 4 || top - size < l->physfree) {
		bh_logf(l->inst, "xnu: no room for a %ux%u framebuffer in the low carve-out", l->fb_width, l->fb_height);
		return -ENOSPC;
	}
	px = bh_phys(l->inst, top - size, size);
	if (!px)
		return -EFAULT;
	for (i = 0; i < l->nranges; i++)
		if (l->ranges[i].pa == l->low.pa)
			l->ranges[i].size -= size;
	l->low.size -= size;
	l->fb_pa = top - size;
	l->fb_size = size;
	for (j = 0; j < size / 4; j++)
		px[j] = 0x00303030;
	bh_logf(l->inst, "xnu: framebuffer %ux%u at PA %#llx (%llu KiB)", l->fb_width, l->fb_height,
		l->fb_pa, size >> 10);
	return 0;
}

static int build_page_tables(struct ldr *l, u64 pa)
{
	u64 *pml4 = bh_phys(l->inst, pa, 3 * 4096), *id, *k;
	bh_u64 *linux_pdpt;
	int i;

	if (!pml4)
		return -ENOMEM;
	linux_pdpt = kmalloc(512 * sizeof(*linux_pdpt), GFP_KERNEL);
	if (!linux_pdpt)
		return -ENOMEM;
	id = pml4 + 512;
	k = pml4 + 1024;
	memset(pml4, 0, 3 * 4096);
	pml4[0] = (pa + 4096) | PTE_P | PTE_W;
	pml4[511] = (pa + 8192) | PTE_P | PTE_W;
	for (i = 0; i < 4; i++) {
		id[i] = (i * GiB) | PTE_P | PTE_W | PTE_PS;
		k[i] = (i * GiB) | PTE_P | PTE_W | PTE_PS;
	}
	bh_linux_pdpt(linux_pdpt);
	k[510] = linux_pdpt[510];
	k[511] = linux_pdpt[511];
	kfree(linux_pdpt);
	return 0;
}

static int fill_shared(struct ldr *l)
{
	bh_u64 *linux_pdpt;
	unsigned char used[512];
	u64 *hook = ldr_kva(l, l->sym_hook, 8), top = 0;
	int i, dbl = 0, ceil_idx = 444;

	l->shared = ldr_kva(l, l->sym_shared, sizeof(*l->shared));
	if (!l->shared || !hook)
		return -EFAULT;
	linux_pdpt = kmalloc(512 * sizeof(*linux_pdpt), GFP_KERNEL);
	if (!linux_pdpt)
		return -ENOMEM;
	memset(l->shared, 0, sizeof(*l->shared));
	bh_pml4_used(used);
	if (used[509]) {
		kfree(linux_pdpt);
		bh_log(l->inst, "xnu: PML4 slot 509 is in use by Linux");
		return -EBUSY;
	}
	for (i = 507; i >= 256 && !dbl; i--)
		if (!used[i])
			dbl = i;
	bh_linux_pdpt(linux_pdpt);
	for (i = 4; i < 510; i++) {
		if (linux_pdpt[i] & PTE_P) {
			ceil_idx = min(ceil_idx, i);
			break;
		}
	}
	for (i = 0; i < l->nranges; i++)
		top = max(top, l->ranges[i].pa + l->ranges[i].size);
	l->shared->abi_version = BERINGIA_ABI_VERSION;
	l->shared->ncpus = l->ncpus;
	l->shared->tsc_hz = bh_tsc_hz();
	l->shared->linux_pdpt_510 = linux_pdpt[510];
	l->shared->linux_pdpt_511 = linux_pdpt[511];
	l->shared->physmap_pml4 = 509;
	l->shared->dblmap_pml4 = dbl;
	l->shared->kva_ceiling = 0xffffff8000000000ULL + ((u64)ceil_idx << 30);
	l->shared->phys_top = top;
	for (i = 0; i < BERINGIA_MAX_CPUS; i++)
		l->shared->cpu[i].apic_id = i;
	*hook = bh_hostcall_entry();
	kfree(linux_pdpt);
	bh_logf(l->inst, "xnu: physmap slot 509, double-map slot %d, kernel VA below %#llx, RAM top %#llx",
		dbl, l->shared->kva_ceiling, top);
	return 0;
}

static int load_trust_cache(struct ldr *l)
{
	u64 size, aligned, pa, off;
	void *f;
	u8 *dst;

	if (!l->trust_cache_path)
		return 0;
	f = bh_file_open(l->trust_cache_path, 0, &size);
	if (!f) {
		bh_logf(l->inst, "xnu: cannot open trust cache %s", l->trust_cache_path);
		return -ENOENT;
	}
	if (size < 8 || size > (1ULL << 20)) {
		bh_logf(l->inst, "xnu: trust cache %s size %llu out of range (8..1MiB)", l->trust_cache_path, size);
		bh_file_close(f);
		return -EINVAL;
	}
	pa = (l->physfree + 4095) & ~4095ULL;
	aligned = (size + 4095) & ~4095ULL;
	if (pa + aligned > l->low.pa + l->low.size) {
		bh_file_close(f);
		return -ENOSPC;
	}
	dst = bh_phys(l->inst, pa, aligned);
	if (!dst) {
		bh_file_close(f);
		return -ENOSPC;
	}
	memset(dst, 0, aligned);
	for (off = 0; off < size;) {
		long r = bh_file_rw(f, 0, dst + off, size - off, off);

		if (r <= 0) {
			bh_file_close(f);
			return r < 0 ? r : -EIO;
		}
		off += r;
	}
	bh_file_close(f);
	l->trust_cache_pa = pa;
	l->trust_cache_size = size;
	l->physfree = pa + aligned;
	bh_logf(l->inst, "xnu: static trust cache %s at PA %#llx (%llu bytes)",
		l->trust_cache_path, pa, size);
	return 0;
}

static int load_ramdisk(struct ldr *l)
{
	u64 size, off, pa;
	void *f;
	u8 *dst;

	if (!l->ramdisk_path)
		return 0;
	f = bh_file_open(l->ramdisk_path, 0, &size);
	if (!f) {
		bh_logf(l->inst, "xnu: cannot open ramdisk %s", l->ramdisk_path);
		return -ENOENT;
	}
	if (!size || (size & 4095)) {
		bh_logf(l->inst, "xnu: ramdisk size %#llx is not a nonzero multiple of 4096", size);
		bh_file_close(f);
		return -EINVAL;
	}
	pa = (l->physfree + (2ULL << 20) - 1) & ~((2ULL << 20) - 1);
	if (size > l->low.pa + l->low.size || pa > l->low.pa + l->low.size - size ||
	    l->low.pa + l->low.size - (pa + size) < RAMDISK_HEADROOM) {
		bh_logf(l->inst, "xnu: ramdisk of %#llx bytes does not fit below %#llx with %u MiB to spare", size,
			l->low.pa + l->low.size, RAMDISK_HEADROOM >> 20);
		bh_file_close(f);
		return -ENOSPC;
	}
	dst = bh_phys(l->inst, pa, size);
	if (!dst) {
		bh_file_close(f);
		return -ENOSPC;
	}
	for (off = 0; off < size;) {
		long r = bh_file_rw(f, 0, dst + off, min_t(u64, size - off, 1 << 20), off);

		if (r <= 0) {
			bh_file_close(f);
			return r < 0 ? r : -EIO;
		}
		off += r;
	}
	bh_file_close(f);
	l->ramdisk_pa = pa;
	l->ramdisk_size = size;
	bh_logf(l->inst, "xnu: ramdisk %s at PA %#llx, %#llx bytes (memdev pmd0, root rd=md0)",
		l->ramdisk_path, pa, size);
	return 0;
}

int ldr_boot_build(struct ldr *l, const char *cmdline)
{
	struct xnu_boot_args *ba;
	struct xnu_efi_range *mm;
	u64 pa = (l->kend + 4095) & ~4095ULL, total = 0;
	int i, n = 0, err;

	l->boot_args_pa = pa;
	l->memmap_pa = pa + 4096;
	l->dt_pa = pa + 8192;
	l->pml4_pa = pa + 8192 + DT_ROOM;
	l->physfree = l->pml4_pa + 3 * 4096;
	ba = bh_phys(l->inst, l->boot_args_pa, 4096);
	mm = bh_phys(l->inst, l->memmap_pa, 4096);
	if (!ba || !mm || !bh_phys(l->inst, l->dt_pa, DT_ROOM) || l->physfree > l->low.pa + l->low.size)
		return -ENOSPC;
	err = reserve_fb(l);
	if (err)
		return err;
	err = load_trust_cache(l);
	if (err)
		return err;
	err = load_ramdisk(l);
	if (err)
		return err;

	memset(ba, 0, sizeof(*ba));
	memset(mm, 0, 4096);
	BUILD_BUG_ON(LDR_MAX_RANGES * sizeof(*mm) > 4096);
	for (i = 0; i < l->nranges; i++) {
		int j = n;

		while (j > 0 && mm[j - 1].PhysicalStart > l->ranges[i].pa) {
			mm[j] = mm[j - 1];
			j--;
		}
		memset(&mm[j], 0, sizeof(mm[j]));
		mm[j].Type = kEfiConventionalMemory;
		mm[j].PhysicalStart = l->ranges[i].pa;
		mm[j].NumberOfPages = l->ranges[i].size >> 12;
		total += l->ranges[i].size;
		n++;
	}
	l->dt_len = build_dt(l, bh_phys(l->inst, l->dt_pa, DT_ROOM), DT_ROOM, cmdline);
	if (!l->dt_len)
		return -ENOMEM;

	ba->Revision = kBootArgsRevision1;
	ba->Version = kBootArgsVersion2;
	ba->efiMode = kBootArgsEfiMode64;
	{
		size_t room = sizeof(ba->CommandLine), used = 0;
		int added = 0;

		if (l->ramdisk_size && !l->ota_ramdisk)
			added = snprintf(ba->CommandLine, room, "pmd0=%#llx.%#llx ", l->ramdisk_pa, l->ramdisk_size);
		if (added < 0 || (size_t)added >= room)
			return -E2BIG;
		used = added;
		added = snprintf(ba->CommandLine + used, room - used, "%s %s=%#llx", cmdline,
				 BERINGIA_HOSTCALL_BOOT_ARG, (unsigned long long)bh_hostcall_entry());
		if (added >= 0 && (size_t)added < room - used) {
			used += added;
			added = l->sym_call_away ? snprintf(ba->CommandLine + used, room - used, " %s=%#llx",
				BERINGIA_HOSTCALL_AWAY_BOOT_ARG, (unsigned long long)l->sym_call_away) : 0;
		}
		if (added >= 0 && (size_t)added < room - used) {
			used += added;
			added = snprintf(ba->CommandLine + used, room - used, "%s",
					 (l->ramdisk_size && !l->ota_ramdisk) ? " rd=md0" : "");
		}
		if (added < 0 || (size_t)added >= room - used) {
			bh_logf(l->inst, "xnu: boot-args too long (%zu bytes available)", room);
			return -E2BIG;
		}
	}
	ba->MemoryMap = l->memmap_pa;
	ba->MemoryMapSize = n * sizeof(*mm);
	ba->MemoryMapDescriptorSize = sizeof(*mm);
	ba->MemoryMapDescriptorVersion = 1;
	ba->deviceTreeP = l->dt_pa;
	ba->deviceTreeLength = l->dt_len;
	if (l->fb_size) {
		ba->Video.v_display = 1;
		ba->Video.v_rowBytes = l->fb_stride;
		ba->Video.v_width = l->fb_width;
		ba->Video.v_height = l->fb_height;
		ba->Video.v_depth = 32;
		ba->Video.v_baseAddr = l->fb_pa;
	}
	{
		u8 *base = bh_phys(l->inst, l->dt_pa, l->dt_len);

		bh_logf(l->inst, "xnu: DT debug: dt_pa=%#llx dt_len=%llu base=%p", l->dt_pa, l->dt_len, base);
		if (base)
			dt_debug_walk(l, base, 0);
	}
	ba->kaddr = l->kaddr;
	ba->ksize = (l->ramdisk_size ? l->ramdisk_pa + l->ramdisk_size : l->physfree) - l->kaddr;
	ba->kslide = l->slide;
	if ((u64)ba->kaddr + ba->ksize + BOOT_TABLES > KPT_REACH_EXPANDED) {
		bh_logf(l->inst, "xnu: kernel and boot data end at %#llx, beyond 4 GiB bootstrap page-table reach",
			(u64)ba->kaddr + ba->ksize);
		return -ERANGE;
	}
	if ((u64)ba->kaddr + ba->ksize + BOOT_TABLES > KPT_REACH_STOCK) {
		bh_logf(l->inst, "xnu: note: kernel ends at %#llx (> 1000 MiB stock NKPT; requires hosted NKPT expansion patch)",
			(u64)ba->kaddr + ba->ksize);
	}
	ba->PhysicalMemorySize = total;
	ba->FSBFrequency = bh_tsc_hz();
	ba->flags |= kBootArgsFlagCSRActiveConfig;
	if (l->ota_ramdisk)
		ba->flags |= kBootArgsFlagCSRBoot | kBootArgsFlagCSRConfigMode;
	/* Default csrActiveConfig = 0x86f (0x6f | CSR_ALLOW_UNAUTHENTICATED_ROOT=0x800, without 0x10 Apple Internal)
	 * unless overridden via BERINGIA_CSR_CONFIG:
	 * - Keeps 0x6f so WindowServer allows XnuCpuMetal.bundle under amfi_get_out_of_my_way=1;
	 * - Adds 0x800 so Sealed:Yes APFS volumes booted via root_to_xid snapshot mount cleanly without Apple IM4M;
	 * - Excludes 0x10 (CSR_ALLOW_APPLE_INTERNAL) so mobileassetd queries public gdmf.apple.com for Software Update. */
	ba->csrActiveConfig = l->have_csr ? l->csr_config : 0x86fu;
	ba->KC_hdrs_vaddr = 0;

	err = build_page_tables(l, l->pml4_pa);
	if (err)
		return err;
	err = fill_shared(l);
	if (err)
		return err;
	bh_logf(l->inst, "xnu: boot_args at %#llx, kaddr %#llx ksize %#x, %d memory ranges (%llu MiB), DT %llu bytes",
		l->boot_args_pa, l->kaddr, ba->ksize, n, total >> 20, l->dt_len);
	bh_logf(l->inst, "xnu: command line: %s", ba->CommandLine);
	return 0;
}
