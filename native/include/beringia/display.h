/* SPDX-License-Identifier: MIT */
/*
 * The display ring of ADR 0008 stage 3 (DRAFT, "Stage 3: the present path"): the kernel's own ring, which the display
 * pipe (native/macos/kexts/BeringiaFramebuffer, BeringiaDisplayPipe::submitTransaction) uses to tell beringia-gpud which IOSurface
 * each display transaction shows. Shared by the kext, the host and the daemon, like ring.h, whose framing it uses:
 * guest-to-host messages have proto.h's 24-byte struct xr_hdr and host-to-guest ones its 16-byte struct xr_ans, each
 * with the payload length as the u64 at offset 8, and every message starts 8-byte aligned (ring.h pads a payload whose
 * length is not a multiple of 8 and skips that padding on the way back in).
 *
 * - The kext opens it once, with BERINGIA_GPU_OPEN_DISPLAY in struct beringia_gpu_open's flags. The flag lives in
 *   native/include/beringia/abi.h, beside the struct that owns the field (gpu-linux's review, t13-host.md #1), and this
 *   header includes that one: there is one definition. A host that does not know the flag answers -EINVAL, and the
 *   pipe copies the pixels into the framebuffer as before. The host passes the flag to the daemon in the OPEN record
 *   (native/linux/host/gpu.c's struct beringia_gpu_rec.flags), and the daemon serves that ring itself instead of forking a Metal
 *   serving process for it.
 * - PRESENT: the plane-0 IOSurface of a transaction that went live. The daemon finds the GPU image it keeps for that
 *   IOSurface id and copies it into the viewer's buffer. It answers every PRESENT with PRESENTED, in order.
 * - The kext never waits for an answer: it reads the answers that are there when it sends the next PRESENT. Presents
 *   stay paced by the pipe's 60 Hz VBL, as today. So the daemon never rings this ring (its guest_sleeping stays 0):
 *   nobody may add a wait for an answer without adding that doorbell. (The guest still rings the daemon when it goes
 *   to sleep for data: host_sleeping gets BGR_WAIT_DATA, ring.h.)
 */
#ifndef BERINGIA_GPU_DISPLAY_H
#define BERINGIA_GPU_DISPLAY_H

#ifdef __KERNEL__
#include <linux/types.h>
#else
#include <stdint.h>
#endif
#include "beringia/abi.h"                       /* BERINGIA_GPU_OPEN_DISPLAY, struct beringia_gpu_open */

#define BGR_DISPLAY_VERSION         1       /* this protocol's own; per message rather than per ring (t13-host.md #6) */
/* The op tag, guest to host and in the answer. "PRSD" as a big-endian fourcc value, the convention of the 'BGRA'
 * pixel format below. It is local to this protocol: display.h is its definition, no Apple or xnulinux source sets
 * it. */
#define BGR_DISPLAY_PRESENT         0x50525344u

/* PRESENT.ring's "no device ring known": beringiaGPURingOfTask found none for the presenting task. 0 is a valid ring
 * id (native/linux/host/gpu.c allocates ids from 0), so 0 cannot encode "none". */
#define BGR_DISPLAY_RING_NONE       0xffffffffu

/* PRESENT's flags */
#define BGR_DISPLAY_IN_FB           1u          /* the kext copied this frame into the framebuffer too */

/* PRESENTED's status: this protocol's own vocabulary (nothing in an Apple or xnulinux source defines it) */
#define BGR_DISPLAY_SHOWN           0           /* the daemon had the surface's GPU image and handed it to the viewer */
#define BGR_DISPLAY_UNKNOWN         1           /* no GPU image for that IOSurface id (a CPU-drawn surface): show the fb */
#define BGR_DISPLAY_DROPPED         2           /* a newer PRESENT came before this one was shown */

struct bgr_display_hdr {                        /* guest to host: proto.h's 24-byte xr_hdr, payload length at 8 */
	uint32_t op;                    /* BGR_DISPLAY_PRESENT (xr_hdr.op) */
	uint32_t version;               /* BGR_DISPLAY_VERSION; the daemon ignores a message of another version */
	uint64_t len;                   /* payload bytes: sizeof(struct bgr_display_present) (xr_hdr.len) */
	uint64_t seq;                   /* 1, 2, ...: one per PRESENT, answered in the same order (xr_hdr.req's slot) */
};

/*
 * The scanout surface only. IOAF2's transaction carries a kind and an index per plane: set_transaction_args
 * (IOAF2 0x4b808) fills a plane depending on the kind (0 a resource, 1 an IOSurface, 2 an IOAccelSurface), and
 * getPlaneIOSurface(plane, index) (IOAF2 0x4c6d6) returns the IOSurface of a kind-1 plane. This protocol names
 * plane 0, index 0, and only when that is an IOSurface (BeringiaAccelerator.cpp: txn->getPlaneIOSurface(0, 0)); a
 * resource-backed plane has no IOSurface id and stays on the pipe's framebuffer copy.
 */
