// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-audiod: plays the sound macOS plays (/dev/beringia-audio, host/audio.c) on WSLg's PulseAudio, and so on the
 * Windows machine's speakers (docs/superpowers/plans/2026-12-12-sound.md).
 *
 *   beringia-audiod [--instance N] [--device PATH] [--tee FILE] [--null] [--latency-ms MS]
 *
 * The format is fixed (xnu/include/beringia/abi.h: 48 000 Hz, two 32-bit little-endian floats a frame). PulseAudio is
 * found as libpulse finds it (PULSE_SERVER; WSLg sets unix:/mnt/wslg/PulseServer). --null plays nothing (tests);
 * --tee writes every byte it plays, or would play, to FILE.
 *
 * Latency. PulseAudio is asked for MS of buffer (default 40). What waits in this process is held to 3 x MS: when more
 * has come (PulseAudio stalled, or this process was not scheduled), the oldest is dropped and MS of the newest kept,
 * so the sound catches up with the picture instead of trailing it for the rest of the run. Each drop is counted.
 *
 * PulseAudio is connected when the first sound comes, not before.
 *
 * Failures. Without PulseAudio, or after it went away, the device is still read and the sound dropped (so that what
 * plays once it is back is current), and the connection is tried again every 2 s. End of file on the device is the
 * run's end (bh_audio_hangup): the process exits 0, as it does on SIGTERM or SIGINT. It exits 1 when the device
 * cannot be opened (another reader holds it: EBUSY).
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#ifndef AUDIOD_NO_PULSE
#include <pulse/error.h>
#include <pulse/simple.h>
#endif
#include "beringia/abi.h"

#define RATE            BERINGIA_AUDIO_RATE
#define FRAME           BERINGIA_AUDIO_FRAME_BYTES
#define BUF_BYTES       (RATE * FRAME)          /* one second */
#define RETRY_NS        2000000000LL

static volatile sig_atomic_t stop;

static void on_signal(int sig)
{
	(void)sig;
	stop = 1;
}

static long long now_ns(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec * 1000000000LL + ts.tv_nsec;
}

static void say(const char *fmt, ...)
{
	struct timespec ts;
	struct tm tm;
	va_list ap;

	clock_gettime(CLOCK_REALTIME, &ts);
	localtime_r(&ts.tv_sec, &tm);
	fprintf(stderr, "%02d:%02d:%02d.%03ld beringia-audiod: ", tm.tm_hour, tm.tm_min, tm.tm_sec, ts.tv_nsec / 1000000);
	va_start(ap, fmt);
	vfprintf(stderr, fmt, ap);
	va_end(ap);
	fputc('\n', stderr);
}

static unsigned int ms_bytes(unsigned int ms)
{
	return (unsigned int)((unsigned long long)RATE * ms / 1000) * FRAME;
}

struct sink {
	int null;
	unsigned int latency_ms;
	long long next_try;
	unsigned long long failures;
#ifndef AUDIOD_NO_PULSE
	pa_simple *pa;
#endif
};

/* Connected (or --null): 1; not now: 0. */
static int sink_ready(struct sink *s)
{
#ifdef AUDIOD_NO_PULSE
	return s->null;
#else
	pa_sample_spec spec = { .format = PA_SAMPLE_FLOAT32LE, .rate = RATE, .channels = BERINGIA_AUDIO_CHANNELS };
	pa_buffer_attr attr = {
		.maxlength = (uint32_t)-1, .tlength = ms_bytes(s->latency_ms), .prebuf = (uint32_t)-1,
		.minreq = (uint32_t)-1, .fragsize = (uint32_t)-1,
	};
	int err = 0;

	if (s->null || s->pa)
		return 1;
	if (now_ns() < s->next_try)
		return 0;
	s->pa = pa_simple_new(NULL, "Beringia", PA_STREAM_PLAYBACK, NULL, "macOS", &spec, NULL, &attr, &err);
	if (!s->pa) {
		if (s->failures++ % 30 == 0)    /* once a minute while it stays away */
			say("PulseAudio: %s; trying again every 2 s, the sound is dropped until then", pa_strerror(err));
		s->next_try = now_ns() + RETRY_NS;
		return 0;
	}
	say("PulseAudio: playing (%u Hz, %u channels, %u ms buffer)", RATE, BERINGIA_AUDIO_CHANNELS, s->latency_ms);
	s->failures = 0;
	return 1;
#endif
}

