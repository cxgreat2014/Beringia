// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * xnulinux's server.c (gpu/xnu-m2v-remote, at the commit gpu/dxg/scripts/xnulinux.sh pins, with patches/xnulinux),
 * compiled in unchanged: the only C of beringia-gpud (the user's choice, docs/adr/0015-rust-first-layout.md). Its socket
 * reads and writes and its threads are beringia-gpud's Rust (hooks.h, made from src/hooks.rs), and its main is the TCP
 * mode's entry. Nothing else is here.
 */
#include "hooks.h"
#include "glue.h"

#define recv gpud_recv
#define send gpud_send
#define pthread_create gpud_spawn
#define main bgr_server_tcp_main
#include "server.c"
#undef main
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
