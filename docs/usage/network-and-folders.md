<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Network, shells and Windows folders

Reaching macOS from Linux and Windows, and Windows folders inside it. Part of [the usage guide](../usage.md).

## ssh into macOS

`beringia demo chrome` turns on Remote Login (`beringia image patch remote-login`: sshd enabled in launchd's overrides, the account
in `com.apple.access_ssh`). With `BERINGIA_SSH_KEY` naming a private key, its `.pub` also goes into the account's
`~/.ssh/authorized_keys`. Use a key made for this, kept outside the repository (and not your own `~/.ssh` keys):

```sh
mkdir -p -m 700 ~/beringia-work/ssh && ssh-keygen -t ed25519 -N '' -f ~/beringia-work/ssh/id_ed25519
sudo BERINGIA_SSH_KEY=$HOME/beringia-work/ssh/id_ed25519 beringia demo chrome
cat /run/beringia/dnsmasq.leases          # the macOS address on beringia0, e.g. 192.168.77.42 (instance 1: /run/beringia1/)
ssh -i ~/beringia-work/ssh/id_ed25519 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
    beringia@192.168.77.42 'uname -a; sw_vers'
```

The address is the newest lease in `/run/beringia/dnsmasq.leases` (written by `beringia net`'s dnsmasq; its
log is `/run/beringia/dnsmasq.log`). sshd is socket-activated, and the first connection also makes its host keys, so it
takes a few seconds; every run's image makes new ones, hence no known-hosts file.

With a key, sshd takes keys only: `image patch remote-login --key` adds `/etc/ssh/sshd_config.d/050-beringia-keys-only.conf`
(`PasswordAuthentication no`, `KbdInteractiveAuthentication no`). macOS 26's `sshd_config` includes that directory
before its own settings, and sshd keeps the first value it reads. The test account's password `beringia` is in this
repository, and sshd answers on the VM's address on `beringia0`, behind Linux's NAT, where anything that can route to
192.168.77.0/24 through the WSL VM (`beringia net` turns IPv4 forwarding on) could try it.
`BERINGIA_SSH_PASSWORDS=1` (`image patch remote-login --allow-passwords`) keeps password logins; without a key they stay on, as
there is no other way in, so do not route that network from elsewhere. Any image patch can do the same:
`image patch remote-login [--key PUBKEY] [--allow-passwords] [--user NAME] MNT`, after `image patch gui-user`. In run `20261201-130437`
the key logged in and the password, really offered, was refused (`Permission denied (publickey)`).

