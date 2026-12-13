/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * The C API of viewer_link.c, the viewer's end. The wire format it speaks is beringia/link.h, with the protocol's
 * description; beringia-wire is generated from that header (docs/adr/0015-rust-first-layout.md), and beringia-gpud's end
 * is crates/gpud/src/display/link.rs.
 */
#ifndef BERINGIA_GPU_VIEWER_LINK_H
#define BERINGIA_GPU_VIEWER_LINK_H

#include <poll.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#include "beringia/link.h"

/* What the viewer gets from one published frame. */
struct bgr_link_frame_info {
	uint32_t width, height, stride, format, flags;
	uint64_t frame, seq, publish_ns, vbl;
};


/* ---- the viewer's end (tools/viewer/beringia-viewer) ---- */

struct bgr_link_client;

/*
 * Connect to path and send HELLO. timeout_ms bounds the connect and the HELLO write (0: return at
 * once). NULL on failure with a message in err. The socket stays non-blocking; SETUP may not have
 * arrived yet (the daemon has no frame to publish), so poll it with bgr_link_client_service().
 */
struct bgr_link_client *bgr_link_client_connect(const char *path, uint32_t timeout_ms, char *err, size_t errlen);

/* The socket: POLLIN when a control message (SETUP, FRAME, BYE) waits. -1 after close. */
int bgr_link_client_fd(const struct bgr_link_client *c);

/*
 * Read the control messages that are there. Returns 1 when a SETUP was processed (attached, or
 * re-attached after a pool rebuild), 0 when nothing changed, -1 when the connection is gone (BYE,
 * EOF, error); after -1 the caller closes it and may reconnect a new one.
 */
int bgr_link_client_service(struct bgr_link_client *c);

int bgr_link_client_attached(const struct bgr_link_client *c);

/* The pool's geometry when attached (1 and the four values), else 0. */
int bgr_link_client_geometry(const struct bgr_link_client *c, uint32_t *width, uint32_t *height,
			     uint32_t *stride, uint32_t *format);

/*
 * The published frame, if it is newer than the last one this client copied: copies it into dst
 * (len bytes, the caller's stride*height buffer) and fills *info. Returns 1 copied, 0 no newer frame
 * (or superseded twice), -1 the pool is unusable (bad magic/version/geometry). dst is not touched
 * when 0 is returned.
 */
int bgr_link_client_frame(struct bgr_link_client *c, uint8_t *dst, size_t len, struct bgr_link_frame_info *info);

/* Whether the connection still answers: 0 after BYE, EOF or an error. */
int bgr_link_client_alive(struct bgr_link_client *c);

/* Close the socket and unmap the pool. Does not unlink the socket (the daemon's). */
void bgr_link_client_close(struct bgr_link_client *c);

/* ---- paths, shared by both ends ---- */

/*
 * The per-instance socket path. instance 0 -> ".../viewer.sock", instance N -> ".../viewerN.sock".
 * $BERINGIA_VIEWER_SOCK, when set, wins on both ends (the scripts export it to both).
 * Otherwise the directory is the first of:
 *   /run/user/<owner>/beringia      (systemd's runtime dir, when it is one)
 *   /run/beringia<sfx>              (scripts/lib/env.sh's BERINGIA_STATE; writable only when root
 *                                    created it so, which is normally not the case for the daemon)
 *   /tmp/beringia-<owner>           (0700, created here; the fallback that always works unprivileged)
 * for_bind creates the directory when needed and returns the first usable one; otherwise it returns
 * the first path that exists, else the first candidate (a connect to it fails, which is harmless).
 * Returns 0, or -errno when no candidate could be formed.
 */
int bgr_link_socket_path(char *buf, size_t len, int instance, uid_t owner, int for_bind);

#endif /* BERINGIA_GPU_VIEWER_LINK_H */
