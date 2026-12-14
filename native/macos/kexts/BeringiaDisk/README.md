# BeringiaDisk

`BeringiaDisk` is an `IOBlockStorageDevice` backed by one raw host file. It is
synchronous by design: an `IOLock` serializes requests, each request finishes in
the host before its IOKit completion runs, and a 1 MiB bounce buffer avoids
passing arbitrary XNU virtual addresses to Linux.

Apple's `IOBlockStorageDriver` attaches to the device and publishes the whole
`IOMedia`. The driver gets a 512-byte block size, the maximum valid block from
the host file size, media-present/fixed-media state, the read-only flag, and no
volatile write cache. The device also says it is internal and gives Beringia
vendor/product characteristics. It names no interconnect type: a disk that says
"Virtual Interface" is a disk image to apfs.kext and to libignition, and macOS
then boots by its disk-image path instead of an installed system's
(`docs/research/2026-12-12-image-builder-phase0.md`, S3). Apple's GPT scheme can then publish
partition media with their content types, and APFS/HFS can probe those media in
the normal way. Use a raw whole-disk GPT image for a normal macOS system disk,
not a compressed DMG. The file size must be a nonzero multiple of 512 bytes.

## Host-call ABI

The layout is in `native/include/beringia/abi.h` and remains **ABI version 1**.
Calls 34 and 35 were already reserved with these structures; this implementation
fills in their semantics without changing the shared-memory layout or call
numbers. `a2` is zero for both calls. The host-call transport returns zero when
a request was processed, or `-EFAULT` when the request structure's physical
address itself is invalid.

* **35, `BERINGIA_CALL_BLOCK_INFO`**: `a1` is the physical address of
  `struct beringia_block_info`. The caller supplies `unit` (only unit 0 exists);
  the host fills `block_size = 512`, `size` in bytes (`0` means not configured),
  and `read_only`.
* **34, `BERINGIA_CALL_BLOCK_RW`**: `a1` is the physical address of
  `struct beringia_block_req`. `unit` is 0; `write` is
  `BERINGIA_BLOCK_READ` (0), `BERINGIA_BLOCK_WRITE` (1), or
  `BERINGIA_BLOCK_FLUSH` (2). For read/write, `offset` is a byte offset and up
  to 16 `{pa,len}` segments describe contiguous data in device order. On return,
  `result` is the total byte count or a negative Linux errno. Flush has no
  segments and returns `result = 0` on success.

The loader appends `beringia_hc=0x...` to XNU's command line. It is the same host
entry virtual address written to `beringia_hook`. BeringiaDisk reads it through
the exported `PE_parse_boot_argn` KPI and uses a three-argument SysV call stub
identical to `osfmk/x86_64/beringia.c`. This avoids importing `_beringia_call`,
which is a kernel global but is **not** in a KPI export set.

When the kernel has `beringia_call_away` (hosted XNU patch), the loader also
appends `beringia_hca=0x...`, that function's address, and BeringiaDisk sends
its read, write, flush and unmap requests through it. A request is one
synchronous host call that waits for the I/O; while its CPU is in the host it
cannot answer a TLB shootdown, and without this every CPU that unmapped kernel
memory meanwhile waited for that I/O (5.4 s of waiting in the first 30 s of a
26.0 boot, 21 s on 26.5.1). `beringia_call_away` marks the CPU as one a
shootdown need not signal, as XNU's idle path does, and takes the queued
flushes on return. Without the boot-arg the kext calls the host directly.

The kext allocates one physically contiguous `IOBufferMemoryDescriptor`: a
4096-byte request page followed by the bounce buffer. `getPhysicalSegment(...,
kIOMemoryMapperNone)` supplies their real physical addresses. A single lock
protects both areas. The host validates every range with `bh_phys` before a
write, temporarily restores Linux interrupts/preemption around sleeping file
I/O, and closes the file only after all hosted CPUs stop.

**Durability:** positional `kernel_read`/`kernel_write` calls are synchronous
with respect to Linux and subsequent guest reads, but a completed write is only
in the host's page cache. The kext therefore reports a (volatile) write cache,
and `BERINGIA_BLOCK_FLUSH` (from `doSynchronize`) is an `fsync` of the image file
on the host (`bh_file_sync`), ordered after every write that completed before
it. APFS issues those flushes for its checkpoints. A WSL VM crash can still lose
writes that were not yet flushed, exactly like a power loss on a real disk with
a write cache. Force-unit-access attributes on individual writes are not
honoured yet. (Before 2026-11-27 the flush was not an fsync and the kext
reported no write cache, which told APFS its writes were already durable.)

## Loading at boot

`Info.plist` marks the bundle `Local-Root`, declares IOStorageFamily and the
IOKit/libkern/Mach KPIs, and has one personality with:

* `IOProviderClass = IOResources`
* `IOResourceMatch = IOKit`
* `IOClass = BeringiaDisk`

Once linked into the prelinked kernel, that personality loads and matches during
IOResources setup. `IOBlockStorageDevice` supplies the `device-type = Generic`
property used by Apple's `IOBlockStorageDriver` personality. BeringiaDisk delays
`registerService()` until the `IOBSD` resource appears (on a helper thread),
avoiding the early APFS/IOResources publication deadlock seen with immediate
registration. No user-space `kextload` is involved.

## Build

From the repository, with `local.env` selecting the Darwin toolchain, SDK and
KDK:

```bash
cd ~/Beringia
native/macos/kexts/BeringiaDisk/build.sh
```

Output:

```text
~/beringia-work/build/kexts/BeringiaDisk/BeringiaDisk.kext/
  Contents/Info.plist
  Contents/MacOS/BeringiaDisk
```

