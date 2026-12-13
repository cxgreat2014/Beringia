/* SPDX-License-Identifier: MIT */
/*
 * beringia_host.ko: the interface a foreign-kernel module (beringia_xnu.ko) uses.
 *
 * Plain integer types and opaque handles only; nothing of Linux's crosses it. Exported with EXPORT_SYMBOL (not _GPL)
 * so that a module under another license can link to it, as with any stable driver interface.
 *
 * Model (docs/architecture.md): a foreign CPU is a Linux kernel thread bound to one Linux CPU. It enters the foreign
 * world (bh_cpu_start) and stays there; it comes back to the Linux world only for host calls, which the foreign kernel
 * makes by calling bh_hostcall_entry(), and in which the module's handler runs as ordinary kernel-thread code.
 */
#ifndef BERINGIA_HOST_H
#define BERINGIA_HOST_H

#define BH_VERSION      1
#define BH_MAX_CPUS     64

/*
 * Instances (docs/adr/0009-two-instances.md). The host and the loader are built once per instance, with
 * BERINGIA_INSTANCE=N (Kbuild). Instance N >= 1 exports every function below as bhN_... instead of bh_..., so that the
 * modules of two instances load side by side, and a loader links only against its own instance's host. Every new
 * export needs a line here: native/linux/host/Makefile fails instance 1's build when an export is left out.
 */
#ifndef BERINGIA_INSTANCE
#define BERINGIA_INSTANCE 0
#endif
#if BERINGIA_INSTANCE
#define BH__NAME2(i, n)         bh##i##n
#define BH__NAME(i, n)          BH__NAME2(i, n)
#define BH_RENAME(n)            BH__NAME(BERINGIA_INSTANCE, n)
#define bh_mem_ranges           BH_RENAME(_mem_ranges)
#define bh_phys                 BH_RENAME(_phys)
#define bh_hostcall_entry       BH_RENAME(_hostcall_entry)
#define bh_cpu_start            BH_RENAME(_cpu_start)
#define bh_cpu_stop_all         BH_RENAME(_cpu_stop_all)
#define bh_stop_requested       BH_RENAME(_stop_requested)
#define bh_cpu_claim_recall_nmi BH_RENAME(_cpu_claim_recall_nmi)
#define bh_cpu_claim_diag_nmi   BH_RENAME(_cpu_claim_diag_nmi)
#define bh_reinject_irq         BH_RENAME(_reinject_irq)
#define bh_yield                BH_RENAME(_yield)
#define bh_idle                 BH_RENAME(_idle)
#define bh_kick                 BH_RENAME(_kick)
#define bh_timer_set            BH_RENAME(_timer_set)
#define bh_tsc_hz               BH_RENAME(_tsc_hz)
#define bh_linux_pdpt           BH_RENAME(_linux_pdpt)
#define bh_pml4_used            BH_RENAME(_pml4_used)
#define bh_log                  BH_RENAME(_log)
#define bh_logf                 BH_RENAME(_logf)
#define bh_console              BH_RENAME(_console)
#define bh_file_open            BH_RENAME(_file_open)
#define bh_file_rw              BH_RENAME(_file_rw)
#define bh_file_sync            BH_RENAME(_file_sync)
#define bh_file_close           BH_RENAME(_file_close)
#define bh_disk_open            BH_RENAME(_disk_open)
#define bh_disk_rw              BH_RENAME(_disk_rw)
#define bh_disk_sync            BH_RENAME(_disk_sync)
#define bh_disk_discard         BH_RENAME(_disk_discard)
#define bh_disk_close           BH_RENAME(_disk_close)
#define bh_random               BH_RENAME(_random)
#define bh_wallclock            BH_RENAME(_wallclock)
#define bh_fb_publish           BH_RENAME(_fb_publish)
#define bh_fb_unpublish         BH_RENAME(_fb_unpublish)
#define bh_input_read           BH_RENAME(_input_read)
#define bh_net_send             BH_RENAME(_net_send)
#define bh_net_recv             BH_RENAME(_net_recv)
#define bh_chan_write           BH_RENAME(_chan_write)
#define bh_chan_read            BH_RENAME(_chan_read)
#define bh_chan_hangup          BH_RENAME(_chan_hangup)
#define bh_audio_write          BH_RENAME(_audio_write)
#define bh_audio_hangup         BH_RENAME(_audio_hangup)
#define bh_gpu_open             BH_RENAME(_gpu_open)
#define bh_gpu_kick             BH_RENAME(_gpu_kick)
#define bh_gpu_close            BH_RENAME(_gpu_close)
#define bh_gpu_reset            BH_RENAME(_gpu_reset)
#define bh_device_events_attach BH_RENAME(_device_events_attach)
#define bh_device_events_detach BH_RENAME(_device_events_detach)
#define bh_device_event         BH_RENAME(_device_event)
#define bh_fs_open              BH_RENAME(_fs_open)
#define bh_fs_kick              BH_RENAME(_fs_kick)
#define bh_fs_close             BH_RENAME(_fs_close)
#define bh_fs_hangup            BH_RENAME(_fs_hangup)
#endif

