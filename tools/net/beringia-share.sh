#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Windows folders for the hosted macOS: Samba (smbd) on the Linux end of the instance's link only, with a
# configuration, an account and a password made for one run. macOS mounts the shares at boot
# (tools/disk/windows-share.py installs tools/net/share-mount.sh as a LaunchDaemon in the run's image copy).
#
#   tools/net/beringia-share.sh prepare | up | down | status          (run as root)
#
# prepare  before the boot (scripts/run/chrome-demo.sh runs it): the shares, a new password, smb.conf, the account in a
#          passdb of its own, and client.conf, which windows-share.py copies into the image (root-only there too).
#          Everything lives in the instance's state directory, /run/beringia/share (instance N: /run/beringiaN/share),
#          0700; the system's /etc/samba is not read or changed.
# up       after the network (tools/net/beringia-net.sh up runs it when prepare has): smbd, bound to $p.1:445.
# down     stops smbd and removes the password, the passdb and client.conf; the logs stay (beringia-net.sh down runs it).
#
# BERINGIA_INSTANCE    as for beringia-net.sh (docs/adr/0009-two-instances.md): instance N's link, beringiaN on
#                      192.168.(77+N).1, from scripts/lib/env.sh. Each instance has an smbd of its own, bound to its
#                      own address: the two runs start and stop on their own, each with its own shares and password,
#                      and a shared smbd would have to be reconfigured, and its clients disturbed, whenever one did.
# BERINGIA_SHARES      what to share: entries PATH=NAME or PATH=NAME:ro, separated by ";". PATH is a Windows path
#                      (C:/Users/me/Documents, C:\...) or a Linux one; NAME is the share and /Volumes/NAME in macOS.
#                      Default: the Windows user's Desktop as Desktop (asked from Windows through WSL's interop);
#                      scripts/run/chrome-demo.sh uses that default only when macOS takes no ssh password
#                      (BERINGIA_SSH_KEY set, BERINGIA_SSH_PASSWORDS unset), and shares nothing otherwise.
#                      "none": no shares (prepare and up do nothing).
# BERINGIA_SHARE_USER  the name macOS logs in with (default beringia). smbd reads and writes as the Linux owner of the
#                      first share's folder (on /mnt/c: the WSL default user, as the folders are on the Windows side),
#                      never as root.
# BERINGIA_SHARE_MOUNT the mount_smbfs options macOS uses (default soft; see share-mount.sh).
# BERINGIA_NET_PREFIX  as for beringia-net.sh (default 192.168.(77+N)).
#
# Security: smbd listens on $p.1 only (the link to macOS, behind Linux's NAT), accepts only $p.0/24, has no guest
# access and one account whose password is new for every run, at least SMB3. Anything that can route to $p.0/24
# through the WSL VM could try that password, so do not route that network from elsewhere (as for ssh into macOS).
#
# Needs smbd and its macOS modules (docs/setup/wsl2.md): apt install samba samba-vfs-modules; the distribution's own
# services are not used and are best masked (systemctl mask smbd nmbd samba-ad-dc), so that /etc/samba/smb.conf is
# not served everywhere.
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
dev=$BERINGIA_NETDEV
p=${BERINGIA_NET_PREFIX:-192.168.$((77 + bi))}
dir=$BERINGIA_STATE/share
user=${BERINGIA_SHARE_USER:-beringia}
mountopts=${BERINGIA_SHARE_MOUNT:-soft}
die() { echo "beringia-share: $*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || die "run as root"
[[ $user =~ ^[a-z_][a-z0-9_-]{0,30}$ ]] || die "BERINGIA_SHARE_USER \"$user\": lower-case letters, digits, _ and -"
[[ $mountopts =~ ^[a-z,=0-9]+$ ]] || die "BERINGIA_SHARE_MOUNT \"$mountopts\": mount options, as soft,nobrowse"

# A Windows path (C:/x, C:\x) as WSL sees it; anything else as it is.
linux_path() {
	case $1 in
	[A-Za-z]:[\\/]* | [A-Za-z]:) wslpath -u "$1" ;;
	*) printf '%s\n' "$1" ;;
	esac
}

# The Windows user's Desktop, which may have been moved (OneDrive): Windows knows, %USERPROFILE%\Desktop may not be it.
# Under sudo the Windows directories are not on PATH.
windows_desktop() {
	local ps w
	ps=$(command -v powershell.exe || echo /mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe)
	# not from our stdin: a Windows process would read a script piped into bash
	w=$("$ps" -NoProfile -NonInteractive -Command "[Environment]::GetFolderPath('Desktop')" < /dev/null 2> /dev/null |
		tr -d '\r') ||
		return 1
	[ -n "$w" ] && wslpath -u "$w"
}

