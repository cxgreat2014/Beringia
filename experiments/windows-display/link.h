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
#ifndef BERINGIA_LINK_H
#define BERINGIA_LINK_H

#include <stddef.h>
#include <stdint.h>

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

#endif /* BERINGIA_LINK_H */