#ifdef __KERNEL__
#include <linux/types.h>
typedef u64 bh_u64;
#else
typedef unsigned long long bh_u64;
#endif

/* Handler return value that ends the run on this CPU (the thread leaves the foreign world for good). */
#define BH_ABORT        (-4096L)
/*
 * Debug only, to test bh_cpu_stop_all: return to the foreign world but, instead of returning to the caller there, spin
 * with interrupts off (BH_DEBUG_SPIN: a CPU wedged in the foreign kernel, which only an NMI reaches), or on
 * (BH_DEBUG_SPIN_IRQ: the next interrupt enters the foreign kernel's handler, which forwards it), or keep making host
 * calls with interrupts off (BH_DEBUG_SPIN_CALLS: host call BH_DEBUG_SPIN_CALL_NR, a1 = a2 = 0, in a loop; the handler
 * returns 0 to go on, BH_ABORT to end).
 */
#define BH_DEBUG_SPIN       (-4097L)
#define BH_DEBUG_SPIN_IRQ   (-4098L)
#define BH_DEBUG_SPIN_CALLS (-4099L)
#define BH_DEBUG_SPIN_CALL_NR 0xfff1

/* ---- memory ---- */

struct bh_mem_range {
	bh_u64 pa;
	bh_u64 size;
};

/*
 * The foreign kernel's RAM, claimed or taken at load: the carve-outs (RAM Linux does not manage) first, in the order
 * given, then the pieces taken from Linux (above 4 GiB, in no particular order). Returns how many; fills at most max.
 */
int bh_mem_ranges(struct bh_mem_range *r, int max);
/* The host's address of [pa, pa + len) when it lies within one of those ranges, else NULL. */
void *bh_phys(bh_u64 pa, bh_u64 len);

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
typedef long (*bh_hostcall_fn)(int cpu, unsigned long nr, unsigned long a1, unsigned long a2);

/* The address foreign code calls for host calls (SysV: rdi = nr, rsi = a1, rdx = a2). Mapped wherever the module is. */
unsigned long bh_hostcall_entry(void);

/* Start foreign CPU `cpu` (0..BH_MAX_CPUS-1) in a thread bound to Linux CPU `linux_cpu`. */
int bh_cpu_start(int cpu, int linux_cpu, const struct bh_world_start *st, bh_hostcall_fn fn);
/*
 * Ask every running foreign CPU to stop and wait for the threads to exit; a CPU started meanwhile is asked too. A
 * handler should end the run (BH_ABORT) at the next host call once bh_stop_requested() says so. A CPU that is in the
 * foreign world and has made no host call for beringia_host.ko recall_secs is sent NMIs: the NMI enters the foreign
 * kernel's NMI handler, which forwards it as a host call, and the handler sees bh_cpu_claim_recall_nmi() and returns
 * BH_ABORT. If that fails too, it waits for the thread as long as it takes.
 */
void bh_cpu_stop_all(void);
/* Nonzero once a stop was requested for this CPU: the handler should return BH_ABORT. */
int bh_stop_requested(int cpu);
/* Nonzero, and taken, if bh_cpu_stop_all sent this CPU a recall NMI that nobody has claimed yet: a forwarded NMI is
 * then the host's, not Linux's. */