# The shares as NAME<TAB>PATH<TAB>rw|ro lines.
parse_shares() {
	local spec=${BERINGIA_SHARES:-} entry path name mode
	local -a entries
	if [ -z "$spec" ]; then
		path=$(windows_desktop) || die "could not ask Windows for the Desktop folder (WSL interop); set BERINGIA_SHARES"
		[ -d "$path" ] || die "no folder $path (the Windows Desktop); set BERINGIA_SHARES"
		printf 'Desktop\t%s\trw\n' "$path"
		return
	fi
	[ "$spec" = none ] && return
	IFS=';' read -r -a entries <<< "$spec"
	for entry in "${entries[@]}"; do
		[ -n "$entry" ] || continue
		[[ $entry == *=* ]] || die "share \"$entry\": want PATH=NAME or PATH=NAME:ro"
		path=${entry%=*} name=${entry##*=} mode=rw
		case $name in *:ro) name=${name%:ro} mode=ro ;; esac
		# NAME is a share, a mount point in /Volumes and a word in share-mount.sh's lists
		[[ $name =~ ^[A-Za-z0-9][A-Za-z0-9_.-]{0,30}$ ]] || die "share name \"$name\": letters, digits, _ . - (up to 31)"
		path=$(linux_path "$path")
		[ -d "$path" ] || die "share $name: no folder $path"
		printf '%s\t%s\t%s\n' "$name" "$(realpath "$path")" "$mode"
	done
}

# smbd's pid file, in the pid directory: smbd.pid, or smbd-smb.conf.pid (smbd names it after a config file that is not
# the default one).
smbd_pid() {
	local f
	for f in "$dir"/smbd*.pid; do
		[ -f "$f" ] && cat "$f" 2> /dev/null && return
	done
	return 0
}

# Stop the smbd this script started (only if its pid file still names an smbd) and wait until it has exited.
stop_smbd() {
	local pid
	pid=$(smbd_pid)
	if [ -n "$pid" ] && [ "$(cat "/proc/$pid/comm" 2> /dev/null)" = smbd ]; then
		kill "$pid" 2> /dev/null || true
		for _ in $(seq 1 25); do
			[ -d "/proc/$pid" ] || break
			sleep 0.2
		done
	fi
	rm -f "$dir"/smbd*.pid
}

# Everything but the logs: the password, the passdb, client.conf, smbd's state.
forget() {
	[ -d "$dir" ] || return 0
	find "$dir" -mindepth 1 -maxdepth 1 ! -name 'log.*' -exec rm -rf {} +
}

