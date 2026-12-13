/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * The C API of viewer_link2.c. The wire format it speaks is beringia/link2.h, with
 * the protocol's description; beringia-wire is generated from that header (docs/adr/0015-rust-first-layout.md).
 */
#ifndef BERINGIA_GPU_VIEWER_LINK2_H
#define BERINGIA_GPU_VIEWER_LINK2_H

#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#include "beringia/capture.h"
#include "beringia/link2.h"


/* The counters a supervisor prints. */
struct bgr_link2_stats {
	uint64_t clients;               /* connected and HELLOed (0 or 1: one viewer is served) */
	uint64_t surfaces;              /* live entries */
	uint64_t publishes;             /* frames placed in a slot */
	uint64_t dropped;               /* publishes refused: no FREE slot, a duplicate frame or no room */
	uint64_t acks;                  /* ACKs that freed a slot (and called ack_cb) */
	uint64_t ignored_acks;          /* duplicate, late or mismatched ACKs */
	uint64_t denied;                /* second (or later) HELLOs refused while a viewer is active */
	uint64_t doorbells;             /* FRAME messages delivered (publishes and reconnect replays) */
	uint64_t dropped_doorbells;     /* FRAME messages a full viewer socket refused */
	uint64_t pool_bytes;            /* the memfd's current size (<= BGR_LINK2_POOL_MAX) */
};

/* ---- the daemon's end (beringia-gpud) ---- */

struct bgr_link2_server;

/*
 * Bind the socket at path and create the (initially header-only) memfd. owner is the uid allowed to
 * connect besides root (the daemon's own). On failure NULL and a message in err.
 */
struct bgr_link2_server *bgr_link2_server_create(const char *path, uid_t owner, char *err, size_t errlen);

/*
 * Publish one whole frame of surface m->surface_id at epoch m->epoch. The pixels (m->stride bytes per
 * row, m->height rows, format BGR_LINK2_FMT_BGRA) are copied into a FREE slot of that surface; the
 * header is updated and every HELLOed viewer gets FRAME {surface_id, frame, slot, epoch}. A second slot
 * is never written over an unacknowledged frame: with both slots in flight the publish fails with
 * -EAGAIN (counted in stats.dropped) and the caller drops the frame. A frame number already in flight
 * for the same surface and epoch also fails (-EALREADY), because its ACK could not tell the two apart.
 * A slot over BGR_LINK2_SLOT_MAX is -EINVAL; a pool that would exceed BGR_LINK2_POOL_MAX is -ENOSPC
 * (also counted in stats.dropped). The first publish of a surface allocates the table entry and the
 * slot regions; the memfd may grow and a fresh SETUP is sent to every viewer. The frame's window_id and
 * window_x/window_y (capture_frame_meta) are stored in the surface record for the presenter. Never blocks. 0
 * on success.
 */
int bgr_link2_server_publish(struct bgr_link2_server *s, const void *pixels, const struct capture_frame_meta *m);

/*
 * Poll the listen socket and every viewer for up to timeout_ms, accept new viewers, read HELLOs and
 * ACKs, and drop hung-up ones. Returns the number of events processed (>= 0), -1 on bad arguments.
 */
int bgr_link2_server_poll(struct bgr_link2_server *s, int timeout_ms);

/*
 * Called for every ACK this layer accepts, after the slot was freed: surface_id, frame, epoch. The
 * daemon's sink forwards it to A3's capture_ack(). Duplicate, late and mismatched ACKs do not call it.
 */
void bgr_link2_server_set_ack_cb(struct bgr_link2_server *s, void (*cb)(void *, uint32_t, uint64_t, uint64_t),
				 void *ctx);

/*
 * Withdraw surface_id's epoch: free its slots, clear its table entry, return its pool region to the
 * free list, count any ACK still to arrive as ignored, and send UNMAP to every viewer. An epoch that
 * does not match the live one is ignored, so a stale UNMAP cannot withdraw a resized surface. A later
 * publish of the same id (new epoch) revives it and reuses the freed bytes.
 */
