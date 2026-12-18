// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * A command buffer abandoned while it records, and its pool taken back: the sequence under which beringia-gpud's
 * serving process died in the D3D12 driver on 2026-12-18 (docs/current-issues.md; dzn_cmd_buffer_reset closing a
 * recording list). Through the bridge interface (xnu_m2v.h), in the process or through the ring, as bgr10.c.
 *
 *   abandon LOADER ICD METALLIB VARIANT [ROUNDS]
 *
 * One round abandons one command buffer that holds a pass with four draws, then makes eight command buffers one
 * after another, each with the pass and a draw, committed and waited for: these take the spare command pools back,
 * the abandoned one's among them. VARIANT is how the first is abandoned:
 *   unended      released with its encoder never ended and nothing committed
 *   uncommitted  its encoder ended, then released without a commit
 *   freed        as unended, and the target texture and the vertex buffer its draws used are released after it
 * Prints "abandon: round R" after each round and "abandon: VARIANT ROUNDS rounds ok" at the end (exit 0).
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "xnu_m2v.h"

enum { W = 64, H = 64, PF_RGBA8 = 70 };

static Xm2vDevice *dev;
static Xm2vQueue *queue;
static Xm2vRenderPipeline *pso;
static Xm2vTexture *black;
static Xm2vSampler *samp;

#define CK(x) do { if (!(x)) { fprintf(stderr, "%s:%d: %s failed: %s\n", __FILE__, __LINE__, #x, \
	xm2v_last_error() ? xm2v_last_error() : "?"); exit(2); } } while (0)

static Xm2vTexture *texture(int w, int h, uint64_t usage)
{
	Xm2vTextureDesc td = { 2, PF_RGBA8, (uint64_t)w, (uint64_t)h, 1, 1, 1, 1, 0, usage };
	return xm2v_texture_new(dev, &td);
}

static Xm2vBuffer *triangle(void)
{
	const float v[3][5] = { { -1, -1, 0.2f, 0.4f, 0.6f }, { 3, -1, 0.2f, 0.4f, 0.6f }, { -1, 3, 0.2f, 0.4f, 0.6f } };
	return xm2v_buffer_new(dev, sizeof v, 0, v);
}

// A command buffer with a pass into target and `draws` draws of vb; the encoder is left open, for the caller.
static Xm2vCommandBuffer *recorded(Xm2vTexture *target, Xm2vBuffer *vb, int draws, Xm2vRenderEncoder **enc)
{
	const float tint[4] = { 1, 1, 1, 1 };
	Xm2vRenderPassDesc rp;
	memset(&rp, 0, sizeof rp);
	rp.color_attachment_count = 1;
	rp.color_attachments[0].texture = target;
	rp.color_attachments[0].load_action = 2;	// Clear
	rp.color_attachments[0].store_action = 1;
	Xm2vCommandBuffer *cb = xm2v_command_buffer_new(queue);
	CK(cb);
	Xm2vRenderEncoder *e = xm2v_render_encoder_new(cb, &rp);
	CK(e);
	CK(xm2v_render_encoder_set_pipeline(e, pso));
	CK(xm2v_render_encoder_set_vertex_buffer(e, vb, 0, 1));
	CK(xm2v_render_encoder_set_fragment_bytes(e, tint, 16, 0));
	CK(xm2v_render_encoder_set_fragment_texture(e, black, 0));
	CK(xm2v_render_encoder_set_fragment_sampler(e, samp, 0));
	for (int i = 0; i < draws; i++)
		CK(xm2v_render_encoder_draw_primitives(e, 3, 0, 3, 1, 0));
	*enc = e;
	return cb;
}

