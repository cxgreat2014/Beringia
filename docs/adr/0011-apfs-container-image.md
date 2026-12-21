<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 0011 — The system image as an APFS container with a volume group, built by a script

Status: proposed (2026-12-02; T22)

## Context

### What we boot today

The golden image (`system.cryptex.img`, 40 GiB sparse) is **one APFS container with one volume**, `BeringiaSystem`,
role 0 (none), not in a volume group, unencrypted (read from the image: container xid 1076, the volume superblock's
`apfs_role` 0, `apfs_fs_flags` 1). It was made by hand during M5:

- `mkapfs` (apfsprogs 0.2.1) made the container and its one volume, which is all apfsprogs can make;
- the 25A353 OTA's system tree was extracted on ext4 and copied in through linux-apfs-rw (0.3.22);
- `tools/disk/mtree.py --fix-hardlinks` put back 23 427 hard-linked names the extraction lost;
- the OS cryptex's files were merged into the same volume, without a single symlink (25 frameworks lost theirs:
  `tools/disk/framework-links.py` puts them back on each run's copy);
- the App cryptex (Safari) is copied in on each run's copy (`tools/disk/app-cryptex.sh`).

So the System, the Data, the Preboot and the VM content of a real Mac all live in one writable volume. That was the
quickest way to a booting userspace, and it still costs:

| Stopgap | Why it is needed with one volume |
|---|---|
| `CSR_ALLOW_UNRESTRICTED_FS` (loader, `csrActiveConfig` 0x6f) | nothing on the volume has the SIP flags a sealed System has; the shared region refuses the dyld cache without it. The container's System volume has them since the root-fix plan's Task 9 (`tools/disk/rootless.py`); 0x2 stays for user space ([current-issues.md](../current-issues.md)) |
| the Preboot hide, `beringia_hide_preboot=1` (two hosted patches, formerly numbered 0039 and 0049; removed in the root-fix plan's Task 5) | `/System/Volumes/Preboot` is a plain directory; CarbonCore and cryptexd treat a directory there that is not a Preboot volume as fatal |
| `framework-links.py`, `app-cryptex.sh` per run | the cryptexes are not grafted from Preboot; their content was merged by hand, the App cryptex not at all |
| mds crash loop with any later mount | mds cannot make its record of "the boot data disk" ("Couldn't create MDSDisk for boot data disk", then an assertion in `MDSDiskStorePolicy.m:608`) whenever a volume appears: 10 times in 11 minutes with a Windows folder mounted (run `20261202-022914`). Spotlight's `ExternalVolumesIgnore` and a `nobrowse` mount do not help |
| no `/System/Volumes/Data`, no firmlinks | anything that asks for the Data volume of the boot volume group finds none |

mds is a DSMOS-protected binary (its `__TEXT` has `SG_PROTECTED_VERSION_1`), so it cannot be read without the DSMOS
key, which this project never reads: what it wants is inferred from its log and from what a real Mac has.

### What macOS 26 expects

- **One APFS container** with a **volume group**: a **System** volume (role System, 0x1) and a **Data** volume (role
  Data, 0x40) with the same `apfs_volume_group_id`, the container's volume-group feature, and in the System volume the
  directories of `/usr/share/firmlinks` (`/Applications`, `/Library`, `/Users`, `/private`, `/usr/local`, `/Volumes`,
  ... 18 paths in 25A353) as firmlinks (the `com.apple.fs.firmlink` extended attribute, as the OTA's
  `firmlinks_payload` carries them) into the Data volume, which is mounted at `/System/Volumes/Data`.
- A **Preboot** volume (role Preboot, 0x10), mounted at `/System/Volumes/Preboot`: per volume group
  `<group UUID>/` with the boot files, and `Cryptexes/OS` and `Cryptexes/App`, which `/System/Cryptexes/{OS,App}` link
  to and cryptexd grafts.
- A **VM** volume (role VM, 0x8) for swap at `/System/Volumes/VM`; a Recovery volume is optional for booting.
- A **sealed System**: the System volume booted from a signed snapshot whose root hash the boot chain checks. On a
  Mac, `csrutil authenticated-root disable` (`CSR_ALLOW_UNAUTHENTICATED_ROOT`, 0x800) lets macOS boot an unsealed,
  live System volume.

## Decision (proposed)

Build the image as such a container, from the user's OTA, with a script in `tools/disk/` (no Apple files in the
repository: the script reads `BERINGIA_ASSETS` and writes `$BERINGIA_WORK`), and boot its System volume unsealed:

- **System** (role System, group G): the OTA's system tree minus the firmlinked paths, with the firmlink attributes;
  read-only once built. Not sealed, and booted without `CSR_ALLOW_UNAUTHENTICATED_ROOT`: `csrActiveConfig` (0x6f)
  does not have it, and XNU 12377.1.9 checks it nowhere (it only sets it from the device tree on Apple silicon,
  `bsd/kern/kern_csr.c:222-227`); the unsealed volume boots (P1 run `20261208-021740`).
