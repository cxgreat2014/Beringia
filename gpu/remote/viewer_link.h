/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * viewer_link: the handoff of a presented frame from beringia-gpud to the native viewer
 * (tools/viewer/beringia-viewer), ADR 0008 stage 3.
 *
 * Until now the viewer read /dev/beringia-fb: the display pipe copied each presented IOSurface into
 * the boot framebuffer (BeringiaDisplayPipe::presentSurface) and the viewer compared and copied that
 * framebuffer into its wl_shm buffers. This module lets the daemon own the frame instead:
 *
 *   display ring PRESENT
 *        |
 *        v
 *   gpud: looks up the frame (ADR 0008's GPU image, or /dev/beringia-fb as the bootstrap), copies it
 *         into the next slot of a memfd-backed frame pool it owns, publishes it in a resident header
 *         (frame counter + slot, a seqlock), and rings a doorbell on each viewer's unix socket.
 *        |
 *        v  SCM_RIGHTS: the pool's memfd, once per viewer connection
 *   viewer: mmaps the pool, sees the frame counter move, copies the published slot into src.buf and
 *           runs its unchanged tile compare / damage / FPS-overlay path. It never reads the
 *           framebuffer for pixels while the link is attached.
 *
 * Two processes, one protocol, one socket per instance (the instance naming of scripts/lib/env.sh and
 * docs/adr/0009-two-instances.md: /dev/beringia-fb, /dev/beringia-fb1; /run/beringia, /run/beringia1).
 *
 * Transport
 * ---------
 * AF_UNIX/SOCK_SEQPACKET (message boundaries kept, each control message one record), non-blocking
 * after connect. Control messages are native-endian: both ends are x86_64 Linux on the same machine.
 * The frame itself is never sent over the socket; only its memfd (SCM_RIGHTS) and doorbells are.
 *
 *   client -> server  HELLO { version }                     once, after connect
 *   server -> client  SETUP { geometry, slot_size, map_size, frame, seq } + memfd
 *                                                            once per pool (re-sent if the pool is
 *                                                            rebuilt, e.g. a mode change)
 *   server -> client  FRAME { frame }                        a doorbell per publish; advisory, the
 *                                                            header's frame counter is the truth
 *   either -> other   BYE { reason }                         then close
 *
 * The frame pool (one memfd)
 * --------------------------
 *   offset 0                struct bgr_link_shm (one 4 KiB page, the resident header)
 *   offset BGR_LINK_HDR     slot 0
 *   ...                     slot 1, slot 2 (BGR_LINK_SLOTS), each slot_size bytes, page aligned
 *
 * Writer (gpud): fills slot (slot+1)%nslots, then, in this order with release ordering, stores
 * hdr->slot and increments hdr->frame. A slot that is already published is never written, so a
 * reader copying the published slot is safe until BGR_LINK_SLOTS newer frames are published (a
 * 1080p slot is 8.3 MB, copied in well under one 16.7 ms VBL).
 *
 * Reader (viewer): loads frame with acquire, copies the slot, loads frame again; if it changed, the
 * frame was superseded during the copy (the writer wrapped around) and the newer slot is tried once
 * more; if that changes too, the copy is dropped and the next doorbell or the 60 Hz timer retries.
 *
 * Geometry and format
 * -------------------
 * width/height/stride/format describe the whole pool, i.e. the display, not one presented surface:
 * the daemon publishes the scanout-sized frame (the pipe copies a surface into it at 0,0, exactly as
 * presentSurface() copies into the framebuffer). format is BGR_LINK_FMT_*; only XRGB8888 is defined
 * (IOSurface 'BGRA' 0x42475241 and Linux XRGB8888 share the byte order B,G,R,X). The viewer requires
 * the pool's geometry to equal its own (the framebuffer's), because its wl_shm buffers and tile grid
 * are built once; a pool with another geometry is refused and the viewer stays on the framebuffer.
 * The geometry is fixed for a run: the display mode is set once before presents begin.
 *
 * Who may connect
 * ---------------
 * The frame is the guest's screen. The socket lives in a 0700 directory owned by the daemon's uid:
 * /run/user/UID/beringia, else /run/beringiaN/gpud-UID (the state directory of scripts/lib/env.sh,
 * when the daemon could create its subdirectory there), else /tmp/beringia-UID (the fallback that
 * always works unprivileged). The daemon additionally checks SO_PEERCRED: only uid 0 (the scripts
 * run the viewer as root) or its own uid (the run's owner) are served. A directory it did not create
 * with 0700 and its own uid is refused, so nobody else can bind the name. $BERINGIA_VIEWER_SOCK wins
 * on both ends when the scripts want an explicit place.
 *
 * Lifecycle and the cases it must survive
 * ---------------------------------------
 * - Viewer not running: publishes only copy into the pool and update the header; no clients means no
 *   send(2). The daemon never blocks and never queues frames.
 * - Viewer starts late: it connects, gets the current pool and frame counter, and the first grab()
 *   copies the latest published slot (nothing to wait for).
 * - Viewer restarts: the old connection dies (POLLHUP / EPIPE on a doorbell); the daemon drops that
 *   client on its next poll. A new connection is a fresh HELLO/SETUP; the pool is unchanged.
 * - Frame supersede: the three-slot pool above; a full viewer socket drops the doorbell, never the
 *   frame, and the viewer's timer still finds it.
 * - Socket cleanup: the daemon unlinks its socket in destroy() (and on SIGTERM/SIGINT through gpud's
 *   shutdown path). A socket left by SIGKILL is detected on the next start: bind() probes it with
 *   connect(); a live daemon means EADDRINUSE (a second daemon must not steal the name), a refused
 *   one is unlinked and rebound. The viewer never unlinks.
 * - Instance 1: every path carries the instance suffix computed from env.sh's convention.
 */
#ifndef BERINGIA_GPU_VIEWER_LINK_H
#define BERINGIA_GPU_VIEWER_LINK_H

#include <poll.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>

#define BGR_LINK_MAGIC          0x4b4c4742u     /* "BGLK" */
#define BGR_LINK_VERSION        1

#define BGR_LINK_HDR            4096u           /* the resident header's page */
#define BGR_LINK_SLOTS          3u              /* one published, two being filled/copied */
#define BGR_LINK_MAX_CLIENTS    8               /* viewers per instance (normally one) */

/* IOSurface 'BGRA' (0x42475241) is B,G,R,X in memory: the same bytes as wl_shm's XRGB8888. */
#define BGR_LINK_FMT_XRGB8888   1u

/* struct bgr_link_shm::flags (copied from the PRESENT) */
#define BGR_LINK_F_IN_FB        1u              /* the pipe also copied this frame into the framebuffer */

/* struct bgr_link_shm::state */
#define BGR_LINK_STATE_EMPTY    0u
#define BGR_LINK_STATE_READY    1u
#define BGR_LINK_STATE_STOPPED  2u

/* control message types */
#define BGR_LINK_HELLO          1u
#define BGR_LINK_SETUP          2u
#define BGR_LINK_FRAME          3u
#define BGR_LINK_BYE            4u

/* BYE reasons */
#define BGR_LINK_BYE_SERVER_EXIT 1u             /* the daemon is going: the viewer may exit */
#define BGR_LINK_BYE_VERSION     2u
#define BGR_LINK_BYE_DENIED      3u
#define BGR_LINK_BYE_RECONFIG    4u             /* reserved: the pool will be rebuilt */

/*
 * The resident header. The writer owns slot; readers never write it. Every field except frame is
 * written before the release store of frame, so a reader that acquired a new frame sees them.
 */
struct bgr_link_shm {
	uint32_t magic;                 /* BGR_LINK_MAGIC */
	uint32_t version;               /* BGR_LINK_VERSION */
	uint32_t state;                 /* BGR_LINK_STATE_* */
	uint32_t nslots;                /* BGR_LINK_SLOTS */
	uint32_t width, height;         /* the pool's, i.e. the display's */
	uint32_t stride, format;        /* bytes per row, BGR_LINK_FMT_* */
	uint32_t slot;                  /* the published slot */
	uint32_t flags;                 /* BGR_LINK_F_* of the published frame */
	uint64_t frame;                 /* publish counter: +1 per publish (the seqlock word) */
	uint64_t seq;                   /* the display ring's PRESENT seq of the published frame */
	uint64_t publish_ns;            /* CLOCK_MONOTONIC when it was published */
	uint64_t slot_size;             /* bytes per slot, page aligned */
	uint64_t vbl;                   /* the pipe's VBL count, 0 when unknown */
	uint64_t offset[BGR_LINK_SLOTS];/* slot offsets from the mapping's base */
	uint64_t publishes;             /* frames the daemon published (advisory) */
};

/* The control messages; one SOCK_SEQPACKET record each. */
struct bgr_link_hello {
	uint32_t type;                  /* BGR_LINK_HELLO */
	uint32_t version;               /* BGR_LINK_VERSION */
	uint32_t flags;                 /* 0 */
	uint32_t reserved;
};

struct bgr_link_setup {
	uint32_t type;                  /* BGR_LINK_SETUP */
	uint32_t version;               /* BGR_LINK_VERSION */
	uint32_t width, height, stride, format;
	uint32_t nslots;
	uint32_t hdr_size;              /* BGR_LINK_HDR */
	uint64_t slot_size;
	uint64_t map_size;              /* the memfd's size */
	uint64_t frame;                 /* the published counter at send time */
	uint64_t seq;
};

struct bgr_link_frame {
	uint32_t type;                  /* BGR_LINK_FRAME */
	uint32_t reserved;
	uint64_t frame;
};

struct bgr_link_bye {
	uint32_t type;                  /* BGR_LINK_BYE */
	uint32_t reason;                /* BGR_LINK_BYE_* */
};

/* What the viewer gets from one published frame. */
struct bgr_link_frame_info {
	uint32_t width, height, stride, format, flags;
	uint64_t frame, seq, publish_ns, vbl;
};

#ifdef __cplusplus
#define BGR_LINK_ASSERT(c, m) static_assert(c, m)
#else
#define BGR_LINK_ASSERT(c, m) _Static_assert(c, m)
#endif

BGR_LINK_ASSERT(sizeof(struct bgr_link_shm) <= BGR_LINK_HDR, "viewer link: header fits its page");
BGR_LINK_ASSERT(sizeof(struct bgr_link_hello) == 16, "viewer link: HELLO");
BGR_LINK_ASSERT(sizeof(struct bgr_link_setup) == 64, "viewer link: SETUP");
BGR_LINK_ASSERT(sizeof(struct bgr_link_frame) == 16, "viewer link: FRAME");
BGR_LINK_ASSERT(sizeof(struct bgr_link_bye) == 8, "viewer link: BYE");

/* ---- the daemon's end (beringia-gpud) ---- */

struct bgr_link_server;

/*
 * Bind the socket at path. owner is the uid allowed to connect besides root (the daemon's own). On
 * failure NULL and a message in err. The socket is 0600 in a 0700 directory; see bgr_link_socket_path.
 */
struct bgr_link_server *bgr_link_server_create(const char *path, uid_t owner, char *err, size_t errlen);

/* The listen fd: POLLIN when a viewer connects. -1 once destroyed. */
int bgr_link_server_fd(const struct bgr_link_server *s);

/*
 * Add the listen fd and one fd per connected viewer to pf[0..room), the listen fd first; returns how
 * many were added. Polled with the same array and count, bgr_link_server_polled() accepts viewers,
 * reads their HELLOs and drops hung-up ones. The two calls pair: nothing may add or remove a client
 * between them (accept() happens inside polled()).
 */
int bgr_link_server_pollfds(struct bgr_link_server *s, struct pollfd *pf, int room);
void bgr_link_server_polled(struct bgr_link_server *s, const struct pollfd *pf, int n);

/*
 * Publish one frame: copy pixels (width x height, stride bytes per row, format BGR_LINK_FMT_*) into
 * the next slot, update the header, ring the viewers. The first call (or a call with another
 * geometry) builds the pool and sends SETUP to every connected viewer. 0 on success, -EINVAL for a
 * frame that cannot be published. Never blocks: a viewer whose socket is full loses the doorbell,
 * not the frame.
 */
int bgr_link_server_publish(struct bgr_link_server *s, const void *pixels, uint32_t width, uint32_t height,
			    uint32_t stride, uint32_t format, uint64_t seq, uint64_t vbl, uint32_t flags);

/* "N clients, M published, K doorbells dropped" for the daemon's periodic line. */
void bgr_link_server_stats(const struct bgr_link_server *s, char *buf, size_t len);

/* BYE(SERVER_EXIT) to every viewer, close them, unlink the socket, unmap and close the pool. */
void bgr_link_server_destroy(struct bgr_link_server *s);

/*
 * In a process the daemon forked (a Metal serving process): close the listen socket, every viewer and
 * the pool, and unmap it, without unlinking the socket. The link belongs to the supervisor; a child
 * must not keep its fds open (or a viewer would not see EOF when the supervisor exits).
 */
void bgr_link_server_child(struct bgr_link_server *s);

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
