// SPDX-License-Identifier: APSL-2.0
/*
 * beringia_xnu.ko: foreign-kernel loader for hosted x86_64 XNU (docs/architecture.md, ADR 0019).
 *
 * Loads once and registers struct bh_loader_ops with beringia_host.ko. Each hosted macOS instance created via
 * /dev/beringia-ctl allocates its own struct ldr attached to struct bh_instance via bh_inst_set_priv().
 */
#include <linux/module.h>
#include <linux/string.h>
#include <linux/errno.h>
#include <linux/ctype.h>
#include <linux/vmalloc.h>
#include "loader.h"

static int find_low_range(struct ldr *l)
{
	int i;

	l->nranges = bh_mem_ranges(l->inst, l->ranges, LDR_MAX_RANGES);
	if (l->nranges > LDR_MAX_RANGES) {
		bh_logf(l->inst, "xnu: %d memory ranges, only the first %d are used", l->nranges, LDR_MAX_RANGES);
		l->nranges = LDR_MAX_RANGES;
	}
	for (i = 0; i < l->nranges; i++) {
		if (l->ranges[i].pa + l->ranges[i].size <= (4ULL << 30) && l->ranges[i].size >= (128ULL << 20) &&
		    !(l->ranges[i].pa & ((2ULL << 20) - 1))) {
			l->low = l->ranges[i];
			return 0;
		}
	}
	bh_log(l->inst, "xnu: no carve-out of 128 MiB or more below 4 GiB");
	return -ENOMEM;
}

static int read_kernel(struct ldr *l, const char *kernel_path, u8 **image, u64 *size)
{
	void *f = bh_file_open(kernel_path, 0, size);
	u64 stage, off;
	u8 *dst;

	if (!f) {
		bh_logf(l->inst, "xnu: cannot open %s", kernel_path);
		return -ENOENT;
	}
	if (!*size || *size > l->low.size / 2) {
		bh_file_close(f);
		return -EFBIG;
	}
	stage = (l->low.pa + l->low.size - *size) & ~((2ULL << 20) - 1);
	dst = bh_phys(l->inst, stage, *size);
	if (!dst) {
		bh_file_close(f);
		return -EFBIG;
	}
	for (off = 0; off < *size;) {
		long r = bh_file_rw(f, 0, dst + off, min_t(u64, *size - off, 1 << 20), off);

		if (r <= 0) {
			bh_file_close(f);
			return r < 0 ? r : -EIO;
		}
		off += r;
	}
	bh_file_close(f);
	*image = dst;
	return 0;
}

static int open_disk(struct ldr *l, const char *disk_path)
{
	u64 size = 0;
	int direct = 0;
	void *f;

	if (!disk_path || !disk_path[0])
		return 0;
	f = bh_disk_open(disk_path, 1, &size, &direct);
	if (f) {
		l->disk_read_only = 0;
	} else {
		f = bh_disk_open(disk_path, 0, &size, &direct);
		l->disk_read_only = 1;
	}
	if (!f) {
		bh_logf(l->inst, "xnu: cannot open disk %s", disk_path);
		return -ENOENT;
	}
	if (!size || (size & (BERINGIA_BLOCK_SIZE - 1))) {
		bh_logf(l->inst, "xnu: disk %s size %#llx is not a nonzero multiple of %u", disk_path, size,
			BERINGIA_BLOCK_SIZE);
		bh_disk_close(f);
		return -EINVAL;
	}
	l->disk_file = f;
	l->disk_size = size;
	bh_logf(l->inst, "xnu: disk %s, %#llx bytes, %s, %s (block unit 0)", disk_path, size,
		l->disk_read_only ? "read-only" : "writable",
		direct ? "direct I/O" : "no direct I/O here: Linux caches it too");
	return 0;
}

static void close_disk(struct ldr *l)
{
	if (l->disk_file) {
		bh_disk_close(l->disk_file);
		l->disk_file = NULL;
	}
}

