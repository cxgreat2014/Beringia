// SPDX-License-Identifier: GPL-2.0-only
/*
 * vail-relay2: relay viewer-link v2 frames into a VAIL v2 section.
 *
 *   beringia-gpud --viewer-link v2--> vail-relay2 --VAIL v2 section--> Windows presenter
 *                                          ^                              |
 *                                          +---- 32 B ACK/STOP control ---+
 *
 * The relay is the single viewer of the v2 link (B1's server serves one presenter): it maps the
 * link's memfd on SETUP, copies each FRAME's slot into one of the surface's two VAIL slots, updates
 * the VAIL surface record (latest_frame/latest_slot under the publish_seq seqlock) and, when the
 * presenter ACKs {surface_id, frame, epoch}, frees the VAIL slot holding that frame and forwards the
 * ACK upstream. A duplicate, late or wrong-epoch ACK frees nothing and is not forwarded. UNMAP
 * clears the surface's record and returns its bytes to the section's free list. STOP freezes the
 * section: later frames are not written.
 *
 * The section is a file the Windows side opens as a named shared-memory object (the v1 relay's
 * /mnt/shared_memory convention). It is created at --section-bytes (at most VAIL2_MAX_BYTES, default
 * the whole 256 MiB) and the relay's own slot allocator never places a slot beyond it, so a surface
 * that does not fit is refused whole (refused_surfaces), not half-written.
 *
 * Control transport
 * -----------------
 * Production is AF_VSOCK --port N, one 32-byte struct vail2_control per record (the Windows presenter
 * connects to the guest's vsock). A WSL user distro has no vsock loopback, so tests may pass
 * --control PATH to accept the same 32-byte records from an AF_UNIX/SOCK_STREAM socket instead; this
 * is a test affordance, not a second production protocol.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/vm_sockets.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#include "viewer_link2.h"
#include "vail_pool_v2.h"

#define RELAY_MAX_FREE 64

static volatile sig_atomic_t quit;

static void on_signal(int signal_number)
{
	quit = signal_number;
}

static uint64_t monotonic_ns(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

static void relay_err(char *err, size_t errlen, const char *fmt, ...)
{
	va_list ap;

	if (!err || !errlen)
		return;
	va_start(ap, fmt);
	vsnprintf(err, errlen, fmt, ap);
	va_end(ap);
}

/* The uid the daemon may run as besides root, from its device node (v1's rule). */
static uid_t run_owner(int instance)
{
	char path[64], suffix[12] = "";
	struct stat st;

	if (instance)
		snprintf(suffix, sizeof(suffix), "%d", instance);
	snprintf(path, sizeof(path), "/dev/beringia-gpu%s", suffix);
	if (stat(path, &st) == 0)
		return st.st_uid;
	return getuid();
}

/* ---- the VAIL v2 section ---- */

struct relay_free_region {
	uint64_t off;
	uint64_t size;
};

/* The relay's own view of one VAIL surface record; vail[idx] mirrors it. */
struct relay_surface {
	int used;
	int refused;                    /* the surface does not fit: its frames are dropped whole */
	int live;                       /* the section has a record for it (counted in nsurfaces) */
	uint32_t id;
	uint64_t epoch;
	uint64_t slot_cap;              /* capacity of each of the two slots */
	uint64_t region_off;
	uint64_t region_size;
	uint64_t slot_off[VAIL2_SLOTS];
	uint64_t busy[VAIL2_SLOTS];     /* the frame in flight in this slot, 0 when FREE */
	uint64_t busy_epoch[VAIL2_SLOTS];
	uint64_t busy_ns[VAIL2_SLOTS];  /* CLOCK_MONOTONIC when the slot was filled (stall policy) */
};

struct relay {
	struct bgr_link2_client *link;
	int control;
	int control_listener;
	uint8_t *base;
	size_t bytes;
	int section_fd;
	struct vail2_global *global;
	struct vail2_surface *vail;     /* base + VAIL2_SURFACE_OFF */
	struct relay_surface surf[VAIL2_MAX_SURFACES];
	unsigned nsurfaces;
	uint64_t next_off;
	struct relay_free_region free_regions[RELAY_MAX_FREE];
	int nfree;
	int stopped;
	int link_gone;
	int result;
	uint64_t stall_ns;              /* an unACKed slot older than this is released (A3's STALLED) */
	/* counters printed in VAIL2_RELAY_STATS / VAIL2_RELAY_DONE */
	uint64_t published;
	uint64_t acks;
	uint64_t ignored;
	uint64_t dropped;
	uint64_t refused;
	uint64_t refused_surfaces;
	uint64_t stopped_frames;
	uint64_t released;              /* frames ACKed upstream without the presenter seeing them */
	uint64_t stalled;               /* slots released because the presenter did not ACK */
	uint64_t control_seq;
	uint64_t setups;
	uint64_t unmaps;
	uint64_t control_connects;
	uint64_t ack_errors;
	/* input events forwarded to --input-device */
	int input_fd;                   /* opened on the first input record */
	const char *input_device;
	int input_open_error;           /* the one-shot open diagnostic was printed */
	uint64_t inputs;
	uint64_t input_invalid;
	uint64_t input_errors;
};

