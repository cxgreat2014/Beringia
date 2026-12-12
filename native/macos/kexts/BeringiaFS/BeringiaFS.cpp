// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaFS: Windows drives (drvfs on the Linux side) as macOS volumes (docs/adr/0010-host-filesystem.md).
 *
 * The file system type "beringiafs". Every operation is a FUSE request (native/include/beringia/bfs.h) on one ring in
 * XNU's RAM (BERINGIA_CALL_FS_OPEN), which native/linux/host/fs.c hands to tools/fs/beringia-fsd on Linux; replies come back on the
 * same ring. A kernel thread takes the replies while requests are in flight, polling the ring (20 us, then up to 1 ms
 * apart) until device event bit 2 can wake it (ABI 5: wakeup(&gTransport.wake) from its handler).
 *
 * The VFS side, kept small:
 *   - Nodes: one per server node id (the server keeps one per inode), with a vnode, attributes cached for
 *     BFS_ATTR_SECS and revalidated at every open (close-to-open), and the lookup count the server expects back
 *     (FORGET at reclaim). Names never enter XNU's name cache (VNFS_NOCACHE | VNFS_CANTCACHE): Windows can change the
 *     folder at any time, and every lookup asks the server.
 *   - Data: read and write go straight to the server, up to BFS_MAX_IO per request (no copy kept in macOS); mmap goes
 *     through the UBC with pagein and pageout. Before a direct read or write the file's dirty pages are pushed, and
 *     after a write its pages in that range are dropped, so the two stay coherent. At open, a changed size or
 *     modification time drops every cached page.
 *   - Extended attributes are not supported (ENOTSUP): XNU keeps them in AppleDouble "._" files, as on FAT or SMB.
 *   - Advisory locks are macOS's own (vfs_setlocklocal); Windows does not see them.
 *   - Owners: every file is the mounting user's (MNT_IGNORE_OWNERSHIP); Windows decides what that user may do.
 *
 * Mounting: mount(2) of "beringiafs" with struct bfs_mount_args (the drive's name, the user); native/macos/kexts/BeringiaFS's
 * mount helper (tools/fs/beringia-mount.c) does it at boot for /Volumes/NAME.
 */
#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <IOKit/IOService.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <kern/thread.h>
#include <mach/kmod.h>
#include <mach/memory_object_types.h>
#include <pexpert/pexpert.h>
#include <sys/attr.h>
#include <sys/dirent.h>
#include <sys/errno.h>
#include <sys/fcntl.h>
#include <sys/kauth.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/param.h>
#include <sys/proc.h>
#include <sys/time.h>
#include <sys/ubc.h>
#include <sys/uio.h>
#include <sys/unistd.h>
#include <sys/vnode.h>
#include <sys/vnode_if.h>

extern "C" {
#include <beringia/abi.h>
#include <beringia/bfs.h>
}

#define BFS_FSNAME          "beringiafs"
#define BFS_DATA            (1u << 20)              /* each way */
#define BFS_RING            (4096 + 2 * BFS_DATA)
#define BFS_ATTR_SECS       1                       /* ADR 0010: attributes and names valid this long */
#define BFS_REQ_TIMEOUT     60                      /* seconds: a server that does not answer fails the request */
#define BFS_IOSIZE          BFS_MAX_IO

/* what tools/fs/beringia-mount.c passes to mount(2) */
#define BFS_MOUNT_VERSION   1
struct bfs_mount_args {
	uint32_t version;
	char drive[BFS_DRIVE_MAX];
	uint32_t uid;
	uint32_t gid;
	uint32_t flags;
};

static_assert(sizeof(struct bfs_in_header) == 40, "FUSE header");
static_assert(sizeof(struct bfs_entry_out) == 128, "FUSE entry");
static_assert(sizeof(struct bfs_direntplus) == 152, "FUSE direntplus");

namespace {
long hostCall(UInt64 hook, unsigned long nr, unsigned long a1, unsigned long a2)
{
	long result;

	__asm__ volatile("call *%[hook]"
	    : "=a"(result), "+D"(nr), "+S"(a1), "+d"(a2)
	    : [hook] "r"(hook)
	    : "rcx", "r8", "r9", "r10", "r11", "memory", "cc");
	return result;
}

/* Linux's errno values (the server's) as macOS's; 1-34 are the same on both. */
int bsdErrno(int linuxErrno)
{
	if (linuxErrno >= 1 && linuxErrno <= 34 && linuxErrno != 11)
		return linuxErrno;
	switch (linuxErrno) {
	case 11: return EAGAIN;
	case 35: return EDEADLK;
	case 36: return ENAMETOOLONG;
	case 37: return ENOLCK;
	case 38: return ENOTSUP;        /* ENOSYS: an operation the server does not have */
	case 39: return ENOTEMPTY;
	case 40: return ELOOP;
	case 61: return ENOENT;         /* ENODATA */
	case 71: return EPROTO;
	case 75: return EOVERFLOW;
	case 84: return EILSEQ;
	case 95: return ENOTSUP;
	case 104: return ECONNRESET;
	case 116: return ESTALE;
	case 122: return EDQUOT;
	default: return EIO;
	}
}

uint64_t nowUs()
{
	struct timeval tv;

	microuptime(&tv);
	return (uint64_t)tv.tv_sec * 1000000 + (uint64_t)tv.tv_usec;
}
}

/* ---- the transport: one ring, requests in flight, the reply thread ---- */

struct BfsReq {
	BfsReq *next;
	uint64_t unique;
	void *out;              /* the reply's payload goes here */
	size_t outMax;
	size_t outLen;
	int error;              /* macOS errno, 0 */
	bool done;
	unsigned epoch;
};

static struct {
	UInt64 hostCall;
	IOLock *lock;           /* everything below */
	IOBufferMemoryDescriptor *ringMem, *openMem;
	struct beringia_gpu_ring_hdr *hdr;
	uint8_t *tx, *rx;
	UInt64 ringPA, openPA;
	unsigned id;
	bool open;              /* registered with the host */
	bool servedSeen;        /* a server held this ring: NO_SERVER now means the host forgot it */
	unsigned epoch;         /* counts rings: node ids of an older one mean nothing to the server */
	bool inited;            /* INIT done on this ring */
	uint64_t nextUnique;
	BfsReq *inflight;
	unsigned ninflight;
	int wake;               /* the reply thread sleeps on this */
	bool stopping;
	bool threadRunning;
} gT;

static lck_mtx_t *tmtx() { return IOLockGetMachLock(gT.lock); }
static int ringOpen();
static void failInflight(int error);

/* Lock held: a server answers this ring. A ring registered before any server came waits for one (the host marks it
 * SERVED when a server opens /dev/beringia-fs); one whose server went has been forgotten by the host, so what was in
 * flight fails and a fresh ring takes its place, for the next server. */
static bool ringServed()
{
	if (!gT.open)
		return false;
	if (gT.hdr->state == BERINGIA_FS_SERVED) {
		gT.servedSeen = true;
		return true;
	}
	if (gT.servedSeen) {
		IOLog("BeringiaFS: the server went: %u requests failed, a new ring\n", gT.ninflight);
		failInflight(ENXIO);
		(void)ringOpen();
	}
	return gT.open && gT.hdr->state == BERINGIA_FS_SERVED;
}

/* Lock held: a fresh ring (the old one's counters and contents are gone with its server). */
static int ringOpen()
{
	struct beringia_fs_open *o = static_cast<struct beringia_fs_open *>(gT.openMem->getBytesNoCopy());
	long r;

	if (gT.open)
		(void)hostCall(gT.hostCall, BERINGIA_CALL_FS_CLOSE, gT.id, 0);
	gT.open = false;
	bzero(gT.hdr, BFS_RING);
	gT.hdr->magic = BERINGIA_FS_RING_MAGIC;
	gT.hdr->version = BERINGIA_FS_RING_VERSION;
	gT.hdr->data_size = BFS_DATA;
	bzero(o, sizeof(*o));
	o->ring_pa = gT.ringPA;
	o->ring_size = BFS_RING;
	r = hostCall(gT.hostCall, BERINGIA_CALL_FS_OPEN, gT.openPA, 0);
	if (r < 0)
		return (int)r;
	gT.id = o->id;
	gT.open = true;
	gT.servedSeen = false;
	gT.epoch++;
	gT.inited = false;
	return 0;
}

/* Lock held: every request in flight fails (the server went, or the ring broke). */
static void failInflight(int error)
{
	for (BfsReq *q = gT.inflight; q; q = q->next) {
		q->error = error;
		q->done = true;
		wakeup(q);
	}
	gT.inflight = NULL;
	gT.ninflight = 0;
}

static void ringCopyIn(uint64_t pos, const void *src, size_t n)
{
	uint32_t at = (uint32_t)(pos & (BFS_DATA - 1)), first = (uint32_t)MIN(n, (size_t)(BFS_DATA - at));

	memcpy(gT.tx + at, src, first);
	memcpy(gT.tx, (const uint8_t *)src + first, n - first);
}

static void ringCopyOut(uint64_t pos, void *dst, size_t n)
{
	uint32_t at = (uint32_t)(pos & (BFS_DATA - 1)), first = (uint32_t)MIN(n, (size_t)(BFS_DATA - at));

	memcpy(dst, gT.rx + at, first);
	memcpy((uint8_t *)dst + first, gT.rx, n - first);
}

static void kickIfSleeping()
{
	__sync_synchronize();
	if (gT.hdr->host_sleeping)
		(void)hostCall(gT.hostCall, BERINGIA_CALL_FS_KICK, gT.id, 0);
}

/* Lock held: the replies there are, to their requests. True if any came. */
static bool takeReplies()
{
	bool any = false;

	for (;;) {
		uint64_t tail = gT.hdr->rx_tail, head = __atomic_load_n(&gT.hdr->rx_head, __ATOMIC_ACQUIRE);
		struct bfs_out_header oh;
		BfsReq *q, **pp;

		if (head - tail > BFS_DATA) {
			IOLog("BeringiaFS: the ring is broken (rx %llu..%llu): a new one\n", tail, head);
			failInflight(EIO);
			(void)ringOpen();
			return true;
		}
		if (head - tail < sizeof(oh))
			break;
		ringCopyOut(tail, &oh, sizeof(oh));
		if (oh.len < sizeof(oh) || oh.len > BFS_DATA / 2) {
			IOLog("BeringiaFS: a reply of %u bytes: a new ring\n", oh.len);
			failInflight(EIO);
			(void)ringOpen();
			return true;
		}
		if (head - tail < BFS_ALIGN(oh.len))
			break;
		for (pp = &gT.inflight; (q = *pp) && q->unique != oh.unique; pp = &q->next)
			;
		if (q) {
			size_t n = oh.len - sizeof(oh);

			*pp = q->next;
			gT.ninflight--;
			if (oh.error) {
				q->error = bsdErrno(-oh.error);
			} else if (n > q->outMax) {
				q->error = EIO;
			} else {
				ringCopyOut(tail + sizeof(oh), q->out, n);
				q->outLen = n;
			}
			q->done = true;
			wakeup(q);
		}
		/* else: the reply of a request that gave up (timeout): dropped */
		__atomic_store_n(&gT.hdr->rx_tail, tail + BFS_ALIGN(oh.len), __ATOMIC_RELEASE);
		any = true;
	}
	if (any)
		kickIfSleeping();       /* the server may be waiting for room */
	return any;
}

static void replyThread(void *, wait_result_t)
{
	unsigned idle = 0;

	IOLockLock(gT.lock);
	while (!gT.stopping) {
		if (!gT.inflight) {
			gT.hdr->guest_sleeping = 1;
			msleep(&gT.wake, tmtx(), PINOD, "bfsidle", NULL);
			gT.hdr->guest_sleeping = 0;
			idle = 0;
			continue;
		}
		if (!ringServed()) {    /* the server went (the ring is replaced, what was in flight failed) */
			if (gT.inflight)
				failInflight(ENXIO);
			continue;
		}
		if (takeReplies()) {
			idle = 0;
			continue;
		}
		/* nothing yet: 20 us, then longer, up to 1 ms (device event bit 2 will replace this) */
		struct timespec ts = { 0, (long)(idle < 10 ? 20000 : idle < 50 ? 100000 : 1000000) };

		idle++;
		gT.hdr->guest_sleeping = 1;
		msleep(&gT.wake, tmtx(), PINOD, "bfspoll", &ts);
		gT.hdr->guest_sleeping = 0;
	}
	gT.threadRunning = false;
	wakeup(&gT.threadRunning);
	IOLockUnlock(gT.lock);
	thread_terminate(current_thread());
}

/* A request's parts, gathered into the ring after its header. */
struct Part {
	const void *p;
	size_t n;
};

static int submitLocked(uint32_t opcode, uint64_t nodeid, const Part *parts, int nparts, BfsReq *q, bool noReply)
{
	struct bfs_in_header ih;
	size_t len = sizeof(ih);
	uint64_t head;
	uint64_t deadline = nowUs() + 10ull * 1000000;
	kauth_cred_t cred = kauth_cred_get();

	for (int i = 0; i < nparts; i++)
		len += parts[i].n;
	if (BFS_ALIGN(len) > BFS_DATA / 2)
		return EINVAL;
	for (;;) {
		if (!ringServed())
			return ENXIO;
		head = gT.hdr->tx_head;
		uint64_t tail = __atomic_load_n(&gT.hdr->tx_tail, __ATOMIC_ACQUIRE);

		if (head - tail > BFS_DATA) {
			failInflight(EIO);
			(void)ringOpen();
			return EIO;
		}
		if (BFS_DATA - (head - tail) >= BFS_ALIGN(len))
			break;
		if (noReply || nowUs() > deadline)
			return EAGAIN;  /* a FORGET is not worth waiting for; nor is a ring that does not drain */
		struct timespec ts = { 0, 1000000 };

		msleep((void *)(uintptr_t)&gT.hdr->tx_tail, tmtx(), PINOD, "bfsroom", &ts);
	}
	if (!gT.inited && opcode != BFS_INIT)
		return EAGAIN;          /* the caller does INIT first */
	bzero(&ih, sizeof(ih));
	ih.len = (uint32_t)len;
	ih.opcode = opcode;
	ih.unique = ++gT.nextUnique;    /* never reset: a late reply of an old ring matches nothing */
	ih.nodeid = nodeid;
	ih.uid = kauth_cred_getuid(cred);
	ih.gid = kauth_cred_getgid(cred);
	ih.pid = (uint32_t)proc_selfpid();
	ringCopyIn(head, &ih, sizeof(ih));
	uint64_t pos = head + sizeof(ih);
	for (int i = 0; i < nparts; i++) {
		ringCopyIn(pos, parts[i].p, parts[i].n);
		pos += parts[i].n;
	}
	if (BFS_ALIGN(len) != len) {
		static const uint8_t zeros[8] = {};

		ringCopyIn(pos, zeros, BFS_ALIGN(len) - len);
	}
	if (q) {
		q->unique = ih.unique;
		q->done = false;
		q->error = 0;
		q->outLen = 0;
		q->epoch = gT.epoch;
		q->next = gT.inflight;
		gT.inflight = q;
		gT.ninflight++;
	}
	__atomic_store_n(&gT.hdr->tx_head, head + BFS_ALIGN(len), __ATOMIC_RELEASE);
	kickIfSleeping();
	if (q)
		wakeup(&gT.wake);       /* the reply thread: something is in flight */
	return 0;
}

static int initLocked()
{
	struct bfs_init_in in = { BFS_MAJOR, BFS_MINOR, BFS_MAX_IO, 0 };
	struct bfs_init_out out;
	Part part = { &in, sizeof(in) };
	BfsReq q = {};
	int e;

	q.out = &out;
	q.outMax = sizeof(out);
	if ((e = submitLocked(BFS_INIT, 0, &part, 1, &q, false)))
		return e;
	while (!q.done)
		msleep(&q, tmtx(), PINOD, "bfsinit", NULL);
	if (!q.error && out.major != BFS_MAJOR)
		q.error = EPROTO;
	if (!q.error)
		gT.inited = true;
	return q.error;
}

/* One request and its reply: 0 or a macOS errno. *epoch, when given, says which ring answered. */
static int bfsCall(uint32_t opcode, uint64_t nodeid, const Part *parts, int nparts, void *out, size_t outMax,
    size_t *outLen, unsigned *epoch = NULL)
{
	BfsReq q = {};
	int e;

	q.out = out;
	q.outMax = outMax;
	IOLockLock(gT.lock);
	if (ringServed() && !gT.inited && (e = initLocked())) {
		IOLockUnlock(gT.lock);
		return e;
	}
	if ((e = submitLocked(opcode, nodeid, parts, nparts, &q, false))) {
		IOLockUnlock(gT.lock);
		return e;
	}
	uint64_t deadline = nowUs() + BFS_REQ_TIMEOUT * 1000000ull;

	while (!q.done) {
		struct timespec ts = { 1, 0 };

		msleep(&q, tmtx(), PINOD, "bfsreq", &ts);
		if (!q.done && nowUs() > deadline) {
			BfsReq **pp;

			for (pp = &gT.inflight; *pp && *pp != &q; pp = &(*pp)->next)
				;
			if (*pp) {
				*pp = q.next;
				gT.ninflight--;
			}
			IOLog("BeringiaFS: no reply to opcode %u in %d s\n", opcode, BFS_REQ_TIMEOUT);
			q.error = EIO;
			break;
		}
	}
	if (epoch)
		*epoch = q.epoch;
	if (outLen)
		*outLen = q.outLen;
	IOLockUnlock(gT.lock);
	return q.error;
}

static void bfsForget(uint64_t nodeid, uint64_t nlookup, unsigned epoch)
{
	struct bfs_forget_in in = { nlookup };
	Part part = { &in, sizeof(in) };

	IOLockLock(gT.lock);
	if (epoch == gT.epoch && ringServed() && gT.inited)
		(void)submitLocked(BFS_FORGET, nodeid, &part, 1, NULL, true);  /* best effort: never waits */
	IOLockUnlock(gT.lock);
}

static unsigned currentEpoch()
{
	unsigned e;

	IOLockLock(gT.lock);
	e = gT.epoch;
	IOLockUnlock(gT.lock);
	return e;
}

/* ---- mounts and nodes ---- */

struct BfsNode;

struct BfsMount {
	mount_t mp;
	char drive[BFS_DRIVE_MAX];
	uint64_t root;
	struct bfs_attr rootAttr;       /* what BFS_ATTACH said, for the root vnode's first attributes */
	unsigned epoch;                 /* the ring the root was attached on */
	uid_t uid;
	gid_t gid;
	bool readonly;
	char linuxRoot[256];
	char mntOn[MAXPATHLEN];
	IOLock *lock;                   /* the node table */
	BfsNode *nodes[256];
};

struct BfsNode {
	BfsNode *next;
	BfsMount *bm;
	uint64_t nodeid;
	unsigned epoch;
	uint64_t nlookup;               /* what the server counts: FORGET gives it back */
	vnode_t vp;
	uint32_t vid;
	bool creating;
	bool gone;                      /* unlinked or renamed over: recycle when inactive */
	IOLock *lock;                   /* the attributes and the handles */
	struct bfs_attr attr;
	uint64_t attrExpires;           /* us */
	uint64_t fhRead, fhWrite;       /* open server handles (0: none), kept until inactive */
	uint64_t fhDir;
	uint64_t dirOffset;             /* where fhDir's listing continues */
};

static BfsMount *bmOf(mount_t mp) { return static_cast<BfsMount *>(vfs_fsprivate(mp)); }
static BfsNode *nodeOf(vnode_t vp) { return static_cast<BfsNode *>(vnode_fsnode(vp)); }

static enum vtype vtypeOf(uint32_t mode)
{
	switch (mode & S_IFMT) {
	case S_IFDIR: return VDIR;
	case S_IFLNK: return VLNK;
	case S_IFREG: return VREG;
	default: return VREG;   /* the server serves nothing else */
	}
}

static void setAttr(BfsNode *n, const struct bfs_attr *a)
{
	IOLockLock(n->lock);
	n->attr = *a;
	n->attrExpires = nowUs() + BFS_ATTR_SECS * 1000000ull;
	IOLockUnlock(n->lock);
}

extern "C" int (**bfs_vnop_p)(void *);
int (**bfs_vnop_p)(void *);

/* The vnode of an entry the server returned (one lookup added to the node), with an iocount. */
static int bfsVget(BfsMount *bm, vnode_t dvp, const struct bfs_entry_out *e, unsigned epoch,
    struct componentname *cnp, vnode_t *vpp, bool isRoot = false)
{
	unsigned h = (unsigned)(e->nodeid % 256);
	BfsNode *n;

	for (;;) {
		IOLockLock(bm->lock);
		for (n = bm->nodes[h]; n && !(n->nodeid == e->nodeid && n->epoch == epoch); n = n->next)
			;
		if (n && n->creating) {
			msleep(n, IOLockGetMachLock(bm->lock), PINOD, "bfsnode", NULL);
			IOLockUnlock(bm->lock);
			continue;
		}
		if (n) {
			vnode_t vp = n->vp;
			uint32_t vid = n->vid;

			n->nlookup++;
			IOLockUnlock(bm->lock);
			if (vnode_getwithvid(vp, vid) == 0) {
				setAttr(n, &e->attr);
				*vpp = vp;
				return 0;
			}
			/* being reclaimed: the reclaim forgets its count (ours included); look again */
			continue;
		}
		n = static_cast<BfsNode *>(IOMallocZero(sizeof(*n)));
		if (!n) {
			IOLockUnlock(bm->lock);
			bfsForget(e->nodeid, 1, epoch);
			return ENOMEM;
		}
		n->bm = bm;
		n->nodeid = e->nodeid;
		n->epoch = epoch;
		n->nlookup = isRoot ? 0 : 1;    /* the root's needs no FORGET */
		n->creating = true;
		n->lock = IOLockAlloc();
		n->attr = e->attr;
		n->attrExpires = nowUs() + BFS_ATTR_SECS * 1000000ull;
		n->next = bm->nodes[h];
		bm->nodes[h] = n;
		IOLockUnlock(bm->lock);
		break;
	}

	struct vnode_fsparam p = {};
	vnode_t vp = NULLVP;
	int err;

	p.vnfs_mp = bm->mp;
	p.vnfs_vtype = vtypeOf(e->attr.mode);
	p.vnfs_str = BFS_FSNAME;
	p.vnfs_dvp = dvp;
	p.vnfs_fsnode = n;
	p.vnfs_vops = bfs_vnop_p;
	p.vnfs_markroot = isRoot;
	p.vnfs_filesize = (off_t)e->attr.size;
	p.vnfs_cnp = cnp;
	p.vnfs_flags = VNFS_NOCACHE | VNFS_CANTCACHE;
	err = vnode_create(VNCREATE_FLAVOR, VCREATESIZE, &p, &vp);
	IOLockLock(bm->lock);
	n->creating = false;
	wakeup(n);
	if (err) {
		BfsNode **pp;

		for (pp = &bm->nodes[h]; *pp && *pp != n; pp = &(*pp)->next)
			;
		if (*pp)
			*pp = n->next;
		IOLockUnlock(bm->lock);
		if (n->nlookup)
			bfsForget(n->nodeid, n->nlookup, epoch);
		IOLockFree(n->lock);
		IOFree(n, sizeof(*n));
		return err;
	}
	n->vp = vp;
	n->vid = vnode_vid(vp);
	IOLockUnlock(bm->lock);
	*vpp = vp;
	return 0;
}

/* Fresh attributes from the server (force: whatever the cache says). */
static int refreshAttr(BfsNode *n, bool force)
{
	struct bfs_getattr_in in = {};
	struct bfs_attr_out out;
	Part part = { &in, sizeof(in) };
	size_t len = 0;
	int e;

	IOLockLock(n->lock);
	bool fresh = !force && nowUs() < n->attrExpires;
	uint64_t fh = n->fhRead ? n->fhRead : n->fhWrite;
	IOLockUnlock(n->lock);
	if (fresh)
		return 0;
	if (n->epoch != currentEpoch())
		return ESTALE;          /* the server that knew this node went */
	if (fh) {
		in.getattr_flags = 1;   /* FUSE_GETATTR_FH: the open file (it may be unlinked) */
		in.fh = fh;
	}
	e = bfsCall(BFS_GETATTR, n->nodeid, &part, 1, &out, sizeof(out), &len);
	if (!e && len < sizeof(out))
		e = EIO;
	if (e)
		return e;
	setAttr(n, &out.attr);
	return 0;
}

/* A server handle for the node's file, opened on first use (flags: Linux O_RDONLY or O_RDWR). */
static int getHandle(BfsNode *n, bool write, uint64_t *fh)
{
	struct bfs_open_in in = { write ? 2u : 0u, 0 };
	struct bfs_open_out out;
	Part part = { &in, sizeof(in) };
	size_t len = 0;
	int e;

	IOLockLock(n->lock);
	*fh = write ? n->fhWrite : (n->fhRead ? n->fhRead : n->fhWrite);
	IOLockUnlock(n->lock);
	if (*fh)
		return 0;
	if (n->epoch != currentEpoch())
		return ESTALE;
	e = bfsCall(BFS_OPEN, n->nodeid, &part, 1, &out, sizeof(out), &len);
	if (!e && len < sizeof(out))
		e = EIO;
	if (e)
		return e;
	IOLockLock(n->lock);
	uint64_t *slot = write ? &n->fhWrite : &n->fhRead;
	uint64_t other = *slot;

	if (!other)
		*slot = out.fh;
	*fh = *slot;
	IOLockUnlock(n->lock);
	if (other) {                    /* another thread opened one meanwhile: release ours */
		struct bfs_release_in rel = { out.fh, 0, 0, 0 };
		Part rp = { &rel, sizeof(rel) };

		(void)bfsCall(BFS_RELEASE, n->nodeid, &rp, 1, NULL, 0, NULL);
	}
	return 0;
}

static void releaseHandles(BfsNode *n)
{
	uint64_t fhs[3];

	IOLockLock(n->lock);
	fhs[0] = n->fhRead;
	fhs[1] = n->fhWrite;
	fhs[2] = n->fhDir;
	n->fhRead = n->fhWrite = n->fhDir = 0;
	IOLockUnlock(n->lock);
	if (n->epoch != currentEpoch())
		return;
	for (int i = 0; i < 3; i++) {
		if (!fhs[i])
			continue;
		struct bfs_release_in rel = { fhs[i], 0, 0, 0 };
		Part rp = { &rel, sizeof(rel) };

		(void)bfsCall(i == 2 ? BFS_RELEASEDIR : BFS_RELEASE, n->nodeid, &rp, 1, NULL, 0, NULL);
	}
}

/* ---- vnode operations ---- */

static int lookupName(BfsNode *dn, const char *name, size_t namelen, struct bfs_entry_out *out, unsigned *epoch)
{
	char buf[BFS_NAME_MAX + 1];
	Part part = { buf, namelen + 1 };
	size_t len = 0;
	int e;

	if (namelen > BFS_NAME_MAX)
		return ENAMETOOLONG;
	if (dn->epoch != currentEpoch())
		return ESTALE;
	memcpy(buf, name, namelen);
	buf[namelen] = 0;
	e = bfsCall(BFS_LOOKUP, dn->nodeid, &part, 1, out, sizeof(*out), &len, epoch);
	return !e && len < sizeof(*out) ? EIO : e;
}

static int bfs_vnop_lookup(struct vnop_lookup_args *ap)
{
	vnode_t dvp = ap->a_dvp;
	struct componentname *cnp = ap->a_cnp;
	BfsNode *dn = nodeOf(dvp);
	struct bfs_entry_out out;
	unsigned epoch = 0;
	int e;

	*ap->a_vpp = NULLVP;
	if (cnp->cn_namelen == 1 && cnp->cn_nameptr[0] == '.') {
		vnode_get(dvp);
		*ap->a_vpp = dvp;
		return 0;
	}
	if (cnp->cn_flags & ISDOTDOT) {
		vnode_t pvp = vnode_getparent(dvp);

		if (!pvp)
			return ENOENT;
		*ap->a_vpp = pvp;
		return 0;
	}
	e = lookupName(dn, cnp->cn_nameptr, (size_t)cnp->cn_namelen, &out, &epoch);
	if (e == ENOENT && (cnp->cn_flags & ISLASTCN) &&
	    (cnp->cn_nameiop == CREATE || cnp->cn_nameiop == RENAME))
		return EJUSTRETURN;     /* the VFS will create it */
	if (e)
		return e;
	return bfsVget(dn->bm, dvp, &out, epoch, cnp, ap->a_vpp);
}

static int bfs_vnop_open(struct vnop_open_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);
	uint64_t fh;

	if (!vnode_isreg(vp))
		return 0;
	/* close-to-open: what Windows changed since the last open drops the cached pages */
	IOLockLock(n->lock);
	struct bfs_attr before = n->attr;
	IOLockUnlock(n->lock);
	int e = refreshAttr(n, true);

	if (e)
		return e;
	IOLockLock(n->lock);
	bool changed = n->attr.size != before.size || n->attr.mtime != before.mtime ||
	    n->attr.mtimensec != before.mtimensec;
	off_t size = (off_t)n->attr.size;
	IOLockUnlock(n->lock);
	if (changed) {
		(void)ubc_msync(vp, 0, ubc_getsize(vp), NULL, UBC_INVALIDATE);
		ubc_setsize(vp, size);
	}
	return getHandle(n, (ap->a_mode & FWRITE) != 0, &fh);
}

