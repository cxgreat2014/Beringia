// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/beringia-ctl, class "beringia", dynamic per-instance char devices /dev/beringia/<N>/{fb,input,chan,gpu,fs,audio},
 * /sys/class/beringia/inst<N>/, and loader registration (docs/adr/0019-dynamic-multi-instance.md).
 */
#include <linux/cdev.h>
#include <linux/device.h>
#include <linux/fs.h>
#include <linux/ktime.h>
#include <linux/miscdevice.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/slab.h>
#include <linux/spinlock.h>
#include <linux/string.h>
#include <linux/uaccess.h>
#include "internal.h"

/* ---- global instance table & loader registration ---- */

struct bh_slot {
	struct bh_instance *inst;
	struct mutex op_lock;		/* per-instance ops (status/dump/shutdown/stop), never nested under ctl_lock */
	bool destroying;
};

static DEFINE_MUTEX(ctl_lock);
static struct bh_slot slots[BERINGIA_MAX_INSTANCES];
static const struct bh_loader_ops *registered_loader;
static struct module *registered_owner;

/* ---- dynamic char-device class "beringia" ---- */

static dev_t bh_dev_base;
static DEFINE_SPINLOCK(bh_dev_lock);
static struct bh_dev *bh_dev_table[BERINGIA_MAX_INSTANCES][BH_DEV_COUNT];

static const char *const bh_dev_kinds[BH_DEV_COUNT] = {
	[BH_DEV_FB]    = "fb",
	[BH_DEV_INPUT] = "input",
	[BH_DEV_CHAN]  = "chan",
	[BH_DEV_GPU]   = "gpu",
	[BH_DEV_FS]    = "fs",
	[BH_DEV_AUDIO] = "audio",
};

static const umode_t bh_dev_modes[BH_DEV_COUNT] = {
	[BH_DEV_FB]    = 0440,
	[BH_DEV_INPUT] = 0660,
	[BH_DEV_CHAN]  = 0600,
	[BH_DEV_GPU]   = 0600,
	[BH_DEV_FS]    = 0600,
	[BH_DEV_AUDIO] = 0600,
};

static char *bh_devnode(const struct device *dev, umode_t *mode)
{
	unsigned int minor, id, slot;

	if (!dev->devt)
		return NULL;
	minor = MINOR(dev->devt);
	id = minor / BH_DEV_STRIDE;
	slot = minor % BH_DEV_STRIDE;
	if (id >= BERINGIA_MAX_INSTANCES || slot >= BH_DEV_COUNT)
		return NULL;
	if (mode)
		*mode = bh_dev_modes[slot];
	return kasprintf(GFP_KERNEL, "beringia/%u/%s", id, bh_dev_kinds[slot]);
}

static const struct class bh_class = {
	.name = BH_NAME,
	.devnode = bh_devnode,
};
static bool bh_class_ready;
static bool bh_chrdev_ready;

int bh_dev_register(struct bh_instance *inst, struct bh_dev *d, unsigned int slot,
		    const struct file_operations *fops, const struct attribute_group **groups,
		    const char *test_name, umode_t test_mode)
{
	unsigned long flags;
	struct cdev *cdev;
	struct device *dev;
	dev_t devt;
	int err;

	if (!inst || !d || slot >= BH_DEV_COUNT || inst->id >= BERINGIA_MAX_INSTANCES)
		return -EINVAL;
	if (d->registered)
		return -EBUSY;

	devt = MKDEV(MAJOR(bh_dev_base), inst->id * BH_DEV_STRIDE + slot);
	cdev = cdev_alloc();
	if (!cdev)
		return -ENOMEM;
	cdev->ops = fops;
	cdev->owner = THIS_MODULE;

	d->inst = inst;
	d->slot = slot;
	d->devt = devt;
	d->cdev = cdev;

	spin_lock_irqsave(&bh_dev_lock, flags);
	bh_dev_table[inst->id][slot] = d;
	spin_unlock_irqrestore(&bh_dev_lock, flags);

	err = cdev_add(cdev, devt, 1);
	if (err) {
		spin_lock_irqsave(&bh_dev_lock, flags);
		bh_dev_table[inst->id][slot] = NULL;
		spin_unlock_irqrestore(&bh_dev_lock, flags);
		kobject_put(&cdev->kobj);
		d->cdev = NULL;
		return err;
	}
	dev = device_create_with_groups(&bh_class, NULL, devt, d, groups, "beringia%u-%s", inst->id,
					bh_dev_kinds[slot]);
	if (IS_ERR(dev)) {
		err = PTR_ERR(dev);
		spin_lock_irqsave(&bh_dev_lock, flags);
		bh_dev_table[inst->id][slot] = NULL;
		spin_unlock_irqrestore(&bh_dev_lock, flags);
		cdev_del(cdev);
		d->cdev = NULL;
		return err;
	}
	d->dev = dev;
	d->registered = true;
	return 0;
}