static struct relay_surface *relay_surface_find(struct relay *r, uint32_t id)
{
	unsigned i;

	for (i = 0; i < VAIL2_MAX_SURFACES; i++)
		if (r->surf[i].used && r->surf[i].id == id)
			return &r->surf[i];
	return NULL;
}

static void relay_region_coalesce(struct relay *r)
{
	int i, j, merged = 1;

	while (merged) {
		merged = 0;
		for (i = 0; i < r->nfree && !merged; i++)
			for (j = i + 1; j < r->nfree; j++) {
				struct relay_free_region *a = &r->free_regions[i];
				struct relay_free_region *b = &r->free_regions[j];

				if (a->off + a->size == b->off) {
					a->size += b->size;
				} else if (b->off + b->size == a->off) {
					a->off = b->off;
					a->size += b->size;
				} else {
					continue;
				}
				r->free_regions[j] = r->free_regions[--r->nfree];
				merged = 1;
				break;
			}
	}
	for (;;) {
		int tail = -1;

		for (i = 0; i < r->nfree; i++)
			if (r->free_regions[i].off + r->free_regions[i].size == r->next_off) {
				tail = i;
				break;
			}
		if (tail < 0)
			break;
		r->next_off = r->free_regions[tail].off;
		r->free_regions[tail] = r->free_regions[--r->nfree];
	}
}

/* A freed region may be the room a refused surface was waiting for; its next FRAME retries. */
static void relay_refused_retry(struct relay *r)
{
	unsigned i;

	for (i = 0; i < VAIL2_MAX_SURFACES; i++)
		if (r->surf[i].used && r->surf[i].refused)
			r->surf[i].refused = 0;
}

static void relay_region_free(struct relay *r, uint64_t off, uint64_t size)
{
	int i;

	if (!size)
		return;
	if (r->nfree == RELAY_MAX_FREE) {
		for (i = 0; i < r->nfree; i++) {
			struct relay_free_region *f = &r->free_regions[i];

			if (f->off + f->size == off) {
				f->size += size;
				goto freed;
			}
			if (off + size == f->off) {
				f->off = off;
				f->size += size;
				goto freed;
			}
		}
		return;                 /* full: leave the bytes reserved */
	}
	r->free_regions[r->nfree].off = off;
	r->free_regions[r->nfree].size = size;
	r->nfree++;
freed:
	relay_region_coalesce(r);
	relay_refused_retry(r);
}

/* Reserve need bytes inside the section; *size is what was reserved. 0 or -ENOSPC. */
static int relay_region_alloc(struct relay *r, uint64_t need, uint64_t *off, uint64_t *size)
{
	int i;

	for (i = 0; i < r->nfree; i++) {
		struct relay_free_region *f = &r->free_regions[i];

		if (f->size < need)
			continue;
		*off = f->off;
		if (f->size >= need + VAIL2_DATA_OFF) {
			f->off += need;
			f->size -= need;
			*size = need;
		} else {
			*size = f->size;
			r->free_regions[i] = r->free_regions[--r->nfree];
		}
		return 0;
	}
	if (need > r->bytes || r->next_off > r->bytes - need)
		return -ENOSPC;
	*off = r->next_off;
	*size = need;
	r->next_off += need;
	return 0;
}

/* Give the surface two slots of at least slot_size bytes; 0 or -ENOSPC. */
static int relay_surface_space(struct relay *r, struct relay_surface *rs, uint64_t slot_size)
{
	uint64_t need = VAIL2_SLOTS * slot_size, off, size;
	int ret;

	if (rs->slot_cap >= slot_size && rs->region_size)
		return 0;
	if (rs->region_size) {
		relay_region_free(r, rs->region_off, rs->region_size);
		rs->region_off = 0;
		rs->region_size = 0;
		rs->slot_cap = 0;
	}
	ret = relay_region_alloc(r, need, &off, &size);
	if (ret < 0)
		return ret;
	rs->region_off = off;
	rs->region_size = size;
	rs->slot_cap = slot_size;
	rs->slot_off[0] = off;
	rs->slot_off[1] = off + slot_size;
	return 0;
}

/* Forget every in-flight frame of the surface: a new epoch invalidates them all, and a new geometry
 * gets a fresh chance to fit the section. */
static void relay_surface_new_epoch(struct relay_surface *rs, uint64_t epoch)
{
	unsigned i;

	for (i = 0; i < VAIL2_SLOTS; i++) {
		rs->busy[i] = 0;
		rs->busy_epoch[i] = 0;
		rs->busy_ns[i] = 0;
	}
	rs->refused = 0;
	rs->epoch = epoch;
}

