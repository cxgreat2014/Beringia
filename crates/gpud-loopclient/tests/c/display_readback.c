// SPDX-License-Identifier: GPL-2.0-or-later
/* Fused display readback ABI and pixel tests, against either the local bridge or the loopback ring.
 * DISPLAY_READBACK_OFFLOAD=1 (the ring only): a display readback in flight must not hold the serving loop. */
#include <pthread.h>
#include <sched.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "xnu_m2v.h"
#include "gen_ops.h"

_Static_assert(OP_xm2v_texture_get_bytes == 27, "legacy get_bytes ABI changed");
_Static_assert(OP_xm2v_texture_display_register == 146, "legacy display registration ABI changed");
_Static_assert(OP_BUFFER_WRITE == 147, "buffer write ABI changed");
_Static_assert(OP_BUFFER_READ == 148, "buffer read ABI changed");
_Static_assert(OP_GET_BYTES_CHANGED == 149, "changed-page ABI changed");
_Static_assert(OP_xm2v_texture_display_readback == 150, "fused readback must append after the internal operations");
_Static_assert(OP_xm2v_texture_display2_frame == 151, "display 2's frame must append after the fused readback");
_Static_assert(OP_xm2v_compute_pipeline_new_with_stage_in == 152, "the stage-input pipeline must append after display 2's frame");
_Static_assert(OP_xm2v_compute_encoder_set_stage_in_region == 153, "the stage-in region must append after the stage-input pipeline");
_Static_assert(OP_xm2v_render_encoder_set_tessellation_factor_buffer == 154, "the tessellation factor buffer must append after the stage-in region");
_Static_assert(OP_xm2v_render_encoder_set_tessellation_factor_scale == 155, "the tessellation factor scale must append after the factor buffer");
_Static_assert(OP_xm2v_render_encoder_draw_patches == 156, "the patch draw must append after the factor scale");
_Static_assert(OP_xm2v_render_encoder_draw_indexed_patches == 157, "the indexed patch draw must append after the patch draw");
_Static_assert(OP_COUNT == 158, "the appended operations: the fused readback, display 2's frame, the two of a compute kernel's stage input and the four of tessellation");

enum { SMALL_W = 64, SMALL_H = 64, LARGE_W = 256, LARGE_H = 256, GUARD = 0xa5 };
static Xm2vDevice *dev;

#define CK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d: %s: %s\n", __LINE__, #x, \
    xm2v_last_error() ? xm2v_last_error() : "?"); exit(2); } } while (0)

static Xm2vTexture *texture(uint32_t w, uint32_t h)
{
    Xm2vTextureDesc d = { 2, 80, w, h, 1, 1, 1, 1, 0, 0 }; /* 2D, BGRA8Unorm */
    Xm2vTexture *t = xm2v_texture_new(dev, &d);
    CK(t);
    return t;
}

static uint8_t pixel(unsigned int seed, uint32_t x, uint32_t y, uint32_t c)
{
    return (uint8_t)(seed + x * 13u + y * 29u + c * 67u);
}

static void fill_rows(uint8_t *p, size_t bpr, uint32_t w, uint32_t h, unsigned int seed)
{
    for (uint32_t y = 0; y < h; y++)
        for (uint32_t x = 0; x < w; x++)
            for (uint32_t c = 0; c < 4; c++)
                p[y * bpr + x * 4 + c] = pixel(seed, x, y, c);
}

static void check_rows(const char *what, const uint8_t *got, const uint8_t *want,
                       size_t bpr, uint32_t w, uint32_t h)
{
    for (uint32_t y = 0; y < h; y++)
        if (memcmp(got + y * bpr, want + y * bpr, (size_t)w * 4)) {
            size_t i = 0;
            while (i < (size_t)w * 4 && got[y * bpr + i] == want[y * bpr + i]) i++;
            fprintf(stderr, "FAIL: %s differs at row %u byte %zu: got %02x want %02x\n", what, y, i,
                    got[y * bpr + i], want[y * bpr + i]);
            exit(1);
        }
}

