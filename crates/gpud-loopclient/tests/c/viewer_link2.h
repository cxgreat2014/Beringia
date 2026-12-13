/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * The C API of viewer_link2.c, the relay's end. The wire format it speaks is beringia/link2.h, with the protocol's
 * description; beringia-wire is generated from that header (docs/adr/0015-rust-first-layout.md), and beringia-gpud's end
 * is crates/gpud/src/display/link2.rs.
 */
#ifndef BERINGIA_GPU_VIEWER_LINK2_H
#define BERINGIA_GPU_VIEWER_LINK2_H

#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#include "beringia/capture.h"
#include "beringia/link2.h"


/* ---- the relay's end (capture_chain_test.c; the relay itself is crates/relay) ---- */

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