/* Hand a frame the relay will never present back to the daemon: the ACK is a buffer release. */
static void relay_release(struct relay *r, uint32_t surface_id, uint64_t frame, uint64_t epoch)
{
	if (bgr_link2_client_ack(r->link, surface_id, frame, epoch) < 0)
		r->ack_errors++;
	else
		r->released++;
}

/*
 * A presenter that stops ACKing must not pin both slots forever (A3 gives a surface 500 ms before it
 * is STALLED). Release the oldest unACKed slot upstream and let a fresh frame take it. The presenter
 * loses its copy guarantee for that slot; its seqlock retry sees the next publish.
 */
static void relay_expire_stalls(struct relay *r)
{
	uint64_t now = monotonic_ns();
	unsigned i, k;

	for (i = 0; i < VAIL2_MAX_SURFACES; i++) {
		struct relay_surface *rs = &r->surf[i];

		if (!rs->used)
			continue;
		for (k = 0; k < VAIL2_SLOTS; k++) {
			uint64_t frame, epoch;

			if (!rs->busy[k] || !rs->busy_ns[k])
				continue;
			if (now - rs->busy_ns[k] < r->stall_ns)
				continue;
			frame = rs->busy[k];
			epoch = rs->busy_epoch[k];
			rs->busy[k] = 0;
			rs->busy_epoch[k] = 0;
			rs->busy_ns[k] = 0;
			r->stalled++;
			relay_release(r, rs->id, frame, epoch);
		}
	}
}

/* ---- the viewer-link v2 callbacks ---- */

static void relay_on_setup(void *ctx, const void *base, size_t len)
{
	struct relay *r = ctx;

	(void)base;
	(void)len;
	r->setups++;
}

static void relay_on_frame(void *ctx, const struct bgr_link2_frame *f,
			   const struct capture_frame_meta *m, const void *pixels)
{
	struct relay *r = ctx;
	struct relay_surface *rs;
	struct vail2_surface *vs;
	uint64_t slot_size, seq;
	size_t y;
	unsigned i;
	int slot;

	relay_expire_stalls(r);
	if (r->stopped) {
		r->stopped_frames++;
		return;
	}
	if (!m->width || !m->height || m->stride < (uint64_t)m->width * 4 ||
	    m->format != VAIL2_FMT_BGRA || (uint64_t)m->height > VAIL2_MAX_BYTES / m->stride) {
		r->refused++;
		relay_release(r, f->surface_id, f->frame, f->epoch);
		return;
	}
	slot_size = vail2_align4k((uint64_t)m->stride * m->height);

	rs = relay_surface_find(r, f->surface_id);
	if (!rs) {
		for (i = 0; i < VAIL2_MAX_SURFACES; i++)
			if (!r->surf[i].used) {
				rs = &r->surf[i];
				break;
			}
		if (!rs) {
			r->refused++;
			relay_release(r, f->surface_id, f->frame, f->epoch);
			return;
		}
		memset(rs, 0, sizeof(*rs));
		rs->used = 1;
		rs->id = f->surface_id;
		rs->epoch = f->epoch;
	}
	if (rs->epoch != f->epoch)
		relay_surface_new_epoch(rs, f->epoch);
	if (rs->refused) {
		r->refused++;
		relay_release(r, f->surface_id, f->frame, f->epoch);
		return;
	}
	if (slot_size > rs->slot_cap) {
		/* moving the region would strand a frame the presenter may still be reading */
		for (i = 0; i < VAIL2_SLOTS; i++)
			if (rs->busy[i]) {
				r->dropped++;
				relay_release(r, f->surface_id, f->frame, f->epoch);
				return;
			}
	}
	if (relay_surface_space(r, rs, slot_size) < 0) {
		if (rs->live) {
			/* a resize that no longer fits withdraws the old, smaller record whole */
			memset(&r->vail[rs - r->surf], 0, sizeof(r->vail[0]));
			if (r->nsurfaces)
				r->nsurfaces--;
			rs->live = 0;
			__atomic_store_n(&r->global->surfaces, r->nsurfaces, __ATOMIC_RELEASE);
		}
		if (!rs->refused) {
			rs->refused = 1;
			r->refused_surfaces++;
		}
		r->refused++;
		relay_release(r, f->surface_id, f->frame, f->epoch);
		return;
	}
	slot = -1;
	for (i = 0; i < VAIL2_SLOTS; i++)
		if (!rs->busy[i]) {
			slot = (int)i;
			break;
		}
	if (slot < 0) {
		r->dropped++;           /* the presenter has not ACKed either slot */
		relay_release(r, f->surface_id, f->frame, f->epoch);
		return;
	}

	vs = &r->vail[rs - r->surf];
	/* the seqlock word first (odd: a publish is in flight), then the data, then the word again */
	seq = __atomic_load_n(&vs->publish_seq, __ATOMIC_RELAXED);
	__atomic_store_n(&vs->publish_seq, seq + 1, __ATOMIC_RELEASE);
	vs->id = f->surface_id;
	vs->window_id = m->window_id;
	vs->window_x = m->window_x;
	vs->window_y = m->window_y;
	vs->epoch = f->epoch;
	vs->width = m->width;
	vs->height = m->height;
	vs->stride = m->stride;
	vs->format = m->format;
	vs->flags = VAIL2_SURFACE_LIVE;
	vs->slot_off[0] = rs->slot_off[0];
	vs->slot_off[1] = rs->slot_off[1];
	vs->slot_size = rs->slot_cap;
	for (y = 0; y < m->height; y++)
		memcpy(r->base + rs->slot_off[slot] + y * m->stride,
		       (const uint8_t *)pixels + y * m->stride, m->stride);
	__atomic_store_n(&vs->latest_frame, f->frame, __ATOMIC_RELEASE);
	__atomic_store_n(&vs->latest_slot, (uint32_t)slot, __ATOMIC_RELEASE);
	__atomic_store_n(&vs->publish_seq, seq + 2, __ATOMIC_RELEASE);

	rs->busy[slot] = f->frame;
	rs->busy_epoch[slot] = f->epoch;
	rs->busy_ns[slot] = monotonic_ns();
	if (!rs->live) {
		rs->live = 1;
		r->nsurfaces++;
	}
	r->published++;
	__atomic_store_n(&r->global->publishes, r->published, __ATOMIC_RELAXED);
	__atomic_store_n(&r->global->surfaces, r->nsurfaces, __ATOMIC_RELEASE);
}