static int bfs_vnop_close(struct vnop_close_args *ap)
{
	vnode_t vp = ap->a_vp;

	/* the handles stay until the vnode is inactive (mmap may still need them); what was written via mmap goes now */
	if (vnode_isreg(vp) && (ap->a_fflag & FWRITE))
		(void)ubc_msync(vp, 0, ubc_getsize(vp), NULL, UBC_PUSHDIRTY | UBC_SYNC);
	return 0;
}

static void timespecOf(struct timespec *ts, uint64_t sec, uint32_t nsec)
{
	ts->tv_sec = (time_t)sec;
	ts->tv_nsec = (long)nsec;
}

static int bfs_vnop_getattr(struct vnop_getattr_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);
	struct vnode_attr *vap = ap->a_vap;
	struct bfs_attr a;
	struct timespec ts;
	int e = refreshAttr(n, false);

	if (e)
		return e;
	IOLockLock(n->lock);
	a = n->attr;
	IOLockUnlock(n->lock);
	VATTR_RETURN(vap, va_type, vtypeOf(a.mode));
	VATTR_RETURN(vap, va_mode, (mode_t)(a.mode & (S_IFMT | 07777)));
	VATTR_RETURN(vap, va_nlink, a.nlink);
	VATTR_RETURN(vap, va_uid, n->bm->uid);
	VATTR_RETURN(vap, va_gid, n->bm->gid);
	VATTR_RETURN(vap, va_fsid, vfs_statfs(n->bm->mp)->f_fsid.val[0]);
	VATTR_RETURN(vap, va_fileid, a.ino);
	VATTR_RETURN(vap, va_data_size, a.size);
	VATTR_RETURN(vap, va_total_size, a.size);
	VATTR_RETURN(vap, va_data_alloc, a.blocks * 512);
	VATTR_RETURN(vap, va_total_alloc, a.blocks * 512);
	VATTR_RETURN(vap, va_iosize, BFS_IOSIZE);
	VATTR_RETURN(vap, va_flags, 0);
	VATTR_RETURN(vap, va_rdev, 0);
	timespecOf(&ts, a.atime, a.atimensec);
	VATTR_RETURN(vap, va_access_time, ts);
	timespecOf(&ts, a.mtime, a.mtimensec);
	VATTR_RETURN(vap, va_modify_time, ts);
	VATTR_RETURN(vap, va_create_time, ts);      /* FUSE 7.31 carries no birth time */
	timespecOf(&ts, a.ctime, a.ctimensec);
	VATTR_RETURN(vap, va_change_time, ts);
	return 0;
}

