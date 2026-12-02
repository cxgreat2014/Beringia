// SPDX-License-Identifier: GPL-2.0-or-later
// beringia-gpud's debugging aids (gputrace.c): the bridge calls of a serving process, noted.
#ifndef BERINGIA_GPUTRACE_H
#define BERINGIA_GPUTRACE_H

// In a serving process, before it serves ring ring_id (-1: a TCP connection): opens its trace where
// BERINGIA_GPUD_TRACE asks for one.
void gputrace_begin(int ring_id);
void gputrace_flush(void);

#endif