static void relay_on_unmap(void *ctx, uint32_t surface_id, uint64_t epoch)
{
	struct relay *r = ctx;
	struct relay_surface *rs;

	rs = relay_surface_find(r, surface_id);
	if (!rs || rs->epoch != epoch)
		return;                 /* a stale UNMAP never withdraws a newer epoch */
	memset(&r->vail[rs - r->surf], 0, sizeof(r->vail[0]));
	if (rs->region_size)
		relay_region_free(r, rs->region_off, rs->region_size);
	if (rs->live && r->nsurfaces)
		r->nsurfaces--;
	memset(rs, 0, sizeof(*rs));
	r->unmaps++;
	__atomic_store_n(&r->global->surfaces, r->nsurfaces, __ATOMIC_RELEASE);
}

/* ---- the presenter's control records ---- */

static void relay_handle_control(struct relay *r, const struct vail2_control *m)
{
	struct relay_surface *rs;
	unsigned i;

	if (m->type == VAIL2_CONTROL_STOP) {
		r->stopped = 1;
		__atomic_store_n(&r->global->stop, 1, __ATOMIC_RELEASE);
		goto out;
	}
	if (m->type != VAIL2_CONTROL_ACK) {
		r->ignored++;
		goto out;
	}
	rs = relay_surface_find(r, m->surface_id);
	if (!rs || rs->refused || rs->epoch != m->epoch) {
		r->ignored++;           /* unknown surface, a forgotten epoch, or a refused surface */
		goto out;
	}
	for (i = 0; i < VAIL2_SLOTS; i++) {
		if (rs->busy[i] == m->frame && rs->busy_epoch[i] == m->epoch) {
			rs->busy[i] = 0;
			rs->busy_epoch[i] = 0;
			rs->busy_ns[i] = 0;
			r->acks++;
			/* the slot is free before the daemon may reuse its own: ACK upstream now */
			if (bgr_link2_client_ack(r->link, m->surface_id, m->frame, m->epoch) < 0)
				r->ack_errors++;
			goto out;
		}
	}
	r->ignored++;                   /* duplicate or late: this pool no longer holds the frame */
out:
	r->control_seq++;
	__atomic_store_n(&r->global->control_seq, r->control_seq, __ATOMIC_RELAXED);
}

/* ---- the presenter's input records ---- */

/*
 * The embedded input_event_wire is validated before it is written: a malformed record must not put
 * four random bytes into the guest's HID ring. The relay writes the event's 32 bytes verbatim.
 */
static int relay_input_valid(const struct input_event_wire *ev)
{
	if (ev->type == VAIL2_INPUT_KEY) {
		if (!ev->code || ev->code > 0xE7u || ev->down > 1)
			return 0;
		if (ev->x || ev->y || ev->buttons)
			return 0;
	} else if (ev->type == VAIL2_INPUT_POINTER) {
		if (ev->x < -1 || ev->x > 32767 || ev->y < -1 || ev->y > 32767)
			return 0;
		if (ev->down)
			return 0;
		if (ev->buttons != VAIL2_INPUT_KEEP && (ev->buttons & ~7u))
			return 0;
	} else if (ev->type == VAIL2_INPUT_SCROLL) {
		if (ev->code || ev->buttons || ev->down)
			return 0;
	} else {
		return 0;
	}
	return 1;
}

