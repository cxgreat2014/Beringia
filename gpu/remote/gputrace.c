// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * beringia-gpud's debugging aids, in each serving process: the bridge calls server.c makes are this file's gpud_*
 * functions (gpud.c renames them while it compiles server.c), which note what they do and make the call.
 *
 * - BERINGIA_GPUD_DUMP_LIBS=DIR: each library the guest hands over is written to DIR once, as LENGTH-HASH.metallib.
 * - BERINGIA_GPUD_TRACE=DIR: DIR/ringN-PID.trace, a line for each texture made, written or read back, each pipeline,
 *   render pass (its attachments, load and store actions, clear colours), pipeline set, texture bound, draw, compute
 *   dispatch, blit and commit, with the time in ms since the process began. Objects are numbered in the order they
 *   were made (t12, p3, e40, c7). BERINGIA_GPUD_TRACE_RINGS=0,17 traces those rings alone (default: every ring);
 *   at most BERINGIA_GPUD_TRACE_LINES lines a process (default 3000000).
 * - BERINGIA_GPUD_SNAP=SECONDS[,COUNT] with the trace: from SECONDS after the process began, the textures that each of
 *   the next COUNT command buffers (default 20) renders into, samples or copies are read back once it has completed
 *   and written to DIR/snapN-PID/cC-tT-WxH-fF-ROLE.raw: the texels of level 0, slice 0, rows packed, in the texture's
 *   pixel format F (Metal's number). gpu/remote/scripts/snap2png.py makes PNGs of them.
 * The files hold the guest's content (Apple's libraries, the desktop's pixels): they stay on this machine.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include "xnu_m2v.h"
#include "gputrace.h"

static uint64_t trace_now_ns(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

/* ---- objects and their numbers ---- */

enum kind { K_TEX = 1, K_FN, K_RPSO, K_CPSO, K_CB, K_RENC, K_CENC, K_BENC, K_QUEUE };

struct obj {
	const void *p;
	struct obj *next;
	unsigned int kind;
	unsigned long n;	// its number in the trace
	// a texture
	uint64_t w, h, d, fmt, type, samples, usage, opts, mips;
	unsigned long parent;	// a view's texture, a buffer texture's 0
	// an encoder's command buffer, a command buffer's queue
	const void *owner;
	// a function's name
	char name[96];
};

enum { NBUCKET = 1 << 14 };
static struct obj *table[NBUCKET];
static unsigned long next_n[16];
static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;

static unsigned int bucket(const void *p) { return (unsigned int)(((uintptr_t)p >> 4) * 2654435761u) % NBUCKET; }

static struct obj *find(const void *p, unsigned int kind)
{
	for (struct obj *o = p ? table[bucket(p)] : 0; o; o = o->next)
		if (o->p == p && (!kind || o->kind == kind))
			return o;
	return 0;
}

static struct obj *add(const void *p, unsigned int kind)
{
	struct obj *o;

	if (!p)
		return 0;
	o = calloc(1, sizeof(*o));
	if (!o)
		return 0;
	o->p = p;
	o->kind = kind;
	o->n = ++next_n[kind];
	o->next = table[bucket(p)];
	table[bucket(p)] = o;
	return o;
}

static void drop(const void *p, unsigned int kind)
{
	for (struct obj **q = p ? &table[bucket(p)] : 0; q && *q; q = &(*q)->next)
		if ((*q)->p == p && (*q)->kind == kind) {
			struct obj *o = *q;

			*q = o->next;
			free(o);
			return;
		}
}

static unsigned long num(const void *p, unsigned int kind)
{
	struct obj *o = find(p, kind);

	return o ? o->n : 0;
}

/* ---- the trace ---- */

static FILE *out;
static double flushed;	// when the trace was last written out: a serving process ends with _exit
static int on = -1;	// -1: not decided yet
static unsigned long lines, max_lines = 3000000;
static struct timespec t0;
static Xm2vDevice *device;
static char dir[1024];
static int ring = -1;

static double ms(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (double)(t.tv_sec - t0.tv_sec) * 1e3 + (double)(t.tv_nsec - t0.tv_nsec) / 1e6;
}

void gputrace_begin(int ring_id)
{
	const char *d = getenv("BERINGIA_GPUD_TRACE"), *rings = getenv("BERINGIA_GPUD_TRACE_RINGS"), *l;
	char path[1200];

	clock_gettime(CLOCK_MONOTONIC, &t0);
	ring = ring_id;
	on = 0;
	if (!d || !*d)
		return;
	if (rings && *rings) {	// a list of numbers: is ours in it
		char *end;
		int found = 0;

		for (const char *s = rings; *s; s = *end ? end + 1 : end) {
			long v = strtol(s, &end, 10);

			if (end == s)
				break;
			found |= v == ring_id;
		}
		if (!found)
			return;
	}
	if ((l = getenv("BERINGIA_GPUD_TRACE_LINES")))
		max_lines = strtoul(l, 0, 10);
	snprintf(dir, sizeof(dir), "%s", d);
	snprintf(path, sizeof(path), "%s/ring%d-%d.trace", dir, ring_id, (int)getpid());
	out = fopen(path, "w");
	if (!out) {
		fprintf(stderr, "[%d] trace %s: %s\n", (int)getpid(), path, strerror(errno));
		return;
	}
	setvbuf(out, 0, _IOFBF, 1 << 20);
	on = 1;
	fprintf(out, "0.0 begin ring %d pid %d\n", ring_id, (int)getpid());
}

static void emit(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static void emit(const char *fmt, ...)
{
	va_list ap;

	if (on != 1 || lines >= max_lines)
		return;
	if (++lines == max_lines) {
		fprintf(out, "%.1f trace ends: %lu lines\n", ms(), lines);
		fflush(out);
		return;
	}
	fprintf(out, "%.1f ", ms());
	va_start(ap, fmt);
	vfprintf(out, fmt, ap);
	va_end(ap);
	fputc('\n', out);
	if (ms() - flushed > 500) {
		fflush(out);
		flushed = ms();
	}
}

void gputrace_flush(void)
{
	if (out)
		fflush(out);
}

/* ---- the snapshots ---- */

static double snap_at = -1;
static int snap_left;
static int snap_cbs;
static unsigned long long snap_bytes, snap_max = 3ull << 30;

static void snap_decide(void)
{
	const char *s = getenv("BERINGIA_GPUD_SNAP");
	char *end;

	if (on != 1 || !s || !*s)
		return;
	snap_at = strtod(s, &end) * 1000;
	snap_left = *end == ',' ? atoi(end + 1) : 20;
}

// The bytes of a texel of Metal pixel format f, for the formats a snapshot reads (one texel a block); 0 for others.
static unsigned int texel_bytes(uint64_t f)
{
	switch (f) {
	case 1: case 10: case 11: case 12: case 13: case 14:
		return 1;
	case 20: case 22: case 23: case 24: case 25: case 30: case 31: case 32: case 33: case 34: case 40: case 41:
	case 42: case 43:
		return 2;
	case 53: case 54: case 55: case 60: case 62: case 63: case 64: case 65: case 70: case 71: case 72: case 73:
	case 74: case 80: case 81: case 90: case 91: case 92: case 93: case 94: case 554: case 555:
		return 4;
	case 103: case 104: case 105: case 110: case 112: case 113: case 114: case 115: case 552: case 553:
		return 8;
	case 123: case 124: case 125:
		return 16;
	}
	return 0;
}

// What a command buffer uses, for its snapshot.
struct use {
	const void *cb;
	const Xm2vTexture *tex[256];
	char role[256];	// 'r' rendered into, 's' sampled, 'b' a blit's source or destination
	unsigned int n;
	struct use *next;
};
static struct use *uses;

static struct use *use_of(const void *cb, int make)
{
	for (struct use *u = uses; u; u = u->next)
		if (u->cb == cb)
			return u;
	if (!make)
		return 0;
	struct use *u = calloc(1, sizeof(*u));

	if (u) {
		u->cb = cb;
		u->next = uses;
		uses = u;
	}
	return u;
}

static void note_use(const void *cb, const Xm2vTexture *t, char role)
{
	struct use *u;

	if (!t || !cb || snap_at < 0 || snap_left <= 0 || ms() < snap_at)
		return;
	u = use_of(cb, 1);
	if (!u)
		return;
	for (unsigned int i = 0; i < u->n; i++)
		if (u->tex[i] == t) {
			if (role == 'r')
				u->role[i] = 'r';
			return;
		}
	if (u->n < 256) {
		u->tex[u->n] = t;
		u->role[u->n++] = role;
	}
}

static void forget_use(const void *cb)
{
	for (struct use **q = &uses; *q; q = &(*q)->next)
		if ((*q)->cb == cb) {
			struct use *u = *q;

			*q = u->next;
			free(u);
			return;
		}
}

static void snap_texture(Xm2vQueue *q, unsigned long cbn, const Xm2vTexture *t, char role)
{
	struct obj *o = find(t, K_TEX);
	unsigned int tb = o ? texel_bytes(o->fmt) : 0;
	char path[1400];

	if (!o || !tb || o->samples > 1 || (o->opts >> 4 & 15) == 3 || o->type == 5 || o->type == 6)
		return;	// unknown, a format without rows of texels, multisampled, memoryless, a cube
	uint64_t bpr = o->w * tb, len = bpr * o->h;

	if (!len || len > (256ull << 20) || snap_bytes + len > snap_max)
		return;
	Xm2vBuffer *b = xm2v_buffer_new(device, len, 0, 0);
	Xm2vCommandBuffer *cb = b ? xm2v_command_buffer_new(q) : 0;
	Xm2vBlitEncoder *e = cb ? xm2v_blit_encoder_new(cb) : 0;
	bool ok = e && xm2v_blit_encoder_copy_texture_to_buffer(e, (Xm2vTexture *)t, 0, 0, 0, 0, 0, o->w, o->h, 1, b, 0,
								bpr, len) &&
		xm2v_blit_encoder_end(e) && xm2v_command_buffer_commit(cb) &&
		xm2v_command_buffer_wait_until_completed(cb, 10000) && xm2v_command_buffer_status(cb) == 4;

	if (ok) {
		snprintf(path, sizeof(path), "%s/snap%d-%d/c%lu-t%lu-%llux%llu-f%llu-%c.raw", dir, ring, (int)getpid(), cbn,
			 o->n, (unsigned long long)o->w, (unsigned long long)o->h, (unsigned long long)o->fmt, role);
		int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);

		if (fd >= 0) {
			const uint8_t *p = xm2v_buffer_contents(b);

			for (uint64_t done = 0; p && done < len; ) {
				ssize_t k = write(fd, p + done, len - done);

				if (k <= 0)
					break;
				done += (uint64_t)k;
			}
			close(fd);
			snap_bytes += len;
		}
	}
	emit("snap c%lu t%lu %s", cbn, o->n, ok ? "ok" : xm2v_last_error());
	if (cb)
		xm2v_command_buffer_release(cb);
	if (b)
		xm2v_buffer_release(b);
}

/* ---- the calls ---- */

Xm2vDevice *gpud_bridge_device_open(const char *loader, const char *icd, const char *cache)
{
	return xm2v_device_open(loader, icd, cache);
}

Xm2vDevice *gpud_device_open(const char *loader, const char *icd, const char *cache)
{
	// a warm process's device: the same loader, ICD and cache, opened before the ring came (gpud.c)
	Xm2vDevice *d = gpud_warm_take();

	if (!d)
		d = xm2v_device_open(loader, icd, cache);

	pthread_mutex_lock(&mu);
	if (on < 0)
		gputrace_begin(-1);
	device = d;
	snap_decide();
	emit("device %s icd %s", d ? "open" : "failed", icd ? icd : "-");
	pthread_mutex_unlock(&mu);
	return d;
}

Xm2vLibrary *gpud_library_new_with_data(Xm2vDevice *dev, const void *bytes, size_t len)
{
	const char *d = getenv("BERINGIA_GPUD_DUMP_LIBS");
	uint64_t h = 0xcbf29ce484222325ull;	// FNV-1a: a name that is the same for the same bytes

	for (size_t i = 0; bytes && i < len; i++)
		h = (h ^ ((const unsigned char *)bytes)[i]) * 0x100000001b3ull;
	if (d && bytes && len) {
		char path[4096];

		snprintf(path, sizeof(path), "%s/%zu-%016llx.metallib", d, len, (unsigned long long)h);
		int fd = open(path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0644);

		if (fd >= 0) {
			size_t done = 0;

			while (done < len) {
				ssize_t k = write(fd, (const uint8_t *)bytes + done, len - done);

				if (k <= 0)
					break;
				done += (size_t)k;
			}
			close(fd);
		}
		fprintf(stderr, "[%d] library %zu-%016llx\n", (int)getpid(), len, (unsigned long long)h);
	}
	pthread_mutex_lock(&mu);
	emit("library %zu-%016llx", len, (unsigned long long)h);
	pthread_mutex_unlock(&mu);
	return xm2v_library_new_with_data(dev, bytes, len);
}

static Xm2vFunction *named(Xm2vFunction *f, const char *name, const char *how)
{
	pthread_mutex_lock(&mu);
	struct obj *o = on == 1 ? add(f, K_FN) : 0;

	if (o)
		snprintf(o->name, sizeof(o->name), "%s", name ? name : "?");
	emit("fn f%lu %s %s", o ? o->n : 0, how, name ? name : "?");
	pthread_mutex_unlock(&mu);
	return f;
}

Xm2vFunction *gpud_library_new_function(Xm2vLibrary *lib, const char *name)
{
	return named(xm2v_library_new_function(lib, name), name, "plain");
}

Xm2vFunction *gpud_library_new_extern_function(Xm2vLibrary *lib, const char *name)
{
	return named(xm2v_library_new_extern_function(lib, name), name, "extern");
}

Xm2vFunction *gpud_library_new_function_specialized(Xm2vLibrary *lib, const char *name, const Xm2vConstant *c,
						     uint32_t n)
{
	return named(xm2v_library_new_function_specialized(lib, name, c, n), name, "specialized");
}

Xm2vFunction *gpud_library_new_function_specialized_zero_rest(Xm2vLibrary *lib, const char *name,
							       const Xm2vConstant *c, uint32_t n)
{
	return named(xm2v_library_new_function_specialized_zero_rest(lib, name, c, n), name, "specialized");
}

Xm2vFunction *gpud_library_new_function_with_descriptor(Xm2vLibrary *lib, const char *name, const char *special,
							 const Xm2vConstant *c, uint32_t n, uint64_t options)
{
	return named(xm2v_library_new_function_with_descriptor(lib, name, special, c, n, options), name, "descriptor");
}

static const char *fname(const void *f)
{
	struct obj *o = find(f, K_FN);

	return o ? o->name : "-";
}

Xm2vRenderPipeline *gpud_render_pipeline_new(Xm2vDevice *dev, const Xm2vRenderPipelineDesc *d)
{
	Xm2vRenderPipeline *p = xm2v_render_pipeline_new(dev, d);
	char cols[512] = "";
	size_t k = 0;

	pthread_mutex_lock(&mu);
	struct obj *o = on == 1 && p ? add(p, K_RPSO) : 0;

	for (uint32_t i = 0; d && i < d->color_attachment_count && i < 8 && k < sizeof(cols) - 64; i++) {
		const Xm2vColorAttachmentDesc *a = &d->color_attachments[i];

		if (!a->pixel_format)
			continue;
		k += (size_t)snprintf(cols + k, sizeof(cols) - k, " c%u=f%llu", i, (unsigned long long)a->pixel_format);
		if (a->blending_enabled)
			k += (size_t)snprintf(cols + k, sizeof(cols) - k, ",blend(%llu,%llu,%llu/%llu,%llu,%llu)",
					      (unsigned long long)a->src_rgb_blend, (unsigned long long)a->dst_rgb_blend,
					      (unsigned long long)a->rgb_blend_op, (unsigned long long)a->src_alpha_blend,
					      (unsigned long long)a->dst_alpha_blend, (unsigned long long)a->alpha_blend_op);
		if (a->write_mask != 15)
			k += (size_t)snprintf(cols + k, sizeof(cols) - k, ",mask%llu", (unsigned long long)a->write_mask);
	}
	if (d)
		emit("rpso p%lu %s vs=%s fs=%s%s depth=f%llu stencil=f%llu samples=%llu", o ? o->n : 0, p ? "ok" : "FAILED",
		     fname(d->vertex_function), fname(d->fragment_function), cols,
		     (unsigned long long)d->depth_attachment_pixel_format,
		     (unsigned long long)d->stencil_attachment_pixel_format, (unsigned long long)d->sample_count);
	pthread_mutex_unlock(&mu);
	return p;
}

static Xm2vComputePipeline *cpso(Xm2vComputePipeline *p, Xm2vFunction *fn)
{
	pthread_mutex_lock(&mu);
	struct obj *o = on == 1 && p ? add(p, K_CPSO) : 0;

	emit("cpso q%lu %s fn=%s", o ? o->n : 0, p ? "ok" : "FAILED", fname(fn));
	pthread_mutex_unlock(&mu);
	return p;
}

Xm2vComputePipeline *gpud_compute_pipeline_new(Xm2vDevice *dev, Xm2vFunction *fn)
{
	return cpso(xm2v_compute_pipeline_new(dev, fn), fn);
}

Xm2vComputePipeline *gpud_compute_pipeline_new_with_linked(Xm2vDevice *dev, Xm2vFunction *fn, Xm2vFunction *const *l,
							   uint32_t nl, Xm2vFunction *const *pr, uint32_t np)
{
	return cpso(xm2v_compute_pipeline_new_with_linked(dev, fn, l, nl, pr, np), fn);
}

static Xm2vTexture *tex_made(Xm2vTexture *t, const Xm2vTextureDesc *d, const char *how, unsigned long parent)
{
	pthread_mutex_lock(&mu);
	struct obj *o = on == 1 && t ? add(t, K_TEX) : 0;

	if (o && d) {
		o->w = d->width;
		o->h = d->height;
		o->d = d->depth;
		o->fmt = d->pixel_format;
		o->type = d->texture_type;
		o->samples = d->sample_count;
		o->usage = d->usage;
		o->opts = d->resource_options;
		o->mips = d->mipmap_level_count;
		o->parent = parent;
	}
	if (d)
		emit("tex t%lu %s %llux%llux%llu f%llu type%llu mips%llu samples%llu usage%llu opts%llu%s", o ? o->n : 0, how,
		     (unsigned long long)d->width, (unsigned long long)d->height, (unsigned long long)d->depth,
		     (unsigned long long)d->pixel_format, (unsigned long long)d->texture_type,
		     (unsigned long long)d->mipmap_level_count, (unsigned long long)d->sample_count,
		     (unsigned long long)d->usage, (unsigned long long)d->resource_options, t ? "" : " FAILED");
	pthread_mutex_unlock(&mu);
	return t;
}

Xm2vTexture *gpud_texture_new(Xm2vDevice *dev, const Xm2vTextureDesc *d)
{
	return tex_made(xm2v_texture_new(dev, d), d, "new", 0);
}

Xm2vTexture *gpud_buffer_new_texture(Xm2vBuffer *b, const Xm2vTextureDesc *d, uint64_t off, uint64_t bpr)
{
	return tex_made(xm2v_buffer_new_texture(b, d, off, bpr), d, "buffer", 0);
}

Xm2vTexture *gpud_buffer_new_linear_texture(Xm2vBuffer *b, const Xm2vTextureDesc *d, uint64_t off, uint64_t bpr,
					    uint64_t bpi)
{
	return tex_made(xm2v_buffer_new_linear_texture(b, d, off, bpr, bpi), d, "linear", 0);
}

Xm2vTexture *gpud_texture_new_view(Xm2vTexture *tex, uint64_t pf, uint64_t type, uint64_t l0, uint64_t ln,
				   uint64_t s0, uint64_t sn)
{
	Xm2vTexture *v = xm2v_texture_new_view(tex, pf, type, l0, ln, s0, sn);

	pthread_mutex_lock(&mu);
	struct obj *of = find(tex, K_TEX);
	Xm2vTextureDesc d = { type, pf, of ? of->w : 0, of ? of->h : 0, of ? of->d : 1, ln, of ? of->samples : 1, sn,
			      of ? of->opts : 0, of ? of->usage : 0 };
	unsigned long parent = of ? of->n : 0;

	emit("view of t%lu levels %llu+%llu slices %llu+%llu", parent, (unsigned long long)l0, (unsigned long long)ln,
	     (unsigned long long)s0, (unsigned long long)sn);
	pthread_mutex_unlock(&mu);
	return tex_made(v, &d, "view", parent);
}

void gpud_texture_release(Xm2vTexture *t)
{
	pthread_mutex_lock(&mu);
	emit("rel t%lu", num(t, K_TEX));
	drop(t, K_TEX);
	pthread_mutex_unlock(&mu);
	xm2v_texture_release(t);
}

bool gpud_texture_replace_region(const Xm2vTexture *t, uint64_t x, uint64_t y, uint64_t z, uint64_t w, uint64_t h,
				 uint64_t d, uint64_t mip, uint64_t slice, const void *bytes, uint64_t bpr, uint64_t bpi)
{
	uint64_t t0 = trace_now_ns();
	bool ok = xm2v_texture_replace_region(t, x, y, z, w, h, d, mip, slice, bytes, bpr, bpi);

	gpud_budget_upload(trace_now_ns() - t0);
	pthread_mutex_lock(&mu);
	emit("replace t%lu %llu,%llu %llux%llu mip%llu slice%llu%s", num(t, K_TEX), (unsigned long long)x,
	     (unsigned long long)y, (unsigned long long)w, (unsigned long long)h, (unsigned long long)mip,
	     (unsigned long long)slice, ok ? "" : " FAILED");
	pthread_mutex_unlock(&mu);
	return ok;
}

bool gpud_texture_get_bytes(const Xm2vTexture *t, void *out_bytes, uint64_t bpr, uint64_t bpi, uint64_t x, uint64_t y,
			    uint64_t z, uint64_t w, uint64_t h, uint64_t d, uint64_t mip, uint64_t slice)
{
	uint64_t t0 = trace_now_ns();
	bool ok = xm2v_texture_get_bytes(t, out_bytes, bpr, bpi, x, y, z, w, h, d, mip, slice);

	gpud_budget_readback(trace_now_ns() - t0);
	pthread_mutex_lock(&mu);
	emit("getbytes t%lu %llu,%llu %llux%llu%s", num(t, K_TEX), (unsigned long long)x, (unsigned long long)y,
	     (unsigned long long)w, (unsigned long long)h, ok ? "" : " FAILED");
	pthread_mutex_unlock(&mu);
	return ok;
}

/* The display registration/fused readbacks call this: the bridge call without the plain-path meter
 * (they have register_readback/fused_readback budgets of their own). */
bool gpud_texture_get_bytes_untraced(const Xm2vTexture *t, void *out_bytes, uint64_t bpr, uint64_t bpi,
				     uint64_t x, uint64_t y, uint64_t z, uint64_t w, uint64_t h, uint64_t d,
				     uint64_t mip, uint64_t slice)
{
	return xm2v_texture_get_bytes(t, out_bytes, bpr, bpi, x, y, z, w, h, d, mip, slice);
}

/* command buffers and encoders */

Xm2vCommandBuffer *gpud_command_buffer_new(Xm2vQueue *q)
{
	Xm2vCommandBuffer *cb = xm2v_command_buffer_new(q);

	pthread_mutex_lock(&mu);
	struct obj *o = on == 1 && cb ? add(cb, K_CB) : 0;

	if (o)
		o->owner = q;
	pthread_mutex_unlock(&mu);
	return cb;
}

void gpud_command_buffer_release(Xm2vCommandBuffer *cb)
{
	pthread_mutex_lock(&mu);
	drop(cb, K_CB);
	forget_use(cb);
	pthread_mutex_unlock(&mu);
	xm2v_command_buffer_release(cb);
}

/* server.c's wait for a command buffer that is not done yet (gpud.c answers the done ones without a wait): the
 * bridge call, timed for the wait_completed budget. No trace line: the commit has one. */
bool gpud_command_buffer_wait_until_completed(Xm2vCommandBuffer *cb, uint64_t timeout_ms)
{
	uint64_t t0 = trace_now_ns();
	bool ok = xm2v_command_buffer_wait_until_completed(cb, timeout_ms);

	gpud_budget_wait(trace_now_ns() - t0);
	return ok;
}

bool gpud_command_buffer_commit(Xm2vCommandBuffer *cb)
{
	uint64_t t0 = trace_now_ns();
	bool ok = xm2v_command_buffer_commit(cb);

	gpud_budget_commit(trace_now_ns() - t0);

	pthread_mutex_lock(&mu);
	struct obj *o = find(cb, K_CB);
	unsigned long n = o ? o->n : 0;
	struct use *u = use_of(cb, 0);

	emit("commit c%lu%s", n, ok ? "" : " FAILED");
	if (u && ok && snap_left > 0 && o) {
		snap_left--;
		snap_cbs++;
		if (snap_cbs == 1) {
			char path[1200];

			snprintf(path, sizeof(path), "%s/snap%d-%d", dir, ring, (int)getpid());
			mkdir(path, 0755);
		}
		emit("snapshot c%lu: %u textures", n, u->n);
		if (xm2v_command_buffer_wait_until_completed(cb, 10000))
			for (unsigned int i = 0; i < u->n; i++)
				snap_texture((Xm2vQueue *)o->owner, n, u->tex[i], u->role[i]);
		gputrace_flush();
	}
	if (u)
		forget_use(cb);
	pthread_mutex_unlock(&mu);
	return ok;
}

static void enc_made(const void *e, unsigned int kind, const void *cb)
{
	struct obj *o = on == 1 && e ? add(e, kind) : 0;

	if (o)
		o->owner = cb;
}

static const void *cb_of(const void *e)
{
	struct obj *o = e ? find(e, 0) : 0;

	return o && (o->kind == K_RENC || o->kind == K_CENC || o->kind == K_BENC) ? o->owner : 0;
}

Xm2vRenderEncoder *gpud_render_encoder_new(Xm2vCommandBuffer *cb, const Xm2vRenderPassDesc *d)
{
	Xm2vRenderEncoder *e = xm2v_render_encoder_new(cb, d);
	char at[1024] = "";
	size_t k = 0;

	pthread_mutex_lock(&mu);
	enc_made(e, K_RENC, cb);
	for (uint32_t i = 0; d && i < d->color_attachment_count && i < 8 && k < sizeof(at) - 128; i++) {
		const Xm2vRenderPassColorAttachment *a = &d->color_attachments[i];

		if (!a->texture)
			continue;
		k += (size_t)snprintf(at + k, sizeof(at) - k, " c%u=t%lu(l%llu,s%llu", i, num(a->texture, K_TEX),
				      (unsigned long long)a->load_action, (unsigned long long)a->store_action);
		if (a->load_action == 2)
			k += (size_t)snprintf(at + k, sizeof(at) - k, ",%.3g/%.3g/%.3g/%.3g", a->clear_r, a->clear_g,
					      a->clear_b, a->clear_a);
		k += (size_t)snprintf(at + k, sizeof(at) - k, ")");
		note_use(cb, a->texture, 'r');
	}
	if (d && d->depth_texture)
		k += (size_t)snprintf(at + k, sizeof(at) - k, " depth=t%lu(l%llu,s%llu)", num(d->depth_texture, K_TEX),
				      (unsigned long long)d->depth_load_action, (unsigned long long)d->depth_store_action);
	if (d && d->stencil_texture)
		snprintf(at + k, sizeof(at) - k, " stencil=t%lu(l%llu,s%llu)", num(d->stencil_texture, K_TEX),
			 (unsigned long long)d->stencil_load_action, (unsigned long long)d->stencil_store_action);
	emit("pass c%lu e%lu%s%s", num(cb, K_CB), num(e, K_RENC), at, e ? "" : " FAILED");
	pthread_mutex_unlock(&mu);
	return e;
}

bool gpud_render_encoder_set_pipeline(Xm2vRenderEncoder *e, Xm2vRenderPipeline *p)
{
	pthread_mutex_lock(&mu);
	emit("pipe e%lu p%lu", num(e, K_RENC), num(p, K_RPSO));
	pthread_mutex_unlock(&mu);
	return xm2v_render_encoder_set_pipeline(e, p);
}

static bool bound(const void *e, unsigned int ekind, const char *what, const Xm2vTexture *t, uint32_t i, bool ok)
{
	pthread_mutex_lock(&mu);
	emit("%s e%lu %u t%lu%s", what, num(e, ekind), i, num(t, K_TEX), ok ? "" : " FAILED");
	note_use(cb_of(e), t, 's');
	pthread_mutex_unlock(&mu);
	return ok;
}

bool gpud_render_encoder_set_vertex_texture(Xm2vRenderEncoder *e, Xm2vTexture *t, uint32_t i)
{
	return bound(e, K_RENC, "vtex", t, i, xm2v_render_encoder_set_vertex_texture(e, t, i));
}

bool gpud_render_encoder_set_fragment_texture(Xm2vRenderEncoder *e, Xm2vTexture *t, uint32_t i)
{
	return bound(e, K_RENC, "ftex", t, i, xm2v_render_encoder_set_fragment_texture(e, t, i));
}

bool gpud_render_encoder_use_texture(Xm2vRenderEncoder *e, Xm2vTexture *t, uint64_t usage, uint64_t stages)
{
	return bound(e, K_RENC, usage & 2 ? "usew" : "use", t, (uint32_t)stages,
		     xm2v_render_encoder_use_texture(e, t, usage, stages));
}

bool gpud_render_encoder_set_scissor(Xm2vRenderEncoder *e, uint64_t x, uint64_t y, uint64_t w, uint64_t h)
{
	pthread_mutex_lock(&mu);
	emit("scissor e%lu %llu,%llu %llux%llu", num(e, K_RENC), (unsigned long long)x, (unsigned long long)y,
	     (unsigned long long)w, (unsigned long long)h);
	pthread_mutex_unlock(&mu);
	return xm2v_render_encoder_set_scissor(e, x, y, w, h);
}

bool gpud_render_encoder_set_viewport(Xm2vRenderEncoder *e, double x, double y, double w, double h, double zn,
				      double zf)
{
	pthread_mutex_lock(&mu);
	emit("viewport e%lu %.0f,%.0f %.0fx%.0f", num(e, K_RENC), x, y, w, h);
	pthread_mutex_unlock(&mu);
	return xm2v_render_encoder_set_viewport(e, x, y, w, h, zn, zf);
}

bool gpud_render_encoder_draw_primitives(Xm2vRenderEncoder *e, uint64_t prim, uint64_t start, uint64_t count,
					 uint64_t inst, uint64_t base)
{
	bool ok = xm2v_render_encoder_draw_primitives(e, prim, start, count, inst, base);

	pthread_mutex_lock(&mu);
	emit("draw e%lu prim%llu n%llu i%llu%s", num(e, K_RENC), (unsigned long long)prim, (unsigned long long)count,
	     (unsigned long long)inst, ok ? "" : " FAILED");
	pthread_mutex_unlock(&mu);
	return ok;
}

bool gpud_render_encoder_draw_indexed_primitives(Xm2vRenderEncoder *e, uint64_t prim, uint64_t count, uint64_t type,
						 Xm2vBuffer *ib, uint64_t off, uint64_t inst, int64_t bv, uint64_t bi)
{
	bool ok = xm2v_render_encoder_draw_indexed_primitives(e, prim, count, type, ib, off, inst, bv, bi);

	pthread_mutex_lock(&mu);
	emit("drawi e%lu prim%llu n%llu i%llu%s", num(e, K_RENC), (unsigned long long)prim, (unsigned long long)count,
	     (unsigned long long)inst, ok ? "" : " FAILED");
	pthread_mutex_unlock(&mu);
	return ok;
}

bool gpud_render_encoder_end(Xm2vRenderEncoder *e)
{
	bool ok = xm2v_render_encoder_end(e);

	pthread_mutex_lock(&mu);
	emit("end e%lu%s", num(e, K_RENC), ok ? "" : " FAILED");
	drop(e, K_RENC);
	pthread_mutex_unlock(&mu);
	return ok;
}

Xm2vComputeEncoder *gpud_compute_encoder_new(Xm2vCommandBuffer *cb)
{
	Xm2vComputeEncoder *e = xm2v_compute_encoder_new(cb);

	pthread_mutex_lock(&mu);
	enc_made(e, K_CENC, cb);
	emit("compute c%lu k%lu", num(cb, K_CB), num(e, K_CENC));
	pthread_mutex_unlock(&mu);
	return e;
}

bool gpud_compute_encoder_set_pipeline(Xm2vComputeEncoder *e, Xm2vComputePipeline *p)
{
	pthread_mutex_lock(&mu);
	emit("kpipe k%lu q%lu", num(e, K_CENC), num(p, K_CPSO));
	pthread_mutex_unlock(&mu);
	return xm2v_compute_encoder_set_pipeline(e, p);
}

bool gpud_compute_encoder_set_texture(Xm2vComputeEncoder *e, Xm2vTexture *t, uint32_t i)
{
	return bound(e, K_CENC, "ktex", t, i, xm2v_compute_encoder_set_texture(e, t, i));
}

bool gpud_compute_encoder_use_texture(Xm2vComputeEncoder *e, Xm2vTexture *t, uint64_t usage)
{
	return bound(e, K_CENC, usage & 2 ? "kusew" : "kuse", t, 0, xm2v_compute_encoder_use_texture(e, t, usage));
}

bool gpud_compute_encoder_dispatch_threadgroups(Xm2vComputeEncoder *e, uint64_t gx, uint64_t gy, uint64_t gz,
						uint64_t tx, uint64_t ty, uint64_t tz)
{
	pthread_mutex_lock(&mu);
	emit("dispatch k%lu groups %llux%llux%llu of %llux%llux%llu", num(e, K_CENC), (unsigned long long)gx,
	     (unsigned long long)gy, (unsigned long long)gz, (unsigned long long)tx, (unsigned long long)ty,
	     (unsigned long long)tz);
	pthread_mutex_unlock(&mu);
	return xm2v_compute_encoder_dispatch_threadgroups(e, gx, gy, gz, tx, ty, tz);
}

bool gpud_compute_encoder_dispatch_threads(Xm2vComputeEncoder *e, uint64_t gx, uint64_t gy, uint64_t gz, uint64_t tx,
					   uint64_t ty, uint64_t tz)
{
	pthread_mutex_lock(&mu);
	emit("dispatch k%lu threads %llux%llux%llu of %llux%llux%llu", num(e, K_CENC), (unsigned long long)gx,
	     (unsigned long long)gy, (unsigned long long)gz, (unsigned long long)tx, (unsigned long long)ty,
	     (unsigned long long)tz);
	pthread_mutex_unlock(&mu);
	return xm2v_compute_encoder_dispatch_threads(e, gx, gy, gz, tx, ty, tz);
}

bool gpud_compute_encoder_end(Xm2vComputeEncoder *e)
{
	pthread_mutex_lock(&mu);
	emit("kend k%lu", num(e, K_CENC));
	drop(e, K_CENC);
	pthread_mutex_unlock(&mu);
	return xm2v_compute_encoder_end(e);
}

Xm2vBlitEncoder *gpud_blit_encoder_new(Xm2vCommandBuffer *cb)
{
	Xm2vBlitEncoder *e = xm2v_blit_encoder_new(cb);

	pthread_mutex_lock(&mu);
	enc_made(e, K_BENC, cb);
	emit("blit c%lu b%lu", num(cb, K_CB), num(e, K_BENC));
	pthread_mutex_unlock(&mu);
	return e;
}

bool gpud_blit_encoder_copy_buffer_to_texture(Xm2vBlitEncoder *e, Xm2vBuffer *src, uint64_t so, uint64_t bpr,
					      uint64_t bpi, uint64_t w, uint64_t h, uint64_t d, Xm2vTexture *dst,
					      uint64_t ds, uint64_t dl, uint64_t dx, uint64_t dy, uint64_t dz)
{
	pthread_mutex_lock(&mu);
	emit("b2t b%lu -> t%lu %llu,%llu %llux%llu level%llu", num(e, K_BENC), num(dst, K_TEX), (unsigned long long)dx,
	     (unsigned long long)dy, (unsigned long long)w, (unsigned long long)h, (unsigned long long)dl);
	note_use(cb_of(e), dst, 'b');
	pthread_mutex_unlock(&mu);
	return xm2v_blit_encoder_copy_buffer_to_texture(e, src, so, bpr, bpi, w, h, d, dst, ds, dl, dx, dy, dz);
}

bool gpud_blit_encoder_copy_texture_to_buffer(Xm2vBlitEncoder *e, Xm2vTexture *src, uint64_t ss, uint64_t sl,
					      uint64_t sx, uint64_t sy, uint64_t sz, uint64_t w, uint64_t h, uint64_t d,
					      Xm2vBuffer *dst, uint64_t doff, uint64_t bpr, uint64_t bpi)
{
	pthread_mutex_lock(&mu);
	emit("t2b b%lu t%lu %llu,%llu %llux%llu level%llu", num(e, K_BENC), num(src, K_TEX), (unsigned long long)sx,
	     (unsigned long long)sy, (unsigned long long)w, (unsigned long long)h, (unsigned long long)sl);
	note_use(cb_of(e), src, 'b');
	pthread_mutex_unlock(&mu);
	return xm2v_blit_encoder_copy_texture_to_buffer(e, src, ss, sl, sx, sy, sz, w, h, d, dst, doff, bpr, bpi);
}

bool gpud_blit_encoder_copy_texture_to_texture(Xm2vBlitEncoder *e, Xm2vTexture *src, uint64_t ss, uint64_t sl,
					       uint64_t sx, uint64_t sy, uint64_t sz, uint64_t w, uint64_t h, uint64_t d,
					       Xm2vTexture *dst, uint64_t ds, uint64_t dl, uint64_t dx, uint64_t dy,
					       uint64_t dz)
{
	pthread_mutex_lock(&mu);
	emit("t2t b%lu t%lu %llu,%llu -> t%lu %llu,%llu %llux%llu", num(e, K_BENC), num(src, K_TEX),
	     (unsigned long long)sx, (unsigned long long)sy, num(dst, K_TEX), (unsigned long long)dx,
	     (unsigned long long)dy, (unsigned long long)w, (unsigned long long)h);
	note_use(cb_of(e), src, 'b');
	note_use(cb_of(e), dst, 'b');
	pthread_mutex_unlock(&mu);
	return xm2v_blit_encoder_copy_texture_to_texture(e, src, ss, sl, sx, sy, sz, w, h, d, dst, ds, dl, dx, dy, dz);
}

bool gpud_blit_encoder_generate_mipmaps(Xm2vBlitEncoder *e, Xm2vTexture *t)
{
	pthread_mutex_lock(&mu);
	emit("mipmaps b%lu t%lu", num(e, K_BENC), num(t, K_TEX));
	pthread_mutex_unlock(&mu);
	return xm2v_blit_encoder_generate_mipmaps(e, t);
}

bool gpud_blit_encoder_end(Xm2vBlitEncoder *e)
{
	pthread_mutex_lock(&mu);
	emit("bend b%lu", num(e, K_BENC));
	drop(e, K_BENC);
	pthread_mutex_unlock(&mu);
	return xm2v_blit_encoder_end(e);
}

bool gpud_argument_encoder_set_texture(const Xm2vArgumentEncoder *enc, Xm2vTexture *t, uint32_t i)
{
	pthread_mutex_lock(&mu);
	emit("argtex %u t%lu", i, num(t, K_TEX));
	pthread_mutex_unlock(&mu);
	return xm2v_argument_encoder_set_texture(enc, t, i);
}
