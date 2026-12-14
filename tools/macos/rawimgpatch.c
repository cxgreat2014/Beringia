// SPDX-License-Identifier: GPL-2.0-only
// rawimgpatch PATCH OUTPUT [INPUT]: macOS's own RawImagePatch (/usr/lib/libParallelCompression.dylib) restores a disk
// image from an update's RIDIFF10 image patch (the OS and App cryptexes: tools/disk/restore-cryptexes.sh). A patch of
// one variant is a full replacement and needs no INPUT. RawImagePatch checks what it wrote against the digests the
// patch carries ("Digest match"). Exit 0 when it returned 0.
//
// Its one argument, from the decompiled function (analysis/s3-rawimage/out/0x00007ff816aa8ce7__RawImagePatch.c,
// 25A353's x86_64 shared cache): +0x00 a progress callback and +0x08 its context (may be NULL), +0x10 the input path
// (NULL: the output path, :81-82), +0x18 the output path, +0x20 the patch path (:85, AAFileStreamOpenWithPath),
// +0x28 flags (u32, :72; bit 0 reads and writes without the cache, :198), +0x2c the thread count (u32, 0 for the
// default, at most 2, :73-79), +0x30 the log's verbosity (s32, :185).
#include <dlfcn.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

struct raw_image_patch {
	void *progress;
	void *context;
	const char *input;
	const char *output;
	const char *patch;
	uint32_t flags;
	uint32_t threads;
	int32_t verbosity;
	int32_t reserved;
};
_Static_assert(offsetof(struct raw_image_patch, flags) == 0x28, "flags");
_Static_assert(offsetof(struct raw_image_patch, verbosity) == 0x30, "verbosity");

int main(int argc, char **argv)
{
	if (argc != 3 && argc != 4) {
		fprintf(stderr, "usage: %s PATCH OUTPUT [INPUT]\n", argv[0]);
		return 2;
	}
	void *lib = dlopen("/usr/lib/libParallelCompression.dylib", RTLD_NOW);
	if (!lib) {
		fprintf(stderr, "rawimgpatch: %s\n", dlerror());
		return 2;
	}
	int (*patch)(struct raw_image_patch *) = (int (*)(struct raw_image_patch *))dlsym(lib, "RawImagePatch");
	if (!patch) {
		fprintf(stderr, "rawimgpatch: no RawImagePatch: %s\n", dlerror());
		return 2;
	}
	struct raw_image_patch a = {
		.input = argc == 4 ? argv[3] : NULL,
		.output = argv[2],
		.patch = argv[1],
		.verbosity = 1,
	};
	int rc = patch(&a);
	printf("rawimgpatch: RawImagePatch returned %d\n", rc);
	return rc == 0 ? 0 : 1;
}