static void relay_input_write(struct relay *r, const struct input_event_wire *ev)
{
	ssize_t n;

	if (r->input_fd < 0) {
		/* O_NONBLOCK: a FIFO with no reader must not stop the control loop (open would block). */
		r->input_fd = open(r->input_device, O_WRONLY | O_CLOEXEC | O_NONBLOCK);
		if (r->input_fd < 0) {
			if (!r->input_open_error) {
				fprintf(stderr, "vail-relay2: open input device %s: %s\n",
					r->input_device, strerror(errno));
				r->input_open_error = 1;
			}
			r->input_errors++;
			return;
		}
	}
	n = write(r->input_fd, ev, sizeof(*ev));
	if (n == (ssize_t)sizeof(*ev)) {
		r->inputs++;
		return;
	}
	if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
		/* Nothing was written (a record this small is atomic): drop it, keep the fd. */
		r->input_errors++;
		return;
	}
	/* A short write or another error corrupts the event stream: retire the fd rather than append. */
	if (n < 0)
		fprintf(stderr, "vail-relay2: write input device %s: %s\n",
			r->input_device, strerror(errno));
	else
		fprintf(stderr, "vail-relay2: short write to %s (%zd of %zu); closing it\n",
			r->input_device, n, sizeof(*ev));
	close(r->input_fd);
	r->input_fd = -1;
	r->input_open_error = 0;        /* the next event may find a reader again */
	r->input_errors++;
}

static void relay_handle_input(struct relay *r, const struct input_event_wire *ev)
{
	/* V1 input is global HID routing: the control record carries a surface_id, but this relay
	 * writes only the 32-byte event to --input-device and the guest's focused window receives it.
	 * Per-surface targeting (guest-side window activation) is not implemented; the README and the
	 * acceptance note say so, and capture-presenter records the observation. */
	if (!relay_input_valid(ev)) {
		r->input_invalid++;
	} else {
		relay_input_write(r, ev);
	}
	r->control_seq++;
	__atomic_store_n(&r->global->control_seq, r->control_seq, __ATOMIC_RELAXED);
}

/* ---- the control socket ---- */

static int socket_read_all(int fd, void *buffer, size_t size)
{
	unsigned char *p = buffer;

	while (size) {
		ssize_t n = recv(fd, p, size, 0);

		if (n < 0 && errno == EINTR)
			continue;
		if (n <= 0)
			return -1;
		p += n;
		size -= (size_t)n;
	}
	return 0;
}

/* 32-byte control records and 64-byte input records share the channel; the type word picks one.
 * Returns 1 for VAIL2_CTRL_INPUT (event filled), 0 for another control, -1 on close/error. */
static int socket_read_control(int fd, struct vail2_control *message,
			       struct input_event_wire *event)
{
	if (socket_read_all(fd, message, sizeof(*message)))
		return -1;
	if (message->type != VAIL2_CTRL_INPUT)
		return 0;
	if (socket_read_all(fd, event, sizeof(*event)))
		return -1;
	return 1;
}

/* Bind and listen now, so the presenter may connect before the link is up; accept later. */
static int control_listen(const char *unix_path, uint32_t port, char *err, size_t errlen)
{
	int fd;

	if (unix_path) {
		struct sockaddr_un sa;

		if (strlen(unix_path) >= sizeof(sa.sun_path)) {
			relay_err(err, errlen, "control path too long");
			return -1;
		}
		fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
		if (fd < 0) {
			relay_err(err, errlen, "control socket: %s", strerror(errno));
			return -1;
		}
		memset(&sa, 0, sizeof(sa));
		sa.sun_family = AF_UNIX;
		snprintf(sa.sun_path, sizeof(sa.sun_path), "%s", unix_path);
		unlink(unix_path);      /* a test endpoint; a stale node is ours to replace */
		if (bind(fd, (struct sockaddr *)&sa, sizeof(sa)) < 0 || listen(fd, 1) < 0) {
			relay_err(err, errlen, "control bind %s: %s", unix_path, strerror(errno));
			close(fd);
			return -1;
		}
		return fd;
	}
	{
		struct sockaddr_vm address = {
			.svm_family = AF_VSOCK,
			.svm_cid = VMADDR_CID_ANY,
			.svm_port = port,
		};

		fd = socket(AF_VSOCK, SOCK_STREAM | SOCK_CLOEXEC, 0);
		if (fd < 0) {
			relay_err(err, errlen, "AF_VSOCK socket: %s", strerror(errno));
			return -1;
		}
		if (bind(fd, (struct sockaddr *)&address, sizeof(address)) < 0 || listen(fd, 1) < 0) {
			relay_err(err, errlen, "AF_VSOCK listen %u: %s", port, strerror(errno));
			close(fd);
			return -1;
		}
	}
	return fd;
}

