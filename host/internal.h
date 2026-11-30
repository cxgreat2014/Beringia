/* SPDX-License-Identifier: GPL-2.0-only */
/* beringia_host.ko internals shared between its files. */
#ifndef BERINGIA_HOST_INTERNAL_H
#define BERINGIA_HOST_INTERNAL_H

#include <beringia/host.h>

/* mem.c: carve= (memmap= reservations), then ram= (pieces taken from Linux: CMA area, else alloc_contig_pages) */
int bh_mem_init(const char *carve, const char *ram);
void bh_mem_exit(void);

/* cpu.c */
int bh_cpu_init(void);
void bh_cpu_exit(void);


/* input.c: /dev/beringia-input */
int bh_input_init(void);
void bh_input_exit(void);

/* net.c: the beringia0 link */
int bh_net_init(void);
void bh_net_exit(void);

/* selftest.c */
int bh_selftest(unsigned int seconds, unsigned int ncpus, unsigned int spin);

#endif