The script compiles for `x86_64-apple-macos26.0`, links with the same ld64 used
for XNU, checks the Mach header with LLVM objdump, and runs `kpibind.py
--strict`. An equivalent manual inspection is:

```bash
llvm-objdump-21 --macho --private-headers \
  ~/beringia-work/build/kexts/BeringiaDisk/BeringiaDisk.kext/Contents/MacOS/BeringiaDisk
python3 -I tools/kc/kpibind.py --strict \
  ~/beringia-work/build/kexts/BeringiaDisk/BeringiaDisk.kext/Contents/MacOS/BeringiaDisk \
  ~/beringia-work/build/kexts/BeringiaDisk/BeringiaDisk.kext/Contents/Info.plist \
  "$BERINGIA_KDK_EXTENSIONS" \
  ~/beringia-work/build/kexts/BeringiaDisk/BeringiaDisk.bound
```

## Link into the prelinked kernel

The current `scripts/kc/build.sh` prefixes every kext argument with
`BERINGIA_KDK_EXTENSIONS`, so pass the custom bundle as a relative path (it does
not yet accept an absolute bundle path). This is the exact APFS-plus-disk
invocation used to test injection:

```bash
cd ~/Beringia
. scripts/lib/env.sh
native/macos/kexts/BeringiaDisk/build.sh
mapfile -t apfs_kexts < <(
  python3 -I tools/kc/deps.py "$BERINGIA_KDK_EXTENSIONS" com.apple.filesystems.apfs
)
disk_kext=$(realpath --relative-to="$BERINGIA_KDK_EXTENSIONS" \
  "$BERINGIA_BUILD/kexts/BeringiaDisk/BeringiaDisk.kext")
scripts/kc/build.sh "${apfs_kexts[@]}" "$disk_kext"
```

The result is `$BERINGIA_BUILD/kc/prelinkedkernel`. For a full macOS boot, use
the same `"$disk_kext"` argument in your existing working security/APFS kext
list; the small APFS closure above is a link/storage test, not a replacement for
that full boot policy stack.

Rebuild the loader without loading it:

```bash
cd ~/Beringia
. scripts/lib/env.sh
make -C native/linux/loader KDIR="$LINUX_KDIR" -j"$BERINGIA_JOBS"
```

## Boot test (for the main engineer)

Set `BERINGIA_DISK` to a raw whole-disk image and use the new prelinked kernel:

```bash
cd ~/Beringia
. scripts/lib/env.sh
export BERINGIA_DISK=/absolute/path/to/raw-gpt-system.img
export BERINGIA_KERNEL="$BERINGIA_BUILD/kc/prelinkedkernel"
make -C native/linux/host KDIR="$LINUX_KDIR" -j"$BERINGIA_JOBS"
make -C native/linux/loader KDIR="$LINUX_KDIR" -j"$BERINGIA_JOBS"
```

After the normal host setup, load the modules with the disk argument (example,
to be run only by the engineer controlling boot tests):

```bash
insmod "$BERINGIA_ROOT/native/linux/host/beringia_host.ko" carve="$BERINGIA_CARVE"
insmod "$BERINGIA_ROOT/native/linux/loader/beringia_xnu.ko" \
  kernel="$BERINGIA_KERNEL" disk="$BERINGIA_DISK" \
  boot_args="-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 cpus=1 startup_debug=1"
```

`scripts/run/boot.sh` forwards `BERINGIA_DISK` to the loader's `disk=` parameter. The recovery container was booted
this way (replace the image with your own):

```bash
sudo env BERINGIA_NO_BUILD=1 \
  BERINGIA_KERNEL="$BERINGIA_BUILD/kc/prelinkedkernel" \
  BERINGIA_DISK=/absolute/path/to/x86_64SURamDisk.dmg \
  BERINGIA_BOOT_ARGS="-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 cpus=1 startup_debug=1 rd=disk0" \
  scripts/run/boot.sh 90
sudo scripts/run/stop.sh
```

Do not add `pmd0=`/`rd=md0` for this test. Let root-device discovery find the APFS system volume, or supply the `rd=`
identifier appropriate to the image. First try a writable scratch copy; the loader falls back to read-only if `O_RDWR`
fails and reports that explicitly.

Expected early evidence is the loader's `xnu: disk ... (block unit 0)` line and
`BeringiaDisk: ... blocks of 512 bytes`, followed by IOBlockStorageDriver media,
GPT partition, and APFS messages.

## Validation status

Build-time validation:

* the loader compiles successfully (its pre-existing `console_line` frame-size
  warning remains);
* the executable is a thin x86_64 `MH_KEXT_BUNDLE`;
* strict KPI binding reports zero unexported imports;
* OpenCore prelinked-kernel injection succeeds with IOStorageFamily and APFS.

Live-boot validation (`runs/20261127-011005` and `runs/20261127-012220`):

* the host-call handoff and physical bounce-buffer reads work: `BeringiaDisk: 524288 blocks of 512 bytes (256 MiB),
  writable` appears;
* IOBlockStorageDriver publishes the boot media, `rd=disk0` selects it, and APFS reports `mount-complete` for the
  recovery volume;
* after the separate UMIP and property-table fixes, launchd starts ramrod and syslogd. Its later reboot is caused by
  the missing target System volume, not by a disk failure.

Still to validate: sustained write correctness, flush durability to stable storage (the current flush is not an
`fsync`), and the read-only fallback. The M5 experiment log is
[../../../../docs/research/m5-userspace-bringup.md](../../../../docs/research/m5-userspace-bringup.md).