int bh_cpu_claim_recall_nmi(int cpu);
/* Nonzero, and taken, if beringia_host.ko's run-time watch sent this CPU a diagnostic NMI (wedge_nmis: it found the CPU
 * in the foreign world, making no host call, for wedge_secs) that nobody has claimed yet. The handler should note
 * where the NMI found the foreign kernel and go on (0), not end the run: a forwarded NMI is then the host's, not
 * Linux's. One that is not claimed within a second is given up (the watch logs it) and an NMI after that is Linux's.
 * A handler that forwards NMIs must try bh_cpu_claim_recall_nmi first, then this: during a stop the watch is stopped
 * and cannot give up its last one, and a recall NMI taken for it would not end the run. */
int bh_cpu_claim_diag_nmi(int cpu);
/* (It also takes the software NMIs that beringia_host.ko's debug knob debug_hc_nmi injects into host calls.) */

/*
 * From a handler: re-deliver a hardware interrupt vector to Linux (runs Linux's handler, which sends the EOI). A vector
 * the foreign kernel took stays in service in the local APIC until then, so a handler must forward it even when it
 * ends the run (the host re-delivers any vector still in service when a CPU leaves the foreign world, and logs it).
 */
void bh_reinject_irq(unsigned int vector);
/* From a handler: let Linux schedule other work on this CPU if it wants to (RCU, fairness). */
void bh_yield(void);
/* From a handler: wait until the TSC passes deadline (0: no deadline), *wake becomes nonzero, or a kick. */
void bh_idle(int cpu, bh_u64 tsc_deadline, const volatile unsigned int *wake);
/* Make a CPU look at its pending work (from any context): wake it from bh_idle, or interrupt it if it runs. */
void bh_kick(int cpu);
/* Arm (or with 0 cancel) this CPU's one-shot timer; fire(cpu) runs in hard-interrupt context when it expires. */
void bh_timer_set(int cpu, bh_u64 tsc_deadline, void (*fire)(int cpu));

/* ---- facts about the host ---- */

bh_u64 bh_tsc_hz(void);
/* Linux's PML4[511] PDPT (all 512 entries: its kernel image, modules and fixmap are at 510/511), for the foreign
 * kernel's own tables and to keep the foreign kernel's virtual space below Linux's part of that slot. */