void bh_dev_unregister(struct bh_dev *d)
{
	unsigned long flags;

	if (!d || !d->registered)
		return;
	spin_lock_irqsave(&bh_dev_lock, flags);
	if (d->inst && d->inst->id < BERINGIA_MAX_INSTANCES && d->slot < BH_DEV_COUNT &&
	    bh_dev_table[d->inst->id][d->slot] == d)
		bh_dev_table[d->inst->id][d->slot] = NULL;
	spin_unlock_irqrestore(&bh_dev_lock, flags);

	d->registered = false;
	if (d->dev) {
		device_destroy(&bh_class, d->devt);
		d->dev = NULL;
	}
	if (d->cdev) {
		cdev_del(d->cdev);
		d->cdev = NULL;
	}
}

struct bh_instance *bh_dev_open_inst(struct inode *inode, struct file *file)
{
	unsigned int minor = iminor(inode);
	unsigned int id = minor / BH_DEV_STRIDE;
	unsigned int slot = minor % BH_DEV_STRIDE;
	struct bh_instance *inst = NULL;
	unsigned long flags;

	if (id >= BERINGIA_MAX_INSTANCES || slot >= BH_DEV_COUNT)
		return NULL;
	spin_lock_irqsave(&bh_dev_lock, flags);
	if (bh_dev_table[id][slot] && bh_dev_table[id][slot]->inst) {
		struct bh_instance *cand = bh_dev_table[id][slot]->inst;

		if (kref_get_unless_zero(&cand->ref))
			inst = cand;
	}
	spin_unlock_irqrestore(&bh_dev_lock, flags);
	return inst;
}

struct bh_instance *bh_dev_sysfs_inst(struct device *dev)
{
	struct bh_dev *d = dev_get_drvdata(dev);

	return d ? d->inst : NULL;
}

/* ---- instance reference counting & accessors ---- */

static void bh_inst_release(struct kref *ref)
{
	struct bh_instance *inst = container_of(ref, struct bh_instance, ref);

	bh_fs_free(inst);
	bh_gpu_free(inst);
	bh_audio_free(inst);
	bh_chan_free(inst);
	bh_net_free(inst);
	bh_input_free(inst);
	bh_fb_free(inst);
	bh_event_free(inst);
	kfree(inst);
}

void bh_inst_get(struct bh_instance *inst)
{
	if (inst)
		kref_get(&inst->ref);
}

void bh_inst_put(struct bh_instance *inst)
{
	if (inst)
		kref_put(&inst->ref, bh_inst_release);
}

unsigned int bh_inst_id(const struct bh_instance *inst)
{
	return inst ? inst->id : 0;
}
EXPORT_SYMBOL(bh_inst_id);

void bh_inst_set_priv(struct bh_instance *inst, void *priv)
{
	if (inst)
		WRITE_ONCE(inst->priv, priv);
}
EXPORT_SYMBOL(bh_inst_set_priv);

void *bh_inst_priv(const struct bh_instance *inst)
{
	return inst ? READ_ONCE(inst->priv) : NULL;
}
EXPORT_SYMBOL(bh_inst_priv);

struct bh_instance *bh_inst_alloc_ephemeral(unsigned int id, const char *name)
{
	struct bh_instance *inst;
	int i;

	inst = kzalloc(sizeof(*inst), GFP_KERNEL);
	if (!inst)
		return NULL;
	kref_init(&inst->ref);
	init_waitqueue_head(&inst->suspend_wq);
	inst->id = id;
	inst->ephemeral = true;
	inst->live = true;
	inst->created_ns = ktime_get_ns();
	strscpy(inst->name, name, sizeof(inst->name));
	for (i = 0; i < BH_MAX_CPUS; i++) {
		inst->wslot[i] = -1;
		inst->linux_cpu[i] = -1;
	}
	return inst;
}

void bh_inst_free_ephemeral(struct bh_instance *inst)
{
	if (!inst)
		return;
	bh_cpu_pool_release(inst);
	bh_inst_put(inst);
}