void bgr_link2_server_unmap(struct bgr_link2_server *s, uint32_t surface_id, uint64_t epoch);

/* A snapshot of the counters (out is zeroed first; a NULL server is all zeroes). */
void bgr_link2_server_stats(const struct bgr_link2_server *s, struct bgr_link2_stats *out);

/* BYE(SERVER_EXIT) to every viewer, close them, unlink the socket, unmap and close the pool. */
void bgr_link2_server_destroy(struct bgr_link2_server *s);

/*
 * In a process the daemon forked (a Metal serving process): close the listen socket, every viewer
 * and the pool, without unlinking the socket. The link belongs to the supervisor; a child must not
 * keep its fds open (or a viewer would not see EOF when the supervisor exits).
 */
void bgr_link2_server_child(struct bgr_link2_server *s);

/* ---- the relay's end (tools/winview/vail-relay2) ---- */

struct bgr_link2_client;

/*
 * What a client is told. Every pointer is optional.
 *
 * setup: the memfd was mapped (read-only) at base, len bytes. A later SETUP replaces it (the pool grew
 *        or the server re-sent it); the previous mapping is unmapped before this call, so a caller must
 *        not keep pointers into it and must re-derive them from the next setup/frame call.
 * frame: a doorbell for {surface_id, frame, slot, epoch}. meta is the surface's geometry from the
 *        header at processing time (window_id and window_x/window_y included) and pixels points at the
 *        FRAME's slot (meta->stride * meta->height bytes are valid; the slot stays stable until this client
 *        ACKs the frame).
 * unmap: the surface was withdrawn; its record is gone from the header.
 */
struct bgr_link2_client_cbs {
	void (*setup)(void *ctx, const void *base, size_t len);
	void (*frame)(void *ctx, const struct bgr_link2_frame *msg,
		      const struct capture_frame_meta *meta, const void *pixels);
	void (*unmap)(void *ctx, uint32_t surface_id, uint64_t epoch);
};

/*
 * Connect to path and send HELLO. owner is the uid the server may run as besides root (the daemon's
 * own): SO_PEERCRED is checked against it. timeout_ms bounds the connect (0: return at once). NULL on
 * failure with a message in err. SETUP may not have arrived yet (the daemon has no surface to publish),
 * so poll with bgr_link2_client_poll().
 */
struct bgr_link2_client *bgr_link2_client_connect(const char *path, uid_t owner, char *err, size_t errlen);

/* Install the callbacks (a copy is kept). ctx is passed to every callback. */
void bgr_link2_client_set_cbs(struct bgr_link2_client *c, const struct bgr_link2_client_cbs *cbs, void *ctx);

/*
 * Poll the socket for up to timeout_ms and process every record that is there, invoking the callbacks.
 * Returns the number of records processed (>= 0), or -1 when the connection is gone (BYE, EOF, error);
 * after -1 the caller destroys the client and may reconnect.
 */
int bgr_link2_client_poll(struct bgr_link2_client *c, int timeout_ms);

/*
 * Send ACK {surface_id, frame, epoch}. The slot number never crosses the socket: the server finds the
 * slot holding this frame. Returns 0, or -errno (a dead connection is -ENOTCONN).
 */
int bgr_link2_client_ack(struct bgr_link2_client *c, uint32_t surface_id, uint64_t frame, uint64_t epoch);

/* The socket (POLLIN on a record), -1 after the connection died. */
int bgr_link2_client_fd(const struct bgr_link2_client *c);

/* Whether a SETUP was processed and the connection is alive. */
int bgr_link2_client_attached(const struct bgr_link2_client *c);

/* The BYE reason, 0 before one arrived. */
uint32_t bgr_link2_client_bye_reason(const struct bgr_link2_client *c);

/* Close the socket and unmap the pool. Does not unlink the socket (the daemon's). */
void bgr_link2_client_destroy(struct bgr_link2_client *c);

#endif /* BERINGIA_GPU_VIEWER_LINK2_H */
