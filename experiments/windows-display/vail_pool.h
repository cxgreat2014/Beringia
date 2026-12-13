// SPDX-License-Identifier: GPL-2.0-only
/* Shared layout for the B5 VAIL fixed-slot coherence benchmark. */
#ifndef BERINGIA_VAIL_POOL_H
#define BERINGIA_VAIL_POOL_H

#include <stdint.h>

#define VAIL_POOL_MAGIC 0x4c494156u /* "VAIL" in little endian. */
#define VAIL_POOL_VERSION 1u
#define VAIL_POOL_GLOBAL_BYTES 64u
#define VAIL_POOL_SLOT_HEADER_BYTES 64u
#define VAIL_POOL_WIDTH 1920u
#define VAIL_POOL_HEIGHT 1080u
#define VAIL_POOL_STRIDE (VAIL_POOL_WIDTH * 4u)
#define VAIL_POOL_PAYLOAD_BYTES (VAIL_POOL_STRIDE * VAIL_POOL_HEIGHT)
#define VAIL_POOL_PAYLOAD_WORDS (VAIL_POOL_PAYLOAD_BYTES / 4u)
#define VAIL_POOL_SLOT_BYTES (VAIL_POOL_SLOT_HEADER_BYTES + VAIL_POOL_PAYLOAD_BYTES)

#define VAIL_CONTROL_TRIGGER 1u
#define VAIL_CONTROL_ACK 2u
#define VAIL_CONTROL_STOP 3u

struct vail_control_message {
	uint32_t type;
	uint32_t slot;
	uint64_t frame;
};

#if defined(__cplusplus)
static_assert(sizeof(vail_control_message) == 16, "control message layout");
#else
_Static_assert(sizeof(struct vail_control_message) == 16, "control message layout");
#endif

struct vail_pool_global {
	uint32_t magic;
	uint32_t version;
	uint32_t slots;
	uint32_t ready;
	uint32_t width;
	uint32_t height;
	uint32_t stride;
	uint32_t slot_bytes;
	uint32_t payload_bytes;
	uint32_t stop;
	uint64_t latest_frame;
	unsigned char reserved[16];
};

struct vail_pool_slot_header {
	uint32_t seqlock;
	uint32_t slot_index;
	uint64_t frame_seq;
	uint64_t publish_monotonic_ns;
	uint32_t payload_words;
	uint32_t reserved0;
	uint64_t display_seq;             /* guest display-ring PRESENT seq; 0 for synthetic producers */
	uint64_t display_vbl;             /* guest VBL counter; 0 when unknown */
	unsigned char reserved[16];
};

#if defined(__cplusplus)
static_assert(sizeof(vail_pool_global) == VAIL_POOL_GLOBAL_BYTES, "global header layout");
static_assert(sizeof(vail_pool_slot_header) == VAIL_POOL_SLOT_HEADER_BYTES, "slot header layout");
#else
_Static_assert(sizeof(struct vail_pool_global) == VAIL_POOL_GLOBAL_BYTES, "global header layout");
_Static_assert(sizeof(struct vail_pool_slot_header) == VAIL_POOL_SLOT_HEADER_BYTES, "slot header layout");
#endif

static inline uint32_t vail_pool_payload_word(uint64_t frame, uint32_t slot, uint32_t index)
{
	return (uint32_t)index * 0x9e3779b9u + (uint32_t)frame * 0x85ebca6bu + slot * 0xc2b2ae35u;
}

#endif
