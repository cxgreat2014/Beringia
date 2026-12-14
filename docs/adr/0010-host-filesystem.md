<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 0010 — Windows drives in macOS as `/Volumes/C`, `/Volumes/D`: a file system kext served from Linux over a ring

Status: accepted (2026-12-02), being implemented. Proposed 2026-12-01; the facts below marked as checked were checked
on this machine that day.

## Context

The user wants the Windows drives in the hosted macOS the way WSL shows them at `/mnt/c`: there without setup, as
`/Volumes/C`, `/Volumes/D`, in Finder, readable and writable, and without the network.

What exists or is being built:

- **Samba** (the apps agent, in progress): `smbd` on the Linux end of `beringia0` serves chosen Windows folders
  (default: the Desktop) with a password made for each run, and a LaunchDaemon in macOS mounts them with Apple's
  `smbfs` as `/Volumes/NAME`. It needs macOS's network up, and every operation crosses SMB3, TCP, the NAT link and
  BeringiaNet's polled host calls (a ping on `beringia0` takes 1.04 ms: ADR 0008).
- **The console channel** (`tools/beringia`, T7): a byte stream through the host, not meant for bulk data.
- **ADR 0008's GPU ring**: a page-aligned shared ring in XNU's RAM, mapped by a Linux daemon through a host device,
  with doorbells (a kext-only host call one way, device event bit 0 the other). Device event bit 2 is reserved there
  for a file system, and calls 44-47 are reserved in `abi.h`.

Facts checked:

- In WSL, `/mnt/c` is drvfs over 9p to a server in Windows: `C:\ on /mnt/c type 9p
  (rw,noatime,aname=drvfs;path=C:\;uid=1000;gid=1000;symlinkroot=/mnt/,cache=0x5,access=client,msize=65536,trans=fd,...)`.
  Any server on the Linux side ends at drvfs, and drvfs's semantics (case, permissions, names Windows forbids) bound
  what macOS can be shown.
- XNU file systems are kexts with vnode operations, registered with `vfs_fsadd` (`struct vfs_fsentry`: the vfsops, the
  `vnodeopv_desc` tables, a name, `VFS_TBL*` flags). Apple's `smbfs.kext` in the KDK has no IOKit personalities, and
  its 395 imports include `vfs_fsadd`, `vnode_create`, `cluster_read`/`_write`/`_pagein`/`_pageout`, `ubc_msync`,
  `ubc_setsize`, `cache_lookup`/`_enter` and `vnode_notify`. All of these are in `com.apple.kpi.bsd`
  (`config/BSDKernel.exports` of xnu-12377.1.9). `nfs.kext`, `webdav_fs.kext`, `msdosfs.kext` and `exfat.kext` have
  the same library set (`kpi.bsd`, `kpi.iokit`, `kpi.libkern`, `kpi.mach`, `kpi.private`, `kpi.unsupported`).
- A file system that answers `ENOTSUP` to `VNOP_SETXATTR`/`_GETXATTR` gets XNU's AppleDouble fallback
  (`bsd/vfs/vfs_xattr.c`, `default_setxattr`): extended attributes and resource forks go into `._NAME` files, as on
  FAT or an SMB server without streams.
- `MNT_IGNORE_OWNERSHIP` (`bsd/sys/mount.h`) makes the VFS present every object as the mounting user's.

Prior art: macFUSE (from osxfuse/fuse4x) is a vnode-ops kext whose server is a user-space process reached through a
character device; virtiofs runs the FUSE protocol over a shared ring to a host daemon (`virtiofsd`). Darling has no
counterpart (it runs on Linux's own VFS), and xnulinux has none (checked: no host file system in its tree at
`449d055`).

## Decision (proposed)

### Shape

Three parts, as virtiofs splits it:

1. **`BeringiaFS.kext`** (APSL, `kexts/BeringiaFS`), the file system type `beringiafs`. It registers with
   `vfs_fsadd` from an IOService started on `IOResources` (as the other Beringia kexts start in the prelinked kernel,
   without kextd), and implements the vnode operations: lookup, getattr/setattr, readdir, create, mkdir, remove,
   rmdir, rename, link, symlink/readlink, open/close, read/write through the cluster layer and the UBC, pagein/pageout
   and mmap, fsync, statfs, inactive/reclaim. Extended attributes answer `ENOTSUP`, so Finder's metadata takes the
   AppleDouble fallback.