static int open_nvram(struct ldr *l, const char *nvram_path)
{
	u64 size = 0;
	void *f;

	if (!nvram_path || !nvram_path[0])
		return 0;
	f = bh_file_open(nvram_path, 1, &size);
	if (!f) {
		bh_logf(l->inst, "xnu: cannot open nvram %s writable", nvram_path);
		return -ENOENT;
	}
	l->nvram_file = f;
	bh_logf(l->inst, "xnu: persistent NVRAM %s (%llu bytes)", nvram_path, size);
	return 0;
}

static void close_nvram(struct ldr *l)
{
	if (l->nvram_file) {
		bh_file_close(l->nvram_file);
		l->nvram_file = NULL;
	}
}

static int hex_nibble(char c)
{
	if (c >= '0' && c <= '9')
		return c - '0';
	if (c >= 'a' && c <= 'f')
		return c - 'a' + 10;
	if (c >= 'A' && c <= 'F')
		return c - 'A' + 10;
	return -1;
}

static int validate_root_hash(struct ldr *l, const char *hash_hex)
{
	int i;

	if (!hash_hex || !hash_hex[0])
		return 0;
	for (i = 0; i < 32; i++) {
		int hi = hex_nibble(hash_hex[i * 2]);
		int lo = hex_nibble(hash_hex[i * 2 + 1]);

		if (hi < 0 || lo < 0) {
			bh_logf(l->inst, "xnu: root_hash=%s: want 64 hex digits (SHA-256)", hash_hex);
			return -EINVAL;
		}
		l->root_hash[i] = (u8)((hi << 4) | lo);
	}
	if (hash_hex[64]) {
		bh_logf(l->inst, "xnu: root_hash=%s: want 64 hex digits (SHA-256)", hash_hex);
		return -EINVAL;
	}
	l->have_root_hash = 1;
	bh_log(l->inst, "xnu: /chosen carries ar-root-hash (Sealed System Volume)");
	return 0;
}

static int validate_osk(struct ldr *l, const struct beringia_ctl_create *req)
{
	int i;

	if (!(req->flags & BERINGIA_CREATE_F_HAVE_OSK))
		return 0;
	for (i = 0; i < (int)sizeof(l->osk); i++) {
		u8 c = (u8)req->osk[i];

		if (c < 0x20 || c > 0x7e) {
			bh_log(l->inst, "xnu: DSMOS key must be 64 printable ASCII characters");
			return -EINVAL;
		}
	}
	memcpy(l->osk, req->osk, sizeof(l->osk));
	l->have_osk = 1;
	bh_log(l->inst, "xnu: DSMOS key supplied, for BeringiaSMC");
	return 0;
}

static int validate_boot_uuid(struct ldr *l, const char *boot_uuid)
{
	int i;

	if (!boot_uuid || !boot_uuid[0])
		return 0;
	for (i = 0; i < 36; i++) {
		char c = boot_uuid[i];
		bool dash = i == 8 || i == 13 || i == 18 || i == 23;

		if (dash ? c != '-' : !isxdigit(c))
			break;
		l->boot_uuid[i] = toupper(c);
	}
	if (i != 36 || boot_uuid[36]) {
		l->boot_uuid[0] = 0;
		bh_logf(l->inst, "xnu: boot_uuid=%s: want a UUID, 8-4-4-4-12 hexadecimal digits", boot_uuid);
		return -EINVAL;
	}
	l->boot_uuid[36] = 0;
	bh_logf(l->inst, "xnu: /chosen names the boot volume group %s", l->boot_uuid);
	return 0;
}

static int validate_fb(struct ldr *l, u32 w, u32 h)
{
	if (!w && !h) {
		l->fb_width = 1280;
		l->fb_height = 800;
		return 0;
	}
	if (w < 640 || h < 480 || w > 4096 || h > 4096 || (w & 7)) {
		bh_logf(l->inst, "xnu: fb=%ux%u: want 640x480..4096x4096, width a multiple of 8", w, h);
		return -EINVAL;
	}
	l->fb_width = w;
	l->fb_height = h;
	return 0;
}