/* ---- loader registration ---- */

int bh_loader_register(const struct bh_loader_ops *ops, void *owner)
{
	int err = 0;

	if (!ops || !ops->start || !ops->stop)
		return -EINVAL;
	mutex_lock(&ctl_lock);
	if (registered_loader) {
		err = -EBUSY;
	} else {
		registered_loader = ops;
		registered_owner = owner;
	}
	mutex_unlock(&ctl_lock);
	if (!err)
		bh_log(NULL, "loader registered");
	return err;
}
EXPORT_SYMBOL(bh_loader_register);

void bh_loader_unregister(const struct bh_loader_ops *ops)
{
	mutex_lock(&ctl_lock);
	if (registered_loader == ops) {
		registered_loader = NULL;
		registered_owner = NULL;
	}
	mutex_unlock(&ctl_lock);
	bh_log(NULL, "loader unregistered");
}
EXPORT_SYMBOL(bh_loader_unregister);

/* ---- helper: fill beringia_ctl_status for a live instance ---- */

static void fill_status_locked_op(struct bh_instance *inst, bool destroying, struct beringia_ctl_status *st)
{
	unsigned int state = BERINGIA_STATE_RUNNING, halt_reason = 0, fb_w = 0, fb_h = 0;
	const struct bh_loader_ops *ops = READ_ONCE(registered_loader);

	memset(st, 0, sizeof(*st));
	st->id = inst->id;
	st->ncpus = inst->ncpus;
	st->first_linux_cpu = inst->first_linux_cpu;
	st->low_pa = inst->low_pa;
	st->low_size = inst->low_size;
	st->total_ram_bytes = inst->total_ram;
	st->uptime_ns = ktime_get_ns() - inst->created_ns;
	st->cpu_mask = inst->cpu_mask;
	if (destroying) {
		st->state = BERINGIA_STATE_STOPPING;
		return;
	}
	if (ops && ops->status && READ_ONCE(inst->live))
		ops->status(inst, &state, &halt_reason, &fb_w, &fb_h);
	if (READ_ONCE(inst->suspended) && state == BERINGIA_STATE_RUNNING)
		state = BERINGIA_STATE_SUSPENDED;
	st->state = state;
	st->halt_reason = halt_reason;
	st->fb_width = fb_w;
	st->fb_height = fb_h;
}

/* ---- /sys/class/beringia/inst<N> attributes ---- */

static const char *state_str(unsigned int s)
{
	switch (s) {
	case BERINGIA_STATE_STARTING: return "starting";
	case BERINGIA_STATE_RUNNING:  return "running";
	case BERINGIA_STATE_HALTED:    return "halted";
	case BERINGIA_STATE_STOPPING:  return "stopping";
	case BERINGIA_STATE_SUSPENDED: return "suspended";
	default:                       return "unknown";
	}
}

static ssize_t state_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct bh_instance *inst = dev_get_drvdata(dev);
	struct beringia_ctl_status st;

	if (!inst || inst->id >= BERINGIA_MAX_INSTANCES)
		return -ENODEV;
	mutex_lock(&slots[inst->id].op_lock);
	if (!READ_ONCE(inst->live)) {
		mutex_unlock(&slots[inst->id].op_lock);
		return sysfs_emit(buf, "stopping\n");
	}
	fill_status_locked_op(inst, false, &st);
	mutex_unlock(&slots[inst->id].op_lock);
	return sysfs_emit(buf, "%s halt_reason=%u uptime_ns=%llu\n", state_str(st.state), st.halt_reason, st.uptime_ns);
}
static DEVICE_ATTR_RO(state);

static ssize_t cpus_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct bh_instance *inst = dev_get_drvdata(dev);

	if (!inst)
		return -ENODEV;
	return sysfs_emit(buf, "ncpus=%u first_linux_cpu=%u mask=%#llx\n", inst->ncpus, inst->first_linux_cpu,
			  inst->cpu_mask);
}
static DEVICE_ATTR_RO(cpus);

static ssize_t mem_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	struct bh_instance *inst = dev_get_drvdata(dev);

	if (!inst)
		return -ENODEV;
	return sysfs_emit(buf, "low_pa=%#llx low_size=%llu total_ram=%llu ranges=%d\n", inst->low_pa, inst->low_size,
			  inst->total_ram, inst->nmem);
}
static DEVICE_ATTR_RO(mem);

