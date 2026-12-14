<!-- SPDX-License-Identifier: GPL-2.0-only -->
# tools/disk

Tooling for the macOS system image. Nothing here contains or downloads Apple files; it works on the assets you
obtained yourself ([../../docs/setup/macos-assets.md](../../docs/setup/macos-assets.md)).

## The image builder

`beringia setup`'s image.build runs `beringia image build`: an APFS container (System and Data in a volume group, Preboot, VM)
with the System volume written from the update's Apple Archive by `beringia image extract` (`crates/image/src/extract.rs`):
every hard-linked name, every extended attribute and each inode's BSD flags as the archive gives them, so the System
volume carries the SIP flags and `com.apple.rootless` attributes Apple's files do and the framework links the update
has. Data comes from the system's own template, Preboot gets the cryptexes macOS's RawImagePatch restored
(`beringia image cryptexes`). Its source, `crates/image/src/build.rs`, lists the deviations from a Mac and why. `beringia image manifest list
FILE.mtree` reads the manifest the update carries ([crates/README.md](../../crates/README.md)); `beringia image audit`
compares a built tree with it.

The old container builder (`build-container.sh`, with `mtree.py`, `framework-links.py`, `rootless.py` and
`cache-shadows.py`, which repaired what extracting the OTA by hand had lost) was removed in migration step 6, after the
native builder replaced it (ADR 0016).

## launchd's overrides

The changes a machine without Bluetooth hardware needs (bluetoothd disabled; cloudd too) are build steps of
`beringia image build`, so every golden image carries them; nothing changes the golden image afterwards.