static int ldr_start(struct bh_instance *inst, const struct beringia_ctl_create *req)
{
	struct bh_world_start st;
	struct ldr *l;
	u8 *image;
	u64 size;
	int lcpu0, err;

	if (!inst || !req || req->ncpus < 1 || req->ncpus > BERINGIA_MAX_CPUS)
		return -EINVAL;
	lcpu0 = bh_inst_linux_cpu(inst, 0);
	if (lcpu0 < 0)
		return -EINVAL;

	l = vzalloc(sizeof(*l));
	if (!l)
		return -ENOMEM;
	l->inst = inst;
	l->ncpus = req->ncpus;
	l->linux_cpu = lcpu0;
	mutex_init(&l->block_io_lock);
	mutex_init(&l->nvram_io_lock);

	bh_logf(inst, "xnu: Beringia loader, ABI %d, instance %u, kernel %s",
		BERINGIA_ABI_VERSION, bh_inst_id(inst), req->kernel);

	err = find_low_range(l);
	if (err)
		goto fail;
	l->slide = l->low.pa;
	err = read_kernel(l, req->kernel, &image, &size);
	if (err)
		goto fail;
	err = ldr_macho_load(l, image, size);
	if (err)
		goto fail;
	l->ramdisk_path = req->ramdisk[0] ? req->ramdisk : NULL;
	l->trust_cache_path = req->trust_cache[0] ? req->trust_cache : NULL;
	if (req->flags & BERINGIA_CREATE_F_HAVE_CSR) {
		l->have_csr = 1;
		l->csr_config = req->csr_config;
	}
	if (req->flags & BERINGIA_CREATE_F_OTA_RAMDISK)
		l->ota_ramdisk = 1;
	err = validate_root_hash(l, req->root_hash);
	if (err)
		goto fail;
	err = open_nvram(l, req->nvram);
	if (err)
		goto fail;
	err = validate_fb(l, req->fb_width, req->fb_height);
	if (err)
		goto fail;
	err = validate_boot_uuid(l, req->boot_uuid);
	if (err)
		goto fail;
	err = validate_osk(l, req);
	if (err)
		goto fail;
	err = ldr_boot_build(l, req->boot_args);
	memzero_explicit(l->osk, sizeof(l->osk));
	if (err)
		goto fail;
	err = open_disk(l, req->disk);
	if (err)
		goto fail;
	if (l->fb_size && bh_fb_publish(inst, l->fb_pa, l->fb_size, l->fb_width, l->fb_height, l->fb_stride))
		bh_log(inst, "xnu: could not publish the framebuffer to Linux");

	bh_inst_set_priv(inst, l);

	st.cr3 = l->pml4_pa;
	st.rip = l->sym_vstart;
	st.rsp = l->sym_stack & ~15ULL;
	st.rdi = l->boot_args_pa;
	st.rsi = 0;
	bh_logf(inst, "xnu: entering vstart at %#llx (stack %#llx, CR3 %#llx)", st.rip, st.rsp, st.cr3);
	err = bh_cpu_start(inst, 0, lcpu0, &st, ldr_hostcall);
	if (err) {
		bh_inst_set_priv(inst, NULL);
		bh_fb_unpublish(inst);
		close_disk(l);
		goto fail;
	}
	return 0;

fail:
	close_nvram(l);
	memzero_explicit(l->osk, sizeof(l->osk));
	vfree(l);
	return err;
}

static void ldr_stop(struct bh_instance *inst)
{
	struct ldr *l = bh_inst_priv(inst);

	if (!l)
		return;
	bh_chan_hangup(inst);
	bh_fs_hangup(inst);
	bh_audio_hangup(inst);
	bh_device_events_detach(inst);
	bh_set_polling_mask(inst, NULL);
	bh_cpu_stop_all(inst);
	ldr_nmi_flush(l);
	bh_gpu_reset(inst);
	bh_fb_unpublish(inst);
	close_disk(l);
	close_nvram(l);
	bh_inst_set_priv(inst, NULL);
	bh_log(inst, "xnu: instance stopped");
	vfree(l);
}