/*
 * Take a presenter connection, replacing a stale one. Called only when the listener is readable, so
 * accept() does not block. A crashed presenter is replaced without restarting the relay.
 */
static void relay_control_adopt(struct relay *r)
{
	/* Bounded, so a half-written 32/64-byte record cannot stall the relay (and the link's ACK
	 * path) for long; a presenter that cannot finish a record in this time is treated as gone and
	 * may reconnect. */
	struct timeval timeout = { .tv_sec = 0, .tv_usec = 250000 };
	int fd = accept(r->control_listener, NULL, NULL);

	if (fd < 0) {
		if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR)
			fprintf(stderr, "vail-relay2: control accept: %s\n", strerror(errno));
		return;
	}
	setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout));
	if (r->control >= 0) {
		close(r->control);
		printf("VAIL2_RELAY_CONTROL replaced\n");
	} else {
		printf("VAIL2_RELAY_CONTROL connected\n");
	}
	r->control = fd;
	r->control_connects++;
	fflush(stdout);
}

/* ---- the section file ---- */

static int section_create(const char *file, size_t bytes, struct relay *r, char *err, size_t errlen)
{
	void *base;
	int fd;

	if (bytes < VAIL2_DATA_OFF || bytes > VAIL2_MAX_BYTES) {
		relay_err(err, errlen, "section size %zu is outside %u..%u", bytes, VAIL2_DATA_OFF,
			  VAIL2_MAX_BYTES);
		return -1;
	}
	bytes &= ~(size_t)4095;
	/* a survived section file is stale: a restart with the same --section NAME must succeed */
	unlink(file);
	fd = open(file, O_CREAT | O_EXCL | O_RDWR, S_IRUSR | S_IWUSR);
	if (fd < 0) {
		relay_err(err, errlen, "open %s: %s", file, strerror(errno));
		return -1;
	}
	if (fallocate(fd, 0, 0, (off_t)bytes) < 0 && ftruncate(fd, (off_t)bytes) < 0) {
		relay_err(err, errlen, "size %s: %s", file, strerror(errno));
		close(fd);
		unlink(file);
		return -1;
	}
	base = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (base == MAP_FAILED) {
		relay_err(err, errlen, "mmap %s: %s", file, strerror(errno));
		close(fd);
		unlink(file);
		return -1;
	}
	/* only the header page needs clearing: a slot is written before latest_frame names it */
	memset(base, 0, VAIL2_DATA_OFF);
	r->base = base;
	r->bytes = bytes;
	r->section_fd = fd;
	r->global = base;
	r->vail = (struct vail2_surface *)(r->base + VAIL2_SURFACE_OFF);
	r->global->magic = VAIL2_MAGIC;
	r->global->version = VAIL2_VERSION;
	r->global->bytes = bytes;
	r->next_off = VAIL2_DATA_OFF;
	return 0;
}

/* ---- the relay loop ---- */

static void relay_print_stats(const struct relay *r, const char *tag)
{
	printf("%s published=%llu acks=%llu ignored=%llu dropped=%llu refused=%llu "
	       "refused_surfaces=%llu released=%llu stalled=%llu stopped=%llu surfaces=%u stop=%d "
	       "inputs=%llu input_invalid=%llu input_errors=%llu\n", tag,
	       (unsigned long long)r->published, (unsigned long long)r->acks,
	       (unsigned long long)r->ignored, (unsigned long long)r->dropped,
	       (unsigned long long)r->refused, (unsigned long long)r->refused_surfaces,
	       (unsigned long long)r->released, (unsigned long long)r->stalled,
	       (unsigned long long)r->stopped_frames, r->nsurfaces, r->stopped,
	       (unsigned long long)r->inputs, (unsigned long long)r->input_invalid,
	       (unsigned long long)r->input_errors);
}

static void relay_mainloop(struct relay *r)
{
	uint64_t last_report = monotonic_ns();

	while (!quit) {
		struct pollfd pf[2];
		int control_idx = -1, listener_idx, n = 0, ready, adopted = 0;

		relay_expire_stalls(r);
		if (bgr_link2_client_poll(r->link, 2) < 0) {
			r->link_gone = 1;
			r->result = 1;          /* the daemon died: do not report a clean run */
			break;
		}
		relay_expire_stalls(r);

		if (r->control >= 0) {
			control_idx = n;
			pf[n].fd = r->control;
			pf[n].events = POLLIN;
			pf[n].revents = 0;
			n++;
		}
		listener_idx = n;
		pf[n].fd = r->control_listener;
		pf[n].events = POLLIN;
		pf[n].revents = 0;
		n++;
		ready = poll(pf, (nfds_t)n, 0);
		if (ready < 0) {
			if (errno == EINTR)
				continue;
			r->result = 1;
			break;
		}
		if (ready > 0 && (pf[listener_idx].revents & POLLIN)) {
			relay_control_adopt(r);         /* a new presenter replaces a stale one */
			adopted = 1;
		}
		if (!adopted && control_idx >= 0 &&
		    (pf[control_idx].revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL))) {
			struct vail2_control message;
			struct input_event_wire event;
			int kind = socket_read_control(r->control, &message, &event);

			if (kind < 0) {
				/* the presenter went away: keep relaying and wait for a replacement */
				printf("VAIL2_RELAY_CONTROL closed\n");
				fflush(stdout);
				close(r->control);
				r->control = -1;
			} else if (kind == 1) {
				relay_handle_input(r, &event);
			} else {
				relay_handle_control(r, &message);
			}
		}
		{
			uint64_t now = monotonic_ns();

			if (now - last_report >= 10000000000ull) {
				relay_print_stats(r, "VAIL2_RELAY_STATS");
				fflush(stdout);
				last_report = now;
			}
		}
	}
}

