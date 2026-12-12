// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-fsd: the Linux end of BeringiaFS (docs/adr/0010-host-filesystem.md). It serves Windows drives (drvfs
 * mounts such as /mnt/c), or folders on them, to the hosted macOS: requests come from the kext's ring through
 * /dev/beringia-fs (native/linux/host/fs.c) as a byte stream of FUSE messages (native/include/beringia/bfs.h), and each is carried
 * out on the drive with this process's credentials, those of the drive's owner, never root's.
 *
 *   beringia-fsd [-v] [-j THREADS] [-u USER] [-d NAME=PATH[:ro]]... [-l SOCKET | DEVICE]
 *
 * -d serves PATH as drive NAME (/Volumes/NAME in macOS), read-only with :ro; without -d, every drvfs mount in
 * /proc/mounts (C:\ on /mnt/c is drive C). DEVICE defaults to /dev/beringia-fs (instance N: /dev/beringia-fsN). -l
 * serves one connection at a time on a Unix socket instead, for tests/fs. Started as root, it opens the device and
 * the drives, then becomes USER (default: the owner of the first drive's folder).
 *
 * Confinement. A node is a path from its drive's root, and every operation opens what it works on from the root's
 * descriptor with openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_XDEV): no link
 * is followed, no '..' leaves the root, no other mount is entered. A name in a request is one component (no '/', not
 * '.' or '..') and goes to an *at() call on such a confined directory, which does not follow it either. A link is a
 * node like any other; its target is only read (READLINK), and macOS resolves it in its own namespace.
 * Paths, not descriptors, because on drvfs (9p) a descriptor follows the name it was opened by: after a rename it
 * fails with ENOENT (checked 2026-12-02). A rename moves the paths in the table; a node whose name went (unlinked,
 * renamed over, renamed in Windows) answers ENOENT until it is looked up again, while its open files keep working.
 * One node per inode (the NTFS file id), so two names of a file (another case, a hard link) are one vnode in macOS.
 *
 * Threads: one reads requests, -j workers (default 8) carry them out, replies are written whole under a lock. A new
 * stream (ECONNRESET from the device, a new connection on the socket) waits for the workers, then forgets every node
 * and handle.
 */
#define _GNU_SOURCE
#include <sys/types.h>
#include <sys/resource.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statfs.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <linux/openat2.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <limits.h>
#include <pthread.h>
#include <pwd.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <time.h>
#include <unistd.h>
#include "beringia/bfs.h"

#define MAX_DRIVES      26
#define MAX_MSG         (BFS_MAX_IO + 4096)     /* the largest request: a WRITE */
#define VALID_SECS      1                       /* names and attributes may be cached this long (ADR 0010) */
#define NBUCKET         16384

static bool verbose;
static int nworkers = 8;

