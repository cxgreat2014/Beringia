/* SPDX-License-Identifier: GPL-2.0-only */
/* native/linux/host/chan.c's functions, for the test module (in a run, host.h and internal.h declare them). */
#ifndef BERINGIA_CHANTEST_PROTOS_H
#define BERINGIA_CHANTEST_PROTOS_H

long bh_chan_write(const void *buf, unsigned long len);
long bh_chan_read(void *buf, unsigned long size);
void bh_chan_hangup(void);
int bh_chan_init(void);
void bh_chan_exit(void);

#endif
