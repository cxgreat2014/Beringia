// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * xnulinux's client.c (gpu/xnu-m2v-remote, at the commit gpu/dxg/scripts/xnulinux.sh pins, with patches/xnulinux),
 * compiled in unchanged with its connect, send and recv replaced by the loopback client's Rust (hooks.h, made from
 * src/lib.rs): its calls go through a stage 1 ring when XM2V_RING names one. Nothing else is here.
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

#define connect lc_connect
#define send lc_send
#define recv lc_recv
#include "client.c"
#undef recv
#undef send
#undef connect