static int parse_u32(const char *text, uint32_t *out)
{
	char *end = NULL;
	unsigned long value;

	errno = 0;
	value = strtoul(text, &end, 0);
	if (errno || !end || end == text || *end || value > 0xfffffffful)
		return -1;
	*out = (uint32_t)value;
	return 0;
}

static int parse_size(const char *text, size_t *out)
{
	char *end = NULL;
	unsigned long long value;

	errno = 0;
	value = strtoull(text, &end, 0);
	if (errno || !end || end == text || *end || value > (unsigned long long)SIZE_MAX)
		return -1;
	*out = (size_t)value;
	return 0;
}

int main(int argc, char **argv)
{
	const char *link_path = NULL;
	const char *mount_path = "/mnt/shared_memory";
	const char *section = NULL;
	const char *object_root = NULL;
	const char *vm_id = NULL;
	const char *control_path = NULL;
	const char *input_device = "/dev/beringia-input";
	char uuid[64];
	char section_name[64];
	char file[4096], object[512];
	char err[256];
	size_t section_bytes = VAIL2_MAX_BYTES;
	uint32_t port = 47839, connect_timeout = 60;
	uint64_t stall_ms = 500;
	int instance = 0, i, listener;
	struct bgr_link2_client_cbs cbs;
	struct relay relay;
	struct sigaction action;
	uint64_t deadline;

	memset(&relay, 0, sizeof(relay));
	relay.control = -1;
	relay.control_listener = -1;
	relay.section_fd = -1;
	relay.input_fd = -1;
	relay.input_device = "/dev/beringia-input";
	for (i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--link") && i + 1 < argc) {
			link_path = argv[++i];
		} else if (!strcmp(argv[i], "--mount") && i + 1 < argc) {
			mount_path = argv[++i];
		} else if (!strcmp(argv[i], "--section") && i + 1 < argc) {
			section = argv[++i];
		} else if (!strcmp(argv[i], "--section-bytes") && i + 1 < argc) {
			if (parse_size(argv[++i], &section_bytes) < 0)
				return 2;
		} else if (!strcmp(argv[i], "--port") && i + 1 < argc) {
			if (parse_u32(argv[++i], &port) < 0)
				return 2;
		} else if (!strcmp(argv[i], "--control") && i + 1 < argc) {
			control_path = argv[++i];
		} else if (!strcmp(argv[i], "--input-device") && i + 1 < argc) {
			input_device = argv[++i];
		} else if (!strcmp(argv[i], "--object-root") && i + 1 < argc) {
			object_root = argv[++i];
		} else if (!strcmp(argv[i], "--instance") && i + 1 < argc) {
			instance = atoi(argv[++i]);
		} else if (!strcmp(argv[i], "--connect-timeout") && i + 1 < argc) {
			uint32_t value;

			if (parse_u32(argv[++i], &value) < 0)
				return 2;
			connect_timeout = value;
		} else if (!strcmp(argv[i], "--stall-ms") && i + 1 < argc) {
			uint32_t value;

			if (parse_u32(argv[++i], &value) < 0)
				return 2;
			stall_ms = value;
		} else if (!strcmp(argv[i], "--vm") && i + 1 < argc) {
			vm_id = argv[++i];
		} else {
			fprintf(stderr,
				"usage: vail-relay2 --link SOCK --section NAME [--port N | --control PATH] "
				"[--mount DIR] [--section-bytes N] [--object-root ROOT] [--vm VM-GUID] "
				"[--instance N] [--connect-timeout SEC] [--stall-ms MS] "
				"[--input-device PATH]\n");
			return 2;
		}
	}
	if (!link_path || port < 1024 || instance < 0 || instance > 999 || connect_timeout < 1 ||
	    stall_ms < 10 || stall_ms > 60000)
		return 2;
	if (!section) {
		int fd = open("/proc/sys/kernel/random/uuid", O_RDONLY);
		ssize_t n = fd < 0 ? -1 : read(fd, uuid + 1, 36);

		if (fd >= 0)
			close(fd);
		if (n != 36)
			return 1;
		uuid[0] = '{';
		uuid[37] = '}';
		uuid[38] = '\0';
		snprintf(section_name, sizeof(section_name), "%s", uuid);
		section = section_name;
	}
	if (snprintf(file, sizeof(file), "%s/%s", mount_path, section) >= (int)sizeof(file)) {
		fprintf(stderr, "vail-relay2: section path too long\n");
		return 1;
	}
	if (object_root) {
		snprintf(object, sizeof(object), "%s\\%s", object_root, section);
	} else {
		if (!vm_id)
			vm_id = getenv("WSL2_VM_ID");
		if (vm_id && *vm_id)
			snprintf(object, sizeof(object), "WSL\\%s\\wslg\\%s", vm_id, section);
		else
			snprintf(object, sizeof(object), "%s", section);
	}

	if (section_create(file, section_bytes, &relay, err, sizeof(err)) < 0) {
		fprintf(stderr, "vail-relay2: %s\n", err);
		return 1;
	}
	listener = control_listen(control_path, port, err, sizeof(err));
	if (listener < 0) {
		fprintf(stderr, "vail-relay2: %s\n", err);
		munmap(relay.base, relay.bytes);
		close(relay.section_fd);
		unlink(file);
		return 1;
	}
	relay.control_listener = listener;
	relay.stall_ns = stall_ms * 1000000ull;
	relay.input_device = input_device;
	printf("VAIL2_RELAY_READY file=%s path=%s bytes=%zu slots=%u surfaces=%u stall_ms=%llu "
	       "input=%s\n",
	       file, object, relay.bytes, VAIL2_SLOTS, VAIL2_MAX_SURFACES,
	       (unsigned long long)stall_ms, input_device);
	fflush(stdout);

	memset(&action, 0, sizeof(action));
	action.sa_handler = on_signal;
	sigaction(SIGINT, &action, NULL);
	sigaction(SIGTERM, &action, NULL);
	signal(SIGPIPE, SIG_IGN);

	deadline = monotonic_ns() + (uint64_t)connect_timeout * 1000000000ull;
	while (!relay.link && !quit && monotonic_ns() < deadline) {
		relay.link = bgr_link2_client_connect(link_path, run_owner(instance), err, sizeof(err));
		if (!relay.link)
			usleep(100000);
	}
	if (!relay.link && !quit) {
		fprintf(stderr, "vail-relay2: %s\n", err);
		relay.result = 1;
		goto done;
	}
	if (relay.link) {
		memset(&cbs, 0, sizeof(cbs));
		cbs.setup = relay_on_setup;
		cbs.frame = relay_on_frame;
		cbs.unmap = relay_on_unmap;
		bgr_link2_client_set_cbs(relay.link, &cbs, &relay);
	}

	relay_mainloop(&relay);

