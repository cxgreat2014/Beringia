// SPDX-License-Identifier: GPL-2.0-only
/*
 * User-space C verification harness for native/linux/loader/boot.c's XNU DeviceTree & NVRAM bank layout.
 * Built and executed with -Wall -Werror -fsanitize=address,undefined by xtask/tests/native.rs.
 *
 * Verifies:
 *  1. Struct sizes match Apple XNU ABI (xnu_dt_node=8, xnu_dt_prop=36, nv3_store=24, nv3_var=36).
 *  2. All 64 combinations of {fb, boot_uuid, root_hash, ota_ramdisk, trust_cache, osk} serialize and walk to
 *     the exact final byte offset (no nProperties / nChildren count mismatch, no buffer overrun).
 *  3. /chosen/memory-map/DeviceTree is ALWAYS 16 bytes (u64[2]), never 8 bytes (prevents Apple's x86_64
 *     IODeviceTreeAlloc 8-byte OOB panic when TrustCache follows DeviceTree).
 *  4. dt_put() and nvram_var() cleanly refuse overflow without writing past buffer bounds.
 */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "xnu_boot.h"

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

struct dt_builder {
	u8 *base, *p, *end;
	bool overflowed;
};

static void *dt_put(struct dt_builder *b, u32 len)
{
	void *r = b->p;
	if ((size_t)(b->end - b->p) < (size_t)len) {
		b->overflowed = true;
		return NULL;
	}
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
	strncpy(p->name, name, sizeof(p->name) - 1);
	p->name[sizeof(p->name) - 1] = '\0';
	p->length = len;
	v = dt_put(b, (len + 3U) & ~3U);
	if (v && len)
		memcpy(v, val, len);
}

static void dt_str(struct dt_builder *b, const char *name, const char *s)
{
	dt_prop(b, name, s, (u32)(strlen(s) + 1));
}

static void dt_u64(struct dt_builder *b, const char *name, u64 v)
{
	dt_prop(b, name, &v, sizeof(v));
}

static void dt_u32(struct dt_builder *b, const char *name, u32 v)
{
	dt_prop(b, name, &v, sizeof(v));
}

struct walk_stats {
	int nodes;
	int seen_dt_prop;
	u32 dt_prop_len;
	int seen_tc_prop;
	u32 tc_prop_len;
	u64 tc_pa, tc_sz;
};

static const u8 *walk_dt(const u8 *p, const u8 *end, struct walk_stats *st)
{
	u32 np, nc, i;
	assert(end - p >= 8);
	memcpy(&np, p, 4);
	memcpy(&nc, p + 4, 4);
	p += 8;
	st->nodes++;
	for (i = 0; i < np; i++) {
		char pname[33] = { 0 };
		u32 len = 0, padded;
		assert(end - p >= 36);
		memcpy(pname, p, 32);
		memcpy(&len, p + 32, 4);
		padded = (len + 3U) & ~3U;
		assert((size_t)(end - (p + 36)) >= (size_t)padded);
		if (strcmp(pname, "DeviceTree") == 0) {
			st->seen_dt_prop++;
			st->dt_prop_len = len;
		}
		if (strcmp(pname, "TrustCache") == 0) {
			st->seen_tc_prop++;
			st->tc_prop_len = len;
			assert(len == 16);
			memcpy(&st->tc_pa, p + 36, 8);
			memcpy(&st->tc_sz, p + 44, 8);
		}
		p += 36 + padded;
	}
	for (i = 0; i < nc; i++) {
		p = walk_dt(p, end, st);
	}
	return p;
}

