/* SPDX-License-Identifier: MIT */
/*
 * beringia_host.ko: the interface a foreign-kernel module (beringia_xnu.ko) uses.
 *
 * Plain integer types and opaque handles only; nothing of Linux's crosses it. Exported with EXPORT_SYMBOL (not _GPL)
 * so that a module under another license can link to it, as with any stable driver interface.
 *
 * Model (docs/architecture.md, docs/adr/0019-dynamic-multi-instance.md):
 * One resident beringia_host.ko manages up to BERINGIA_MAX_INSTANCES (64) dynamic instances via /dev/beringia-ctl.
 * Each instance has an opaque handle (struct bh_instance *), its own RAM ranges carved from the host pool, its own
 * exclusive Linux CPUs, and its own device directory /dev/beringia/<id>/{fb,input,chan,gpu,fs,audio} + netdev beringia<id>.
 * A foreign-kernel loader module (beringia_xnu.ko) registers callbacks via bh_loader_register() and stores per-instance
 * state with bh_inst_set_priv().
 */
#ifndef BERINGIA_HOST_H
#define BERINGIA_HOST_H

#define BH_VERSION      2
#define BH_MAX_CPUS     64

#ifdef __KERNEL__
#include <linux/types.h>
typedef u64 bh_u64;
#else
typedef unsigned long long bh_u64;
#endif

#include <beringia/ctl.h>

/* Opaque handle for one dynamically created hosted instance. */
struct bh_instance;

/* Handler return value that ends the run on this CPU (the thread leaves the foreign world for good). */
#define BH_ABORT        (-4096L)
/*
 * Debug only, to test bh_cpu_stop_all: return to the foreign world but, instead of returning to the caller there, spin
 * with interrupts off (BH_DEBUG_SPIN), or on (BH_DEBUG_SPIN_IRQ), or keep making host calls with interrupts off
 * (BH_DEBUG_SPIN_CALLS: host call BH_DEBUG_SPIN_CALL_NR, a1 = a2 = 0, in a loop).
 */
#define BH_DEBUG_SPIN         (-4097L)
#define BH_DEBUG_SPIN_IRQ     (-4098L)
#define BH_DEBUG_SPIN_CALLS   (-4099L)
#define BH_DEBUG_SPIN_CALL_NR 0xfff1

/* ---- instance lifecycle & loader registration (ADR 0019) ---- */

struct bh_loader_ops {
	/*
	 * Create and boot a foreign kernel inside inst.
	 * On entry, inst already has its id, RAM ranges, device nodes, netdev, trace log, and claimed CPUs;
	 * req->id and req->first_linux_cpu are resolved. Returning <0 causes the host to tear down inst.
	 */
	int (*start)(struct bh_instance *inst, const struct beringia_ctl_create *req);
	/*
	 * Stop all foreign CPUs, unpublish fb, reset gpu, hangup chan/audio/fs, close files/disks,
	 * free private state, and call bh_inst_set_priv(inst, NULL).
	 */
	void (*stop)(struct bh_instance *inst);
	/* Orderly shutdown (flags = 0) or kernel estop (flags = BERINGIA_SHUTDOWN_F_ESCALATE). */
	int (*shutdown)(struct bh_instance *inst, unsigned int flags);
	/* Diagnostic state dump to the instance log (filter may be "" or NULL). */
	int (*dump)(struct bh_instance *inst, const char *filter);
	/* Query current state (BERINGIA_STATE_*), halt_reason, and framebuffer geometry (0 if unpublished). */
	void (*status)(struct bh_instance *inst, unsigned int *state, unsigned int *halt_reason,
		       unsigned int *fb_w, unsigned int *fb_h);
};

/*
 * Register / unregister the foreign-kernel loader. owner is THIS_MODULE (passed as void * to keep Linux types out of
 * this header); while any instance is alive, the host holds a module reference on owner so rmmod returns -EBUSY.
 */
int bh_loader_register(const struct bh_loader_ops *ops, void *owner);
void bh_loader_unregister(const struct bh_loader_ops *ops);

/* Instance identity and loader private pointer. */
unsigned int bh_inst_id(const struct bh_instance *inst);
void bh_inst_set_priv(struct bh_instance *inst, void *priv);
void *bh_inst_priv(const struct bh_instance *inst);
/* The Linux CPU claimed for guest CPU `cpu` of inst, or -1 if out of range. */
int bh_inst_linux_cpu(const struct bh_instance *inst, int cpu);

/* ---- memory ---- */

struct bh_mem_range {
	bh_u64 pa;
	bh_u64 size;
};

