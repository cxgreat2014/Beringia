// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * BGR10A2Unorm (Metal pixel format 94) as a render target, through the bridge interface (xnu_m2v.h): in the process
 * against the bridge itself, or through the ring against beringia-gpud, whichever library it is linked with.
 *
 *   bgr10 LOADER ICD METALLIB      (LOADER and ICD are "-" through the ring, as for t2)
 *
 * CoreDisplay's GPU pass renders into BGR10A2Unorm, Metal's 10-bit format with blue in bits 0-9, green 10-19, red
 * 20-29 and alpha 30-31: Vulkan's A2R10G10B10_UNORM_PACK32, which Direct3D 12, and so dzn, does not have. Each case
 * draws or clears and reads the texels back with get_bytes, where Metal's bytes are the answer, whatever format the
 * device holds them in:
 *   clear        a load action's clear colour
 *   draw         t2.metal's vb_fragment writing a known colour (vertex colour times tint, plus a sample of a black
 *                texture)
 *   mask-ra      the same draw with the write mask red | alpha over a cleared texture, and mask-b with blue alone
 *   blend-add    One + One over a cleared texture
 *   blend-alpha  SourceAlpha / OneMinusSourceAlpha with alpha 0.5
 *   blend-const  BlendColor / Zero with the encoder's blend colour (0.25, 0.5, 1, 1)
 *   sample       the drawn texture sampled into an RGBA8Unorm target: Metal's colour back
 *   replace      replaceRegion's word read back unchanged by get_bytes, and sampled as red
 *   rgb10a2, bgra8   the draw into RGB10A2Unorm and BGRA8Unorm, as a check of the formats beside it
 * A code may differ from the expected one by 1 (the device rounds a half its own way). Exit 0 when every case passes.
 */
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "xnu_m2v.h"

enum { W = 16, H = 16 };
enum { PF_RGBA8 = 70, PF_BGRA8 = 80, PF_RGB10A2 = 90, PF_BGR10A2 = 94 };
enum { BF_ZERO = 0, BF_ONE = 1, BF_SRC_ALPHA = 4, BF_ONE_MINUS_SRC_ALPHA = 5, BF_BLEND_COLOR = 11 };
enum { MASK_A = 1, MASK_B = 2, MASK_G = 4, MASK_R = 8, MASK_ALL = 15 };

static Xm2vDevice *dev;
static Xm2vQueue *queue;
static Xm2vFunction *vs, *fs;
static Xm2vTexture *black;
static Xm2vSampler *samp;
static int failures;

#define CK(x) do { if (!(x)) { fprintf(stderr, "%s:%d: %s failed: %s\n", __FILE__, __LINE__, #x, \
	xm2v_last_error() ? xm2v_last_error() : "?"); exit(2); } } while (0)

struct blend {
	int on;
	uint64_t src_rgb, dst_rgb, src_a, dst_a;
};

static Xm2vRenderPipeline *pipeline(uint64_t pf, struct blend b, uint64_t mask)
{
	Xm2vVertexAttribute at[2] = { { 0, 29, 0, 1 }, { 1, 30, 8, 1 } };	// float2 position, float3 colour
	Xm2vVertexLayout lay[1] = { { 1, 20, 1, 1, false } };
	Xm2vRenderPipelineDesc pd;
	memset(&pd, 0, sizeof pd);
	pd.vertex_function = vs;
	pd.fragment_function = fs;
	pd.color_attachment_count = 1;
	pd.color_attachments[0] = (Xm2vColorAttachmentDesc){ pf, b.on != 0, 0, 0, b.src_rgb, b.dst_rgb, b.src_a,
		b.dst_a, mask };
	pd.sample_count = 1;
	pd.vertex_attributes = at;
	pd.vertex_attribute_count = 2;
	pd.vertex_layouts = lay;
	pd.vertex_layout_count = 1;
	return xm2v_render_pipeline_new(dev, &pd);
}

static Xm2vTexture *texture(uint64_t pf, int w, int h, uint64_t usage)
{
	Xm2vTextureDesc td = { 2, pf, (uint64_t)w, (uint64_t)h, 1, 1, 1, 1, 0, usage };
	return xm2v_texture_new(dev, &td);
}