static int bfs_vnop_setattr(struct vnop_setattr_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);
	struct vnode_attr *vap = ap->a_vap;
	struct bfs_setattr_in in = {};
	struct bfs_attr_out out;
	Part part = { &in, sizeof(in) };
	size_t len = 0;
	int e;

	if (n->bm->readonly)
		return EROFS;
	if (VATTR_IS_ACTIVE(vap, va_data_size)) {
		in.valid |= BFS_FATTR_SIZE;
		in.size = vap->va_data_size;
		IOLockLock(n->lock);
		if (n->fhWrite) {
			in.valid |= BFS_FATTR_FH;
			in.fh = n->fhWrite;
		}
		IOLockUnlock(n->lock);
		VATTR_SET_SUPPORTED(vap, va_data_size);
	}
	if (VATTR_IS_ACTIVE(vap, va_mode)) {
		in.valid |= BFS_FATTR_MODE;
		in.mode = vap->va_mode & 07777;
		VATTR_SET_SUPPORTED(vap, va_mode);
	}
	if (VATTR_IS_ACTIVE(vap, va_access_time)) {
		in.valid |= BFS_FATTR_ATIME;
		in.atime = (uint64_t)vap->va_access_time.tv_sec;
		in.atimensec = (uint32_t)vap->va_access_time.tv_nsec;
		VATTR_SET_SUPPORTED(vap, va_access_time);
	}
	if (VATTR_IS_ACTIVE(vap, va_modify_time)) {
		in.valid |= BFS_FATTR_MTIME;
		in.mtime = (uint64_t)vap->va_modify_time.tv_sec;
		in.mtimensec = (uint32_t)vap->va_modify_time.tv_nsec;
		VATTR_SET_SUPPORTED(vap, va_modify_time);
	}
	/* owners and flags: every file is the mounting user's, Windows has no BSD flags; taken and ignored */
	VATTR_SET_SUPPORTED(vap, va_uid);
	VATTR_SET_SUPPORTED(vap, va_gid);
	VATTR_SET_SUPPORTED(vap, va_flags);
	VATTR_SET_SUPPORTED(vap, va_create_time);
	VATTR_SET_SUPPORTED(vap, va_change_time);
	VATTR_SET_SUPPORTED(vap, va_backup_time);
	if (!in.valid)
		return 0;
	if (n->epoch != currentEpoch())
		return ESTALE;
	if (in.valid & BFS_FATTR_SIZE)
		(void)ubc_msync(vp, 0, ubc_getsize(vp), NULL, UBC_PUSHDIRTY | UBC_SYNC);
	e = bfsCall(BFS_SETATTR, n->nodeid, &part, 1, &out, sizeof(out), &len);
	if (!e && len < sizeof(out))
		e = EIO;
	if (e)
		return e;
	setAttr(n, &out.attr);
	if (in.valid & BFS_FATTR_SIZE)
		ubc_setsize(vp, (off_t)out.attr.size);
	return 0;
}

