// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * The stage 1 ring alone (ring.h, ringio.c), both sides in one process on a ring in a memfd, doorbells on eventfds:
 *
 * 1. stream: the guest sends 20000 messages with xr_hdr headers and payloads of 0 to 300000 bytes (so most are not a
 *    multiple of 8, and some are longer than the 64 KiB ring and stream through it); the host checks every byte and
 *    answers every fourth one with an xr_ans of 0 to 100000 bytes, which the guest's reader checks.
 * 2. latency: a header-only message with req and an empty answer, 100000 round trips, spinning (50 us) and not.
 * 3. broken: a guest head more than data_size past the host's tail makes the host's read fail and the ring DEAD.
 *
 *   ringtest       exit 0 and "ringtest: all as expected" when every check passed
 */
#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/eventfd.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include "ringio.h"

struct xr_hdr { uint64_t op_pad, len, req; };   // xnulinux's proto.h layouts: op/pad, len, req
struct xr_ans { uint64_t req, len; };

static struct bgr_io g, h;      // the guest's side and the host's
static int gbell, hbell, fails;
static int kick_host(struct bgr_io *io) { uint64_t one = 1; (void)io; return write(hbell, &one, 8) == 8 ? 0 : -1; }
static int kick_guest(struct bgr_io *io) { uint64_t one = 1; (void)io; return write(gbell, &one, 8) == 8 ? 0 : -1; }

