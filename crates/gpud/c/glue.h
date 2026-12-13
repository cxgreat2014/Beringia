/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * What server_glue.c gives beringia-gpud's Rust (src/main.rs and the serving process): xnulinux's TCP server, and one
 * ring's serving loop with the settings its main would have set.
 */
#ifndef BERINGIA_GPUD_GLUE_H
#define BERINGIA_GPUD_GLUE_H

#include <stdbool.h>

int bgr_server_tcp_main(int argc, char **argv);
void bgr_server_config(const char *loader, const char *icd, const char *cache, bool stats);
void bgr_server_serve(int fd);

#endif /* BERINGIA_GPUD_GLUE_H */