/*
 * The foreign kernel's RAM assigned to inst: the low (<4 GiB) kernel range first, followed by additional ranges
 * allocated from the host pool. Returns how many; fills at most max.
 */
int bh_mem_ranges(struct bh_instance *inst, struct bh_mem_range *r, int max);
/* The host's address of [pa, pa + len) when it lies within one of inst's ranges, else NULL. */
void *bh_phys(struct bh_instance *inst, bh_u64 pa, bh_u64 len);

/* ---- the foreign world ---- */

/* Initial state of a foreign CPU. Interrupts are off; the host provides a temporary GDT (0x08 64-bit code, 0x10 data,
 * 0x40 TSS: the XNU layout) and an IDT that ends the run on any exception, until the foreign kernel loads its own. */
struct bh_world_start {
	bh_u64 cr3;             /* must map the module area (Linux PML4[511] PDPT entries 510/511) */
	bh_u64 rip;
	bh_u64 rsp;
	bh_u64 rdi;
	bh_u64 rsi;
};

/* A host call: nr and two arguments as the foreign kernel passed them; the result goes back in rax. Runs in the Linux
 * world on the CPU thread, interrupts off; it may enable them, sleep, and use any kernel service. */
typedef long (*bh_hostcall_fn)(struct bh_instance *inst, int cpu, unsigned long nr, unsigned long a1, unsigned long a2);

/* The address foreign code calls for host calls (SysV: rdi = nr, rsi = a1, rdx = a2). Mapped wherever the module is. */
unsigned long bh_hostcall_entry(void);

/*
 * Start foreign CPU `cpu` (0..ncpus-1) of inst. If linux_cpu < 0, uses the Linux CPU already claimed for guest `cpu`
 * (bh_inst_linux_cpu); otherwise linux_cpu must match the Linux CPU claimed for that guest CPU.
 */
int bh_cpu_start(struct bh_instance *inst, int cpu, int linux_cpu, const struct bh_world_start *st, bh_hostcall_fn fn);
/*
 * Ask every running foreign CPU of inst to stop and wait for its threads to exit (without disturbing other instances).
 * A CPU wedged in the foreign world with interrupts off is recalled with NMIs after recall_secs.
 */
void bh_cpu_stop_all(struct bh_instance *inst);
/* Nonzero once a stop was requested for this CPU of inst: the handler should return BH_ABORT. */
int bh_stop_requested(struct bh_instance *inst, int cpu);
/* Nonzero, and taken, if bh_cpu_stop_all sent this CPU a recall NMI that nobody has claimed yet. */
int bh_cpu_claim_recall_nmi(struct bh_instance *inst, int cpu);
/* Nonzero, and taken, if the run-time watch sent this CPU a diagnostic NMI that nobody has claimed yet. */
int bh_cpu_claim_diag_nmi(struct bh_instance *inst, int cpu);

/* Re-deliver a hardware interrupt vector to Linux (runs Linux's handler, which sends the EOI). */
void bh_reinject_irq(unsigned int vector);
/* From a handler: let Linux schedule other work on this CPU if it wants to (RCU, fairness). */
void bh_yield(void);
/* From a handler: wait until the TSC passes deadline (0: no deadline), *wake becomes nonzero, or a kick. */
void bh_idle(struct bh_instance *inst, int cpu, bh_u64 tsc_deadline, const volatile unsigned int *wake);
/* Publish the guest-visible polling bitmask (ABI 6; NULL to detach): bit i is set while CPU i is in bh_idle_poll. */
void bh_set_polling_mask(struct bh_instance *inst, volatile bh_u64 *mask);
/* Make a CPU of inst look at its pending work (from any context): wake it from bh_idle, or interrupt it if it runs. */
void bh_kick(struct bh_instance *inst, int cpu);
/* Arm (or with 0 cancel) this CPU's one-shot timer; fire(inst, cpu) runs in hard-interrupt context when it expires. */
void bh_timer_set(struct bh_instance *inst, int cpu, bh_u64 tsc_deadline, void (*fire)(struct bh_instance *inst, int cpu));

/* ---- facts about the host ---- */

bh_u64 bh_tsc_hz(void);
/* Linux's PML4[511] PDPT (all 512 entries: its kernel image, modules and fixmap are at 510/511). */
void bh_linux_pdpt(bh_u64 out[512]);
/* used[i] = 1 for each PML4 slot (256..511) Linux has a mapping in. */
void bh_pml4_used(unsigned char used[512]);
/* Bring-up log: one line to the kernel log and to inst's trace file (if inst is NULL, global prefix/trace). */
void bh_log(struct bh_instance *inst, const char *s);
void bh_logf(struct bh_instance *inst, const char *fmt, ...) __attribute__((format(printf, 2, 3)));
/* Console output from a host call: to dmesg and queued to inst's trace file. */
void bh_console(struct bh_instance *inst, const char *s);