static ssize_t dump_store(struct device *dev, struct device_attribute *attr, const char *buf, size_t count)
{
	struct bh_instance *inst = dev_get_drvdata(dev);
	const struct bh_loader_ops *ops;
	char filter[BERINGIA_CTL_DUMP_MAX];
	size_t n;
	int err = -ENODEV;

	if (!inst || inst->id >= BERINGIA_MAX_INSTANCES)
		return -ENODEV;
	n = min_t(size_t, count, sizeof(filter) - 1);
	memcpy(filter, buf, n);
	filter[n] = '\0';
	strim(filter);

	mutex_lock(&slots[inst->id].op_lock);
	ops = READ_ONCE(registered_loader);
	if (READ_ONCE(inst->live) && ops && ops->dump)
		err = ops->dump(inst, filter);
	mutex_unlock(&slots[inst->id].op_lock);
	return err ? err : (ssize_t)count;
}
static DEVICE_ATTR_WO(dump);

static ssize_t shutdown_store(struct device *dev, struct device_attribute *attr, const char *buf, size_t count)
{
	struct bh_instance *inst = dev_get_drvdata(dev);
	const struct bh_loader_ops *ops;
	unsigned int val = 0;
	int err;

	if (!inst || inst->id >= BERINGIA_MAX_INSTANCES)
		return -ENODEV;
	err = kstrtouint(buf, 0, &val);
	if (err)
		return err;
	if (val == 0)
		return (ssize_t)count;

	mutex_lock(&slots[inst->id].op_lock);
	ops = READ_ONCE(registered_loader);
	if (READ_ONCE(inst->live) && ops && ops->shutdown)
		err = ops->shutdown(inst, val > 1 ? BERINGIA_SHUTDOWN_F_ESCALATE : 0);
	else
		err = -ENODEV;
	mutex_unlock(&slots[inst->id].op_lock);
	return err ? err : (ssize_t)count;
}
static DEVICE_ATTR_WO(shutdown);

static ssize_t device_event_store(struct device *dev, struct device_attribute *attr, const char *buf, size_t count)
{
	struct bh_instance *inst = dev_get_drvdata(dev);
	unsigned int bit = 0;
	int err;

	if (!inst || inst->id >= BERINGIA_MAX_INSTANCES)
		return -ENODEV;
	err = kstrtouint(buf, 0, &bit);
	if (err || bit >= 64)
		return err ?: -EINVAL;
	mutex_lock(&slots[inst->id].op_lock);
	if (READ_ONCE(inst->live))
		bh_device_event(inst, bit);
	else
		err = -ENODEV;
	mutex_unlock(&slots[inst->id].op_lock);
	return err ? err : (ssize_t)count;
}
static DEVICE_ATTR_WO(device_event);

static struct attribute *inst_attrs[] = {
	&dev_attr_state.attr,
	&dev_attr_cpus.attr,
	&dev_attr_mem.attr,
	&dev_attr_dump.attr,
	&dev_attr_shutdown.attr,
	&dev_attr_device_event.attr,
	NULL,
};
ATTRIBUTE_GROUPS(inst);

/* ---- instance create & destroy ---- */

static void teardown_instance(struct bh_instance *inst, bool call_loader_stop, struct module *owner)
{
	const struct bh_loader_ops *ops = READ_ONCE(registered_loader);

	WRITE_ONCE(inst->live, false);

	/* Remove /sys/class/beringia/inst<N> outside op_lock so sysfs handlers cannot deadlock. */
	if (inst->sysfs_dev) {
		device_unregister(inst->sysfs_dev);
		inst->sysfs_dev = NULL;
	}

	mutex_lock(&slots[inst->id].op_lock);
	if (call_loader_stop && ops && ops->stop)
		ops->stop(inst);
	mutex_unlock(&slots[inst->id].op_lock);

	/* Ensure everything is stopped even if loader->stop did not call all of these. */
	bh_cpu_stop_all(inst);
	bh_fb_exit(inst);
	bh_fs_exit(inst);
	bh_gpu_exit(inst);
	bh_audio_exit(inst);
	bh_chan_exit(inst);
	bh_net_exit(inst);
	bh_input_exit(inst);
	bh_cpu_pool_release(inst);
	bh_pool_free(inst);

	if (inst->trace) {
		struct bh_trace *tr = inst->trace;

		WRITE_ONCE(inst->trace, NULL);
		bh_trace_stop(tr);
	}
	if (owner)
		module_put(owner);
}

