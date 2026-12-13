/* SPDX-License-Identifier: GPL-2.0-only */
#ifndef BERINGIA_WINVIEW_FEED_PROTOCOL_H
#define BERINGIA_WINVIEW_FEED_PROTOCOL_H
#include <stdint.h>

#define BGR_FEED_MAGIC 0x31464742u /* "BGF1" when read as a little-endian word */
#define BGR_FEED_VERSION 2u
#define BGR_FEED_HEADER_BYTES 64u

/* Experimental localhost stream: one fixed-size, little-endian XRGB8888 frame follows each header. */
#pragma pack(push, 1)
struct bgr_feed_header {
	uint32_t magic;
	uint32_t version;
	uint32_t width;
	uint32_t height;
	uint32_t stride;
	uint32_t payload;
	uint64_t seq;
};
#pragma pack(pop)

#endif