- **Data** (role Data, group G): the firmlinked paths' content (`/private`, `/Users`, `/Library`, `/Applications`, ...),
  read-write. Runs write only here; each run's snapshot disk (ADR 0009) still keeps the golden image untouched.
- **Preboot** (role Preboot): `G/` with what macOS looks for there, and the two cryptexes as plain trees in
  `Cryptexes/OS` and `Cryptexes/App` (what a graft would show), so the merge into the System volume and the per-run
  copies end.
- **VM** (role VM): empty.

The container is still one raw APFS container on BeringiaDisk's `disk0`. The loader tells XNU which volume to boot
(the System volume's UUID as the boot volume, as the booter does on a Mac) instead of `rd=disk0`.

### Build steps on Linux

1. **A container writer that makes several volumes.** Neither apfsprogs (`mkapfs` makes one volume) nor linux-apfs-rw
   (it mounts `vol=N` and snapshots but cannot add a volume) does it. Either patch apfsprogs' `mkapfs` (GPL-2.0; a
   patch kept in the repository, applied to a pinned revision, as for Mesa) to make N volumes with roles, names, a
   volume group id and the volume-group feature, or write the volume superblocks, object-map entries and empty trees
   with a tool of our own. The first is less code and reuses checked structures; `apfsck` checks either.
2. **Populate** each volume through linux-apfs-rw (`mount -o vol=N`), from the extracted OTA tree split by
   `/usr/share/firmlinks`, with hard links (mtree), symlinks, modes, owners and the extended attributes the OTA
   carries (firmlinks among them).
3. **The cryptexes** into Preboot from their APFS images (`app-cryptex.sh`'s copy, and the OS cryptex's tree with its
   symlinks, which the RIDIFF payload's APFS template holds).
4. **Check** with `apfsck` and `tools/disk/mtree.py check` per volume; record each volume's file count and the image's
   hash in the build log.
5. **Boot changes**: the boot volume's UUID from the loader, and then try without the Preboot-hide patches (formerly
   hosted 0039/0049; removed in the root-fix plan's Task 5) and without `CSR_ALLOW_UNRESTRICTED_FS` (tried in its
   Task 9: the system boots, user space does not work yet).

### Phases

| Phase | What | Done when |
|---|---|---|
| 0 | This ADR; the multi-volume writer (step 1) | `apfsck` passes on a 4-volume container; linux-apfs-rw mounts each volume and reports its role; macOS's `diskutil apfs list` in a run sees the group |
| 1 | The build script (steps 2-4) | a golden image from the OTA in one command; the same files as today's image, split as on a Mac |
| 2 | Booting it (step 5, with the Preboot-hide patches, formerly hosted 0039/0049, and the stopgaps still in) | the desktop, Chrome, Safari; `/System/Volumes/Data` mounted; mds without the crash loop with a Windows folder mounted |
| 3 | Taking the stopgaps out | the Preboot-hide patches (formerly hosted 0039/0049), `framework-links.py`, `app-cryptex.sh`, per-run settings that belong in the image, `CSR_ALLOW_UNRESTRICTED_FS` if the SIP flags can be set |

## Consequences

- The image is reproducible from the user's inputs (the P3 goal, now tracked in [ROADMAP.md](../../ROADMAP.md)), and what was learned by hand
  (hard links, symlinks, cryptexes) becomes build steps.
- Expected to end: mds's crash loop when a volume is mounted, the Preboot hide, the per-run cryptex copies, the merged
  cryptex in the System volume.

## Risks

- **apfs.kext and the boot of a volume group from a raw container on a paravirtual disk**: how it picks the System
  volume, mounts the Data volume and resolves firmlinks (apfs_boot_util, the volume group's integrity checks) is not
  documented. Phase 2 may need hosted patches or loader properties found by trial.
- **An unsealed System**: macOS 26 may refuse a live System volume in more places than the boot (software update,
  some daemons); `CSR_ALLOW_UNAUTHENTICATED_ROOT` is the documented switch. It is not set here: XNU 12377.1.9 does
  not check it (above), whether apfs.kext does is unverified (it is not in the ghidra-dump), and the unsealed volume
  boots.
- **Grafted cryptexes**: if cryptexd insists on grafting signed cryptex images (personalized for the machine), plain
  trees in Preboot may not be enough; then the merge stays, but into Preboot rather than System.
- **linux-apfs-rw's writes** at this scale (hard links, extended attributes, several volumes in one container) and its
  known oops on some compressed files (current-issues.md): the build must check every volume afterwards, and a build
  takes a while (about 30 GiB).
- **The mds hypothesis**: that a Data-role volume in the boot group is what "the boot data disk" means is inferred,
  not read from mds (DSMOS-protected). A one-run test of the cheapest form, the existing volume's role set to Data
  (job `20261202-024912-apps-674187`), checks part of it before phase 0.
