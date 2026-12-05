/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * viewer_link2: the Route C multi-surface frame bus from beringia-gpud to the relay.
 *
 * viewer_link (v1) hands one display-sized frame to one viewer: one memfd, three slots, a single frame
 * counter, no back-channel. Route C captures several windows at once and must not overwrite a frame the
 * presenter has not shown yet, so v2 is parallel to v1 (v1 and the display path are untouched):
 *
 *   capture registry (A3) -> gpud sink -> bgr_link2_server_publish(surface, frame)
 *        |
 *        v
 *   one memfd holding a 4 KiB header with a table of up to 16 surfaces, each with two slots
 *        |
 *        v  SCM_RIGHTS: the memfd, once per SETUP
 *   relay: maps it, presents a FRAME's slot, sends ACK {surface_id, frame, epoch} over the socket
 *
 * The ACK never carries a slot: the slot number is local to this layer's pool, and the server finds
 * which of its two slots holds {surface_id, frame, epoch}. A slot is reused only after its frame was
 * ACKed; a duplicate, late or mismatched ACK is counted (ignored_acks) and frees nothing.
 *
 * Transport
 * ---------
 * AF_UNIX/SOCK_SEQPACKET, one control message per record, native-endian (both ends are x86_64 Linux
 * on one machine). The pixels never travel over the socket; only the memfd and doorbells do.
 *
 *   client -> server  HELLO { version }                       once, after connect
 *   server -> client  SETUP { table size, map_size } + memfd  on HELLO, and again when the pool grows
 *   server -> client  FRAME { surface_id, frame, slot, epoch } one per publish; the header is the truth
 *   client -> server  ACK { surface_id, frame, epoch }        after the slot was copied/presented
 *   server -> client  UNMAP { surface_id, epoch }             the surface was withdrawn
 *   either -> other   BYE { reason }                          then close
 *
 * The frame pool (one memfd)
 * --------------------------
 *   offset 0                  struct bgr_link2_shm (the 4 KiB header)
 *   offset BGR_LINK2_HDR      surface 0 slot 0, slot 1, surface 1 slot 0, slot 1, ...
 *
 * Slots are allocated page-aligned as surfaces appear and the memfd is ftruncate()d/mremap()d when it
 * grows; every connected client then gets a fresh SETUP. The header's per-surface slot_off[] gives the
 * offset of each slot, so the viewer never guesses a layout. slot_size is the slot's capacity (at least
 * stride * height, page aligned).
 *
 * Writer (gpud): fills a FREE slot, stores the surface's latest_slot and latest_frame, then bumps the
 * surface's publish_seq (the seqlock word) with release ordering; the reader loads publish_seq with
 * acquire and copies latest_slot, re-loading publish_seq afterwards to detect a supersede. A published
 * slot is only FREE again after its ACK, so the copy is stable by construction; the seqlock covers a
 * misbehaving writer.
 *
 * Reader (relay): on SETUP it maps the memfd. A surface whose publish_seq moved since the last visit has
 * a new latest slot; the relay copies it (row by row if its stride differs) and ACKs {surface_id,
 * frame, epoch}. After SETUP the server replays a FRAME doorbell for every slot still in flight, so a
 * relay that reconnects releases not only the latest frame of each surface but every frame the previous
 * connection left behind; without that replay the older frame's ACK would never arrive and A3 would
 * STALL the surface.
 *
 * One viewer, and ACK ownership
 * -----------------------------
 * The link serves exactly one presenter (the relay). A second HELLO while a client is active is
 * refused with BYE(BYE_DENIED) and counted (stats.denied); that connection is closed. This is what
 * makes the single shared pool safe: every ACK belongs to the one viewer that copied the slot, so an
 * ACK can never free a frame another viewer is still copying. (v1 accepts several viewers because it
 * has no ACK; v2 cannot.) A disconnected viewer's frames stay in flight for the next connection to
 * ACK, as described above.
 *
 * Geometry and format
 * -------------------
 * Each surface carries its own width/height/stride/format (the capture frame's meta). Only
 * BGR_LINK2_FMT_BGRA is defined: IOSurface 'BGRA' (0x42475241) is B,G,R,X in memory, the same bytes as
 * wl_shm's XRGB8888. stride must be at least width * 4.
 *
 * Surface lifecycle
 * -----------------
 * - A publish with a new surface_id allocates a table entry (up to BGR_LINK2_MAX_SURFACES).
 * - A publish with another epoch for a known surface is a resize or a new stream: the old epoch's slots
 *   are released and never presented (their ACKs are mismatched and ignored).
 * - bgr_link2_server_unmap withdraws a surface: its slots are released, its table entry is cleared, its
 *   pool region returns to the free list (a later publish of any surface reuses those bytes, so
 *   unmap/create churn does not grow the memfd) and every viewer is told with UNMAP. A later publish of
 *   that surface_id (a new epoch) makes it live again.
 * - A viewer disconnect leaves in-flight frames in place: the next viewer's SETUP is followed by a
 *   replay FRAME for each of them, and its ACKs release them (and reach A3). Upstream, A3's STALLED
 *   deadline bounds a link that never reconnects.
 *
 * Who may connect
 * ---------------
 * Same rule as v1: the socket is 0600 in a private directory, and SO_PEERCRED must be uid 0 or the
 * daemon's uid. The caller chooses the path (bgr_link_socket_path() computes the per-instance one).
 */
#ifndef BERINGIA_GPU_VIEWER_LINK2_H
#define BERINGIA_GPU_VIEWER_LINK2_H

#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>

#include "capture.h"

#define BGR_LINK2_MAGIC         0x324c4742u     /* "BGL2" */
/* Wire version, independent of the module's v2 name. 3 since C0 added window_x/window_y to the
 * surface record (the record grew from 80 to 88 bytes): viewer_link2 and vail_pool_v2 ship
 * together and their surface layouts are frozen in lockstep, so a peer built before C0 must be
 * refused by the version check instead of misreading the table. Bump this, and VAIL2_VERSION,
 * together with any change to the surface record's layout. */
#define BGR_LINK2_VERSION       3

#define BGR_LINK2_HDR           4096u           /* the resident header's page */
#define BGR_LINK2_MAX_SURFACES  16u             /* Route C's V1 window cap */
#define BGR_LINK2_SLOTS         2u              /* per surface: one shown, one being filled/copied */
#define BGR_LINK2_MAX_CLIENTS   8

/* One slot and the whole pool are bounded: a window stream is not a framebuffer-sized allocation run
 * away, and a withdrawn surface's bytes are reusable (see unmap). */
#define BGR_LINK2_SLOT_MAX      (64ull << 20)   /* a slot's capacity, page aligned */
#define BGR_LINK2_POOL_MAX      (256ull << 20)  /* the whole memfd, header included */

/* IOSurface 'BGRA' (0x42475241) is B,G,R,X in memory: the same bytes as XRGB8888. */
#define BGR_LINK2_FMT_BGRA      0x42475241u

/* struct bgr_link2_shm::state */
#define BGR_LINK2_STATE_EMPTY   0u
#define BGR_LINK2_STATE_READY   1u

/* control message types */
#define BGR_LINK2_HELLO         1u
#define BGR_LINK2_SETUP         2u
#define BGR_LINK2_FRAME         3u
#define BGR_LINK2_ACK           4u
#define BGR_LINK2_UNMAP         5u
#define BGR_LINK2_BYE           6u

/* BYE reasons */
#define BGR_LINK2_BYE_SERVER_EXIT 1u
#define BGR_LINK2_BYE_VERSION     2u
#define BGR_LINK2_BYE_DENIED      3u

/*
 * One surface's entry in the resident table. slots is BGR_LINK2_SLOTS while the surface is live and 0
 * after UNMAP, so a reader can scan the table without another liveness field. publish_seq is the
 * seqlock word: it moves once per publish, after latest_slot/latest_frame were stored.
 */
struct bgr_link2_surface {
	uint32_t id;
	uint32_t width;
	uint32_t height;
	uint32_t stride;                /* bytes per row */
	uint32_t format;                /* BGR_LINK2_FMT_* */
	uint32_t slots;                 /* BGR_LINK2_SLOTS when live, 0 when withdrawn */
	uint32_t latest_slot;           /* the slot holding latest_frame */
	uint32_t window_id;             /* capture_frame_meta::window_id of the published frame */
	int32_t window_x;               /* guest window's top-left, screen points (capture_frame_meta::window_x) */
	int32_t window_y;
	uint64_t epoch;
	uint64_t latest_frame;
	uint64_t publish_seq;           /* +1 per publish (the seqlock word) */
	uint64_t slot_size;             /* capacity of each slot_off[] region */
	uint64_t slot_off[BGR_LINK2_SLOTS];
};

/* The resident header; the writer owns everything in it, readers never write. */
struct bgr_link2_shm {
	uint32_t magic;                 /* BGR_LINK2_MAGIC */
	uint32_t version;               /* BGR_LINK2_VERSION */
	uint32_t state;                 /* BGR_LINK2_STATE_* */
	uint32_t nslots;                /* per surface, BGR_LINK2_SLOTS */
	uint32_t nsurfaces;             /* live entries in surf[] */
	uint32_t reserved;
	uint64_t map_size;              /* the memfd's size, the same value SETUP carries */
	uint64_t publishes;             /* frames published (advisory) */
	uint64_t seq;                   /* reserved for a display seq */
	uint64_t reserved2;
	struct bgr_link2_surface surf[BGR_LINK2_MAX_SURFACES];
};

/* The control messages; one SOCK_SEQPACKET record each. */
struct bgr_link2_hello {
	uint32_t type;                  /* BGR_LINK2_HELLO */
	uint32_t version;               /* BGR_LINK2_VERSION */
	uint32_t flags;                 /* 0 */
	uint32_t reserved;
};

struct bgr_link2_setup {
	uint32_t type;                  /* BGR_LINK2_SETUP */
	uint32_t version;               /* BGR_LINK2_VERSION */
	uint32_t nsurfaces;             /* live entries in the header at send time */
	uint32_t nslots;                /* per surface */
	uint32_t hdr_size;              /* BGR_LINK2_HDR */
	uint32_t reserved;
	uint64_t map_size;              /* the memfd's size */
	uint64_t frame;                 /* publishes counter at send time */
	uint64_t seq;
};

struct bgr_link2_frame {
	uint32_t type;                  /* BGR_LINK2_FRAME */
	uint32_t surface_id;
	uint32_t slot;                  /* this layer's slot holding frame (0..BGR_LINK2_SLOTS-1) */
	uint32_t reserved;
	uint64_t frame;
	uint64_t epoch;
};

/* The presenter took {surface_id, frame, epoch}; no slot number crosses this boundary. */
struct bgr_link2_ack {
	uint32_t type;                  /* BGR_LINK2_ACK */
	uint32_t surface_id;
	uint64_t frame;
	uint64_t epoch;
};

struct bgr_link2_unmap {
	uint32_t type;                  /* BGR_LINK2_UNMAP */
	uint32_t surface_id;
	uint64_t epoch;
};

struct bgr_link2_bye {
	uint32_t type;                  /* BGR_LINK2_BYE */
	uint32_t reason;                /* BGR_LINK2_BYE_* */
};

#ifdef __cplusplus
#define BGR_LINK2_ASSERT(c, m) static_assert(c, m)
#else
#define BGR_LINK2_ASSERT(c, m) _Static_assert(c, m)
#endif

BGR_LINK2_ASSERT(sizeof(struct bgr_link2_shm) <= BGR_LINK2_HDR, "viewer link v2: header fits its page");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_surface) == 88, "viewer link v2: surface record");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_hello) == 16, "viewer link v2: HELLO");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_setup) == 48, "viewer link v2: SETUP");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_frame) == 32, "viewer link v2: FRAME");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_ack) == 24, "viewer link v2: ACK");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_unmap) == 16, "viewer link v2: UNMAP");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_bye) == 8, "viewer link v2: BYE");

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