static int ldr_shutdown(struct bh_instance *inst, unsigned int flags)
{
	struct ldr *l = bh_inst_priv(inst);
	unsigned int bit, i;

	if (!l || !l->shared)
		return -ENODEV;
	if (l->shared->kernel_abi < 4)
		return -EINVAL;
	bit = (flags & BERINGIA_SHUTDOWN_F_ESCALATE) ? BERINGIA_PENDING_ESTOP : BERINGIA_PENDING_STOP;
	bh_logf(inst, "xnu: shutdown requested (%s)", bit == BERINGIA_PENDING_ESTOP ? "escalate" : "stop");
	for (i = 0; i < l->ncpus; i++) {
		__atomic_fetch_or(&l->shared->cpu[i].pending, bit, __ATOMIC_SEQ_CST);
		bh_kick(inst, (int)i);
	}
	return 0;
}

static int ldr_dump(struct bh_instance *inst, const char *filter)
{
	struct ldr *l = bh_inst_priv(inst);
	const char *val = filter ? filter : "";
	size_t n;
	unsigned int i;

	if (!l || !l->shared)
		return -ENODEV;
	if (l->shared->kernel_abi < 2) {
		bh_logf(inst, "xnu: kernel built with beringia ABI %u, loader has %u: no dump",
			l->shared->kernel_abi, BERINGIA_ABI_VERSION);
		return -EINVAL;
	}
	n = strcspn(val, "\n");
	if (n >= sizeof(l->shared->dump_filter))
		return -EINVAL;
	memset(l->shared->dump_filter, 0, sizeof(l->shared->dump_filter));
	memcpy(l->shared->dump_filter, val, n);
	for (i = 0; i < l->ncpus; i++) {
		__atomic_fetch_or(&l->shared->cpu[i].pending, BERINGIA_PENDING_DUMP, __ATOMIC_SEQ_CST);
		bh_kick(inst, (int)i);
	}
	return 0;
}

static void ldr_status(struct bh_instance *inst, unsigned int *state, unsigned int *halt_reason,
		       unsigned int *fb_w, unsigned int *fb_h)
{
	struct ldr *l = bh_inst_priv(inst);

	if (!l) {
		*state = BERINGIA_STATE_STARTING;
		*halt_reason = 0;
		*fb_w = 0;
		*fb_h = 0;
		return;
	}
	*state = READ_ONCE(l->halted) ? BERINGIA_STATE_HALTED : BERINGIA_STATE_RUNNING;
	*halt_reason = READ_ONCE(l->halt_reason);
	*fb_w = l->fb_size ? l->fb_width : 0;
	*fb_h = l->fb_size ? l->fb_height : 0;
}

static const struct bh_loader_ops ldr_ops = {
	.start = ldr_start,
	.stop = ldr_stop,
	.shutdown = ldr_shutdown,
	.dump = ldr_dump,
	.status = ldr_status,
};

static int __init ldr_init(void)
{
	int err = bh_loader_register(&ldr_ops, THIS_MODULE);

	if (err)
		return err;
	bh_logf(NULL, "xnu: Beringia XNU loader registered (ABI %d)", BERINGIA_ABI_VERSION);
	return 0;
}

static void __exit ldr_exit(void)
{
	bh_loader_unregister(&ldr_ops);
	bh_log(NULL, "xnu: Beringia XNU loader unregistered");
}

module_init(ldr_init);
module_exit(ldr_exit);
MODULE_LICENSE("Proprietary");	/* APSL-2.0 */
MODULE_DESCRIPTION("Beringia: dynamic multi-instance x86_64 XNU loader");