static int ctl_create(struct beringia_ctl_create *req)
{
	const struct bh_loader_ops *ops;
	struct module *owner;
	struct bh_instance *inst = NULL;
	unsigned int id = req->id;
	char tr_name[32];
	int i, err;

	/* Null-terminate all user strings defensively. */
	req->kernel[sizeof(req->kernel) - 1] = '\0';
	req->disk[sizeof(req->disk) - 1] = '\0';
	req->ramdisk[sizeof(req->ramdisk) - 1] = '\0';
	req->trace[sizeof(req->trace) - 1] = '\0';
	req->boot_args[sizeof(req->boot_args) - 1] = '\0';
	req->boot_uuid[sizeof(req->boot_uuid) - 1] = '\0';

	if (!req->kernel[0])
		return -EINVAL;
	if (req->ncpus < 1 || req->ncpus > BH_MAX_CPUS)
		return -EINVAL;

	/* 1. Reserve instance slot and pin loader module under ctl_lock. */
	mutex_lock(&ctl_lock);
	ops = registered_loader;
	owner = registered_owner;
	if (!ops) {
		mutex_unlock(&ctl_lock);
		return -ENODEV;
	}
	if (owner && !try_module_get(owner)) {
		mutex_unlock(&ctl_lock);
		return -ENODEV;
	}
	if (id == BERINGIA_INST_AUTO) {
		for (i = 0; i < BERINGIA_MAX_INSTANCES; i++)
			if (!slots[i].inst) {
				id = (unsigned int)i;
				break;
			}
		if (id == BERINGIA_INST_AUTO) {
			mutex_unlock(&ctl_lock);
			if (owner)
				module_put(owner);
			return -ENOSPC;
		}
	} else if (id >= BERINGIA_MAX_INSTANCES) {
		mutex_unlock(&ctl_lock);
		if (owner)
			module_put(owner);
		return -EINVAL;
	} else if (slots[id].inst) {
		mutex_unlock(&ctl_lock);
		if (owner)
			module_put(owner);
		return -EEXIST;
	}

	inst = kzalloc(sizeof(*inst), GFP_KERNEL);
	if (!inst) {
		mutex_unlock(&ctl_lock);
		if (owner)
			module_put(owner);
		return -ENOMEM;
	}
	kref_init(&inst->ref);
	init_waitqueue_head(&inst->suspend_wq);
	inst->id = id;
	inst->created_ns = ktime_get_ns();
	snprintf(inst->name, sizeof(inst->name), "beringia%u", id);
	for (i = 0; i < BH_MAX_CPUS; i++) {
		inst->wslot[i] = -1;
		inst->linux_cpu[i] = -1;
	}
	slots[id].inst = inst;
	slots[id].destroying = false;
	mutex_unlock(&ctl_lock);

	/* 2. Set up trace log, RAM, CPUs, and per-instance devices. */
	if (req->trace[0]) {
		snprintf(tr_name, sizeof(tr_name), "beringia%u-trace", id);
		inst->trace = bh_trace_start(req->trace, tr_name);
	}
	bh_logf(inst, "creating instance %u (ncpus=%u ram=%llu MiB low=%llu MiB)", id, req->ncpus,
		req->ram_bytes >> 20, req->low_bytes >> 20);

	err = bh_event_init(inst);
	if (err)
		goto fail;
	err = bh_pool_alloc(inst, req->low_bytes, req->ram_bytes);
	if (err)
		goto fail;
	err = bh_cpu_pool_claim(inst, req->ncpus, req->first_linux_cpu, true);
	if (err)
		goto fail;
	err = bh_fb_init(inst);
	if (err)
		goto fail;
	err = bh_input_init(inst);
	if (err)
		goto fail;
	err = bh_net_init(inst);
	if (err)
		goto fail;
	err = bh_chan_init(inst);
	if (err)
		goto fail;
	err = bh_audio_init(inst);
	if (err)
		goto fail;
	err = bh_gpu_init(inst);
	if (err)
		goto fail;
	err = bh_fs_init(inst);
	if (err)
		goto fail;

	/* Resolve ID & first Linux CPU in request before calling loader->start. */
	req->id = id;
	req->first_linux_cpu = inst->first_linux_cpu;

	/* 3. Start foreign kernel via loader. */
	mutex_lock(&slots[id].op_lock);
	WRITE_ONCE(inst->live, true);
	err = ops->start(inst, req);
	if (err)
		WRITE_ONCE(inst->live, false);
	mutex_unlock(&slots[id].op_lock);
	if (err)
		goto fail;

	/* 4. Publish /sys/class/beringia/inst<N>. */
	inst->sysfs_dev = device_create_with_groups(&bh_class, NULL, MKDEV(0, 0), inst, inst_groups, "inst%u", id);
	if (IS_ERR(inst->sysfs_dev)) {
		err = PTR_ERR(inst->sysfs_dev);
		inst->sysfs_dev = NULL;
		goto fail_started;
	}
	bh_logf(inst, "instance %u started (first_linux_cpu=%u, low=%#llx+%llu MiB, total=%llu MiB)",
		id, inst->first_linux_cpu, inst->low_pa, inst->low_size >> 20, inst->total_ram >> 20);
	return 0;

fail_started:
	teardown_instance(inst, true, owner);
	mutex_lock(&ctl_lock);
	slots[id].inst = NULL;
	mutex_unlock(&ctl_lock);
	bh_inst_put(inst);
	return err;

fail:
	teardown_instance(inst, false, owner);
	mutex_lock(&ctl_lock);
	slots[id].inst = NULL;
	mutex_unlock(&ctl_lock);
	bh_inst_put(inst);
	return err;
}

