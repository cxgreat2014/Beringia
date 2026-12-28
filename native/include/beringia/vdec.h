/* SPDX-License-Identifier: MIT */
/*
 * Beringia paravirtualized VideoToolbox hardware decode ring protocol (Plan A).
 *
 * Carried over a BERINGIA_GPU_OPEN_VDEC ring between BeringiaVideoDecoder.kext
 * (AppleVideoToolboxParavirtualizationDriver) and beringia-gpud's vdec worker.
 * Each message on the ring is 8-byte aligned and starts with struct beringia_vdec_hdr.
 */
#ifndef BERINGIA_VDEC_H
#define BERINGIA_VDEC_H

#define BERINGIA_VDEC_PROTO_VERSION 1u
#define BERINGIA_VDEC_MAX_SURFACES  5u

enum beringia_vdec_msg_type {
	/* Guest -> Host */
	BERINGIA_VDEC_TX_CLIENT_OPEN  = 1,
	BERINGIA_VDEC_TX_CLIENT_CLOSE = 2,
	BERINGIA_VDEC_TX_REG_UUID     = 3,   /* payload: uint8_t uuid[16] */
	BERINGIA_VDEC_TX_UNREG_UUID   = 4,   /* payload: uint8_t uuid[16] */
	BERINGIA_VDEC_TX_RAW_MSG      = 5,   /* payload: surface_desc[num_surfaces] + raw vtpv msg */

	/* Host -> Guest */
	BERINGIA_VDEC_RX_RAW_MSG      = 101, /* payload: raw vtpv msg (<= 16384 bytes) */
	BERINGIA_VDEC_RX_RELEASE_SURF = 102, /* payload: uint32_t surface_id (padded to 8 bytes) */
};

struct beringia_vdec_surface_desc {
	unsigned int surface_id;
	unsigned int width;
	unsigned int height;
	unsigned int pixel_format;
	unsigned int plane_count;
	unsigned int alloc_size;
	unsigned int base_offset;
	unsigned int num_pages;
	unsigned long long pagelist_pa;
	unsigned int plane_offset[2];
	unsigned int plane_bpr[2];
	unsigned int plane_width[2];
	unsigned int plane_height[2];
};

struct beringia_vdec_hdr {
	unsigned int type;          /* enum beringia_vdec_msg_type */
	unsigned int client_id;
	unsigned int payload_len;   /* exact byte length of payload following this header */
	unsigned int num_surfaces;  /* BERINGIA_VDEC_TX_RAW_MSG: 0..5 */
};

#endif /* BERINGIA_VDEC_H */
