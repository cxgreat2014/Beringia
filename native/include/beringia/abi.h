/* SPDX-License-Identifier: MIT */
/*
 * Beringia hosted ABI: the contract between a hosted x86_64 XNU and its host (beringia_xnu.ko).
 *
 * Shared by both sides; includes nothing. Copied into XNU's tree as EXTERNAL_HEADERS/beringia/abi.h by
 * scripts/xnu/prepare.sh, included by native/linux/loader/ from here.
 *
 * Calls. XNU calls the host through the function pointer `beringia_hook` (set by the loader before XNU runs) with the
 * SysV convention: rdi = call number (enum beringia_call), rsi = a1, rdx = a2; rax = result. Caller-saved registers are
 * clobbered, callee-saved ones preserved. A call may be made with interrupts enabled or disabled, from any XNU context;
 * the host switches to the Linux world for its duration (docs/architecture.md, section 3).
 *
 * Memory. The host never dereferences XNU virtual addresses except inside the kernel image, whose physical address is
 * its virtual address minus BERINGIA_KERNEL_BASE (the loader keeps that invariant). Everything else crosses the ABI as
 * physical addresses (like a DMA device's buffers).
 *
 * Shared state. `struct beringia_shared` lives in XNU's __DATA as the symbol `beringia_shared`; the loader finds it in
 * the symbol table, fills the boot-time fields and the host updates the per-CPU pending words.
 */
#ifndef BERINGIA_ABI_H
#define BERINGIA_ABI_H

#define BERINGIA_ABI_VERSION    6       /* 1: block calls 34/35; 2: dump_filter; 3: kernel_abi; 4: STOP/ESTOP;
                                         * 5: device_events and BERINGIA_PENDING_DEVICE;
                                         * 6: polling_mask and batched mask BERINGIA_CALL_IPI */
/* The version guards what the kernel and the loader share (struct beringia_shared, the calls XNU itself makes). A call
 * that only a hosted kext makes (BERINGIA_CALL_INPUT_READ, _NET_SEND, _NET_RECV) does not change it: an older loader answers -ENOSYS and the
 * kext carries on without that service. */
#define BERINGIA_KERNEL_BASE    0xffffff8000000000ULL   /* x86_64 XNU KERNEL_BASE: image PA = VA - this */
#define BERINGIA_MAX_CPUS       64

/* Standalone kexts cannot import the kernel's non-KPI beringia_call symbol. The loader therefore publishes the same
 * entry address it writes to beringia_hook as this numeric boot argument; a hosted kext may use the calling convention
 * above. It is a kernel virtual address in the shared host-module mapping, not a physical address. */
#define BERINGIA_HOSTCALL_BOOT_ARG  "beringia_hc"
/* The kernel's beringia_call_away(nr, a1, a2), a plain C function, published likewise (when the kernel has it) for a
 * host call that may wait in the host, a disk request: for its duration the CPU does not hold up other CPUs' TLB
 * shootdowns, as an idle CPU does not, and on return it takes the flushes queued meanwhile. */
#define BERINGIA_HOSTCALL_AWAY_BOOT_ARG  "beringia_hca"

enum beringia_call {
	/* console and diagnostics */
	BERINGIA_CALL_CONSOLE       = 1,    /* a1 = cpu: shared.cpu[a1].console holds a2 bytes of console output */
	BERINGIA_CALL_PANIC         = 2,    /* shared.cpu[a1].console holds the panic message; the run ends */
	BERINGIA_CALL_HALT          = 3,    /* a1 = reason (0 = halt, 1 = reboot): the run ends */
	BERINGIA_CALL_MARK          = 4,    /* a1 = bring-up checkpoint number, a2 = value: logged by the host */

	/* time, interrupts, CPUs */
	BERINGIA_CALL_FORWARD_IRQ   = 16,   /* a1 = vector: re-deliver this hardware vector to Linux (from interrupt()) */
	BERINGIA_CALL_SET_TIMER     = 17,   /* a1 = TSC deadline of this CPU's next XNU timer (0 = none) */
	BERINGIA_CALL_IDLE          = 18,   /* a1 = TSC deadline: run Linux until then, a kick, or a forwarded interrupt */
	BERINGIA_CALL_IPI           = 19,   /* a1 = target cpu (or ~0UL with a2 = cpu bitmask): make target(s) look */
	BERINGIA_CALL_CPU_START     = 20,   /* a1 = cpu, a2 = PA of struct beringia_cpu_start: start that CPU's thread */
	BERINGIA_CALL_YIELD         = 21,   /* a busy CPU offers Linux the chance to run (spin loops, long kernel paths) */