static int ctl_destroy_id(unsigned int id)
{
	struct bh_instance *inst;
	struct module *owner;

	if (id >= BERINGIA_MAX_INSTANCES)
		return -EINVAL;
	mutex_lock(&ctl_lock);
	inst = slots[id].inst;
	if (!inst) {
		mutex_unlock(&ctl_lock);
		return -ENOENT;
	}
	if (slots[id].destroying) {
		mutex_unlock(&ctl_lock);
		return -EBUSY;
	}
	slots[id].destroying = true;
	owner = registered_owner;
	mutex_unlock(&ctl_lock);

	bh_logf(inst, "destroying instance %u", id);
	teardown_instance(inst, true, owner);

	mutex_lock(&ctl_lock);
	slots[id].inst = NULL;
	slots[id].destroying = false;
	mutex_unlock(&ctl_lock);
	bh_inst_put(inst);
	return 0;
}

/* ---- /dev/beringia-ctl ioctl dispatcher ---- */

static long ctl_ioctl(struct file *file, unsigned int cmd, unsigned long arg)
{
	void __user *uarg = (void __user *)arg;

	switch (cmd) {
	case BERINGIA_CTL_INFO: {
		struct beringia_ctl_info info = { 0 };
		unsigned int i, active = 0;

		info.abi_version = BERINGIA_CTL_VERSION;
		info.host_version = BH_VERSION;
		info.max_instances = BERINGIA_MAX_INSTANCES;
		mutex_lock(&ctl_lock);
		info.loader_registered = registered_loader != NULL;
		for (i = 0; i < BERINGIA_MAX_INSTANCES; i++)
			if (slots[i].inst)
				active++;
		mutex_unlock(&ctl_lock);
		info.active_instances = active;
		bh_cpu_pool_info(&info.online_cpus, &info.free_cpus);
		bh_pool_info(&info.total_low_bytes, &info.free_low_bytes,
			     &info.total_high_bytes, &info.free_high_bytes);
		if (copy_to_user(uarg, &info, sizeof(info)))
			return -EFAULT;
		return 0;
	}
	case BERINGIA_CTL_CREATE: {
		struct beringia_ctl_create *req;
		int err;

		req = memdup_user(uarg, sizeof(*req));
		if (IS_ERR(req))
			return PTR_ERR(req);
		err = ctl_create(req);
		/* Always scrub OSK before returning to user space or freeing. */
		memzero_explicit(req->osk, sizeof(req->osk));
		if (!err && copy_to_user(uarg, req, sizeof(*req)))
			err = -EFAULT;
		kfree(req);
		return err;
	}
	case BERINGIA_CTL_STATUS: {
		struct beringia_ctl_status st;
		struct bh_instance *inst;
		bool destroying;

		if (copy_from_user(&st, uarg, sizeof(st)))
			return -EFAULT;
		if (st.id >= BERINGIA_MAX_INSTANCES)
			return -EINVAL;
		mutex_lock(&ctl_lock);
		inst = slots[st.id].inst;
		destroying = slots[st.id].destroying;
		if (inst)
			bh_inst_get(inst);
		mutex_unlock(&ctl_lock);
		if (!inst)
			return -ENOENT;
		mutex_lock(&slots[st.id].op_lock);
		fill_status_locked_op(inst, destroying, &st);
		mutex_unlock(&slots[st.id].op_lock);
		bh_inst_put(inst);
		if (copy_to_user(uarg, &st, sizeof(st)))
			return -EFAULT;
		return 0;
	}
	case BERINGIA_CTL_LIST: {
		struct beringia_ctl_list *list;
		struct bh_instance *refs[BERINGIA_MAX_INSTANCES];
		bool dest[BERINGIA_MAX_INSTANCES];
		unsigned int i, cap, written = 0, total = 0;

		list = kzalloc(sizeof(*list), GFP_KERNEL);
		if (!list)
			return -ENOMEM;
		if (copy_from_user(list, uarg, offsetof(struct beringia_ctl_list, items))) {
			kfree(list);
			return -EFAULT;
		}
		cap = list->count ? min_t(unsigned int, list->count, BERINGIA_MAX_INSTANCES) : BERINGIA_MAX_INSTANCES;
		mutex_lock(&ctl_lock);
		for (i = 0; i < BERINGIA_MAX_INSTANCES; i++) {
			refs[i] = slots[i].inst;
			dest[i] = slots[i].destroying;
			if (refs[i]) {
				bh_inst_get(refs[i]);
				total++;
			}
		}
		mutex_unlock(&ctl_lock);
		for (i = 0; i < BERINGIA_MAX_INSTANCES; i++) {
			if (!refs[i])
				continue;
			if (written < cap) {
				mutex_lock(&slots[i].op_lock);
				fill_status_locked_op(refs[i], dest[i], &list->items[written++]);
				mutex_unlock(&slots[i].op_lock);
			}
			bh_inst_put(refs[i]);
		}
		list->count = written;
		list->total = total;
		if (copy_to_user(uarg, list, sizeof(*list))) {
			kfree(list);
			return -EFAULT;
		}
		kfree(list);
		return 0;
	}
	case BERINGIA_CTL_SHUTDOWN: {
		struct beringia_ctl_shutdown req;
		struct bh_instance *inst;
		const struct bh_loader_ops *ops;
		int err = -ENODEV;

		if (copy_from_user(&req, uarg, sizeof(req)))
			return -EFAULT;
		if (req.id >= BERINGIA_MAX_INSTANCES)
			return -EINVAL;
		mutex_lock(&ctl_lock);
		inst = slots[req.id].inst;
		if (inst && !slots[req.id].destroying)
			bh_inst_get(inst);
		else
			inst = NULL;
		mutex_unlock(&ctl_lock);
		if (!inst)
			return -ENOENT;
		mutex_lock(&slots[req.id].op_lock);
		ops = READ_ONCE(registered_loader);
		if (READ_ONCE(inst->live) && ops && ops->shutdown)
			err = ops->shutdown(inst, req.flags);
		mutex_unlock(&slots[req.id].op_lock);
		bh_inst_put(inst);
		return err;
	}
	case BERINGIA_CTL_DUMP: {
		struct beringia_ctl_dump req;
		struct bh_instance *inst;
		const struct bh_loader_ops *ops;
		int err = -ENODEV;

		if (copy_from_user(&req, uarg, sizeof(req)))
			return -EFAULT;
		req.filter[sizeof(req.filter) - 1] = '\0';
		if (req.id >= BERINGIA_MAX_INSTANCES)
			return -EINVAL;
		mutex_lock(&ctl_lock);
		inst = slots[req.id].inst;
		if (inst && !slots[req.id].destroying)
			bh_inst_get(inst);
		else
			inst = NULL;
		mutex_unlock(&ctl_lock);
		if (!inst)
			return -ENOENT;
		mutex_lock(&slots[req.id].op_lock);
		ops = READ_ONCE(registered_loader);
		if (READ_ONCE(inst->live) && ops && ops->dump)
			err = ops->dump(inst, req.filter);
		mutex_unlock(&slots[req.id].op_lock);
		bh_inst_put(inst);
		return err;
	}
	case BERINGIA_CTL_DEVICE_EVENT: {
		struct beringia_ctl_event req;
		struct bh_instance *inst;
		int err = 0;

		if (copy_from_user(&req, uarg, sizeof(req)))
			return -EFAULT;
		if (req.id >= BERINGIA_MAX_INSTANCES || req.bit >= 64)
			return -EINVAL;
		mutex_lock(&ctl_lock);
		inst = slots[req.id].inst;
		if (inst && !slots[req.id].destroying)
			bh_inst_get(inst);
		else
			inst = NULL;
		mutex_unlock(&ctl_lock);
		if (!inst)
			return -ENOENT;
		mutex_lock(&slots[req.id].op_lock);
		if (READ_ONCE(inst->live))
			bh_device_event(inst, req.bit);
		else
			err = -ENODEV;
		mutex_unlock(&slots[req.id].op_lock);
		bh_inst_put(inst);
		return err;
	}
	case BERINGIA_CTL_DESTROY: {
		struct beringia_ctl_destroy req;

		if (copy_from_user(&req, uarg, sizeof(req)))
			return -EFAULT;
		return ctl_destroy_id(req.id);
	}
	case BERINGIA_CTL_SELFTEST: {
		struct beringia_ctl_selftest req;

		if (copy_from_user(&req, uarg, sizeof(req)))
			return -EFAULT;
		if (!req.instances)
			req.instances = 1;
		if (!req.ncpus)
			req.ncpus = 1;
		if (!req.seconds)
			req.seconds = 1;
		if (req.instances > 4)
			return -EINVAL;
		return bh_selftest_multi(req.instances, req.ncpus, req.seconds, 20000);
	}
	case BERINGIA_CTL_SUSPEND:
	case BERINGIA_CTL_RESUME: {
		struct beringia_ctl_suspend req;
		struct bh_instance *inst;
		int err;

		if (copy_from_user(&req, uarg, sizeof(req)))
			return -EFAULT;
		if (req.id >= BERINGIA_MAX_INSTANCES)
			return -EINVAL;
		mutex_lock(&ctl_lock);
		inst = slots[req.id].inst;
		if (inst && !slots[req.id].destroying)
			bh_inst_get(inst);
		else
			inst = NULL;
		mutex_unlock(&ctl_lock);
		if (!inst)
			return -ENOENT;
		mutex_lock(&slots[req.id].op_lock);
		if (!READ_ONCE(inst->live))
			err = -ENODEV;
		else if (cmd == BERINGIA_CTL_SUSPEND)
			err = bh_cpu_suspend(inst);
		else
			err = bh_cpu_resume(inst);
		mutex_unlock(&slots[req.id].op_lock);
		bh_inst_put(inst);
		return err;
	}
	default:
		return -ENOTTY;
	}
}

