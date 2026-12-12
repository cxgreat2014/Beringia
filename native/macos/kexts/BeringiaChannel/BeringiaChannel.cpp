// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaChannel: macOS's end of the console channel (ADR 0008, "Stage 1 interface"; tools/beringia/README.md).
 *
 * /dev/beringia-chan here is a character device that one process opens at a time (beringia-chand, root). Its bytes go
 * to and come from Linux's /dev/beringia-chan (native/linux/host/chan.c) through two host calls, BERINGIA_CALL_CHAN_WRITE and
 * _CHAN_READ (native/include/beringia/abi.h), a page at a time from physically contiguous pages. A kernel thread polls
 * the host as BeringiaNet does, every 1 ms for a second after traffic and every 10 ms otherwise, and moves bytes between
 * those calls and two 64 KiB rings, which read(2), write(2) and select(2) serve; a write also sends at once.
 *
 * Resets. Opening and closing the device restart the stream: the rings are emptied and the host is told
 * (CHAN_WRITE with 0, 0), so Linux's end sees ECONNRESET. When Linux's end restarted, the host fails the next host call
 * with -ECONNRESET; the rings are emptied and the daemon's next read or write fails with ECONNRESET, once. Every byte
 * after a reset belongs to the new stream on both sides.
 *
 * Without the host calls (a loader older than call 42: -ENOSYS) the device is not made. The device event that will
 * wake the thread instead of the 10 ms poll is device event bit 1 (ADR 0008, ABI 5): wakeup(&fPollWake) from its
 * handler.
 */
#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <IOKit/IOService.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <kern/thread.h>
#include <mach/kmod.h>
#include <pexpert/pexpert.h>
#include <sys/conf.h>
#include <sys/errno.h>
#include <sys/fcntl.h>
#include <sys/param.h>
#include <sys/proc.h>
#include <sys/select.h>
#include <sys/uio.h>
#include <miscfs/devfs/devfs.h>

extern "C" {
#include <beringia/abi.h>
}

namespace {
constexpr uint32_t ringBytes = 64 * 1024;         // each way; a power of two: head and tail run free
constexpr uint32_t callBytes = 4096;              // one host call moves at most a page
constexpr unsigned fastPollMs = 1, idlePollMs = 10, fastPollTicks = 1000;
constexpr int firstMajor = -24;                   // cdevsw_add: search from 24 (bsd_stubs.c: -1 is unusable)
constexpr int ioNonBlocking = 0x0010;             // IO_NDELAY (sys/vnode.h): the file is O_NONBLOCK

// SysV host-call stub, the convention of native/include/beringia/abi.h (as BeringiaNet).
long hostCall(UInt64 hook, unsigned long nr, unsigned long a1, unsigned long a2)
{
	long result;

	__asm__ volatile("call *%[hook]"
	    : "=a"(result), "+D"(nr), "+S"(a1), "+d"(a2)
	    : [hook] "r"(hook)
	    : "rcx", "r8", "r9", "r10", "r11", "memory", "cc");
	return result;
}

// One physically contiguous page: its kernel address and physical address.
struct DMAPage {
	IOBufferMemoryDescriptor *md = nullptr;
	uint8_t *va = nullptr;
	UInt64 pa = 0;

	bool allocate()
	{
		md = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
		    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOutIn, 4096, ~(mach_vm_address_t)0);
		if (!md)
			return false;
		IOByteCount length = 0;
		va = static_cast<uint8_t *>(md->getBytesNoCopy());
		pa = md->getPhysicalSegment(0, &length, kIOMemoryMapperNone);
		return va && pa && length >= 4096;
	}
	void release()
	{
		OSSafeReleaseNULL(md);
		va = nullptr;
		pa = 0;
	}
};