	/* services */
	BERINGIA_CALL_WALLCLOCK     = 32,   /* a1 = PA of u64[2] {seconds, nanoseconds} UTC */
	BERINGIA_CALL_RANDOM        = 33,   /* a1 = PA, a2 = length (<= 4096, within one page): host CSPRNG bytes */
	BERINGIA_CALL_BLOCK_RW      = 34,   /* a1 = PA of struct beringia_block_req, a2 = 0; result is in the request */
	BERINGIA_CALL_BLOCK_INFO    = 35,   /* a1 = PA of struct beringia_block_info, a2 = 0; host fills the structure */
	BERINGIA_CALL_INPUT_READ    = 36,   /* a1 = PA of struct beringia_input_req, a2 = 0: take queued input records */
	BERINGIA_CALL_NET_SEND      = 37,   /* a1 = PA of one Ethernet frame (no FCS), a2 = its length: 0 or -errno */
	BERINGIA_CALL_NET_RECV      = 38,   /* a1 = PA of a buffer, a2 = its size: the next frame's length, 0: none */
	BERINGIA_CALL_GPU_OPEN      = 39,   /* a1 = PA of struct beringia_gpu_open: a ring for one Metal device (ADR 0008) */
	BERINGIA_CALL_GPU_KICK      = 40,   /* a1 = id: the guest produced into or consumed from that ring */
	BERINGIA_CALL_GPU_CLOSE     = 41,   /* a1 = id: close it; never blocks (the open's state word says when it is closed) */
	BERINGIA_CALL_CHAN_WRITE    = 42,   /* a1 = PA, a2 = length (<= 4096, one page): console channel bytes to Linux */
	BERINGIA_CALL_CHAN_READ     = 43,   /* a1 = PA, a2 = size (<= 4096, one page): bytes from Linux; 0: none */
	                                    /* (the channel's resets: below the enum) */
	BERINGIA_CALL_FS_OPEN       = 44,   /* a1 = PA of struct beringia_fs_open: BeringiaFS's ring (ADR 0010) */
	BERINGIA_CALL_FS_KICK       = 45,   /* a1 = id: the guest produced requests or consumed replies */
	BERINGIA_CALL_FS_CLOSE      = 46,   /* a1 = id: the host forgets the ring; never blocks */
	/* 47: reserved for the file system (a copy straight into the request's pages) */
	BERINGIA_CALL_AUDIO_WRITE   = 48,   /* a1 = PA, a2 = length (<= 4096, one page, whole frames): sound for Linux to play */
	BERINGIA_CALL_AUDIO_READ    = 49,   /* a1 = PA, a2 = length (<= 4096, whole frames): mic sound from Linux; a1=0, a2=0|1: probe/stop|start */
	BERINGIA_CALL_NVRAM_WRITE   = 50,   /* a1 = PA of NVRAM bank (<= 4096 B), a2 = length: persist to host */
};

/* Host calls fail with a negated Linux errno, the host's numbers, not the hosted kernel's errno.h (EAGAIN is 35 there,
 * ECONNRESET 54). The ones a kext acts on: */
#define BERINGIA_EAGAIN         11
#define BERINGIA_ENOSYS         38      /* a call this loader does not have */
#define BERINGIA_EMSGSIZE       90
#define BERINGIA_ECONNRESET     104

/* BERINGIA_CALL_AUDIO_WRITE: the sound the guest plays (native/macos/kexts/BeringiaAudio, native/linux/host/audio.c), for a Linux process to
 * play on from /dev/beringia-audio. One format: BERINGIA_AUDIO_RATE frames a second, BERINGIA_AUDIO_CHANNELS 32-bit
 * little-endian floats a frame, interleaved. A call carries whole frames and returns the bytes taken: all of them,
 * or 0 when Linux's reader is too far behind (they are dropped: the guest never waits and never sends them again).
 * With nobody reading they are taken and dropped. a1 = 0, a2 = 0: the guest's stream stopped or starts again, and
 * what Linux has not played yet is dropped; it is also the driver's probe (-ENOSYS: a loader without sound). */
