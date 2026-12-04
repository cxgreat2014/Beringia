/* SPDX-License-Identifier: GPL-2.0-only */
#ifndef BERINGIA_WINVIEW_SHM_PROTOCOL_H
#define BERINGIA_WINVIEW_SHM_PROTOCOL_H
#include <stdint.h>

#define BGR_SHM_MAGIC 0x4d484342u /* "BCHM" experimental shared pool */
#define BGR_SHM_VERSION 1u
#define BGR_SHM_SLOTS 3u
#define BGR_SHM_HEADER_BYTES 4096u

/* A file-backed, three-slot latest-frame pool. seqlock is odd while a slot is being written. */
struct bgr_shm_header {
	uint32_t magic;
	uint32_t version;
	uint32_t width;
	uint32_t height;
	uint32_t stride;
	uint32_t nslots;
	uint32_t slot;
	uint32_t reserved;
	uint64_t seqlock;
	uint64_t frame;
	uint64_t slot_size;
	uint64_t reserved2;
};

#endif