static int bfs_vnop_read(struct vnop_read_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);
	uio_t uio = ap->a_uio;
	uint64_t fh;
	uint8_t *buf;
	int e;

	if (vnode_isdir(vp))
		return EISDIR;
	if (!vnode_isreg(vp))
		return EPERM;
	if (uio_offset(uio) < 0)
		return EINVAL;
	if (uio_resid(uio) == 0)
		return 0;
	if ((e = getHandle(n, false, &fh)))
		return e;
	/* what mmap wrote is on the server before this reads it */
	(void)ubc_msync(vp, 0, ubc_getsize(vp), NULL, UBC_PUSHDIRTY | UBC_SYNC);
	buf = static_cast<uint8_t *>(IOMallocData(BFS_MAX_IO));
	if (!buf)
		return ENOMEM;
	while (uio_resid(uio) > 0) {
		struct bfs_read_in in = {};
		Part part = { &in, sizeof(in) };
		size_t got = 0;

		in.fh = fh;
		in.offset = (uint64_t)uio_offset(uio);
		in.size = (uint32_t)MIN((user_ssize_t)BFS_MAX_IO, uio_resid(uio));
		if ((e = bfsCall(BFS_READ, n->nodeid, &part, 1, buf, BFS_MAX_IO, &got)))
			break;
		if (got == 0)
			break;          /* end of file */
		if ((e = uiomove((const char *)buf, (int)got, uio)))
			break;
		if (got < in.size)
			break;
	}
	IOFreeData(buf, BFS_MAX_IO);
	return e;
}

static int bfs_vnop_write(struct vnop_write_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);
	uio_t uio = ap->a_uio;
	uint64_t fh;
	uint8_t *buf;
	off_t start, end;
	int e;

	if (!vnode_isreg(vp))
		return vnode_isdir(vp) ? EISDIR : EPERM;
	if (n->bm->readonly)
		return EROFS;
	if ((e = getHandle(n, true, &fh)))
		return e;
	if (ap->a_ioflag & IO_APPEND) {
		if ((e = refreshAttr(n, true)))
			return e;
		IOLockLock(n->lock);
		uio_setoffset(uio, (off_t)n->attr.size);
		IOLockUnlock(n->lock);
	}
	if (uio_offset(uio) < 0)
		return EINVAL;
	start = uio_offset(uio);
	/* mmap's dirty pages first, so that the server has them before this write lands over them */
	(void)ubc_msync(vp, 0, ubc_getsize(vp), NULL, UBC_PUSHDIRTY | UBC_SYNC);
	buf = static_cast<uint8_t *>(IOMallocData(BFS_MAX_IO));
	if (!buf)
		return ENOMEM;
	while (uio_resid(uio) > 0) {
		struct bfs_write_in in = {};
		struct bfs_write_out out = {};
		size_t chunk = (size_t)MIN((user_ssize_t)BFS_MAX_IO, uio_resid(uio)), len = 0;

		in.fh = fh;
		in.offset = (uint64_t)uio_offset(uio);
		in.size = (uint32_t)chunk;
		if ((e = uiomove((const char *)buf, (int)chunk, uio)))
			break;
		Part parts[2] = { { &in, sizeof(in) }, { buf, chunk } };

		if ((e = bfsCall(BFS_WRITE, n->nodeid, parts, 2, &out, sizeof(out), &len)))
			break;
		if (len < sizeof(out) || out.size != chunk) {
			e = EIO;        /* drvfs writes all of it or fails */
			break;
		}
	}
	IOFreeData(buf, BFS_MAX_IO);
	end = uio_offset(uio);
	if (end > start) {
		IOLockLock(n->lock);
		if ((uint64_t)end > n->attr.size)
			n->attr.size = (uint64_t)end;
		n->attrExpires = 0;     /* the times changed on the server */
		off_t size = (off_t)n->attr.size;
		IOLockUnlock(n->lock);
		if (size > ubc_getsize(vp))
			ubc_setsize(vp, size);
		(void)ubc_msync(vp, start & ~(off_t)PAGE_MASK, round_page_64(end), NULL, UBC_INVALIDATE);
	}
	return e;
}

static int bfs_vnop_fsync(struct vnop_fsync_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);

	if (!vnode_isreg(vp))
		return 0;
	(void)ubc_msync(vp, 0, ubc_getsize(vp), NULL, UBC_PUSHDIRTY | UBC_SYNC);
	IOLockLock(n->lock);
	uint64_t fh = n->fhWrite;
	IOLockUnlock(n->lock);
	if (!fh || n->epoch != currentEpoch())
		return 0;
	struct bfs_fsync_in in = { fh, 0, 0 };
	Part part = { &in, sizeof(in) };

	return bfsCall(BFS_FSYNC, n->nodeid, &part, 1, NULL, 0, NULL);
}

static int bfs_vnop_mmap(struct vnop_mmap_args *ap)
{
	BfsNode *n = nodeOf(ap->a_vp);
	uint64_t fh;

	if (!vnode_isreg(ap->a_vp))
		return ENODEV;
	/* pagein and pageout use these handles, also after the file is closed */
	if ((ap->a_fflags & PROT_WRITE) && !n->bm->readonly)
		return getHandle(n, true, &fh);
	return getHandle(n, false, &fh);
}

