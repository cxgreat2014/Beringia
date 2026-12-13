// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-audiod: plays the sound macOS plays (/dev/beringia-audio, native/linux/host/audio.c) on the Windows machine's speakers
 * (docs/superpowers/plans/2026-12-12-sound.md): to the desktop's window, which plays it (crates/windows,
 * beringia-windows.exe, WASAPI) over a socket, or on WSLg's PulseAudio (no --listen-*).
 *
 *   beringia-audiod [--instance N] [--device PATH] [--tee FILE] [--null] [--latency-ms MS]
 *                   [--listen-vsock PORT | --listen-unix PATH]
 *
 * --listen-vsock PORT: the Windows player connects to this AF_VSOCK port with an AF_HYPERV socket (the VM's id from
 * wslinfo --vm-id, the service id HV_GUID_VSOCK_TEMPLATE with PORT). WSLg's PulseAudio crackles (its RDP sink: the same
 * file crackled there and played clean through Windows itself, 2026-12-13), so the customer entry uses the player.
 * --listen-unix PATH is the same on a Unix socket (tests). One player at a time: a new connection replaces the old one.
 * A connection starts with struct audio_hello ("BRAU", version 1, rate, channels, bytes a frame), then the frames as
 * they come. The socket is never waited on: what it does not take waits here, held to 3 x MS like PulseAudio's.
 *
 * The format is fixed (native/include/beringia/abi.h: 48 000 Hz, two 32-bit little-endian floats a frame). PulseAudio is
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
#include <sys/socket.h>
#include <sys/un.h>
#include <linux/vm_sockets.h>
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

/* The first bytes of a player's connection (little-endian): what the frames that follow are. */
struct audio_hello {
	char magic[4];                  /* "BRAU" */
	uint16_t version;               /* 1 */
	uint16_t channels;
	uint32_t rate;
	uint32_t frame_bytes;
};

struct sink {
	int null;
	unsigned int latency_ms;
	int listen_fd;                  /* a socket for the Windows player, or -1: PulseAudio */
	int client_fd;
	unsigned char carry[FRAME];     /* the rest of a frame the socket took only part of: sent before anything else */
	size_t carry_len;
	long long next_try;
	unsigned long long failures;
#ifndef AUDIOD_NO_PULSE
	pa_simple *pa;
#endif
};

static void sock_drop_client(struct sink *s, const char *why)
{
	if (s->client_fd < 0)
		return;
	say("player: %s", why);
	close(s->client_fd);
	s->client_fd = -1;
	s->carry_len = 0;
}

/* Take a waiting connection (it replaces the one there was) and greet it. 1 when a player is connected. */
static int sock_ready(struct sink *s)
{
	struct audio_hello h = { .magic = { 'B', 'R', 'A', 'U' }, .version = 1, .channels = BERINGIA_AUDIO_CHANNELS,
		.rate = RATE, .frame_bytes = FRAME };
	int fd;

	while ((fd = accept4(s->listen_fd, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC)) >= 0) {
		sock_drop_client(s, "replaced by a new connection");
		/* a fresh socket's buffer always takes 16 bytes */
		if (send(fd, &h, sizeof(h), MSG_NOSIGNAL | MSG_DONTWAIT) != (ssize_t)sizeof(h)) {
			close(fd);
			continue;
		}
		s->client_fd = fd;
		say("player: connected");
	}
	return s->client_fd >= 0;
}

/* Send what the socket takes now: the bytes of buf it consumed (whole frames, a split one finished from carry). */
static ssize_t sock_play(struct sink *s, const unsigned char *buf, size_t n)
{
	ssize_t w;

	while (s->carry_len) {
		w = send(s->client_fd, s->carry + FRAME - s->carry_len, s->carry_len, MSG_NOSIGNAL | MSG_DONTWAIT);
		if (w < 0)
			goto failed;
		s->carry_len -= (size_t)w;
	}
	w = send(s->client_fd, buf, n, MSG_NOSIGNAL | MSG_DONTWAIT);
	if (w < 0)
		goto failed;
	if (w % FRAME) {                /* finish that frame from carry, so that the stream stays whole frames */
		size_t start = (size_t)w - (size_t)w % FRAME;

		s->carry_len = FRAME - (size_t)w % FRAME;
		memcpy(s->carry + FRAME - s->carry_len, buf + start + FRAME - s->carry_len, s->carry_len);
		w = (ssize_t)(start + FRAME);
	}
	return w;
failed:
	if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR)
		return 0;
	sock_drop_client(s, strerror(errno));
	return -1;
}