2. **`beringia-fsd`**, a Linux user-space server (GPL; `tools/fs/` at first, `crates/fsd` since migration step 4). It maps the ring from `/dev/beringia-fs` (made
   by `beringia_host.ko`, as `/dev/beringia-gpu` is), carries out each request on the drvfs mounts, and answers. It
   runs as the WSL user who owns `/mnt/c` (uid 1000 here), never as root.
3. **Mounting**: a LaunchDaemon in macOS (`org.beringia.drives`, installed by an image patch) asks the kext for the
   drives the server offers, makes `/Volumes/C`, `/Volumes/D`, ... and mounts each with `mount -t beringiafs C
   /Volumes/C` for the console user (`beringia`), with `MNT_NOSUID | MNT_NODEV | MNT_IGNORE_OWNERSHIP`. It remounts
   after a server restart and unmounts at shutdown.

Why a user-space server on Linux, not file operations in the host module: a request can take milliseconds on drvfs
(9p to Windows), and a host call that waits for it holds a hosted CPU in the Linux world; path walks and credentials in
kernel code are where confinement bugs hide; a daemon can be restarted, run unprivileged, and be tested without macOS
(as the console channel's loopback test does).

### Host calls 44-47 and the ring

Not synchronous calls: a request waits for drvfs, and the waiting thread must sleep in XNU, not hold its CPU. The ring
of ADR 0008, reused:

| Call | Number | Arguments | Result |
|---|---|---|---|
| `BERINGIA_CALL_FS_OPEN` | 44 | a1 = PA of a `struct beringia_gpu_open`-shaped request (the ring's PA and size; out: id) | 0 or -errno |
| `BERINGIA_CALL_FS_KICK` | 45 | a1 = id: the guest produced requests or consumed replies | 0, or `-ENODEV` (the server is gone) |
| `BERINGIA_CALL_FS_CLOSE` | 46 | a1 = id | 0; never blocks |
| (reserved) | 47 | | a later bulk-copy call (below) |

- One ring for the whole file system (not one per mount): the header page and counters of `struct
  beringia_gpu_ring_hdr` with the magic `"BFRN"`, `data_size` 1 MiB each way, the same producer/consumer and sleeping
  flags, so an idle file system makes no host calls. The host wakes the kext with device event bit 2.
- The messages are FUSE's wire format (`fuse_in_header`, `fuse_out_header`, the opcodes LOOKUP, FORGET, GETATTR,
  SETATTR, READDIRPLUS, OPEN, READ, WRITE, CREATE, MKDIR, UNLINK, RMDIR, RENAME2, LINK, SYMLINK, READLINK, FSYNC,
  STATFS, RELEASE), one more opcode (`BERINGIA_FS_DRIVES`: the drive list), and FUSE's `unique` matching replies to
  sleeping requests. FUSE is specified, virtiofs runs it over a ring already, and a server can start from an existing
  FUSE pass-through (virtiofsd's has the sandboxing below).
- Data goes through the ring in the first version: a read or write of up to 256 KiB per request, several in flight. If
  measurements show the copy matters, call 47 lets the server hand the host a buffer to copy straight into the UBC
  pages the request named (the host checks every physical address against the request), without giving the daemon
  any view of XNU's memory.
- Per instance as ADR 0009 defines (one `/dev/beringia-fs` and one server per hosted macOS).

### Paths, names, permissions and case, against drvfs and `/mnt/c`

| Aspect | `/mnt/c` in WSL (drvfs) | `/Volumes/C` (proposed) |
|---|---|---|
| Root | `C:\` | the same drvfs mount, `/mnt/c`; the server offers every drvfs mount it finds in `/proc/mounts`, or `BERINGIA_DRIVES` (`c,d`, `c:ro`, `none`) |
| Case | case-insensitive and case-preserving per directory (Windows' per-directory flag) | reported as case-insensitive, case-preserving (`VOL_CAP_FMT_CASE_SENSITIVE` off), macOS's default too; a directory Windows made case-sensitive behaves so, as in WSL |
| Names | UTF-8 to UTF-16; characters Windows forbids (`\ : * ? " < > \|`, trailing dots and spaces) mapped to private-use code points | passed through to drvfs, which keeps its mapping, so a name made in macOS reads the same in WSL; names go to the server in NFC (what Windows programs make) and come back as stored |
| Owner and mode | all files the mounting uid's, modes synthesized (no `metadata` option here) | all files the console user's (`MNT_IGNORE_OWNERSHIP`), the modes the server reports; `chmod` and `chown` succeed and change nothing, as on SMB to Windows |
| Access checks | Windows' ACLs, as the Windows user behind WSL | the same: the server's calls are that user's, and `EACCES` from Windows comes through; root in macOS has no more rights there than that user |
| Symlinks | Windows and WSL symlinks; absolute targets under `/mnt/` (`symlinkroot`) | readlink gives targets with `/mnt/c/` turned into `/Volumes/C/`; macOS resolves them in its own namespace. The server itself never follows a link (below) |
| Hard links, file ids | NTFS hard links; `st_ino` is the NTFS file id | supported; the file id is the vnode's `va_fileid` (stable, so Finder's aliases hold) |
| Special files | FIFOs and sockets only with `metadata` | refused (`ENOTSUP`) |
| Extended attributes | none | AppleDouble `._` files (XNU's fallback), as on SMB to Windows |
| Times | NTFS's, 100 ns, with birth time | the same, birth time included |

### Locking

- **In the kext**: a vnode table keyed by file id under one mutex per mount, with an in-progress marker so two lookups
  never make two vnodes for one file (as nfs and smbfs do); a per-node rwlock for size and attributes; no lock held
  while a request sleeps except the node's own. The lock order is mount table, then node; `rename` locks its two
  directories by file id order.
- **File locks** (`flock`, `fcntl`, `O_EXLOCK`): local to macOS, through the VFS's own advisory lock manager. drvfs
  gives Linux no Windows byte-range locks, so a Windows program does not see them; a file Windows holds open without
  sharing fails in macOS with `EACCES` or `EBUSY`, as in WSL.

### Caching and coherency with changes made in Windows

drvfs reports no change notifications: 9p has none, and inotify on `/mnt/c` is known not to see changes made in
Windows (WSL 2's documented limitation; not checked here). So the proposal is NFS's model:

- Attributes and directory entries are cached for 1 s, and revalidated at every open (close-to-open consistency): a
  changed size or modification time drops the file's cached pages (`ubc_msync` with invalidate) and its directory's name
  cache entries. Negative lookups are not cached.
- File data is cached in the UBC while a file is open; written data reaches the server by `fsync` and at the last
  close.
- So a Finder window on `/Volumes/C` does not refresh by itself when Windows changes the folder, as with SMB without
  change notification. A later stage can watch folders from Windows (`ReadDirectoryChangesW` through WSL's interop),
  turn changes into device events and `vnode_notify`.
- A server restart: requests in flight fail with `EIO`, the kext keeps its vnodes and revalidates them, the mounts stay.

### Performance targets, against the Samba version

Measured with the same files from inside macOS (`beringia exec`), and drvfs from Linux as the ceiling. Stage 0
measures all three; these targets are to be confirmed against those numbers.

| Workload | Target |
|---|---|
| Sequential read of a 1 GiB file Windows has cached | at least 1.5 times Samba, at least half of drvfs from Linux |
| Sequential write of 1 GiB | at least 1.5 times Samba |
| `find` with `stat` over 10 000 files | at least 2 times Samba |
| `ls -l` of a 1000-entry directory | under 0.5 s (READDIRPLUS: names with attributes, one request per batch) |
| `stat` of a file whose attributes are cached | no request at all |
| An idle mount | no host call |

The reasoning: both routes end at drvfs; Samba adds SMB3, TCP, NAT and BeringiaNet's polling (1 ms when busy, 10 ms
idle, per round trip), which the ring's doorbells avoid. Metadata, a round trip per operation, gains most.

### Security

- The server runs as the drives' WSL user, never root. It opens each drive's root once and resolves every path with
  `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS)` from that root, so no request reaches a file
  outside the drives it serves, through `..` or a link. It copies each request out of the ring before checking it (the
  ring is in XNU's memory) and checks lengths, offsets and names (no `/`, no NUL, not `.` or `..`).
- The trust boundary is the one WSL has: every macOS process that can read `/Volumes/C` reads what the Windows user
  can, like every Linux process with `/mnt/c`. Read-only drives (`c:ro`) and no drives (`none`) are configurations of
  the server.
- The guest kernel itself is trusted as far as the host is concerned (it runs in Linux's ring 0); the checks protect
  against bugs and against requests built from macOS user input, not against a hostile XNU.
- No listening socket and no password, unlike Samba.
- The mounts are `nosuid` and `nodev`; executables run (scripts on `C:` are a use case), and Gatekeeper's quarantine
  applies only to files that carry the attribute.

### Plan

0. Baselines: drvfs from Linux, and the Samba version from macOS, for the workloads above.
1. Read-only: the ring, `/dev/beringia-fs`, the server's LOOKUP, GETATTR, READDIRPLUS, OPEN, READ, RELEASE, STATFS;
   the kext's lookup, getattr, readdir, read and the mounting daemon. Finder browses `/Volumes/C`.
2. Writing: CREATE, WRITE, SETATTR, MKDIR, UNLINK, RMDIR, RENAME2, LINK, SYMLINK, FSYNC; the attribute cache and
   close-to-open revalidation.
3. mmap (pagein/pageout), the AppleDouble behaviour with Finder, locks, then the measured optimizations (call 47,
   batching, read-ahead).

### As implemented (2026-12-02)

Three details changed while building it; the rest is as above.

- **The server does not map the ring.** It reads requests from `/dev/beringia-fs` and writes replies to it, and
  `host/fs.c` copies between the ring and the server's buffers under its lock. The server never has a view of XNU's
  memory, and nothing touches a ring once the guest closed it, at the cost of one more copy (measured in
  `tools/fs/README.md`).
- **Nodes are paths, not descriptors.** On drvfs an `O_PATH` descriptor follows the name it was opened by: after a
  rename it fails with `ENOENT` (checked 2026-12-02). So a node is a path from the drive's root, renames move the
  table's paths, and every operation opens what it needs from the root's descriptor with
  `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_XDEV)`. One node per NTFS file
  id, so other cases of a name are the same node.
- **Data goes straight to the server.** `read` and `write` are requests of up to 256 KiB, with no copy kept in macOS;
  only `mmap` goes through the UBC (pagein, pageout). Dirty mapped pages are pushed before a direct read or write,
  and a write drops the pages it covers, so both views agree. The cluster layer can come later if numbers ask for it.

Measured (runs `20261202-042207` and `20261202-081547`, one copy each way of a 64 MiB file from inside macOS, a scratch
folder on the Windows Desktop): 84.9 and 91.5 MB/s into macOS, 44.0 and 48.3 MB/s out of it, against Samba's 35-38 MB/s
on this machine (run `20261201-233146`). The metadata targets above are not measured yet.

## Alternatives

- **Samba** (being built): Apple's own smbfs, no kernel work, but it needs the network up, a password, and pays SMB and
  the polled link on every operation; it shares folders, not drives. It stays as the fallback and the baseline.
- **NFS from Linux over `beringia0`**: Apple's nfs.kext, the same dependence on the network, and NFSv3 has no notion
  of case-insensitive names.
- **FSKit in macOS** (user-space file systems): an app extension that must be signed and enabled by the user, and it
  still needs a transport out of macOS (a kext or the network).
- **File operations in `beringia_host.ko`**: one hop less, but blocking in the host-call context, path resolution and
  credentials in kernel code, and no restart. Rejected.
- **9p from macOS to Windows' drvfs server**: that server is reachable only from the WSL VM's own Linux; a proxy would
  be the user-space server above with a worse protocol for macOS.
- **macFUSE in macOS with a server that talks over the console channel**: a closed-source kext that the user must
  approve, two user-space hops and a byte stream not made for bulk data.

## Consequences

- A new kext, a new host device (`/dev/beringia-fs`) and its ring, calls 44-46 (47 reserved), device event bit 2, a
  Linux daemon per run, and a LaunchDaemon in the image.
- Windows drives fill with `._` files where Finder stores metadata, as with SMB to Windows.
- Changes made in Windows show in macOS after at most a second, or at the next open; Finder windows do not refresh by
  themselves until the change-notification stage.

## Open questions

- Does Finder show a volume of a non-network file system without `MNT_LOCAL` in its sidebar and on the desktop, and
  does Spotlight leave it alone? (`MNT_LOCAL` would invite Spotlight to index whole Windows drives.)
- Can the kext be derived from osxfuse 3.x's (fuse4x lineage), and under which licence is that code? Its vnode
  operations are FUSE-speaking already; only the transport would change.
- Does XNU's name cache need anything for a case-insensitive file system that is not HFS or APFS, or is not caching
  negative entries and purging on rename enough?
- Names made in Windows in NFD (rare) against names macOS looks up in NFC: is a second lookup in the other form needed?
- How much does a 1 s attribute cache cost against drvfs's own `cache=0x5`, and should it be 3 s as NFS's minimum?