static int bfs_vnop_mnomap(struct vnop_mnomap_args *ap)
{
	if (vnode_isreg(ap->a_vp))
		(void)ubc_msync(ap->a_vp, 0, ubc_getsize(ap->a_vp), NULL, UBC_PUSHDIRTY | UBC_SYNC);
	return 0;
}

static int bfs_vnop_pagein(struct vnop_pagein_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);
	upl_t pl = ap->a_pl;
	vm_offset_t kaddr = 0;
	size_t size = ap->a_size, done = 0;
	off_t fsize = ubc_getsize(vp);
	uint64_t fh = 0;
	int e = 0;

	if (!pl)
		return EINVAL;
	if (ap->a_f_offset < 0 || ap->a_f_offset >= fsize)
		e = EFAULT;
	else if ((e = getHandle(n, false, &fh)) == 0 && ubc_upl_map(pl, &kaddr) != KERN_SUCCESS)
		e = ENOMEM;
	if (!e) {
		uint8_t *dst = (uint8_t *)kaddr + ap->a_pl_offset;
		size_t want = (size_t)MIN((off_t)size, fsize - ap->a_f_offset);

		while (done < want) {
			struct bfs_read_in in = {};
			Part part = { &in, sizeof(in) };
			size_t got = 0;

			in.fh = fh;
			in.offset = (uint64_t)ap->a_f_offset + done;
			in.size = (uint32_t)MIN(want - done, (size_t)BFS_MAX_IO);
			if ((e = bfsCall(BFS_READ, n->nodeid, &part, 1, dst + done, in.size, &got)))
				break;
			if (got == 0)
				break;
			done += got;
		}
		if (!e && done < size)
			bzero(dst + done, size - done);         /* past the end of the file */
		ubc_upl_unmap(pl);
	}
	if (!(ap->a_flags & UPL_NOCOMMIT)) {
		if (e)
			ubc_upl_abort_range(pl, ap->a_pl_offset, (upl_size_t)size, UPL_ABORT_ERROR | UPL_ABORT_FREE_ON_EMPTY);
		else
			ubc_upl_commit_range(pl, ap->a_pl_offset, (upl_size_t)size,
			    UPL_COMMIT_CLEAR_DIRTY | UPL_COMMIT_FREE_ON_EMPTY);
	}
	return e;
}

static int bfs_vnop_pageout(struct vnop_pageout_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);
	upl_t pl = ap->a_pl;
	vm_offset_t kaddr = 0;
	size_t size = ap->a_size, done = 0;
	off_t fsize = ubc_getsize(vp);
	uint64_t fh = 0;
	int e = 0;

	if (!pl)
		return EINVAL;
	if (n->bm->readonly)
		e = EROFS;
	else if (ap->a_f_offset < 0 || ap->a_f_offset >= fsize)
		e = 0;                  /* nothing of the file there: nothing to write */
	else if ((e = getHandle(n, true, &fh)) == 0 && ubc_upl_map(pl, &kaddr) != KERN_SUCCESS)
		e = ENOMEM;
	if (!e && kaddr) {
		const uint8_t *src = (const uint8_t *)kaddr + ap->a_pl_offset;
		size_t want = (size_t)MIN((off_t)size, fsize - ap->a_f_offset);   /* not past the end */

		while (done < want) {
			struct bfs_write_in in = {};
			struct bfs_write_out out = {};
			size_t chunk = MIN(want - done, (size_t)BFS_MAX_IO), len = 0;

			in.fh = fh;
			in.offset = (uint64_t)ap->a_f_offset + done;
			in.size = (uint32_t)chunk;
			Part parts[2] = { { &in, sizeof(in) }, { src + done, chunk } };

			if ((e = bfsCall(BFS_WRITE, n->nodeid, parts, 2, &out, sizeof(out), &len)))
				break;
			if (len < sizeof(out) || out.size != chunk) {
				e = EIO;
				break;
			}
			done += chunk;
		}
		ubc_upl_unmap(pl);
		IOLockLock(n->lock);
		n->attrExpires = 0;
		IOLockUnlock(n->lock);
	}
	if (!(ap->a_flags & UPL_NOCOMMIT)) {
		if (e)
			ubc_upl_abort_range(pl, ap->a_pl_offset, (upl_size_t)size, UPL_ABORT_FREE_ON_EMPTY);
		else
			ubc_upl_commit_range(pl, ap->a_pl_offset, (upl_size_t)size,
			    UPL_COMMIT_CLEAR_DIRTY | UPL_COMMIT_FREE_ON_EMPTY);
	}
	return e;
}

/* CREATE, MKDIR, SYMLINK, LINK: the new entry's vnode */
static int newEntry(vnode_t dvp, struct componentname *cnp, uint32_t opcode, const Part *parts, int nparts,
    vnode_t *vpp, uint64_t *fh)
{
	BfsNode *dn = nodeOf(dvp);
	struct {
		struct bfs_entry_out entry;
		struct bfs_open_out open;
	} out;
	size_t len = 0;
	unsigned epoch = 0;
	int e;

	if (dn->bm->readonly)
		return EROFS;
	if (dn->epoch != currentEpoch())
		return ESTALE;
	e = bfsCall(opcode, dn->nodeid, parts, nparts, &out, sizeof(out), &len, &epoch);
	if (!e && len < sizeof(out.entry) + (fh ? sizeof(out.open) : 0))
		e = EIO;
	if (e)
		return e;
	e = bfsVget(dn->bm, dvp, &out.entry, epoch, cnp, vpp);
	if (e)
		return e;
	if (fh) {
		BfsNode *n = nodeOf(*vpp);

		IOLockLock(n->lock);
		if (!n->fhWrite) {
			n->fhWrite = out.open.fh;
			out.open.fh = 0;
		}
		IOLockUnlock(n->lock);
		if (out.open.fh) {
			struct bfs_release_in rel = { out.open.fh, 0, 0, 0 };
			Part rp = { &rel, sizeof(rel) };

			(void)bfsCall(BFS_RELEASE, n->nodeid, &rp, 1, NULL, 0, NULL);
		}
	}
	return 0;
}

static int bfs_vnop_create(struct vnop_create_args *ap)
{
	struct componentname *cnp = ap->a_cnp;
	struct bfs_create_in in = {};
	char name[BFS_NAME_MAX + 1];
	uint64_t fh = 0;

	if ((size_t)cnp->cn_namelen > BFS_NAME_MAX)
		return ENAMETOOLONG;
	if (VATTR_IS_ACTIVE(ap->a_vap, va_type) && ap->a_vap->va_type != VREG)
		return ENOTSUP;         /* no FIFOs, sockets or devices on a Windows drive */
	in.flags = 2 | 0200;            /* O_RDWR | O_EXCL: the VFS asks only for a name that is not there */
	in.mode = VATTR_IS_ACTIVE(ap->a_vap, va_mode) ? (ap->a_vap->va_mode & 07777) : 0644;
	memcpy(name, cnp->cn_nameptr, (size_t)cnp->cn_namelen);
	name[cnp->cn_namelen] = 0;
	Part parts[2] = { { &in, sizeof(in) }, { name, (size_t)cnp->cn_namelen + 1 } };

	return newEntry(ap->a_dvp, cnp, BFS_CREATE, parts, 2, ap->a_vpp, &fh);
}

static int bfs_vnop_mkdir(struct vnop_mkdir_args *ap)
{
	struct componentname *cnp = ap->a_cnp;
	struct bfs_mkdir_in in = {};
	char name[BFS_NAME_MAX + 1];

	if ((size_t)cnp->cn_namelen > BFS_NAME_MAX)
		return ENAMETOOLONG;
	in.mode = VATTR_IS_ACTIVE(ap->a_vap, va_mode) ? (ap->a_vap->va_mode & 07777) : 0755;
	memcpy(name, cnp->cn_nameptr, (size_t)cnp->cn_namelen);
	name[cnp->cn_namelen] = 0;
	Part parts[2] = { { &in, sizeof(in) }, { name, (size_t)cnp->cn_namelen + 1 } };

	return newEntry(ap->a_dvp, cnp, BFS_MKDIR, parts, 2, ap->a_vpp, NULL);
}

/* An absolute link target under the mount point becomes the drive's Linux path, and back (ADR 0010). */
static void translateTarget(BfsMount *bm, const char *in, char *out, size_t size, bool toLinux)
{
	const char *from = toLinux ? bm->mntOn : bm->linuxRoot, *to = toLinux ? bm->linuxRoot : bm->mntOn;
	size_t fl = strlen(from);

	if (fl && in[0] == '/' && !strncmp(in, from, fl) && (in[fl] == '/' || in[fl] == 0))
		snprintf(out, size, "%s%s", to, in + fl);
	else
		strlcpy(out, in, size);
}

static int bfs_vnop_symlink(struct vnop_symlink_args *ap)
{
	struct componentname *cnp = ap->a_cnp;
	BfsNode *dn = nodeOf(ap->a_dvp);
	char name[BFS_NAME_MAX + 1];
	char *target;
	int e;

	if ((size_t)cnp->cn_namelen > BFS_NAME_MAX)
		return ENAMETOOLONG;
	target = static_cast<char *>(IOMallocData(MAXPATHLEN));
	if (!target)
		return ENOMEM;
	translateTarget(dn->bm, ap->a_target, target, MAXPATHLEN, true);
	memcpy(name, cnp->cn_nameptr, (size_t)cnp->cn_namelen);
	name[cnp->cn_namelen] = 0;
	Part parts[2] = { { name, (size_t)cnp->cn_namelen + 1 }, { target, strlen(target) + 1 } };

	e = newEntry(ap->a_dvp, cnp, BFS_SYMLINK, parts, 2, ap->a_vpp, NULL);
	IOFreeData(target, MAXPATHLEN);
	return e;
}