static void replace(Xm2vTexture *t, const void *pixels, size_t bpr, uint32_t w, uint32_t h)
{
    CK(xm2v_texture_replace_region(t, 0, 0, 0, w, h, 1, 0, 0, pixels, bpr, 0));
}

static void fused(Xm2vTexture *t, void *out, uint32_t sid, uint64_t seed,
                  uint32_t w, uint32_t h, size_t bpr)
{
    CK(xm2v_texture_display_readback(t, out, sid, seed, w, h, 0x42475241u, (uint32_t)bpr));
}

static void upload(Xm2vTexture *t, const void *pixels, uint32_t sid, uint64_t seed,
                   uint32_t w, uint32_t h, size_t bpr)
{
    CK(xm2v_texture_display_upload_register(t, pixels, sid, seed, w, h, 0x42475241u, (uint32_t)bpr));
}

static void readback(Xm2vTexture *t, void *out, uint32_t w, uint32_t h, size_t bpr)
{
    CK(xm2v_texture_get_bytes(t, out, bpr, 0, 0, 0, 0, w, h, 1, 0, 0));
}

static void ack_fault_case(const char *mode)
{
    size_t bpr = SMALL_W * 4, len = bpr * SMALL_H;
    uint8_t *want = malloc(len), *out = malloc(len);
    CK(want && out);
    fill_rows(want, bpr, SMALL_W, SMALL_H, 151);
    memset(out, 0x5a, len);
    Xm2vTexture *t = texture(SMALL_W, SMALL_H);
    replace(t, want, bpr, SMALL_W, SMALL_H);
    if (!strcmp(mode, "repeat") || !strcmp(mode, "stale") || !strcmp(mode, "duplicate")) {
        fused(t, out, 9, 301, SMALL_W, SMALL_H, bpr);
        check_rows("ACK fault first frame", out, want, bpr, SMALL_W, SMALL_H);
        if (strcmp(mode, "stale")) {
            memset(out, 0x5a, len);
            fused(t, out, 9, 302, SMALL_W, SMALL_H, bpr);
            check_rows("ACK fault second frame", out, want, bpr, SMALL_W, SMALL_H);
        }
    } else if (!strcmp(mode, "drop") || !strcmp(mode, "eof")) {
        CK(!xm2v_texture_display_readback(t, out, 9, 301, SMALL_W, SMALL_H, 0x42475241u, (uint32_t)bpr));
        CK(xm2v_texture_get_bytes(t, out, bpr, 0, 0, 0, 0, SMALL_W, SMALL_H, 1, 0, 0));
        check_rows("ACK failure legacy fallback", out, want, bpr, SMALL_W, SMALL_H);
        /* The upload is gated by the same ACK: no acknowledgement, no success. */
        CK(!xm2v_texture_display_upload_register(t, want, 9, 302, SMALL_W, SMALL_H, 0x42475241u, (uint32_t)bpr));
        CK(xm2v_texture_get_bytes(t, out, bpr, 0, 0, 0, 0, SMALL_W, SMALL_H, 1, 0, 0));
        check_rows("ACK failure upload", out, want, bpr, SMALL_W, SMALL_H);
    } else {
        fprintf(stderr, "unknown DISPLAY_READBACK_ACK_MODE=%s\n", mode);
        exit(2);
    }
    xm2v_texture_release(t);
    free(want); free(out);
    printf("PASS: registration ACK fault mode %s\n", mode);
}

/*
 * A display readback is a readback: a copy on the GPU, a wait and 64 MB unpacked here. One loop serves the
 * connection, and WindowServer's other threads send their calls on it meanwhile, so the loop must hand the readback
 * to a thread as it does a get_bytes (test/readback_offload.c). One 4096x4096 display readback runs on a thread; this
 * thread makes light calls (xm2v_device_name) on the same connection until it is back. Each must return promptly.
 */
