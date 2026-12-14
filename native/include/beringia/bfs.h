/* SPDX-License-Identifier: MIT */
/*
 * BeringiaFS's messages (docs/adr/0010-host-filesystem.md): FUSE's wire format, protocol 7.31, for the operations
 * BeringiaFS uses, plus one Beringia operation (BFS_ATTACH). Shared by the kext (native/macos/kexts/BeringiaFS) and the Linux
 * server (crates/fsd, beringia-fsd); includes nothing. The layouts are FUSE's (written out here, not copied), so a
 * FUSE server could serve them.
 *
 * The stream. Requests go guest to host, replies host to guest, each a header and its arguments, back to back and
 * 8-byte aligned (BFS_ALIGN), in the ring of native/include/beringia/abi.h (BERINGIA_CALL_FS_OPEN). A request's
 * bfs_in_header.len and a reply's bfs_out_header.len count the whole message, header included, before alignment.
 * Replies come in any order; unique matches them to requests. FORGET and BATCH_FORGET have no reply.
 *
 * Node ids. The server chooses them. BFS_ATTACH returns a drive's root; every other id comes from LOOKUP, CREATE,
 * MKDIR, SYMLINK, LINK or READDIRPLUS, each of which adds one to the node's lookup count, and FORGET takes them back.
 * A node id is never reused while the stream lasts. Errors are negated Linux errno values (the kext translates them).
 */
#ifndef BERINGIA_BFS_H
#define BERINGIA_BFS_H

#define BFS_MAJOR               7
#define BFS_MINOR               31
#define BFS_ALIGN(n)            (((n) + 7u) & ~7u)
#define BFS_MAX_IO              (256u * 1024)    /* the most one READ or WRITE carries */
#define BFS_NAME_MAX            255
#define BFS_DRIVE_MAX           32

enum bfs_opcode {
	BFS_LOOKUP = 1,
	BFS_FORGET = 2,
	BFS_GETATTR = 3,
	BFS_SETATTR = 4,
	BFS_READLINK = 5,
	BFS_SYMLINK = 6,
	BFS_MKDIR = 9,
	BFS_UNLINK = 10,
	BFS_RMDIR = 11,
	BFS_RENAME = 12,
	BFS_LINK = 13,
	BFS_OPEN = 14,
	BFS_READ = 15,
	BFS_WRITE = 16,
	BFS_STATFS = 17,
	BFS_RELEASE = 18,
	BFS_FSYNC = 20,
	BFS_FLUSH = 25,
	BFS_INIT = 26,
	BFS_OPENDIR = 27,
	BFS_READDIR = 28,
	BFS_RELEASEDIR = 29,
	BFS_CREATE = 35,
	BFS_BATCH_FORGET = 42,
	BFS_READDIRPLUS = 44,
	BFS_RENAME2 = 45,
	/* Beringia's own */
	BFS_ATTACH = 4096,      /* name of a drive (NUL-terminated) -> struct bfs_attach_out */
};

struct bfs_attr {
	unsigned long long ino;
	unsigned long long size;
	unsigned long long blocks;
	unsigned long long atime;
	unsigned long long mtime;
	unsigned long long ctime;
	unsigned int atimensec;
	unsigned int mtimensec;
	unsigned int ctimensec;
	unsigned int mode;              /* Linux's S_IF* and permission bits (the same values as macOS's) */
	unsigned int nlink;
	unsigned int uid;
	unsigned int gid;
	unsigned int rdev;
	unsigned int blksize;
	unsigned int flags;
};

struct bfs_in_header {
	unsigned int len;
	unsigned int opcode;
	unsigned long long unique;
	unsigned long long nodeid;
	unsigned int uid;
	unsigned int gid;
	unsigned int pid;
	unsigned short total_extlen;
	unsigned short padding;
};

struct bfs_out_header {
	unsigned int len;
	int error;                      /* 0 or a negated Linux errno */
	unsigned long long unique;
};

struct bfs_entry_out {
	unsigned long long nodeid;
	unsigned long long generation;
	unsigned long long entry_valid; /* seconds the name may be cached */
	unsigned long long attr_valid;  /* seconds the attributes may be cached */
	unsigned int entry_valid_nsec;
	unsigned int attr_valid_nsec;
	struct bfs_attr attr;
};

struct bfs_attr_out {
	unsigned long long attr_valid;
	unsigned int attr_valid_nsec;
	unsigned int dummy;
	struct bfs_attr attr;
};

struct bfs_getattr_in {
	unsigned int getattr_flags;
	unsigned int dummy;
	unsigned long long fh;
};

#define BFS_FATTR_MODE          (1u << 0)
#define BFS_FATTR_UID           (1u << 1)
#define BFS_FATTR_GID           (1u << 2)
#define BFS_FATTR_SIZE          (1u << 3)
#define BFS_FATTR_ATIME         (1u << 4)
#define BFS_FATTR_MTIME         (1u << 5)
#define BFS_FATTR_FH            (1u << 6)
#define BFS_FATTR_ATIME_NOW     (1u << 7)
#define BFS_FATTR_MTIME_NOW     (1u << 8)