static int bfs_vnop_link(struct vnop_link_args *ap)
{
	struct componentname *cnp = ap->a_cnp;
	BfsNode *n = nodeOf(ap->a_vp);
	struct bfs_link_in in = { n->nodeid };
	char name[BFS_NAME_MAX + 1];
	vnode_t vp = NULLVP;
	int e;

	if ((size_t)cnp->cn_namelen > BFS_NAME_MAX)
		return ENAMETOOLONG;
	if (vnode_mount(ap->a_vp) != vnode_mount(ap->a_tdvp))
		return EXDEV;
	memcpy(name, cnp->cn_nameptr, (size_t)cnp->cn_namelen);
	name[cnp->cn_namelen] = 0;
	Part parts[2] = { { &in, sizeof(in) }, { name, (size_t)cnp->cn_namelen + 1 } };

	e = newEntry(ap->a_tdvp, cnp, BFS_LINK, parts, 2, &vp, NULL);
	if (!e) {
		IOLockLock(n->lock);
		n->attrExpires = 0;     /* its link count changed */
		IOLockUnlock(n->lock);
		vnode_put(vp);
	}
	return e;
}

static int bfs_vnop_readlink(struct vnop_readlink_args *ap)
{
	BfsNode *n = nodeOf(ap->a_vp);
	char *raw, *out;
	size_t len = 0;
	int e;

	if (n->epoch != currentEpoch())
		return ESTALE;
	raw = static_cast<char *>(IOMallocData(2 * MAXPATHLEN));
	if (!raw)
		return ENOMEM;
	out = raw + MAXPATHLEN;
	e = bfsCall(BFS_READLINK, n->nodeid, NULL, 0, raw, MAXPATHLEN - 1, &len);
	if (!e) {
		raw[len] = 0;
		translateTarget(n->bm, raw, out, MAXPATHLEN, false);
		e = uiomove(out, (int)MIN(strlen(out), (size_t)uio_resid(ap->a_uio)), ap->a_uio);
	}
	IOFreeData(raw, 2 * MAXPATHLEN);
	return e;
}

static void markGone(vnode_t vp)
{
	BfsNode *n = nodeOf(vp);

	n->gone = true;
	cache_purge(vp);
}

static int removeName(vnode_t dvp, vnode_t vp, struct componentname *cnp, uint32_t opcode)
{
	BfsNode *dn = nodeOf(dvp);
	char name[BFS_NAME_MAX + 1];
	Part part = { name, (size_t)cnp->cn_namelen + 1 };
	int e;

	if (dn->bm->readonly)
		return EROFS;
	if ((size_t)cnp->cn_namelen > BFS_NAME_MAX)
		return ENAMETOOLONG;
	if (dn->epoch != currentEpoch())
		return ESTALE;
	memcpy(name, cnp->cn_nameptr, (size_t)cnp->cn_namelen);
	name[cnp->cn_namelen] = 0;
	if (opcode == BFS_UNLINK && vnode_isreg(vp))
		(void)ubc_msync(vp, 0, ubc_getsize(vp), NULL, UBC_PUSHDIRTY | UBC_SYNC);
	e = bfsCall(opcode, dn->nodeid, &part, 1, NULL, 0, NULL);
	if (!e) {
		markGone(vp);
		IOLockLock(dn->lock);
		dn->attrExpires = 0;
		IOLockUnlock(dn->lock);
	}
	return e;
}

static int bfs_vnop_remove(struct vnop_remove_args *ap)
{
	return removeName(ap->a_dvp, ap->a_vp, ap->a_cnp, BFS_UNLINK);
}

static int bfs_vnop_rmdir(struct vnop_rmdir_args *ap)
{
	return removeName(ap->a_dvp, ap->a_vp, ap->a_cnp, BFS_RMDIR);
}

static int bfs_vnop_rename(struct vnop_rename_args *ap)
{
	BfsNode *fdn = nodeOf(ap->a_fdvp), *tdn = nodeOf(ap->a_tdvp);
	struct componentname *fcnp = ap->a_fcnp, *tcnp = ap->a_tcnp;
	struct bfs_rename2_in in = { tdn->nodeid, 0, 0 };
	char from[BFS_NAME_MAX + 1], to[BFS_NAME_MAX + 1];
	int e;

	if (fdn->bm->readonly)
		return EROFS;
	if (vnode_mount(ap->a_fdvp) != vnode_mount(ap->a_tdvp))
		return EXDEV;
	if ((size_t)fcnp->cn_namelen > BFS_NAME_MAX || (size_t)tcnp->cn_namelen > BFS_NAME_MAX)
		return ENAMETOOLONG;
	if (fdn->epoch != currentEpoch() || tdn->epoch != fdn->epoch)
		return ESTALE;
	memcpy(from, fcnp->cn_nameptr, (size_t)fcnp->cn_namelen);
	from[fcnp->cn_namelen] = 0;
	memcpy(to, tcnp->cn_nameptr, (size_t)tcnp->cn_namelen);
	to[tcnp->cn_namelen] = 0;
	Part parts[3] = { { &in, sizeof(in) }, { from, strlen(from) + 1 }, { to, strlen(to) + 1 } };

	e = bfsCall(BFS_RENAME2, fdn->nodeid, parts, 3, NULL, 0, NULL);
	if (e)
		return e;
	if (ap->a_tvp && ap->a_tvp != ap->a_fvp)
		markGone(ap->a_tvp);
	cache_purge(ap->a_fvp);
	vnode_update_identity(ap->a_fvp, ap->a_tdvp, tcnp->cn_nameptr, tcnp->cn_namelen, tcnp->cn_hash,
	    VNODE_UPDATE_PARENT | VNODE_UPDATE_NAME);
	IOLockLock(fdn->lock);
	fdn->attrExpires = 0;
	IOLockUnlock(fdn->lock);
	IOLockLock(tdn->lock);
	tdn->attrExpires = 0;
	IOLockUnlock(tdn->lock);
	return 0;
}

/* Directory entries: "." and ".." at cookies 0 and 1, then the server's entries from cookie 2 (cookie = index + 2). */
static int putDirent(uio_t uio, bool extended, uint64_t ino, uint8_t type, const char *name, size_t namelen,
    uint64_t nextCookie, bool *full)
{
	union {
		struct dirent d;
		struct direntry x;
	} u;
	size_t reclen;

	bzero(&u, sizeof(u));
	if (extended) {
		if (namelen >= sizeof(u.x.d_name))
			return 0;
		reclen = (offsetof(struct direntry, d_name) + namelen + 1 + 7) & ~(size_t)7;
		u.x.d_ino = ino;
		u.x.d_seekoff = nextCookie;
		u.x.d_reclen = (uint16_t)reclen;
		u.x.d_namlen = (uint16_t)namelen;
		u.x.d_type = type;
		memcpy(u.x.d_name, name, namelen);
	} else {
		if (namelen > MAXNAMLEN)
			return 0;
		reclen = (offsetof(struct dirent, d_name) + namelen + 1 + 3) & ~(size_t)3;
		u.d.d_ino = (ino_t)ino;
		u.d.d_reclen = (uint16_t)reclen;
		u.d.d_type = type;
		u.d.d_namlen = (uint8_t)namelen;
		memcpy(u.d.d_name, name, namelen);
	}
	if ((size_t)uio_resid(uio) < reclen) {
		*full = true;
		return 0;
	}
	int e = uiomove((const char *)&u, (int)reclen, uio);

	if (!e)
		uio_setoffset(uio, (off_t)nextCookie);
	return e;
}

static int bfs_vnop_readdir(struct vnop_readdir_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);
	uio_t uio = ap->a_uio;
	bool extended = (ap->a_flags & VNODE_READDIR_EXTENDED) != 0, full = false, restart;
	uint64_t cookie = (uint64_t)uio_offset(uio), fh;
	uint8_t *buf = NULL;
	int e = 0, count = 0;

	if (!vnode_isdir(vp))
		return ENOTDIR;
	if (ap->a_eofflag)
		*ap->a_eofflag = 0;
	if (n->epoch != currentEpoch())
		return ESTALE;
	if (cookie == 0 && !(e = putDirent(uio, extended, n->attr.ino, DT_DIR, ".", 1, 1, &full)) && !full)
		count++, cookie = 1;
	if (!e && !full && cookie == 1) {
		vnode_t pvp = vnode_getparent(vp);
		uint64_t pino = pvp ? nodeOf(pvp)->attr.ino : n->attr.ino;

		if (pvp)
			vnode_put(pvp);
		if (!(e = putDirent(uio, extended, pino, DT_DIR, "..", 2, 2, &full)) && !full)
			count++, cookie = 2;
	}
	if (e || full)
		goto out;
	/* the server's listing: one snapshot per pass from the start, reopened when a listing starts over */
	IOLockLock(n->lock);
	fh = n->fhDir;
	restart = !fh || cookie == 2;
	if (restart)
		n->fhDir = 0;
	IOLockUnlock(n->lock);
	if (restart) {
		struct bfs_open_in oin = {};
		struct bfs_open_out oout;
		Part op = { &oin, sizeof(oin) };
		size_t len = 0;

		if (fh) {
			struct bfs_release_in rel = { fh, 0, 0, 0 };
			Part rp = { &rel, sizeof(rel) };

			(void)bfsCall(BFS_RELEASEDIR, n->nodeid, &rp, 1, NULL, 0, NULL);
		}
		if ((e = bfsCall(BFS_OPENDIR, n->nodeid, &op, 1, &oout, sizeof(oout), &len)))
			goto out;
		if (len < sizeof(oout)) {
			e = EIO;
			goto out;
		}
		fh = oout.fh;
		IOLockLock(n->lock);
		n->fhDir = fh;
		IOLockUnlock(n->lock);
	}
	buf = static_cast<uint8_t *>(IOMallocData(65536));
	if (!buf) {
		e = ENOMEM;
		goto out;
	}
	while (!full) {
		struct bfs_read_in in = {};
		Part part = { &in, sizeof(in) };
		size_t got = 0, p = 0;

		in.fh = fh;
		in.offset = cookie - 2;
		in.size = 65536;
		if ((e = bfsCall(BFS_READDIR, n->nodeid, &part, 1, buf, 65536, &got)))
			break;
		if (got == 0) {
			if (ap->a_eofflag)
				*ap->a_eofflag = 1;
			break;
		}
		while (p + sizeof(struct bfs_dirent) <= got) {
			struct bfs_dirent *de = (struct bfs_dirent *)(buf + p);
			size_t rec = BFS_ALIGN(sizeof(*de) + de->namelen);

			if (p + rec > got || de->namelen == 0)
				break;
			e = putDirent(uio, extended, de->ino, (uint8_t)de->type, (const char *)(de + 1), de->namelen,
			    de->off + 2, &full);
			if (e || full)
				break;
			count++;
			cookie = de->off + 2;
			p += rec;
		}
		if (e)
			break;
	}
	IOFreeData(buf, 65536);