enum { BIG_W = 4096, BIG_H = 4096, LIGHT_MAX_US = 5000 };
struct inflight { Xm2vTexture *t; uint8_t *out; volatile int started, done; bool ok; };

static double now_s(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec / 1e9;
}

static void *inflight_thread(void *p)
{
    struct inflight *f = p;
    f->started = 1;
    f->ok = xm2v_texture_display_readback(f->t, f->out, 7, 402, BIG_W, BIG_H, 0x42475241u, BIG_W * 4);
    f->done = 1;
    return 0;
}

static void offload_case(void)
{
    size_t bpr = BIG_W * 4, len = bpr * BIG_H;
    uint8_t *want = malloc(len), *out = malloc(len);
    char name[256];
    CK(want && out);
    for (size_t i = 0; i < len; i++) want[i] = (uint8_t)((i * 2654435761u) >> 13);
    Xm2vTexture *t = texture(BIG_W, BIG_H);
    replace(t, want, bpr, BIG_W, BIG_H);
    memset(out, 0, len);
    fused(t, out, 7, 401, BIG_W, BIG_H, bpr);   /* out now holds the texture's bytes: the next answer is small */
    check_rows("offload warm-up", out, want, bpr, BIG_W, BIG_H);
    struct inflight f = { .t = t, .out = out };
    pthread_t th;
    CK(!pthread_create(&th, 0, inflight_thread, &f));
    while (!f.started) sched_yield();
    double began = now_s(), worst = 0;
    int calls = 0;
    while (!f.done) {                             /* every call sent before the readback's answer came */
        double t0 = now_s();
        CK(xm2v_device_name(dev, name, sizeof name));
        double took = now_s() - t0;
        if (took > worst) worst = took;
        calls++;
        struct timespec gap = { 0, 500 * 1000 };
        nanosleep(&gap, 0);
    }
    double window = now_s() - began;
    pthread_join(th, 0);
    CK(f.ok);
    check_rows("offload readback", out, want, bpr, BIG_W, BIG_H);
    printf("display readback offload: readback %.1f ms, %d light calls in it, worst %.3f ms\n", window * 1e3, calls,
           worst * 1e3);
    if (calls < 3) { fprintf(stderr, "FAIL: only %d light calls were answered while the readback ran\n", calls); exit(1); }
    if (worst * 1e6 > LIGHT_MAX_US) {
        fprintf(stderr, "FAIL: a light call waited %.1f ms for the display readback: the serving loop runs it in line\n",
                worst * 1e3);
        exit(1);
    }
    xm2v_texture_release(t);
    free(want); free(out);
    puts("PASS: a display readback in flight holds no light call");
}

static void check_guards(const char *what, const uint8_t *p, size_t bpr, uint32_t w, uint32_t h, size_t bytes)
{
    for (uint32_t y = 0; y < h; y++)
        for (size_t x = (size_t)w * 4; x < bpr; x++)
            if (p[y * bpr + x] != GUARD) { fprintf(stderr, "FAIL: %s row guard changed\n", what); exit(1); }
    for (size_t i = bpr * h; i < bytes; i++)
        if (p[i] != GUARD) { fprintf(stderr, "FAIL: %s trailing guard changed\n", what); exit(1); }
}

