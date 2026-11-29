// SPDX-License-Identifier: GPL-2.0-only
/*
 * metaltest - bring-up probe for Metal inside the hosted macOS (as root, from a LaunchDaemon).
 *
 * Lists the Metal devices, asks for the system default one, then checks a blit (fill + copy of a buffer, read back)
 * and a compute kernel compiled from source at run time (out[i] = in[i] * 2 + 1). Every step is logged; a failed step
 * does not stop the next.
 *
 *   metaltest [--delay N]
 */
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static const char *kSource =
    "#include <metal_stdlib>\n"
    "using namespace metal;\n"
    "kernel void twice_plus_one(device const uint *in [[buffer(0)]], device uint *out [[buffer(1)]],\n"
    "                           uint i [[thread_position_in_grid]]) { out[i] = in[i] * 2 + 1; }\n";

int main(int argc, char **argv)
{
	int delay = 0;
	for (int i = 1; i + 1 < argc; i += 2)
		if (!strcmp(argv[i], "--delay"))
			delay = atoi(argv[i + 1]);
	setvbuf(stdout, NULL, _IOLBF, 0);
	sleep((unsigned)delay);
	@autoreleasepool {
		NSArray<id<MTLDevice>> *all = MTLCopyAllDevices();
		printf("metaltest: MTLCopyAllDevices: %lu\n", (unsigned long)all.count);
		for (id<MTLDevice> d in all)
			printf("metaltest:   '%s' registryID 0x%llx lowPower %d headless %d\n", d.name.UTF8String,
			    (unsigned long long)d.registryID, d.lowPower, d.headless);
		id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
		printf("metaltest: MTLCreateSystemDefaultDevice: %s\n", dev ? dev.name.UTF8String : "nil");
		if (!dev)
			return 1;

		const NSUInteger n = 1024;
		id<MTLCommandQueue> queue = [dev newCommandQueue];
		id<MTLBuffer> a = [dev newBufferWithLength:n * 4 options:MTLResourceStorageModeShared];
		id<MTLBuffer> b = [dev newBufferWithLength:n * 4 options:MTLResourceStorageModeShared];
		printf("metaltest: queue %p buffers %p %p\n", (__bridge void *)queue, (__bridge void *)a, (__bridge void *)b);
		if (!queue || !a || !b)
			return 2;

		/* blit: fill a with 0x5a, copy it to b */
		id<MTLCommandBuffer> cb = [queue commandBuffer];
		id<MTLBlitCommandEncoder> blit = [cb blitCommandEncoder];
		[blit fillBuffer:a range:NSMakeRange(0, n * 4) value:0x5a];
		[blit copyFromBuffer:a sourceOffset:0 toBuffer:b destinationOffset:0 size:n * 4];
		[blit endEncoding];
		[cb commit];
		[cb waitUntilCompleted];
		const uint8_t *pb = (const uint8_t *)b.contents;
		NSUInteger bad = 0;
		for (NSUInteger i = 0; i < n * 4; i++)
			bad += pb[i] != 0x5a;
		printf("metaltest: blit status %ld error %s mismatches %lu -> %s\n", (long)cb.status,
		    cb.error ? cb.error.localizedDescription.UTF8String : "none", (unsigned long)bad, bad ? "FAIL" : "PASS");

		/* compute */
		NSError *err = nil;
		id<MTLLibrary> lib = [dev newLibraryWithSource:@(kSource) options:nil error:&err];
		printf("metaltest: newLibraryWithSource: %s%s\n", lib ? "ok" : "nil",
		    err ? [NSString stringWithFormat:@" (%@)", err.localizedDescription].UTF8String : "");
		id<MTLFunction> fn = [lib newFunctionWithName:@"twice_plus_one"];
		id<MTLComputePipelineState> pso = fn ? [dev newComputePipelineStateWithFunction:fn error:&err] : nil;
		printf("metaltest: pipeline: %s\n", pso ? "ok" : "nil");
		if (pso) {
			uint32_t *in = (uint32_t *)a.contents;
			for (NSUInteger i = 0; i < n; i++)
				in[i] = (uint32_t)i;
			cb = [queue commandBuffer];
			id<MTLComputeCommandEncoder> ce = [cb computeCommandEncoder];
			[ce setComputePipelineState:pso];
			[ce setBuffer:a offset:0 atIndex:0];
			[ce setBuffer:b offset:0 atIndex:1];
			[ce dispatchThreads:MTLSizeMake(n, 1, 1) threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
			[ce endEncoding];
			[cb commit];
			[cb waitUntilCompleted];
			const uint32_t *out = (const uint32_t *)b.contents;
			bad = 0;
			for (NSUInteger i = 0; i < n; i++)
				bad += out[i] != i * 2 + 1;
			printf("metaltest: compute status %ld mismatches %lu (out[5]=%u) -> %s\n", (long)cb.status,
			    (unsigned long)bad, out[5], bad ? "FAIL" : "PASS");
		}
	}
	printf("metaltest: done\n");
	return 0;
}
