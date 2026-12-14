<!-- SPDX-License-Identifier: GPL-2.0-only -->
# crates/fsd: beringia-fsd, BeringiaFS's Linux server

`beringia-fsd` serves Windows drives (drvfs mounts such as `/mnt/c`), or folders on them, to the hosted macOS: requests
come from the kext's ring through `/dev/beringia-fs` (`native/linux/host/fs.c`) as FUSE messages
(`native/include/beringia/bfs.h`, bound in `crates/abi`), and each is carried out on the drive as the drive's owner,
never root. What BeringiaFS is and how it behaves: [tools/fs/README.md](../../tools/fs/README.md) and
[ADR 0010](../../docs/adr/0010-host-filesystem.md). It replaced `tools/fs/beringia-fsd.c` in migration step 4 with the
same options, log lines and behaviour.

    cargo xtask build --release          # $BERINGIA_BUILD/target/release/beringia-fsd ($BERINGIA_FSD)

    beringia-fsd [-v] [-j THREADS] [-u USER] [-d NAME=PATH[:ro]]... [-l SOCKET | DEVICE]

| File | What |
|---|---|
| `src/drives.rs` | `-d NAME=PATH[:ro]`, or every drvfs mount in `/proc/mounts` as its letter |
| `src/confine.rs` | Every path opened from the drive's root with `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_XDEV)`; a name in a request is one component |
| `src/nodes.rs` | One node per (drive, inode, type), holding a path that renames move and removals clear (paths, because on drvfs a descriptor follows its name) |
| `src/handles.rs` | Open files, and directory snapshots whose offsets are indexes |
| `src/ops.rs` | One function per opcode, named after the C server's `op_*` |
| `src/stream.rs` | One reader, `-j` workers (default 8), replies written whole under a lock; a new stream forgets everything once the workers are idle |
| `src/main.rs` | The options; started as root it drops to the drive's owner (`PR_SET_DUMPABLE` kept for `/proc/self/fd`) |

Tests: `cargo test -p beringia-fsd -- --test-threads=1` (units; `tests/protocol.rs`, the kext's side of the protocol in
`tests/common/client.rs` against a daemon of its own per test on a scratch folder). `BERINGIA_TEST_FSD=PROGRAM` runs them
on another build, `BERINGIA_FS_TEST_ROOT` puts the folders elsewhere (a Windows drive), `BERINGIA_FS_TEST_DEVICE=HOST,GUEST`
goes through `native/linux/host/fs.c` (`sudo tests/fs/run.sh`, which loads `tests/fs/kmod`).

On this machine (ext4, release build, 2026-12-14, against the C server it replaced, medians of three): a 64 MiB file
written at 2196 MB/s (C 2206) and read at 1530 MB/s (C 1364); 2000 files created at 4267/s (C 4105), looked up at
12938/s (C 13349); 96949 racing operations in 10 s (C 96749).