#define BERINGIA_AUDIO_RATE         48000
#define BERINGIA_AUDIO_CHANNELS     2
#define BERINGIA_AUDIO_FRAME_BYTES  8       /* BERINGIA_AUDIO_CHANNELS floats */
/* ioctl on /dev/beringia/<N>/audio: _IOR('B', 0x41, int) — reads guest mic_active (0 or 1) and clears EPOLLPRI. */
#define BERINGIA_AUDIO_MIC_STATE_IOCTL 0x80044241u

/* The first bytes of a player's connection to beringia-audiod (crates/audiod; the desktop window's player,
 * crates/windows/src/sound), little-endian: what the frames that follow are. */
#define BERINGIA_AUDIO_HELLO_VERSION 1
struct beringia_audio_hello {
	char magic[4];                  /* "BRAU" */
	unsigned short version;         /* BERINGIA_AUDIO_HELLO_VERSION */
	unsigned short channels;        /* BERINGIA_AUDIO_CHANNELS */
	unsigned int rate;              /* BERINGIA_AUDIO_RATE */
	unsigned int frame_bytes;       /* BERINGIA_AUDIO_FRAME_BYTES */
};

/* BERINGIA_CALL_CHAN_WRITE / _CHAN_READ: the console channel (ADR 0008, stage 1; native/macos/kexts/BeringiaChannel, native/linux/host/chan.c),
 * one byte stream each way with Linux's /dev/beringia-chan. WRITE returns the bytes taken (fewer than a2 when Linux's
 * buffer is nearly full) or -EAGAIN when it is full; with nobody holding Linux's end it takes everything and drops it.
 * READ returns the bytes read, 0 when none wait.
 * Resets: either end restarts on its own, and every byte after a restart belongs to the new stream. WRITE with
 * a1 = 0, a2 = 0 says the guest's end restarted (its user opened or closed it): the host empties both directions and
 * Linux's next read or write fails with ECONNRESET. When Linux's end restarts, the host empties both directions and
 * fails the guest's next CHAN_READ or CHAN_WRITE with -ECONNRESET, once; the bytes after it are the new stream. */

/* Bits of the per-CPU pending word (set by the host or another CPU, taken by XNU in its interrupt context). */
#define BERINGIA_PENDING_TIMER  (1u << 0)   /* the CPU's timer deadline passed */
#define BERINGIA_PENDING_IPI    (1u << 1)   /* another XNU CPU signalled this one */
#define BERINGIA_PENDING_STOP   (1u << 2)   /* the host is ending the run */
#define BERINGIA_PENDING_DUMP   (1u << 3)   /* bring-up: print every thread's state and backtrace */
#define BERINGIA_PENDING_ESTOP  (1u << 4)   /* the host is ending the run and it did not end in time */
#define BERINGIA_PENDING_DEVICE (1u << 5)   /* the host raised bits in shared.device_events (ABI 5) */

/* Bits of shared.device_events: which hosted service the host has news for (ADR 0008). */
#define BERINGIA_DEVICE_GPU     0           /* a remote Metal ring: its rx_head or its state changed */
#define BERINGIA_DEVICE_CHAN    1           /* the console channel has bytes for the guest */
#define BERINGIA_DEVICE_FS      2           /* reserved for the host-call file system */


struct beringia_cpu_shared {
	volatile unsigned int pending;      /* BERINGIA_PENDING_* */
	unsigned int apic_id;               /* host-assigned, what XNU reports as this CPU's APIC id */
	unsigned long long timer_deadline;  /* TSC; mirrors the last BERINGIA_CALL_SET_TIMER */
	char console[2048];                 /* console / panic text for CONSOLE and PANIC */
};