static void logf_(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static void logf_(const char *fmt, ...)
{
	char stamp[32];
	time_t t = time(NULL);
	struct tm tm;
	va_list ap;

	strftime(stamp, sizeof(stamp), "%Y-%m-%d %H:%M:%S", localtime_r(&t, &tm));
	fprintf(stderr, "%s beringia-fsd: ", stamp);
	va_start(ap, fmt);
	vfprintf(stderr, fmt, ap);
	va_end(ap);
	fputc('\n', stderr);
}

static void *xmalloc(size_t n)
{
	void *p = malloc(n ? n : 1);

	if (!p) {
		logf_("out of memory");
		abort();
	}
	return p;
}

/* ---- drives ---- */

struct drive {
	char name[BFS_DRIVE_MAX];
	char path[256];
	bool ro;
	int rootfd;                     /* O_PATH, the drive's root */
	dev_t dev;
};

static struct drive drives[MAX_DRIVES];
static int ndrives;

static int add_drive(const char *name, const char *path, bool ro)
{
	struct drive *d;
	struct stat st;
	int fd;

	if (ndrives >= MAX_DRIVES || !*name || strlen(name) >= BFS_DRIVE_MAX || strchr(name, '/') ||
	    strlen(path) >= sizeof(d->path)) {
		logf_("bad drive %s=%s", name, path);
		return -1;
	}
	fd = open(path, O_PATH | O_DIRECTORY | O_CLOEXEC);
	if (fd < 0 || fstat(fd, &st) != 0) {
		logf_("drive %s: cannot open %s: %s", name, path, strerror(errno));
		if (fd >= 0)
			close(fd);
		return -1;
	}
	d = &drives[ndrives++];
	snprintf(d->name, sizeof(d->name), "%s", name);
	snprintf(d->path, sizeof(d->path), "%s", path);
	d->ro = ro;
	d->rootfd = fd;
	d->dev = st.st_dev;
	logf_("drive %s: %s%s", d->name, d->path, ro ? " (read-only)" : "");
	return 0;
}

/* Without -d: every drvfs mount ("C:\ on /mnt/c type 9p (...aname=drvfs;path=C:\...)") as its letter. */
static void find_drvfs(void)
{
	FILE *f = fopen("/proc/mounts", "re");
	char line[4096];

	if (!f)
		return;
	while (fgets(line, sizeof(line), f)) {
		char src[512], mnt[512], type[64], opts[2048], *p, name[2] = { 0, 0 };

		if (sscanf(line, "%511s %511s %63s %2047s", src, mnt, type, opts) != 4)
			continue;
		if (!strstr(opts, "aname=drvfs") || !(p = strstr(opts, "path=")) || !p[5] || p[6] != ':')
			continue;
		name[0] = p[5];
		if (name[0] >= 'a' && name[0] <= 'z')
			name[0] = (char)(name[0] - 'a' + 'A');
		add_drive(name, mnt, false);
	}
	fclose(f);
}

/* ---- nodes: a path from the drive's root, one node per (drive, inode), counted by lookups ---- */

struct node {
	uint64_t id;
	int drive;
	dev_t dev;
	ino_t ino;
	mode_t type;                    /* S_IFMT bits */
	char *path;                     /* from the drive's root ("" for the root); NULL once the name is gone */
	uint64_t nlookup;
	unsigned int refs;              /* workers using it now */
	bool root;
	struct node *next_id, *next_ino;
};

static pthread_mutex_t nodes_lock = PTHREAD_MUTEX_INITIALIZER;
static struct node *by_id[NBUCKET], *by_ino[NBUCKET];
static uint64_t next_nodeid = 1000;

static unsigned int hash64(uint64_t v) { return (unsigned int)((v * 0x9e3779b97f4a7c15ull) >> 50) % NBUCKET; }
static unsigned int hash_ino(int drive, dev_t dev, ino_t ino)
{
	return hash64((uint64_t)ino ^ ((uint64_t)dev << 20) ^ ((uint64_t)drive << 58));
}

static void node_unlink(struct node *n)
{
	struct node **pp;

	for (pp = &by_id[hash64(n->id)]; *pp && *pp != n; pp = &(*pp)->next_id)
		;
	if (*pp)
		*pp = n->next_id;
	for (pp = &by_ino[hash_ino(n->drive, n->dev, n->ino)]; *pp && *pp != n; pp = &(*pp)->next_ino)
		;
	if (*pp)
		*pp = n->next_ino;
}

/* The node with this id, held (node_put when done), or NULL. */
static struct node *node_get(uint64_t id)
{
	struct node *n;

	pthread_mutex_lock(&nodes_lock);
	for (n = by_id[hash64(id)]; n && n->id != id; n = n->next_id)
		;
	if (n)
		n->refs++;
	pthread_mutex_unlock(&nodes_lock);
	return n;
}

static void node_free_locked(struct node *n)
{
	node_unlink(n);
	free(n->path);
	free(n);
}

static void node_put(struct node *n)
{
	pthread_mutex_lock(&nodes_lock);
	if (--n->refs == 0 && n->nlookup == 0 && !n->root)
		node_free_locked(n);
	pthread_mutex_unlock(&nodes_lock);
}

/* path (allocated; the table keeps it) and its stat become a node, or one more lookup of the node that already has
 * that inode, which takes the new path: the name just found is one that exists (another case of it, a hard link, or the
 * name after a rename made in Windows). */
static uint64_t node_add(int drive, char *path, const struct stat *st)
{
	unsigned int h = hash_ino(drive, st->st_dev, st->st_ino);
	struct node *n;
	uint64_t id;

	pthread_mutex_lock(&nodes_lock);
	for (n = by_ino[h]; n; n = n->next_ino)
		if (n->drive == drive && n->dev == st->st_dev && n->ino == st->st_ino && n->type == (st->st_mode & S_IFMT))
			break;
	if (n && !n->path) {
		/* the node of a file whose name went: its inode number is another file's now (ext4 reuses them); it
		 * stays reachable by id (answering ENOENT) until forgotten, and the new file gets a node of its own */
		struct node **pp;

		for (pp = &by_ino[h]; *pp && *pp != n; pp = &(*pp)->next_ino)
			;
		if (*pp)
			*pp = n->next_ino;
		n->next_ino = NULL;
		n->ino = 0;
		n->dev = 0;
		n = NULL;
	}
	if (n) {
		if (!n->root) {
			n->nlookup++;
			free(n->path);
			n->path = path;
		} else {
			free(path);
		}
		id = n->id;
		pthread_mutex_unlock(&nodes_lock);
		return id;
	}
	n = xmalloc(sizeof(*n));
	memset(n, 0, sizeof(*n));
	n->id = next_nodeid++;
	n->drive = drive;
	n->dev = st->st_dev;
	n->ino = st->st_ino;
	n->type = st->st_mode & S_IFMT;
	n->path = path;
	n->nlookup = 1;
	n->next_id = by_id[hash64(n->id)];
	by_id[hash64(n->id)] = n;
	n->next_ino = by_ino[h];
	by_ino[h] = n;
	id = n->id;
	pthread_mutex_unlock(&nodes_lock);
	return id;
}

static void node_forget(uint64_t id, uint64_t count)
{
	struct node *n;

	pthread_mutex_lock(&nodes_lock);
	for (n = by_id[hash64(id)]; n && n->id != id; n = n->next_id)
		;
	if (n && !n->root) {
		n->nlookup = count >= n->nlookup ? 0 : n->nlookup - count;
		if (n->nlookup == 0 && n->refs == 0)
			node_free_locked(n);
	}
	pthread_mutex_unlock(&nodes_lock);
}

/* The roots: node id 1 + the drive's index, never forgotten. */
static void roots_add(void)
{
	for (int i = 0; i < ndrives; i++) {
		struct node *n = xmalloc(sizeof(*n));
		struct stat st;

		memset(n, 0, sizeof(*n));
		fstat(drives[i].rootfd, &st);
		n->id = 1 + (uint64_t)i;
		n->drive = i;
		n->dev = st.st_dev;
		n->ino = st.st_ino;
		n->type = S_IFDIR;
		n->path = strdup("");
		n->root = true;
		n->next_id = by_id[hash64(n->id)];
		by_id[hash64(n->id)] = n;
		n->next_ino = by_ino[hash_ino(i, n->dev, n->ino)];
		by_ino[hash_ino(i, n->dev, n->ino)] = n;
	}
}

/* A copy of the node's path (free it), or NULL when its name is gone. */
static char *node_path(struct node *n)
{
	char *p;

	pthread_mutex_lock(&nodes_lock);
	p = n->path ? strdup(n->path) : NULL;
	pthread_mutex_unlock(&nodes_lock);
	return p;
}

static char *join(const char *dir, const char *name)
{
	size_t dl = strlen(dir), nl = strlen(name);
	char *p;

	if (dl + nl + 2 > PATH_MAX)
		return NULL;
	p = xmalloc(dl + nl + 2);
	memcpy(p, dir, dl);
	if (dl)
		p[dl++] = '/';
	memcpy(p + dl, name, nl + 1);
	return p;
}

static bool under(const char *path, const char *dir)
{
	size_t n = strlen(dir);

	return !strncmp(path, dir, n) && path[n] == '/';
}

/* Every name in the drive: the node at `to` (if any, and not the one moving) is gone, and `from` and everything under
 * it are now under `to`. */
static void paths_renamed(int drive, const char *from, const char *to)
{
	pthread_mutex_lock(&nodes_lock);
	for (int b = 0; b < NBUCKET; b++)
		for (struct node *n = by_id[b]; n; n = n->next_id)
			if (n->drive == drive && n->path && !n->root && !strcmp(n->path, to) && strcmp(to, from)) {
				free(n->path);
				n->path = NULL;
			}
	for (int b = 0; b < NBUCKET; b++) {
		for (struct node *n = by_id[b]; n; n = n->next_id) {
			if (n->drive != drive || !n->path || n->root)
				continue;
			if (!strcmp(n->path, from)) {
				free(n->path);
				n->path = strdup(to);
			} else if (under(n->path, from)) {
				char *p = join(to, n->path + strlen(from) + 1);

				free(n->path);
				n->path = p;    /* NULL if too long: the node is gone for us */
			}
		}
	}
	pthread_mutex_unlock(&nodes_lock);
}

static void path_removed(int drive, const char *path)
{
	pthread_mutex_lock(&nodes_lock);
	for (int b = 0; b < NBUCKET; b++)
		for (struct node *n = by_id[b]; n; n = n->next_id)
			if (n->drive == drive && n->path && !n->root && (!strcmp(n->path, path) || under(n->path, path))) {
				free(n->path);
				n->path = NULL;
			}
	pthread_mutex_unlock(&nodes_lock);
}

/* ---- handles: open files and directory snapshots ---- */

struct dirent_snap {
	char *name;
	unsigned char type;
	uint64_t ino;
};

struct handle {
	uint64_t fh;
	int fd;                         /* an open file; -1 for a directory */
	int drive;
	struct node *dir;               /* a directory: held while the handle lives */
	struct dirent_snap *ents;
	size_t nents;
	unsigned int refs;
	struct handle *next;
};

static pthread_mutex_t handles_lock = PTHREAD_MUTEX_INITIALIZER;
static struct handle *handles[NBUCKET];
static uint64_t next_fh = 1;

static uint64_t handle_add(struct handle *h)
{
	pthread_mutex_lock(&handles_lock);
	h->fh = next_fh++;
	h->refs = 1;                    /* the open itself; RELEASE drops it */
	h->next = handles[hash64(h->fh)];
	handles[hash64(h->fh)] = h;
	pthread_mutex_unlock(&handles_lock);
	return h->fh;
}

static struct handle *handle_get(uint64_t fh)
{
	struct handle *h;

	pthread_mutex_lock(&handles_lock);
	for (h = handles[hash64(fh)]; h && h->fh != fh; h = h->next)
		;
	if (h)
		h->refs++;
	pthread_mutex_unlock(&handles_lock);
	return h;
}

static void handle_free(struct handle *h)
{
	if (h->fd >= 0)
		close(h->fd);
	if (h->dir)
		node_put(h->dir);
	for (size_t i = 0; i < h->nents; i++)
		free(h->ents[i].name);
	free(h->ents);
	free(h);
}

static void handle_put(struct handle *h)
{
	bool last;

	pthread_mutex_lock(&handles_lock);
	last = --h->refs == 0;
	if (last) {
		struct handle **pp;

		for (pp = &handles[hash64(h->fh)]; *pp && *pp != h; pp = &(*pp)->next)
			;
		if (*pp)
			*pp = h->next;
	}
	pthread_mutex_unlock(&handles_lock);
	if (last)
		handle_free(h);
}

static void handle_release(uint64_t fh)
{
	struct handle *h = handle_get(fh);

	if (h) {
		handle_put(h);          /* ours */
		handle_put(h);          /* the open's */
	}
}

/* A new stream: every node and handle of the old one goes (the workers are idle). */
static void forget_everything(void)
{
	for (int b = 0; b < NBUCKET; b++) {
		while (handles[b]) {
			struct handle *h = handles[b];

			handles[b] = h->next;
			h->dir = NULL;  /* the nodes go below */
			handle_free(h);
		}
	}
	for (int b = 0; b < NBUCKET; b++) {
		struct node *n = by_id[b];

		while (n) {
			struct node *next = n->next_id;

			if (!n->root) {
				node_unlink(n);
				free(n->path);
				free(n);
			}
			n = next;
		}
	}
	next_nodeid = 1000;
}

/* ---- the operations ---- */

struct reply {
	uint8_t *buf;                   /* bfs_out_header, then the payload */
	size_t len, cap;
	int error;
	bool none;                      /* FORGET: no reply */
};

static void *reply_room(struct reply *r, size_t n)
{
	if (sizeof(struct bfs_out_header) + r->len + n > r->cap) {
		size_t cap = r->cap ? r->cap : 4096;

		while (cap < sizeof(struct bfs_out_header) + r->len + n)
			cap *= 2;
		r->buf = realloc(r->buf, cap);
		if (!r->buf)
			abort();
		r->cap = cap;
	}
	void *p = r->buf + sizeof(struct bfs_out_header) + r->len;
	r->len += n;
	return p;
}

static int sys_openat2(int dirfd, const char *name, uint64_t flags, uint64_t mode)
{
	struct open_how how = {
		.flags = flags | O_CLOEXEC,
		.mode = (flags & (O_CREAT | O_TMPFILE)) ? mode : 0,
		.resolve = RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_XDEV,
	};

	return (int)syscall(SYS_openat2, dirfd, name, &how, sizeof(how));
}

/* One path component, as macOS's VFS hands it to the kext: nothing that names another directory. */
static bool valid_name(const char *p, size_t len)
{
	if (len == 0 || len > BFS_NAME_MAX || memchr(p, '/', len) || memchr(p, 0, len))
		return false;
	return !(len == 1 && p[0] == '.') && !(len == 2 && p[0] == '.' && p[1] == '.');
}

/* A NUL-terminated name at p, within len bytes; its length into *n. */
static const char *take_name(const uint8_t *p, size_t len, size_t *n)
{
	const uint8_t *z = memchr(p, 0, len);

	if (!z)
		return NULL;
	*n = (size_t)(z - p);
	return valid_name((const char *)p, *n) ? (const char *)p : NULL;
}

static void fill_attr(struct bfs_attr *a, const struct stat *st)
{
	memset(a, 0, sizeof(*a));
	a->ino = st->st_ino;
	a->size = (uint64_t)st->st_size;
	a->blocks = (uint64_t)st->st_blocks;
	a->atime = (uint64_t)st->st_atim.tv_sec;
	a->mtime = (uint64_t)st->st_mtim.tv_sec;
	a->ctime = (uint64_t)st->st_ctim.tv_sec;
	a->atimensec = (unsigned int)st->st_atim.tv_nsec;
	a->mtimensec = (unsigned int)st->st_mtim.tv_nsec;
	a->ctimensec = (unsigned int)st->st_ctim.tv_nsec;
	a->mode = st->st_mode;
	a->nlink = (unsigned int)st->st_nlink;
	a->uid = st->st_uid;
	a->gid = st->st_gid;
	a->rdev = (unsigned int)st->st_rdev;
	a->blksize = (unsigned int)st->st_blksize;
}

static void fill_entry(struct bfs_entry_out *e, uint64_t id, const struct stat *st)
{
	memset(e, 0, sizeof(*e));
	e->nodeid = id;
	e->entry_valid = VALID_SECS;
	e->attr_valid = VALID_SECS;
	fill_attr(&e->attr, st);
}

/* A path of the drive opened from its root, confined: no link followed, no '..' above the root, no other mount. */
static int open_path(int drive, const char *path, int flags, mode_t mode)
{
	int fd = sys_openat2(drives[drive].rootfd, *path ? path : ".", (uint64_t)flags, mode);

	return fd < 0 ? -errno : fd;
}

/* The node opened (O_PATH | O_NOFOLLOW: a link is the link itself; other flags: a link fails with ELOOP). */
static int node_open(struct node *n, int flags)
{
	char *p = node_path(n);
	int fd;

	if (!p)
		return -ENOENT;         /* its name went (unlinked, or renamed over) */
	fd = open_path(n->drive, p, flags, 0);
	free(p);
	return fd;
}

static int dir_open(struct node *dir)
{
	if (!S_ISDIR(dir->type))
		return -ENOTDIR;
	return node_open(dir, O_PATH | O_DIRECTORY);
}

/* The node's parent directory opened, and its last name, for the *at() calls that must not follow it. */
static int parent_open(struct node *n, char *base, size_t size)
{
	char *p = node_path(n), *slash;
	int fd;

	if (!p)
		return -ENOENT;
	slash = strrchr(p, '/');
	snprintf(base, size, "%s", slash ? slash + 1 : p);
	if (slash)
		*slash = 0;
	fd = open_path(n->drive, slash ? p : "", O_PATH | O_DIRECTORY, 0);
	free(p);
	return fd;
}

/* Look name up in the directory node: a new lookup of its node, its stat. */
static int lookup_at(struct node *dir, const char *name, uint64_t *id, struct stat *st)
{
	char *dp, *full;
	int fd;

	if (!S_ISDIR(dir->type))
		return -ENOTDIR;
	if (!(dp = node_path(dir)))
		return -ENOENT;
	full = join(dp, name);
	free(dp);
	if (!full)
		return -ENAMETOOLONG;
	fd = open_path(dir->drive, full, O_PATH | O_NOFOLLOW, 0);
	if (fd < 0 || fstat(fd, st) != 0) {
		int e = fd < 0 ? fd : -errno;

		if (fd >= 0)
			close(fd);
		free(full);
		return e;
	}
	close(fd);
	*id = node_add(dir->drive, full, st);
	return 0;
}

static int reply_entry(struct reply *r, struct node *dir, const char *name)
{
	struct stat st;
	uint64_t id;
	int e = lookup_at(dir, name, &id, &st);

	if (e)
		return e;
	fill_entry(reply_room(r, sizeof(struct bfs_entry_out)), id, &st);
	return 0;
}

static bool readonly(struct node *n) { return drives[n->drive].ro; }

static int op_attach(struct reply *r, const uint8_t *p, size_t len)
{
	const uint8_t *z = memchr(p, 0, len);
	struct bfs_attach_out *o;
	struct stat st;

	if (!z)
		return -EINVAL;
	for (int i = 0; i < ndrives; i++) {
		if (strcasecmp(drives[i].name, (const char *)p) != 0)
			continue;
		if (fstat(drives[i].rootfd, &st) != 0)
			return -errno;
		o = reply_room(r, sizeof(*o));
		memset(o, 0, sizeof(*o));
		o->root = 1 + (uint64_t)i;
		o->flags = drives[i].ro ? BFS_ATTACH_READONLY : 0;
		o->drive = (unsigned int)i;
		snprintf(o->linux_root, sizeof(o->linux_root), "%s", drives[i].path);
		fill_attr(&o->attr, &st);
		logf_("attach %s (node %llu)", drives[i].name, (unsigned long long)o->root);
		return 0;
	}
	return -ENOENT;
}

static int node_stat(struct node *n, struct stat *st)
{
	int fd = node_open(n, O_PATH | O_NOFOLLOW), e = 0;

	if (fd < 0)
		return fd;
	if (fstat(fd, st) != 0)
		e = -errno;
	close(fd);
	return e;
}

/* GETATTR: from an open handle when the client names one (an unlinked file that is still open), else by path */
static int op_getattr(struct reply *r, struct node *n, const struct bfs_getattr_in *in)
{
	struct stat st;
	struct bfs_attr_out *o;
	struct handle *h = in && (in->getattr_flags & 1) ? handle_get(in->fh) : NULL;
	int e;

	if (h && h->fd >= 0)
		e = fstat(h->fd, &st) != 0 ? -errno : 0;
	else
		e = node_stat(n, &st);
	if (h)
		handle_put(h);
	if (e)
		return e;
	o = reply_room(r, sizeof(*o));
	memset(o, 0, sizeof(*o));
	o->attr_valid = VALID_SECS;
	fill_attr(&o->attr, &st);
	return 0;
}

static int op_setattr(struct reply *r, struct node *n, const struct bfs_setattr_in *in)
{
	char path[64];
	int e = 0, fd;

	if (readonly(n) && (in->valid & (BFS_FATTR_MODE | BFS_FATTR_SIZE | BFS_FATTR_ATIME | BFS_FATTR_MTIME |
					  BFS_FATTR_ATIME_NOW | BFS_FATTR_MTIME_NOW)))
		return -EROFS;
	if ((in->valid & BFS_FATTR_SIZE)) {
		struct handle *h = (in->valid & BFS_FATTR_FH) ? handle_get(in->fh) : NULL;

		if (h && h->fd >= 0) {
			if (ftruncate(h->fd, (off_t)in->size) != 0)
				e = -errno;
		} else if ((fd = node_open(n, O_WRONLY)) < 0) {
			e = fd;
		} else {
			if (ftruncate(fd, (off_t)in->size) != 0)
				e = -errno;
			close(fd);
		}
		if (h)
			handle_put(h);
		if (e)
			return e;
	}
	if ((in->valid & (BFS_FATTR_MODE | BFS_FATTR_ATIME | BFS_FATTR_MTIME | BFS_FATTR_ATIME_NOW |
			  BFS_FATTR_MTIME_NOW)) && !S_ISLNK(n->type)) {
		/* the confined O_PATH descriptor, named through /proc/self/fd: the very object, nothing else */
		if ((fd = node_open(n, O_PATH | O_NOFOLLOW)) < 0)
			return fd;
		snprintf(path, sizeof(path), "/proc/self/fd/%d", fd);
		if ((in->valid & BFS_FATTR_MODE) && chmod(path, in->mode & 07777) != 0 && errno != EPERM)
			e = -errno;     /* drvfs keeps no mode without its metadata option: EPERM is not an error */
		if (!e && (in->valid & (BFS_FATTR_ATIME | BFS_FATTR_MTIME | BFS_FATTR_ATIME_NOW | BFS_FATTR_MTIME_NOW))) {
			struct timespec ts[2] = { { 0, UTIME_OMIT }, { 0, UTIME_OMIT } };

			if (in->valid & BFS_FATTR_ATIME_NOW)
				ts[0].tv_nsec = UTIME_NOW;
			else if (in->valid & BFS_FATTR_ATIME)
				ts[0] = (struct timespec){ (time_t)in->atime, in->atimensec };
			if (in->valid & BFS_FATTR_MTIME_NOW)
				ts[1].tv_nsec = UTIME_NOW;
			else if (in->valid & BFS_FATTR_MTIME)
				ts[1] = (struct timespec){ (time_t)in->mtime, in->mtimensec };
			if (utimensat(AT_FDCWD, path, ts, 0) != 0)
				e = -errno;
		}
		close(fd);
		if (e)
			return e;
	}
	/* uid and gid: macOS shows every file as the mounting user's (MNT_IGNORE_OWNERSHIP); nothing to change here */
	return op_getattr(r, n, NULL);
}

static int op_readlink(struct reply *r, struct node *n)
{
	char buf[PATH_MAX];
	ssize_t len;
	int fd;

	if (!S_ISLNK(n->type))
		return -EINVAL;
	if ((fd = node_open(n, O_PATH | O_NOFOLLOW)) < 0)
		return fd;
	len = readlinkat(fd, "", buf, sizeof(buf));
	close(fd);
	if (len < 0)
		return -errno;
	memcpy(reply_room(r, (size_t)len), buf, (size_t)len);
	return 0;
}

static int op_mkdir(struct reply *r, struct node *dir, const uint8_t *p, size_t len)
{
	const struct bfs_mkdir_in *in = (const void *)p;
	const char *name;
	size_t n;
	int fd, e = 0;

	if (len < sizeof(*in) || !(name = take_name(p + sizeof(*in), len - sizeof(*in), &n)))
		return -EINVAL;
	if (readonly(dir))
		return -EROFS;
	if ((fd = dir_open(dir)) < 0)
		return fd;
	if (mkdirat(fd, name, in->mode & ~in->umask & 07777) != 0)
		e = -errno;
	close(fd);
	return e ? e : reply_entry(r, dir, name);
}

static int op_symlink(struct reply *r, struct node *dir, const uint8_t *p, size_t len)
{
	const char *name, *target;
	size_t n, tn;
	int fd, e = 0;

	if (!(name = take_name(p, len, &n)) || !memchr(p + n + 1, 0, len - n - 1))
		return -EINVAL;
	target = (const char *)p + n + 1;
	tn = strlen(target);
	if (tn == 0 || tn >= PATH_MAX)
		return -EINVAL;
	if (readonly(dir))
		return -EROFS;
	if ((fd = dir_open(dir)) < 0)
		return fd;
	if (symlinkat(target, fd, name) != 0)
		e = -errno;
	close(fd);
	return e ? e : reply_entry(r, dir, name);
}

static int op_remove(struct node *dir, const uint8_t *p, size_t len, int flags)
{
	const char *name;
	char *dp, *full;
	size_t n;
	int fd, e = 0;

	if (!(name = take_name(p, len, &n)))
		return -EINVAL;
	if (readonly(dir))
		return -EROFS;
	if ((fd = dir_open(dir)) < 0)
		return fd;
	if (unlinkat(fd, name, flags) != 0)
		e = -errno;
	close(fd);
	if (!e && (dp = node_path(dir))) {
		if ((full = join(dp, name))) {
			path_removed(dir->drive, full);
			free(full);
		}
		free(dp);
	}
	return e;
}

static int op_rename(struct node *dir, uint64_t newdir_id, unsigned int flags, const uint8_t *p, size_t len)
{
	const char *from, *to;
	char *op = NULL, *np = NULL, *fp = NULL, *tp = NULL;
	size_t n, n2;
	struct node *nd;
	int e = 0, ofd = -1, nfd = -1;

	if (!(from = take_name(p, len, &n)) || !(to = take_name(p + n + 1, len - n - 1, &n2)))
		return -EINVAL;
	if (flags & ~(BFS_RENAME_NOREPLACE | BFS_RENAME_EXCHANGE))
		return -EINVAL;
	if (readonly(dir))
		return -EROFS;
	if (!(nd = node_get(newdir_id)))
		return -ENOENT;
	if (nd->drive != dir->drive)
		e = -EXDEV;
	else if ((ofd = dir_open(dir)) < 0)
		e = ofd;
	else if ((nfd = dir_open(nd)) < 0)
		e = nfd;
	else if (!(op = node_path(dir)) || !(np = node_path(nd)) || !(fp = join(op, from)) || !(tp = join(np, to)))
		e = -ENOENT;
	else if (flags == 0 && renameat(ofd, from, nfd, to) != 0)
		e = -errno;
	else if (flags && renameat2(ofd, from, nfd, to, flags) != 0)
		e = -errno;
	if (!e)
		paths_renamed(dir->drive, fp, tp);
	if (ofd >= 0)
		close(ofd);
	if (nfd >= 0)
		close(nfd);
	free(op);
	free(np);
	free(fp);
	free(tp);
	node_put(nd);
	return e;
}

static int op_link(struct reply *r, struct node *dir, const uint8_t *p, size_t len)
{
	const struct bfs_link_in *in = (const void *)p;
	const char *name;
	struct node *old;
	char base[BFS_NAME_MAX + 1];
	size_t n;
	int e = 0, ofd = -1, dfd = -1;

	if (len < sizeof(*in) || !(name = take_name(p + sizeof(*in), len - sizeof(*in), &n)))
		return -EINVAL;
	if (readonly(dir))
		return -EROFS;
	if (!(old = node_get(in->oldnodeid)))
		return -ENOENT;
	if (old->drive != dir->drive)
		e = -EXDEV;
	else if (S_ISDIR(old->type) || old->root)
		e = -EPERM;
	else if ((ofd = parent_open(old, base, sizeof(base))) < 0)
		e = ofd;
	else if ((dfd = dir_open(dir)) < 0)
		e = dfd;
	else if (linkat(ofd, base, dfd, name, 0) != 0)  /* 0: a link's last name is not followed */
		e = -errno;
	if (ofd >= 0)
		close(ofd);
	if (dfd >= 0)
		close(dfd);
	node_put(old);
	return e ? e : reply_entry(r, dir, name);
}

static int open_flags(unsigned int f)
{
	return (int)(f & (O_ACCMODE | O_APPEND | O_TRUNC));
}

static int new_handle(struct reply *r, int fd, int drive)
{
	struct handle *h = xmalloc(sizeof(*h));
	struct bfs_open_out *o;

	memset(h, 0, sizeof(*h));
	h->fd = fd;
	h->drive = drive;
	o = reply_room(r, sizeof(*o));
	memset(o, 0, sizeof(*o));
	o->fh = handle_add(h);
	return 0;
}

static int op_open(struct reply *r, struct node *n, const struct bfs_open_in *in)
{
	int flags = open_flags(in->flags), fd;
	struct stat st;

	if (!S_ISREG(n->type))
		return S_ISDIR(n->type) ? -EISDIR : -EINVAL;
	if (readonly(n) && ((flags & O_ACCMODE) != O_RDONLY || (flags & O_TRUNC)))
		return -EROFS;
	if ((fd = node_open(n, flags)) < 0)
		return fd;
	if (fstat(fd, &st) != 0) {
		int e = -errno;         /* drvfs: Windows is deleting it */

		close(fd);
		return e;
	}
	if (!S_ISREG(st.st_mode)) {
		close(fd);
		return -EINVAL;
	}
	return new_handle(r, fd, n->drive);
}

static int op_create(struct reply *r, struct node *dir, const uint8_t *p, size_t len)
{
	const struct bfs_create_in *in = (const void *)p;
	const char *name;
	char *dp, *full;
	struct stat st;
	size_t n;
	int fd, dfd;

	if (len < sizeof(*in) || !(name = take_name(p + sizeof(*in), len - sizeof(*in), &n)))
		return -EINVAL;
	if (readonly(dir))
		return -EROFS;
	if ((dfd = dir_open(dir)) < 0)
		return dfd;
	fd = sys_openat2(dfd, name, (uint64_t)(open_flags(in->flags) | (int)(in->flags & O_EXCL) | O_CREAT | O_NOFOLLOW),
			 in->mode & ~in->umask & 07777);
	if (fd < 0) {
		int e = -errno;

		close(dfd);
		return e;
	}
	close(dfd);
	if (fstat(fd, &st) != 0 || !(dp = node_path(dir)) || !(full = join(dp, name))) {
		int e = errno ? -errno : -ENOENT;

		close(fd);
		return e;
	}
	free(dp);
	fill_entry(reply_room(r, sizeof(struct bfs_entry_out)), node_add(dir->drive, full, &st), &st);
	return new_handle(r, fd, dir->drive);
}

static int op_opendir(struct reply *r, struct node *n, uint64_t id)
{
	struct handle *h;
	struct bfs_open_out *o;
	DIR *d;
	struct dirent *de;
	size_t cap = 0;
	int fd;

	if (!S_ISDIR(n->type))
		return -ENOTDIR;
	if ((fd = node_open(n, O_RDONLY | O_DIRECTORY)) < 0)
		return fd;
	if (!(d = fdopendir(fd))) {
		int e = -errno;

		close(fd);
		return e;
	}
	h = xmalloc(sizeof(*h));
	memset(h, 0, sizeof(*h));
	h->fd = -1;
	h->drive = n->drive;
	/* a snapshot: offsets are indexes into it, stable whatever happens to the directory meanwhile */
	while ((de = readdir(d))) {
		if (!strcmp(de->d_name, ".") || !strcmp(de->d_name, ".."))
			continue;
		if (h->nents == cap) {
			cap = cap ? cap * 2 : 64;
			h->ents = realloc(h->ents, cap * sizeof(*h->ents));
			if (!h->ents)
				abort();
		}
		h->ents[h->nents].name = strdup(de->d_name);
		h->ents[h->nents].type = de->d_type;
		h->ents[h->nents].ino = de->d_ino;
		h->nents++;
	}
	closedir(d);
	h->dir = node_get(id);          /* held for READDIRPLUS's lookups */
	o = reply_room(r, sizeof(*o));
	memset(o, 0, sizeof(*o));
	o->fh = handle_add(h);
	return 0;
}

static int op_readdir(struct reply *r, const struct bfs_read_in *in, bool plus)
{
	struct handle *h = handle_get(in->fh);
	size_t size = in->size > BFS_MAX_IO ? BFS_MAX_IO : in->size, used = 0;

	if (!h)
		return -EBADF;
	if (!h->dir) {
		handle_put(h);
		return -ENOTDIR;
	}
	for (uint64_t i = in->offset; i < h->nents; i++) {
		const char *name = h->ents[i].name;
		size_t nl = strlen(name);
		size_t rec = plus ? BFS_DIRENTPLUS_SIZE(nl) : BFS_ALIGN(sizeof(struct bfs_dirent) + nl);
		struct bfs_dirent *de;
		uint8_t *p;

		if (used + rec > size)
			break;
		if (plus) {
			struct bfs_direntplus *dp;
			struct stat st;
			uint64_t id;

			if (lookup_at(h->dir, name, &id, &st) != 0)
				continue;       /* gone since the snapshot */
			p = reply_room(r, rec);
			memset(p, 0, rec);
			dp = (void *)p;
			fill_entry(&dp->entry_out, id, &st);
			de = &dp->dirent;
			de->ino = st.st_ino;
			de->type = (unsigned int)IFTODT(st.st_mode);
			memcpy(p + sizeof(*dp), name, nl);
		} else {
			p = reply_room(r, rec);
			memset(p, 0, rec);
			de = (void *)p;
			de->ino = h->ents[i].ino;
			de->type = h->ents[i].type;
			memcpy(p + sizeof(*de), name, nl);
		}
		de->off = i + 1;
		de->namelen = (unsigned int)nl;
		used += rec;
	}
	handle_put(h);
	return 0;
}

static int op_read(struct reply *r, const struct bfs_read_in *in)
{
	struct handle *h = handle_get(in->fh);
	size_t size = in->size > BFS_MAX_IO ? BFS_MAX_IO : in->size;
	ssize_t n;
	uint8_t *p;

	if (!h)
		return -EBADF;
	if (h->fd < 0) {
		handle_put(h);
		return -EISDIR;
	}
	p = reply_room(r, size);
	n = pread(h->fd, p, size, (off_t)in->offset);
	handle_put(h);
	if (n < 0)
		return -errno;
	r->len -= size - (size_t)n;
	return 0;
}

static int op_write(struct reply *r, const uint8_t *p, size_t len)
{
	const struct bfs_write_in *in = (const void *)p;
	struct handle *h;
	struct bfs_write_out *o;
	ssize_t done;

	if (len < sizeof(*in) || in->size > len - sizeof(*in) || in->size > BFS_MAX_IO)
		return -EINVAL;
	if (!(h = handle_get(in->fh)))
		return -EBADF;
	if (drives[h->drive].ro || h->fd < 0) {
		int e = h->fd < 0 ? -EISDIR : -EROFS;

		handle_put(h);
		return e;
	}
	done = pwrite(h->fd, p + sizeof(*in), in->size, (off_t)in->offset);
	handle_put(h);
	if (done < 0)
		return -errno;
	o = reply_room(r, sizeof(*o));
	memset(o, 0, sizeof(*o));
	o->size = (unsigned int)done;
	return 0;
}

static int op_statfs(struct reply *r, struct node *n)
{
	struct statfs sf;
	struct bfs_kstatfs *o;

	if (fstatfs(drives[n->drive].rootfd, &sf) != 0)
		return -errno;
	o = reply_room(r, sizeof(*o));
	memset(o, 0, sizeof(*o));
	o->blocks = sf.f_blocks;
	o->bfree = sf.f_bfree;
	o->bavail = sf.f_bavail;
	o->files = sf.f_files;
	o->ffree = sf.f_ffree;
	o->bsize = (unsigned int)sf.f_bsize;
	o->namelen = (unsigned int)sf.f_namelen;
	o->frsize = (unsigned int)(sf.f_frsize ? sf.f_frsize : sf.f_bsize);
	if (o->ffree > o->files)
		o->files = o->ffree;    /* drvfs reports more free inodes than inodes; macOS's df then shows negative use */
	return 0;
}

static int op_fsync(const struct bfs_fsync_in *in)
{
	struct handle *h = handle_get(in->fh);
	int e = 0;

	if (!h)
		return -EBADF;
	if (h->fd >= 0 && fsync(h->fd) != 0)
		e = -errno;
	handle_put(h);
	return e;
}

static int op_init(struct reply *r, const struct bfs_init_in *in)
{
	struct bfs_init_out *o;

	if (in->major != BFS_MAJOR)
		return -EPROTO;
	o = reply_room(r, sizeof(*o));
	memset(o, 0, sizeof(*o));
	o->major = BFS_MAJOR;
	o->minor = BFS_MINOR;
	o->max_readahead = BFS_MAX_IO;
	o->max_write = BFS_MAX_IO;
	o->time_gran = 100;             /* NTFS keeps 100 ns */
	o->max_pages = (unsigned short)(BFS_MAX_IO / 4096);
	return 0;
}

/* One request. Arguments are checked against the message's length before use. */
static void handle_request(const uint8_t *msg, size_t msglen, struct reply *r)
{
	const struct bfs_in_header *ih = (const void *)msg;
	const uint8_t *p = msg + sizeof(*ih);
	size_t len = msglen - sizeof(*ih);
	struct node *n = NULL;
	int e;

#define NEED(sz) do { if (len < (sz)) { e = -EINVAL; goto out; } } while (0)
	switch (ih->opcode) {
	case BFS_INIT:
		NEED(16);
		e = op_init(r, (const void *)p);
		goto out;
	case BFS_ATTACH:
		e = op_attach(r, p, len);
		goto out;
	case BFS_FORGET:
		r->none = true;
		if (len >= sizeof(struct bfs_forget_in))
			node_forget(ih->nodeid, ((const struct bfs_forget_in *)p)->nlookup);
		return;
	case BFS_BATCH_FORGET: {
		const struct bfs_batch_forget_in *in = (const void *)p;

		r->none = true;
		if (len < sizeof(*in) || in->count > (len - sizeof(*in)) / sizeof(struct bfs_forget_one))
			return;
		for (unsigned int i = 0; i < in->count; i++) {
			const struct bfs_forget_one *f = (const void *)(p + sizeof(*in) + i * sizeof(*f));

			node_forget(f->nodeid, f->nlookup);
		}
		return;
	}
	case BFS_READ:
		NEED(sizeof(struct bfs_read_in));
		e = op_read(r, (const void *)p);
		goto out;
	case BFS_WRITE:
		e = op_write(r, p, len);
		goto out;
	case BFS_READDIR:
	case BFS_READDIRPLUS:
		NEED(sizeof(struct bfs_read_in));
		e = op_readdir(r, (const void *)p, ih->opcode == BFS_READDIRPLUS);
		goto out;
	case BFS_RELEASE:
	case BFS_RELEASEDIR:
		NEED(sizeof(struct bfs_release_in));
		handle_release(((const struct bfs_release_in *)p)->fh);
		e = 0;
		goto out;
	case BFS_FSYNC:
		NEED(sizeof(struct bfs_fsync_in));
		e = op_fsync((const void *)p);
		goto out;
	case BFS_FLUSH:
		e = 0;
		goto out;
	default:
		break;
	}
	/* the rest work on a node */
	if (!(n = node_get(ih->nodeid))) {
		e = -ENOENT;
		goto out;
	}
	switch (ih->opcode) {
	case BFS_LOOKUP: {
		const char *name;
		size_t nl;

		e = (name = take_name(p, len, &nl)) ? reply_entry(r, n, name) : -EINVAL;
		break;
	}
	case BFS_GETATTR:
		e = op_getattr(r, n, len >= sizeof(struct bfs_getattr_in) ? (const void *)p : NULL);
		break;
	case BFS_SETATTR:
		NEED(sizeof(struct bfs_setattr_in));
		e = op_setattr(r, n, (const void *)p);
		break;
	case BFS_READLINK:
		e = op_readlink(r, n);
		break;
	case BFS_SYMLINK:
		e = op_symlink(r, n, p, len);
		break;
	case BFS_MKDIR:
		e = op_mkdir(r, n, p, len);
		break;
	case BFS_UNLINK:
		e = op_remove(n, p, len, 0);
		break;
	case BFS_RMDIR:
		e = op_remove(n, p, len, AT_REMOVEDIR);
		break;
	case BFS_RENAME:
		NEED(8);
		e = op_rename(n, *(const uint64_t *)p, 0, p + 8, len - 8);
		break;
	case BFS_RENAME2: {
		const struct bfs_rename2_in *in = (const void *)p;

		NEED(sizeof(*in));
		e = op_rename(n, in->newdir, in->flags, p + sizeof(*in), len - sizeof(*in));
		break;
	}
	case BFS_LINK:
		e = op_link(r, n, p, len);
		break;
	case BFS_OPEN:
		NEED(sizeof(struct bfs_open_in));
		e = op_open(r, n, (const void *)p);
		break;
	case BFS_CREATE:
		e = op_create(r, n, p, len);
		break;
	case BFS_OPENDIR:
		e = op_opendir(r, n, ih->nodeid);
		break;
	case BFS_STATFS:
		e = op_statfs(r, n);
		break;
	default:
		e = -ENOSYS;
		break;
	}
#undef NEED
out:
	if (n)
		node_put(n);
	if (e == -ENODATA)
		e = -ENOENT;            /* drvfs's answer for a file Windows is deleting */
	r->error = e;
	if (e)
		r->len = 0;
	if (verbose && e && e != -ENOENT)
		logf_("op %u node %llu: %s", ih->opcode, (unsigned long long)ih->nodeid, strerror(-e));
}

/* ---- the stream ---- */

static int chan = -1;                   /* the device, or a socket connection */
static bool socket_mode;
static pthread_mutex_t write_lock = PTHREAD_MUTEX_INITIALIZER;
static unsigned long gen;               /* the stream's generation: a reply of an older one is dropped */

struct req {
	struct req *next;
	unsigned long gen;
	size_t len;
	uint8_t msg[];
};

static pthread_mutex_t q_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t q_cond = PTHREAD_COND_INITIALIZER, idle_cond = PTHREAD_COND_INITIALIZER;
static struct req *q_head, **q_tail = &q_head;
static unsigned int q_busy;             /* requests queued or being carried out */

static void send_reply(unsigned long rgen, uint64_t unique, struct reply *r)
{
	struct bfs_out_header *oh;
	size_t total, padded, off = 0;

	reply_room(r, 0);
	oh = (void *)r->buf;
	total = sizeof(*oh) + r->len;
	padded = BFS_ALIGN(total);
	reply_room(r, padded - total);
	memset(r->buf + total, 0, padded - total);
	oh->len = (unsigned int)total;
	oh->error = r->error;
	oh->unique = unique;
	pthread_mutex_lock(&write_lock);
	if (rgen == gen && chan >= 0) {
		while (off < padded) {
			ssize_t n = socket_mode ? send(chan, r->buf + off, padded - off, MSG_NOSIGNAL)
						: write(chan, r->buf + off, padded - off);

			if (n < 0 && errno == EINTR)
				continue;
			if (n <= 0)
				break;  /* the stream ended or was reset: the reader sees it */
			off += (size_t)n;
		}
	}
	pthread_mutex_unlock(&write_lock);
}

static void *worker(void *unused)
{
	struct reply r = { 0 };

	(void)unused;
	for (;;) {
		struct req *q;

		pthread_mutex_lock(&q_lock);
		while (!q_head)
			pthread_cond_wait(&q_cond, &q_lock);
		q = q_head;
		q_head = q->next;
		if (!q_head)
			q_tail = &q_head;
		pthread_mutex_unlock(&q_lock);

		const struct bfs_in_header *ih = (const void *)q->msg;

		r.len = 0;
		r.error = 0;
		r.none = false;
		handle_request(q->msg, q->len, &r);
		if (!r.none)
			send_reply(q->gen, ih->unique, &r);
		free(q);
		pthread_mutex_lock(&q_lock);
		if (--q_busy == 0)
			pthread_cond_broadcast(&idle_cond);
		pthread_mutex_unlock(&q_lock);
	}
	return NULL;
}

static void enqueue(const uint8_t *msg, size_t len)
{
	struct req *q = xmalloc(sizeof(*q) + len);

	q->next = NULL;
	q->gen = gen;
	q->len = len;
	memcpy(q->msg, msg, len);
	pthread_mutex_lock(&q_lock);
	*q_tail = q;
	q_tail = &q->next;
	q_busy++;
	pthread_cond_signal(&q_cond);
	pthread_mutex_unlock(&q_lock);
}

/* A new stream: let the workers finish (their replies are dropped), then forget everything. */
static void new_stream(const char *why)
{
	pthread_mutex_lock(&write_lock);
	gen++;
	pthread_mutex_unlock(&write_lock);
	pthread_mutex_lock(&q_lock);
	while (q_busy)
		pthread_cond_wait(&idle_cond, &q_lock);
	pthread_mutex_unlock(&q_lock);
	pthread_mutex_lock(&nodes_lock);
	pthread_mutex_lock(&handles_lock);
	forget_everything();
	pthread_mutex_unlock(&handles_lock);
	pthread_mutex_unlock(&nodes_lock);
	logf_("new stream (%s)", why);
}

/* Reads the stream until it ends: 0 at its end, 1 when the device says a new stream begins, -1 when a request makes no
 * sense (the stream is lost). */
static int read_stream(void)
{
	static uint8_t buf[2 * MAX_MSG];
	size_t have = 0;

	for (;;) {
		ssize_t n = read(chan, buf + have, sizeof(buf) - have);
		size_t off = 0;

		if (n < 0 && errno == EINTR)
			continue;
		if (n < 0 && errno == ECONNRESET)
			return 1;
		if (n <= 0) {
			if (n < 0)
				logf_("read: %s", strerror(errno));
			return 0;
		}
		have += (size_t)n;
		while (have - off >= sizeof(struct bfs_in_header)) {
			const struct bfs_in_header *ih = (const void *)(buf + off);
			size_t len = ih->len, step = BFS_ALIGN(len);

			if (len < sizeof(*ih) || len > MAX_MSG) {
				logf_("bad request length %zu: the stream is lost", len);
				return -1;
			}
			if (have - off < step)
				break;
			enqueue(buf + off, len);
			off += step;
		}
		memmove(buf, buf + off, have - off);
		have -= off;
	}
}

static uid_t owner_uid(void)
{
	struct stat st;

	return ndrives && fstat(drives[0].rootfd, &st) == 0 ? st.st_uid : 65534;
}

static void drop_privileges(const char *user)
{
	uid_t uid = owner_uid();
	gid_t gid = uid;
	struct passwd *pw = user ? getpwnam(user) : getpwuid(uid);

	if (user && !pw) {
		logf_("no user %s", user);
		exit(2);
	}
	if (pw) {
		uid = pw->pw_uid;
		gid = pw->pw_gid;
	}
	if (uid == 0) {
		logf_("the drives belong to root: refusing to serve them as root (-u USER)");
		exit(2);
	}
	if ((pw ? initgroups(pw->pw_name, gid) : setgroups(0, NULL)) != 0 || setgid(gid) != 0 || setuid(uid) != 0) {
		logf_("cannot become uid %d: %s", (int)uid, strerror(errno));
		exit(2);
	}
	/* a process that changed its uid is not dumpable, and its /proc/self/fd would be root's: SETATTR's chmod and
	 * utimes name their confined descriptor there */
	prctl(PR_SET_DUMPABLE, 1, 0, 0, 0);
	logf_("serving as uid %d", (int)uid);
}

static void usage(void)
{
	fprintf(stderr, "usage: beringia-fsd [-v] [-j THREADS] [-u USER] [-d NAME=PATH[:ro]]... [-l SOCKET | DEVICE]\n");
	exit(2);
}

int main(int argc, char **argv)
{
	const char *device = "/dev/beringia-fs", *listen_path = NULL, *user = NULL;
	struct rlimit rl;
	int c, lfd = -1;

	while ((c = getopt(argc, argv, "vj:u:d:l:")) != -1) {
		switch (c) {
		case 'v':
			verbose = true;
			break;
		case 'j':
			nworkers = atoi(optarg);
			if (nworkers < 1 || nworkers > 64)
				usage();
			break;
		case 'u':
			user = optarg;
			break;
		case 'd': {
			char *eq = strchr(optarg, '='), *ro;
			bool readonly_ = false;

			if (!eq)
				usage();
			*eq = 0;
			ro = strrchr(eq + 1, ':');
			if (ro && !strcmp(ro, ":ro")) {
				*ro = 0;
				readonly_ = true;
			}
			if (add_drive(optarg, eq + 1, readonly_) != 0)
				return 2;
			break;
		}
		case 'l':
			listen_path = optarg;
			break;
		default:
			usage();
		}
	}
	if (optind < argc)
		device = argv[optind++];
	if (optind < argc)
		usage();
	setvbuf(stderr, NULL, _IOLBF, 0);
	signal(SIGPIPE, SIG_IGN);
	if (!ndrives)
		find_drvfs();
	if (!ndrives) {
		logf_("no drives (-d NAME=PATH, or drvfs mounts in /proc/mounts)");
		return 2;
	}
	/* one descriptor per node: as many as the system lets this process have */
	if (getrlimit(RLIMIT_NOFILE, &rl) == 0) {
		rl.rlim_cur = rl.rlim_max;
		setrlimit(RLIMIT_NOFILE, &rl);
	}
	if (listen_path) {
		struct sockaddr_un sa = { .sun_family = AF_UNIX };

		socket_mode = true;
		if (strlen(listen_path) >= sizeof(sa.sun_path))
			usage();
		strcpy(sa.sun_path, listen_path);
		unlink(listen_path);
		lfd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
		if (lfd < 0 || bind(lfd, (struct sockaddr *)&sa, sizeof(sa)) != 0 || listen(lfd, 4) != 0) {
			logf_("cannot listen on %s: %s", listen_path, strerror(errno));
			return 2;
		}
	} else {
		chan = open(device, O_RDWR | O_CLOEXEC);
		if (chan < 0) {
			logf_("cannot open %s: %s", device, strerror(errno));
			return 2;
		}
	}
	if (geteuid() == 0)
		drop_privileges(user);
	roots_add();
	for (int i = 0; i < nworkers; i++) {
		pthread_t t;

		if (pthread_create(&t, NULL, worker, NULL) != 0) {
			logf_("pthread_create: %s", strerror(errno));
			return 1;
		}
		pthread_detach(t);
	}
	logf_("serving %d drive%s on %s with %d workers", ndrives, ndrives == 1 ? "" : "s",
	      listen_path ? listen_path : device, nworkers);
	for (;;) {
		if (socket_mode) {
			int fd = accept4(lfd, NULL, NULL, SOCK_CLOEXEC);

			if (fd < 0) {
				if (errno == EINTR)
					continue;
				logf_("accept: %s", strerror(errno));
				return 1;
			}
			pthread_mutex_lock(&write_lock);
			chan = fd;
			pthread_mutex_unlock(&write_lock);
			read_stream();
			new_stream("the connection closed");
			pthread_mutex_lock(&write_lock);
			close(chan);
			chan = -1;
			pthread_mutex_unlock(&write_lock);
		} else {
			int r = read_stream();

			if (r == 1) {
				new_stream("the guest's ring was opened again");
				continue;
			}
			if (r == 0) {
				logf_("the device closed: exiting");
				return 0;
			}
			/* lost framing: letting go of the device makes the host forget the ring; the kext then fails what
			 * was in flight and opens a new one, which this server serves from its start */
			pthread_mutex_lock(&write_lock);
			close(chan);
			chan = open(device, O_RDWR | O_CLOEXEC);
			pthread_mutex_unlock(&write_lock);
			if (chan < 0) {
				logf_("cannot open %s again: %s", device, strerror(errno));
				return 1;
			}
			new_stream("a bad request: the device was opened again");
		}
	}
}