`beringia image patch launchd-disabled [--undo | --enable] [--user UID] LABEL... ROOT` disables launchd jobs through launchd's
own override file (`/private/var/db/com.apple.xpc.launchd/disabled.plist`) on a mounted volume, without touching the
jobs' plists. `--user UID` writes the user's file instead (`disabled.UID.plist`, for the LaunchAgents of its `gui/UID`
and `user/UID` domains, as `launchctl disable gui/UID/LABEL` does; macOS 26's launchd reads both). `--enable` records a
job as enabled although its plist says `Disabled` (Remote Login's `com.openssh.sshd`); `--undo` removes the entry. With
the mount point last it fits `beringia experiment --image-patch`, which tries a change on one run's copy only:

```sh
sudo beringia experiment --note "without Installer Progress" \
  --image-patch "beringia image patch launchd-disabled com.apple.InstallerProgress"
```

## beringia image warm: when the warm-up is done

After each warm-up boot, `beringia image warm` reads that boot's decoded unified log (`beringia debug harvest`) for
work that only a first boot does: the login keychain being made, the aerial wallpaper's full-length video being
fetched, the wallpaper's first frame missing from its image cache. Every run is a snapshot of the golden image, so
first-time work the golden image still holds is paid by every run. It boots the image again until a boot shows none
(a log that holds no login proves nothing and stops it), three boots at most (WARM_MAX_BOOTS), and seals nothing that
has not converged; each boot's verdict is `converged-N.txt` in its evidence directory.

## Per-run changes for the desktop and for probes

These change a mounted image (as root) and all take the mount point last, so each fits `--image-patch`; chain several
with `&&`, giving `"$MNT"` to all but the last (see [../../docs/usage.md](../../docs/usage.md#running-the-desktop)).
They are meant for a run's copy, not for the golden image, and add what a test or a tool needs: the operating system
comes complete from the image builder (above). The desktop configuration applies the first three on every run, and
`beringia demo chrome` also `beringia image patch windows-share` and `beringia image patch remote-login`.

| Tool | What |
|---|---|
| `beringia image patch gui-user [NAME PASSWORD UID] MNT` | The local administrator (default `beringia` / `beringia`, uid 501), its home from the system template (on a container, the golden image's System volume: `BERINGIA_SYSTEM_ROOT`), automatic login, Setup Assistant marked done, the wheel's classic direction (natural scrolling off) in its own preferences. From xnulinux's `tools/hosted/gui-user.py`. |
| `beringia image patch hosted-settings MNT` | What a hosted machine needs (adapted from xnulinux's disk script): `kern.memorystatus_highwater_enabled=0` (the CPU Metal device does a GPU's work inside its clients), BeringiaInput's keyboard recorded as ANSI, no display or system sleep, no screen saver; and Beringia's own: `ContextStoreAgent` and `tipsd` disabled for uid 501 (they spin on the missing Bluetooth service) |
| `icon-caches.sh install MNT` | Experimental (`chrome-demo.sh` with `BERINGIA_ICON_CACHES=1`; off by default). iconservicesagent's caches (the rendered icons in `/Library/Caches/com.apple.iconservices.store`, the test account's index of them and the CPU Metal plugin's shader caches), harvested from a finished run with `icon-caches.sh harvest RUN_ID` into `$BERINGIA_WORK/icon-caches/25A353` (never into the repository), meant to spare iconservicesagent rendering every icon again on the CPU Metal device after each boot. It does not yet: iconservicesagent discards the installed store and builds its own (run `20261202-000410`; the script's header says what is known). Does nothing when nothing has been harvested ([../../docs/usage.md](../../docs/usage.md#measuring-the-display)) |
| `beringia image patch remote-login [--key PUBKEY] [--allow-passwords] [--user NAME] MNT` | Remote Login: sshd enabled in launchd's overrides, NAME (default `beringia`) in `com.apple.access_ssh`, and with `--key` the public key file's keys in NAME's `~/.ssh/authorized_keys` and keys only (a drop-in in `/etc/ssh/sshd_config.d/` turns password logins off; `--allow-passwords` keeps them). After `beringia image patch gui-user` (the account and its home come from it); the key stays outside the repository ([../../docs/usage.md](../../docs/usage.md#ssh-into-macos)) |
| `beringia image patch fs-mount [--user NAME] PROGRAM DRIVE... MNT` | BeringiaFS's mount helper (`tools/fs/build.sh`'s `beringia-mount`) as the LaunchDaemon `org.beringia.fs`: each DRIVE at `/Volumes/DRIVE` for NAME (default `beringia`), unmounted at the shutdown; log `/var/tmp/org.beringia.fs.log` ([../fs/README.md](../fs/README.md)) |
| `beringia image patch chan-daemon [--user NAME] PROGRAM MNT` | The console channel's daemon (`tools/beringia/build.sh`'s `beringia-chand`) as the LaunchDaemon `org.beringia.chand`, kept running by launchd; sessions that name no user run as NAME (default `beringia`); log `/var/tmp/org.beringia.chand.log` ([../beringia/README.md](../beringia/README.md)) |
| `beringia image patch windows-share [--user NAME] CLIENT_CONF MNT` | The Windows folders `tools/net/beringia-share.sh` shares, mounted at boot at `/Volumes/SHARE` for NAME by the LaunchDaemon `org.beringia.windows-share` (`tools/net/share-mount.sh`), with this run's credentials root-only in the image. On the single-volume image mds crash-looped while a share was mounted; on the 2026-12-03 container it did not (run `20261203-180149`: 0 mds crash reports with a share mounted); on the current golden that is unverified until the root-fix plan's Task 7 ([../../docs/usage.md](../../docs/usage.md#windows-folders-in-macos)). After `beringia image patch gui-user` ([../../docs/usage.md](../../docs/usage.md#windows-folders-in-macos)) |
| `beringia image patch copy-into SRC DEST MNT` | Copies a file or a tree into the image owned by root:wheel, e.g. the CPU Metal plugin to `/Library/GPUBundles/XnuCpuMetal.bundle` |
| `beringia image patch probe-daemon [--agent \| --aqua \| --session NAME] [--keepalive \| --interval SECONDS] LABEL PROGRAM [ARG...] MNT` | Installs a program (a `tools/macos/` probe) as a LaunchDaemon, or as a LaunchAgent in the login window's and the user's session (`--agent`), the user's only (`--aqua`, the same as `--session Aqua`) or the login window's only (`--session LoginWindow`, before a login, as root); `--keepalive` adds `KeepAlive`/`ThrottleInterval` for a long-running product agent; `--interval` starts a probe that exits again every SECONDS (`StartInterval`, and `ThrottleInterval` as low, since launchd's default is 10 s); the label names the plist and the log, so an install under a label the image already has for another session or kind of job is refused; output in `/var/tmp/LABEL.log`, read after the run with `tools/debug/run-files.sh` |
| `beringia image patch tcc-grant [--user] SERVICE CLIENT_PATH MNT` | Grants a TCC service (e.g. screen capture) to a probe by path in the system TCC database; `--user` writes the same row into the GUI user's database (created from the system one), where tccd reads an Aqua agent's user-context request. After `beringia image patch gui-user` |

### The Route C capture agent

`tools/macos/build.sh beringia-capture` builds the guest capture agent (`tools/macos/beringia-capture.m`), which sends
ScreenCaptureKit window frames to `beringia-gpud` over the capture ring. It is put in a run's image like the other
probes, and for a test image screen recording is granted by path in both TCC databases: the agent is a user-session
(Aqua) client, so the user database carries the row too, and its account comes from `beringia image patch gui-user` (`--aqua` installs
one user-session LaunchAgent; `--agent` would install a LoginWindow and an Aqua instance that can race for the same
windows, and the login-window session cannot show a user prompt):

```sh
beringia image patch gui-user "$MNT"
beringia image patch probe-daemon --aqua org.beringia.capture \
  "$BERINGIA_BUILD/tools/macos/beringia-capture" --owner redwindow --delay 20 --seconds 60 --fps 60 "$MNT"
beringia image patch tcc-grant kTCCServiceScreenCapture \
  /usr/local/libexec/beringia/beringia-capture "$MNT"
beringia image patch tcc-grant --user kTCCServiceScreenCapture \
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
beringia image patch probe-daemon --aqua --keepalive org.beringia.capture \
  "$BERINGIA_BUILD/tools/macos/beringia-capture" --all --delay 20 --seconds 0 --request "$MNT"
```

After the first launch has the grant, the `RunAtLoad` agent starts again at the next login and
finds `preflight=1`. To start it immediately after approving the prompt (or after an exit-3
launch), run `launchctl kickstart -k gui/$(id -u)/org.beringia.capture`.

The path-based grant above is for test images only: `beringia image patch probe-daemon --aqua` installs one
user-session LaunchAgent (not a LaunchDaemon), and the run's copy is granted by path in the system
and user TCC databases with `beringia image patch tcc-grant` (and `--user`). Do not present that as the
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
