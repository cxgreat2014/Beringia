// SPDX-License-Identifier: GPL-2.0-only
/*
 * metaltest - bring-up probe for Metal inside the hosted macOS (as root, from a LaunchDaemon).
 *
 * Lists the Metal devices, asks for the system default one, then checks a blit (fill + copy of a buffer, read back)
 * and a compute kernel compiled from source at run time (out[i] = in[i] * 2 + 1). Every step is logged with the time
 * it took; a failed step does not stop the next. The device is whatever the CPU Metal plugin gives this process: the
 * CPU one, or the remote one on the host's GPU when the plugin's libxnu_m2v is xnulinux's switch and XM2V_REMOTE is
 * set (gpu/dxg/README.md). The last line is a summary for scripts; the exit status is 3 if a check failed.
 *
 *   metaltest [--delay N] [--empty N] [--n ELEMENTS] [--repeat N] [--render FRAMES] [--hold N]
 *
 *   --empty N        first, N empty command buffers, each committed and waited for: their median and p99 in us (ADR
 *                    0008 stage 1's latency criterion); the first one that does not complete ends the program (exit
 *                    4), so a test that kills the remote device's daemon sees the failure at once
 *   --n ELEMENTS     the blit's and the kernel's buffers, in 32-bit elements (default 1024; rounded up to 64)
 *   --repeat N       N more dispatches of the kernel, each committed and waited for: their median and mean
 *   --render FRAMES  a triangle into a 1280x800 BGRA8 target FRAMES times, the last one waited for, then read back
 *                    (the scene of xnulinux's gpu/xnu-m2v-remote/mt.m, whose library needs Apple's compiler; here the
 *                    shaders are compiled from source like the kernel): ms per frame, the read-back, two pixels
 *   --hold N         keep the device N seconds before exiting: xm2v-server prints its statistics every 10 s
 */
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static const char *kSource =
    "#include <metal_stdlib>\n"
    "using namespace metal;\n"
    "kernel void twice_plus_one(device const uint *in [[buffer(0)]], device uint *out [[buffer(1)]],\n"
    "                           uint i [[thread_position_in_grid]]) { out[i] = in[i] * 2 + 1; }\n";

/* one orange-red triangle over most of the target; the clear colour is a dark blue */
static const char *kRenderSource =
    "#include <metal_stdlib>\n"
    "using namespace metal;\n"
    "struct V { float4 pos [[position]]; float4 color; };\n"
    "vertex V tri_vertex(uint vid [[vertex_id]]) {\n"
    "    const float2 p[3] = { float2(-0.8, -0.8), float2(0.8, -0.8), float2(0.0, 0.8) };\n"
    "    V o; o.pos = float4(p[vid], 0.0, 1.0); o.color = float4(1.0, 0.2, 0.0, 1.0); return o;\n"
    "}\n"
    "fragment float4 tri_fragment(V in [[stage_in]]) { return in.color; }\n";

static double now_ms(void)
{
	return (double)clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 1e6;
}

static int cmp_double(const void *a, const void *b)
{
	double x = *(const double *)a, y = *(const double *)b;
	return x < y ? -1 : x > y;
}

/* the expected byte, give or take the rounding of a float colour */
static int near(int got, int want)
{
	return got >= want - 2 && got <= want + 2;
}