struct beringia_shared {
	/* filled by the loader before XNU runs */
	unsigned int abi_version;           /* BERINGIA_ABI_VERSION */
	unsigned int ncpus;
	unsigned long long tsc_hz;          /* the host's TSC frequency */
	unsigned long long linux_pdpt_510;  /* Linux's PML4[511] PDPT entries 510 and 511 (module/kernel text, fixmap) */
	unsigned long long linux_pdpt_511;
	unsigned int physmap_pml4;          /* PML4 slot for XNU's physmap (free in Linux's tables) */
	unsigned int dblmap_pml4;           /* PML4 slot for XNU's double map */
	unsigned long long kva_ceiling;     /* XNU must not map kernel VAs at or above this (Linux's region in slot 511) */
	unsigned long long phys_top;        /* highest physical address (exclusive) of XNU's RAM: the physmap covers it */
	/* per CPU */
	struct beringia_cpu_shared cpu[BERINGIA_MAX_CPUS];
	/* bring-up, set by the host before BERINGIA_PENDING_DUMP: the thread dump also prints the user-space state and
	 * frame-pointer backtrace of threads whose process name contains this string ("*": every process; "" or "1":
	 * kernel stacks only); "peek:PID:ADDR:LEN" prints LEN (<= 4096) bytes of that process's memory instead.
	 * NUL-terminated. Appended last: the offsets above do not change. */
	char dump_filter[32];
	/* written by XNU (BERINGIA_ABI_VERSION of the header it was built with) the first time it calls the host, so the
	 * loader can tell a kernel without dump_filter (0) from its own; it is 0 for a kernel built before this field. */
	unsigned int kernel_abi;
	/* Host-to-kext events (ABI 5). The host ORs a BERINGIA_DEVICE_* bit in atomically, then sets BERINGIA_PENDING_DEVICE
	 * in CPU 0's pending word and kicks that CPU; XNU's interrupt path takes the word with an atomic exchange and calls
	 * the handler a kext registered for each bit. A kernel whose kernel_abi is below 5 ends before this word: the host
	 * must not write it then. Appended last. */
	volatile unsigned long long device_events;
	/* CPUs currently polling in bh_idle_poll (ABI 6). Bit i is set while hosted CPU i polls pending/kicked in
	 * host memory with smp_mb() around entry and exit, so another CPU sending an IPI to CPU i can skip the
	 * BERINGIA_CALL_IPI host call after atomically ORing BERINGIA_PENDING_IPI. Appended last. */
	volatile unsigned long long polling_mask;
};

/* BERINGIA_CALL_CPU_START: where a secondary CPU enters XNU. */
struct beringia_cpu_start {
	unsigned long long entry;           /* XNU VA to jump to, in the XNU world, interrupts off */
	unsigned long long stack;           /* XNU VA of its initial stack top */
	unsigned long long arg;             /* passed in rdi */
	unsigned long long cr3;             /* XNU's kernel CR3 */
};

/* BERINGIA_CALL_BLOCK_RW: one request on host disk unit 0 (loader disk=PATH), data in physically contiguous segments.
 * The host validates every segment with bh_phys before starting an operation. For read/write, offset is the file byte
 * offset and segments are contiguous in device order. result is the total bytes moved, or a negative Linux errno.
 * Flush completes outstanding host-file writes to stable storage.
 * Unmap (macOS's TRIM, IOBlockStorageDevice::doUnmap): the segments are disk extents, not memory: seg[i].pa is the
 * extent's byte offset on the disk and seg[i].len its length (both multiples of BERINGIA_BLOCK_SIZE); offset is
 * ignored. The host gives the extents back to the disk below (a discard on a block device, a hole in a file) where it
 * can; where it cannot the data simply stays (result 0 either way, a negative errno only for a bad request). */
#define BERINGIA_BLOCK_SIZE       512
#define BERINGIA_BLOCK_MAX_SEGS   16
#define BERINGIA_BLOCK_READ       0
#define BERINGIA_BLOCK_WRITE      1
#define BERINGIA_BLOCK_FLUSH      2
#define BERINGIA_BLOCK_UNMAP      3

struct beringia_block_seg {
	unsigned long long pa;
	unsigned long long len;
};

struct beringia_block_req {
	unsigned int unit;
	unsigned int write;                 /* BERINGIA_BLOCK_READ, _WRITE, _FLUSH or _UNMAP */
	unsigned long long offset;          /* bytes; ignored for flush */
	unsigned int nseg;                  /* 0..BERINGIA_BLOCK_MAX_SEGS; must be 0 for flush */
	unsigned int pad;
	long long result;                   /* bytes transferred or -errno; 0 for a successful flush */
	struct beringia_block_seg seg[BERINGIA_BLOCK_MAX_SEGS];
};

struct beringia_block_info {
	unsigned int unit;
	unsigned int block_size;
	unsigned long long size;            /* bytes; 0 when the unit does not exist */
	unsigned int read_only;
	unsigned int pad;
};

/* BERINGIA_CALL_INPUT_READ: keyboard and pointer records the host queued (Linux user space writes them to
 * /dev/beringia-input), oldest first. The kext (native/macos/kexts/BeringiaInput) polls; the host copies at most max records into
 * ev[], sets count and the cumulative number it dropped on overflow, and returns 0. */