static const struct file_operations ctl_fops = {
	.owner = THIS_MODULE,
	.unlocked_ioctl = ctl_ioctl,
};

static struct miscdevice ctl_dev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "beringia-ctl",
	.fops = &ctl_fops,
	.mode = 0660,
};
static bool ctl_dev_ready;

int bh_ctl_init(void)
{
	int i, err;

	for (i = 0; i < BERINGIA_MAX_INSTANCES; i++)
		mutex_init(&slots[i].op_lock);

	err = alloc_chrdev_region(&bh_dev_base, 0, BERINGIA_MAX_INSTANCES * BH_DEV_STRIDE, BH_NAME);
	if (err)
		return err;
	bh_chrdev_ready = true;

	err = class_register(&bh_class);
	if (err)
		goto fail_chrdev;
	bh_class_ready = true;

	err = misc_register(&ctl_dev);
	if (err)
		goto fail_class;
	ctl_dev_ready = true;
	bh_log(NULL, "control device ready: /dev/beringia-ctl");
	return 0;

fail_class:
	class_unregister(&bh_class);
	bh_class_ready = false;
fail_chrdev:
	unregister_chrdev_region(bh_dev_base, BERINGIA_MAX_INSTANCES * BH_DEV_STRIDE);
	bh_chrdev_ready = false;
	return err;
}

void bh_ctl_exit(void)
{
	unsigned int i;

	if (ctl_dev_ready) {
		misc_deregister(&ctl_dev);
		ctl_dev_ready = false;
	}
	/* Tear down any leftover instances (normal unload already requires 0 loader refs). */
	for (i = 0; i < BERINGIA_MAX_INSTANCES; i++) {
		if (slots[i].inst)
			ctl_destroy_id(i);
	}
	if (bh_class_ready) {
		class_unregister(&bh_class);
		bh_class_ready = false;
	}
	if (bh_chrdev_ready) {
		unregister_chrdev_region(bh_dev_base, BERINGIA_MAX_INSTANCES * BH_DEV_STRIDE);
		bh_chrdev_ready = false;
	}
}
