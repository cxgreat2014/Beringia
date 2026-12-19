/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * VAIL v2: one shared-memory section holding the desktop and the captured windows, 2 slots each.
 *
 * beringia-relay (crates/relay) writes it in WSLg's system distribution, where /mnt/shared_memory is the virtiofs
 * DAX window Windows maps as the section WSL\<VM>\wslg\<name>; beringia-windows (crates/windows) reads it. Surface 0
 * is the desktop (gpud's display, viewer link v2's surface 0), the others are the captured windows. The layout:
 *
 *   0x0000  struct vail2_global                64 B, inside a zeroed 4 KiB first page
 *   0x0040  struct vail2_surface surface[17]   17 * 128 B, ends at 0x08c0
 *   0x1000  slots, at the per-surface slot_off[] offsets
 *
 * Every slot begins on a 4 KiB boundary and is align4k(stride * height) bytes, so a surface owns two
 * contiguous, page-aligned slots. The whole section is at most VAIL2_MAX_BYTES (256 MiB).
 *
 * Writer (the relay): for each FRAME it copies the pixels into one of the surface's FREE slots, then
 * stores latest_frame, latest_slot and bumps publish_seq (the seqlock word) with release ordering. A
 * slot is FREE only after the reader ACKed its frame; a frame whose ACK frees a slot is forwarded
 * upstream as {surface_id, frame, epoch}. The one exception is the relay's 500 ms stall policy
 * (--stall-ms, mirroring gpud's STALLED): a slot whose frame the reader has not ACKed for that
 * long is released to the free list anyway and its frame is forwarded as a release, so a crashed or
 * hung reader cannot pin the section forever. It is not presented afterwards.
 *
 * Reader (beringia-windows): loads publish_seq with acquire, reads latest_frame/latest_slot,
 * copies/presents that slot, loads publish_seq again; a changed word means a publish was in flight and
 * the read is retried. It then sends a 32-byte struct vail2_control ACK. Input travels the same
 * channel as 64-byte struct vail2_input records (a control header plus the guest's 32-byte
 * struct beringia_input_event, native/include/beringia/abi.h); the relay passes the event up viewer link v2
 * (BGR_LINK2_INPUT) and gpud writes it to the instance's input device. The control channel is
 * AF_VSOCK in production; the relay also accepts an AF_UNIX test endpoint with the same records.
 *
 * The bytes are native-endian: both ends are x86_64 on the same machine.
 */
#ifndef BERINGIA_VAIL2_H
#define BERINGIA_VAIL2_H

#include <stddef.h>
#include <stdint.h>

#include "beringia/abi.h"

#define VAIL2_MAGIC             0x4c494156u     /* "VAIL" in little endian */
/* Wire version. 4 since the desktop became surface 0 (the table grew to 17 entries) and the input record became
 * abi.h's struct beringia_input_event; 5 since the surface record carries its frame's time. The surface record moves in lockstep with viewer link v2's (link2.h): bump
 * this and BGR_LINK2_VERSION together, so an older peer is refused instead of misreading the table. */
#define VAIL2_VERSION           5u
#define VAIL2_MAX_SURFACES      17u             /* surface 0 (the desktop) and 16 windows */
#define VAIL2_DESKTOP           0u              /* the desktop's surface id */
#define VAIL2_DISPLAY2          0xffffffd2u     /* display 2 (link2.h's BGR_LINK2_DISPLAY2) */
#define VAIL2_SLOTS             2u              /* per surface: one shown, one being filled/copied */
#define VAIL2_MAX_BYTES         (256u << 20)    /* the whole section, header page included */

#define VAIL2_GLOBAL_BYTES      64u
#define VAIL2_SURFACE_OFF       0x40u
#define VAIL2_SURFACE_BYTES     128u
#define VAIL2_DATA_OFF          0x1000u

/* struct vail2_surface::flags */
#define VAIL2_SURFACE_LIVE      1u

/* struct vail2_control::type */
#define VAIL2_CONTROL_TRIGGER   1u              /* reserved: "show now" for a timer-driven presenter */
#define VAIL2_CONTROL_ACK       2u              /* the reader took {surface_id, frame, epoch} */
#define VAIL2_CONTROL_STOP      3u              /* stop writing the section */
#define VAIL2_CTRL_INPUT        4u              /* a 64 B input record: vail2_control + beringia_input_event */

/* IOSurface 'BGRA' (0x42475241) is B,G,R,X in memory: the same bytes as XRGB8888. */
#define VAIL2_FMT_BGRA          0x42475241u

/*
 * The section's first 64 bytes. surfaces is the number of live surface records, stop is set when a
 * STOP control arrived (the section is frozen), control_seq counts the control records (ACK, STOP
 * and INPUT) processed, and publishes counts the frames copied into a slot.
 */
struct vail2_global {
	uint32_t magic;                 /* VAIL2_MAGIC */
	uint32_t version;               /* VAIL2_VERSION */
	uint32_t surfaces;              /* live entries in surface[] */
	uint32_t stop;                  /* VAIL2_CONTROL_STOP was received */
	uint64_t control_seq;           /* ACK and STOP controls processed */
	uint64_t publishes;             /* frames copied into a slot */
	uint64_t bytes;                 /* the section's size (<= VAIL2_MAX_BYTES) */
	uint64_t reserved[3];
};

/*
 * One surface. publish_seq is the seqlock word: odd while the writer is copying into a slot, even when
 * latest_frame/latest_slot name a stable slot. The reader retries when it changes. slot_size is the
 * capacity of each slot (>= stride * height, page aligned).
 */
struct vail2_surface {
	uint32_t id;                    /* the surface id: VAIL2_DESKTOP or a capture surface_id */
	uint32_t window_id;             /* capture_frame_meta::window_id */
	int32_t window_x;               /* guest window's top-left, screen points (capture_frame_meta::window_x) */
	int32_t window_y;
	uint64_t epoch;                 /* changes on a resize or a new capture stream */
	uint32_t width;
	uint32_t height;
	uint32_t stride;                /* bytes per row */
	uint32_t format;                /* VAIL2_FMT_BGRA */
	uint64_t latest_frame;          /* the frame in latest_slot */
	uint32_t latest_slot;           /* 0..VAIL2_SLOTS-1 */
	uint32_t flags;                 /* VAIL2_SURFACE_LIVE while the surface is in the section */
	uint64_t slot_off[VAIL2_SLOTS]; /* offsets from the section's base, 4 KiB aligned */
	uint64_t slot_size;             /* capacity of each slot, page aligned */
	uint64_t publish_seq;           /* +2 per publish; odd means a copy is in flight */
	uint64_t time;                  /* bgr_link2_surface::time of latest_frame: for display 2 the machine's
	                                 * time-stamp counter when its canvas was first drawn into (0: none) */
	uint64_t reserved[4];
};

/* The reader -> relay control message; 32 bytes, one write per record. */
struct vail2_control {
	uint32_t type;                  /* VAIL2_CONTROL_* / VAIL2_CTRL_INPUT */
	uint32_t surface_id;
	uint32_t reserved;              /* 0 */
	uint32_t reserved2;             /* 0 */
	uint64_t frame;
	uint64_t epoch;
};

/* The 64-byte reader -> relay record on the control channel; the event as the guest reads it (abi.h: type
 * BERINGIA_INPUT_KEY, _POINTER or _SCROLL, pointer x/y on the HID axes 0..32767). */
struct vail2_input {
	struct vail2_control control;   /* type = VAIL2_CTRL_INPUT, surface_id = the surface it was aimed at */
	struct beringia_input_event event;
};

static inline uint64_t vail2_align4k(uint64_t n)
{
	return (n + 4095u) & ~(uint64_t)4095u;
}

#if defined(__cplusplus)
#define VAIL2_ASSERT(c, m) static_assert(c, m)
#else
#define VAIL2_ASSERT(c, m) _Static_assert(c, m)
#endif

VAIL2_ASSERT(sizeof(struct vail2_global) == VAIL2_GLOBAL_BYTES, "VAIL v2: global header");
VAIL2_ASSERT(sizeof(struct vail2_surface) == VAIL2_SURFACE_BYTES, "VAIL v2: surface record");
VAIL2_ASSERT(offsetof(struct vail2_surface, window_x) == 8, "VAIL v2: surface window_x offset");
VAIL2_ASSERT(offsetof(struct vail2_surface, window_y) == 12, "VAIL v2: surface window_y offset");
VAIL2_ASSERT(sizeof(struct vail2_control) == 32, "VAIL v2: control message");
VAIL2_ASSERT(sizeof(struct beringia_input_event) == 32, "VAIL v2: input event");
VAIL2_ASSERT(sizeof(struct vail2_input) == 64, "VAIL v2: input record");
VAIL2_ASSERT(offsetof(struct vail2_input, event) == 32, "VAIL v2: input event offset");
VAIL2_ASSERT(VAIL2_SURFACE_OFF + VAIL2_MAX_SURFACES * VAIL2_SURFACE_BYTES <= VAIL2_DATA_OFF,
	     "VAIL v2: the surface table ends before the slot area");
VAIL2_ASSERT(VAIL2_SURFACE_OFF >= VAIL2_GLOBAL_BYTES, "VAIL v2: the global header precedes the table");

#endif /* BERINGIA_VAIL2_H */
