/* SPDX-License-Identifier: MIT */
/*
 * The Route C capture ring's wire format (capture_ring.h has the producer and parser that use it).
 *
 * A guest agent (tools/macos/beringia-capture) captures windows with ScreenCaptureKit and sends each frame to
 * beringia-gpud over a ring of its own, opened with BERINGIA_GPU_OPEN_CAPTURE. One 1080p frame is 8,294,400 bytes,
 * more than the largest ring (data_size is at most BGR_DATA_MAX, 4 MiB), so a frame is split into chunks; each
 * chunk is one FRAME message, and every chunk repeats the frame's meta so the host needs no state to parse one.
 *
 * Ring framing is ring.h's (the stage 1 ring): messages go back to back, each starts 8-byte aligned, the u64 at
 * offset 8 of the header is the payload length that follows it, and padding to the next multiple of 8 follows a
 * payload whose length is not a multiple of 8. Every capture message starts with struct bgr_capture_hdr, whose
 * len is that payload length:
 *
 *   HELLO  struct bgr_capture_hello                                  16 bytes
 *   FRAME  struct bgr_capture_frame, then frame.len bytes of pixels  96 + len bytes
 *   UNMAP  struct bgr_capture_unmap                                  16 bytes
 *
 * A new frame's first chunk has offset 0; gpud drops an unfinished frame of the same surface when it arrives, so an
 * incomplete frame is never published (capture_surface.c owns that state machine). The bytes are native-endian:
 * both ends are x86_64 on the same machine.
 *
 * The offsets are load-bearing, not just the sizes: ring.h reads the payload length from offset 8 and the host
 * reads struct bgr_capture_frame after a 24-byte header, so the static assertions below freeze them.
 */
#ifndef BERINGIA_GPU_CAPTURE_H
#define BERINGIA_GPU_CAPTURE_H

#include <stddef.h>
#include <stdint.h>

#define BGR_CAPTURE_VERSION 2u                  /* this protocol's own; every message carries it */
#define BGR_CAPTURE_CHUNK_MAX (1u << 20)        /* largest chunk the parser accepts */

/* op tags; local to this protocol (nothing of Apple or xnulinux sets them) */
#define BGR_CAPTURE_OP_HELLO 1u
#define BGR_CAPTURE_OP_FRAME 2u
#define BGR_CAPTURE_OP_UNMAP 3u

/* The only format V1 defines: IOSurface 'BGRA' (0x42475241) is B,G,R,X in memory. */
#define BGR_CAPTURE_FMT_BGRA 0x42475241u

/* Every capture message's first 24 bytes; len is the payload length ring.h frames the message with. seq is the
 * FRAME chunk index within its frame (0 for the first chunk); the offset in struct bgr_capture_frame is what
 * reassembly uses, seq only makes a duplicate or a gap visible. */
struct bgr_capture_hdr {
	uint32_t op;
	uint32_t version;
	uint64_t len;
	uint64_t seq;
};

/* HELLO: the agent's first message. max_chunk is the largest FRAME chunk it will send. */
struct bgr_capture_hello {
	uint32_t version;
	uint32_t max_chunk;
	uint64_t reserved;                              /* 0 */
};

/* A captured window frame's properties, repeated in every chunk. frame is the surface's monotonic frame number,
 * epoch changes on a resize or a new capture stream, display_time is the IOSurface's display time, format is the
 * IOSurface fourcc ('BGRA' is 0x42475241), and the dirty rectangle is in pixels. window_x/window_y are the guest
 * window's top-left corner in guest screen points (SCWindow.frame.origin); V1 assumes pointPixelScale == 1 (a
 * 1920x1080 VM), so the presenter maps a click with them unscaled. */
struct capture_frame_meta {
	uint32_t surface_id;
	uint32_t window_id;
	int32_t window_x;
	int32_t window_y;
	uint64_t frame;
	uint64_t epoch;
	uint64_t display_time;
	uint32_t width;
	uint32_t height;
	uint32_t stride;
	uint32_t format;
	uint32_t dirty_x;
	uint32_t dirty_y;
	uint32_t dirty_w;
	uint32_t dirty_h;
};

/* FRAME: one chunk. total_len is the whole frame, offset is this chunk's place in it, len is this chunk's bytes
 * (1 to BGR_CAPTURE_CHUNK_MAX), and flags is 0 for now. */
struct bgr_capture_frame {
	struct capture_frame_meta meta;
	uint64_t total_len;
	uint64_t offset;
	uint32_t len;
	uint32_t flags;
};

/* UNMAP: the window is gone (or its stream stopped); forget surface_id's frames of this epoch. */
struct bgr_capture_unmap {
	uint32_t surface_id;
	uint32_t reserved;                              /* 0 */
	uint64_t epoch;
};

_Static_assert(sizeof(struct bgr_capture_hdr) == 24, "capture header ABI");
_Static_assert(offsetof(struct bgr_capture_hdr, len) == 8, "ring.h reads the payload length at offset 8");
_Static_assert(sizeof(struct bgr_capture_hello) == 16, "capture hello ABI");
_Static_assert(sizeof(struct capture_frame_meta) == 72, "capture frame meta ABI");
_Static_assert(offsetof(struct capture_frame_meta, window_x) == 8, "capture frame window_x offset");
_Static_assert(offsetof(struct capture_frame_meta, window_y) == 12, "capture frame window_y offset");
_Static_assert(sizeof(struct bgr_capture_frame) == 96, "capture frame ABI");
_Static_assert(offsetof(struct bgr_capture_frame, meta) == 0, "capture frame meta offset");
_Static_assert(offsetof(struct bgr_capture_frame, len) == 88, "capture frame len offset");
_Static_assert(sizeof(struct bgr_capture_unmap) == 16, "capture unmap ABI");

#endif /* BERINGIA_GPU_CAPTURE_H */