Over ssh, `open -a APP`, `lsappinfo front` and `osascript -e 'quit app "APP"'` work in the logged-in user's desktop.
An Apple event that needs the user's consent does not: `osascript -e 'tell application "Finder" to ...'` puts a
dialog on the screen ("sshd-keygen-wrapper wants access to control Finder") that keeps the focus until it is answered,
and the command waits for it. (Both from the notes of the stress test's first version, 2026-12-01; not verified since.)

## A shell and commands without the network

`beringia` runs commands and a login shell in macOS over the console channel, a byte stream through
the host (`/dev/beringia-chan` on both sides, host calls 42 and 43), so it needs no network, no address and no keys
([crates/guest-chand/README.md](../../crates/guest-chand/README.md)). macOS's end is `beringia-chand`, which `beringia desktop` installs
in its run's snapshot, and `beringia demo chrome` whenever `cargo xtask macos chand` has built it.

```sh
cargo xtask macos chand                                  # once: beringia-chand for the image
sudo beringia desktop                              # or beringia demo chrome, or any run whose image has it (beringia image patch chan-daemon)
beringia exec uname -a                    # stdout and stderr here, the exit status as its own
echo hi | beringia exec tr a-z A-Z        # stdin goes to the command (-n: none)
beringia exec -u root -C / -e LC_ALL=C ls -la
beringia exec -t top -l 1                 # on a pseudo-terminal
beringia console                          # beringia's login shell; exit ends it
beringia --wait 300 ping                  # wait until macOS's end answers (it starts with launchd)
beringia -i 1 console                     # instance 1's macOS (or BERINGIA_INSTANCE=1)
```

Commands run as given, without a shell (`exec sh -c '...'` for a pipeline), as the account `beringia` unless `-u`
names another, in its home unless `-C` names a directory. Ctrl-C reaches the command (three within two seconds give
up on it). Several commands and a console run at once: the first `beringia` starts `beringia mux`, which holds the
device for all of them and exits after 30 s without clients. The device, `/dev/beringia-chan` (instance 1:
`/dev/beringia-chan1`, `-i 1` or `BERINGIA_INSTANCE=1`), is mode 0600 and `beringia boot` gives it to the owner of the tree;
root can use it too, though not while the owner's multiplexer holds it: each user has their own, on a socket in a
directory only that user can enter ([crates/guest-chand/README.md](../../crates/guest-chand/README.md)). A run's end hangs the
channel up (the loader's unload), so the multiplexer lets go of the device and `beringia stop --run` can unload the host module.

Tested in macOS in run `20261202-002732` (exec with stdin, stdout, stderr and exit statuses, `-u root`, a console
on a pty, 32 MiB of output at 67 MB/s), and on Linux without macOS with `cargo test -p beringia --test chan` over a Unix
socket or through `native/linux/host/chan.c` (`tests/chan/run.sh`).

## Windows folders in macOS

Folders on the Windows side show in macOS as network volumes at `/Volumes/NAME`. Linux shares them with Samba over
the instance's link (`beringia0`, or `beringiaN`); macOS mounts them at boot. By default it is the Windows user's
Desktop, as `/Volumes/Desktop`. In run `20261201-233146` the Desktop was mounted 9 s after the mount daemon started, a
file made on the Windows side read in macOS and one written in macOS appeared on Windows, 64 MB went at 37.9 MB/s from
Windows to macOS (MD5 checked) and at 34.8 MB/s the other way (`dd`, SMB 3.1.1 with AES-128-GMAC signing), Finder
opened it on the Windows Desktop's files (`open /Volumes/Desktop`), and the share was unmounted at the shutdown; run
`20261202-001845`: 39.2 and 33.2 MB/s. Samba is set up once ([setup/wsl2.md](../setup/wsl2.md#packages-for-the-windows-folders)):

```sh
sudo beringia demo chrome                       # the default: BERINGIA_SHARES unset, the Windows Desktop
sudo BERINGIA_SHARES='C:/Users/me/Documents=Documents;D:/data=Data:ro' beringia demo chrome
sudo tools/net/beringia-share.sh status               # the shares, smbd, macOS's connection
```

- `BERINGIA_SHARES` lists `PATH=NAME` entries separated by `;`, `:ro` for read-only; `PATH` is a Windows path (as
  `wslpath` takes it) or a Linux one, `NAME` the share and the volume. Unset, Windows is asked for the Desktop folder
  (it may have moved, e.g. into OneDrive); `none` shares nothing.
- `tools/net/beringia-share.sh prepare` (run by `beringia demo chrome` before the boot) writes everything into the
  instance's `/run/beringia/share` (`/run/beringiaN/share`, 0700): a `smb.conf` of its own, the shares, a new random password, the account in a passdb of
  its own, and `client.conf` for macOS. The system's `/etc/samba` is not used. `beringia net up` starts `smbd` once
  link has its address, `beringia net down` stops it and deletes the password and the passdb; `smbd`'s log
  stays as `log.*` there. With two instances ([adr/0009-two-instances.md](../adr/0009-two-instances.md)) each has its own
  `smbd`, bound to its own address (192.168.77.1, 192.168.78.1), with its own shares and password: the runs start and
  stop on their own, and one shared `smbd` would have to be reconfigured, its clients disturbed, whenever one did.
- In macOS, `beringia image patch windows-share` puts `client.conf` into the run's image copy, root-only
  (`/private/var/db/beringia/windows-share.conf`, 0600), and installs the LaunchDaemon `org.beringia.windows-share`
  (`tools/net/share-mount.sh`). It mounts each share as the account `beringia`, onto a mount point that account owns,
  as Finder would, retrying every 5 s until the server answers, and unmounts at the shutdown. Its log is
  `/var/tmp/org.beringia.windows-share.log`. It mounts with `-o soft` (`BERINGIA_SHARE_MOUNT`): calls fail rather than
  hang if the Linux side goes away first. The account's Finder is set to show connected servers on the desktop.
- Spotlight and the single-volume image: there mds could not make its record of the boot data disk when another volume
  appeared ("Couldn't create MDSDisk for boot data disk"), failed an assertion (`MDSDiskStorePolicy.m:608`), and did
  so again each time launchd restarted it, with longer pauses each time: 10 times in 11 minutes in run
  `20261202-022914`. Neither Spotlight's `ExternalVolumesIgnore` (run `20261202-001845`, which mds logged it had read)
  nor a `nobrowse` mount (`BERINGIA_SHARE_MOUNT=soft,nobrowse`, run `20261202-022914`) kept mds away from it. The
  golden image is now the APFS container, whose boot volume group has its Data volume: on the 2026-12-03 container mds
  stayed up with a share mounted (run `20261203-180149`, job image-t22-validate7c-290105 in the run queue's logs:
  `mds crash reports: 0`, `MDSDiskStorePolicy.m:608 assertions: 0`). On the current golden, with a share mounted,
  that is unverified until the root-fix plan's Task 7.
- macOS needs the SMB client kext: `smbfs.kext` (with `triggers.kext` and `Compression.kext`) is in the prelinked
  kernel (`scripts/kc/full-system.kexts`), and `native/macos/kexts/BeringiaSMB`, a codeless kext, starts it at boot through an IOKit
  personality. `mount_smbfs` would load it through kernelmanagerd, which cannot load anything from Beringia's prelinked
  kernel: without smbfs (run `20261201-130437`), and with smbfs linked in but not started (run `20261201-211554`),
  every mount failed with "failed to intitialize the smb library: Device not configured". The SMB library asks for
  the kext only when no `smbfs` file system is registered (`getvfsbyname`); with BeringiaSMB, `lsvfs` lists `smbfs`
  (run `20261201-233146`).
- macOS's metadata (resource forks, Finder info) is kept as extended attributes, which drvfs stores as NTFS extended
  attributes, not as `._` files in the Windows folder; Finder's `.DS_Store` files are refused there. Files are read
  and written as the Linux owner of the first share's folder (on `/mnt/c`, the WSL default user), never as root.

Security: `smbd` listens on 192.168.77.1:445 only (instance N: 192.168.(77+N).1), the Linux end of the instance's link
(bound to that address, and configured to refuse any client outside its /24), with SMB3 at least, no guest access and one account whose password is new for
every run and is stored only root-readable on both sides. The password is in `mount_smbfs`'s arguments while it mounts;
macOS shows a process's arguments to its own user and root only. Against a copy of the configuration on 127.0.0.1,
`smbclient` with a wrong password, as a guest and over SMB2 was refused. As with ssh, anything that can route to
192.168.77.0/24 through the WSL VM could try it, so do not route that network from elsewhere.

## Windows folders as macOS volumes without the network (BeringiaFS)

`BERINGIA_FS_DRIVES` shows Windows folders in macOS as `/Volumes/NAME`, read and write, through the host rather than
the network ([tools/fs/README.md](../../tools/fs/README.md), ADR 0010):

```sh
cargo xtask build --release; cargo xtask macos fs-mount           # once: the server, then the mount helper
sudo BERINGIA_FS_DRIVES='C=/mnt/c/Users/me/Desktop/shared' beringia demo chrome
sudo BERINGIA_FS_DRIVES='Docs=C:/Users/me/Documents;Data=/mnt/d/data:ro' beringia demo chrome
sudo tools/fs/beringia-fs.sh status                                # the server and its counters
```

`beringia demo chrome` installs the mount helper in the image (`beringia image patch fs-mount`) and starts the server with the
network (`tools/fs/beringia-fs.sh up`). The server serves as the owner of the first folder, never as root, and reaches
nothing outside the folders given. Every file shows as the user `beringia`'s; Windows decides what may be done. A change
made in Windows shows in macOS at the next lookup or open. Runs `20261202-042207` and `20261202-081547`: 64 MiB at
85-92 MB/s into macOS and 44-48 MB/s out of it, against Samba's 35-38 MB/s; the tests without macOS are in `tests/fs/`.
Finder showing the volume is not verified yet.
