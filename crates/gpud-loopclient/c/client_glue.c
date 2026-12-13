// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * xnulinux's client.c (gpu/xnu-m2v-remote, at the commit gpu/dxg/scripts/xnulinux.sh pins, with patches/xnulinux),
 * compiled in unchanged with its connect, send and recv replaced by the loopback client's Rust (hooks.h, made from
 * src/lib.rs): its calls go through a stage 1 ring when XM2V_RING names one. Nothing else is here.
 */
#include "hooks.h"

#define connect lc_connect
#define send lc_send
#define recv lc_recv
#include "client.c"
#undef recv
#undef send
#undef connect