static double now(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

static int read_all(struct bgr_io *io, void *p, size_t n)
{
	while (n) {
		ssize_t k = bgr_io_read(io, p, n);

		if (k <= 0)
			return -1;
		p = (char *)p + k;
		n -= (size_t)k;
	}
	return 0;
}

static unsigned char pat(uint64_t i, uint64_t k) { return (unsigned char)(i * 131 + k * 7 + (k >> 9)); }
static uint64_t rnd(uint64_t *s) { *s ^= *s << 13; *s ^= *s >> 7; *s ^= *s << 17; return *s; }

enum { MSGS = 20000, PINGS = 100000 };
static unsigned char *gbuf, *hbuf;

static void *host_stream(void *unused)
{
	uint64_t s = 99;

	(void)unused;
	for (uint64_t i = 0; i < MSGS; i++) {
		struct xr_hdr m;

		if (read_all(&h, &m, sizeof(m))) {
			printf("WRONG: host: the ring ended at message %llu\n", (unsigned long long)i);
			fails++;
			return 0;
		}
		if (m.op_pad != i || read_all(&h, hbuf, m.len)) {
			printf("WRONG: host: message %llu: op %llu len %llu\n", (unsigned long long)i,
			       (unsigned long long)m.op_pad, (unsigned long long)m.len);
			fails++;
			return 0;
		}
		for (uint64_t k = 0; k < m.len; k++)
			if (hbuf[k] != pat(i, k)) {
				printf("WRONG: host: message %llu byte %llu\n", (unsigned long long)i, (unsigned long long)k);
				fails++;
				return 0;
			}
		if (m.req) {
			struct xr_ans a = { m.req, rnd(&s) % 100001 };

			for (uint64_t k = 0; k < a.len; k++)
				hbuf[k] = pat(m.req + 1000000, k);
			bgr_io_write(&h, &a, sizeof(a));        // as server.c's answer2: header and body apart
			bgr_io_write(&h, hbuf, a.len);
		}
	}
	return 0;
}

static void *guest_reader(void *n)
{
	unsigned char *b = malloc(100008);

	for (uint64_t i = 0; i < (uint64_t)(uintptr_t)n; i++) {
		struct xr_ans a;

		if (read_all(&g, &a, sizeof(a)) || a.len > 100000 || read_all(&g, b, a.len)) {
			printf("WRONG: guest: answer %llu\n", (unsigned long long)i);
			fails++;
			break;
		}
		for (uint64_t k = 0; k < a.len; k++)
			if (b[k] != pat(a.req + 1000000, k)) {
				printf("WRONG: guest: answer %llu (req %llu) byte %llu\n", (unsigned long long)i,
				       (unsigned long long)a.req, (unsigned long long)k);
				fails++;
				free(b);
				return 0;
			}
	}
	free(b);
	return 0;
}

static void *host_echo(void *unused)
{
	(void)unused;
	for (int i = 0; i < PINGS; i++) {
		struct xr_hdr m;
		struct xr_ans a;

		if (read_all(&h, &m, sizeof(m)))
			return 0;
		a.req = m.req;
		a.len = 0;
		bgr_io_write(&h, &a, sizeof(a));
	}
	return 0;
}

static int cmp(const void *a, const void *b) { double x = *(const double *)a, y = *(const double *)b; return x < y ? -1 : x > y; }

static void setup(void *base, uint64_t size, uint64_t data)
{
	bgr_init_header(base, data);
	if (bgr_io_init(&g, base, size, 1, gbell, -1, kick_host, 0) || bgr_io_init(&h, base, size, 0, hbell, -1, kick_guest, 0)) {
		printf("WRONG: the ring does not attach\n");
		exit(1);
	}
}

int main(void)
{
	uint64_t data = 64 << 10, size = BGR_HDR_PAGE + 2 * data, s = 7, answers = 0;
	int memfd = memfd_create("ringtest", 0);
	void *base;
	pthread_t th, tr;
	double t0;

	if (memfd < 0 || ftruncate(memfd, (off_t)size))
		return perror("memfd"), 1;
	base = mmap(0, size, PROT_READ | PROT_WRITE, MAP_SHARED, memfd, 0);
	gbell = eventfd(0, EFD_NONBLOCK);
	hbell = eventfd(0, EFD_NONBLOCK);
	gbuf = malloc(300008);
	hbuf = malloc(300008);
	if (base == MAP_FAILED || gbell < 0 || hbell < 0)
		return perror("setup"), 1;

	// 1. stream
	setup(base, size, data);
	uint64_t *lens = malloc(MSGS * sizeof(*lens)), bytes = 0;
	for (uint64_t i = 0; i < MSGS; i++) {
		uint64_t r = rnd(&s);

		lens[i] = r % 7 == 0 ? r % 300001 : r % 2000;
		if (i % 4 == 1)
			answers++;
	}
	pthread_create(&th, 0, host_stream, 0);
	pthread_create(&tr, 0, guest_reader, (void *)(uintptr_t)answers);
	t0 = now();
	for (uint64_t i = 0; i < MSGS; i++) {
		struct xr_hdr m = { i, lens[i], i % 4 == 1 ? i : 0 };

		for (uint64_t k = 0; k < lens[i]; k++)
			gbuf[k] = pat(i, k);
		// as client.c: a batch's messages in one write, a long tail in another
		if (bgr_io_write(&g, &m, sizeof(m)) < 0 || bgr_io_write(&g, gbuf, lens[i]) < 0) {
			printf("WRONG: guest: writing message %llu\n", (unsigned long long)i);
			fails++;
			break;
		}
		bytes += sizeof(m) + lens[i];
	}
	pthread_join(th, 0);
	pthread_join(tr, 0);
	{
		char a[320], b[320];

		bgr_io_stats(&g, a, sizeof(a));
		bgr_io_stats(&h, b, sizeof(b));
		printf("stream: %d messages, %llu bytes, %llu answers in %.0f ms through a %llu KiB ring\n  %s\n  %s\n", MSGS,
		       (unsigned long long)bytes, (unsigned long long)answers, (now() - t0) * 1e3,
		       (unsigned long long)data >> 10, a, b);
	}

	// 2. latency, spinning and not
	for (int spin = 1; spin >= 0; spin--) {
		static double t[PINGS];

		setup(base, size, data);
		if (!spin)
			g.spin_ns = h.spin_ns = 0;
		pthread_create(&th, 0, host_echo, 0);
		for (int i = 0; i < PINGS; i++) {
			struct xr_hdr m = { 1, 0, (uint64_t)i + 1 };
			struct xr_ans a;

			t0 = now();
			bgr_io_write(&g, &m, sizeof(m));
			if (read_all(&g, &a, sizeof(a)) || a.req != (uint64_t)i + 1 || a.len) {
				printf("WRONG: ping %d\n", i);
				fails++;
				break;
			}
			t[i] = now() - t0;
		}
		pthread_join(th, 0);
		qsort(t, PINGS, sizeof(*t), cmp);
		char a[320];
		bgr_io_stats(&g, a, sizeof(a));
		printf("latency (%s): %d round trips: median %.1f us, p99 %.1f us, max %.1f us\n  %s\n",
		       spin ? "spinning 50 us" : "no spinning", PINGS, t[PINGS / 2] * 1e6, t[PINGS * 99 / 100] * 1e6,
		       t[PINGS - 1] * 1e6, a);
	}

	// 3. a broken ring: the guest's head runs past what the ring holds
	setup(base, size, data);
	__atomic_store_n(&h.r.h->tx_head, data + 8, __ATOMIC_RELEASE);
	char x[8];
	if (bgr_io_read(&h, x, sizeof(x)) != 0 || h.r.h->state != BERINGIA_GPU_DEAD)
		printf("WRONG: a broken ring was read (state %u)\n", h.r.h->state), fails++;
	else
		printf("broken: the host's read failed and the ring is DEAD\n");
	if (bgr_io_write(&g, x, sizeof(x)) != -1)
		printf("WRONG: the guest wrote into a DEAD ring\n"), fails++;

	printf(fails ? "ringtest: %d WRONG\n" : "ringtest: all as expected\n", fails);
	free(lens);	// (LeakSanitizer, scripts/ci/userspace.sh)
	free(gbuf);
	free(hbuf);
	return fails != 0;
}
