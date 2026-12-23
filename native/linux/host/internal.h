/* SPDX-License-Identifier: GPL-2.0-only */
/* beringia_host.ko internals shared between its files. */
#ifndef BERINGIA_HOST_INTERNAL_H
#define BERINGIA_HOST_INTERNAL_H

#include <linux/cdev.h>
#include <linux/device.h>
#include <linux/kref.h>
#include <linux/miscdevice.h>
#include <linux/types.h>
#include <linux/wait.h>
#include <beringia/host.h>

#define BH_NAME         "beringia"
#define BH_DEV_STRIDE   8
#define BH_INST_MAX_RANGES 32

#ifdef BH_TEST_STANDALONE
#define BH_EXPORT_SYMBOL(sym)
#else
#define BH_EXPORT_SYMBOL(sym) EXPORT_SYMBOL(sym)
#endif

enum bh_dev_slot {
	BH_DEV_FB    = 0,
	BH_DEV_INPUT = 1,
	BH_DEV_CHAN  = 2,
	BH_DEV_GPU   = 3,
	BH_DEV_FS    = 4,
	BH_DEV_AUDIO = 5,
	BH_DEV_COUNT = 6,
};

struct bh_dev {
	struct bh_instance *inst;
	unsigned int slot;
	bool registered;
	struct cdev *cdev;
	struct device *dev;
	dev_t devt;
	struct miscdevice misc;		/* used only when BH_TEST_MISC is defined (standalone test kmods) */
};

struct bh_inst_range {
	u64 pa, size;
	void *va;
	int kind;
};

struct bh_trace;
struct bh_fb;
struct bh_input;
struct bh_net;
struct bh_chan;
struct bh_audio;
struct bh_fs;
struct bh_gpu;
struct bh_event;

struct bh_instance {
	unsigned int id;
	char name[24];
	struct kref ref;
	bool live;
	bool suspended;
	wait_queue_head_t suspend_wq;
	bool ephemeral;			/* selftest temporary instance: no /dev or netdev */
	u64 created_ns;
	void *priv;
	struct device *sysfs_dev;
	struct bh_trace *trace;

	/* RAM ranges assigned from the global pool (lock-free read during instance lifetime). */
	struct bh_inst_range mem[BH_INST_MAX_RANGES];
	int nmem;
	u64 low_pa, low_size, total_ram;

	/* Claimed global world slots & Linux CPUs. */
	unsigned int ncpus;
	unsigned int first_linux_cpu;
	u64 cpu_mask;
	int wslot[BH_MAX_CPUS];
	int linux_cpu[BH_MAX_CPUS];
	volatile bh_u64 *polling_mask;

	/* Per-instance subsystems (private definitions inside each .c file). */
	struct bh_fb *fb;
	struct bh_input *input;
	struct bh_net *net;
	struct bh_chan *chan;
	struct bh_audio *audio;
	struct bh_fs *fs;
	struct bh_gpu *gpu;
	struct bh_event *event;
};

/* main.c: trace file helper */
struct bh_trace *bh_trace_start(const char *path, const char *thread_name);
void bh_trace_stop(struct bh_trace *tr);

/* ctl.c: instance reference counting, char-device registration, and control plane */
int bh_ctl_init(void);
void bh_ctl_exit(void);
void bh_inst_get(struct bh_instance *inst);
void bh_inst_put(struct bh_instance *inst);
struct bh_instance *bh_inst_alloc_ephemeral(unsigned int id, const char *name);
void bh_inst_free_ephemeral(struct bh_instance *inst);

int bh_dev_register(struct bh_instance *inst, struct bh_dev *d, unsigned int slot,
		    const struct file_operations *fops, const struct attribute_group **groups,
		    const char *test_name, umode_t test_mode);
void bh_dev_unregister(struct bh_dev *d);
struct bh_instance *bh_dev_open_inst(struct inode *inode, struct file *file);
struct bh_instance *bh_dev_sysfs_inst(struct device *dev);

/* mem.c: global RAM pool + per-instance allocator */
int bh_mem_init(const char *carve, const char *ram);
void bh_mem_exit(void);
int bh_pool_alloc(struct bh_instance *inst, u64 low_bytes, u64 ram_bytes);
void bh_pool_free(struct bh_instance *inst);
void bh_pool_info(u64 *total_low, u64 *free_low, u64 *total_high, u64 *free_high);

/* cpu.c: global world slots, exclusive CPU ownership, watch, NMI recall */
int bh_cpu_init(void);
void bh_cpu_exit(void);
struct cpumask;
void bh_cpu_hosted(struct cpumask *mask);
int bh_cpu_pool_claim(struct bh_instance *inst, unsigned int ncpus, unsigned int first_linux_cpu,
		      bool prepare_aps);
void bh_cpu_pool_release(struct bh_instance *inst);
void bh_cpu_pool_info(unsigned int *online, unsigned int *free_cpus);
int bh_cpu_suspend(struct bh_instance *inst);
int bh_cpu_resume(struct bh_instance *inst);
long bh_cpu_dispatch(int wslot, unsigned long nr, unsigned long a1, unsigned long a2);
struct bh_instance *bh_cpu_wslot_inst(int wslot);
int bh_cpu_wslot_guest(int wslot);
unsigned int bh_watch_reports(void);
unsigned int bh_watch_boot_idt_skips(void);
unsigned int bh_watch_nmis(void);
unsigned int bh_cpu_nmi_reports(void);

/* fb.c */
int bh_fb_init(struct bh_instance *inst);
void bh_fb_exit(struct bh_instance *inst);
void bh_fb_free(struct bh_instance *inst);

/* input.c */
int bh_input_init(struct bh_instance *inst);
void bh_input_exit(struct bh_instance *inst);
void bh_input_free(struct bh_instance *inst);

/* net.c */
int bh_net_init(struct bh_instance *inst);
void bh_net_exit(struct bh_instance *inst);
void bh_net_free(struct bh_instance *inst);

/* chan.c */
int bh_chan_init(struct bh_instance *inst);
void bh_chan_exit(struct bh_instance *inst);
void bh_chan_free(struct bh_instance *inst);

/* audio.c */
int bh_audio_init(struct bh_instance *inst);
void bh_audio_exit(struct bh_instance *inst);
void bh_audio_free(struct bh_instance *inst);

/* gpu.c */
int bh_gpu_init(struct bh_instance *inst);
void bh_gpu_exit(struct bh_instance *inst);
void bh_gpu_free(struct bh_instance *inst);

/* event.c */
int bh_event_init(struct bh_instance *inst);
void bh_event_free(struct bh_instance *inst);
void bh_device_event_counts(struct bh_instance *inst, unsigned long *raised, unsigned long *dropped);

/* fs.c */
int bh_fs_init(struct bh_instance *inst);
void bh_fs_exit(struct bh_instance *inst);
void bh_fs_free(struct bh_instance *inst);

/* selftest.c */
int bh_selftest(unsigned int seconds, unsigned int ncpus, unsigned int spin);
int bh_selftest_multi(unsigned int instances, unsigned int ncpus, unsigned int seconds, unsigned int spin);

#endif /* BERINGIA_HOST_INTERNAL_H */