/* Play n bytes; 0, or -1 after the connection broke (it is tried again later). */
static int sink_play(struct sink *s, const void *buf, size_t n)
{
#ifdef AUDIOD_NO_PULSE
	(void)buf; (void)n;
	return s->null ? 0 : -1;
#else
	int err = 0;

	if (s->null)
		return 0;
	if (pa_simple_write(s->pa, buf, n, &err) < 0) {
		say("PulseAudio: %s; connecting again", pa_strerror(err));
		pa_simple_free(s->pa);
		s->pa = NULL;
		s->next_try = now_ns() + RETRY_NS;
		return -1;
	}
	return 0;
#endif
}

static void sink_close(struct sink *s)
{
#ifndef AUDIOD_NO_PULSE
	if (s->pa) {
		int err;

		pa_simple_drain(s->pa, &err);
		pa_simple_free(s->pa);
		s->pa = NULL;
	}
#else
	(void)s;
#endif
}

static void usage(void)
{
	fprintf(stderr, "usage: beringia-audiod [--instance N] [--device PATH] [--tee FILE] [--null] [--latency-ms MS]\n");
	exit(2);
}

int main(int argc, char **argv)
{
	static unsigned char buf[BUF_BYTES];
	struct sink sink = { .latency_ms = 40 };
	const char *device = NULL, *tee_path = NULL;
	unsigned long long played = 0, dropped = 0, drops = 0;
	char devbuf[64];
	struct sigaction sa;
	size_t len = 0, max, keep;
	int instance = 0, fd, tee = -1, eof = 0, i;

	for (i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--instance") && i + 1 < argc)
			instance = atoi(argv[++i]);
		else if (!strcmp(argv[i], "--device") && i + 1 < argc)
			device = argv[++i];
		else if (!strcmp(argv[i], "--tee") && i + 1 < argc)
			tee_path = argv[++i];
		else if (!strcmp(argv[i], "--null"))
			sink.null = 1;
		else if (!strcmp(argv[i], "--latency-ms") && i + 1 < argc)
			sink.latency_ms = (unsigned int)atoi(argv[++i]);
		else
			usage();
	}
	if (instance < 0 || sink.latency_ms < 10 || sink.latency_ms > 300)
		usage();
	if (!device) {
		if (instance)
			snprintf(devbuf, sizeof(devbuf), "/dev/beringia-audio%d", instance);
		else
			snprintf(devbuf, sizeof(devbuf), "/dev/beringia-audio");
		device = devbuf;
	}
	keep = ms_bytes(sink.latency_ms);
	max = 3 * keep;

	memset(&sa, 0, sizeof(sa));
	sa.sa_handler = on_signal;
	sigaction(SIGTERM, &sa, NULL);
	sigaction(SIGINT, &sa, NULL);
	signal(SIGPIPE, SIG_IGN);

	fd = open(device, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
	if (fd < 0) {
		say("%s: %s", device, strerror(errno));
		return 1;
	}
	if (tee_path) {
		tee = open(tee_path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
		if (tee < 0) {
			say("%s: %s", tee_path, strerror(errno));
			return 1;
		}
	}
	say("reading %s", device);

	while (!stop && !eof) {
		struct pollfd p = { .fd = fd, .events = POLLIN };
		int ready;

		if (poll(&p, 1, 1000) < 0 && errno != EINTR) {
			say("poll: %s", strerror(errno));
			break;
		}
		/* take everything that is there, holding at most `max` of it */
		for (;;) {
			ssize_t n = read(fd, buf + len, sizeof(buf) - len);

			if (n == 0) {
				eof = 1;
				break;
			}
			if (n < 0) {
				if (errno != EAGAIN && errno != EINTR)
					say("read: %s", strerror(errno));
				break;
			}
			len += (size_t)n;
			if (len > max) {
				size_t drop = len - keep;

				drop -= drop % FRAME;
				memmove(buf, buf + drop, len - drop);
				len -= drop;
				dropped += drop;
				if (drops++ % 100 == 0)
					say("behind: dropped the oldest %zu ms (%llu drops so far)", drop / FRAME * 1000 / RATE,
					    drops);
			}
			if (len == sizeof(buf))
				break;
		}
		len -= len % FRAME;
		if (!len)
			continue;
		ready = sink_ready(&sink);       /* connected at the first sound, not while macOS is silent */
		if (!ready) {
			dropped += len;                 /* nobody to play it to: what plays later is current */
			len = 0;
			continue;
		}
		if (tee >= 0 && write(tee, buf, len) != (ssize_t)len)
			say("tee: %s", strerror(errno));
		if (sink_play(&sink, buf, len) == 0)
			played += len;
		else
			dropped += len;
		len = 0;
	}
	sink_close(&sink);
	say("%s; played %llu ms, dropped %llu ms", eof ? "end of the run" : "stopped", played / FRAME * 1000 / RATE,
	    dropped / FRAME * 1000 / RATE);
	return 0;
}