struct bfs_setattr_in {
	unsigned int valid;             /* BFS_FATTR_* */
	unsigned int padding;
	unsigned long long fh;
	unsigned long long size;
	unsigned long long lock_owner;
	unsigned long long atime;
	unsigned long long mtime;
	unsigned long long ctime;
	unsigned int atimensec;
	unsigned int mtimensec;
	unsigned int ctimensec;
	unsigned int mode;
	unsigned int unused4;
	unsigned int uid;
	unsigned int gid;
	unsigned int unused5;
};

/* OPEN, OPENDIR: flags are Linux's O_* access mode and O_APPEND, O_TRUNC */
struct bfs_open_in {
	unsigned int flags;
	unsigned int open_flags;
};

struct bfs_open_out {
	unsigned long long fh;
	unsigned int open_flags;
	unsigned int padding;
};

struct bfs_release_in {
	unsigned long long fh;
	unsigned int flags;
	unsigned int release_flags;
	unsigned long long lock_owner;
};

/* READ, READDIR, READDIRPLUS (offset: the index of the next entry; 0 is the start), WRITE */
struct bfs_read_in {
	unsigned long long fh;
	unsigned long long offset;
	unsigned int size;
	unsigned int read_flags;
	unsigned long long lock_owner;
	unsigned int flags;
	unsigned int padding;
};

struct bfs_write_in {
	unsigned long long fh;
	unsigned long long offset;
	unsigned int size;
	unsigned int write_flags;
	unsigned long long lock_owner;
	unsigned int flags;
	unsigned int padding;
};

struct bfs_write_out {
	unsigned int size;
	unsigned int padding;
};

struct bfs_mkdir_in {
	unsigned int mode;
	unsigned int umask;
};

struct bfs_create_in {
	unsigned int flags;             /* Linux O_* (O_CREAT implied; O_EXCL honoured) */
	unsigned int mode;
	unsigned int umask;
	unsigned int open_flags;
};

/* RENAME2 flags are Linux's renameat2 flags */
#define BFS_RENAME_NOREPLACE    (1u << 0)
#define BFS_RENAME_EXCHANGE     (1u << 1)

struct bfs_rename2_in {
	unsigned long long newdir;
	unsigned int flags;
	unsigned int padding;
};

struct bfs_link_in {
	unsigned long long oldnodeid;
};

struct bfs_fsync_in {
	unsigned long long fh;
	unsigned int fsync_flags;
	unsigned int padding;
};

struct bfs_forget_in {
	unsigned long long nlookup;
};

struct bfs_forget_one {
	unsigned long long nodeid;
	unsigned long long nlookup;
};

struct bfs_batch_forget_in {
	unsigned int count;
	unsigned int dummy;
};

struct bfs_kstatfs {
	unsigned long long blocks;
	unsigned long long bfree;
	unsigned long long bavail;
	unsigned long long files;
	unsigned long long ffree;
	unsigned int bsize;
	unsigned int namelen;
	unsigned int frsize;
	unsigned int padding;
	unsigned int spare[6];
};

struct bfs_init_in {
	unsigned int major;
	unsigned int minor;
	unsigned int max_readahead;
	unsigned int flags;
};

struct bfs_init_out {
	unsigned int major;
	unsigned int minor;
	unsigned int max_readahead;
	unsigned int flags;
	unsigned short max_background;
	unsigned short congestion_threshold;
	unsigned int max_write;
	unsigned int time_gran;
	unsigned short max_pages;
	unsigned short map_alignment;
	unsigned int flags2;
	unsigned int unused[7];
};

/* READDIRPLUS replies: records back to back, each a struct bfs_direntplus, the name (namelen bytes, no NUL) right
 * after it, padded to BFS_DIRENTPLUS_SIZE */
struct bfs_dirent {
	unsigned long long ino;
	unsigned long long off;         /* the offset that continues after this entry */
	unsigned int namelen;
	unsigned int type;              /* DT_* (the same values on Linux and macOS) */
};

struct bfs_direntplus {
	struct bfs_entry_out entry_out;
	struct bfs_dirent dirent;
};

#define BFS_DIRENTPLUS_SIZE(namelen) BFS_ALIGN((unsigned int)sizeof(struct bfs_direntplus) + (namelen))

#define BFS_ATTACH_READONLY     (1u << 0)

struct bfs_attach_out {
	unsigned long long root;        /* the drive's root node (its lookup count needs no FORGET) */
	unsigned int flags;             /* BFS_ATTACH_* */
	unsigned int drive;             /* the server's index of the drive */
	char linux_root[256];           /* the drive's root on Linux (NUL-terminated), to translate absolute links */
	struct bfs_attr attr;
};

#endif /* BERINGIA_BFS_H */