// struct selinfo of xnu-12377.1.9 on x86_64 (bsd/sys/select.h, KERNEL_PRIVATE, so not in the SDK): a 48-byte waitq
// (WQ_OPAQUE_SIZE), the knote list, the flags. Zeroed is valid: selrecord initializes the waitq on first use, and
// selwakeup skips one that was never initialized.
struct SelInfo {
	uint64_t waitq[6];
	void *note;
	unsigned int flags;
	unsigned int pad;
};
static_assert(sizeof(SelInfo) == 64, "struct selinfo layout");

struct Ring {
	uint8_t *buf = nullptr;
	uint32_t head = 0, tail = 0;

	uint32_t used() const { return head - tail; }
	uint32_t room() const { return ringBytes - used(); }
	void clear() { head = tail = 0; }
	void put(const uint8_t *src, uint32_t n)
	{
		uint32_t at = head % ringBytes, first = n < ringBytes - at ? n : ringBytes - at;

		memcpy(buf + at, src, first);
		memcpy(buf, src + first, n - first);
		head += n;
	}
	void peek(uint8_t *dst, uint32_t n) const
	{
		uint32_t at = tail % ringBytes, first = n < ringBytes - at ? n : ringBytes - at;

		memcpy(dst, buf + at, first);
		memcpy(dst + first, buf, n - first);
	}
	// to or from user space: uiomove's direction is the uio's; returns the bytes moved
	int move(uint32_t pos, uint32_t n, uio_t uio, uint32_t *moved)
	{
		uint32_t at = pos % ringBytes, first = n < ringBytes - at ? n : ringBytes - at;
		user_ssize_t before = uio_resid(uio);
		int err = uiomove(reinterpret_cast<const char *>(buf + at), (int)first, uio);

		if (!err && n > first)
			err = uiomove(reinterpret_cast<const char *>(buf), (int)(n - first), uio);
		*moved = (uint32_t)(before - uio_resid(uio));
		return err;
	}
};
}

class BeringiaChannel : public IOService {
	OSDeclareDefaultStructors(BeringiaChannel)

	UInt64 fHostCall = 0;
	IOLock *fLock = nullptr;            // everything below; the poll thread holds it except while it sleeps
	DMAPage fRxPage, fTxPage;
	Ring fRx, fTx;                      // from Linux, to Linux
	bool fOpen = false;                 // the daemon has the device
	bool fDaemonReset = false;          // its next read or write fails with ECONNRESET
	bool fBroken = false;               // a host call failed: the channel is off
	volatile bool fStopping = false;
	int fPollWake = 0;                  // the poll thread sleeps on this address
	SelInfo fReadSel = {}, fWriteSel = {};
	int fMajor = -1;
	void *fNode = nullptr;

	lck_mtx_t *mtx() { return IOLockGetMachLock(fLock); }
	void kick() { wakeup(&fPollWake); }
	void wakeReaders();
	void wakeWriters();
	void reset(bool tellHost);
	void broke(const char *what, long result);
	bool pull();
	bool flush();
	static void pollThread(void *self, wait_result_t);

public:
	bool start(IOService *provider) override;
	void stop(IOService *provider) override;
	void free() override;

	int devOpen();
	int devClose();
	int devRead(uio_t uio, int ioflag);
	int devWrite(uio_t uio, int ioflag);
	int devSelect(int which, void *wql, proc_t p);
};

OSDefineMetaClassAndStructors(BeringiaChannel, IOService)

// The device's entry points reach the one instance through this (the device exists only while it does).
static BeringiaChannel *gChannel;

extern "C" {
static int chanOpen(dev_t, int, int, proc_t) { return gChannel ? gChannel->devOpen() : ENXIO; }
static int chanClose(dev_t, int, int, proc_t) { return gChannel ? gChannel->devClose() : 0; }
static int chanRead(dev_t, uio_t uio, int ioflag) { return gChannel ? gChannel->devRead(uio, ioflag) : ENXIO; }
static int chanWrite(dev_t, uio_t uio, int ioflag) { return gChannel ? gChannel->devWrite(uio, ioflag) : ENXIO; }
static int chanSelect(dev_t, int which, void *wql, proc_t p) { return gChannel ? gChannel->devSelect(which, wql, p) : 1; }
static int chanIoctl(dev_t, u_long, caddr_t, int, proc_t) { return ENOTTY; }
}