int main(int argc, char **argv)
{
	if (argc < 5) {
		fprintf(stderr, "usage: %s LOADER ICD METALLIB unended|uncommitted|freed [ROUNDS]\n", argv[0]);
		return 2;
	}
	const char *variant = argv[4];
	int rounds = argc > 5 ? atoi(argv[5]) : 200;
	int unended = !strcmp(variant, "unended"), freed = !strcmp(variant, "freed");
	if (!unended && !freed && strcmp(variant, "uncommitted")) {
		fprintf(stderr, "%s: no variant %s\n", argv[0], variant);
		return 2;
	}
	setvbuf(stdout, 0, _IOLBF, 0);
	FILE *f = fopen(argv[3], "rb");
	CK(f);
	fseek(f, 0, SEEK_END);
	long n = ftell(f);
	fseek(f, 0, SEEK_SET);
	void *lib_bytes = malloc((size_t)n);
	CK(lib_bytes && fread(lib_bytes, 1, (size_t)n, f) == (size_t)n);
	fclose(f);

	dev = xm2v_device_open(argv[1], argv[2], getenv("ABANDON_CACHE"));
	CK(dev);
	queue = xm2v_queue_new(dev);
	Xm2vLibrary *lib = xm2v_library_new_with_data(dev, lib_bytes, (size_t)n);
	CK(queue && lib);
	Xm2vFunction *vs = xm2v_library_new_function(lib, "vb_vertex");
	Xm2vFunction *fs = xm2v_library_new_function(lib, "vb_fragment");
	CK(vs && fs);
	Xm2vSamplerDesc smd;
	memset(&smd, 0, sizeof smd);
	smd.max_anisotropy = 1;
	smd.lod_max_clamp = 1000;
	smd.normalized_coordinates = true;
	samp = xm2v_sampler_new(dev, &smd);
	black = texture(4, 4, 1);
	CK(samp && black);
	uint32_t zeros[16] = { 0 };
	CK(xm2v_texture_replace_region(black, 0, 0, 0, 4, 4, 1, 0, 0, zeros, 16, 0));
	Xm2vVertexAttribute at[2] = { { 0, 29, 0, 1 }, { 1, 30, 8, 1 } };	// float2 position, float3 colour
	Xm2vVertexLayout lay[1] = { { 1, 20, 1, 1, false } };
	Xm2vRenderPipelineDesc pd;
	memset(&pd, 0, sizeof pd);
	pd.vertex_function = vs;
	pd.fragment_function = fs;
	pd.color_attachment_count = 1;
	pd.color_attachments[0] = (Xm2vColorAttachmentDesc){ PF_RGBA8, false, 0, 0, 1, 0, 1, 0, 15 };
	pd.sample_count = 1;
	pd.vertex_attributes = at;
	pd.vertex_attribute_count = 2;
	pd.vertex_layouts = lay;
	pd.vertex_layout_count = 1;
	pso = xm2v_render_pipeline_new(dev, &pd);
	CK(pso);
	Xm2vTexture *rt = texture(W, H, 5);	// ShaderRead | RenderTarget
	Xm2vBuffer *vb = triangle();
	CK(rt && vb);

	for (int r = 1; r <= rounds; r++) {
		Xm2vRenderEncoder *e;
		// A command buffer whose encoder never ended stays counted against its queue (Metal's 64 a queue, where
		// the next xm2v_command_buffer_new waits): those variants take a new queue every 32 rounds, and the old
		// queue's release gives the abandoned ones' pools back.
		if ((unended || freed) && r % 32 == 0) {
			xm2v_queue_release(queue);
			queue = xm2v_queue_new(dev);
			CK(queue);
		}
		Xm2vCommandBuffer *cb = recorded(rt, vb, 4, &e);
		if (!unended && !freed)
			CK(xm2v_render_encoder_end(e));
		xm2v_command_buffer_release(cb);
		if (freed) {
			xm2v_texture_release(rt);
			xm2v_buffer_release(vb);
			rt = texture(W, H, 5);
			vb = triangle();
			CK(rt && vb);
		}
		for (int i = 0; i < 8; i++) {
			cb = recorded(rt, vb, 1, &e);
			CK(xm2v_render_encoder_end(e));
			CK(xm2v_command_buffer_commit(cb));
			CK(xm2v_command_buffer_wait_until_completed(cb, 10000));
			xm2v_command_buffer_release(cb);
		}
		printf("abandon: round %d\n", r);
	}
	printf("abandon: %s %d rounds ok\n", variant, rounds);
	return 0;
}