// One pass into target: loaded (or cleared to clear[]), then a full-screen triangle of colour rgb, the fragment's
// tint, sampling src (black where NULL), blended by the pipeline, with the encoder's blend colour bc (NULL: none).
static void pass(Xm2vTexture *target, Xm2vRenderPipeline *pso, const double *clear, const float *rgb,
		 const float *tint, Xm2vTexture *src, const float *bc)
{
	float v[3][5] = { { -1, -1, 0, 0, 0 }, { 3, -1, 0, 0, 0 }, { -1, 3, 0, 0, 0 } };
	Xm2vRenderPassDesc rp;
	memset(&rp, 0, sizeof rp);
	rp.color_attachment_count = 1;
	rp.color_attachments[0].texture = target;
	rp.color_attachments[0].load_action = clear ? 2 : 1;	// Clear, Load
	rp.color_attachments[0].store_action = 1;
	if (clear) {
		rp.color_attachments[0].clear_r = clear[0];
		rp.color_attachments[0].clear_g = clear[1];
		rp.color_attachments[0].clear_b = clear[2];
		rp.color_attachments[0].clear_a = clear[3];
	}
	Xm2vCommandBuffer *cb = xm2v_command_buffer_new(queue);
	CK(cb);
	Xm2vRenderEncoder *e = xm2v_render_encoder_new(cb, &rp);
	CK(e);
	if (pso) {
		for (int i = 0; i < 3; i++)
			memcpy(&v[i][2], rgb, 3 * sizeof(float));
		CK(xm2v_render_encoder_set_pipeline(e, pso));
		CK(xm2v_render_encoder_set_vertex_bytes(e, v, sizeof v, 1));
		CK(xm2v_render_encoder_set_fragment_bytes(e, tint, 16, 0));
		CK(xm2v_render_encoder_set_fragment_texture(e, src ? src : black, 0));
		CK(xm2v_render_encoder_set_fragment_sampler(e, samp, 0));
		if (bc)
			CK(xm2v_render_encoder_set_blend_color(e, bc[0], bc[1], bc[2], bc[3]));
		CK(xm2v_render_encoder_draw_primitives(e, 3, 0, 3, 1, 0));
	}
	CK(xm2v_render_encoder_end(e));
	CK(xm2v_command_buffer_commit(cb));
	CK(xm2v_command_buffer_wait_until_completed(cb, 10000));
	xm2v_command_buffer_release(cb);
}

static int code(double x, int bits)
{
	double max = (1 << bits) - 1;
	return (int)lround(fmin(fmax(x, 0), 1) * max);
}

static double unorm(double x, int bits)
{
	return code(x, bits) / (double)((1 << bits) - 1);
}

// Every texel of a 32-bit texture against the expected channels (r, g, b, a in [0, 1]) in pf's layout.
static void check(const char *name, Xm2vTexture *t, uint64_t pf, int w, int h, const double *want)
{
	uint32_t px[W * H], expect[4], got[4];
	CK(xm2v_texture_get_bytes(t, px, (uint64_t)w * 4, 0, 0, 0, 0, (uint64_t)w, (uint64_t)h, 1, 0, 0));
	int bad = 0, first = -1;
	for (int i = 0; i < w * h; i++) {
		uint32_t p = px[i];
		int ok = 1;
		switch (pf) {
		case PF_BGR10A2:
		case PF_RGB10A2:
			for (int c = 0; c < 3; c++)
				expect[c] = code(want[c], 10);
			expect[3] = code(want[3], 2);
			got[pf == PF_BGR10A2 ? 2 : 0] = p & 1023;
			got[1] = (p >> 10) & 1023;
			got[pf == PF_BGR10A2 ? 0 : 2] = (p >> 20) & 1023;
			got[3] = p >> 30;
			break;
		default:
			for (int c = 0; c < 4; c++)
				expect[c] = code(want[c], 8);
			for (int c = 0; c < 4; c++)
				got[c] = (p >> (8 * c)) & 255;
			if (pf == PF_BGRA8) {
				uint32_t r = got[2];
				got[2] = got[0];
				got[0] = r;
			}
			break;
		}
		for (int c = 0; c < 4; c++)
			ok &= abs((int)got[c] - (int)expect[c]) <= 1;
		if (!ok) {
			bad++;
			if (first < 0)
				first = i;
		}
	}
	if (bad) {
		uint32_t p = px[first];
		printf("FAIL %-12s %d of %d texels; texel %d is 0x%08x, want codes r %u g %u b %u a %u\n", name, bad,
		       w * h, first, p, expect[0], expect[1], expect[2], expect[3]);
		failures++;
	} else {
		printf("ok   %-12s 0x%08x (r %u g %u b %u a %u)\n", name, px[0], expect[0], expect[1], expect[2],
		       expect[3]);
	}
}