static struct cdevsw gChannelSw = {
	chanOpen, chanClose, chanRead, chanWrite, chanIoctl, eno_stop, eno_reset, nullptr, chanSelect, eno_mmap, eno_strat,
	eno_getc, eno_putc, 0,
};

bool BeringiaChannel::start(IOService *provider)
{
	if (!IOService::start(provider))
		return false;
	if (!PE_parse_boot_argn(BERINGIA_HOSTCALL_BOOT_ARG, &fHostCall, sizeof(fHostCall)) || !fHostCall) {
		IOLog("BeringiaChannel: no %s boot argument; no console channel\n", BERINGIA_HOSTCALL_BOOT_ARG);
		return false;
	}
	fLock = IOLockAlloc();
	fRx.buf = static_cast<uint8_t *>(IOMalloc(ringBytes));
	fTx.buf = static_cast<uint8_t *>(IOMalloc(ringBytes));
	if (!fLock || !fRx.buf || !fTx.buf || !fRxPage.allocate() || !fTxPage.allocate()) {
		IOLog("BeringiaChannel: no memory for the rings and pages\n");
		return false;
	}
	// A loader without the channel answers -ENOSYS (and logs the unknown call once): no device then.
	long probe = hostCall(fHostCall, BERINGIA_CALL_CHAN_READ, fRxPage.pa, 0);
	if (probe < 0 && probe != -BERINGIA_ECONNRESET) {
		IOLog("BeringiaChannel: the host has no console channel (%ld)\n", probe);
		return false;
	}
	gChannel = this;
	fMajor = cdevsw_add(firstMajor, &gChannelSw);
	if (fMajor < 0) {
		IOLog("BeringiaChannel: no character device major\n");
		gChannel = nullptr;
		return false;
	}
	fNode = devfs_make_node(makedev(fMajor, 0), DEVFS_CHAR, UID_ROOT, GID_WHEEL, 0600, "beringia-chan");
	if (!fNode) {
		IOLog("BeringiaChannel: cannot make /dev/beringia-chan\n");
		cdevsw_remove(fMajor, &gChannelSw);
		fMajor = -1;
		gChannel = nullptr;
		return false;
	}
	thread_t thread;
	retain();               // the poll thread's reference, dropped when it exits (after stop())
	if (kernel_thread_start(pollThread, this, &thread) == KERN_SUCCESS) {
		thread_deallocate(thread);
	} else {
		release();
		IOLog("BeringiaChannel: no poll thread\n");
		fBroken = true;
	}
	registerService();
	IOLog("BeringiaChannel: /dev/beringia-chan (major %d) to the host's /dev/beringia-chan\n", fMajor);
	return true;
}

void BeringiaChannel::stop(IOService *provider)
{
	if (fNode) {
		devfs_remove(fNode);
		fNode = nullptr;
	}
	if (fMajor >= 0) {
		cdevsw_remove(fMajor, &gChannelSw);
		fMajor = -1;
	}
	if (fLock) {
		IOLockLock(fLock);
		fStopping = true;
		fBroken = true;
		kick();
		wakeReaders();
		wakeWriters();
		selthreadclear(reinterpret_cast<struct selinfo *>(&fReadSel));
		selthreadclear(reinterpret_cast<struct selinfo *>(&fWriteSel));
		IOLockUnlock(fLock);
	}
	gChannel = nullptr;
	IOService::stop(provider);
}

void BeringiaChannel::free()
{
	// the poll thread holds a reference until it has exited, so nothing uses the pages or rings any more
	fRxPage.release();
	fTxPage.release();
	if (fRx.buf)
		IOFree(fRx.buf, ringBytes);
	if (fTx.buf)
		IOFree(fTx.buf, ringBytes);
	fRx.buf = fTx.buf = nullptr;
	if (fLock)
		IOLockFree(fLock);
	fLock = nullptr;
	IOService::free();
}

