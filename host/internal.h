/* SPDX-License-Identifier: GPL-2.0-only */
/* beringia_host.ko internals shared between its files. */
#ifndef BERINGIA_HOST_INTERNAL_H
#define BERINGIA_HOST_INTERNAL_H

#include <beringia/host.h>

/*
 * The names this instance gives what it creates (docs/adr/0009-two-instances.md): "beringia" and devices without a
 * suffix for instance 0, as before; "beringia1", "beringia-fb1", ... for instance 1. BH_NAME is also the kernel log's
 * prefix, the CPU threads' and the NMI handler's name.
 */
#define BH__STR(x)      #x
#define BH_STR(x)       BH__STR(x)
#if BERINGIA_INSTANCE
#define BH_SUFFIX       BH_STR(BERINGIA_INSTANCE)
#else
#define BH_SUFFIX       ""
#endif
#define BH_NAME         "beringia" BH_SUFFIX
#define BH_DEV_NAME(base) base BH_SUFFIX

/* mem.c: carve= (memmap= reservations), then ram= (pieces taken from Linux: CMA area, else alloc_contig_pages) */
int bh_mem_init(const char *carve, const char *ram);
void bh_mem_exit(void);

/* cpu.c */
int bh_cpu_init(void);
struct cpumask;
void bh_cpu_hosted(struct cpumask *mask);	/* the Linux CPUs hosted CPUs run on now */
void bh_cpu_exit(void);
/* the run-time watch (wedge_secs): how many CPUs it has reported wedged in the foreign world since the module loaded */
unsigned int bh_watch_reports(void);
/* and how often it held back a diagnostic NMI because the CPU was still on the host's boot IDT (once per stretch) */
unsigned int bh_watch_boot_idt_skips(void);
/* wedge_nmis: the diagnostic NMIs the watch sends a CPU it reports */
unsigned int bh_watch_nmis(void);
/* how many "an NMI found Linux CPU ..." lines (bh_cpu_report_nmi) the watch and the stop have printed */
unsigned int bh_cpu_nmi_reports(void);


/* input.c: /dev/beringia-input */
int bh_input_init(void);
void bh_input_exit(void);

/* net.c: the beringia0 link */
int bh_net_init(void);
void bh_net_exit(void);

/* chan.c: /dev/beringia-chan, the console channel */
int bh_chan_init(void);
void bh_chan_exit(void);

/* audio.c: /dev/beringia-audio, the sound the foreign kernel plays */
int bh_audio_init(void);
void bh_audio_exit(void);

/* gpu.c: /dev/beringia-gpu */
int bh_gpu_init(void);
void bh_gpu_exit(void);

/* event.c: the device events raised, and those dropped before the loader attached them (gpu.c's stats) */
void bh_device_event_counts(unsigned long *raised, unsigned long *dropped);

/* fs.c: /dev/beringia-fs, BeringiaFS's server end */
int bh_fs_init(void);
void bh_fs_exit(void);

/* selftest.c */
int bh_selftest(unsigned int seconds, unsigned int ncpus, unsigned int spin);

#endif