#define BERINGIA_INPUT_MAX_BATCH    16
#define BERINGIA_INPUT_KEY          1       /* code = HID usage, Keyboard/Keypad page 0x07; down = 1 press, 0 release */
#define BERINGIA_INPUT_POINTER      2       /* x, y absolute 0..32767 (< 0: keep); buttons = bit mask or KEEP */
#define BERINGIA_INPUT_SCROLL       3       /* x, y: wheel deltas in BERINGIA_INPUT_WHEEL_NOTCH units; code, buttons, down 0 */
#define BERINGIA_INPUT_KEEP         0xffffffffu
/* A scroll record's y > 0 turns the wheel away from the user (the page scrolls up), x > 0 tilts it right: the signs of
 * Linux's REL_WHEEL/REL_HWHEEL and of HID's Wheel and AC Pan. 120 units are one notch (Linux's hi-res wheel and Windows'
 * WHEEL_DELTA), so a touchpad's fraction of a notch fits. A new record type, so the record stays 32 bytes: an older
 * host refuses it (EINVAL), an older kext ignores it. */
#define BERINGIA_INPUT_WHEEL_NOTCH  120

struct beringia_input_event {
	unsigned int type;                  /* BERINGIA_INPUT_KEY, _POINTER or _SCROLL */
	unsigned int code;
	int x;
	int y;
	unsigned int buttons;
	unsigned int down;
	unsigned long long timestamp;       /* host monotonic ns, 0 if unknown */
};

struct beringia_input_req {
	unsigned int max;                   /* in: capacity of ev[], at most BERINGIA_INPUT_MAX_BATCH */
	unsigned int count;                 /* out: records written */
	unsigned int dropped;               /* out: records the host dropped so far (its ring was full) */
	unsigned int pad;
	struct beringia_input_event ev[BERINGIA_INPUT_MAX_BATCH];
};

/* BERINGIA_CALL_NET_SEND / _NET_RECV: the hosted kernel's Ethernet link (native/macos/kexts/BeringiaNet) is the Linux network device
 * beringia0 (native/linux/host/net.c). Frames are 14..BERINGIA_NET_FRAME_MAX bytes, header included, no FCS, in physically
 * contiguous memory. A frame that does not fit the receive buffer is dropped (-EMSGSIZE). */
#define BERINGIA_NET_FRAME_MAX      1514

/* BERINGIA_CALL_GPU_OPEN: a remote Metal device's ring (ADR 0008, stage 1). The ring is page aligned, physically
 * contiguous and wired, inside XNU's RAM; the host checks that, maps it for beringia-gpud and returns its id.
 * The guest's process maps the ring too, header included, so nothing in the ring may tell the guest when it can free
 * the pages. state_pa names a 32-bit word of the guest's that no process can write (8-byte aligned, inside XNU's RAM,
 * outside the ring). The host stores BERINGIA_GPU_CLOSED there, with release order, once it is done with the pages
 * for good: after the daemon's mapping is revoked, or when no daemon maps them. The guest frees the ring only then, or
 * if the open failed. 0: no word (the guest can then never free the ring). */
/* struct beringia_gpu_open's flags: the ring is the display pipe's own (ADR 0008 stage 3; native/include/beringia/display.h). */
#define BERINGIA_GPU_OPEN_DISPLAY   1u
/* The ring is the capture agent's (Route C; native/include/beringia/capture.h): gpud serves its messages itself, not in a Metal
 * serving process. A host that does not know a flag answers -EINVAL. */
#define BERINGIA_GPU_OPEN_CAPTURE   2u
/* The ring is the paravirtualized VideoToolbox decoder's (Plan A, native/include/beringia/vdec.h): gpud serves it on
 * a dedicated worker thread using NVDEC / D3D12 VA-API / FFmpeg fallback and writes decoded frames directly into guest
 * IOSurface physical pages via BERINGIA_GPU_GUEST_MAP_BASE. */
#define BERINGIA_GPU_OPEN_VDEC      4u

/* The mmap offset on /dev/beringia-gpu of a display PRESENT's guest physical range (struct bgr_display_present.phys):
 * the daemon maps the pixels instead of reading the same texture back a second time (ADR 0008 stage 3,
 * single-readback cut). Ring mappings are id * BERINGIA_GPU_RING_STRIDE from offset 0, so the two cannot collide; a
 * guest PA is far below the 1 TiB base. */