out:
	if (ap->a_numdirent)
		*ap->a_numdirent = count;
	return e;
}

static int bfs_vnop_access(struct vnop_access_args *ap)
{
	if ((ap->a_action & (KAUTH_VNODE_WRITE_DATA | KAUTH_VNODE_ADD_FILE | KAUTH_VNODE_DELETE |
	    KAUTH_VNODE_ADD_SUBDIRECTORY | KAUTH_VNODE_APPEND_DATA)) && nodeOf(ap->a_vp)->bm->readonly)
		return EROFS;
	return 0;               /* Windows decides when the operation is made */
}

static int bfs_vnop_pathconf(struct vnop_pathconf_args *ap)
{
	switch (ap->a_name) {
	case _PC_LINK_MAX: *ap->a_retval = 1024; return 0;
	case _PC_NAME_MAX: *ap->a_retval = BFS_NAME_MAX; return 0;
	case _PC_PATH_MAX: *ap->a_retval = MAXPATHLEN; return 0;
	case _PC_PIPE_BUF: *ap->a_retval = PIPE_BUF; return 0;
	case _PC_CHOWN_RESTRICTED: *ap->a_retval = 200112; return 0;
	case _PC_NO_TRUNC: *ap->a_retval = 200112; return 0;
	case _PC_CASE_SENSITIVE: *ap->a_retval = 0; return 0;
	case _PC_CASE_PRESERVING: *ap->a_retval = 1; return 0;
	case _PC_FILESIZEBITS: *ap->a_retval = 64; return 0;
	default: return EINVAL;
	}
}

static int bfs_vnop_inactive(struct vnop_inactive_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);

	if (vnode_isreg(vp))
		(void)ubc_msync(vp, 0, ubc_getsize(vp), NULL, UBC_PUSHDIRTY | UBC_SYNC);
	releaseHandles(n);
	if (n->gone || n->epoch != currentEpoch())
		vnode_recycle(vp);
	return 0;
}

static int bfs_vnop_reclaim(struct vnop_reclaim_args *ap)
{
	vnode_t vp = ap->a_vp;
	BfsNode *n = nodeOf(vp);
	BfsMount *bm = n->bm;
	BfsNode **pp;

	releaseHandles(n);
	IOLockLock(bm->lock);
	for (pp = &bm->nodes[n->nodeid % 256]; *pp && *pp != n; pp = &(*pp)->next)
		;
	if (*pp)
		*pp = n->next;
	uint64_t count = n->nlookup;
	IOLockUnlock(bm->lock);
	if (count)
		bfsForget(n->nodeid, count, n->epoch);
	vnode_clearfsnode(vp);
	IOLockFree(n->lock);
	IOFree(n, sizeof(*n));
	return 0;
}

/* through void (*)(void): vnode operations of every signature share one table type */
#define VOP(name, fn) { &name, reinterpret_cast<int (*)(void *)>(reinterpret_cast<void (*)(void)>(fn)) }

/* every other operation, extended attributes included (XNU then keeps them in "._" files): what vn_default_error
 * answers (the SDK declares it without C linkage, so a C++ kext cannot name it) */
static int bfs_vnop_default(void *)
{
	return ENOTSUP;
}

static struct vnodeopv_entry_desc bfs_vnop_entries[] = {
	VOP(vnop_default_desc, bfs_vnop_default),
	VOP(vnop_lookup_desc, bfs_vnop_lookup),
	VOP(vnop_create_desc, bfs_vnop_create),
	VOP(vnop_open_desc, bfs_vnop_open),
	VOP(vnop_close_desc, bfs_vnop_close),
	VOP(vnop_access_desc, bfs_vnop_access),
	VOP(vnop_getattr_desc, bfs_vnop_getattr),
	VOP(vnop_setattr_desc, bfs_vnop_setattr),
	VOP(vnop_read_desc, bfs_vnop_read),
	VOP(vnop_write_desc, bfs_vnop_write),
	VOP(vnop_fsync_desc, bfs_vnop_fsync),
	VOP(vnop_remove_desc, bfs_vnop_remove),
	VOP(vnop_link_desc, bfs_vnop_link),
	VOP(vnop_rename_desc, bfs_vnop_rename),
	VOP(vnop_mkdir_desc, bfs_vnop_mkdir),
	VOP(vnop_rmdir_desc, bfs_vnop_rmdir),
	VOP(vnop_symlink_desc, bfs_vnop_symlink),
	VOP(vnop_readdir_desc, bfs_vnop_readdir),
	VOP(vnop_readlink_desc, bfs_vnop_readlink),
	VOP(vnop_inactive_desc, bfs_vnop_inactive),
	VOP(vnop_reclaim_desc, bfs_vnop_reclaim),
	VOP(vnop_pathconf_desc, bfs_vnop_pathconf),
	VOP(vnop_mmap_desc, bfs_vnop_mmap),
	VOP(vnop_mnomap_desc, bfs_vnop_mnomap),
	VOP(vnop_pagein_desc, bfs_vnop_pagein),
	VOP(vnop_pageout_desc, bfs_vnop_pageout),
	{ NULL, NULL },
};
#undef VOP

static struct vnodeopv_desc bfs_vnodeop_opv_desc = { &bfs_vnop_p, bfs_vnop_entries };
static struct vnodeopv_desc *bfs_vnodeop_opv_descs[] = { &bfs_vnodeop_opv_desc, NULL };

/* ---- VFS operations ---- */

static int attachDrive(BfsMount *bm, struct bfs_attach_out *out, unsigned *epoch)
{
	char name[BFS_DRIVE_MAX];
	Part part = { name, strlen(bm->drive) + 1 };
	size_t len = 0;
	int e;

	strlcpy(name, bm->drive, sizeof(name));
	e = bfsCall(BFS_ATTACH, 0, &part, 1, out, sizeof(*out), &len, epoch);
	return !e && len < sizeof(*out) ? EIO : e;
}

static int bfs_vfs_mount(mount_t mp, vnode_t devvp, user_addr_t data, vfs_context_t ctx)
{
	struct bfs_mount_args args;
	struct bfs_attach_out at;
	BfsMount *bm;
	unsigned epoch = 0;
	int e;

	if (vfs_isupdate(mp))
		return ENOTSUP;
	if (!gT.hostCall)
		return ENXIO;
	if ((e = copyin(data, &args, sizeof(args))))
		return e;
	args.drive[sizeof(args.drive) - 1] = 0;
	if (args.version != BFS_MOUNT_VERSION || !args.drive[0])
		return EINVAL;
	bm = static_cast<BfsMount *>(IOMallocZero(sizeof(*bm)));
	if (!bm)
		return ENOMEM;
	bm->mp = mp;
	strlcpy(bm->drive, args.drive, sizeof(bm->drive));
	bm->uid = args.uid;
	bm->gid = args.gid;
	bm->lock = IOLockAlloc();
	if ((e = attachDrive(bm, &at, &epoch))) {
		IOLockFree(bm->lock);
		IOFree(bm, sizeof(*bm));
		return e;               /* ENXIO while the server is not there: the helper tries again */
	}
	bm->root = at.root;
	bm->rootAttr = at.attr;
	bm->epoch = epoch;
	bm->readonly = (at.flags & BFS_ATTACH_READONLY) || vfs_isrdonly(mp);
	strlcpy(bm->linuxRoot, at.linux_root, sizeof(bm->linuxRoot));
	vfs_setfsprivate(mp, bm);
	vfs_getnewfsid(mp);
	vfs_setflags(mp, MNT_NOSUID | MNT_NODEV | MNT_IGNORE_OWNERSHIP | (bm->readonly ? MNT_RDONLY : 0));
	vfs_setlocklocal(mp);
	struct vfsstatfs *sf = vfs_statfs(mp);

	snprintf(sf->f_mntfromname, sizeof(sf->f_mntfromname), "beringia:%s", bm->drive);
	strlcpy(bm->mntOn, sf->f_mntonname, sizeof(bm->mntOn));
	IOLog("BeringiaFS: drive %s (%s on Linux) at %s%s\n", bm->drive, bm->linuxRoot, bm->mntOn,
	    bm->readonly ? ", read-only" : "");
	return 0;
}

static int bfs_vfs_start(mount_t, int, vfs_context_t)
{
	return 0;
}

static int bfs_vfs_unmount(mount_t mp, int mntflags, vfs_context_t)
{
	BfsMount *bm = bmOf(mp);
	int e = vflush(mp, NULLVP, (mntflags & MNT_FORCE) ? FORCECLOSE : 0);

	if (e)
		return e;
	IOLog("BeringiaFS: drive %s unmounted from %s\n", bm->drive, bm->mntOn);
	vfs_setfsprivate(mp, NULL);
	IOLockFree(bm->lock);
	IOFree(bm, sizeof(*bm));
	return 0;
}

static int bfs_vfs_root(mount_t mp, vnode_t *vpp, vfs_context_t)
{
	BfsMount *bm = bmOf(mp);
	struct bfs_entry_out e = {};
	struct bfs_attach_out at;
	unsigned epoch = currentEpoch();
	int err;

	if (bm->epoch != epoch) {
		/* the server restarted: attach again (every other node of the old server is stale) */
		if ((err = attachDrive(bm, &at, &epoch)))
			return err;
		bm->root = at.root;
		bm->rootAttr = at.attr;
		bm->epoch = epoch;
		e.attr = at.attr;
	} else {
		e.attr = bm->rootAttr;
		IOLockLock(bm->lock);
		for (BfsNode *n = bm->nodes[bm->root % 256]; n; n = n->next)
			if (n->nodeid == bm->root && n->epoch == epoch) {
				e.attr = n->attr;
				break;
			}
		IOLockUnlock(bm->lock);
	}
	e.nodeid = bm->root;
	return bfsVget(bm, NULLVP, &e, bm->epoch, NULL, vpp, true);
}

