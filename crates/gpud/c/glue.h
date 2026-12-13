/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * What server_glue.c gives beringia-gpud's Rust: xnulinux's TCP server; one ring's serving loop with the settings its
 * main would have set; what the wait pool must know of server.c's statics; and the bridge's own device_open (server.c's
 * is redirected to Rust, which hands out a warm process's device first).
 */
#ifndef BERINGIA_GPUD_GLUE_H
#define BERINGIA_GPUD_GLUE_H

#include <stdbool.h>

int bgr_server_tcp_main(int argc, char **argv);
void bgr_server_config(const char *loader, const char *icd, const char *cache, bool stats);
void bgr_server_serve(int fd);
/* fn is server.c's wait_thread: a wait (a command buffer's, a shared event's) */
bool bgr_server_is_wait(void *(*fn)(void *));
/* the wait arg stands for is over already: its command buffer completed or failed */
bool bgr_server_wait_done(void *arg);
void *bgr_server_bridge_device_open(const char *loader, const char *icd, const char *cache);

#endif /* BERINGIA_GPUD_GLUE_H */
