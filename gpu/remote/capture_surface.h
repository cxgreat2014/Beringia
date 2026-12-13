/* SPDX-License-Identifier: MIT */
/*
 * beringia-gpud's capture surface registry: what turns the capture ring's FRAME chunks (capture.h) back into whole
 * frames, and holds at most two unacknowledged frames per surface until the presenter acknowledges them.
 *
 * A surface is one captured window's stream: surface_id from the IOSurface, epoch from the stream (it changes on a
 * resize or a new stream). Frames of an old epoch are discarded, and an UNMAP forgets one epoch's frames. Each surface
 * has two slots, FREE, WRITING, READY or IN_FLIGHT:
 *
 *   - the first chunk of a frame (offset 0) takes a FREE slot and makes it WRITING; its chunks are copied into that
 *     slot's buffer by offset, and an unfinished WRITING slot is discarded (partial++) when a new frame of the same
 *     surface starts;
 *   - a complete frame moves to READY and is handed to ops->publish; once publish returns it is IN_FLIGHT until ACK,
 *     and its buffer is not reused before then. If both slots are READY or IN_FLIGHT a new frame is dropped
 *     (dropped++), never written over an unacknowledged one;
 *   - capture_ack finds the slot by {surface_id, frame, epoch}: the slot number is local to this pool and never on the
 *     wire, because the viewer link and VAIL keep pools of their own;
 *   - a READY or IN_FLIGHT slot that has waited CAPTURE_STALL_NS without an ACK moves its surface to STALLED
 *     (capture_tick): publishing stops until a late ACK (or an UNMAP, or a new epoch) clears it. A stalled presenter
 *     never causes a stale slot to be reused silently.
 *
 * ops->publish may acknowledge synchronously (gpud's A3 sink does: capture_ack inside publish); the slot then returns
 * to FREE before capture_frame_chunk looks at it again, and the callback must have copied the pixels by then. The
 * registry is single-threaded, like the supervisor that drains the capture rings.
 */
#ifndef BERINGIA_GPU_CAPTURE_SURFACE_H
#define BERINGIA_GPU_CAPTURE_SURFACE_H

#include <stdint.h>
#include "beringia/capture.h"

/* A READY or IN_FLIGHT slot waits this long for an ACK before its surface is STALLED. At 60 fps an acknowledged
 * presenter answers every frame, so only a stalled one reaches it. */
#define CAPTURE_STALL_NS 500000000ull

/* publish: hand one whole frame to this layer's sink. m is the frame's first chunk's meta (surface_id, frame, epoch,
 * display_time, geometry and dirty rectangle); pixels is the assembled frame the agent sent (its descriptor's
 * total_len bytes). A frame is validated at offset 0 before any slot is taken: width/height must be nonzero and at
 * most 16384, stride at least width * 4 (BGRA), format BGR_CAPTURE_FMT_BGRA, and total_len exactly stride * height.
 * A frame that fails is dropped whole (dropped++) and none of its chunks are assembled, so every consumer may read
 * m->stride * m->height bytes. pixels is valid only until publish returns (or until an ACK frees the slot). Return 0
 * when taken, nonzero when refused (the frame is then dropped and its slot freed). ctx is ops.ctx. */
struct capture_ops {
	int (*publish)(void *ctx, const struct capture_frame_meta *m, const void *pixels);
	/* unmap: the surface's epoch is withdrawn (UNMAP, ring close, or a new epoch). Optional; gpud forwards it to
	 * the viewer link so the relay withdraws the surface too. Called after the registry forgot the surface. */
	void (*unmap)(void *ctx, uint32_t surface_id, uint64_t epoch);
	void *ctx;
};

struct capture_registry;

/* The counters the supervisor prints; surfaces is how many are live (not unmapped), the rest are cumulative. */
struct capture_stats {
	uint64_t surfaces;
	uint64_t dropped;
	uint64_t partial;
	uint64_t stalled;
	uint64_t acks;
};

struct capture_registry *capture_registry_new(const struct capture_ops *ops);
void capture_registry_free(struct capture_registry *r);

/* One FRAME chunk of ring `ring`. Every chunk repeats the frame's meta; offset 0 starts a new frame of surface
 * m->meta.surface_id. Returns 0 when consumed (whether or not it led to a publish), -EINVAL for a malformed descriptor.
 * `chunk` is m->len bytes and is copied before this returns. */
int capture_frame_chunk(struct capture_registry *r, unsigned ring, const struct bgr_capture_frame *m,
			const void *chunk);

/* UNMAP: forget surface_id's frames of this epoch; frames of that epoch still to arrive are ignored. A later epoch
 * (a new stream) makes the surface live again. */
void capture_surface_unmap(struct capture_registry *r, uint32_t surface_id, uint64_t epoch);

/* The ring closed: forget every surface that came from it (their frames are not published again). */
void capture_ring_unmap(struct capture_registry *r, unsigned ring);

/* The presenter took {surface_id, frame, epoch}: free the slot this pool gave that frame. No slot number crosses a
 * layer boundary. An ACK also clears a STALLED surface; one for a frame this pool no longer holds is ignored. */
void capture_ack(struct capture_registry *r, uint32_t surface_id, uint64_t frame, uint64_t epoch);

/* Detect stalled presenters: a READY/IN_FLIGHT slot older than CAPTURE_STALL_NS stalls its surface. now is
 * CLOCK_MONOTONIC nanoseconds, passed in so tests can use a fake clock. */
void capture_tick(struct capture_registry *r, uint64_t now);

/* A snapshot of the counters (out is zeroed first; a NULL registry is all zeroes). */
void capture_stats(const struct capture_registry *r, struct capture_stats *out);

#endif /* BERINGIA_GPU_CAPTURE_SURFACE_H */