int main(int argc, char **argv)
{
	int delay = 0, empty = 0, repeat = 0, frames = 0, hold = 0, failures = 0;
	unsigned long n = 1024;
	for (int i = 1; i < argc; i += 2) {
		const char *v = i + 1 < argc ? argv[i + 1] : NULL;
		if (!v) {
			fprintf(stderr, "metaltest: %s wants a value\n", argv[i]);
			return 64;
		}
		if (!strcmp(argv[i], "--delay"))
			delay = atoi(v);
		else if (!strcmp(argv[i], "--empty"))
			empty = atoi(v);
		else if (!strcmp(argv[i], "--n"))
			n = strtoul(v, NULL, 0);
		else if (!strcmp(argv[i], "--repeat"))
			repeat = atoi(v);
		else if (!strcmp(argv[i], "--render"))
			frames = atoi(v);
		else if (!strcmp(argv[i], "--hold"))
			hold = atoi(v);
		else {
			fprintf(stderr, "usage: metaltest [--delay N] [--empty N] [--n ELEMENTS] [--repeat N] [--render FRAMES]"
			    " [--hold N]\n");
			return 64;
		}
	}
	/* the buffers take n * 4 bytes, and the repeat times are an array */
	if (delay < 0 || empty < 0 || repeat < 0 || frames < 0 || hold < 0 || n > (1ul << 28)) {
		fprintf(stderr, "metaltest: counts must not be negative, and --n at most %lu\n", 1ul << 28);
		return 64;
	}
	/* a whole number of 64-thread groups: the dispatch below needs no bounds check */
	n = n < 64 ? 64 : (n + 63) / 64 * 64;
	setvbuf(stdout, NULL, _IOLBF, 0);
	sleep((unsigned)delay);
	double t_start = now_ms(), t, t_create, t_blit = -1, t_compile = -1, t_pipeline = -1, t_compute = -1;
	double rep_median = -1, rep_mean = -1, per_frame = -1, t_readback = -1, t_total = -1, empty_median = -1;
	char devname[256] = "nil";
	@autoreleasepool {
		/* the first call opens the plugin's one device (for the remote one: a connection and a device on the host) */
		t = now_ms();
		NSArray<id<MTLDevice>> *all = MTLCopyAllDevices();
		printf("metaltest: MTLCopyAllDevices: %lu (%.1f ms)\n", (unsigned long)all.count, now_ms() - t);
		for (id<MTLDevice> d in all)
			printf("metaltest:   '%s' registryID 0x%llx lowPower %d headless %d\n", d.name.UTF8String,
			    (unsigned long long)d.registryID, d.lowPower, d.headless);
		id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
		t_create = now_ms() - t_start;
		printf("metaltest: MTLCreateSystemDefaultDevice: %s (%.1f ms since the start)\n",
		    dev ? dev.name.UTF8String : "nil", t_create);
		if (!dev)
			return 1;
		snprintf(devname, sizeof devname, "%s", dev.name.UTF8String);

		id<MTLCommandQueue> queue = [dev newCommandQueue];
		id<MTLBuffer> a = [dev newBufferWithLength:n * 4 options:MTLResourceStorageModeShared];
		id<MTLBuffer> b = [dev newBufferWithLength:n * 4 options:MTLResourceStorageModeShared];
		printf("metaltest: queue %p buffers %p %p of %lu bytes\n", (__bridge void *)queue, (__bridge void *)a,
		    (__bridge void *)b, n * 4);
		if (!queue || !a || !b)
			return 2;

		/* empty command buffers, each committed and waited for, after 100 not counted */
		if (empty > 0) {
			double *et = calloc((size_t)empty, sizeof *et);
			if (!et) {
				fprintf(stderr, "metaltest: no memory for %d empty command buffers\n", empty);
				return 70;
			}
			for (int r = -100; r < empty; r++) {
				@autoreleasepool {
					t = now_ms();
					id<MTLCommandBuffer> ecb = [queue commandBuffer];
					[ecb commit];
					[ecb waitUntilCompleted];
					if (ecb.status != MTLCommandBufferStatusCompleted) {
						printf("metaltest: empty command buffer %d: status %ld error %s -> FAIL\n", r, (long)ecb.status,
						    ecb.error ? ecb.error.localizedDescription.UTF8String : "none");
						return 4;
					}
					if (r >= 0)
						et[r] = (now_ms() - t) * 1e3;
				}
			}
			double sum = 0;
			for (int r = 0; r < empty; r++)
				sum += et[r];
			qsort(et, (size_t)empty, sizeof *et, cmp_double);
			empty_median = et[empty / 2];
			printf("metaltest: %d empty command buffers, each committed and waited for: median %.1f us p99 %.1f us mean "
			    "%.1f us min %.1f us max %.1f us\n", empty, empty_median, et[(int)(empty * 0.99)], sum / empty, et[0],
			    et[empty - 1]);
			free(et);
		}

		/* blit: fill a with 0x5a, copy it to b */
		t = now_ms();
		id<MTLCommandBuffer> cb = [queue commandBuffer];
		id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
		[blit fillBuffer:a range:NSMakeRange(0, n * 4) value:0x5a];
		[blit copyFromBuffer:a sourceOffset:0 toBuffer:b destinationOffset:0 size:n * 4];
		[blit endEncoding];
		[cb commit];
		[cb waitUntilCompleted];
		t_blit = now_ms() - t;
		const uint8_t *pb = (const uint8_t *)b.contents;
		NSUInteger bad = 0;
		for (NSUInteger i = 0; i < n * 4; i++)
			bad += pb[i] != 0x5a;
		failures += bad != 0;
		printf("metaltest: blit status %ld error %s mismatches %lu (%.1f ms) -> %s\n", (long)cb.status,
		    cb.error ? cb.error.localizedDescription.UTF8String : "none", (unsigned long)bad, t_blit,
		    bad ? "FAIL" : "PASS");

		/* compute */
		NSError *err = nil;
		t = now_ms();
		id<MTLLibrary> lib = [dev newLibraryWithSource:@(kSource) options:nil error:&err];
		t_compile = now_ms() - t;
		printf("metaltest: newLibraryWithSource: %s%s (%.1f ms)\n", lib ? "ok" : "nil",
		    err ? [NSString stringWithFormat:@" (%@)", err.localizedDescription].UTF8String : "", t_compile);
		t = now_ms();
		id<MTLFunction> fn = [lib newFunctionWithName:@"twice_plus_one"];
		id<MTLComputePipelineState> pso = fn ? [dev newComputePipelineStateWithFunction:fn error:&err] : nil;
		t_pipeline = now_ms() - t;
		printf("metaltest: pipeline: %s (%.1f ms)\n", pso ? "ok" : "nil", t_pipeline);
		failures += !pso;
		if (pso) {
			uint32_t *in = (uint32_t *)a.contents;
			for (NSUInteger i = 0; i < n; i++)
				in[i] = (uint32_t)i;
			double *times = calloc((size_t)repeat + 1, sizeof *times);
			if (!times) {
				fprintf(stderr, "metaltest: no memory for %d repeats\n", repeat);
				return 70;
			}
			for (int r = 0; r <= repeat; r++) {
				t = now_ms();
				cb = [queue commandBuffer];
				id<MTLComputeCommandEncoder> ce = [cb computeCommandEncoder];
				[ce setComputePipelineState:pso];
				[ce setBuffer:a offset:0 atIndex:0];
				[ce setBuffer:b offset:0 atIndex:1];
				[ce dispatchThreads:MTLSizeMake(n, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
				[ce endEncoding];
				[cb commit];
				[cb waitUntilCompleted];
				times[r] = now_ms() - t;
				if (r == 0 || r == repeat) {
					const uint32_t *out = (const uint32_t *)b.contents;
					bad = 0;
					for (NSUInteger i = 0; i < n; i++)
						bad += out[i] != i * 2 + 1;
					failures += bad != 0;
					printf("metaltest: compute%s status %ld mismatches %lu (out[5]=%u) (%.1f ms) -> %s\n",
					    r ? " (last repeat)" : "", (long)cb.status, (unsigned long)bad, out[5], times[r],
					    bad ? "FAIL" : "PASS");
				}
			}
			t_compute = times[0];
			if (repeat > 0) {
				double sum = 0;
				for (int r = 1; r <= repeat; r++)
					sum += times[r];
				rep_mean = sum / repeat;
				qsort(times + 1, (size_t)repeat, sizeof *times, cmp_double);
				rep_median = times[1 + repeat / 2];
				printf("metaltest: %d more dispatches of %lu threads, each committed and waited for: median %.3f ms,"
				       " mean %.3f ms, min %.3f ms, max %.3f ms\n",
				    repeat, n, rep_median, rep_mean, times[1], times[repeat]);
			}
			free(times);
		}

		/* render */
		if (frames > 0) {
			const NSUInteger w = 1280, h = 800;
			t = now_ms();
			id<MTLLibrary> rlib = [dev newLibraryWithSource:@(kRenderSource) options:nil error:&err];
			MTLRenderPipelineDescriptor *pd = [MTLRenderPipelineDescriptor new];
			pd.vertexFunction = [rlib newFunctionWithName:@"tri_vertex"];
			pd.fragmentFunction = [rlib newFunctionWithName:@"tri_fragment"];
			pd.colorAttachments[0].pixelFormat = MTLPixelFormatBGRA8Unorm;
			id<MTLRenderPipelineState> rpso =
			    rlib ? [dev newRenderPipelineStateWithDescriptor:pd error:&err] : nil;
			printf("metaltest: render pipeline: %s%s (%.1f ms)\n", rpso ? "ok" : "nil",
			    err && !rpso ? [NSString stringWithFormat:@" (%@)", err.localizedDescription].UTF8String : "",
			    now_ms() - t);
			MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
												 width:w
												height:h
											     mipmapped:NO];
			td.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead;
			td.storageMode = MTLStorageModeManaged;
			id<MTLTexture> tex = rpso ? [dev newTextureWithDescriptor:td] : nil;
			failures += !tex;
			if (tex) {
				t = now_ms();
				for (int f = 0; f < frames; f++) {
					cb = [queue commandBuffer];
					MTLRenderPassDescriptor *rp = [MTLRenderPassDescriptor new];
					rp.colorAttachments[0].texture = tex;
					rp.colorAttachments[0].loadAction = MTLLoadActionClear;
					rp.colorAttachments[0].storeAction = MTLStoreActionStore;
					rp.colorAttachments[0].clearColor = MTLClearColorMake(0, 0, 0.3, 1);
					id<MTLRenderCommandEncoder> re = [cb renderCommandEncoderWithDescriptor:rp];
					[re setRenderPipelineState:rpso];
					[re setViewport:(MTLViewport){0, 0, (double)w, (double)h, 0, 1}];
					[re drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
					[re endEncoding];
					if (f == frames - 1) {
						/* a managed texture's CPU copy is current only after a synchronize */
						id<MTLBlitCommandEncoder> sync = [cb blitCommandEncoder];
						[sync synchronizeResource:tex];
						[sync endEncoding];
					}
					[cb commit];
					if (f == frames - 1)
						[cb waitUntilCompleted];
				}
				per_frame = (now_ms() - t) / frames;
				printf("metaltest: %d frames at %lux%lu, the last waited for: %.3f ms a frame, status %ld error %s\n",
				    frames, (unsigned long)w, (unsigned long)h, per_frame, (long)cb.status,
				    cb.error ? cb.error.localizedDescription.UTF8String : "none");
				uint8_t *px = malloc(w * h * 4);
				t = now_ms();
				[tex getBytes:px bytesPerRow:w * 4 fromRegion:MTLRegionMake2D(0, 0, w, h) mipmapLevel:0];
				t_readback = now_ms() - t;
				const uint8_t *c = px + (h / 2 * w + w / 2) * 4, *k = px;
				/* BGRA: the triangle (1.0, 0.2, 0.0) in the centre, the clear colour (0, 0, 0.3) in the corner */
				int ok = near(c[0], 0) && near(c[1], 51) && near(c[2], 255) && near(c[3], 255) && near(k[0], 77) &&
				    near(k[1], 0) && near(k[2], 0) && near(k[3], 255);
				failures += !ok;
				printf("metaltest: getBytes %lu bytes (%.1f ms); centre bgra %d %d %d %d, corner %d %d %d %d -> %s\n",
				    (unsigned long)(w * h * 4), t_readback, c[0], c[1], c[2], c[3], k[0], k[1], k[2], k[3],
				    ok ? "PASS" : "FAIL");
				free(px);
			}
		}
		t_total = now_ms() - t_start;
		if (hold > 0) {
			printf("metaltest: holding the device for %d s\n", hold);
			sleep((unsigned)hold);
		}
	}
	printf("metaltest: summary device '%s' n %lu create %.1f blit %.1f compile %.1f pipeline %.1f compute %.1f"
	       " repeat-median %.3f repeat-mean %.3f frame %.3f readback %.1f total %.1f ms, empty-median %.1f us, %d failed\n",
	    devname, n, t_create, t_blit, t_compile, t_pipeline, t_compute, rep_median, rep_mean, per_frame, t_readback,
	    t_total, empty_median, failures);
	printf("metaltest: done\n");
	return failures ? 3 : 0;
}