static int bfs_vfs_getattr(mount_t mp, struct vfs_attr *fsap, vfs_context_t)
{
	BfsMount *bm = bmOf(mp);
	struct bfs_kstatfs st = {};
	size_t len = 0;

	if (bm->epoch == currentEpoch())
		(void)bfsCall(BFS_STATFS, bm->root, NULL, 0, &st, sizeof(st), &len);
	uint64_t bsize = st.frsize ? st.frsize : (st.bsize ? st.bsize : 4096);

	VFSATTR_RETURN(fsap, f_bsize, (uint32_t)bsize);
	VFSATTR_RETURN(fsap, f_iosize, BFS_IOSIZE);
	VFSATTR_RETURN(fsap, f_blocks, st.blocks);
	VFSATTR_RETURN(fsap, f_bfree, st.bfree);
	VFSATTR_RETURN(fsap, f_bavail, st.bavail);
	VFSATTR_RETURN(fsap, f_bused, st.blocks - st.bfree);
	VFSATTR_RETURN(fsap, f_files, st.files);
	VFSATTR_RETURN(fsap, f_ffree, st.ffree);
	if (VFSATTR_IS_ACTIVE(fsap, f_capabilities)) {
		vol_capabilities_attr_t *c = &fsap->f_capabilities;

		bzero(c, sizeof(*c));
		c->capabilities[VOL_CAPABILITIES_FORMAT] = VOL_CAP_FMT_SYMBOLICLINKS | VOL_CAP_FMT_HARDLINKS |
		    VOL_CAP_FMT_CASE_PRESERVING | VOL_CAP_FMT_FAST_STATFS | VOL_CAP_FMT_2TB_FILESIZE;
		c->valid[VOL_CAPABILITIES_FORMAT] = VOL_CAP_FMT_PERSISTENTOBJECTIDS | VOL_CAP_FMT_SYMBOLICLINKS |
		    VOL_CAP_FMT_HARDLINKS | VOL_CAP_FMT_JOURNAL | VOL_CAP_FMT_JOURNAL_ACTIVE | VOL_CAP_FMT_NO_ROOT_TIMES |
		    VOL_CAP_FMT_SPARSE_FILES | VOL_CAP_FMT_ZERO_RUNS | VOL_CAP_FMT_CASE_SENSITIVE |
		    VOL_CAP_FMT_CASE_PRESERVING | VOL_CAP_FMT_FAST_STATFS | VOL_CAP_FMT_2TB_FILESIZE;
		c->capabilities[VOL_CAPABILITIES_INTERFACES] = VOL_CAP_INT_FLOCK | VOL_CAP_INT_ADVLOCK;
		c->valid[VOL_CAPABILITIES_INTERFACES] = VOL_CAP_INT_SEARCHFS | VOL_CAP_INT_ATTRLIST | VOL_CAP_INT_NFSEXPORT |
		    VOL_CAP_INT_READDIRATTR | VOL_CAP_INT_EXCHANGEDATA | VOL_CAP_INT_COPYFILE | VOL_CAP_INT_ALLOCATE |
		    VOL_CAP_INT_VOL_RENAME | VOL_CAP_INT_ADVLOCK | VOL_CAP_INT_FLOCK | VOL_CAP_INT_EXTENDED_ATTR;
		VFSATTR_SET_SUPPORTED(fsap, f_capabilities);
	}
	if (VFSATTR_IS_ACTIVE(fsap, f_attributes)) {
		vol_attributes_attr_t *a = &fsap->f_attributes;

		bzero(a, sizeof(*a));
		a->validattr.commonattr = ATTR_CMN_NAME | ATTR_CMN_DEVID | ATTR_CMN_FSID | ATTR_CMN_OBJTYPE |
		    ATTR_CMN_OBJID | ATTR_CMN_PAROBJID | ATTR_CMN_MODTIME | ATTR_CMN_CHGTIME | ATTR_CMN_ACCTIME |
		    ATTR_CMN_OWNERID | ATTR_CMN_GRPID | ATTR_CMN_ACCESSMASK | ATTR_CMN_FLAGS | ATTR_CMN_FILEID;
		a->validattr.volattr = ATTR_VOL_FSTYPE | ATTR_VOL_SIZE | ATTR_VOL_SPACEFREE | ATTR_VOL_SPACEAVAIL |
		    ATTR_VOL_IOBLOCKSIZE | ATTR_VOL_NAME | ATTR_VOL_MOUNTPOINT | ATTR_VOL_MOUNTFLAGS |
		    ATTR_VOL_MOUNTEDDEVICE | ATTR_VOL_CAPABILITIES | ATTR_VOL_ATTRIBUTES;
		a->validattr.dirattr = ATTR_DIR_LINKCOUNT;
		a->validattr.fileattr = ATTR_FILE_LINKCOUNT | ATTR_FILE_TOTALSIZE | ATTR_FILE_IOBLOCKSIZE |
		    ATTR_FILE_DATALENGTH | ATTR_FILE_DATAALLOCSIZE;
		a->nativeattr = a->validattr;
		VFSATTR_SET_SUPPORTED(fsap, f_attributes);
	}
	if (VFSATTR_IS_ACTIVE(fsap, f_vol_name)) {
		strlcpy(fsap->f_vol_name, bm->drive, MAXPATHLEN);
		VFSATTR_SET_SUPPORTED(fsap, f_vol_name);
	}
	return 0;
}

static int syncOne(vnode_t vp, void *)
{
	if (vnode_isreg(vp))
		(void)ubc_msync(vp, 0, ubc_getsize(vp), NULL, UBC_PUSHDIRTY | UBC_SYNC);
	return VNODE_RETURNED;
}

static int bfs_vfs_sync(mount_t mp, int, vfs_context_t)
{
	(void)vnode_iterate(mp, 0, syncOne, NULL);
	return 0;
}

static struct vfsops bfs_vfsops = {
	.vfs_mount = bfs_vfs_mount,
	.vfs_start = bfs_vfs_start,
	.vfs_unmount = bfs_vfs_unmount,
	.vfs_root = bfs_vfs_root,
	.vfs_getattr = bfs_vfs_getattr,
	.vfs_sync = bfs_vfs_sync,
};

/* ---- the kext: an IOService that sets the ring up and registers the file system ---- */

class BeringiaFS : public IOService {
	OSDeclareDefaultStructors(BeringiaFS)

	vfstable_t fTable = NULL;

public:
	bool start(IOService *provider) override;
	void stop(IOService *provider) override;
};

OSDefineMetaClassAndStructors(BeringiaFS, IOService)

static bool allocPages(IOBufferMemoryDescriptor **md, size_t size, UInt64 *pa)
{
	IOByteCount len = 0;

	*md = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
	    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOutIn, size, ~(mach_vm_address_t)PAGE_MASK);
	if (!*md)
		return false;
	*pa = (*md)->getPhysicalSegment(0, &len, kIOMemoryMapperNone);
	return *pa && len >= size && !(*pa & PAGE_MASK);
}

bool BeringiaFS::start(IOService *provider)
{
	struct vfs_fsentry fe = {};
	thread_t thread;
	int e;

	if (!IOService::start(provider))
		return false;
	if (!PE_parse_boot_argn(BERINGIA_HOSTCALL_BOOT_ARG, &gT.hostCall, sizeof(gT.hostCall)) || !gT.hostCall) {
		IOLog("BeringiaFS: no %s boot argument; no Windows drives\n", BERINGIA_HOSTCALL_BOOT_ARG);
		return false;
	}
	gT.lock = IOLockAlloc();
	if (!gT.lock || !allocPages(&gT.ringMem, BFS_RING, &gT.ringPA) || !allocPages(&gT.openMem, 4096, &gT.openPA)) {
		IOLog("BeringiaFS: no memory for the ring\n");
		return false;
	}
	gT.hdr = static_cast<struct beringia_gpu_ring_hdr *>(gT.ringMem->getBytesNoCopy());
	gT.tx = reinterpret_cast<uint8_t *>(gT.hdr) + 4096;
	gT.rx = gT.tx + BFS_DATA;
	IOLockLock(gT.lock);
	e = ringOpen();
	IOLockUnlock(gT.lock);
	if (e) {
		/* a loader without call 44 answers -ENOSYS */
		IOLog("BeringiaFS: the host has no file system ring (%d)\n", e);
		gT.hostCall = 0;
		return false;
	}
	gT.threadRunning = true;
	if (kernel_thread_start(replyThread, NULL, &thread) != KERN_SUCCESS) {
		IOLog("BeringiaFS: no reply thread\n");
		gT.threadRunning = false;
		gT.hostCall = 0;
		return false;
	}
	thread_deallocate(thread);
	fe.vfe_vfsops = &bfs_vfsops;
	fe.vfe_vopcnt = 1;
	fe.vfe_opvdescs = bfs_vnodeop_opv_descs;
	fe.vfe_fstypenum = 0;
	strlcpy(fe.vfe_fsname, BFS_FSNAME, sizeof(fe.vfe_fsname));
	fe.vfe_flags = VFS_TBLTHREADSAFE | VFS_TBLFSNODELOCK | VFS_TBLNOTYPENUM | VFS_TBL64BITREADY;
	if ((e = vfs_fsadd(&fe, &fTable))) {
		IOLog("BeringiaFS: vfs_fsadd: %d\n", e);
		return false;
	}
	registerService();
	IOLog("BeringiaFS: file system %s, ring id %u (%u KiB each way)\n", BFS_FSNAME, gT.id, BFS_DATA >> 10);
	return true;
}

void BeringiaFS::stop(IOService *provider)
{
	if (fTable && vfs_fsremove(fTable) == 0)
		fTable = NULL;
	IOService::stop(provider);
}

extern "C" {
kern_return_t beringia_fs_start(kmod_info_t *, void *) { return KERN_SUCCESS; }
kern_return_t beringia_fs_stop(kmod_info_t *, void *) { return KERN_FAILURE; }        /* never unloaded */
KMOD_EXPLICIT_DECL(com.beringia.fs, "1.0.0", beringia_fs_start, beringia_fs_stop)
}
