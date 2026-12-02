<!-- SPDX-License-Identifier: GPL-2.0-only -->
# tools/disk

Tooling for the macOS system image. Nothing here contains or downloads Apple files; it works on the assets you
obtained yourself ([../../docs/setup/macos-assets.md](../../docs/setup/macos-assets.md)).

## mtree.py: is the staged tree complete?

A full macOS OTA carries an mtree of the sealed system volume it installs (for 25A353 x86_64,
`090-87660-607.dmg.aea.x86.mtree`, next to its root hash and trust cache; an IM4P whose payload is PBZE/LZFSE-compressed
and holds a small Apple Archive with `mtree.txt` and `digest.db`). The mtree lists every path with its type and APFS inode number, which makes it the reference for what an
extracted tree must contain.

```sh
python3 -I tools/disk/mtree.py list  mtree.txt | head            # type, inode, path
sudo python3 -I tools/disk/mtree.py check mtree.txt ROOT          # what ROOT is missing, by type and directory
sudo python3 -I tools/disk/mtree.py check mtree.txt ROOT --fix-hardlinks --json report.json
```

Apple Archive stores a hard-linked file once. An extractor that does not recreate the other names loses them, and
some of those names matter: `/System/Library/LaunchDaemons/com.apple.powerd.plist` is a hard link to
`powerd.bundle/com.apple.powerd.plist`, so launchd never started powerd, and `timed`, `coreaudiod` and `apsd` failed
on `IOPMConnectionCreate`. For the 25A353 tree used in M5, 23 427 names in 9 476 hard-link groups were missing (launchd
plists, `CodeResources`, `version.plist`, framework resources), and nothing else. `--fix-hardlinks` creates each
missing name with link(2) from a name of the same inode that is present; ROOT can be an ext4 staging tree or the image
itself mounted read-write with linux-apfs-rw.

Decoding the IM4P needs an LZFSE decoder (Apple's open-source lzfse, BSD-3-Clause); extracting `mtree.txt` from the
archive is a few lines over the AA01 format. Both belong in the image builder that is still to be written (P3).

## overrides.sh, launchd-disabled.py: bring-up changes to the image

`sudo tools/disk/overrides.sh [--undo] [IMAGE]` makes the changes a machine without Bluetooth hardware needs (its
header says what and why); it is idempotent and `--undo` reverts it. The golden image is `chattr +i`: lift that for
the change and put it back after.

`tools/disk/launchd-disabled.py [--undo | --enable] [--user UID] LABEL... ROOT` disables launchd jobs through launchd's
own override file (`/private/var/db/com.apple.xpc.launchd/disabled.plist`) on a mounted volume, without touching the
jobs' plists. `--user UID` writes the user's file instead (`disabled.UID.plist`, for the LaunchAgents of its `gui/UID`
and `user/UID` domains, as `launchctl disable gui/UID/LABEL` does; macOS 26's launchd reads both). `--enable` records a
job as enabled although its plist says `Disabled` (Remote Login's `com.openssh.sshd`); `--undo` removes the entry. With
the mount point last it fits `scripts/run/experiment.sh --image-patch`, which tries a change on one run's copy only:

```sh
sudo scripts/run/experiment.sh --note "without Installer Progress" \
  --image-patch "python3 -I tools/disk/launchd-disabled.py com.apple.InstallerProgress"
```

## Per-run changes for the desktop and for probes

These change a mounted image (as root) and all take the mount point last, so each fits `--image-patch`; chain several
with `&&`, giving `"$MNT"` to all but the last (see [../../docs/usage.md](../../docs/usage.md#running-the-desktop)).
They are meant for a run's copy, not for the golden image. Until the image builder exists (P3 in
[../../docs/plan.md](../../docs/plan.md)), the desktop configuration applies the first three on every run.

| Tool | What |
|---|---|
| `gui-user.py [NAME PASSWORD UID] MNT` | The local administrator (default `beringia` / `beringia`, uid 501), its home from the system template, automatic login, Setup Assistant marked done. From xnulinux's `tools/hosted/gui-user.py`. |
| `hosted-settings.py MNT` | What a hosted machine needs (adapted from xnulinux's disk script): `kern.memorystatus_highwater_enabled=0` (the CPU Metal device does a GPU's work inside its clients), BeringiaInput's keyboard recorded as ANSI, no display or system sleep, no screen saver; and Beringia's own: `ContextStoreAgent` and `tipsd` disabled for uid 501 (they spin on the missing Bluetooth service), the wheel's classic direction (natural scrolling off) |
| `remote-login.py [--key PUBKEY] [--user NAME] MNT` | Remote Login: sshd enabled in launchd's overrides, NAME (default `beringia`) in `com.apple.access_ssh`, and with `--key` the public key file's keys in NAME's `~/.ssh/authorized_keys`. After `gui-user.py` (the account and its home come from it); the key stays outside the repository ([../../docs/usage.md](../../docs/usage.md#ssh-into-macos)) |
| `chan-daemon.py [--user NAME] PROGRAM MNT` | The console channel's daemon (`tools/beringia/build.sh`'s `beringia-chand`) as the LaunchDaemon `org.beringia.chand`, kept running by launchd; sessions that name no user run as NAME (default `beringia`); log `/var/tmp/org.beringia.chand.log` ([../beringia/README.md](../beringia/README.md)) |
| `copy-into.py SRC DEST MNT` | Copies a file or a tree into the image owned by root:wheel, e.g. the CPU Metal plugin to `/Library/GPUBundles/XnuCpuMetal.bundle` |
| `probe-daemon.py [--agent \| --aqua] LABEL PROGRAM [ARG...] MNT` | Installs a program (a `tools/macos/` probe) as a LaunchDaemon, or as a LaunchAgent in the login window's and the user's session (`--agent`) or the user's only (`--aqua`); output in `/var/tmp/LABEL.log`, read after the run with `tools/debug/run-files.sh` |
| `tcc-grant.py SERVICE CLIENT_PATH MNT` | Grants a TCC service (e.g. screen capture) to a probe by path in the system TCC database |
| `sandbox-allow-jit.py PROFILE... MNT` | Allows dynamic code generation in the named sandbox profiles (WindowServer's, for llvmpipe); weakens them, so test images only |
