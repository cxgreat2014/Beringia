<!-- SPDX-License-Identifier: GPL-2.0-only -->
# tools/fs: Windows folders in macOS without the network (BeringiaFS)

BeringiaFS shows Windows drives, or folders on them, as macOS volumes at `/Volumes/NAME`, the way WSL shows them at
`/mnt/c`: there at boot, readable and writable, without Samba or the network
([ADR 0010](../../docs/adr/0010-host-filesystem.md)).

| Part | Where | What |
|---|---|---|
| `BeringiaFS.kext` | `native/macos/kexts/BeringiaFS` | The file system `beringiafs` in macOS: vnode operations, each a FUSE request on a ring in XNU's RAM (calls 44-46) |
| `/dev/beringia-fs` | `native/linux/host/fs.c` | The ring as a byte stream for the server (instance 1: `/dev/beringia-fs1`) |
| `beringia-fsd` | `crates/fsd` ([README](../../crates/fsd/README.md)) | The Linux server: carries out each request on the drvfs folder, as the folder's owner, never root (`cargo xtask build --release`: `$BERINGIA_FSD`) |
| `beringia-mount` | `crates/guest-mount` | macOS's mount helper (replaced `tools/fs/beringia-mount.c` in migration step 7): mounts the drives at boot, unmounts them at the shutdown (`beringia image patch fs-mount` installs it) |
| `beringia-fs.sh` | `tools/fs/beringia-fs.sh` | Starts the server for a run (`up`, `down`, `status`) |
| `cargo xtask macos fs-mount` | `xtask/src/macos.rs` | Builds the mount helper (macOS) into `$BERINGIA_BUILD/fs` (or `$BERINGIA_FSD_OUT`) |

The protocol is FUSE 7.31 for the operations used, plus `BFS_ATTACH` (a drive by name), in
`native/include/beringia/bfs.h`; the ring is ADR 0008's layout (`native/include/beringia/abi.h`).

## How it behaves (and why)

- **Confinement.** A node is a path from its drive's root. Every operation opens what it works on from the root's
  descriptor with `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_XDEV)`, and names
  in requests are single components (no `/`, not `.` or `..`). No request makes the server follow a link or leave the
  drive; a link's target is only read, and macOS resolves it in its own namespace. Paths rather than descriptors
  because on drvfs a descriptor follows the name it was opened by (it fails after a rename).
- **Names and case.** Names go through as macOS gives them; drvfs keeps its mapping of the characters Windows forbids.
  The volume is case-insensitive and case-preserving, as `C:` is: two cases of a name are one node (one inode).
- **Owners and permissions.** Every file is the mounting user's (`MNT_IGNORE_OWNERSHIP`); the modes are drvfs's; what
  is allowed is what Windows allows the WSL user. `chown` succeeds and changes nothing.
- **Caching.** Attributes are cached for a second and revalidated at every open; names are not cached (every lookup
  asks the server), so a change made in Windows shows at the next lookup or open. File data is not cached by
  `read`/`write`; `mmap` (and running programs from the volume) goes through macOS's page cache.
- **Locks** (`flock`, `fcntl`) are macOS's own; Windows does not see them.
- **Extended attributes** are not supported: macOS keeps them in `._NAME` files, as on SMB to Windows.
- **Restarts.** If the server stops, what was in flight fails (`ENXIO`), the kext opens a fresh ring, and a new server
  serves it; nodes of the old server are stale (`ESTALE`) until looked up again from the volume's root.

## Use

```sh
cargo xtask build --release; cargo xtask macos fs-mount  # once: the server, then the mount helper
mkdir /mnt/c/Users/me/Desktop/shared                 # a folder to show to macOS
sudo BERINGIA_FS_DRIVES='C=/mnt/c/Users/me/Desktop/shared' beringia demo chrome
beringia exec ls -la /Volumes/C       # macOS sees it (or Finder: /Volumes/C)
sudo tools/fs/beringia-fs.sh status                  # the server, the device's counters, the log's end
```

`BERINGIA_FS_DRIVES` holds `NAME=PATH` entries separated by `;`, with `:ro` for read-only; `PATH` is a Linux path or a
Windows one (`C:/Users/me`). The image gets `beringia-mount` (`beringia image patch fs-mount`), which mounts each at
`/Volumes/NAME` once the server answers; the server starts with the network (`tools/fs/beringia-fs.sh up`) and ends
with the run.

## Tests

```sh
cargo test -p beringia-fsd -- --test-threads=1 --nocapture                                     # socket
BERINGIA_FS_TEST_ROOT=/mnt/c/Users/me/Desktop/fs-test cargo test -p beringia-fsd -- --test-threads=1   # drvfs
sudo tests/fs/run.sh /mnt/c/Users/me/Desktop/fs-test                                            # native/linux/host/fs.c
```

The protocol tests (`crates/fsd/tests/protocol.rs`, moved from `tests/fs/fstest.py` in migration step 4) make a folder per test, serve it with the server, and check through the protocol: the operations, errors, a
read-only drive, escapes (names with `..`, `/` or absolute paths; links to files and folders outside, relative and
absolute; a folder swapped for a link after its lookup), case, a renamed folder's children, a 64 MiB file each way compared
byte for byte, many files, eight threads racing renames, unlinks and creates, lookup counts, and a corrupt request.
`run.sh` does the same through `native/linux/host/fs.c` in a test module with a stand-in for the kext's ring (`tests/fs/kmod`).

Results (2026-12-02, this machine, the C server and `fstest.py`; the Rust server's figures: [crates/fsd](../../crates/fsd/README.md)):

| Where | Result |
|---|---|
| socket, ext4 | 15 of 15; 64 MiB at 1588 MB/s write, 700 MB/s read (4 requests in flight); 2000 files: 2964 creates/s, 11012 lookups/s; 45578 racing operations in 10 s |
| macOS, run `20261202-042207` (desktop configuration, a scratch folder on the Windows Desktop as `/Volumes/C`) | mounted at boot by `beringia-mount`; `ls`, reads, create, rename and delete (each seen on Linux), a file Windows made and then changed read anew, `/bin/echo` copied to the volume and run from it (mmap); 64 MiB Linux to macOS at 84.9 MB/s (`dd`), macOS to Linux at 44.0 MB/s (`cp`), SHA-256 equal both ways; unmounted cleanly at the shutdown. Samba's numbers on this machine: 35-38 MB/s (run `20261201-233146`) |
| macOS again, run `20261202-081547` (job `20261202-074905-fs-phase3b-214063`) | the same checks pass; 64 MiB in at 91.5 MB/s, out at 48.3 MB/s; the volume's root and `df` show real values. Finder: after `open /Volumes/C` in the user's session Finder came to the front but showed no window and no icon (screenshot): not verified |
| through `native/linux/host/fs.c` (`tests/fs/run.sh`, same job) | 15 of 15 on ext4 and on drvfs, the server started as root serves as uid 1000, no warning in Linux's log; 64 MiB at 129-131 MB/s write, 123-288 MB/s read through the stand-in kext (it polls every jiffy, so these and its 37-42 creates/s say more about the stand-in than the host) |
| socket, drvfs (a scratch folder on `C:`) | 15 of 15; 64 MiB at 381 MB/s write, 435 MB/s read; 500 files: 412 creates/s, 990 lookups/s, the listing with attributes in 0.39 s; case-insensitive; 20732 racing operations in 10 s |