int main(int argc, char **argv)
{
    if (argc != 3) {
        fprintf(stderr, "usage: %s LOADER ICD\n", argv[0]);
        return 2;
    }
    dev = xm2v_device_open(argv[1], argv[2], "/tmp/m2v-cache");
    CK(dev);
    const char *ack_mode = getenv("DISPLAY_READBACK_ACK_MODE");
    if (ack_mode) {
        ack_fault_case(ack_mode);
        xm2v_device_release(dev);
        return 0;
    }
    if (getenv("DISPLAY_READBACK_OFFLOAD")) {
        offload_case();
        xm2v_device_release(dev);
        return 0;
    }

    /* Small dense reads take the whole-response path. */
    size_t small_bpr = SMALL_W * 4, small_len = small_bpr * SMALL_H;
    uint8_t *a = malloc(small_len), *b = malloc(small_len), *out = malloc(small_len);
    CK(a && b && out);
    fill_rows(a, small_bpr, SMALL_W, SMALL_H, 11);
    fill_rows(b, small_bpr, SMALL_W, SMALL_H, 97);
    Xm2vTexture *small = texture(SMALL_W, SMALL_H);
    replace(small, a, small_bpr, SMALL_W, SMALL_H);
    memcpy(out, b, small_len);
    fused(small, out, 1, 101, SMALL_W, SMALL_H, small_bpr);
    check_rows("small whole", out, a, small_bpr, SMALL_W, SMALL_H);

    /* Upload+register installs the caller's CPU bytes in the texture without a GPU readback. */
    upload(small, b, 1, 102, SMALL_W, SMALL_H, small_bpr);
    memset(out, 0x5a, small_len);
    readback(small, out, SMALL_W, SMALL_H, small_bpr);
    check_rows("upload dense", out, b, small_bpr, SMALL_W, SMALL_H);

    /* A large no-change read, then a full change and a one-page change, use changed-page mode unless forced whole. */
    size_t large_bpr = LARGE_W * 4, large_len = large_bpr * LARGE_H;
    uint8_t *la = malloc(large_len), *lb = malloc(large_len), *expected = malloc(large_len), *lo = malloc(large_len);
    CK(la && lb && expected && lo);
    fill_rows(la, large_bpr, LARGE_W, LARGE_H, 23);
    fill_rows(lb, large_bpr, LARGE_W, LARGE_H, 71);
    Xm2vTexture *large = texture(LARGE_W, LARGE_H);
    replace(large, la, large_bpr, LARGE_W, LARGE_H);
    memcpy(lo, la, large_len);
    fused(large, lo, 2, 201, LARGE_W, LARGE_H, large_bpr);
    check_rows("large no-change", lo, la, large_bpr, LARGE_W, LARGE_H);

    replace(large, lb, large_bpr, LARGE_W, LARGE_H);
    fused(large, lo, 2, 202, LARGE_W, LARGE_H, large_bpr);
    check_rows("large full-change", lo, lb, large_bpr, LARGE_W, LARGE_H);

    enum { PATCH_W = 64, PATCH_H = 4, PATCH_Y = 16 }; /* one 4 KiB page, one quarter of each row */
    size_t patch_bpr = PATCH_W * 4, patch_len = patch_bpr * PATCH_H;
    uint8_t *patch = malloc(patch_len);
    CK(patch);
    fill_rows(patch, patch_bpr, PATCH_W, PATCH_H, 139);
    CK(xm2v_texture_replace_region(large, 0, PATCH_Y, 0, PATCH_W, PATCH_H, 1, 0, 0, patch, patch_bpr, 0));
    memcpy(expected, lb, large_len);
    for (uint32_t y = 0; y < PATCH_H; y++)
        memcpy(expected + (PATCH_Y + y) * large_bpr, patch + y * patch_bpr, patch_bpr);
    fused(large, lo, 2, 203, LARGE_W, LARGE_H, large_bpr);
    check_rows("large one-page-change", lo, expected, large_bpr, LARGE_W, LARGE_H);

    /* Non-dense rows must preserve every guard, while the registered/readback side keeps the original stride. */
    size_t padded_bpr = large_bpr + 64, padded_len = padded_bpr * LARGE_H + 64;
    uint8_t *padded = malloc(padded_len), *padded_expected = malloc(padded_len);
    CK(padded && padded_expected);
    memset(padded, GUARD, padded_len); memset(padded_expected, GUARD, padded_len);
    for (uint32_t y = 0; y < LARGE_H; y++) {
        memcpy(padded + y * padded_bpr, expected + y * large_bpr, large_bpr);
        memcpy(padded_expected + y * padded_bpr, expected + y * large_bpr, large_bpr);
    }
    /* Force one changed page so the non-dense changed-page unpack path is exercised even with an otherwise equal image. */
    CK(xm2v_texture_replace_region(large, 0, PATCH_Y, 0, PATCH_W, 1, 1, 0, 0, patch, patch_bpr, 0));
    for (uint32_t x = 0; x < PATCH_W * 4; x++) padded_expected[PATCH_Y * padded_bpr + x] ^= 0xff;
    uint8_t *inverse = malloc(patch_bpr);
    CK(inverse);
    for (uint32_t x = 0; x < patch_bpr; x++) inverse[x] = patch[x] ^ 0xff;
    CK(xm2v_texture_replace_region(large, 0, PATCH_Y, 0, PATCH_W, 1, 1, 0, 0, inverse, patch_bpr, 0));
    fused(large, padded, 2, 204, LARGE_W, LARGE_H, padded_bpr);
    check_rows("padded rows", padded, padded_expected, padded_bpr, LARGE_W, LARGE_H);
    check_guards("padded", padded, padded_bpr, LARGE_W, LARGE_H, padded_len);

    /* The upload packs padded source rows on the way out and must not touch the caller's guards. */
    for (uint32_t y = 0; y < LARGE_H; y++) memcpy(padded + y * padded_bpr, lb + y * large_bpr, large_bpr);
    for (uint32_t y = 0; y < LARGE_H; y++) memcpy(lo + y * large_bpr, padded + y * padded_bpr, large_bpr);
    check_rows("upload source", lo, lb, large_bpr, LARGE_W, LARGE_H);
    CK(xm2v_texture_replace_region(large, 0, 0, 0, LARGE_W, LARGE_H, 1, 0, 0, padded, padded_bpr, 0));
    memset(lo, 0x5a, large_len);
    readback(large, lo, LARGE_W, LARGE_H, large_bpr);
    check_rows("control padded replace", lo, lb, large_bpr, LARGE_W, LARGE_H);
    upload(large, padded, 2, 205, LARGE_W, LARGE_H, padded_bpr);
    memset(lo, 0x5a, large_len);
    readback(large, lo, LARGE_W, LARGE_H, large_bpr);
    check_rows("upload padded rows", lo, lb, large_bpr, LARGE_W, LARGE_H);
    check_guards("upload padded source", padded, padded_bpr, LARGE_W, LARGE_H, padded_len);

    /* Public validation failures do not send a request. */
    CK(!xm2v_texture_display_readback(large, padded, 0, 1, LARGE_W, LARGE_H, 0x42475241u, padded_bpr));
    CK(!xm2v_texture_display_readback(large, padded, 2, 1, LARGE_W, LARGE_H, 0x52474241u, padded_bpr));
    CK(!xm2v_texture_display_readback(large, padded, 2, 1, LARGE_W, LARGE_H, 0x42475241u, LARGE_W * 4 - 4));
    CK(!xm2v_texture_display_upload_register(large, NULL, 2, 1, LARGE_W, LARGE_H, 0x42475241u, padded_bpr));
    CK(!xm2v_texture_display_upload_register(large, padded, 0, 1, LARGE_W, LARGE_H, 0x42475241u, padded_bpr));
    CK(!xm2v_texture_display_upload_register(large, padded, 2, 1, LARGE_W, LARGE_H, 0x52474241u, padded_bpr));
    CK(!xm2v_texture_display_upload_register(large, padded, 2, 1, LARGE_W, LARGE_H, 0x42475241u, LARGE_W * 4 - 4));

    xm2v_texture_release(small); xm2v_texture_release(large); xm2v_device_release(dev);
    free(a); free(b); free(out); free(la); free(lb); free(expected); free(lo);
    free(patch); free(inverse); free(padded); free(padded_expected);
    puts("PASS: display readback ABI, whole, changed pages, padded stride and local/remote pixels");
    return 0;
}
