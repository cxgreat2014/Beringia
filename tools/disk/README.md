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

The `beringia` command reads the manifest as the update carries it, with no step in between
(`beringia image manifest list FILE.mtree`, [crates/README.md](../../crates/README.md)); its list is the same as
`mtree.py list` prints for the `mtree.txt` taken out of it. `mtree.py check` still wants the text.

## launchd-disabled.py, framework-links.py: changes the image is built with

The changes a machine without Bluetooth hardware needs (bluetoothd disabled, `BTAudioHALPlugin.driver` out of
coreaudiod's HAL plug-ins) are build steps of `tools/disk/build-container.sh` (its `bringup_system` and
`bringup_data` say what and why), so every golden image it builds carries them; nothing changes the golden image
afterwards. So is `framework-links.py [--dry-run] MNT`: `Versions/Current` and the top-level links (`Resources`,
`XPCServices`, `Frameworks`, ...) for versioned frameworks that have none. The OS cryptex's 25 (WebKit,
JavaScriptCore, Safari's) came into `system.cryptex.img` without symlinks, so CFBundle found none of their resources;
remotemanagementd crashed on that about 15 times a run. The same build puts Safari in: the App cryptex
(`BERINGIA_APP_CRYPTEX`) on the Preboot volume and `Safari.app` on the System volume.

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

## cache-shadows.py, warm-converged.py: what the image builders refuse

Two checks the builders run by themselves; both came out of the boot record of 2026-12-12
(`docs/research/2026-12-12-boot-record.md`).

`cache-shadows.py [--cache FILE] [--all] ROOT` lists the files of a system tree that stand where a dylib of the dyld
shared cache is. macOS's libraries are in the cache, not on the disk, and the cache holds a prebuilt loader for every
program of the system; a file at a cached dylib's path overrides the cached one, and dyld then drops the prebuilt
loader of every program that depends on it. One stray `/usr/lib/libSystem.B.dylib` (a leftover of the bring-up) cost
every process start about 17 ms of CPU time. The four files Apple ships on the disk beside the cache (`/usr/lib/dyld`
and three of `/usr/lib/system`) are listed with `--all` only. Exit 0 with none, 1 with some, 2 without a cache.
`build-container.sh` leaves such files out of the System volume and checks the volume again before it unmounts it.

`warm-converged.py UNIFIEDLOG` reads a boot's decoded unified log (`tools/debug/harvest.sh`) for work that only a
first boot does: the login keychain being made, the aerial wallpaper's full-length video being fetched, the
wallpaper's first frame missing from its image cache. Every run is a snapshot of the golden image, so first-time work
the golden image still holds is paid by every run. `warm-golden.sh` boots the image again until this finds none
(exit 0; 1 with some; 2 when the log holds no login), three boots at most, and seals nothing that has not converged.

## rootless.py: SIP's file protection

`build-container.sh` gives the System volume the protection System Integrity Protection expects of it, as the
volume's own `/System/Library/Sandbox/rootless.conf` describes it: `SF_RESTRICTED` on every inode the configuration
protects, and the `com.apple.rootless` attribute (the entry's storage class, often empty) on each entry it names. On
25A353 this rule gives the flags Apple's own files carry: all but one of the system payload's 213 939 entries, and all
of the OS and App cryptex images' ([../../docs/research/2026-12-07-system-image-root-fix.md](../../docs/research/2026-12-07-system-image-root-fix.md),
section 9). With SIP's file system protection on, XNU maps a dyld shared cache file only if it has the flag. The
loader still turns that protection off (`CSR_ALLOW_UNRESTRICTED_FS`): without it the system boots on this image,
but user space fails ([../../docs/current-issues.md](../../docs/current-issues.md)).

```sh
sudo python3 -I tools/disk/rootless.py xattrs rootless.conf MNT          # through linux-apfs-rw, mounted read-write
sudo python3 -I tools/disk/rootless.py flags rootless.conf IMAGE 0       # the unmounted image
python3 -I tools/disk/rootless.py check rootless.conf IMAGE 0 /System/Library/dyld/dyld_shared_cache_x86_64h
```

`check` only reads (the golden image, `chattr +i`, as it is) and exits 1 when any inode's flag or any attribute is not
what the configuration says; the build runs it on the image it made.

## Per-run changes for the desktop and for probes