/* Connected (or --null): 1; not now: 0. */
static int sink_ready(struct sink *s)
{
#ifdef AUDIOD_NO_PULSE
	if (s->listen_fd >= 0)
		return sock_ready(s);
	return s->null;
#else
	pa_sample_spec spec = { .format = PA_SAMPLE_FLOAT32LE, .rate = RATE, .channels = BERINGIA_AUDIO_CHANNELS };
	pa_buffer_attr attr = {
		.maxlength = (uint32_t)-1, .tlength = ms_bytes(s->latency_ms), .prebuf = (uint32_t)-1,
		.minreq = (uint32_t)-1, .fragsize = (uint32_t)-1,
	};
	int err = 0;

	if (s->listen_fd >= 0)
		return sock_ready(s);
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

/* Play n bytes: the bytes taken (PulseAudio takes them all, waiting for room), or -1 after the connection broke (it
 * is tried again later). */
static ssize_t sink_play(struct sink *s, const unsigned char *buf, size_t n)
{
	if (s->listen_fd >= 0)
		return sock_play(s, buf, n);
#ifdef AUDIOD_NO_PULSE
	return s->null ? (ssize_t)n : -1;
#else
	int err = 0;

	if (s->null)
		return (ssize_t)n;
	if (pa_simple_write(s->pa, buf, n, &err) < 0) {
		say("PulseAudio: %s; connecting again", pa_strerror(err));
		pa_simple_free(s->pa);
		s->pa = NULL;
		s->next_try = now_ns() + RETRY_NS;
		return -1;
	}
	return (ssize_t)n;
#endif
}

/* PulseAudio's latency for this stream (its buffer and the sink's), in ms; -1 if not known. */
static long sink_latency_ms(struct sink *s)
{
#ifndef AUDIOD_NO_PULSE
	int err = 0;
	pa_usec_t us;

	if (!s->pa)
		return -1;
	us = pa_simple_get_latency(s->pa, &err);
	return us == (pa_usec_t)-1 ? -1 : (long)(us / 1000);
#else
	(void)s;
	return -1;
#endif
}

static void sink_close(struct sink *s)
{
	if (s->listen_fd >= 0) {
		sock_drop_client(s, "the run ended");
		close(s->listen_fd);
		return;
	}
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
	fprintf(stderr, "usage: beringia-audiod [--instance N] [--device PATH] [--tee FILE] [--null] [--latency-ms MS]\n"
		"                       [--listen-vsock PORT | --listen-unix PATH]\n");
	exit(2);
}

int main(int argc, char **argv)
{
	static unsigned char buf[BUF_BYTES];
	struct sink sink = { .latency_ms = 40, .listen_fd = -1, .client_fd = -1 };
	const char *device = NULL, *tee_path = NULL, *listen_unix = NULL;
	long vsock_port = -1;
	unsigned long long played = 0, dropped = 0, drops = 0;
	long long next_report = 0;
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
		else if (!strcmp(argv[i], "--listen-vsock") && i + 1 < argc)
			vsock_port = atol(argv[++i]);
		else if (!strcmp(argv[i], "--listen-unix") && i + 1 < argc)
			listen_unix = argv[++i];
		else
			usage();
	}
	if (instance < 0 || sink.latency_ms < 10 || sink.latency_ms > 300 || (listen_unix && vsock_port >= 0) ||
	    vsock_port > 0xffffffffL)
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
	if (vsock_port >= 0) {
		struct sockaddr_vm vm = { .svm_family = AF_VSOCK, .svm_cid = VMADDR_CID_ANY, .svm_port = (unsigned int)vsock_port };

		sink.listen_fd = socket(AF_VSOCK, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
		if (sink.listen_fd < 0 || bind(sink.listen_fd, (struct sockaddr *)&vm, sizeof(vm)) ||
		    listen(sink.listen_fd, 2)) {
			say("AF_VSOCK port %ld: %s", vsock_port, strerror(errno));
			return 1;
		}
		say("waiting for the Windows player on AF_VSOCK port %ld", vsock_port);
	} else if (listen_unix) {
		struct sockaddr_un un = { .sun_family = AF_UNIX };

		if (strlen(listen_unix) >= sizeof(un.sun_path))
			usage();
		strcpy(un.sun_path, listen_unix);
		unlink(listen_unix);
		sink.listen_fd = socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
		if (sink.listen_fd < 0 || bind(sink.listen_fd, (struct sockaddr *)&un, sizeof(un)) ||
		    listen(sink.listen_fd, 2)) {
			say("%s: %s", listen_unix, strerror(errno));
			return 1;
		}
		say("waiting for the player on %s", listen_unix);
	}
	say("reading %s", device);

	while (!stop && !eof) {
		struct pollfd p[3] = { { .fd = fd, .events = POLLIN }, { .fd = sink.listen_fd, .events = POLLIN },
			{ .fd = sink.client_fd, .events = (short)(len ? POLLOUT : 0) } };
		ssize_t took;
		int ready;

		if (poll(p, sink.client_fd >= 0 ? 3 : sink.listen_fd >= 0 ? 2 : 1, 1000) < 0 && errno != EINTR) {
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
		if (sink.listen_fd >= 0)
			sink_ready(&sink);        /* a player may connect while macOS is silent */
		if (sink.client_fd >= 0 && (p[2].revents & (POLLHUP | POLLERR)))
			sock_drop_client(&sink, "went away");
		if (!len)
			continue;
		ready = sink_ready(&sink);       /* connected at the first sound, not while macOS is silent */
		if (!ready) {
			dropped += len;                 /* nobody to play it to: what plays later is current */
			len = 0;
			continue;
		}
		took = sink_play(&sink, buf, len);
		if (took < 0) {
			took = (ssize_t)len;
			dropped += len;
		} else {
			played += (size_t)took;
		}
		if (tee >= 0 && took > 0 && write(tee, buf, (size_t)took) != took)
			say("tee: %s", strerror(errno));
		memmove(buf, buf + took, len - (size_t)took);
		len -= (size_t)took;
		/* every 10 s of sound: what reached PulseAudio, what was dropped, and PulseAudio's own latency */
		if (now_ns() >= next_report) {
			say("played %llu ms, dropped %llu ms in %llu drops; PulseAudio latency %ld ms", played / FRAME * 1000 / RATE,
			    dropped / FRAME * 1000 / RATE, drops, sink_latency_ms(&sink));
			next_report = now_ns() + 10000000000LL;
		}
	}
	sink_close(&sink);
	say("%s; played %llu ms, dropped %llu ms", eof ? "end of the run" : "stopped", played / FRAME * 1000 / RATE,
	    dropped / FRAME * 1000 / RATE);
	return 0;
}