struct bgr_display_present {
	uint32_t surface_id;            /* plane 0's IOSurface id (IOSurface::getSurfaceID, global in the guest) */
	uint32_t ring;                  /* the device ring of the task that presents (WindowServer's): the daemon looks the
	                                 * surface up among what that ring's serving process registered. The kext takes the
	                                 * first ring the task has open (beringiaGPURingOfTask); with several, a surface
	                                 * held by another of them misses and stays UNKNOWN. BGR_DISPLAY_RING_NONE: none */
	uint32_t pipe;                  /* the display pipe's index: 0, the only pipe this accelerator makes */
	uint32_t width, height;         /* the surface's */
	uint32_t pixel_format;          /* its IOSurface pixel format (a fourcc, 'BGRA' = 0x42475241) */
	uint32_t bytes_per_row;
	uint32_t seed;                  /* the IOSurface seed the image was made from. The plugin registers the same seed
	                                 * with the image (IOSurfaceGetSeed; xnu_m2v.h's
	                                 * xm2v_texture_display_register). The kext still sends 0 here (it does not
	                                 * read the seed) and the daemon then skips the comparison; the returned kext
	                                 * patch sets p.seed = surface->getLockSeed(), the kernel accessor
	                                 * (IOSurfaceKext 0x108b6) of the word userspace IOSurfaceGetSeed reads. A
	                                 * nonzero seed that differs from the registered image's means the CPU drew
	                                 * the surface since, and the daemon answers UNKNOWN rather than a stale image
	                                 * (t13-host.md #4) */
	uint32_t damage_x, damage_y;    /* what changed since the last PRESENT (IOAF2 getPlaneDirtyRect, 0x4f224); the
	                                 * whole surface when not known */
	uint32_t damage_w, damage_h;
	uint64_t vbl;                   /* the pipe's VBL count when it went live (BeringiaDisplayPipe::fVBLCount) */
	uint64_t guest_ns;              /* the guest's clock (mach_absolute_time in ns) when it went live */
	uint32_t flags;                 /* BGR_DISPLAY_IN_FB */
	uint32_t reserved;
	/* The scanout IOSurface's physical page list: the daemon maps the pixels instead of reading the texture back a
	 * second time (ADR 0008 stage 3, single-readback cut). IOSurface memory is UPL-backed and its first contiguous
	 * run is one 4 KiB page (probed 2026-12-04: seg 4096 of 8294400), so a list, not one PA.
	 * pagelist_pa names pagelist_pages u64 guest physical addresses in one physically contiguous, wired buffer the
	 * kext keeps per surface; the daemon maps the frame through it. Zero when the kext could not build the list (it
	 * then copies the frame into the framebuffer and sets BGR_DISPLAY_IN_FB as before). */
	uint64_t pagelist_pa;
	uint32_t pagelist_pages;
	uint32_t pagelist_reserved;
};

struct bgr_display_ans {                        /* host to guest: proto.h's 16-byte xr_ans, payload length at 8 */
	uint32_t op;                    /* BGR_DISPLAY_PRESENT (the answer is tagged with the op it answers; with status,
	                                 * the two halves of xr_ans.req) */
	uint32_t status;                /* BGR_DISPLAY_SHOWN, _UNKNOWN, _DROPPED */
	uint64_t len;                   /* sizeof(struct bgr_display_presented) (xr_ans.len) */
};

struct bgr_display_presented {
	uint64_t seq;                   /* the PRESENT's seq: answers are written in PRESENT order */
	uint64_t host_ns;               /* CLOCK_MONOTONIC when the viewer's buffer was committed (0: not shown) */
	uint32_t surface_id;            /* the PRESENT's surface id, echoed for correlation (the kext counts seq/host_ns) */
	uint32_t reserved;              /* 0; with surface_id it makes the payload 24 so PRESENTED is 40 (ADR 0008) */
};

#ifdef __cplusplus
static_assert(sizeof(struct bgr_display_hdr) == 24, "display ring: guest-to-host header");
static_assert(__builtin_offsetof(struct bgr_display_hdr, len) == 8, "display ring: len at offset 8");
static_assert(sizeof(struct bgr_display_present) == 88, "display ring: PRESENT");
static_assert(sizeof(struct bgr_display_ans) == 16, "display ring: host-to-guest header");
static_assert(__builtin_offsetof(struct bgr_display_ans, len) == 8, "display ring: len at offset 8");
static_assert(sizeof(struct bgr_display_presented) == 24, "display ring: PRESENTED");
#else
_Static_assert(sizeof(struct bgr_display_hdr) == 24, "display ring: guest-to-host header");
_Static_assert(__builtin_offsetof(struct bgr_display_hdr, len) == 8, "display ring: len at offset 8");
_Static_assert(sizeof(struct bgr_display_present) == 88, "display ring: PRESENT");
_Static_assert(sizeof(struct bgr_display_ans) == 16, "display ring: host-to-guest header");
_Static_assert(__builtin_offsetof(struct bgr_display_ans, len) == 8, "display ring: len at offset 8");
_Static_assert(sizeof(struct bgr_display_presented) == 24, "display ring: PRESENTED");
#endif

#endif /* BERINGIA_GPU_DISPLAY_H */