prepare() {
	local owner name path mode pass first
	stop_smbd
	forget
	# the instance's state directory as the other scripts make it (dnsmasq, as nobody, writes its log there); only the
	# share's own directory is root's alone
	mkdir -p "$BERINGIA_STATE"
	install -d -m 700 "$dir"
	parse_shares > "$dir/shares.tsv.new"
	if [ ! -s "$dir/shares.tsv.new" ]; then
		rm -f "$dir/shares.tsv.new"
		echo "beringia-share: no shares (BERINGIA_SHARES=none)"
		return 0
	fi
	[ "$(cut -f1 "$dir/shares.tsv.new" | sort -f | uniq -di)" = "" ] || die "two shares with the same name"
	first=$(head -1 "$dir/shares.tsv.new" | cut -f2)
	owner=$(stat -c %U "$first")
	[ "$owner" != root ] && [ "$owner" != UNKNOWN ] ||
		die "$first belongs to ${owner}: smbd would read and write as root; share a folder a user owns"
	install -d -m 700 "$dir/private" "$dir/lock" "$dir/state" "$dir/cache" "$dir/ncalrpc"
	umask 077
	# letters and digits only: share-mount.sh puts it into an smb:// URL as it is
	pass=$(head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 24)
	printf '%s\n' "$pass" > "$dir/password"
	# macOS logs in as $user; smbd maps that to the folder's owner, whose entry in this passdb has this run's password
	printf '%s = %s\n' "$owner" "$user" > "$dir/users.map"
	{
		cat << EOF
# Made by tools/net/beringia-share.sh for one run of the hosted macOS; only /run/beringia/share is used.
[global]
	server role = standalone server
	server string = Beringia (Windows folders)
	interfaces = $p.1/24
	bind interfaces only = yes
	smb ports = 445
	disable netbios = yes
	hosts allow = $p.0/24
	hosts deny = 0.0.0.0/0
	server min protocol = SMB3
	map to guest = never
	restrict anonymous = 2
	username map = $dir/users.map
	passdb backend = tdbsam:$dir/private/passdb.tdb
	private dir = $dir/private
	lock directory = $dir/lock
	state directory = $dir/state
	cache directory = $dir/cache
	ncalrpc dir = $dir/ncalrpc
	pid directory = $dir
	log file = $dir/log.%m
	max log size = 1000
	load printers = no
	printing = bsd
	printcap name = /dev/null
	disable spoolss = yes
	# macOS's metadata and resource forks as extended attributes (drvfs keeps them as NTFS EAs), not as ._ files in
	# the Windows folders; Finder's .DS_Store files are refused there
	vfs objects = catia fruit streams_xattr
	fruit:metadata = stream
	fruit:resource = xattr
	fruit:model = MacSamba
	veto files = /.DS_Store/
	delete veto files = yes
EOF
		while IFS=$'\t' read -r name path mode; do
			printf '\n[%s]\n\tpath = %s\n\tvalid users = %s\n\tread only = %s\n' "$name" "$path" "$owner" \
				"$([ "$mode" = ro ] && echo yes || echo no)"
		done < "$dir/shares.tsv.new"
	} > "$dir/smb.conf"
	printf '%s\n%s\n' "$pass" "$pass" | pdbedit -s "$dir/smb.conf" -a -t -u "$owner" > /dev/null ||
		die "pdbedit could not add $owner"
	# what macOS needs: share-mount.sh reads it (windows-share.py copies it into the image, root-only)
	{
		printf 'host=%s\nuser=%s\npassword=%s\noptions=%s\n' "$p.1" "$user" "$pass" "$mountopts"
		cut -f1 "$dir/shares.tsv.new" | sed 's/^/share=/'
	} > "$dir/client.conf"
	mv "$dir/shares.tsv.new" "$dir/shares.tsv"
	chmod 644 "$dir/shares.tsv"	# names and folders only, for status and tests/e2e
	while IFS=$'\t' read -r name path mode; do
		echo "beringia-share: $name = $path ($mode)"
	done < "$dir/shares.tsv"
	echo "beringia-share: account $user (files as $owner), password in $dir/password, for macOS $dir/client.conf"
}

up() {
	[ -f "$dir/smb.conf" ] || prepare
	[ -f "$dir/smb.conf" ] || return 0
	# smbd binds to the interface's address when it starts: wait for the one beringia-net.sh gives beringia0
	for _ in $(seq 1 30); do
		ip -4 addr show dev "$dev" 2> /dev/null | grep -q " $p.1/24 " && break
		sleep 1
	done
	ip -4 addr show dev "$dev" 2> /dev/null | grep -q " $p.1/24 " || die "no $p.1 on $dev (tools/net/beringia-net.sh up)"
	stop_smbd
	smbd -D -s "$dir/smb.conf" || die "smbd did not start (see $dir/log.smbd)"
	for _ in $(seq 1 25); do
		ss -Hltn "src $p.1 sport = :445" 2> /dev/null | grep -q . && break
		sleep 0.2
	done
	ss -Hltn "src $p.1 sport = :445" | grep -q . || die "smbd is not listening on $p.1:445 (see $dir/log.smbd)"
	echo "beringia-share: smbd on $p.1:445: $(cut -f1 "$dir/shares.tsv" | tr '\n' ' ')"
}

down() {
	stop_smbd
	forget
	echo "beringia-share: down"
}

status() {
	local pid
	[ -f "$dir/shares.tsv" ] && cat "$dir/shares.tsv" || echo "not prepared"
	pid=$(smbd_pid)
	if [ -n "$pid" ] && [ "$(cat "/proc/$pid/comm" 2> /dev/null)" = smbd ]; then
		echo "smbd: running ($pid)"
		ss -Hltn "sport = :445"
		smbstatus -s "$dir/smb.conf" -b 2> /dev/null | sed -n '5,$p' || true
	else
		echo "smbd: not running"
	fi
}

case ${1:-} in
prepare) prepare ;;
up) up ;;
down) down ;;
status) status ;;
*) die "usage: $0 prepare | up | down | status" ;;
esac