#define BERINGIA_GPU_GUEST_MAP_BASE (1ULL << 40)

struct beringia_gpu_open {
	unsigned long long ring_pa;
	unsigned int ring_size;             /* 4096 + 2 * data_size; data_size a power of two, 64 KiB to 4 MiB */
	unsigned int flags;                 /* 0, BERINGIA_GPU_OPEN_DISPLAY or _CAPTURE */
	unsigned int id;                    /* out */
	int status;                         /* out: 0 or -errno, as the call's result */
	unsigned long long state_pa;        /* the guest's kernel-only word the host sets to BERINGIA_GPU_CLOSED, or 0 */
	unsigned long long reserved;
};

#define BERINGIA_GPU_RING_MAGIC     0x4e524742u     /* "BGRN" */
#define BERINGIA_GPU_RING_VERSION   1
#define BERINGIA_GPU_OPEN_STATE     1
#define BERINGIA_GPU_CLOSING        2
#define BERINGIA_GPU_CLOSED         3
#define BERINGIA_GPU_DEAD           4               /* the daemon died or the ring broke */

/* The ring's first page. Then the guest-to-host bytes at 4096 and the host-to-guest bytes at 4096 + data_size, each a
 * byte ring of data_size bytes holding xnulinux's proto.h messages back to back (8-byte aligned; one may straddle the
 * end). The counters only grow; a producer stores its data, then its head with release order, a consumer loads the
 * head with acquire order; either side reads the other's counters once per pass and treats head - tail > data_size as
 * a broken ring. A side that runs out of work spins, then sets its sleeping flag, issues a full barrier, checks the
 * other head once more and sleeps; a producer, after publishing and a full barrier, rings only if the consumer's flag
 * is set (the guest with BERINGIA_CALL_GPU_KICK, the host with a device event). */
struct beringia_gpu_ring_hdr {
	unsigned int magic;
	unsigned int version;
	unsigned int data_size;
	volatile unsigned int state;                                        /* BERINGIA_GPU_* */
	volatile unsigned long long tx_head __attribute__((aligned(64)));   /* guest: bytes produced */
	volatile unsigned long long tx_tail __attribute__((aligned(64)));   /* host: bytes consumed */
	volatile unsigned long long rx_head __attribute__((aligned(64)));   /* host: bytes produced */
	volatile unsigned long long rx_tail __attribute__((aligned(64)));   /* guest: bytes consumed */
	volatile unsigned int guest_sleeping __attribute__((aligned(64)));
	volatile unsigned int host_sleeping __attribute__((aligned(64)));
};

/* BERINGIA_CALL_FS_OPEN: BeringiaFS's ring (ADR 0010; native/macos/kexts/BeringiaFS, native/linux/host/fs.c, tools/fs/beringia-fsd). The ring
 * has the layout of the GPU's (struct beringia_gpu_ring_hdr, then the guest-to-host bytes at 4096 and the host-to-guest
 * bytes at 4096 + data_size) with BERINGIA_FS_RING_MAGIC; it carries FUSE messages (beringia/bfs.h): requests guest to
 * host, replies host to guest. It is page aligned and physically contiguous in XNU's RAM (the loader checks); the host
 * copies through it, under its lock, and never maps it for Linux user space. One ring at a time.
 * state, written by the host: BERINGIA_FS_SERVED while Linux's server holds /dev/beringia-fs, else
 * BERINGIA_FS_NO_SERVER. When the server goes, the host forgets the ring: the kext fails what was in flight and opens a
 * new ring, which a new server finds empty. The doorbells are the GPU ring's: the guest kicks (BERINGIA_CALL_FS_KICK)
 * when host_sleeping is set; the host's wakeup is device event bit 2 (ABI 5), and until then the kext polls rx_head
 * while it has requests in flight. */
struct beringia_fs_open {
	unsigned long long ring_pa;
	unsigned int ring_size;             /* 4096 + 2 * data_size; data_size a power of two, 64 KiB to 4 MiB */
	unsigned int flags;                 /* 0 */
	unsigned int id;                    /* out */
	int status;                         /* out: 0 or -errno, as the call's result */
	unsigned long long reserved[2];
};

#define BERINGIA_FS_RING_MAGIC      0x4e524642u     /* "BFRN" */
#define BERINGIA_FS_RING_VERSION    1
#define BERINGIA_FS_SERVED          1
#define BERINGIA_FS_NO_SERVER       4

#endif /* BERINGIA_ABI_H */
