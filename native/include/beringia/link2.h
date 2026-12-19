/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * viewer link v2: the frame bus from beringia-gpud to beringia-relay, for the desktop and the captured windows.
 *
 * Surface 0 is the desktop: gpud's display ring (the frames WindowServer presents on display 1) is published here as
 * surface 0. Surfaces with other ids are windows the capture agent streams (Route C), id = the window's IOSurface id,
 * which is never 0. A frame is never overwritten before the relay ACKed it, so the relay always copies a whole one:
 *
 *   display ring / capture registry -> gpud's publish (crates/gpud/src/display/link2.rs)
 *        |
 *        v
 *   one memfd holding a 4 KiB header with a table of up to 17 surfaces, each with two slots
 *        |
 *        v  SCM_RIGHTS: the memfd, once per SETUP
 *   relay: maps it, copies a FRAME's slot, sends ACK {surface_id, frame, epoch} over the socket
 *
 * The ACK never carries a slot: the slot number is local to this layer's pool, and the server finds
 * which of its two slots holds {surface_id, frame, epoch}. A slot is reused only after its frame was
 * ACKed; a duplicate, late or mismatched ACK is counted (ignored_acks) and frees nothing. Keyboard and pointer
 * records go the other way (INPUT): gpud writes them to the instance's input device.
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
 *   client -> server  INPUT { surface_id } + an input event   a key, pointer or scroll record for the guest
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
 * ACK can never free a frame another viewer is still copying. A disconnected viewer's frames stay in
 * flight for the next connection to ACK, as described above.
 *
 * Geometry and format
 * -------------------
 * Each surface carries its own width/height/stride/format (the display's or the capture frame's). Only
 * BGR_LINK2_FMT_BGRA is defined: IOSurface 'BGRA' (0x42475241) is B,G,R,X in memory, the same bytes as
 * wl_shm's XRGB8888. stride must be at least width * 4.
 *
 * Surface lifecycle
 * -----------------
 * - A publish with a new surface_id allocates a table entry (up to BGR_LINK2_MAX_SURFACES; one entry is kept for
 *   the desktop, so the windows have 16).
 * - The desktop's frames come from the display ring, which never waits: when both of surface 0's slots are still
 *   in flight (the window is minimized or hung), the frame is dropped and counted, and the next one is published
 *   once an ACK frees a slot.
 * - A publish with another epoch for a known surface is a resize or a new stream: the old epoch's slots
 *   are released and never presented (their ACKs are mismatched and ignored).
 * - the daemon's unmap withdraws a surface: its slots are released, its table entry is cleared, its
 *   pool region returns to the free list (a later publish of any surface reuses those bytes, so
 *   unmap/create churn does not grow the memfd) and every viewer is told with UNMAP. A later publish of
 *   that surface_id (a new epoch) makes it live again.
 * - A viewer disconnect leaves in-flight frames in place: the next viewer's SETUP is followed by a
 *   replay FRAME for each of them, and its ACKs release them (and reach A3). Upstream, A3's STALLED
 *   deadline bounds a link that never reconnects.
 *
 * Who may connect
 * ---------------
 * The socket is 0600, and SO_PEERCRED must be uid 0 or the daemon's uid. Its path is per instance: in /mnt/wslg
 * (beringia-vail2.sock, beringia-vail2-N.sock), where WSLg's system distribution, which runs the relay, sees it
 * (crates/gpud/src/display/link2.rs's socket_path).
 */
#ifndef BERINGIA_LINK2_H
#define BERINGIA_LINK2_H

#include <stddef.h>
#include <stdint.h>

#include "beringia/abi.h"

#define BGR_LINK2_MAGIC         0x324c4742u     /* "BGL2" */
/* Wire version. 4 since the desktop became surface 0 (17 table entries) and INPUT was added; 5 since the surface record carries
 * its frame's time. The surface record
 * moves in lockstep with VAIL v2's (vail2.h): bump this and VAIL2_VERSION together, so an older peer is refused by
 * the version check instead of misreading the table. */
#define BGR_LINK2_VERSION       5

#define BGR_LINK2_HDR           4096u           /* the resident header's page */
#define BGR_LINK2_MAX_SURFACES  17u             /* the desktop and 16 windows */
#define BGR_LINK2_DESKTOP       0u              /* the desktop's surface id */
#define BGR_LINK2_DISPLAY2      0xffffffd2u     /* display 2, the borderless windows' virtual display: never an
                                                   IOSurface id (those count up from 1) */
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
#define BGR_LINK2_INPUT         7u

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
	uint64_t time;                  /* capture_frame_meta::display_time of the published frame; for display 2 the
	                                 * machine's time-stamp counter when its canvas was first drawn into (0: none) */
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

/* The relay took {surface_id, frame, epoch}; no slot number crosses this boundary. */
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

/* A keyboard, pointer or scroll record for the guest, as the window took it (abi.h's struct beringia_input_event:
 * type BERINGIA_INPUT_KEY, _POINTER or _SCROLL). gpud checks it and writes the event to the instance's input device;
 * surface_id is the surface the window showed (informational). */
struct bgr_link2_input {
	uint32_t type;                  /* BGR_LINK2_INPUT */
	uint32_t surface_id;
	uint64_t reserved;              /* 0 */
	struct beringia_input_event event;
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
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_surface) == 96, "viewer link v2: surface record");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_hello) == 16, "viewer link v2: HELLO");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_setup) == 48, "viewer link v2: SETUP");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_frame) == 32, "viewer link v2: FRAME");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_ack) == 24, "viewer link v2: ACK");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_unmap) == 16, "viewer link v2: UNMAP");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_bye) == 8, "viewer link v2: BYE");
BGR_LINK2_ASSERT(sizeof(struct bgr_link2_input) == 48, "viewer link v2: INPUT");

#endif /* BERINGIA_LINK2_H */
