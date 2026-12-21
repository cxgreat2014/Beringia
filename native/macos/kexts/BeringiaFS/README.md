<!-- SPDX-License-Identifier: APSL-2.0 -->
# BeringiaFS

The file system `beringiafs`: Windows drives, or folders on them, as macOS volumes
([ADR 0010](../../../../docs/adr/0010-host-filesystem.md), [tools/fs/README.md](../../../../tools/fs/README.md)). Every vnode
operation is a FUSE request (`native/include/beringia/bfs.h`) on one ring in XNU's RAM, registered with
`BERINGIA_CALL_FS_OPEN` (44; `_KICK` 45, `_CLOSE` 46); `native/linux/host/fs.c` hands it to `beringia-fsd` on Linux.

- **Start.** An IOService on `IOResources` (`IOBSD`), as the other Beringia kexts: it allocates the ring (a page of
  header and 1 MiB each way, physically contiguous), registers it with the host, starts the reply thread and calls
  `vfs_fsadd`. With a loader that lacks call 44 it registers nothing.
- **Requests.** A caller copies its request into the ring, kicks the host if it sleeps, and sleeps until the reply
  thread has copied the reply's payload into the caller's buffer (60 s at most). The reply thread runs only while
  requests are in flight, polling the ring 20 µs apart at first, up to 1 ms (device event bit 2 will wake it instead:
  `wakeup(&gT.wake)` from its handler). Uniques are never reused, so a late reply of an old ring matches nothing.
- **Server restarts.** A ring whose server went is replaced: what was in flight fails with `ENXIO`, and the volume's
  root is attached again on the new ring the next time it is crossed; vnodes of the old server answer `ESTALE`.
- **Vnodes.** One per server node, with attributes cached for a second and revalidated at every open, a lookup count
  given back at reclaim (`FORGET`), and no entries in XNU's name cache (`VNFS_NOCACHE | VNFS_CANTCACHE`).
- **Data.** `read` and `write` go to the server in requests of up to 256 KiB, without a copy in macOS; `mmap` goes
  through the UBC (`pagein`, `pageout`), and the two are kept coherent (dirty pages pushed before direct I/O, written
  ranges dropped after it, all cached pages dropped when an open sees the file changed).
- **Not supported:** extended attributes (`ENOTSUP`: XNU keeps them in `._` files), FIFOs, sockets and devices, and
  locks that Windows sees (`vfs_setlocklocal`: macOS's own).
- **Mounting.** `mount(2)` of `beringiafs` with `struct bfs_mount_args` (version 1, the drive's name, the user's uid and
  gid); `crates/guest-mount` (`beringia-mount`) does it at boot. The volume is `nosuid`, `nodev`, ignores ownership, and is not
  marked local (so Spotlight leaves it alone).

    native/macos/kexts/BeringiaFS/build.sh        # $BERINGIA_BUILD/kexts/BeringiaFS/BeringiaFS.kext
    beringia kc full         # the full-system KC with it

Validation: `beringia kc kpibind --strict` finds every import exported by its KPI libraries (383 imports). Run
`20261202-042207`: mounted at boot, reads, writes, create, rename, delete, changes made in Windows, a program run from
the volume, 64 MiB at 84.9 MB/s in and 44.0 MB/s out (tools/fs/README.md), and a clean unmount at the shutdown;
run `20261202-081547` again, at 91.5 and 48.3 MB/s. Not verified: Finder showing the volume (`open /Volumes/C` brought
Finder to the front without a window).