// ---- lock held below ----

void BeringiaChannel::wakeReaders()
{
	wakeup(&fRx);
	selwakeup(reinterpret_cast<struct selinfo *>(&fReadSel));
}

void BeringiaChannel::wakeWriters()
{
	wakeup(&fTx);
	selwakeup(reinterpret_cast<struct selinfo *>(&fWriteSel));
}

// tellHost: this end restarted (open, close); otherwise the host reported that Linux's end did.
void BeringiaChannel::reset(bool tellHost)
{
	fRx.clear();
	fTx.clear();
	fDaemonReset = fOpen && !tellHost;
	if (tellHost && !fBroken) {
		long r = hostCall(fHostCall, BERINGIA_CALL_CHAN_WRITE, 0, 0);

		if (r < 0)
			broke("reset", r);
	}
	wakeReaders();
	wakeWriters();
}

void BeringiaChannel::broke(const char *what, long result)
{
	if (!fBroken)
		IOLog("BeringiaChannel: %s host call failed (%ld): the channel is off\n", what, result);
	fBroken = true;
	wakeReaders();
	wakeWriters();
}

// Linux's bytes into the receive ring, while there is room and the host has some.
bool BeringiaChannel::pull()
{
	bool got = false;

	while (fRx.room()) {
		uint32_t want = fRx.room() < callBytes ? fRx.room() : callBytes;
		long r = hostCall(fHostCall, BERINGIA_CALL_CHAN_READ, fRxPage.pa, want);

		if (r == -BERINGIA_ECONNRESET) {
			reset(false);
			return true;
		}
		if (r < 0 || r > (long)want) {
			broke("read", r);
			break;
		}
		if (!r)
			break;
		fRx.put(fRxPage.va, (uint32_t)r);
		got = true;
		if ((uint32_t)r < want)
			break;
	}
	if (got)
		wakeReaders();
	return got;
}

// The transmit ring to the host, while it takes bytes (-EAGAIN: Linux's ring is full; the next poll tries again).
bool BeringiaChannel::flush()
{
	bool sent = false;

	while (fTx.used() && !fBroken) {
		uint32_t n = fTx.used() < callBytes ? fTx.used() : callBytes;
		long r;

		fTx.peek(fTxPage.va, n);
		r = hostCall(fHostCall, BERINGIA_CALL_CHAN_WRITE, fTxPage.pa, n);
		if (r == -BERINGIA_ECONNRESET) {
			reset(false);
			return true;
		}
		if (r == -BERINGIA_EAGAIN)
			break;
		if (r < 0 || r > (long)n) {
			broke("write", r);
			break;
		}
		fTx.tail += (uint32_t)r;
		sent = true;
		if ((uint32_t)r < n)
			break;
	}
	if (sent)
		wakeWriters();
	return sent;
}

void BeringiaChannel::pollThread(void *self, wait_result_t)
{
	BeringiaChannel *c = static_cast<BeringiaChannel *>(self);
	unsigned quiet = fastPollTicks;

	IOLockLock(c->fLock);
	while (!c->fStopping) {
		bool active = false;

		if (c->fOpen && !c->fBroken) {
			active |= c->pull();
			active |= c->flush();
		}
		if (active)
			quiet = 0;
		else if (quiet < fastPollTicks)
			quiet++;
		if (!c->fOpen || c->fBroken) {
			// nobody has the device: Linux's bytes wait in the host until it is opened (which resets the stream)
			msleep(&c->fPollWake, c->mtx(), PRIBIO, "bchanidle", nullptr);
		} else {
			struct timespec ts = { 0, (long)(quiet < fastPollTicks ? fastPollMs : idlePollMs) * 1000000L };

			msleep(&c->fPollWake, c->mtx(), PRIBIO, "bchanpoll", &ts);
		}
	}
	IOLockUnlock(c->fLock);
	c->release();           // the reference start() took for this thread
	thread_terminate(current_thread());
}