void bh_linux_pdpt(bh_u64 out[512]);
/* used[i] = 1 for each PML4 slot (256..511) Linux has a mapping in. */
void bh_pml4_used(unsigned char used[512]);
/* Bring-up log: one line to the kernel log and to the trace file (beringia_host.ko trace=PATH). */
void bh_log(const char *s);
void bh_logf(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
/* Console output from a host call: to dmesg and, synchronously, to the trace file (survives a VM crash). */
void bh_console(const char *s);
/* A host file the foreign kernel is loaded from (its image, a ramdisk, a key): open, size, positional read/write,
 * through Linux's page cache. */
void *bh_file_open(const char *path, int writable, bh_u64 *size);
long bh_file_rw(void *f, int write, void *buf, unsigned long len, bh_u64 off);
/* Everything written so far on stable storage (fsync); 0 or a negative errno. May sleep. */
long bh_file_sync(void *f);
void bh_file_close(void *f);
/*
 * The foreign kernel's disk: a disk image, or a block device (a snapshot of one, scripts/run/disk-copy.sh; the size
 * is then the device's). Read and written past Linux's page cache where the file allows it (*direct says whether):
 * the guest caches what it reads itself. A transfer is a list of pieces of the guest's memory, in the disk's order
 * from byte off; with direct I/O off and the total length must be multiples of the disk's block size, the pieces
 * need not be. bh_disk_rw returns the bytes moved or a negative errno, bh_disk_sync 0 or a negative errno once
 * everything written is on stable storage. Both may sleep.
 */
struct bh_disk_seg {
	void *buf;
	bh_u64 len;
};
void *bh_disk_open(const char *path, int writable, bh_u64 *size, int *direct);
long long bh_disk_rw(void *disk, int write, const struct bh_disk_seg *seg, unsigned int nseg, bh_u64 off);
long bh_disk_sync(void *disk);
/* Give bytes [off, off + len) back to what is below the disk: a discard on a block device that takes them, a hole in a
 * file; 0 also where neither is possible (the data stays), else a negative errno. May sleep. */
long bh_disk_discard(void *disk, bh_u64 off, bh_u64 len);
void bh_disk_close(void *disk);
/* Random bytes from the host's CSPRNG; wall clock (UTC). */
void bh_random(void *buf, unsigned long len);
void bh_wallclock(bh_u64 *sec, bh_u64 *nsec);

/* ---- a framebuffer for Linux user space ---- */

/* Publish [pa, pa + size) of a carve-out, which the foreign kernel uses as its framebuffer (XRGB8888, width x height,
 * stride bytes per row), as /dev/beringia-fb (instance N >= 1: /dev/beringia-fbN; the same suffix for the input and
 * network devices below): pread(2) or mmap(2) (read-only, shared) the pixels; the geometry is in
 * the device's sysfs attribute "geometry". One at a time. Unpublish (which also takes the mappings back) before the
 * foreign kernel stops using the memory for it. May sleep. */
int bh_fb_publish(bh_u64 pa, bh_u64 size, unsigned int width, unsigned int height, unsigned int stride);
void bh_fb_unpublish(void);

/* ---- input for the foreign kernel ---- */

/* One keyboard or pointer record as Linux user space writes it to /dev/beringia-input (32 bytes; the loader checks at
 * build time that the hosted ABI's struct beringia_input_event has the same layout). type 1: key, code = HID usage
 * (page 0x07: 0x00..0x65 or the modifiers 0xe0..0xe7, what the keyboard's report descriptor covers), down = 1/0. type 2: pointer, x/y absolute 0..32767 or < 0 to keep, buttons = mask or 0xffffffff to
 * keep. type 3: scroll, x/y = horizontal/vertical wheel deltas, 120 per notch, y > 0 away from the user (up), x > 0
 * right (Linux's REL_WHEEL/REL_HWHEEL signs); code, buttons and down are 0. */
struct bh_input_event {
	unsigned int type;
	unsigned int code;
	int x;
	int y;
	unsigned int buttons;
	unsigned int down;
	bh_u64 timestamp;
};

/* Take up to max queued records, oldest first, into out; returns how many. *dropped is the cumulative number of
 * records lost to a full ring. Any context (a spinlock, never sleeps). The device exists while the module is loaded. */
unsigned int bh_input_read(struct bh_input_event *out, unsigned int max, unsigned int *dropped);

/* ---- an Ethernet link to the foreign kernel ---- */

/* The Linux network device beringia0 (instance N: beringiaN; exists while the module is loaded). bh_net_send: the
 * foreign kernel sent one frame (header included, no FCS): it arrives on beringia0. bh_net_recv: the next frame Linux sent on beringia0, copied into
 * buf; returns its length, 0 when none waits, -EMSGSIZE (frame dropped) if it does not fit. Any context, never sleep. */
long bh_net_send(const void *frame, unsigned long len);
long bh_net_recv(void *buf, unsigned long size);

/* ---- the console channel ---- */

/* /dev/beringia-chan (instance N: /dev/beringia-chanN; exists while the module is loaded): one byte stream between a
 * Linux process and the foreign kernel (native/linux/host/chan.c, ADR 0008). bh_chan_write: the foreign kernel's bytes for Linux,
 * at most 4096; returns how many were taken, -EAGAIN when Linux's buffer is full, -ECONNRESET once after Linux's end
 * restarted; buf NULL and len 0: the foreign kernel's end restarted. bh_chan_read: Linux's bytes, at most size (4096);
 * returns how many (0: none), -ECONNRESET once after Linux's end restarted. Any context, never sleep. bh_chan_hangup:
 * the run ended; Linux's reads see end of file, so the process holding the device lets it and the module go. */
long bh_chan_write(const void *buf, unsigned long len);
long bh_chan_read(void *buf, unsigned long size);
void bh_chan_hangup(void);

/* ---- sound ---- */

/* /dev/beringia-audio (instance N: /dev/beringia-audioN): the sound the foreign kernel plays, for a Linux process to
 * play on (native/linux/host/audio.c; the format is abi.h's). bh_audio_write: whole frames, at most 4096 bytes; returns how many
 * were taken, all of them or 0 (Linux's reader is behind: they are dropped and counted; with no reader they are
 * taken and dropped); buf NULL and len 0: the stream stopped or starts again, what is queued is not played. Any
 * context, never sleeps. bh_audio_hangup: the run ended; Linux's reads see end of file. */
long bh_audio_write(const void *buf, unsigned long len);
void bh_audio_hangup(void);

/* ---- remote Metal devices (docs/adr/0008-remote-metal-device.md, stage 1; native/linux/host/gpu.c) ---- */

/*
 * The foreign kernel's calls BERINGIA_CALL_GPU_OPEN, _KICK and _CLOSE, from the loader's host-call handler (interrupts
 * off; none of them sleeps or waits for Linux user space). bh_gpu_open registers the ring at [ring_pa, ring_pa +
 * ring_size), which must be page aligned, inside one range of the foreign kernel's RAM, of a size T1 allows, with a
 * version 1 header in the OPEN state; it fails with -ENODEV while no daemon has /dev/beringia-gpu open. state_pa (or
 * 0) is the guest's kernel-only word (8-byte aligned, inside its RAM, outside the ring) where the host stores
 * BERINGIA_GPU_CLOSED once it is done with the ring's pages for good. 0 or -errno; *id is the ring's id. bh_gpu_kick
 * rings the daemon (-ENODEV: the ring is dead or closing). bh_gpu_close sets the ring CLOSING and tells the daemon; the
 * state word says CLOSED once the daemon's mapping is revoked (within about 1 s).
 */
long bh_gpu_open(bh_u64 ring_pa, unsigned int ring_size, unsigned int flags, bh_u64 state_pa, unsigned int *id);
long bh_gpu_kick(unsigned int id);
long bh_gpu_close(unsigned int id);
/* The run ended: every ring is revoked and closed at once, the daemon gets a CLOSE for each, and the device events are
 * detached. Process context (it sleeps); after the foreign CPUs stopped. */
void bh_gpu_reset(void);

/* ---- device events (ABI 5, native/linux/host/event.c) ---- */

/*
 * The loader attaches the foreign kernel's beringia_shared.device_events, the pending word of the CPU that takes the
 * events and the pending bit (BERINGIA_PENDING_DEVICE) once the kernel says it has them (kernel_abi >= 5), and detaches
 * them before the run ends. bh_device_event(bit), from any context: OR the bit in, set the pending bit, kick the CPU.
 * Without an attachment it only counts: the guest's kexts poll.
 */
void bh_device_events_attach(volatile bh_u64 *events, volatile unsigned int *pending, unsigned int pending_bit, int cpu);
void bh_device_events_detach(void);
void bh_device_event(unsigned int bit);

/* ---- BeringiaFS's ring ---- */

/* The header page of a ring the foreign kernel shares (ADR 0008's layout; the loader checks that it matches abi.h's
 * struct beringia_gpu_ring_hdr). Counters only grow; each side reads the other's with acquire order. */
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

/* /dev/beringia-fs (instance N: /dev/beringia-fsN; native/linux/host/fs.c, ADR 0010), the server's end of BeringiaFS's ring.
 * bh_fs_open: ring (a host address of the whole ring, 4096 + 2 * data_size bytes, page aligned, empty) becomes the one
 * ring, replacing any other; its id into *id; 0 or -EINVAL. bh_fs_kick: the guest produced or consumed; 0, or -ENODEV
 * when id is not the ring. bh_fs_close: the host forgets the ring and never touches it again once this returns. Any
 * context, never sleep. bh_fs_hangup: the run ended (the server sees end of file). */
long bh_fs_open(void *ring, unsigned long size, unsigned int *id);
long bh_fs_kick(unsigned int id);
long bh_fs_close(unsigned int id);
void bh_fs_hangup(void);

#endif /* BERINGIA_HOST_H */
