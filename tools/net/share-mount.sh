#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# share-mount.sh: runs inside the hosted macOS, as root, as the LaunchDaemon org.beringia.windows-share
# (beringia image patch windows-share installs it). It mounts each Windows folder tools/net/beringia-share.sh shares at
# /Volumes/NAME for ACCOUNT, and unmounts them when launchd stops it at the shutdown.
#
#   share-mount.sh ACCOUNT
#
# The server, the login, this run's password and the share names come from /private/var/db/beringia/windows-share.conf
# (root:wheel 0600). The mount is the account's own, as when it connects to a server in Finder: mount_smbfs runs as the
# account, onto a mount point it owns, so the files and Finder's views are the account's. The password is in
# mount_smbfs's arguments while it mounts; macOS shows a process's arguments to its own user and root only
# (kern.procargs2). A share that does not mount yet (the network comes up after launchd starts this) is tried again
# every 5 s for 10 minutes. Output: /var/tmp/org.beringia.windows-share.log. Absolute paths: launchd's PATH is minimal.
#
# The mount options come from the file too (options=, beringia-share.sh's BERINGIA_SHARE_MOUNT, default soft): soft
# makes calls to a server that is gone (the Linux side stopped first) fail instead of hanging. In Beringia's
# single-volume image mds crashes each time a volume is mounted after the boot and each time launchd restarts it
# ("Couldn't create MDSDisk for boot data disk", then an assertion in MDSDiskStorePolicy.m:608): 10 times in 11 minutes
# in run 20261202-022914. Neither Spotlight's ExternalVolumesIgnore (run 20261202-001845) nor nobrowse (run
# 20261202-022914) keeps it away; the fix is a real Data volume (docs/plan.md, the system image phase).
conf=/private/var/db/beringia/windows-share.conf
account=$1
host=$(/usr/bin/sed -n 's/^host=//p' "$conf")
user=$(/usr/bin/sed -n 's/^user=//p' "$conf")
password=$(/usr/bin/sed -n 's/^password=//p' "$conf")
shares=$(/usr/bin/sed -n 's/^share=//p' "$conf")
options=$(/usr/bin/sed -n 's/^options=//p' "$conf")
options=${options:-soft}
uid=$(/usr/bin/id -u "$account") || exit 1
gid=$(/usr/bin/id -g "$account")
now() { /bin/date '+%H:%M:%S'; }

mounted=
unmount_all() {
	for n in $mounted; do
		/sbin/umount -f "/Volumes/$n" && echo "$(now) unmounted /Volumes/$n"
	done
	exit 0
}
trap unmount_all TERM INT

echo "$(now) shares for $account (uid $uid): $(echo $shares) from //$user@$host, -o $options"
pending=$shares
tries=0
while [ -n "$pending" ] && [ "$tries" -lt 120 ]; do
	left=
	for n in $pending; do
		mp=/Volumes/$n
		/bin/mkdir -p "$mp" && /usr/sbin/chown "$uid:$gid" "$mp"
		# The account's own mount (macOS 26's mount_smbfs has no -u/-g for a mount on someone's behalf), through su
		# rather than sudo: sudo logs its whole command line, password included, and the unified log is harvested into
		# the run directory. The URL goes in as a positional parameter, so no quoting of the password is needed.
		if out=$(/usr/bin/su "$account" -c 'exec /sbin/mount_smbfs -o "$1" "$2" "$3"' sh "$options" \
			"//$user:$password@$host/$n" "$mp" 2>&1); then
			echo "$(now) mounted //$user@$host/$n on $mp"
			mounted="$mounted $n"
		else
			[ "$tries" -gt 0 ] || echo "$(now) $n: $out (trying again every 5 s)"
			left="$left $n"
		fi
	done
	pending=$left
	tries=$((tries + 1))
	[ -z "$pending" ] || /bin/sleep 5
done
[ -z "$pending" ] || echo "$(now) not mounted after 10 minutes:$pending ($out)"
/sbin/mount | /usr/bin/grep smbfs
# Stay until launchd's SIGTERM at the shutdown: unmounting then keeps the shutdown from waiting on the server.
while :; do
	/bin/sleep 3600 &
	wait $!
done