int main(int argc, char **argv)
{
	if (argc < 4) {
		fprintf(stderr, "usage: %s LOADER ICD METALLIB\n", argv[0]);
		return 2;
	}
	FILE *f = fopen(argv[3], "rb");
	CK(f);
	fseek(f, 0, SEEK_END);
	long n = ftell(f);
	fseek(f, 0, SEEK_SET);
	void *lib_bytes = malloc((size_t)n);
	CK(lib_bytes && fread(lib_bytes, 1, (size_t)n, f) == (size_t)n);
	fclose(f);

	dev = xm2v_device_open(argv[1], argv[2], getenv("BGR10_CACHE"));
	CK(dev);
	char name[256];
	xm2v_device_name(dev, name, sizeof name);
	printf("device: %s\n", name);
	queue = xm2v_queue_new(dev);
	Xm2vLibrary *lib = xm2v_library_new_with_data(dev, lib_bytes, (size_t)n);
	CK(queue && lib);
	vs = xm2v_library_new_function(lib, "vb_vertex");
	fs = xm2v_library_new_function(lib, "vb_fragment");
	CK(vs && fs);
	Xm2vSamplerDesc smd;
	memset(&smd, 0, sizeof smd);
	smd.max_anisotropy = 1;
	smd.lod_max_clamp = 1000;
	smd.normalized_coordinates = true;
	samp = xm2v_sampler_new(dev, &smd);
	black = texture(PF_RGBA8, 4, 4, 1);
	CK(samp && black);
	uint32_t zeros[16] = { 0 };
	CK(xm2v_texture_replace_region(black, 0, 0, 0, 4, 4, 1, 0, 0, zeros, 16, 0));

	const struct blend none = { 0, BF_ONE, BF_ZERO, BF_ONE, BF_ZERO };
	const float rgb[3] = { 0.2f, 0.4f, 0.6f }, one[4] = { 1, 1, 1, 1 }, white[3] = { 1, 1, 1 };
	const double zero[4] = { 0, 0, 0, 0 };
	const double drawn[4] = { 0.2, 0.4, 0.6, 1 };
	Xm2vTexture *rt = texture(PF_BGR10A2, W, H, 5);	// ShaderRead | RenderTarget
	CK(rt);

	// clear
	const double clear[4] = { 0.25, 0.5, 0.75, 1 };
	pass(rt, NULL, clear, NULL, NULL, NULL, NULL);
	check("clear", rt, PF_BGR10A2, W, H, clear);

	// draw
	Xm2vRenderPipeline *plain = pipeline(PF_BGR10A2, none, MASK_ALL);
	if (!plain) {
		printf("FAIL draw         render pipeline: %s\n", xm2v_last_error());
		return 1;
	}
	pass(rt, plain, zero, rgb, one, NULL, NULL);
	check("draw", rt, PF_BGR10A2, W, H, drawn);

	// sample: the drawn texture read through its sampled view into RGBA8Unorm
	Xm2vTexture *rgba = texture(PF_RGBA8, 4, 4, 5);
	Xm2vRenderPipeline *to_rgba = pipeline(PF_RGBA8, none, MASK_ALL);
	CK(rgba && to_rgba);
	const float nothing[3] = { 0, 0, 0 }, untinted[4] = { 0, 0, 0, 0 };
	pass(rgba, to_rgba, zero, nothing, untinted, rt, NULL);
	check("sample", rgba, PF_RGBA8, 4, 4, drawn);

	// write masks
	Xm2vRenderPipeline *ra = pipeline(PF_BGR10A2, none, MASK_R | MASK_A);
	Xm2vRenderPipeline *b = pipeline(PF_BGR10A2, none, MASK_B);
	CK(ra && b);
	pass(rt, ra, zero, rgb, one, NULL, NULL);
	check("mask-ra", rt, PF_BGR10A2, W, H, (double[4]){ 0.2, 0, 0, 1 });
	pass(rt, b, zero, rgb, one, NULL, NULL);
	check("mask-b", rt, PF_BGR10A2, W, H, (double[4]){ 0, 0, 0.6, 0 });

	// blends, over the clear's stored codes
	const double base[4] = { 0.25, 0.25, 0.25, 0 };
	double dst[4], want[4];
	for (int c = 0; c < 4; c++)
		dst[c] = unorm(base[c], c < 3 ? 10 : 2);
	Xm2vRenderPipeline *add = pipeline(PF_BGR10A2, (struct blend){ 1, BF_ONE, BF_ONE, BF_ONE, BF_ZERO }, MASK_ALL);
	CK(add);
	pass(rt, add, base, rgb, one, NULL, NULL);
	for (int c = 0; c < 3; c++)
		want[c] = dst[c] + rgb[c];
	want[3] = 1;
	check("blend-add", rt, PF_BGR10A2, W, H, want);

	Xm2vRenderPipeline *over = pipeline(PF_BGR10A2,
		(struct blend){ 1, BF_SRC_ALPHA, BF_ONE_MINUS_SRC_ALPHA, BF_ONE, BF_ZERO }, MASK_ALL);
	CK(over);
	const float half_alpha[4] = { 1, 1, 1, 0.5f };
	pass(rt, over, base, rgb, half_alpha, NULL, NULL);
	for (int c = 0; c < 3; c++)
		want[c] = 0.5 * rgb[c] + 0.5 * dst[c];
	want[3] = unorm(0.5, 2);
	check("blend-alpha", rt, PF_BGR10A2, W, H, want);

	Xm2vRenderPipeline *konst = pipeline(PF_BGR10A2,
		(struct blend){ 1, BF_BLEND_COLOR, BF_ZERO, BF_ONE, BF_ZERO }, MASK_ALL);
	if (!konst) {
		printf("FAIL blend-const  render pipeline: %s\n", xm2v_last_error());
		failures++;
	} else {
		const float bc[4] = { 0.25f, 0.5f, 1, 1 };
		pass(rt, konst, zero, white, one, NULL, bc);
		check("blend-const", rt, PF_BGR10A2, W, H, (double[4]){ 0.25, 0.5, 1, 1 });
	}

	// replace: Metal's word for opaque red, back unchanged and sampled as red
	Xm2vTexture *red = texture(PF_BGR10A2, 4, 4, 1);
	CK(red);
	uint32_t words[16], back[16];
	for (int i = 0; i < 16; i++)
		words[i] = 3u << 30 | 1023u << 20;
	CK(xm2v_texture_replace_region(red, 0, 0, 0, 4, 4, 1, 0, 0, words, 16, 0));
	CK(xm2v_texture_get_bytes(red, back, 16, 0, 0, 0, 0, 4, 4, 1, 0, 0));
	if (memcmp(words, back, sizeof words)) {
		printf("FAIL replace      get_bytes gave 0x%08x for 0x%08x\n", back[0], words[0]);
		failures++;
	} else {
		printf("ok   replace      0x%08x\n", back[0]);
	}
	pass(rgba, to_rgba, zero, nothing, untinted, red, NULL);
	check("replace-read", rgba, PF_RGBA8, 4, 4, (double[4]){ 1, 0, 0, 1 });

	// the formats beside it
	const uint64_t others[2] = { PF_RGB10A2, PF_BGRA8 };
	const char *names[2] = { "rgb10a2", "bgra8" };
	for (int i = 0; i < 2; i++) {
		Xm2vTexture *t = texture(others[i], W, H, 5);
		Xm2vRenderPipeline *p = pipeline(others[i], none, MASK_ALL);
		CK(t && p);
		pass(t, p, zero, rgb, one, NULL, NULL);
		check(names[i], t, others[i], W, H, drawn);
	}

	printf("%s: %d failure(s)\n", failures ? "FAIL" : "PASS", failures);
	return failures ? 1 : 0;
}