These change a mounted image (as root) and all take the mount point last, so each fits `--image-patch`; chain several
with `&&`, giving `"$MNT"` to all but the last (see [../../docs/usage.md](../../docs/usage.md#running-the-desktop)).
They are meant for a run's copy, not for the golden image, and add what a test or a tool needs: the operating system
comes complete from `build-container.sh` (above). The desktop configuration applies the first three on every run, and
`scripts/run/chrome-demo.sh` also `windows-share.py` and `remote-login.py`.

| Tool | What |
|---|---|
| `gui-user.py [NAME PASSWORD UID] MNT` | The local administrator (default `beringia` / `beringia`, uid 501), its home from the system template (on a container, the golden image's System volume: `BERINGIA_SYSTEM_ROOT`), automatic login, Setup Assistant marked done, the wheel's classic direction (natural scrolling off) in its own preferences. From xnulinux's `tools/hosted/gui-user.py`. |
| `hosted-settings.py MNT` | What a hosted machine needs (adapted from xnulinux's disk script): `kern.memorystatus_highwater_enabled=0` (the CPU Metal device does a GPU's work inside its clients), BeringiaInput's keyboard recorded as ANSI, no display or system sleep, no screen saver; and Beringia's own: `ContextStoreAgent` and `tipsd` disabled for uid 501 (they spin on the missing Bluetooth service) |
| `icon-caches.sh install MNT` | Experimental (`chrome-demo.sh` with `BERINGIA_ICON_CACHES=1`; off by default). iconservicesagent's caches (the rendered icons in `/Library/Caches/com.apple.iconservices.store`, the test account's index of them and the CPU Metal plugin's shader caches), harvested from a finished run with `icon-caches.sh harvest RUN_ID` into `$BERINGIA_WORK/icon-caches/25A353` (never into the repository), meant to spare iconservicesagent rendering every icon again on the CPU Metal device after each boot. It does not yet: iconservicesagent discards the installed store and builds its own (run `20261202-000410`; the script's header says what is known). Does nothing when nothing has been harvested ([../../docs/usage.md](../../docs/usage.md#measuring-the-display)) |
| `remote-login.py [--key PUBKEY] [--allow-passwords] [--user NAME] MNT` | Remote Login: sshd enabled in launchd's overrides, NAME (default `beringia`) in `com.apple.access_ssh`, and with `--key` the public key file's keys in NAME's `~/.ssh/authorized_keys` and keys only (a drop-in in `/etc/ssh/sshd_config.d/` turns password logins off; `--allow-passwords` keeps them). After `gui-user.py` (the account and its home come from it); the key stays outside the repository ([../../docs/usage.md](../../docs/usage.md#ssh-into-macos)) |
| `fs-mount.py [--user NAME] PROGRAM DRIVE... MNT` | BeringiaFS's mount helper (`tools/fs/build.sh`'s `beringia-mount`) as the LaunchDaemon `org.beringia.fs`: each DRIVE at `/Volumes/DRIVE` for NAME (default `beringia`), unmounted at the shutdown; log `/var/tmp/org.beringia.fs.log` ([../fs/README.md](../fs/README.md)) |
| `chan-daemon.py [--user NAME] PROGRAM MNT` | The console channel's daemon (`tools/beringia/build.sh`'s `beringia-chand`) as the LaunchDaemon `org.beringia.chand`, kept running by launchd; sessions that name no user run as NAME (default `beringia`); log `/var/tmp/org.beringia.chand.log` ([../beringia/README.md](../beringia/README.md)) |
| `windows-share.py [--user NAME] CLIENT_CONF MNT` | The Windows folders `tools/net/beringia-share.sh` shares, mounted at boot at `/Volumes/SHARE` for NAME by the LaunchDaemon `org.beringia.windows-share` (`tools/net/share-mount.sh`), with this run's credentials root-only in the image. On the single-volume image mds crash-looped while a share was mounted; on the 2026-12-03 container it did not (run `20261203-180149`: 0 mds crash reports with a share mounted); on the current golden that is unverified until the root-fix plan's Task 7 ([../../docs/usage.md](../../docs/usage.md#windows-folders-in-macos)). After `gui-user.py` ([../../docs/usage.md](../../docs/usage.md#windows-folders-in-macos)) |
| `copy-into.py SRC DEST MNT` | Copies a file or a tree into the image owned by root:wheel, e.g. the CPU Metal plugin to `/Library/GPUBundles/XnuCpuMetal.bundle` |
| `probe-daemon.py [--agent \| --aqua \| --session NAME] [--keepalive \| --interval SECONDS] LABEL PROGRAM [ARG...] MNT` | Installs a program (a `tools/macos/` probe) as a LaunchDaemon, or as a LaunchAgent in the login window's and the user's session (`--agent`), the user's only (`--aqua`, the same as `--session Aqua`) or the login window's only (`--session LoginWindow`, before a login, as root); `--keepalive` adds `KeepAlive`/`ThrottleInterval` for a long-running product agent; `--interval` starts a probe that exits again every SECONDS (`StartInterval`, and `ThrottleInterval` as low, since launchd's default is 10 s); the label names the plist and the log, so an install under a label the image already has for another session or kind of job is refused; output in `/var/tmp/LABEL.log`, read after the run with `tools/debug/run-files.sh` |
| `tcc-grant.py [--user] SERVICE CLIENT_PATH MNT` | Grants a TCC service (e.g. screen capture) to a probe by path in the system TCC database; `--user` writes the same row into the GUI user's database (created from the system one), where tccd reads an Aqua agent's user-context request. After `gui-user.py` |

### The Route C capture agent

`tools/macos/build.sh beringia-capture` builds the guest capture agent (`tools/macos/beringia-capture.m`), which sends
ScreenCaptureKit window frames to `beringia-gpud` over the capture ring. It is put in a run's image like the other
probes, and for a test image screen recording is granted by path in both TCC databases: the agent is a user-session
(Aqua) client, so the user database carries the row too, and its account comes from `gui-user.py` (`--aqua` installs
one user-session LaunchAgent; `--agent` would install a LoginWindow and an Aqua instance that can race for the same
windows, and the login-window session cannot show a user prompt):

```sh
python3 -I tools/disk/gui-user.py "$MNT"
python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture \
  "$BERINGIA_BUILD/tools/macos/beringia-capture" --owner redwindow --delay 20 --seconds 60 --fps 60 "$MNT"
python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture \
  /usr/local/libexec/beringia/beringia-capture "$MNT"
python3 -I tools/disk/tcc-grant.py --user kTCCServiceScreenCapture \
  /usr/local/libexec/beringia/beringia-capture "$MNT"
```

The log is `/var/tmp/org.beringia.capture.log`; the agent exits 0 once at least one frame reached the ring. `--delay N`
waits N seconds before its single window enumeration, so a `RunAtLoad` agent installed beside its window does not
exit 4 first; `--seconds 0` runs until SIGINT/SIGTERM. `--all` captures up to 16 on-screen layer-0 windows (every
window of the frontmost application at 120 fps, the rest at 60 unless `--fps` says otherwise), and `--synthetic`
writes patterned frames without ScreenCaptureKit, so a failed capture-agent run can be narrowed to the ring/agent or to
SCK/TCC. A closed window is withdrawn from the host and its stream stopped; a minimized one is withdrawn (Blank)
and returns under a new epoch; a resized window gets an updated stream configuration so the epoch moves with its new
geometry. Out-of-range `--fps`/`--seconds` values are silently clamped to 60, and `--delay` outside 0..600 is ignored.

### Installing and running the agent in V1

The product path is the system Screen Recording prompt: install the agent as an Aqua LaunchAgent
with `--request`, so the first launch calls `CGRequestScreenCaptureAccess` and macOS shows the
prompt for the user (later launches find `preflight=1` and rely on the saved grant, which
survives reboots). `--seconds 0` keeps it running until a signal, `--delay 20` waits for the
login session's windows, and `--keepalive` restarts it after a crash (a signal); an ordinary exit
(exit 3/8 or a deliberate stop) is not restarted.
This path is **PENDING**: capture-probe/capture-agent grant by path and have not exercised the prompt; see
`docs/research/2026-12-05-route-c-v1-acceptance.md` section 4. Omit `--fps` so `--all` keeps the
V1 rates (the frontmost application's windows 120 fps, the rest 60):

```sh
python3 -I tools/disk/probe-daemon.py --aqua --keepalive org.beringia.capture \
  "$BERINGIA_BUILD/tools/macos/beringia-capture" --all --delay 20 --seconds 0 --request "$MNT"
```

After the first launch has the grant, the `RunAtLoad` agent starts again at the next login and
finds `preflight=1`. To start it immediately after approving the prompt (or after an exit-3
launch), run `launchctl kickstart -k gui/$(id -u)/org.beringia.capture`.

The path-based grant above is for test images only: `probe-daemon.py --aqua` installs one
user-session LaunchAgent (not a LaunchDaemon), and the run's copy is granted by path in the system
and user TCC databases with `tools/disk/tcc-grant.py` (and `--user`). Do not present that as the
product flow. If capture is not authorized the agent exits 3 at preflight before starting a
stream; no half-stream is produced.

V1 limits: 60 fps per window by default and 120 for every window of the frontmost application;
per-window 144 is not in V1. The mapping assumes a fixed 1920x1080 guest display at 1:1
point/pixel and scales input to the HID's 0..32767 axes. Input is global HID routing: the guest's
focused window receives keys, and clicking an occluded Windows window hits whatever is on top in
the guest (no per-surface targeting). `Alt+Enter` is forwarded to the guest and cannot take a
surface window exclusive-fullscreen. Window placement is a fixed cascade, not the guest origin;
the origin is used only for pointer mapping. When the *guest* window closes, the agent stops that
stream and withdraws the surface (minimized and resized windows are described above); closing
the Windows presenter's window only stops presenting/ACKing and leaves the guest stream
running. The agent does not move or resize the guest window.

Fallback: do not start the agent (or the relay/presenter) and no window surface exists; the
full-screen B7 path is unaffected. If an older host rejects the capture/open flag or the
OPEN_FLAGS method, the agent exits 8 before sending a frame rather than producing a partial one.
A relay that rejects the v2 messages or disconnects does not stop the agent: gpud drops/stalls
frames (counted) and the agent keeps capturing. The real capture-probe/capture-agent/capture-presenter/capture-soak gates are still PENDING; see
`docs/research/2026-12-05-route-c-v1-acceptance.md`.
