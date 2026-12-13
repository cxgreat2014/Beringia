// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * xnulinux's server.c (gpu/xnu-m2v-remote, at the commit gpu/dxg/scripts/xnulinux.sh pins, with patches/xnulinux),
 * compiled in unchanged: the only C of beringia-gpud (the user's choice, docs/adr/0015-rust-first-layout.md). Its socket
 * reads and writes, its threads, its device_open and its display images are beringia-gpud's Rust (hooks.h, made from
 * src/hooks.rs; xm2v_texture_display_register, which server.c's generated ops call, is defined there too), and
 * its main is the TCP mode's entry. What follows server.c are the few things Rust needs of its statics (glue.h).
 */
/* The system headers server.c and client.c use, before the redirections below: with _FORTIFY_SOURCE glibc defines recv
 * (and others) as inline wrappers in these headers, and a #define in force while they are read would rename the
 * wrapper itself into a C function of the hook's name, which server.c's calls would then reach instead of Rust's. */
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "hooks.h"
#include "glue.h"

#define recv gpud_recv
#define send gpud_send
#define pthread_create gpud_spawn
#define xm2v_device_open gpud_device_open
#define main bgr_server_tcp_main
#define XR_DISPLAY_ACQUIRE gpud_display_acquire
#define XR_DISPLAY_RELEASE gpud_display_release
#define XR_DISPLAY_UPLOAD gpud_display_upload
#include "server.c"
#undef XR_DISPLAY_UPLOAD
#undef XR_DISPLAY_RELEASE
#undef XR_DISPLAY_ACQUIRE
#undef main
#undef xm2v_device_open
#undef pthread_create
#undef send
#undef recv

void bgr_server_config(const char *l, const char *i, const char *c, bool st)
{
	loader = l;
	icd = i;
	if (c)
		cache = c;
	stats = st;
}

void bgr_server_serve(int sock)
{
	fd = sock;
	serve();
}

bool bgr_server_is_wait(void *(*f)(void *))
{
	return f == wait_thread;
}

bool bgr_server_wait_done(void *arg)
{
	struct wait_job *j = arg;

	return j->cb && xm2v_command_buffer_status(j->cb) >= 4;	/* completed or failed: the wait does not wait */
}

void *bgr_server_bridge_device_open(const char *l, const char *i, const char *c)
{
	return xm2v_device_open(l, i, c);
}