// ---- the device ----

int BeringiaChannel::devOpen()
{
	int err = 0;

	IOLockLock(fLock);
	if (fOpen)
		err = EBUSY;
	else if (fBroken)
		err = ENXIO;
	else {
		fOpen = true;
		reset(true);
		fDaemonReset = false;
		kick();
	}
	IOLockUnlock(fLock);
	return err;
}

int BeringiaChannel::devClose()
{
	IOLockLock(fLock);
	fOpen = false;
	reset(true);            // Linux's end drops what the daemon had open
	IOLockUnlock(fLock);
	return 0;
}

int BeringiaChannel::devRead(uio_t uio, int ioflag)
{
	int err = 0;

	IOLockLock(fLock);
	for (;;) {
		if (fDaemonReset) {
			fDaemonReset = false;
			err = ECONNRESET;
			break;
		}
		if (fRx.used()) {
			user_ssize_t resid = uio_resid(uio);
			uint32_t n = fRx.used() < resid ? fRx.used() : (uint32_t)resid, moved;
			bool wasFull = !fRx.room();

			err = fRx.move(fRx.tail, n, uio, &moved);
			fRx.tail += moved;
			if (wasFull && moved)
				kick();         // the host may have more
			break;
		}
		if (fBroken) {
			err = ENXIO;
			break;
		}
		if (ioflag & ioNonBlocking) {
			err = EWOULDBLOCK;
			break;
		}
		err = msleep(&fRx, mtx(), PSOCK | PCATCH, "bchanrd", nullptr);
		if (err)
			break;
	}
	IOLockUnlock(fLock);
	return err;
}

int BeringiaChannel::devWrite(uio_t uio, int ioflag)
{
	int err = 0;
	uint32_t wrote = 0;

	IOLockLock(fLock);
	if (fDaemonReset) {
		fDaemonReset = false;
		IOLockUnlock(fLock);
		return ECONNRESET;
	}
	while (uio_resid(uio) > 0) {
		uint32_t room = fTx.room(), moved;

		if (fBroken) {
			err = wrote ? 0 : ENXIO;
			break;
		}
		if (!room) {
			if (wrote)
				break;
			if (ioflag & ioNonBlocking) {
				err = EWOULDBLOCK;
				break;
			}
			err = msleep(&fTx, mtx(), PSOCK | PCATCH, "bchanwr", nullptr);
			if (err)
				break;
			if (fDaemonReset) {
				fDaemonReset = false;
				err = ECONNRESET;
				break;
			}
			continue;
		}
		user_ssize_t resid = uio_resid(uio);
		uint32_t n = room < resid ? room : (uint32_t)resid;

		err = fTx.move(fTx.head, n, uio, &moved);
		fTx.head += moved;
		wrote += moved;
		if (err)
			break;
		flush();                // now, not at the next poll
		if (fDaemonReset)
			break;          // those bytes went with the old stream; the next call reports the reset
	}
	IOLockUnlock(fLock);
	return err;
}

int BeringiaChannel::devSelect(int which, void *wql, proc_t p)
{
	int ready = 0;

	IOLockLock(fLock);
	if (which == FREAD) {
		if (fRx.used() || fDaemonReset || fBroken)
			ready = 1;
		else
			selrecord(p, reinterpret_cast<struct selinfo *>(&fReadSel), wql);
	} else if (which == FWRITE) {
		if (fTx.room() || fDaemonReset || fBroken)
			ready = 1;
		else
			selrecord(p, reinterpret_cast<struct selinfo *>(&fWriteSel), wql);
	}
	IOLockUnlock(fLock);
	return ready;
}

extern "C" {
kern_return_t beringia_channel_start(kmod_info_t *, void *) { return KERN_SUCCESS; }
kern_return_t beringia_channel_stop(kmod_info_t *, void *) { return KERN_SUCCESS; }
KMOD_EXPLICIT_DECL(com.beringia.channel, "1.0.0", beringia_channel_start, beringia_channel_stop)
}