/* Host file I/O (through Linux's page cache). */
void *bh_file_open(const char *path, int writable, bh_u64 *size);
long bh_file_rw(void *f, int write, void *buf, unsigned long len, bh_u64 off);
long bh_file_sync(void *f);
void bh_file_close(void *f);

/* Guest disk I/O (O_DIRECT where supported). */
struct bh_disk_seg {
	void *buf;
	bh_u64 len;
};
void *bh_disk_open(const char *path, int writable, bh_u64 *size, int *direct);
long long bh_disk_rw(void *disk, int write, const struct bh_disk_seg *seg, unsigned int nseg, bh_u64 off);
long bh_disk_sync(void *disk);
long bh_disk_discard(void *disk, bh_u64 off, bh_u64 len);
void bh_disk_close(void *disk);

/* Random bytes from the host's CSPRNG; wall clock (UTC). */
void bh_random(void *buf, unsigned long len);
void bh_wallclock(bh_u64 *sec, bh_u64 *nsec);

/* ---- framebuffer: /dev/beringia/<id>/fb ---- */

int bh_fb_publish(struct bh_instance *inst, bh_u64 pa, bh_u64 size, unsigned int width, unsigned int height,
		  unsigned int stride);
void bh_fb_unpublish(struct bh_instance *inst);

/* ---- input: /dev/beringia/<id>/input ---- */

struct bh_input_event {
	unsigned int type;
	unsigned int code;
	int x;
	int y;
	unsigned int buttons;
	unsigned int down;
	bh_u64 timestamp;
};

unsigned int bh_input_read(struct bh_instance *inst, struct bh_input_event *out, unsigned int max, unsigned int *dropped);

/* ---- Ethernet link: beringia<id> ---- */

long bh_net_send(struct bh_instance *inst, const void *frame, unsigned long len);
long bh_net_recv(struct bh_instance *inst, void *buf, unsigned long size);

/* ---- console channel: /dev/beringia/<id>/chan ---- */

long bh_chan_write(struct bh_instance *inst, const void *buf, unsigned long len);
long bh_chan_read(struct bh_instance *inst, void *buf, unsigned long size);
void bh_chan_hangup(struct bh_instance *inst);

/* ---- sound: /dev/beringia/<id>/audio ---- */

long bh_audio_write(struct bh_instance *inst, const void *buf, unsigned long len);
long bh_audio_read(struct bh_instance *inst, void *buf, unsigned long len);
void bh_audio_hangup(struct bh_instance *inst);

/* ---- remote Metal devices: /dev/beringia/<id>/gpu ---- */

long bh_gpu_open(struct bh_instance *inst, bh_u64 ring_pa, unsigned int ring_size, unsigned int flags, bh_u64 state_pa,
		 unsigned int *id);
long bh_gpu_kick(struct bh_instance *inst, unsigned int id);
long bh_gpu_close(struct bh_instance *inst, unsigned int id);
void bh_gpu_reset(struct bh_instance *inst);

/* ---- device events (ABI 5) ---- */

void bh_device_events_attach(struct bh_instance *inst, volatile bh_u64 *events, volatile unsigned int *pending,
			     unsigned int pending_bit, int cpu);
void bh_device_events_detach(struct bh_instance *inst);
void bh_device_event(struct bh_instance *inst, unsigned int bit);

/* ---- BeringiaFS: /dev/beringia/<id>/fs ---- */

struct bh_ring_hdr {
	unsigned int magic;
	unsigned int version;
	unsigned int data_size;
	volatile unsigned int state;
	volatile bh_u64 tx_head __attribute__((aligned(64)));      /* guest: bytes produced */
	volatile bh_u64 tx_tail __attribute__((aligned(64)));      /* host: bytes consumed */
	volatile bh_u64 rx_head __attribute__((aligned(64)));      /* host: bytes produced */
	volatile bh_u64 rx_tail __attribute__((aligned(64)));      /* guest: bytes consumed */
	volatile unsigned int guest_sleeping __attribute__((aligned(64)));
	volatile unsigned int host_sleeping __attribute__((aligned(64)));
};

long bh_fs_open(struct bh_instance *inst, void *ring, unsigned long size, unsigned int *id);
long bh_fs_kick(struct bh_instance *inst, unsigned int id);
long bh_fs_close(struct bh_instance *inst, unsigned int id);
void bh_fs_hangup(struct bh_instance *inst);

#endif /* BERINGIA_HOST_H */