done:
	if (relay.global)
		__atomic_store_n(&relay.global->stop, 1, __ATOMIC_RELEASE);
	relay_print_stats(&relay, "VAIL2_RELAY_STATS");
	printf("VAIL2_RELAY_DONE published=%llu acks=%llu ignored=%llu dropped=%llu refused=%llu "
	       "refused_surfaces=%llu released=%llu stalled=%llu stopped=%llu surfaces=%u stop=%d "
	       "result=%d control_seq=%llu setups=%llu unmaps=%llu control_connects=%llu "
	       "ack_errors=%llu link_gone=%d inputs=%llu input_invalid=%llu input_errors=%llu\n",
	       (unsigned long long)relay.published, (unsigned long long)relay.acks,
	       (unsigned long long)relay.ignored, (unsigned long long)relay.dropped,
	       (unsigned long long)relay.refused, (unsigned long long)relay.refused_surfaces,
	       (unsigned long long)relay.released, (unsigned long long)relay.stalled,
	       (unsigned long long)relay.stopped_frames, relay.nsurfaces, relay.stopped, relay.result,
	       (unsigned long long)relay.control_seq, (unsigned long long)relay.setups,
	       (unsigned long long)relay.unmaps, (unsigned long long)relay.control_connects,
	       (unsigned long long)relay.ack_errors, relay.link_gone,
	       (unsigned long long)relay.inputs, (unsigned long long)relay.input_invalid,
	       (unsigned long long)relay.input_errors);
	fflush(stdout);
	if (relay.input_fd >= 0)
		close(relay.input_fd);
	if (relay.control >= 0)
		close(relay.control);
	if (relay.link)
		bgr_link2_client_destroy(relay.link);
	if (relay.control_listener >= 0)
		close(relay.control_listener);
	if (control_path)
		unlink(control_path);
	if (relay.base)
		munmap(relay.base, relay.bytes);
	if (relay.section_fd >= 0) {
		close(relay.section_fd);
		/* the section belongs to this run; a restart with the same --section NAME starts clean */
		unlink(file);
	}
	return relay.result;
}