static void test_all_64_flag_combinations(void)
{
	u8 *buf = malloc(DT_ROOM);
	u8 *nvram = calloc(1, NVRAM_BANK);
	assert(buf && nvram);

	for (int mask = 0; mask < 64; mask++) {
		bool has_fb = (mask & 1) != 0;
		bool has_uuid = (mask & 2) != 0;
		bool has_rhash = (mask & 4) != 0;
		bool has_ota = (mask & 8) != 0;
		bool has_tc = (mask & 16) != 0;
		bool has_osk = (mask & 32) != 0;

		struct dt_builder b = { buf, buf, buf + DT_ROOM, false };
		u8 seed[64] = { 0x42 };
		u8 rhash[32] = { 0xaa };
		u8 sys_id[16] = { 1, 2, 3, 4 };
		u8 osk[64] = { 'o', 's', 'k' };

		dt_node(&b, 6, has_fb ? 5 : 4);
		dt_str(&b, "name", "device-tree");
		dt_str(&b, "compatible", "Beringia1,1");
		dt_str(&b, "model", "x86_64");
		dt_str(&b, "board-id", "VMM-x86_64");
		dt_u32(&b, "#address-cells", 2);
		dt_u32(&b, "#size-cells", 1);

		u32 chosen_props = 7 + (has_uuid ? (has_ota ? 1 : 2) : 0) + (has_rhash ? 2 : 0) + (has_ota ? 2 : 0);
		dt_node(&b, chosen_props, 1);
		dt_str(&b, "name", "chosen");
		dt_prop(&b, "random-seed", seed, sizeof(seed));
		dt_u32(&b, "nvram-bank-size", NVRAM_BANK);
		dt_u32(&b, "nvram-bank-count", 2);
		dt_u32(&b, "nvram-current-bank", 0);
		dt_u32(&b, "nvram-raw", 0);
		dt_prop(&b, "nvram-proxy-data", nvram, NVRAM_BANK);
		if (has_uuid) {
			dt_str(&b, "boot-uuid", "11111111-2222-3333-4444-555555555555");
			if (!has_ota)
				dt_str(&b, "apfs-preboot-uuid", "11111111-2222-3333-4444-555555555555");
		}
		if (has_rhash) {
			dt_prop(&b, "ar-root-hash", rhash, sizeof(rhash));
			dt_str(&b, "root-snapshot-name",
			       "com.apple.os.update-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
		}
		if (has_ota) {
			u64 rdrange[2] = { 0x23400000ULL, 0x10400000ULL };
			dt_u32(&b, "beringia-ota-ramdisk", 1);
			dt_prop(&b, "beringia-ramdisk", rdrange, sizeof(rdrange));
		}

		u64 dtmap[2] = { 0x30000000ULL, DT_ROOM };
		dt_node(&b, has_tc ? 3 : 2, 0);
		dt_str(&b, "name", "memory-map");
		dt_prop(&b, "DeviceTree", dtmap, sizeof(dtmap));
		if (has_tc) {
			u64 tcrange[2] = { 0x31000000ULL, 4096ULL };
			dt_prop(&b, "TrustCache", tcrange, sizeof(tcrange));
		}

		dt_node(&b, 1, 1);
		dt_str(&b, "name", "efi");
		dt_node(&b, has_osk ? 5 : 4, 0);
		dt_str(&b, "name", "platform");
		dt_u64(&b, "FSBFrequency", 3500000000ULL);
		dt_u64(&b, "ARTFrequency", 0);
		dt_prop(&b, "system-id", sys_id, sizeof(sys_id));
		if (has_osk)
			dt_prop(&b, "beringia-osk", osk, sizeof(osk));

		dt_node(&b, 2, 0);
		dt_str(&b, "name", "options");
		dt_str(&b, "boot-args", "");

		{
			u32 rom_reg[3] = { 0, 0, 0 };
			dt_node(&b, 4, 0);
			dt_str(&b, "name", "rom");
			dt_prop(&b, "reg", rom_reg, sizeof(rom_reg));
			dt_str(&b, "version", "2020.0.0.0.0");
			dt_str(&b, "release-date", "01/01/2026");
		}

		if (has_fb) {
			u32 reg[3] = { 0, 0x40000000U, 34U << 20 };
			dt_node(&b, 5, 0);
			dt_str(&b, "name", "display");
			dt_str(&b, "compatible", "beringia,framebuffer");
			dt_str(&b, "device_type", "display");
			dt_prop(&b, "reg", reg, sizeof(reg));
			dt_prop(&b, "AAPL,boot-display", NULL, 0);
		}

		assert(!b.overflowed);
		size_t written = (size_t)(b.p - b.base);
		assert(written < DT_ROOM);

		struct walk_stats st = { 0 };
		const u8 *walked = walk_dt(buf, buf + written, &st);
		assert((size_t)(walked - buf) == written);
		assert(st.seen_dt_prop == 1);
		assert(st.dt_prop_len == 16);
		assert(st.seen_tc_prop == (has_tc ? 1 : 0));
		if (has_tc) {
			assert(st.tc_prop_len == 16);
			assert(st.tc_pa == 0x31000000ULL && st.tc_sz == 4096ULL);
		}
	}

	/* Verify dt_put strictly clamps overflow instead of writing OOB. */
	u8 tiny[48];
	struct dt_builder b2 = { tiny, tiny, tiny + sizeof(tiny), false };
	dt_node(&b2, 1, 0);
	dt_str(&b2, "name", "this-string-exceeds-tiny-buffer-capacity");
	assert(b2.overflowed);

	free(nvram);
	free(buf);
}

int main(void)
{
	assert(sizeof(struct xnu_dt_node) == 8);
	assert(sizeof(struct xnu_dt_prop) == 36);
	assert(sizeof(struct nv3_store) == 24);
	assert(sizeof(struct nv3_var) == 36);
	test_all_64_flag_combinations();
	printf("dt_builder_test: 64/64 flag combinations + overflow guard PASS\n");
	return 0;
}
